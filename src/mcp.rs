use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::config::McpServerConfig;

const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const PROTOCOL_VERSION: &str = "2025-11-25";

pub struct McpSession {
    server: McpServerConfig,
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<Option<String>>,
    next_id: u64,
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
    fn connect(server: &McpServerConfig) -> Result<Self, String> {
        let mut command = Command::new(&server.command);
        command
            .args(&server.args)
            .envs(&server.env)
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
        session.request(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": { "name": "tiny-agent", "version": env!("CARGO_PKG_VERSION") }
            }),
        )?;
        session.notify("notifications/initialized")?;
        Ok(session)
    }

    fn notify(&mut self, method: &str) -> Result<(), String> {
        let message = json!({ "jsonrpc": "2.0", "method": method });
        writeln!(self.stdin, "{message}")
            .map_err(|error| format!("write MCP server `{}`: {error}", self.server.name))?;
        self.stdin
            .flush()
            .map_err(|error| format!("flush MCP server `{}`: {error}", self.server.name))
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let timeout =
            Duration::from_millis(self.server.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS).max(1));
        let deadline = Instant::now() + timeout;
        let id = self.next_id;
        self.next_id += 1;
        let message = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        writeln!(self.stdin, "{message}")
            .map_err(|error| format!("write MCP server `{}`: {error}", self.server.name))?;
        self.stdin
            .flush()
            .map_err(|error| format!("flush MCP server `{}`: {error}", self.server.name))?;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!(
                    "MCP server `{}` timed out waiting for `{method}`",
                    self.server.name
                ));
            }
            let line = match self
                .lines
                .recv_timeout(remaining.min(Duration::from_millis(100)))
            {
                Ok(Some(line)) => line,
                Ok(None) => {
                    return Err(format!("MCP server `{}` closed stdout", self.server.name));
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(format!("MCP server `{}` closed stdout", self.server.name));
                }
            };
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if value.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(error) = value.get("error") {
                    let code = error.get("code").and_then(Value::as_i64).unwrap_or(0);
                    let message = error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown error");
                    return Err(format!(
                        "MCP server `{}` error {code}: {message}",
                        self.server.name
                    ));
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

    fn list_tools(&mut self) -> Result<Vec<Value>, String> {
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        for _ in 0..50 {
            let params = match &cursor {
                Some(cursor) => json!({ "cursor": cursor }),
                None => json!({}),
            };
            let result = self.request("tools/list", params)?;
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

    fn call_tool(&mut self, name: &str, arguments: &Value) -> Result<String, String> {
        let result = self.request(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        )?;
        let text = content_text(&result);
        if result.get("isError").and_then(Value::as_bool) == Some(true) {
            return Err(format!("MCP tool `{name}` returned an error: {text}"));
        }
        if text.trim().is_empty() {
            Ok(result.to_string())
        } else {
            Ok(text)
        }
    }
}

fn content_text(result: &Value) -> String {
    let Some(blocks) = result.get("content").and_then(Value::as_array) else {
        return String::new();
    };
    let mut parts = Vec::new();
    for block in blocks {
        match block.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(text) = block.get("text").and_then(Value::as_str) {
                    parts.push(text.to_owned());
                }
            }
            Some(kind) => parts.push(format!("[{kind}]")),
            None => {}
        }
    }
    parts.join("\n")
}

#[derive(Clone, Debug)]
pub struct McpTool {
    pub registered_name: String,
    pub server: String,
    pub remote_name: String,
    pub description: String,
    pub parameters: Value,
}

impl McpTool {
    pub fn definition(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.registered_name,
                "description": self.description,
                "parameters": self.parameters,
            }
        })
    }
}

fn sanitize(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.') {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

/// Persistent MCP connections keyed by server name. A failed request drops the
/// cached session and reconnects once before returning the error.
pub struct McpPool {
    servers: Vec<McpServerConfig>,
    sessions: Mutex<HashMap<String, Arc<Mutex<McpSession>>>>,
}

impl McpPool {
    pub fn new(servers: Vec<McpServerConfig>) -> Self {
        Self {
            servers,
            sessions: Mutex::new(HashMap::new()),
        }
    }

    fn server(&self, name: &str) -> Option<&McpServerConfig> {
        self.servers.iter().find(|server| server.name == name)
    }

    fn session(&self, server: &McpServerConfig) -> Result<Arc<Mutex<McpSession>>, String> {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(session) = sessions.get(&server.name) {
            return Ok(session.clone());
        }
        let session = Arc::new(Mutex::new(McpSession::connect(server)?));
        sessions.insert(server.name.clone(), session.clone());
        Ok(session)
    }

    fn evict(&self, name: &str, target: &Arc<Mutex<McpSession>>) {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(current) = sessions.get(name)
            && Arc::ptr_eq(current, target)
        {
            sessions.remove(name);
        }
    }

    fn with_session<T>(
        &self,
        server: &McpServerConfig,
        mut operation: impl FnMut(&mut McpSession) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut last_error = String::new();
        for attempt in 0..2 {
            let session = self.session(server)?;
            let result = {
                let mut guard = session
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                operation(&mut guard)
            };
            match result {
                Ok(value) => return Ok(value),
                Err(error) if attempt == 0 => {
                    self.evict(&server.name, &session);
                    last_error = error;
                }
                Err(error) => return Err(error),
            }
        }
        Err(last_error)
    }

    pub fn discover_tools(&self) -> (Vec<McpTool>, Vec<String>) {
        let mut tools = BTreeMap::new();
        let mut errors = Vec::new();
        for server in &self.servers {
            match self.with_session(server, McpSession::list_tools) {
                Ok(list) => {
                    for tool in list {
                        let remote_name = tool
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned();
                        if remote_name.is_empty() {
                            continue;
                        }
                        let registered_name = format!(
                            "mcp__{}__{}",
                            sanitize(&server.name),
                            sanitize(&remote_name)
                        );
                        let description = format!(
                            "[MCP {}] {}",
                            server.name,
                            tool.get("description")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                        );
                        let parameters = tool
                            .get("inputSchema")
                            .cloned()
                            .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
                        tools.insert(
                            registered_name.clone(),
                            McpTool {
                                registered_name,
                                server: server.name.clone(),
                                remote_name,
                                description,
                                parameters,
                            },
                        );
                    }
                }
                Err(error) => errors.push(error),
            }
        }
        (tools.into_values().collect(), errors)
    }

    pub fn call_tool(&self, registered: &McpTool, arguments: &Value) -> Result<String, String> {
        let server = self
            .server(&registered.server)
            .ok_or_else(|| format!("MCP server `{}` is not configured", registered.server))?;
        let remote = registered.remote_name.clone();
        self.with_session(server, |session| session.call_tool(&remote, arguments))
    }
}
