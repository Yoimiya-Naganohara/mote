use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tiny_agent::agent::{Agent, AgentEvent, EventSink};
use tiny_agent::config::Config;
use tiny_agent::store::SessionStore;

#[derive(Default)]
struct CollectSink {
    events: Vec<(String, String)>,
}

impl EventSink for CollectSink {
    fn event(&mut self, event: AgentEvent) {
        match event {
            AgentEvent::TextDelta(text) => self.events.push((String::from("delta"), text)),
            AgentEvent::ToolCall { name, .. } => self.events.push((String::from("call"), name)),
            AgentEvent::ToolResult { name, text } => {
                self.events
                    .push((String::from("result"), format!("{name}:{text}")));
            }
        }
    }
}

fn temp_dir() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "tiny-agent-integration-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn read_request(stream: &mut std::net::TcpStream) -> Value {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let read = stream.read(&mut chunk).expect("read request");
        if read == 0 {
            break None;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break Some(position + 4);
        }
    };
    let header_end = header_end.expect("headers");
    let headers = String::from_utf8_lossy(&buffer[..header_end]);
    let length = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            if name.eq_ignore_ascii_case("content-length") {
                value.trim().parse::<usize>().ok()
            } else {
                None
            }
        })
        .unwrap_or(0);
    while buffer.len() < header_end + length {
        let read = stream.read(&mut chunk).expect("read body");
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
    serde_json::from_slice(&buffer[header_end..header_end + length]).expect("request JSON")
}

fn respond(stream: &mut std::net::TcpStream, sse: &str) {
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{sse}"
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

#[test]
fn agent_runs_a_tool_round_and_persists_the_transcript() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock provider");
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept first");
        let first = read_request(&mut stream);
        assert_eq!(first["model"], "test-model");
        let tool_names: Vec<&str> = first["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|tool| tool["function"]["name"].as_str())
            .collect();
        assert!(tool_names.contains(&"echo"), "{tool_names:?}");
        assert!(tool_names.contains(&"job"), "{tool_names:?}");
        respond(
            &mut stream,
            concat!(
                "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"echo\",\"arguments\":\"{}\"}}]}}]}\n\n",
                "data: [DONE]\n\n"
            ),
        );
        let (mut stream, _) = listener.accept().expect("accept second");
        let second = read_request(&mut stream);
        let roles: Vec<&str> = second["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|message| message["role"].as_str())
            .collect();
        assert_eq!(roles, vec!["system", "user", "assistant", "tool"]);
        respond(
            &mut stream,
            concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"final \"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\"answer\"}}]}\n\n",
                "data: [DONE]\n\n"
            ),
        );
    });

    let home = temp_dir();
    let extensions = home.join("extensions");
    fs::create_dir_all(&extensions).unwrap();
    let manifest = if cfg!(windows) {
        json!({
            "name": "echo",
            "description": "Echo test",
            "command": "cmd",
            "args": ["/C", "echo", "tool-output"],
            "parameters": { "type": "object", "properties": {} }
        })
    } else {
        json!({
            "name": "echo",
            "description": "Echo test",
            "command": "sh",
            "args": ["-c", "echo tool-output"],
            "parameters": { "type": "object", "properties": {} }
        })
    };
    fs::write(extensions.join("echo.tool.json"), manifest.to_string()).unwrap();
    let config = Config {
        base_url: format!("http://127.0.0.1:{port}"),
        model: String::from("test-model"),
        api_key: String::from("test-key"),
        system: String::from("be brief"),
        extensions: vec![extensions.to_string_lossy().into_owned()],
        ..Config::default()
    };
    let agent = Agent::new(config, home.clone()).expect("agent");
    let mut sink = CollectSink::default();
    let answer = agent.run_turn("s1", "say hi", &mut sink).expect("run turn");
    assert_eq!(answer, "final answer");
    assert!(
        sink.events
            .iter()
            .any(|(kind, value)| kind == "call" && value == "echo")
    );
    assert!(
        sink.events
            .iter()
            .any(|(kind, value)| kind == "result" && value.contains("tool-output"))
    );
    assert!(
        sink.events
            .iter()
            .filter(|(kind, _)| kind == "delta")
            .map(|(_, value)| value.as_str())
            .collect::<String>()
            == "final answer"
    );
    let stored = SessionStore::new(&home).load("s1").expect("load session");
    assert_eq!(stored.len(), 4);
    assert_eq!(stored[0].role, "user");
    assert_eq!(stored[1].role, "assistant");
    assert!(stored[1].tool_calls.is_some());
    assert_eq!(stored[2].role, "tool");
    assert_eq!(stored[3].content.as_deref(), Some("final answer"));
    server.join().expect("mock server");
    let _ = fs::remove_dir_all(&home);
}
