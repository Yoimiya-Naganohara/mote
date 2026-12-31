use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{ChatResult, retry_delay_ms};
use crate::cancel::CANCELLED;
use crate::config::ProviderProcessConfig;
use crate::store::ToolCall;
use crate::tools::{child_env_for, kill_tree};

pub struct ProcessProvider {
    pub command: String,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    pub inherit_env: Vec<String>,
    pub timeout_ms: u64,
    pub max_retries: usize,
}

impl ProcessProvider {
    pub fn from_config(
        config: &ProviderProcessConfig,
        timeout_ms: u64,
        max_retries: usize,
    ) -> Self {
        Self {
            command: config.command.clone(),
            args: config.args.clone(),
            env: config.env.clone(),
            inherit_env: config.inherit_env.clone(),
            timeout_ms,
            max_retries,
        }
    }

    pub fn stream_chat(
        &self,
        model: &str,
        messages: &[Value],
        tools: &[Value],
        on_text: impl FnMut(&str),
    ) -> Result<ChatResult, String> {
        self.stream_chat_cancellable(model, messages, tools, on_text, || false)
    }

    pub fn stream_chat_cancellable(
        &self,
        model: &str,
        messages: &[Value],
        tools: &[Value],
        mut on_text: impl FnMut(&str),
        should_cancel: impl Fn() -> bool,
    ) -> Result<ChatResult, String> {
        let request = json!({
            "model": model,
            "messages": messages,
            "tools": tools,
            "stream": true,
        })
        .to_string();
        let envs = child_env_for(&self.inherit_env, &self.env);
        let attempts = self.max_retries.saturating_add(1);
        let mut last_error = String::new();
        for attempt in 0..attempts {
            if should_cancel() {
                return Err(CANCELLED.to_owned());
            }
            let mut emitted = false;
            let result = self.stream_once(
                &request,
                &envs,
                &mut |text| {
                    emitted = true;
                    on_text(text);
                },
                &should_cancel,
            );
            match result {
                Ok(result) => return Ok(result),
                Err(error) => {
                    if error == CANCELLED || should_cancel() {
                        return Err(CANCELLED.to_owned());
                    }
                    last_error = error;
                    if emitted || attempt + 1 >= attempts {
                        return Err(last_error);
                    }
                    std::thread::sleep(Duration::from_millis(retry_delay_ms(attempt)));
                }
            }
        }
        Err(last_error)
    }

    fn stream_once(
        &self,
        request: &str,
        envs: &[(String, String)],
        on_text: &mut dyn FnMut(&str),
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<ChatResult, String> {
        if should_cancel() {
            return Err(CANCELLED.to_owned());
        }
        let mut builder = Command::new(&self.command);
        builder
            .args(&self.args)
            .env_clear()
            .envs(envs.to_vec())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            builder.process_group(0);
        }
        let mut child = builder
            .spawn()
            .map_err(|error| format!("provider process: spawn `{}`: {error}", self.command))?;
        if let Some(mut stdin) = child.stdin.take() {
            let payload = format!("{request}\n");
            std::thread::spawn(move || {
                let _ = stdin.write_all(payload.as_bytes());
                let _ = stdin.flush();
            });
        }
        let stderr = child.stderr.take();
        let stderr_handle = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = stderr {
                let _ = pipe.read_to_end(&mut bytes);
            }
            String::from_utf8_lossy(&bytes).into_owned()
        });
        let (tx, lines) = mpsc::channel();
        if let Some(stdout) = child.stdout.take() {
            std::thread::spawn(move || {
                let reader = BufReader::new(stdout);
                for line in reader.lines() {
                    match line {
                        Ok(line) => {
                            if tx.send(Some(line)).is_err() {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                let _ = tx.send(None);
            });
        } else {
            let _ = tx.send(None);
        }
        let timeout_ms = self.timeout_ms;
        let deadline = (timeout_ms > 0).then(|| Instant::now() + Duration::from_millis(timeout_ms));
        let mut result = ChatResult::default();
        'read: loop {
            if should_cancel() {
                kill_tree(&mut child);
                return Err(CANCELLED.to_owned());
            }
            let wait = match deadline {
                Some(deadline) => deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(50)),
                None => Duration::from_millis(50),
            };
            let next = match deadline {
                Some(deadline) => {
                    if deadline.saturating_duration_since(Instant::now()).is_zero() {
                        kill_tree(&mut child);
                        return Err(format!("provider process timed out after {timeout_ms} ms"));
                    }
                    match lines.recv_timeout(wait) {
                        Ok(line) => line,
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => None,
                    }
                }
                None => match lines.recv_timeout(wait) {
                    Ok(line) => line,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => None,
                },
            };
            let Some(line) = next else {
                break 'read;
            };
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let value: Value = match serde_json::from_str(line) {
                Ok(value) => value,
                Err(error) => {
                    kill_tree(&mut child);
                    return Err(format!("provider process event: {error}: {line}"));
                }
            };
            match value
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default()
            {
                "text_delta" | "text" => {
                    if let Some(text) = value.get("text").and_then(Value::as_str) {
                        result.text.push_str(text);
                        on_text(text);
                    }
                }
                "tool_call" => {
                    let id = value
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    let name = value
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    let arguments = match value.get("arguments") {
                        Some(Value::String(text)) => text.clone(),
                        Some(other) => other.to_string(),
                        None => String::from("{}"),
                    };
                    result.tool_calls.push(ToolCall {
                        id,
                        name,
                        arguments,
                    });
                }
                "error" => {
                    let message = value
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("provider process error");
                    kill_tree(&mut child);
                    return Err(format!("provider process error: {message}"));
                }
                "done" => break 'read,
                _ => {}
            }
        }
        let status = loop {
            if should_cancel() {
                kill_tree(&mut child);
                return Err(CANCELLED.to_owned());
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                        kill_tree(&mut child);
                        return Err(format!("provider process timed out after {timeout_ms} ms"));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => {
                    kill_tree(&mut child);
                    return Err(format!("provider process wait: {error}"));
                }
            }
        };
        let stderr = stderr_handle.join().unwrap_or_default();
        if !status.success() {
            let detail = stderr.trim();
            return Err(format!(
                "provider process exited {}: {detail}",
                status.code().unwrap_or(-1)
            ));
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_provider_reads_ndjson_events() {
        let (command, args) = if cfg!(windows) {
            (
                String::from("powershell.exe"),
                vec![
                    String::from("-NoProfile"),
                    String::from("-Command"),
                    String::from(
                        "Write-Output '{\"type\":\"text_delta\",\"text\":\"ok\"}'; Write-Output '{\"type\":\"done\"}'",
                    ),
                ],
            )
        } else {
            (
                String::from("sh"),
                vec![
                    String::from("-c"),
                    String::from(
                        "printf '%s\\n' '{\"type\":\"text_delta\",\"text\":\"ok\"}' '{\"type\":\"done\"}'",
                    ),
                ],
            )
        };
        let provider = ProcessProvider {
            command,
            args,
            env: HashMap::new(),
            inherit_env: Vec::new(),
            timeout_ms: 20000,
            max_retries: 0,
        };
        let mut text = String::new();
        let result = provider
            .stream_chat("test", &[], &[], |delta| text.push_str(delta))
            .expect("process provider");
        assert_eq!(text, "ok");
        assert_eq!(result.text, "ok");
    }

    #[test]
    fn process_provider_streams_text_before_process_exit() {
        let (command, args) = if cfg!(windows) {
            (
                String::from("powershell.exe"),
                vec![
                    String::from("-NoProfile"),
                    String::from("-Command"),
                    String::from(
                        "Write-Output '{\"type\":\"text_delta\",\"text\":\"early\"}'; Start-Sleep -Milliseconds 1200; Write-Output '{\"type\":\"done\"}'",
                    ),
                ],
            )
        } else {
            (
                String::from("sh"),
                vec![
                    String::from("-c"),
                    String::from(
                        "printf '%s\\n' '{\"type\":\"text_delta\",\"text\":\"early\"}'; sleep 1.2; printf '%s\\n' '{\"type\":\"done\"}'",
                    ),
                ],
            )
        };
        let provider = ProcessProvider {
            command,
            args,
            env: HashMap::new(),
            inherit_env: Vec::new(),
            timeout_ms: 20000,
            max_retries: 0,
        };
        let started = Instant::now();
        let mut first_delta_at = None;
        let mut text = String::new();
        let result = provider
            .stream_chat("test", &[], &[], |delta| {
                if first_delta_at.is_none() {
                    first_delta_at = Some(started.elapsed());
                }
                text.push_str(delta);
            })
            .expect("streaming provider");
        let elapsed = started.elapsed();
        assert_eq!(text, "early");
        assert_eq!(result.text, "early");
        let first_delta_at = first_delta_at.expect("text callback");
        assert!(
            elapsed.saturating_sub(first_delta_at) >= Duration::from_millis(700),
            "text did not arrive well before process exit: first={first_delta_at:?} total={elapsed:?}"
        );
        assert!(
            elapsed >= Duration::from_millis(1000),
            "provider should wait for process exit: {elapsed:?}"
        );
    }

    #[test]
    fn process_provider_reports_error_events_and_timeouts() {
        let (command, args) = if cfg!(windows) {
            (
                String::from("powershell.exe"),
                vec![
                    String::from("-NoProfile"),
                    String::from("-Command"),
                    String::from(
                        "Write-Output '{\"type\":\"error\",\"message\":\"bad-provider\"}'",
                    ),
                ],
            )
        } else {
            (
                String::from("sh"),
                vec![
                    String::from("-c"),
                    String::from(
                        "printf '%s\\n' '{\"type\":\"error\",\"message\":\"bad-provider\"}'",
                    ),
                ],
            )
        };
        let provider = ProcessProvider {
            command,
            args,
            env: HashMap::new(),
            inherit_env: Vec::new(),
            timeout_ms: 20000,
            max_retries: 0,
        };
        let error = provider
            .stream_chat("test", &[], &[], |_| {})
            .expect_err("error event");
        assert!(error.contains("bad-provider"), "{error}");

        let (command, args) = if cfg!(windows) {
            (
                String::from("powershell.exe"),
                vec![
                    String::from("-NoProfile"),
                    String::from("-Command"),
                    String::from("Start-Sleep -Seconds 20"),
                ],
            )
        } else {
            (
                String::from("sh"),
                vec![String::from("-c"), String::from("sleep 20")],
            )
        };
        let provider = ProcessProvider {
            command,
            args,
            env: HashMap::new(),
            inherit_env: Vec::new(),
            timeout_ms: 150,
            max_retries: 0,
        };
        let started = Instant::now();
        let error = provider
            .stream_chat("test", &[], &[], |_| {})
            .expect_err("timeout");
        assert!(error.contains("timed out"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
