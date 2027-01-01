use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("mote-cli-{tag}-{}-{nanos}", std::process::id()));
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

fn node_available() -> bool {
    Command::new("node")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn write_line(stdin: &mut impl Write, line: &str) {
    writeln!(stdin, "{line}").expect("write request");
    stdin.flush().expect("flush");
}

#[derive(Default)]
struct ProviderStats {
    active: AtomicUsize,
    max_active: AtomicUsize,
}

fn start_tracking_provider(
    replies: usize,
    delay_ms: u64,
) -> (u16, Arc<ProviderStats>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind tracking provider");
    let port = listener.local_addr().unwrap().port();
    let stats = Arc::new(ProviderStats::default());
    let server_stats = stats.clone();
    let handle = thread::spawn(move || {
        let mut handlers = Vec::new();
        for _ in 0..replies {
            let (mut stream, _) = listener.accept().expect("accept provider");
            let stats = server_stats.clone();
            handlers.push(thread::spawn(move || {
                let _ = read_request(&mut stream);
                let active = stats.active.fetch_add(1, Ordering::SeqCst) + 1;
                stats.max_active.fetch_max(active, Ordering::SeqCst);
                thread::sleep(Duration::from_millis(delay_ms));
                stats.active.fetch_sub(1, Ordering::SeqCst);
                let body = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}"
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }));
        }
        for handler in handlers {
            handler.join().expect("provider handler");
        }
    });
    (port, stats, handle)
}

fn spawn_serve(
    home: &Path,
) -> (
    std::process::Child,
    std::process::ChildStdin,
    BufReader<std::process::ChildStdout>,
) {
    let exe = env!("CARGO_BIN_EXE_mote");
    let mut child = Command::new(exe)
        .arg("serve")
        .env("MOTE_HOME", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn serve");
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    (child, stdin, BufReader::new(stdout))
}

fn read_terminal_events(
    reader: &mut BufReader<std::process::ChildStdout>,
    count: usize,
) -> Vec<Value> {
    let mut line = String::new();
    let mut terminal = Vec::new();
    while terminal.len() < count {
        line.clear();
        let read = reader.read_line(&mut line).expect("read serve reply");
        assert!(read > 0, "serve closed stdout early");
        let event: Value = serde_json::from_str(&line).expect("serve reply JSON");
        if matches!(event["type"].as_str(), Some("done" | "error")) {
            terminal.push(event);
        }
    }
    terminal
}

#[test]
fn cli_run_sessions_and_tools_work() {
    let home = temp_dir("run");
    let extensions = home.join("extensions");
    fs::create_dir_all(&extensions).unwrap();
    echo_manifest(&extensions);
    let (port, server) = start_mock_provider(1, "cli-answer");
    write_config(&home, port, &extensions);

    let exe = env!("CARGO_BIN_EXE_mote");
    let output = Command::new(exe)
        .args(["run", "--session", "cli", "hello"])
        .env("MOTE_HOME", &home)
        .output()
        .expect("run cli");
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("cli-answer"), "{stdout}");
    server.join().expect("mock server");

    let sessions = Command::new(exe)
        .arg("sessions")
        .env("MOTE_HOME", &home)
        .output()
        .expect("sessions");
    assert!(sessions.status.success());
    let sessions_text = String::from_utf8_lossy(&sessions.stdout);
    assert!(sessions_text.contains("cli"), "{sessions_text}");

    let tools = Command::new(exe)
        .arg("tools")
        .env("MOTE_HOME", &home)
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

    let exe = env!("CARGO_BIN_EXE_mote");
    let mut child = Command::new(exe)
        .arg("serve")
        .env("MOTE_HOME", &home)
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

    write_line(
        &mut stdin,
        &json!({ "type": "hello", "id": 70 }).to_string(),
    );
    let hello = read_reply(&mut reader);
    assert_eq!(hello["type"], "hello");
    assert_eq!(hello["id"], 70);
    assert_eq!(hello["protocol"], 1);
    assert!(
        hello["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item == "send"),
        "{hello}"
    );
    assert!(
        hello["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item == "cancel"),
        "{hello}"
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
    let details = sessions["details"].as_array().unwrap();
    let sv_detail = details
        .iter()
        .find(|detail| detail["id"] == "sv")
        .expect("sv detail");
    assert_eq!(sv_detail["message_count"], 2);
    assert!(sv_detail["updated_at"].as_u64().unwrap_or_default() > 0);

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

    write_line(
        &mut stdin,
        &json!({ "type": "rename", "id": 7, "session": "sv", "title": "Saved chat" }).to_string(),
    );
    let renamed = read_reply(&mut reader);
    assert_eq!(renamed["type"], "renamed");
    assert_eq!(renamed["session"], "sv");
    assert_eq!(renamed["title"], "Saved chat");

    write_line(
        &mut stdin,
        &json!({ "type": "export", "id": 8, "session": "sv" }).to_string(),
    );
    let exported = read_reply(&mut reader);
    assert_eq!(exported["type"], "export");
    assert_eq!(exported["title"], "Saved chat");
    assert_eq!(exported["message_count"], 2);
    assert_eq!(exported["messages"].as_array().unwrap().len(), 2);

    write_line(
        &mut stdin,
        &json!({ "type": "rename", "id": 9, "session": "sv", "new_session": "sv2" }).to_string(),
    );
    let moved = read_reply(&mut reader);
    assert_eq!(moved["type"], "renamed");
    assert_eq!(moved["session"], "sv2");
    assert_eq!(moved["title"], "Saved chat");

    write_line(
        &mut stdin,
        &json!({ "type": "delete", "id": 10, "session": "sv2" }).to_string(),
    );
    let deleted = read_reply(&mut reader);
    assert_eq!(deleted["type"], "deleted");
    assert_eq!(deleted["session"], "sv2");

    write_line(
        &mut stdin,
        &json!({ "type": "list_sessions", "id": 11 }).to_string(),
    );
    let after_delete = read_reply(&mut reader);
    assert!(
        !after_delete["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|session| session == "sv" || session == "sv2"),
        "{after_delete}"
    );
    server.join().expect("mock server");

    drop(stdin);
    let status = child.wait().expect("wait serve");
    assert!(status.success());
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn serve_cancel_aborts_running_turn_and_returns_clean_error() {
    let home = temp_dir("serve-cancel");
    let extensions = home.join("extensions");
    fs::create_dir_all(&extensions).unwrap();
    let script = home.join("slow-provider.js");
    fs::write(
        &script,
        "process.stdin.resume();\n\
         process.stdin.on('end', () => {\n\
           process.stdout.write(JSON.stringify({ type: 'text_delta', text: 'tick' }) + '\\n');\n\
           setInterval(() => {}, 1000);\n\
         });\n",
    )
    .unwrap();
    fs::write(
        home.join("config.json"),
        json!({
            "model": "cancel-model",
            "provider_process": {
                "command": "node",
                "args": [script.to_string_lossy()],
            },
        })
        .to_string(),
    )
    .unwrap();
    let (mut child, mut stdin, mut reader) = spawn_serve(&home);
    let mut line = String::new();
    let mut read_message = |reader: &mut BufReader<std::process::ChildStdout>| -> Value {
        line.clear();
        let read = reader.read_line(&mut line).expect("read serve reply");
        assert!(read > 0, "serve closed stdout early");
        serde_json::from_str(&line).expect("serve reply JSON")
    };

    write_line(
        &mut stdin,
        &json!({ "type": "cancel", "id": 1 }).to_string(),
    );
    let bad_cancel = read_message(&mut reader);
    assert_eq!(bad_cancel["type"], "error");
    assert!(
        bad_cancel["message"]
            .as_str()
            .unwrap_or_default()
            .contains("target or session"),
        "{bad_cancel}"
    );

    write_line(
        &mut stdin,
        &json!({ "type": "send", "id": 20, "session": "slow", "text": "go" }).to_string(),
    );
    let started = Instant::now();
    let mut ticked = false;
    while !ticked {
        let message = read_message(&mut reader);
        ticked = message["type"] == "event"
            && message["event"] == "text_delta"
            && message["id"] == 20
            && message["text"] == "tick";
    }
    write_line(
        &mut stdin,
        &json!({ "type": "cancel", "id": 21, "target": 20 }).to_string(),
    );
    let mut cancelled = None;
    let mut terminal = None;
    while cancelled.is_none() || terminal.is_none() {
        let message = read_message(&mut reader);
        if message["type"] == "cancelled" && message["id"] == 21 {
            cancelled = Some(message);
        } else if message["id"] == 20 && message["type"] == "error" {
            terminal = Some(message);
        }
    }
    let cancelled = cancelled.unwrap();
    assert_eq!(cancelled["count"], 1);
    let terminal = terminal.unwrap();
    assert_eq!(terminal["message"], "cancelled");
    assert_eq!(terminal["cancelled"], true);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "cancel took too long: {:?}",
        started.elapsed()
    );

    drop(stdin);
    let status = child.wait().expect("wait serve");
    assert!(status.success());
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn http_bridge_auth_stream_cancel_and_sessions_work() {
    if !node_available() {
        return;
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("bridge.js");
    let status = Command::new("node")
        .arg(&script)
        .env("MOTE_BIN", env!("CARGO_BIN_EXE_mote"))
        .status()
        .expect("run bridge integration test");
    assert!(
        status.success(),
        "bridge integration test failed: {status:?}"
    );
}

#[test]
fn serve_client_sdk_works() {
    if !node_available() {
        return;
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("serve-client.js");
    let status = Command::new("node")
        .arg(&script)
        .env("MOTE_BIN", env!("CARGO_BIN_EXE_mote"))
        .status()
        .expect("run serve client integration test");
    assert!(status.success(), "serve client test failed: {status:?}");
}

#[test]
fn subagent_example_delegates_and_limits_recursion() {
    if !node_available() {
        return;
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("subagent.js");
    let status = Command::new("node")
        .arg(&script)
        .env("MOTE_BIN", env!("CARGO_BIN_EXE_mote"))
        .status()
        .expect("run subagent example test");
    assert!(status.success(), "subagent example test failed: {status:?}");
}

#[test]
fn anthropic_provider_adapter_works_end_to_end() {
    if !node_available() {
        return;
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("provider-anthropic.js");
    let status = Command::new("node")
        .arg(&script)
        .env("MOTE_BIN", env!("CARGO_BIN_EXE_mote"))
        .status()
        .expect("run Anthropic provider adapter test");
    assert!(
        status.success(),
        "Anthropic provider adapter test failed: {status:?}"
    );
}

#[test]
fn release_tag_verifier_script_works() {
    if !node_available() {
        return;
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("release-tag.js");
    let status = Command::new("node")
        .arg(&script)
        .status()
        .expect("run release tag verifier test");
    assert!(
        status.success(),
        "release tag verifier test failed: {status:?}"
    );
}

#[test]
fn preflight_script_plan_is_valid() {
    if !node_available() {
        return;
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("preflight.js");
    let status = Command::new("node")
        .arg(&script)
        .status()
        .expect("run preflight test");
    assert!(status.success(), "preflight test failed: {status:?}");
}

#[test]
fn release_verifier_script_works() {
    if !node_available() {
        return;
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("verify-release.js");
    let status = Command::new("node")
        .arg(&script)
        .status()
        .expect("run release verifier test");
    assert!(status.success(), "release verifier test failed: {status:?}");
}

#[test]
fn release_installer_script_works() {
    if !node_available() {
        return;
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("install-script.js");
    let status = Command::new("node")
        .arg(&script)
        .status()
        .expect("run release installer test");
    assert!(
        status.success(),
        "release installer test failed: {status:?}"
    );
}

#[test]
fn extension_installer_works() {
    if !node_available() {
        return;
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("install-extension.js");
    let status = Command::new("node")
        .arg(&script)
        .status()
        .expect("run extension installer test");
    assert!(
        status.success(),
        "extension installer test failed: {status:?}"
    );
}

#[test]
fn sbom_is_generated_from_cargo_metadata() {
    if !node_available() {
        return;
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("sbom.js");
    let status = Command::new("node")
        .arg(&script)
        .status()
        .expect("run SBOM test");
    assert!(status.success(), "SBOM test failed: {status:?}");
}

#[test]
fn protocol_types_are_generated_from_schema() {
    if !node_available() {
        return;
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("protocol-types.js");
    let status = Command::new("node")
        .arg(&script)
        .status()
        .expect("run protocol types test");
    assert!(status.success(), "protocol types test failed: {status:?}");
}

#[test]
fn workflow_policy_is_enforced() {
    if !node_available() {
        return;
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("workflow-pins.js");
    let status = Command::new("node")
        .arg(&script)
        .status()
        .expect("run workflow pin policy test");
    assert!(
        status.success(),
        "workflow pin policy test failed: {status:?}"
    );
}

#[test]
fn repo_consistency_policy_is_enforced() {
    if !node_available() {
        return;
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("repo-consistency.js");
    let status = Command::new("node")
        .arg(&script)
        .status()
        .expect("run repository consistency policy test");
    assert!(
        status.success(),
        "repository consistency policy test failed: {status:?}"
    );
}

#[test]
fn version_drift_audit_helpers_are_tested() {
    if !node_available() {
        return;
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("audit-version-drift.js");
    let status = Command::new("node")
        .arg(&script)
        .status()
        .expect("run version drift audit test");
    assert!(
        status.success(),
        "version drift audit test failed: {status:?}"
    );
}

#[test]
fn serve_protocol_schema_is_valid_json() {
    let schema: Value = serde_json::from_str(include_str!("../docs/serve-protocol.schema.json"))
        .expect("serve protocol schema JSON");
    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    assert_eq!(
        schema["$defs"]["hello_response"]["properties"]["protocol"]["const"],
        1
    );
    for name in [
        "send_request",
        "cancel_request",
        "cancelled_response",
        "rename_request",
        "renamed_response",
        "delete_request",
        "deleted_response",
        "export_request",
        "export_response",
        "tool_progress_event",
        "done_response",
        "error_response",
    ] {
        assert!(
            schema["$defs"].get(name).is_some(),
            "missing schema def {name}"
        );
    }
}

#[test]
fn serve_runs_different_sessions_concurrently() {
    let home = temp_dir("serve-concurrent");
    let extensions = home.join("extensions");
    fs::create_dir_all(&extensions).unwrap();
    let (port, stats, server) = start_tracking_provider(2, 500);
    write_config(&home, port, &extensions);
    let (mut child, mut stdin, mut reader) = spawn_serve(&home);

    write_line(
        &mut stdin,
        &json!({ "type": "send", "id": 1, "session": "a", "text": "first" }).to_string(),
    );
    write_line(
        &mut stdin,
        &json!({ "type": "send", "id": 2, "session": "b", "text": "second" }).to_string(),
    );
    let results = read_terminal_events(&mut reader, 2);
    assert!(
        results
            .iter()
            .all(|event| event["type"] == "done" && event["text"] == "ok"),
        "{results:?}"
    );
    assert_eq!(
        stats.max_active.load(Ordering::SeqCst),
        2,
        "different sessions should run their provider requests concurrently"
    );

    drop(stdin);
    let status = child.wait().expect("wait serve");
    assert!(status.success());
    server.join().expect("provider server");
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn serve_serializes_same_session_turns_in_order() {
    let home = temp_dir("serve-serial");
    let extensions = home.join("extensions");
    fs::create_dir_all(&extensions).unwrap();
    let (port, stats, server) = start_tracking_provider(2, 200);
    write_config(&home, port, &extensions);
    let (mut child, mut stdin, mut reader) = spawn_serve(&home);

    write_line(
        &mut stdin,
        &json!({ "type": "send", "id": 10, "session": "same", "text": "first" }).to_string(),
    );
    write_line(
        &mut stdin,
        &json!({ "type": "send", "id": 11, "session": "same", "text": "second" }).to_string(),
    );
    let results = read_terminal_events(&mut reader, 2);
    let ids: Vec<&Value> = results.iter().map(|event| &event["id"]).collect();
    assert_eq!(ids, vec![&json!(10), &json!(11)], "{results:?}");
    assert!(
        results
            .iter()
            .all(|event| event["type"] == "done" && event["text"] == "ok"),
        "{results:?}"
    );
    assert_eq!(
        stats.max_active.load(Ordering::SeqCst),
        1,
        "same-session turns must not overlap"
    );

    drop(stdin);
    let status = child.wait().expect("wait serve");
    assert!(status.success());
    server.join().expect("provider server");
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn serve_send_accepts_media_blocks_without_text() {
    let home = temp_dir("serve-media");
    let extensions = home.join("extensions");
    fs::create_dir_all(&extensions).unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind provider");
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept provider");
        let request = read_request(&mut stream);
        let last = request["messages"]
            .as_array()
            .unwrap()
            .last()
            .expect("user message");
        let content = last["content"].as_array().expect("content blocks");
        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[0]["text"], "see image");
        assert_eq!(content[1]["type"], "image_url");
        assert_eq!(
            content[1]["image_url"]["url"],
            "data:image/png;base64,aGVsbG8="
        );
        let body =
            "data: {\"choices\":[{\"delta\":{\"content\":\"media-ok\"}}]}\n\ndata: [DONE]\n\n";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}"
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
    });
    write_config(&home, port, &extensions);
    let (mut child, mut stdin, mut reader) = spawn_serve(&home);
    let read_reply = |reader: &mut BufReader<std::process::ChildStdout>| -> Value {
        let mut line = String::new();
        reader.read_line(&mut line).expect("read reply");
        serde_json::from_str(&line).expect("reply JSON")
    };
    write_line(
        &mut stdin,
        &json!({
            "type": "send",
            "id": 99,
            "session": "media",
            "text": "x",
            "media": [{ "type": "text", "text": "duplicate" }]
        })
        .to_string(),
    );
    let rejected = read_reply(&mut reader);
    assert_eq!(rejected["type"], "error");
    assert!(
        rejected["message"]
            .as_str()
            .unwrap_or_default()
            .contains("media only accepts"),
        "{rejected}"
    );
    write_line(
        &mut stdin,
        &json!({
            "type": "send",
            "id": 1,
            "session": "media",
            "text": "see image",
            "media": [{ "type": "image", "mime_type": "image/png", "data": "aGVsbG8=" }]
        })
        .to_string(),
    );
    let mut done = Value::Null;
    while done["type"] != "done" {
        done = read_reply(&mut reader);
    }
    assert_eq!(done["text"], "media-ok");
    let export = {
        write_line(
            &mut stdin,
            &json!({ "type": "export", "id": 2, "session": "media" }).to_string(),
        );
        read_reply(&mut reader)
    };
    assert_eq!(export["type"], "export");
    let messages = export["messages"].as_array().expect("messages");
    assert_eq!(messages[0]["content"], "see image");
    assert_eq!(messages[0]["content_parts"][0]["type"], "image");
    drop(stdin);
    let status = child.wait().expect("wait serve");
    assert!(status.success());
    server.join().expect("provider");
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn cli_run_accepts_media_flags() {
    let home = temp_dir("cli-media");
    let extensions = home.join("extensions");
    fs::create_dir_all(&extensions).unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind provider");
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept provider");
        let request = read_request(&mut stream);
        let last = request["messages"]
            .as_array()
            .unwrap()
            .last()
            .expect("user message");
        let content = last["content"].as_array().expect("content blocks");
        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[0]["text"], "describe");
        assert_eq!(content[1]["type"], "image_url");
        assert!(
            content[1]["image_url"]["url"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
        let body =
            "data: {\"choices\":[{\"delta\":{\"content\":\"cli-media-ok\"}}]}\n\ndata: [DONE]\n\n";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}"
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
    });
    write_config(&home, port, &extensions);
    let image = home.join("sample.png");
    fs::write(&image, b"png-bytes").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_mote"))
        .args([
            "run",
            "--session",
            "cli-media",
            "--image",
            image.to_str().unwrap(),
            "describe",
        ])
        .env("MOTE_HOME", &home)
        .output()
        .expect("run mote");
    assert!(
        output.status.success(),
        "run failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("cli-media-ok"),
        "unexpected stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    server.join().expect("provider");
    let _ = fs::remove_dir_all(&home);
}
