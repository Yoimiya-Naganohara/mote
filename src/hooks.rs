use std::collections::HashMap;
use std::path::Path;

use serde_json::{Value, json};

use crate::config::HookConfig;
use crate::tools::{child_env_for, run_process};

const DEFAULT_HOOK_TIMEOUT_MS: u64 = 5_000;

pub struct BeforeTurn {
    pub text: String,
    pub contexts: Vec<String>,
}

fn invoke(hook: &HookConfig, payload: &Value, home: &Path, session: &str) -> Option<Value> {
    let mut extra: HashMap<String, String> = hook.env.clone();
    extra.insert(
        String::from("MOTE_HOME"),
        home.to_string_lossy().into_owned(),
    );
    extra.insert(String::from("MOTE_SESSION"), session.to_owned());
    // Keep legacy hook/extension environment variables populated too.
    extra.insert(
        String::from("TINY_AGENT_HOME"),
        home.to_string_lossy().into_owned(),
    );
    extra.insert(String::from("TINY_AGENT_SESSION"), session.to_owned());
    let envs = child_env_for(&[], &extra);
    let timeout = hook.timeout_ms.unwrap_or(DEFAULT_HOOK_TIMEOUT_MS);
    let output = match run_process(
        &hook.command,
        &hook.args,
        envs,
        None,
        &format!("{payload}\n"),
        timeout,
    ) {
        Ok(output) => output,
        Err(error) => {
            eprintln!("warning: hook `{}` failed: {error}", hook.event);
            return None;
        }
    };
    if !output.status.success() {
        eprintln!(
            "warning: hook `{}` exited {}: {}",
            hook.event,
            output.status.code().unwrap_or(-1),
            output.stderr.trim()
        );
        return None;
    }
    let text = output.stdout.trim();
    if text.is_empty() {
        return None;
    }
    match serde_json::from_str::<Value>(text) {
        Ok(value) if value.is_object() => Some(value),
        _ => Some(json!({ "context": text, "result": text })),
    }
}

pub fn before_turn(hooks: &[HookConfig], home: &Path, session: &str, input: &str) -> BeforeTurn {
    let mut text = input.to_owned();
    let mut contexts = Vec::new();
    for hook in hooks.iter().filter(|hook| hook.event == "before_turn") {
        let payload = json!({
            "event": "before_turn",
            "session": session,
            "text": text,
        });
        let Some(output) = invoke(hook, &payload, home, session) else {
            continue;
        };
        if let Some(next) = output.get("text").and_then(Value::as_str)
            && !next.is_empty()
        {
            text = next.to_owned();
        }
        if let Some(context) = output.get("context").and_then(Value::as_str)
            && !context.trim().is_empty()
        {
            contexts.push(context.trim().to_owned());
        }
    }
    BeforeTurn { text, contexts }
}

pub fn after_tool(
    hooks: &[HookConfig],
    home: &Path,
    session: &str,
    tool: &str,
    arguments: &Value,
    result: String,
) -> String {
    let mut current = result;
    for hook in hooks.iter().filter(|hook| hook.event == "after_tool") {
        let payload = json!({
            "event": "after_tool",
            "session": session,
            "tool": tool,
            "arguments": arguments,
            "result": current,
        });
        let Some(output) = invoke(hook, &payload, home, session) else {
            continue;
        };
        if let Some(next) = output.get("result").and_then(Value::as_str) {
            current = next.to_owned();
        }
    }
    current
}

pub fn after_turn(hooks: &[HookConfig], home: &Path, session: &str, text: &str, answer: &str) {
    for hook in hooks.iter().filter(|hook| hook.event == "after_turn") {
        let payload = json!({
            "event": "after_turn",
            "session": session,
            "text": text,
            "answer": answer,
        });
        let _ = invoke(hook, &payload, home, session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell_hook(event: &str, output: &str) -> HookConfig {
        let (command, args) = if cfg!(windows) {
            (
                String::from("cmd"),
                vec![String::from("/C"), String::from("echo"), output.to_owned()],
            )
        } else {
            (
                String::from("sh"),
                vec![String::from("-c"), format!("echo {output}")],
            )
        };
        HookConfig {
            event: event.to_owned(),
            command,
            args,
            env: HashMap::new(),
            timeout_ms: Some(5000),
        }
    }

    #[test]
    fn before_turn_plain_output_becomes_context() {
        let hooks = vec![shell_hook("before_turn", "hook-context")];
        let result = before_turn(&hooks, Path::new("."), "s1", "hello");
        assert_eq!(result.text, "hello");
        assert_eq!(result.contexts, vec![String::from("hook-context")]);
    }

    #[test]
    fn failing_hooks_are_ignored_without_changing_input_or_result() {
        let missing = format!("mote-missing-hook-{}", std::process::id());
        let before = HookConfig {
            event: String::from("before_turn"),
            command: missing.clone(),
            args: Vec::new(),
            env: HashMap::new(),
            timeout_ms: Some(1000),
        };
        let result = before_turn(&[before], Path::new("."), "s1", "hello");
        assert_eq!(result.text, "hello");
        assert!(result.contexts.is_empty());

        let after = HookConfig {
            event: String::from("after_tool"),
            command: missing,
            args: Vec::new(),
            env: HashMap::new(),
            timeout_ms: Some(1000),
        };
        let output = after_tool(
            &[after],
            Path::new("."),
            "s1",
            "echo",
            &json!({}),
            String::from("original"),
        );
        assert_eq!(output, "original");
    }

    #[test]
    fn after_tool_plain_output_replaces_result() {
        let hooks = vec![shell_hook("after_tool", "redacted")];
        let result = after_tool(
            &hooks,
            Path::new("."),
            "s1",
            "echo",
            &json!({}),
            String::from("original"),
        );
        assert_eq!(result, "redacted");
    }
}
