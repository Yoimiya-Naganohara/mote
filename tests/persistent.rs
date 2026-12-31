use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mote::manifest::parse_manifest;
use mote::tools::{run_tool, run_tool_cancellable, run_tool_with_progress};
use serde_json::json;

fn node_available() -> bool {
    Command::new("node")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn unique(tag: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{tag}-{}-{nanos}", std::process::id())
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(unique(&format!("mote-persistent-{tag}")));
    fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn manifest_for(
    name: &str,
    script: &Path,
    manifest_path: &Path,
    extra_args: &[&str],
) -> mote::manifest::ToolManifest {
    let mut args = vec![script.to_string_lossy().into_owned()];
    args.extend(extra_args.iter().map(|value| (*value).to_owned()));
    let manifest = json!({
        "name": name,
        "description": "test worker",
        "persistent": true,
        "command": "node",
        "args": args,
        "parameters": { "type": "object", "properties": { "text": { "type": "string" } } }
    });
    parse_manifest(&manifest.to_string(), manifest_path).expect("manifest")
}

fn parse_worker_result(text: &str) -> (&str, &str) {
    let (label, rest) = text.split_once(":pid=").expect("label:pid=");
    let pid = rest.split(':').next().expect("pid");
    (label, pid)
}

#[test]
fn persistent_tool_reuses_one_worker_process() {
    if !node_available() {
        return;
    }
    let worker = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join("echo-worker.js");
    let manifest_path = PathBuf::from(format!("{}.tool.json", unique("test-worker")));
    let manifest = manifest_for("echo_worker", &worker, &manifest_path, &[]);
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

#[test]
fn persistent_tool_timeout_zero_means_no_timeout() {
    if !node_available() {
        return;
    }
    let worker = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join("echo-worker.js");
    let manifest_path = PathBuf::from(format!("{}.tool.json", unique("test-worker-zero")));
    let manifest = manifest_for("echo_worker", &worker, &manifest_path, &[]);
    let result = run_tool(&manifest, &json!({ "text": "zero" }), 0).expect("timeout 0 call");
    assert!(result.starts_with("zero:pid="), "{result}");
}

#[test]
fn persistent_tool_reloads_changed_script() {
    if !node_available() {
        return;
    }
    let dir = temp_dir("reload");
    let script = dir.join("worker.js");
    let manifest_path = dir.join("worker.tool.json");
    let write_worker = |label: &str| {
        let body = format!(
            "const readline = require('node:readline');\n\
             const rl = readline.createInterface({{ input: process.stdin }});\n\
             rl.on('line', () => process.stdout.write(JSON.stringify({{ result: `{label}:pid=${{process.pid}}` }}) + '\\n'));\n"
        );
        fs::write(&script, body).expect("write worker script");
    };
    write_worker("version-one");
    let manifest = manifest_for("reload_worker", &script, &manifest_path, &[]);
    let first = run_tool(&manifest, &json!({}), 5000).expect("first version");
    assert!(first.starts_with("version-one:pid="), "{first}");
    let (_, first_pid) = parse_worker_result(&first);

    write_worker("version-two-longer");
    let second = run_tool(&manifest, &json!({}), 5000).expect("second version");
    assert!(second.starts_with("version-two-longer:pid="), "{second}");
    let (_, second_pid) = parse_worker_result(&second);
    assert_ne!(first_pid, second_pid);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persistent_tool_cancellation_evicts_worker() {
    if !node_available() {
        return;
    }
    let dir = temp_dir("cancel");
    let script = dir.join("worker.js");
    let manifest_path = dir.join("worker.tool.json");
    fs::write(
        &script,
        "const readline = require('node:readline');\n\
         const rl = readline.createInterface({ input: process.stdin });\n\
         rl.on('line', () => {\n\
           setTimeout(() => process.stdout.write(JSON.stringify({ result: 'late' }) + '\\n'), 10000);\n\
         });\n",
    )
    .expect("write worker script");
    let manifest = manifest_for("slow_worker", &script, &manifest_path, &[]);
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let handle = std::thread::spawn(move || {
        run_tool_cancellable(&manifest, &json!({}), 30000, &mut |_| {}, &|| {
            flag.load(Ordering::SeqCst)
        })
    });
    std::thread::sleep(Duration::from_millis(200));
    cancel.store(true, Ordering::SeqCst);
    let started = Instant::now();
    let error = handle
        .join()
        .expect("cancel thread")
        .expect_err("call should be cancelled");
    assert_eq!(error, "cancelled");
    assert!(started.elapsed() < Duration::from_secs(5));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persistent_tool_streams_progress_lines_before_result() {
    if !node_available() {
        return;
    }
    let dir = temp_dir("progress");
    let script = dir.join("worker.js");
    let manifest_path = dir.join("worker.tool.json");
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
    .expect("write worker script");
    let manifest = manifest_for("progress_worker", &script, &manifest_path, &[]);
    let mut progress = Vec::new();
    let result = run_tool_with_progress(&manifest, &json!({}), 5000, &mut |text| {
        progress.push(text.to_owned());
    })
    .expect("progress worker");
    assert_eq!(result, "finished");
    assert_eq!(progress, vec!["step-1", "step-2"]);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persistent_tool_does_not_retry_tool_errors() {
    if !node_available() {
        return;
    }
    let dir = temp_dir("tool-error");
    let script = dir.join("worker.js");
    let log = dir.join("calls.log");
    let manifest_path = dir.join("worker.tool.json");
    fs::write(
        &script,
        "const fs = require('node:fs');\n\
         const readline = require('node:readline');\n\
         const rl = readline.createInterface({ input: process.stdin });\n\
         rl.on('line', () => {\n\
           fs.appendFileSync(process.argv[2], 'x\\n');\n\
           process.stdout.write(JSON.stringify({ error: 'bad-tool-input' }) + '\\n');\n\
         });\n",
    )
    .expect("write worker script");
    let manifest = manifest_for(
        "error_worker",
        &script,
        &manifest_path,
        &[&log.to_string_lossy()],
    );
    let error = run_tool(&manifest, &json!({}), 5000).expect_err("tool error");
    assert!(error.contains("bad-tool-input"), "{error}");
    let calls = fs::read_to_string(&log).expect("calls log");
    assert_eq!(calls.lines().count(), 1, "{calls:?}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn persistent_tool_retries_after_worker_transport_failure() {
    if !node_available() {
        return;
    }
    let dir = temp_dir("transport");
    let script = dir.join("worker.js");
    let marker = dir.join("started");
    let manifest_path = dir.join("worker.tool.json");
    fs::write(
        &script,
        "const fs = require('node:fs');\n\
         const readline = require('node:readline');\n\
         const marker = process.argv[2];\n\
         if (!fs.existsSync(marker)) {\n\
           fs.writeFileSync(marker, '1');\n\
           process.exit(0);\n\
         }\n\
         const rl = readline.createInterface({ input: process.stdin });\n\
         rl.on('line', () => process.stdout.write(JSON.stringify({ result: 'recovered' }) + '\\n'));\n",
    )
    .expect("write worker script");
    let manifest = manifest_for(
        "recovery_worker",
        &script,
        &manifest_path,
        &[&marker.to_string_lossy()],
    );
    let result = run_tool(&manifest, &json!({}), 5000).expect("recovered call");
    assert_eq!(result, "recovered");
    let _ = fs::remove_dir_all(&dir);
}
