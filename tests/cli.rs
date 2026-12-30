use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "tiny-agent-cli-{tag}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_config(home: &Path, port: u16, extensions: &Path) {
    let config = json!({
        "base_url": format!("http://127.0.0.1:{port}"),
        "model": "test-model",
        "api_key": "test-key",
        "system": "be brief",
        "extensions": [extensions.to_string_lossy()],
    });
    fs::write(home.join("config.json"), config.to_string()).unwrap();
}

fn read_request(stream: &mut TcpStream) -> Value {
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

fn start_mock_provider(replies: usize, text: &'static str) -> (u16, thread::JoinHandle<()>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock provider");
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        for _ in 0..replies {
            let (mut stream, _) = listener.accept().expect("accept");
            let _ = read_request(&mut stream);
            let body = format!(
                "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{text}\"}}}}]}}\n\ndata: [DONE]\n\n"
            );
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}"
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        }
    });
    (port, handle)
}

fn echo_manifest(extensions: &Path) {
    fs::write(
        extensions.join("echo.tool.json"),
        json!({
            "name": "echo",
            "description": "Echo text",
            "command": "node",
            "args": ["echo.js"],
            "parameters": { "type": "object", "properties": {} }
        })
        .to_string(),
    )
    .unwrap();
}

fn write_line(stdin: &mut impl Write, line: &str) {
    writeln!(stdin, "{line}").expect("write request");
    stdin.flush().expect("flush");
}

#[test]
fn cli_run_sessions_and_tools_work() {
    let home = temp_dir("run");
    let extensions = home.join("extensions");
    fs::create_dir_all(&extensions).unwrap();
    echo_manifest(&extensions);
    let (port, server) = start_mock_provider(1, "cli-answer");
    write_config(&home, port, &extensions);

    let exe = env!("CARGO_BIN_EXE_tiny-agent");
    let output = Command::new(exe)
        .args(["run", "--session", "cli", "hello"])
        .env("TINY_AGENT_HOME", &home)
        .output()
        .expect("run cli");
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("cli-answer"), "{stdout}");
    server.join().expect("mock server");

    let sessions = Command::new(exe)
        .arg("sessions")
        .env("TINY_AGENT_HOME", &home)
        .output()
        .expect("sessions");
    assert!(sessions.status.success());
    let sessions_text = String::from_utf8_lossy(&sessions.stdout);
    assert!(sessions_text.contains("cli"), "{sessions_text}");

    let tools = Command::new(exe)
        .arg("tools")
        .env("TINY_AGENT_HOME", &home)
        .output()
        .expect("tools");
    assert!(tools.status.success());
    let parsed: Value = serde_json::from_slice(&tools.stdout).expect("tools JSON");
    let echo = parsed["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "echo")
        .expect("echo tool listed");
    assert_eq!(echo["persistent"], false);

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn serve_handles_send_mount_unmount_and_list_sessions() {
    let home = temp_dir("serve");
    let extensions = home.join("extensions");
    let extra = home.join("extra");
    fs::create_dir_all(&extensions).unwrap();
    fs::create_dir_all(&extra).unwrap();
    echo_manifest(&extensions);
    fs::write(
        extra.join("extra.tool.json"),
        json!({ "name": "extra", "description": "Extra tool", "command": "node" }).to_string(),
    )
    .unwrap();
    let (port, server) = start_mock_provider(1, "serve-answer");
    write_config(&home, port, &extensions);

    let exe = env!("CARGO_BIN_EXE_tiny-agent");
    let mut child = Command::new(exe)
        .arg("serve")
        .env("TINY_AGENT_HOME", &home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn serve");
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();

    let mut read_reply = |reader: &mut BufReader<std::process::ChildStdout>| -> Value {
        line.clear();
        reader.read_line(&mut line).expect("read reply");
        serde_json::from_str(&line).expect("reply JSON")
    };

    write_line(
        &mut stdin,
        &json!({ "type": "list_tools", "id": 1 }).to_string(),
    );
    let tools = read_reply(&mut reader);
    assert_eq!(tools["type"], "tools");
    assert!(
        tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|name| name == "echo"),
        "{tools}"
    );
    assert!(
        !tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|name| name == "extra")
    );

    write_line(&mut stdin, "not json");
    let invalid_json = read_reply(&mut reader);
    assert_eq!(invalid_json["type"], "error");
    assert!(
        invalid_json["message"]
            .as_str()
            .unwrap_or_default()
            .contains("invalid request JSON"),
        "{invalid_json}"
    );

    write_line(
        &mut stdin,
        &json!({ "type": "unknown", "id": 90 }).to_string(),
    );
    let unknown = read_reply(&mut reader);
    assert_eq!(unknown["type"], "error");
    assert_eq!(unknown["id"], 90);
    assert!(
        unknown["message"]
            .as_str()
            .unwrap_or_default()
            .contains("unknown request type"),
        "{unknown}"
    );

    write_line(
        &mut stdin,
        &json!({ "type": "send", "id": 91, "session": "blank", "text": "" }).to_string(),
    );
    let empty = read_reply(&mut reader);
    assert_eq!(empty["type"], "error");
    assert_eq!(empty["id"], 91);
    assert_eq!(empty["message"], "text is required");

    write_line(
        &mut stdin,
        &json!({ "type": "mount", "id": 2, "dir": extra.to_string_lossy() }).to_string(),
    );
    let mounted = read_reply(&mut reader);
    assert_eq!(mounted["type"], "reloaded");
    assert!(
        mounted["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|name| name == "extra"),
        "{mounted}"
    );

    write_line(
        &mut stdin,
        &json!({ "type": "unmount", "id": 3, "dir": extra.to_string_lossy() }).to_string(),
    );
    let unmounted = read_reply(&mut reader);
    assert!(
        !unmounted["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|name| name == "extra"),
        "{unmounted}"
    );

    write_line(
        &mut stdin,
        &json!({ "type": "send", "id": 4, "session": "sv", "text": "hi" }).to_string(),
    );
    let mut done = Value::Null;
    let mut deltas = String::new();
    while done["type"] != "done" {
        let event = read_reply(&mut reader);
        if event["event"] == "text_delta" {
            deltas.push_str(event["text"].as_str().unwrap_or_default());
        }
        done = event;
    }
    assert_eq!(deltas, "serve-answer");
    assert_eq!(done["text"], "serve-answer");

    write_line(
        &mut stdin,
        &json!({ "type": "list_sessions", "id": 5 }).to_string(),
    );
    let sessions = read_reply(&mut reader);
    assert!(
        sessions["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|session| session == "sv")
    );

    write_line(
        &mut stdin,
        &json!({ "type": "inspect", "id": 6, "session": "sv", "prompt": "next" }).to_string(),
    );
    let inspected = read_reply(&mut reader);
    assert_eq!(inspected["type"], "context");
    assert_eq!(inspected["id"], 6);
    assert_eq!(inspected["context"]["session"], "sv");
    assert_eq!(inspected["context"]["stored_messages"], 2);
    let messages = inspected["context"]["messages"].as_array().unwrap();
    assert_eq!(messages.last().unwrap()["content"], "next");
    server.join().expect("mock server");

    drop(stdin);
    let status = child.wait().expect("wait serve");
    assert!(status.success());
    let _ = fs::remove_dir_all(&home);
}
