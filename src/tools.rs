use std::collections::HashSet;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::manifest::ToolManifest;

fn is_secret_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    [
        "KEY",
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "CREDENTIAL",
        "AUTH",
    ]
    .iter()
    .any(|part| upper.contains(part))
}

fn child_env(manifest: &ToolManifest) -> Vec<(String, String)> {
    let allowed: HashSet<String> = manifest
        .inherit_env
        .iter()
        .map(|name| name.trim().to_ascii_uppercase())
        .filter(|name| !name.is_empty())
        .collect();
    let mut env = Vec::new();
    for (key, value) in std::env::vars() {
        let upper = key.to_ascii_uppercase();
        if is_secret_name(&key) && !allowed.contains(&upper) {
            continue;
        }
        env.push((key, value));
    }
    for (key, value) in &manifest.env {
        env.push((key.clone(), value.clone()));
    }
    env
}

pub fn run_tool(
    manifest: &ToolManifest,
    arguments: &serde_json::Value,
    timeout_ms: u64,
) -> Result<String, String> {
    let mut command = Command::new(&manifest.command);
    command
        .args(&manifest.args)
        .env_clear()
        .envs(child_env(manifest))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = &manifest.cwd {
        command.current_dir(cwd);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("spawn `{}`: {error}", manifest.command))?;

    let payload = format!("{arguments}\n");
    if let Some(mut stdin) = child.stdin.take() {
        thread::spawn(move || {
            let _ = stdin.write_all(payload.as_bytes());
            let _ = stdin.flush();
        });
    }
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_handle = thread::spawn(move || read_all(stdout));
    let err_handle = thread::spawn(move || read_all(stderr));

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("wait for `{}`: {error}", manifest.command));
            }
        }
        if timeout_ms > 0 && Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "tool `{}` timed out after {timeout_ms} ms",
                manifest.name
            ));
        }
        thread::sleep(Duration::from_millis(10));
    };
    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();
    if !status.success() {
        let text = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        return Err(format!(
            "tool `{}` exited with {}: {text}",
            manifest.name,
            status.code().unwrap_or(-1)
        ));
    }
    Ok(stdout.trim_end().to_owned())
}

fn read_all<R: Read + Send + 'static>(pipe: Option<R>) -> String {
    let Some(mut pipe) = pipe else {
        return String::new();
    };
    let mut bytes = Vec::new();
    let _ = pipe.read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;
    use std::path::PathBuf;

    fn shell_manifest(command: &str, args: &[&str]) -> ToolManifest {
        ToolManifest {
            name: String::from("echo"),
            description: String::new(),
            parameters: json!({ "type": "object" }),
            command: command.to_owned(),
            args: args.iter().map(|item| (*item).to_owned()).collect(),
            env: HashMap::new(),
            inherit_env: Vec::new(),
            cwd: None,
            dangerous: false,
            path: PathBuf::new(),
        }
    }

    #[test]
    fn runs_a_simple_process_tool() {
        let manifest = if cfg!(windows) {
            shell_manifest("cmd", &["/C", "echo", "hello"])
        } else {
            shell_manifest("sh", &["-c", "echo hello"])
        };
        let result = run_tool(&manifest, &json!({}), 5000).expect("run tool");
        assert!(result.contains("hello"), "{result}");
    }

    #[test]
    fn child_env_strips_secret_variables() {
        let manifest = shell_manifest("x", &[]);
        let env = child_env(&manifest);
        let keys: HashSet<String> = env.into_iter().map(|(key, _)| key).collect();
        let secret = format!("TINY_AGENT_TEST_{}", std::process::id());
        // SAFETY: scoped test variable; no other thread reads it.
        unsafe {
            std::env::set_var(format!("{secret}_API_KEY"), "secret");
        }
        let keys2: HashSet<String> = child_env(&manifest)
            .into_iter()
            .map(|(key, _)| key)
            .collect();
        assert!(!keys.contains(&secret));
        assert!(!keys2.contains(&format!("{secret}_API_KEY")));
    }
}
