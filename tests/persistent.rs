use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;
use tiny_agent::manifest::parse_manifest;
use tiny_agent::tools::run_tool;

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
fn persistent_tool_reuses_one_worker_process() {
    if !node_available() {
        return;
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let worker = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join("echo-worker.js");
    let manifest = json!({
        "name": "echo_worker",
        "description": "test worker",
        "persistent": true,
        "command": "node",
        "args": [worker.to_string_lossy()],
        "parameters": { "type": "object", "properties": { "text": { "type": "string" } } }
    });
    let path = std::path::PathBuf::from(format!("test-worker-{nanos}.tool.json"));
    let manifest = parse_manifest(&manifest.to_string(), &path).expect("manifest");
    let first = run_tool(&manifest, &json!({ "text": "one" }), 5000).expect("first call");
    let second = run_tool(&manifest, &json!({ "text": "two" }), 5000).expect("second call");
    let pid = first
        .split("pid=")
        .nth(1)
        .and_then(|rest| rest.split(':').next())
        .expect("pid in first result");
    assert!(first.contains(":call=1"), "{first}");
    assert!(second.contains(":call=2"), "{second}");
    assert!(second.contains(&format!("pid={pid}")), "{second}");
}
