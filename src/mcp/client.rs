use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::cancel::CANCELLED;
use crate::config::McpServerConfig;
use crate::content::ContentBlock;

const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const PROTOCOL_VERSION: &str = "2025-11-25";

pub(super) enum McpError {
    /// The connection or protocol framing failed; the session should be dropped.
    Transport(String),
    /// The server answered, but reported a JSON-RPC or tool-level error.
    Remote(String),
    /// The caller cancelled while waiting for the server.
    Cancelled,
}

impl McpError {
    pub(super) fn message(self) -> String {
        match self {
            Self::Transport(message) | Self::Remote(message) => message,
            Self::Cancelled => CANCELLED.to_owned(),
        }
    }
}

pub struct McpSession {
    server: McpServerConfig,
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<Option<String>>,
    next_id: u64,
}

/// Text and media content returned by an MCP tool call.
#[derive(Clone, Debug, Default)]
pub struct McpToolOutput {
    pub text: String,
    pub media: Vec<ContentBlock>,
}

impl McpToolOutput {
    pub fn display_text(&self) -> String {
        let mut parts = Vec::new();
        if !self.text.trim().is_empty() {
            parts.push(self.text.clone());
        }
        for block in &self.media {
            parts.push(match block {
                ContentBlock::Image { .. } => String::from("[image]"),
                ContentBlock::Audio { .. } => String::from("[audio]"),
                ContentBlock::File { .. } => String::from("[file]"),
                ContentBlock::Text { text } => text.clone(),
            });
        }
        parts.join("\n")
    }
}

impl Drop for McpSession {
    fn drop(&mut self) {
        let pid = self.child.id();
        #[cfg(windows)]
        {
            let _ = Command::new("taskkill")
                .args(["/T", "/F", "/PID", &pid.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        #[cfg(unix)]
        {
            // SAFETY: the server leads its own process group; stale pids are
            // rejected by the kernel.
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl McpSession {
    pub(super) fn connect(server: &McpServerConfig) -> Result<Self, String> {
        let envs = crate::tools::child_env_for(&server.inherit_env, &server.env);
        let mut command = Command::new(&server.command);
        command
            .args(&server.args)
            .env_clear()
            .envs(envs)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = command
            .spawn()
            .map_err(|error| format!("spawn MCP server `{}`: {error}", server.name))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| format!("MCP server `{}` has no stdin", server.name))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| format!("MCP server `{}` has no stdout", server.name))?;
        if let Some(mut stderr) = child.stderr.take() {
            thread::spawn(move || {
                let mut sink = [0u8; 1024];
                while stderr.read(&mut sink).is_ok() {}
            });
        }
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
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
        let mut session = Self {
            server: server.clone(),
            child,
            stdin,
            lines,
            next_id: 1,
        };
        session
            .request(
                "initialize",
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": { "name": "mote", "version": env!("CARGO_PKG_VERSION") }
                }),
                None,
                None,
            )
            .map_err(McpError::message)?;
        session
            .notify("notifications/initialized")
            .map_err(McpError::message)?;
        Ok(session)
    }

    fn notify(&mut self, method: &str) -> Result<(), McpError> {
        let message = json!({ "jsonrpc": "2.0", "method": method });
        writeln!(self.stdin, "{message}").map_err(|error| {
            McpError::Transport(format!("write MCP server `{}`: {error}", self.server.name))
        })?;
        self.stdin.flush().map_err(|error| {
            McpError::Transport(format!("flush MCP server `{}`: {error}", self.server.name))
        })
    }

    fn request(
        &mut self,
        method: &str,
        mut params: Value,
        mut on_progress: Option<&mut dyn FnMut(&str)>,
        should_cancel: Option<&dyn Fn() -> bool>,
    ) -> Result<Value, McpError> {
        if should_cancel.is_some_and(|is_cancelled| is_cancelled()) {
            return Err(McpError::Cancelled);
        }
        let default_timeout = crate::config::env_value("MCP_TIMEOUT_MS")
            .and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_TIMEOUT_MS);
        let timeout =
            Duration::from_millis(self.server.timeout_ms.unwrap_or(default_timeout).max(1));
        let deadline = Instant::now() + timeout;
        let id = self.next_id;
        self.next_id += 1;
        if on_progress.is_some()
            && let Some(object) = params.as_object_mut()
        {
            object.insert(
                String::from("_meta"),
                json!({ "progressToken": format!("mote-{id}") }),
            );
        }
        let message = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        writeln!(self.stdin, "{message}").map_err(|error| {
            McpError::Transport(format!("write MCP server `{}`: {error}", self.server.name))
        })?;
        self.stdin.flush().map_err(|error| {
            McpError::Transport(format!("flush MCP server `{}`: {error}", self.server.name))
        })?;
        loop {
            if should_cancel.is_some_and(|is_cancelled| is_cancelled()) {
                return Err(McpError::Cancelled);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(McpError::Transport(format!(
                    "MCP server `{}` timed out waiting for `{method}`",
                    self.server.name
                )));
            }
            if should_cancel.is_some_and(|is_cancelled| is_cancelled()) {
                return Err(McpError::Cancelled);
            }
            let line = match self
                .lines
                .recv_timeout(remaining.min(Duration::from_millis(100)))
            {
                Ok(Some(line)) => line,
                Ok(None) => {
                    return Err(McpError::Transport(format!(
                        "MCP server `{}` closed stdout",
                        self.server.name
                    )));
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(McpError::Transport(format!(
                        "MCP server `{}` closed stdout",
                        self.server.name
                    )));
                }
            };
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if value.get("method").and_then(Value::as_str) == Some("notifications/progress") {
                if let Some(callback) = on_progress.as_mut()
                    && let Some(text) = progress_text(value.get("params"))
                {
                    (**callback)(&text);
                }
                continue;
            }
            if value.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(error) = value.get("error") {
                    let code = error.get("code").and_then(Value::as_i64).unwrap_or(0);
                    let message = error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown error");
                    return Err(McpError::Remote(format!(
                        "MCP server `{}` error {code}: {message}",
                        self.server.name
                    )));
                }
                return Ok(value.get("result").cloned().unwrap_or(Value::Null));
            }
            if let (Some(other_id), Some(method)) =
                (value.get("id"), value.get("method").and_then(Value::as_str))
            {
                let response = json!({
                    "jsonrpc": "2.0",
                    "id": other_id,
                    "error": {
                        "code": -32601,
                        "message": format!("method `{method}` is not supported"),
                    },
                });
                let _ = writeln!(self.stdin, "{response}");
                let _ = self.stdin.flush();
            }
        }
    }

    pub(super) fn list_tools(&mut self) -> Result<Vec<Value>, McpError> {
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        for _ in 0..50 {
            let params = match &cursor {
                Some(cursor) => json!({ "cursor": cursor }),
                None => json!({}),
            };
            let result = self.request("tools/list", params, None, None)?;
            if let Some(list) = result.get("tools").and_then(Value::as_array) {
                tools.extend(list.iter().cloned());
            }
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::to_owned);
            match &cursor {
                Some(next) if seen.insert(next.clone()) => {}
                _ => break,
            }
        }
        Ok(tools)
    }

    pub(super) fn call_tool(
        &mut self,
        name: &str,
        arguments: &Value,
        on_progress: &mut dyn FnMut(&str),
        should_cancel: Option<&dyn Fn() -> bool>,
    ) -> Result<McpToolOutput, McpError> {
        let result = self.request(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
            Some(on_progress),
            should_cancel,
        )?;
        let mut output = content_output(&result);
        let text = output.display_text();
        if result.get("isError").and_then(Value::as_bool) == Some(true) {
            return Err(McpError::Remote(format!(
                "MCP tool `{name}` returned an error: {text}"
            )));
        }
        if text.trim().is_empty() {
            output.text = result.to_string();
        }
        Ok(output)
    }
}

fn progress_text(params: Option<&Value>) -> Option<String> {
    let params = params?;
    if let Some(message) = params
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|message| !message.is_empty())
    {
        return Some(message.to_owned());
    }
    let progress = params.get("progress")?;
    let progress = match progress {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    match params.get("total") {
        Some(total) => {
            let total = match total {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            Some(format!("{progress}/{total}"))
        }
        None => Some(progress),
    }
}

fn content_output(result: &Value) -> McpToolOutput {
    let Some(blocks) = result.get("content").and_then(Value::as_array) else {
        return McpToolOutput::default();
    };
    let mut output = McpToolOutput::default();
    let mut text_parts = Vec::new();
    for block in blocks {
        match block.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(text) = block.get("text").and_then(Value::as_str) {
                    text_parts.push(text.to_owned());
                }
            }
            Some("image") => {
                if let Some(data) = block.get("data").and_then(Value::as_str) {
                    let mime = block
                        .get("mimeType")
                        .and_then(Value::as_str)
                        .unwrap_or("image/png");
                    output.media.push(ContentBlock::image(mime, data));
                } else {
                    text_parts.push(String::from("[image]"));
                }
            }
            Some("audio") => {
                if let Some(data) = block.get("data").and_then(Value::as_str) {
                    let mime = block
                        .get("mimeType")
                        .and_then(Value::as_str)
                        .unwrap_or("audio/wav");
                    output.media.push(ContentBlock::audio(mime, data));
                } else {
                    text_parts.push(String::from("[audio]"));
                }
            }
            Some(kind) => text_parts.push(format!("[{kind}]")),
            None => {}
        }
    }
    output.text = text_parts.join("\n");
    output
}
