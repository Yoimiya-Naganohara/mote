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
fn devtools_persistent_worker_reads_writes_and_runs_shell() {
    if !node_available() {
        return;
    }
    let dir = temp_dir("devtools");
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join("devtools")
        .join("devtools.js");
    let file = dir.join("note.txt");
    let manifest_path = dir.join("devtools.tool.json");
    let write_manifest = manifest_for(
        "write_file",
        &script,
        &manifest_path,
        &["write_file", "--worker"],
    );
    let read_manifest = manifest_for(
        "read_file",
        &script,
        &manifest_path,
        &["read_file", "--worker"],
    );
    let sh_manifest = manifest_for("sh", &script, &manifest_path, &["sh", "--worker"]);

    let written = run_tool(
        &write_manifest,
        &json!({ "path": file.to_string_lossy(), "content": "one\ntwo\nthree\n" }),
        5000,
    )
    .expect("write_file");
    assert!(written.contains("\"ok\":true"), "{written}");
    let read = run_tool(
        &read_manifest,
        &json!({ "path": file.to_string_lossy(), "offset": 2, "limit": 2 }),
        5000,
    )
    .expect("read_file");
    assert_eq!(read, "two\nthree");
    // Call again on the same persistent worker to verify the NDJSON loop stays alive.
    let full = run_tool(
        &read_manifest,
        &json!({ "path": file.to_string_lossy() }),
        5000,
    )
    .expect("read_file again");
    assert_eq!(full, "one\ntwo\nthree\n");
    let image = dir.join("sample.png");
    fs::write(&image, b"png-bytes").expect("write image");
    let image_output = run_tool(
        &read_manifest,
        &json!({ "path": image.to_string_lossy() }),
        5000,
    )
    .expect("read_file image");
    assert!(image_output.contains("\"mote_content\""), "{image_output}");
    assert!(
        image_output.contains("\"mime_type\":\"image/png\""),
        "{image_output}"
    );
    assert!(
        image_output.contains("\"data\":\"cG5nLWJ5dGVz\""),
        "{image_output}"
    );
    let output = run_tool(
        &sh_manifest,
        &json!({ "command": "echo devtools-ok" }),
        20000,
    )
    .expect("sh");
    assert!(output.contains("devtools-ok"), "{output}");
    // Reuse the same shell on a second call.
    let again = run_tool(
        &sh_manifest,
        &json!({ "command": "echo devtools-again" }),
        20000,
    )
    .expect("sh again");
    assert!(again.contains("devtools-again"), "{again}");
    // cwd is applied per call.
    let pwd = run_tool(
        &sh_manifest,
        &json!({ "command": "node -e \"process.stdout.write(process.cwd())\"", "cwd": dir.to_string_lossy() }),
        20000,
    )
    .expect("sh cwd");
    let actual_cwd = fs::canonicalize(pwd.trim()).expect("canonical cwd");
    let expected_cwd = fs::canonicalize(&dir).expect("canonical dir");
    assert_eq!(actual_cwd, expected_cwd, "{pwd:?} vs {:?}", dir);
    // A failing command is an error and the worker recovers for the next call.
    let error = run_tool(
        &sh_manifest,
        &json!({ "command": "node -e \"process.exit(7)\"" }),
        20000,
    )
    .expect_err("nonzero exit");
    assert!(error.contains("code 7") || error.contains("7"), "{error}");
    let recovered = run_tool(
        &sh_manifest,
        &json!({ "command": "echo devtools-recovered" }),
        20000,
    )
    .expect("sh recovered");
    assert!(recovered.contains("devtools-recovered"), "{recovered}");
    // A timeout kills the shell and the next call starts a fresh one.
    let timeout = run_tool(
        &sh_manifest,
        &json!({ "command": "node -e \"setTimeout(() => {}, 5000)\"", "timeout_ms": 300 }),
        20000,
    )
    .expect_err("timeout");
    assert!(timeout.contains("timed out"), "{timeout}");
    let after_timeout = run_tool(
        &sh_manifest,
        &json!({ "command": "echo devtools-after-timeout" }),
        20000,
    )
    .expect("sh after timeout");
    assert!(
        after_timeout.contains("devtools-after-timeout"),
        "{after_timeout}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn memory_persistent_worker_remembers_searches_and_reuses_process() {
    if !node_available() {
        return;
    }
    let dir = temp_dir("memory");
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join("memory.js");
    let memory_file = dir.join("memory.json");
    let manifest_path = dir.join("memory.tool.json");
    let manifest = json!({
        "name": "memory",
        "description": "test memory",
        "persistent": true,
        "command": "node",
        "args": [script.to_string_lossy(), "--worker"],
        "env": { "MOTE_MEMORY_FILE": memory_file.to_string_lossy() },
        "parameters": {
            "type": "object",
            "properties": { "operation": { "type": "string" } },
            "required": ["operation"]
        }
    });
    let manifest = parse_manifest(&manifest.to_string(), &manifest_path).expect("manifest");
    let remembered = run_tool(
        &manifest,
        &json!({ "operation": "remember", "name": "color", "content": "blue" }),
        5000,
    )
    .expect("remember");
    assert!(remembered.contains("\"count\":1"), "{remembered}");
    let listed = run_tool(&manifest, &json!({ "operation": "list" }), 5000).expect("list");
    assert!(listed.contains("blue"), "{listed}");
    let searched = run_tool(
        &manifest,
        &json!({ "operation": "search", "query": "blue" }),
        5000,
    )
    .expect("search");
    assert!(searched.contains("color"), "{searched}");
    let error =
        run_tool(&manifest, &json!({ "operation": "bogus" }), 5000).expect_err("invalid operation");
    assert!(error.contains("operation must be"), "{error}");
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
