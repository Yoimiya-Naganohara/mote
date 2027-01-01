use std::collections::HashMap;
use std::fs;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mote::config::McpServerConfig;
use mote::content::ContentBlock;
use mote::mcp::McpPool;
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

const FAKE_SERVER: &str = r#"
const fs = require('node:fs');
const readline = require('node:readline');
const rl = readline.createInterface({ input: process.stdin });
const log = process.argv[2];
let calls = 0;
rl.on('line', (line) => {
  let m;
  try { m = JSON.parse(line); } catch { return; }
  const reply = (result) => process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: m.id, result }) + '\n');
  if (m.method === 'initialize') {
    reply({ protocolVersion: '2025-11-25', capabilities: { tools: {} }, serverInfo: { name: 'fake', version: '0' } });
  } else if (m.method === 'notifications/initialized') {
  } else if (m.method === 'tools/list') {
    reply({ tools: [{ name: 'echo', description: 'Echo text', inputSchema: { type: 'object', properties: { text: { type: 'string' } } } }] });
  } else if (m.method === 'tools/call') {
    const text = String(m.params.arguments.text);
    if (log) fs.appendFileSync(log, text + '\n');
    if (text === 'crash') process.exit(1);
    calls += 1;
    if (text === 'hang') {
      // Intentionally do not reply until the client cancels/kills the session.
    } else if (text === 'env') {
      reply({ content: [{ type: 'text', text: `env:${process.env.MOTE_MCP_TEST_SECRET || 'missing'}` }] });
    } else if (text === 'image') {
      reply({ content: [{ type: 'text', text: 'image-result' }, { type: 'image', mimeType: 'image/png', data: 'aGVsbG8=' }] });
    } else if (text === 'progress') {
      if (m.params._meta && m.params._meta.progressToken) {
        process.stdout.write(JSON.stringify({ jsonrpc: '2.0', method: 'notifications/progress', params: { progressToken: m.params._meta.progressToken, progress: 1, total: 2, message: 'halfway' } }) + '\n');
      }
      reply({ content: [{ type: 'text', text: `progress-done:calls=${calls}` }] });
    } else if (text === 'fail') {
      reply({ isError: true, content: [{ type: 'text', text: 'tool exploded' }] });
    } else if (text === 'bad') {
      process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: m.id, error: { code: -32602, message: 'bad args' } }) + '\n');
    } else {
      reply({ content: [{ type: 'text', text: `echo:${m.params.arguments.text}:calls=${calls}` }] });
    }
  } else if (m.id !== undefined) {
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: m.id, error: { code: -32601, message: 'unknown' } }) + '\n');
  }
});
"#;

#[test]
fn mcp_pool_reuses_sessions_and_reconnects_after_failure() {
    if !node_available() {
        return;
    }
    unsafe {
        std::env::set_var("MOTE_MCP_TEST_SECRET", "super-secret");
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("mote-mcp-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let script = dir.join("fake.js");
    let log = dir.join("calls.log");
    fs::write(&script, FAKE_SERVER).unwrap();
    let server = McpServerConfig {
        name: String::from("fake"),
        command: String::from("node"),
        args: vec![
            script.to_string_lossy().into_owned(),
            log.to_string_lossy().into_owned(),
        ],
        env: HashMap::new(),
        inherit_env: Vec::new(),
        timeout_ms: Some(5000),
    };
    let pool = McpPool::new(vec![server]);
    let (tools, errors) = pool.discover_tools();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].registered_name, "mcp__fake__echo");
    assert!(tools[0].description.contains("MCP fake"));

    let first = pool
        .call_tool(&tools[0], &json!({ "text": "one" }))
        .expect("first call");
    assert_eq!(first, "echo:one:calls=1");
    let second = pool
        .call_tool(&tools[0], &json!({ "text": "two" }))
        .expect("second call");
    assert_eq!(second, "echo:two:calls=2");

    let tool_error = pool
        .call_tool(&tools[0], &json!({ "text": "fail" }))
        .expect_err("tool error");
    assert!(tool_error.contains("tool exploded"), "{tool_error}");
    let after_tool_error = pool
        .call_tool(&tools[0], &json!({ "text": "three" }))
        .expect("same session after tool error");
    assert_eq!(after_tool_error, "echo:three:calls=4");

    let rpc_error = pool
        .call_tool(&tools[0], &json!({ "text": "bad" }))
        .expect_err("RPC error");
    assert!(rpc_error.contains("-32602"), "{rpc_error}");
    let after_rpc_error = pool
        .call_tool(&tools[0], &json!({ "text": "four" }))
        .expect("same session after RPC error");
    assert_eq!(after_rpc_error, "echo:four:calls=6");

    let called = fs::read_to_string(&log).expect("calls log");
    let called: Vec<&str> = called.lines().collect();
    assert_eq!(called, vec!["one", "two", "fail", "three", "bad", "four"]);

    let mut progress = Vec::new();
    let progressed = pool
        .call_tool_with_progress(&tools[0], &json!({ "text": "progress" }), &mut |text| {
            progress.push(text.to_owned());
        })
        .expect("progress call");
    assert_eq!(progressed, "progress-done:calls=7");
    assert_eq!(progress, vec![String::from("halfway")]);

    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let cancelled = thread::scope(|scope| {
        let handle = scope.spawn(|| {
            pool.call_tool_cancellable(&tools[0], &json!({ "text": "hang" }), &mut |_| {}, &|| {
                flag.load(Ordering::SeqCst)
            })
        });
        thread::sleep(Duration::from_millis(200));
        cancel.store(true, Ordering::SeqCst);
        handle.join().expect("cancel thread")
    });
    assert_eq!(
        cancelled.expect_err("cancel should abort call"),
        "cancelled"
    );
    let after_cancel = pool
        .call_tool(&tools[0], &json!({ "text": "recovered" }))
        .expect("session reconnects after cancel");
    assert_eq!(after_cancel, "echo:recovered:calls=1");

    let env_value = pool
        .call_tool(&tools[0], &json!({ "text": "env" }))
        .expect("sanitized env call");
    assert_eq!(env_value, "env:missing");

    let image = pool
        .call_tool_content_cancellable(&tools[0], &json!({ "text": "image" }), &mut |_| {}, &|| {
            false
        })
        .expect("image content call");
    assert_eq!(image.text, "image-result");
    assert_eq!(image.media.len(), 1);
    let ContentBlock::Image {
        mime_type, data, ..
    } = &image.media[0]
    else {
        panic!("expected MCP image block");
    };
    assert_eq!(mime_type, "image/png");
    assert_eq!(data.as_deref(), Some("aGVsbG8="));

    let failed = pool.call_tool(&tools[0], &json!({ "text": "crash" }));
    assert!(failed.is_err(), "crash should fail: {failed:?}");
    let after = pool
        .call_tool(&tools[0], &json!({ "text": "again" }))
        .expect("reconnected call");
    assert_eq!(after, "echo:again:calls=1");

    unsafe {
        std::env::remove_var("MOTE_MCP_TEST_SECRET");
    }
    drop(pool);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mcp_pool_reaps_idle_sessions_lazily() {
    if !node_available() {
        return;
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("mote-mcp-idle-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let script = dir.join("fake.js");
    let log = dir.join("calls.log");
    fs::write(&script, FAKE_SERVER).unwrap();
    let server = McpServerConfig {
        name: String::from("fake"),
        command: String::from("node"),
        args: vec![
            script.to_string_lossy().into_owned(),
            log.to_string_lossy().into_owned(),
        ],
        env: HashMap::new(),
        inherit_env: Vec::new(),
        timeout_ms: Some(5000),
    };
    let pool =
        McpPool::new_with_idle_timeout(vec![server.clone()], Some(Duration::from_millis(150)));
    let (tools, errors) = pool.discover_tools();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        pool.call_tool(&tools[0], &json!({ "text": "one" }))
            .expect("first call"),
        "echo:one:calls=1"
    );
    assert_eq!(
        pool.call_tool(&tools[0], &json!({ "text": "two" }))
            .expect("second call"),
        "echo:two:calls=2"
    );
    thread::sleep(Duration::from_millis(300));
    assert_eq!(
        pool.call_tool(&tools[0], &json!({ "text": "three" }))
            .expect("reconnected after idle"),
        "echo:three:calls=1"
    );
    assert_eq!(
        pool.call_tool(&tools[0], &json!({ "text": "four" }))
            .expect("same session after reconnect"),
        "echo:four:calls=2"
    );
    drop(pool);

    let retained = McpPool::new_with_idle_timeout(vec![server], None);
    let (tools, errors) = retained.discover_tools();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        retained
            .call_tool(&tools[0], &json!({ "text": "alpha" }))
            .expect("first retained call"),
        "echo:alpha:calls=1"
    );
    thread::sleep(Duration::from_millis(200));
    assert_eq!(
        retained
            .call_tool(&tools[0], &json!({ "text": "beta" }))
            .expect("second retained call"),
        "echo:beta:calls=2"
    );
    drop(retained);
    let _ = fs::remove_dir_all(&dir);
}
