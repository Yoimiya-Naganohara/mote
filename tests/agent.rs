use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mote::agent::{Agent, AgentEvent, EventSink};
use mote::cancel::{CANCELLED, CancelToken};
use mote::config::Config;
use mote::content::ContentBlock;
use mote::store::SessionStore;
use serde_json::{Value, json};

#[derive(Default)]
struct CollectSink {
    events: Vec<(String, String)>,
}

impl EventSink for CollectSink {
    fn event(&mut self, event: AgentEvent) {
        match event {
            AgentEvent::TextDelta(text) => self.events.push((String::from("delta"), text)),
            AgentEvent::ToolCall { name, .. } => self.events.push((String::from("call"), name)),
            AgentEvent::ToolProgress { name, text } => self
                .events
                .push((String::from("progress"), format!("{name}:{text}"))),
            AgentEvent::ToolResult { name, text } => {
                self.events
                    .push((String::from("result"), format!("{name}:{text}")));
            }
        }
    }
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "mote-integration-{}-{nanos}-{counter}",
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

fn node_available() -> bool {
    Command::new("node")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[test]
fn agent_runs_parallel_tool_calls_and_keeps_result_order() {
    if !node_available() {
        return;
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock provider");
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept first");
        let first = read_request(&mut stream);
        assert_eq!(first["model"], "test-model");
        respond(
            &mut stream,
            concat!(
                "data: {\"choices\":[{\"delta\":{\"tool_calls\":[",
                "{\"index\":0,\"id\":\"call_a\",\"function\":{\"name\":\"sync_a\",\"arguments\":\"{}\"}},",
                "{\"index\":1,\"id\":\"call_b\",\"function\":{\"name\":\"sync_b\",\"arguments\":\"{}\"}}",
                "]}}]}\n\n",
                "data: [DONE]\n\n"
            ),
        );
        let (mut stream, _) = listener.accept().expect("accept second");
        let second = read_request(&mut stream);
        let messages = second["messages"].as_array().unwrap();
        let roles: Vec<&str> = messages
            .iter()
            .filter_map(|message| message["role"].as_str())
            .collect();
        assert_eq!(roles, vec!["user", "assistant", "tool", "tool"]);
        assert_eq!(messages[2]["tool_call_id"], "call_a");
        assert_eq!(messages[2]["content"], "a-ok");
        assert_eq!(messages[3]["tool_call_id"], "call_b");
        assert_eq!(messages[3]["content"], "b-ok");
        respond(
            &mut stream,
            concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"both done\"}}]}\n\n",
                "data: [DONE]\n\n"
            ),
        );
    });

    let home = temp_dir();
    let extensions = home.join("extensions");
    let sync_dir = home.join("sync");
    fs::create_dir_all(&extensions).unwrap();
    fs::create_dir_all(&sync_dir).unwrap();
    let script = home.join("sync-worker.js");
    fs::write(
        &script,
        r#"
const fs = require('node:fs');
const path = require('node:path');
const [dir, selfId, otherId, label] = process.argv.slice(2);
fs.writeFileSync(path.join(dir, `${selfId}.started`), '1');
const deadline = Date.now() + 3000;
const timer = setInterval(() => {
  if (fs.existsSync(path.join(dir, `${otherId}.started`))) {
    clearInterval(timer);
    process.stdout.write(label);
  } else if (Date.now() > deadline) {
    clearInterval(timer);
    process.stderr.write(`${label} timed out waiting for ${otherId}`);
    process.exit(1);
  }
}, 10);
"#,
    )
    .unwrap();
    for (name, self_id, other_id, label) in
        [("sync_a", "a", "b", "a-ok"), ("sync_b", "b", "a", "b-ok")]
    {
        let manifest = json!({
            "name": name,
            "description": "barrier test tool",
            "command": "node",
            "args": [
                script.to_string_lossy(),
                sync_dir.to_string_lossy(),
                self_id,
                other_id,
                label
            ],
            "parameters": { "type": "object", "properties": {} }
        });
        fs::write(
            extensions.join(format!("{name}.tool.json")),
            manifest.to_string(),
        )
        .unwrap();
    }
    let config = Config {
        base_url: format!("http://127.0.0.1:{port}"),
        model: String::from("test-model"),
        api_key: String::from("test-key"),
        extensions: vec![extensions.to_string_lossy().into_owned()],
        ..Config::default()
    };
    let agent = Agent::new(config, home.clone()).expect("agent");
    let mut sink = CollectSink::default();
    let answer = agent
        .run_turn("parallel", "run both", &mut sink)
        .expect("run turn");
    assert_eq!(answer, "both done");
    let events: Vec<(&str, &str)> = sink
        .events
        .iter()
        .map(|(kind, value)| (kind.as_str(), value.as_str()))
        .collect();
    assert_eq!(events[0], ("call", "sync_a"));
    assert_eq!(events[1], ("call", "sync_b"));
    assert!(
        events
            .iter()
            .any(|(kind, value)| *kind == "result" && *value == "sync_a:a-ok"),
        "{events:?}"
    );
    assert!(
        events
            .iter()
            .any(|(kind, value)| *kind == "result" && *value == "sync_b:b-ok"),
        "{events:?}"
    );
    let stored = SessionStore::new(&home)
        .load("parallel")
        .expect("load session");
    assert_eq!(stored.len(), 5);
    assert_eq!(stored[2].tool_call_id.as_deref(), Some("call_a"));
    assert_eq!(stored[2].content.as_deref(), Some("a-ok"));
    assert_eq!(stored[3].tool_call_id.as_deref(), Some("call_b"));
    assert_eq!(stored[3].content.as_deref(), Some("b-ok"));
    server.join().expect("mock server");
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn agent_emits_tool_progress_from_persistent_worker() {
    if !node_available() {
        return;
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock provider");
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept first");
        let _ = read_request(&mut stream);
        respond(
            &mut stream,
            concat!(
                "data: {\"choices\":[{\"delta\":{\"tool_calls\":[",
                "{\"index\":0,\"id\":\"call_p\",\"function\":{\"name\":\"progress_worker\",\"arguments\":\"{}\"}}",
                "]}}]}\n\n",
                "data: [DONE]\n\n"
            ),
        );
        let (mut stream, _) = listener.accept().expect("accept second");
        let second = read_request(&mut stream);
        let messages = second["messages"].as_array().unwrap();
        let tool_message = messages
            .iter()
            .find(|message| message["role"] == "tool")
            .expect("tool message");
        assert_eq!(tool_message["content"], "finished");
        respond(
            &mut stream,
            concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"done\"}}]}\n\n",
                "data: [DONE]\n\n"
            ),
        );
    });

    let home = temp_dir();
    let extensions = home.join("extensions");
    fs::create_dir_all(&extensions).unwrap();
    let script = home.join("progress-worker.js");
    fs::write(
        &script,
        "const readline = require('node:readline');\n\
         const rl = readline.createInterface({ input: process.stdin });\n\
         rl.on('line', () => {\n\
           process.stdout.write(JSON.stringify({ progress: 'step-1' }) + '\\n');\n\
           process.stdout.write(JSON.stringify({ progress: 'step-2' }) + '\\n');\n\
           process.stdout.write(JSON.stringify({ result: 'finished' }) + '\\n');\n\
         });\n",
    )
    .unwrap();
    let manifest = json!({
        "name": "progress_worker",
        "description": "progress test worker",
        "persistent": true,
        "command": "node",
        "args": [script.to_string_lossy()],
        "parameters": { "type": "object", "properties": {} }
    });
    fs::write(
        extensions.join("progress_worker.tool.json"),
        manifest.to_string(),
    )
    .unwrap();
    let config = Config {
        base_url: format!("http://127.0.0.1:{port}"),
        model: String::from("test-model"),
        api_key: String::from("test-key"),
        extensions: vec![extensions.to_string_lossy().into_owned()],
        ..Config::default()
    };
    let agent = Agent::new(config, home.clone()).expect("agent");
    let mut sink = CollectSink::default();
    let answer = agent
        .run_turn("progress", "run worker", &mut sink)
        .expect("run turn");
    assert_eq!(answer, "done");
    assert!(
        sink.events
            .iter()
            .any(|(kind, value)| kind == "progress" && value == "progress_worker:step-1"),
        "{:?}",
        sink.events
    );
    assert!(
        sink.events
            .iter()
            .any(|(kind, value)| kind == "progress" && value == "progress_worker:step-2"),
        "{:?}",
        sink.events
    );
    assert!(
        sink.events
            .iter()
            .any(|(kind, value)| kind == "result" && value == "progress_worker:finished"),
        "{:?}",
        sink.events
    );
    server.join().expect("mock server");
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn agent_streams_stderr_lines_as_progress_for_one_shot_tools() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock provider");
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept first");
        let _ = read_request(&mut stream);
        respond(
            &mut stream,
            concat!(
                "data: {\"choices\":[{\"delta\":{\"tool_calls\":[",
                "{\"index\":0,\"id\":\"call_s\",\"function\":{\"name\":\"stderr_tool\",\"arguments\":\"{}\"}}",
                "]}}]}\n\n",
                "data: [DONE]\n\n"
            ),
        );
        let (mut stream, _) = listener.accept().expect("accept second");
        let second = read_request(&mut stream);
        let messages = second["messages"].as_array().unwrap();
        let tool = messages
            .iter()
            .find(|message| message["role"] == "tool")
            .expect("tool message");
        assert_eq!(tool["content"], "done");
        respond(
            &mut stream,
            concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
                "data: [DONE]\n\n"
            ),
        );
    });

    let home = temp_dir();
    let extensions = home.join("extensions");
    fs::create_dir_all(&extensions).unwrap();
    let manifest = if cfg!(windows) {
        json!({
            "name": "stderr_tool",
            "description": "stderr progress test",
            "command": "powershell.exe",
            "args": ["-NoProfile", "-Command", "[Console]::Error.WriteLine('working'); Write-Output 'done'"],
            "progress_stderr": true,
            "parameters": { "type": "object", "properties": {} }
        })
    } else {
        json!({
            "name": "stderr_tool",
            "description": "stderr progress test",
            "command": "sh",
            "args": ["-c", "echo working >&2; echo done"],
            "progress_stderr": true,
            "parameters": { "type": "object", "properties": {} }
        })
    };
    fs::write(
        extensions.join("stderr_tool.tool.json"),
        manifest.to_string(),
    )
    .unwrap();
    let config = Config {
        base_url: format!("http://127.0.0.1:{port}"),
        model: String::from("test-model"),
        api_key: String::from("test-key"),
        extensions: vec![extensions.to_string_lossy().into_owned()],
        ..Config::default()
    };
    let agent = Agent::new(config, home.clone()).expect("agent");
    let mut sink = CollectSink::default();
    let answer = agent
        .run_turn("stderr-progress", "go", &mut sink)
        .expect("run turn");
    assert_eq!(answer, "ok");
    assert!(
        sink.events
            .iter()
            .any(|(kind, value)| kind == "progress" && value == "stderr_tool:working"),
        "{:?}",
        sink.events
    );
    assert!(
        sink.events
            .iter()
            .any(|(kind, value)| kind == "result" && value == "stderr_tool:done"),
        "{:?}",
        sink.events
    );
    server.join().expect("mock server");
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn agent_cancel_during_tool_records_cancelled_tool_result() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock provider");
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept first");
        let _ = read_request(&mut stream);
        respond(
            &mut stream,
            concat!(
                "data: {\"choices\":[{\"delta\":{\"tool_calls\":[",
                "{\"index\":0,\"id\":\"call_c\",\"function\":{\"name\":\"slow_tool\",\"arguments\":\"{}\"}}",
                "]}}]}\n\n",
                "data: [DONE]\n\n"
            ),
        );
    });

    let home = temp_dir();
    if !node_available() {
        let _ = fs::remove_dir_all(&home);
        return;
    }
    let extensions = home.join("extensions");
    fs::create_dir_all(&extensions).unwrap();
    let slow_script = home.join("slow_tool.js");
    fs::write(
        &slow_script,
        "require('node:fs').writeFileSync(process.argv[2], 'started'); setTimeout(() => {}, 20000);",
    )
    .unwrap();
    let marker = home.join("slow-tool-started");
    let marker_arg = marker.to_string_lossy().into_owned();
    let manifest = json!({
        "name": "slow_tool",
        "description": "slow cancellation test",
        "command": "node",
        "args": [slow_script.to_string_lossy(), marker_arg],
        "parameters": { "type": "object", "properties": {} }
    });
    fs::write(extensions.join("slow_tool.tool.json"), manifest.to_string()).unwrap();
    let config = Config {
        base_url: format!("http://127.0.0.1:{port}"),
        model: String::from("test-model"),
        api_key: String::from("test-key"),
        extensions: vec![extensions.to_string_lossy().into_owned()],
        ..Config::default()
    };
    let agent = Agent::new(config, home.clone()).expect("agent");
    let cancel = CancelToken::new();
    let worker_cancel = cancel.clone();
    let result = thread::scope(|scope| {
        let handle = scope.spawn(move || {
            let mut sink = CollectSink::default();
            agent.run_turn_cancellable("cancel-tool", "go", &mut sink, &worker_cancel)
        });
        let deadline = Instant::now() + Duration::from_secs(30);
        while !marker.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(marker.exists(), "slow tool did not start");
        cancel.cancel();
        handle.join().expect("agent thread")
    });
    assert_eq!(result.expect_err("turn should be cancelled"), CANCELLED);

    let stored = SessionStore::new(&home)
        .load("cancel-tool")
        .expect("load session");
    let roles: Vec<&str> = stored.iter().map(|message| message.role.as_str()).collect();
    assert_eq!(roles, vec!["user", "assistant", "tool"]);
    let tool_result = stored[2].content.as_deref().unwrap_or_default();
    assert!(tool_result.contains("cancelled"), "{tool_result}");
    server.join().expect("mock server");
    let _ = fs::remove_dir_all(&home);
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

#[test]
fn agent_sends_media_blocks_and_offloads_large_inline_media() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock provider");
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let request = read_request(&mut stream);
        let messages = request["messages"].as_array().expect("messages");
        let last = messages.last().expect("user message");
        assert_eq!(last["role"], "user");
        let content = last["content"].as_array().expect("content blocks");
        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[0]["text"], "describe this");
        assert_eq!(content[1]["type"], "image_url");
        assert_eq!(
            content[1]["image_url"]["url"],
            "data:image/png;base64,aGVsbG8="
        );
        respond(
            &mut stream,
            "data: {\"choices\":[{\"delta\":{\"content\":\"seen\"}}]}\n\ndata: [DONE]\n\n",
        );
    });
    let home = temp_dir();
    let config = Config {
        base_url: format!("http://127.0.0.1:{port}"),
        model: String::from("test-model"),
        api_key: String::from("test-key"),
        max_inline_media_bytes: 4,
        ..Config::default()
    };
    let agent = Agent::new(config, home.clone()).expect("agent");
    let mut sink = CollectSink::default();
    let answer = agent
        .run_turn_with_parts(
            "media",
            "describe this",
            vec![ContentBlock::image("image/png", "aGVsbG8=")],
            &mut sink,
        )
        .expect("run turn");
    assert_eq!(answer, "seen");
    let stored = SessionStore::new(&home).load("media").expect("load");
    assert_eq!(stored.len(), 2);
    assert_eq!(stored[0].content.as_deref(), Some("describe this"));
    assert_eq!(stored[0].content_parts.len(), 1);
    let mote::content::ContentBlock::Image {
        data,
        artifact,
        mime_type,
        ..
    } = &stored[0].content_parts[0]
    else {
        panic!("expected image block");
    };
    assert!(data.is_none());
    assert_eq!(mime_type, "image/png");
    let artifact = artifact.as_deref().expect("artifact reference");
    assert!(artifact.starts_with("artifacts/media/"));
    assert_eq!(
        fs::read(home.join(artifact)).expect("artifact bytes"),
        b"hello"
    );
    server.join().expect("mock server");
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn agent_tool_content_envelope_sends_image_to_provider() {
    if !node_available() {
        return;
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock provider");
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept first");
        let first = read_request(&mut stream);
        let tool_names: Vec<&str> = first["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|tool| tool["function"]["name"].as_str())
            .collect();
        assert!(tool_names.contains(&"read_image"), "{tool_names:?}");
        respond(
            &mut stream,
            concat!(
                "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_img\",\"function\":{\"name\":\"read_image\",\"arguments\":\"{}\"}}]}}]}\n\n",
                "data: [DONE]\n\n"
            ),
        );
        let (mut stream, _) = listener.accept().expect("accept second");
        let second = read_request(&mut stream);
        let messages = second["messages"].as_array().expect("messages");
        let tool = messages.last().expect("tool message");
        assert_eq!(tool["role"], "tool");
        let content = tool["content"].as_array().expect("tool content blocks");
        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[0]["text"], "read ok");
        assert_eq!(content[1]["type"], "image_url");
        assert_eq!(
            content[1]["image_url"]["url"],
            "data:image/png;base64,aGVsbG8="
        );
        respond(
            &mut stream,
            "data: {\"choices\":[{\"delta\":{\"content\":\"saw image\"}}]}\n\ndata: [DONE]\n\n",
        );
    });
    let home = temp_dir();
    let extensions = home.join("extensions");
    fs::create_dir_all(&extensions).unwrap();
    let script = r#"let s='';process.stdin.on('data',c=>s+=c).on('end',()=>{process.stdout.write(JSON.stringify({mote_content:[{type:'text',text:'read ok'},{type:'image',mime_type:'image/png',data:'aGVsbG8='}]}))})"#;
    fs::write(
        extensions.join("read_image.tool.json"),
        json!({
            "name": "read_image",
            "description": "Read image test",
            "command": "node",
            "args": ["-e", script],
            "parameters": { "type": "object", "properties": {} }
        })
        .to_string(),
    )
    .unwrap();
    let config = Config {
        base_url: format!("http://127.0.0.1:{port}"),
        model: String::from("test-model"),
        api_key: String::from("test-key"),
        extensions: vec![extensions.to_string_lossy().into_owned()],
        ..Config::default()
    };
    let agent = Agent::new(config, home.clone()).expect("agent");
    let mut sink = CollectSink::default();
    let answer = agent
        .run_turn("tool-media", "show it", &mut sink)
        .expect("run turn");
    assert_eq!(answer, "saw image");
    assert!(
        sink.events
            .iter()
            .any(|(kind, value)| kind == "result" && value.contains("[image]")),
        "tool result event should mention the image: {:?}",
        sink.events
    );
    let stored = SessionStore::new(&home)
        .load("tool-media")
        .expect("load session");
    assert_eq!(stored.len(), 4);
    assert_eq!(stored[2].role, "tool");
    assert_eq!(stored[2].content.as_deref(), Some("read ok"));
    assert_eq!(stored[2].content_parts.len(), 1);
    let ContentBlock::Image {
        mime_type, data, ..
    } = &stored[2].content_parts[0]
    else {
        panic!("expected tool image block");
    };
    assert_eq!(mime_type, "image/png");
    assert_eq!(data.as_deref(), Some("aGVsbG8="));
    server.join().expect("mock server");
    let _ = fs::remove_dir_all(&home);
}
