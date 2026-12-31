//! Extra integration tests exercising the public API of the core modules.

use std::collections::HashMap;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use mote::config::{Config, HookConfig};
use mote::hooks;
use mote::manifest::parse_manifest;
use mote::provider::parse_sse_stream;
use mote::store::SessionStore;
use mote::tools::run_process;
use serde_json::json;

static HOOK_SEQ: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mote-core-extra-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

/// Build a hook that prints exactly `output` on stdout.
///
/// The payload is stored in a file and echoed via `type`/`cat` so that no
/// shell quoting rules (notably `cmd`'s handling of `"`) can alter it.
fn echo_hook(dir: &Path, event: &str, output: &str) -> HookConfig {
    let seq = HOOK_SEQ.fetch_add(1, Ordering::SeqCst);
    let file = dir.join(format!("hook-{seq}.txt"));
    fs::write(&file, output).expect("write hook output file");
    let path = file.to_string_lossy().into_owned();
    let (command, args) = if cfg!(windows) {
        (
            String::from("cmd"),
            vec![String::from("/C"), String::from("type"), path],
        )
    } else {
        (
            String::from("sh"),
            vec![String::from("-c"), format!("cat '{path}'")],
        )
    };
    HookConfig {
        event: event.to_owned(),
        command,
        args,
        env: HashMap::new(),
        timeout_ms: Some(10_000),
    }
}

#[test]
fn config_load_from_handles_bom_default_extensions_and_cleans_api_key() {
    // The loader also consults MOTE_* (and legacy TINY_AGENT_*) env vars;
    // clear the ones that could shadow values from config.json.
    for prefix in ["MOTE", "TINY_AGENT"] {
        for suffix in [
            "HOME",
            "BASE_URL",
            "MODEL",
            "API_KEY_ENV",
            "API_KEY",
            "SYSTEM",
            "EXTENSIONS",
            "HEADERS",
            "REQUEST_TIMEOUT_MS",
            "MAX_RETRIES",
            "MAX_CONTEXT_MESSAGES",
            "LAZY_TOOLS",
        ] {
            // SAFETY: this is the only test in this binary that touches these
            // variables, and no test concurrently reads them.
            unsafe { std::env::remove_var(format!("{prefix}_{suffix}")) };
        }
    }

    let home = temp_dir("config");
    let raw = json!({
        "model": "bom-model",
        "api_key": "  \"sk-from-file\"  ",
    });
    // Write the JSON prefixed with a UTF-8 BOM.
    let text = format!("\u{feff}{}", serde_json::to_string(&raw).unwrap());
    fs::write(Config::config_file(&home), text).expect("write config.json");

    let config = Config::load_from(&home).expect("load_from with BOM");

    assert_eq!(config.model, "bom-model", "BOM must not break parsing");
    assert_eq!(
        config.extensions,
        vec![home.join("extensions").to_string_lossy().into_owned()],
        "default extensions dir should be <home>/extensions"
    );
    assert_eq!(
        config.api_key().as_str(),
        "sk-from-file",
        "surrounding quotes/whitespace must be stripped from api_key"
    );

    // Legacy TINY_AGENT_* env vars remain accepted; MOTE_* wins when both exist.
    unsafe { std::env::set_var("TINY_AGENT_MODEL", "legacy-model") };
    let legacy = Config::load_from(&home).expect("legacy env fallback");
    assert_eq!(legacy.model, "legacy-model");
    unsafe { std::env::set_var("MOTE_MODEL", "new-model") };
    let preferred = Config::load_from(&home).expect("new env precedence");
    assert_eq!(preferred.model, "new-model");
    unsafe {
        std::env::remove_var("MOTE_MODEL");
        std::env::remove_var("TINY_AGENT_MODEL");
    }

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn before_turn_replaces_text_and_collects_context_from_json() {
    let home = temp_dir("before-json");
    let hook = echo_hook(
        &home,
        "before_turn",
        r#"{"context":"ctx","text":"changed"}"#,
    );
    let result = hooks::before_turn(&[hook], &home, "s1", "original");

    assert_eq!(result.text, "changed");
    assert_eq!(result.contexts, vec![String::from("ctx")]);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn before_turn_plain_output_only_adds_context() {
    let home = temp_dir("before-plain");
    let hook = echo_hook(&home, "before_turn", "plain-context");
    let result = hooks::before_turn(&[hook], &home, "s1", "original");

    assert_eq!(result.text, "original", "plain output must not change text");
    assert_eq!(result.contexts, vec![String::from("plain-context")]);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn after_tool_json_and_plain_outputs_replace_result() {
    let home = temp_dir("after-tool");

    let json_hook = echo_hook(&home, "after_tool", r#"{"result":"new"}"#);
    let replaced = hooks::after_tool(
        &[json_hook],
        &home,
        "s1",
        "echo",
        &json!({"a": 1}),
        String::from("old"),
    );
    assert_eq!(replaced, "new");

    let plain_hook = echo_hook(&home, "after_tool", "plain-result");
    let replaced = hooks::after_tool(
        &[plain_hook],
        &home,
        "s1",
        "echo",
        &json!({"a": 1}),
        String::from("old"),
    );
    assert_eq!(replaced, "plain-result");

    // Hooks registered for a different event must not touch the result.
    let other = echo_hook(&home, "before_turn", "ignored");
    let untouched = hooks::after_tool(
        &[other],
        &home,
        "s1",
        "echo",
        &json!({}),
        String::from("old"),
    );
    assert_eq!(untouched, "old");

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn parse_manifest_rejects_reserved_name_bad_parameters_and_invalid_json() {
    let path = Path::new("test.tool.json");

    let reserved = json!({"name": "job", "command": "echo", "description": "reserved"}).to_string();
    let error = parse_manifest(&reserved, path).expect_err("reserved name must be rejected");
    assert!(
        error.contains("reserved"),
        "unexpected error for reserved name: {error}"
    );

    let bad_params =
        json!({"name": "ok_tool", "command": "echo", "parameters": [1, 2, 3]}).to_string();
    let error = parse_manifest(&bad_params, path).expect_err("array parameters must be rejected");
    assert!(
        error.contains("parameters"),
        "unexpected error for bad parameters: {error}"
    );

    let error = parse_manifest("{ not json", path).expect_err("invalid JSON must be rejected");
    assert!(
        error.contains("parse manifest"),
        "unexpected error for invalid JSON: {error}"
    );

    // A well-formed manifest still parses.
    let good = json!({"name": "ok_tool", "command": "echo", "description": "fine"}).to_string();
    let manifest = parse_manifest(&good, path).expect("valid manifest should parse");
    assert_eq!(manifest.name, "ok_tool");
    assert_eq!(manifest.command, "echo");
    assert_eq!(manifest.path, path);
}

#[test]
fn session_store_validate_id_rejects_traversal_and_empty_ids() {
    assert!(
        SessionStore::validate_id("../escape").is_err(),
        "`../escape` must be rejected"
    );
    assert!(
        SessionStore::validate_id("").is_err(),
        "empty session id must be rejected"
    );
    assert!(SessionStore::validate_id("ok-id_1.2").is_ok());

    let home = temp_dir("store");
    let store = SessionStore::new(&home);
    assert!(store.path("../escape").is_err());
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn parse_sse_stream_reports_error_events_and_invalid_json() {
    let error_stream = "data: {\"error\":{\"message\":\"boom\"}}\n\n";
    let mut chunks: Vec<String> = Vec::new();
    let result = parse_sse_stream(Cursor::new(error_stream.as_bytes()), &mut |text: &str| {
        chunks.push(text.to_owned())
    });
    let error = result.expect_err("data: {error:...} must surface as an error");
    assert!(
        error.contains("boom"),
        "unexpected stream error message: {error}"
    );

    let broken_stream = "data: {not json}\n\n";
    let result = parse_sse_stream(Cursor::new(broken_stream.as_bytes()), &mut |_: &str| {});
    let error = result.expect_err("invalid JSON payload must surface as an error");
    assert!(
        error.contains("parse SSE event"),
        "unexpected parse error message: {error}"
    );

    // Sanity check: a valid stream still streams text out.
    let ok_stream = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"hel\"}}]}\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n",
        "data: [DONE]\n"
    );
    let mut seen: Vec<String> = Vec::new();
    let parsed = parse_sse_stream(Cursor::new(ok_stream.as_bytes()), &mut |text: &str| {
        seen.push(text.to_owned())
    })
    .expect("valid stream should parse");
    assert_eq!(parsed.text, "hello");
    assert_eq!(seen, vec![String::from("hel"), String::from("lo")]);
}

#[test]
fn run_process_captures_stdout_and_stderr() {
    let (command, args) = if cfg!(windows) {
        (
            "cmd",
            vec![
                String::from("/C"),
                String::from("echo out-line & echo err-line 1>&2"),
            ],
        )
    } else {
        (
            "sh",
            vec![
                String::from("-c"),
                String::from("echo out-line; echo err-line 1>&2"),
            ],
        )
    };

    let output =
        run_process(command, &args, Vec::new(), None, "", 20_000).expect("run_process should work");

    assert!(output.status.success(), "process should exit 0");
    assert!(
        output.stdout.contains("out-line"),
        "stdout was: {:?}",
        output.stdout
    );
    assert!(
        output.stderr.contains("err-line"),
        "stderr was: {:?}",
        output.stderr
    );
}
