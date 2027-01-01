use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::client::{McpError, McpSession, McpToolOutput};
use crate::cancel::CANCELLED;
use crate::config::McpServerConfig;

const DEFAULT_IDLE_MS: u64 = 300_000;

struct PooledSession {
    session: Arc<Mutex<McpSession>>,
    last_used: Instant,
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

/// Persistent MCP connections keyed by server name. A transport failure drops
/// the cached session and reconnects once; server-reported errors are returned
/// without reconnecting or replaying the request.
pub struct McpPool {
    servers: Vec<McpServerConfig>,
    sessions: Mutex<HashMap<String, PooledSession>>,
    idle_timeout: Option<Duration>,
}

impl McpPool {
    pub fn new(servers: Vec<McpServerConfig>) -> Self {
        let idle_ms = crate::config::env_value("MCP_IDLE_MS")
            .and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_IDLE_MS);
        Self::new_with_idle_timeout(
            servers,
            (idle_ms > 0).then(|| Duration::from_millis(idle_ms)),
        )
    }

    pub fn new_with_idle_timeout(
        servers: Vec<McpServerConfig>,
        idle_timeout: Option<Duration>,
    ) -> Self {
        Self {
            servers,
            sessions: Mutex::new(HashMap::new()),
            idle_timeout,
        }
    }

    fn server(&self, name: &str) -> Option<&McpServerConfig> {
        self.servers.iter().find(|server| server.name == name)
    }

    fn reap_idle(&self, sessions: &mut HashMap<String, PooledSession>) {
        let Some(idle_timeout) = self.idle_timeout else {
            return;
        };
        let now = Instant::now();
        sessions.retain(|_, pooled| {
            let idle = now.saturating_duration_since(pooled.last_used) >= idle_timeout;
            let only_pool_holds_session = Arc::strong_count(&pooled.session) == 1;
            !(idle && only_pool_holds_session)
        });
    }

    fn session(&self, server: &McpServerConfig) -> Result<Arc<Mutex<McpSession>>, String> {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.reap_idle(&mut sessions);
        if let Some(pooled) = sessions.get_mut(&server.name) {
            pooled.last_used = Instant::now();
            return Ok(pooled.session.clone());
        }
        let session = Arc::new(Mutex::new(McpSession::connect(server)?));
        sessions.insert(
            server.name.clone(),
            PooledSession {
                session: session.clone(),
                last_used: Instant::now(),
            },
        );
        Ok(session)
    }

    fn touch(&self, name: &str, target: &Arc<Mutex<McpSession>>) {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(pooled) = sessions.get_mut(name)
            && Arc::ptr_eq(&pooled.session, target)
        {
            pooled.last_used = Instant::now();
        }
    }

    fn evict(&self, name: &str, target: &Arc<Mutex<McpSession>>) {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(current) = sessions.get(name)
            && Arc::ptr_eq(&current.session, target)
        {
            sessions.remove(name);
        }
    }

    fn with_session<T>(
        &self,
        server: &McpServerConfig,
        mut operation: impl FnMut(&mut McpSession) -> Result<T, McpError>,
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
            self.touch(&server.name, &session);
            match result {
                Ok(value) => return Ok(value),
                Err(McpError::Cancelled) => {
                    self.evict(&server.name, &session);
                    return Err(CANCELLED.to_owned());
                }
                Err(McpError::Remote(message)) => return Err(message),
                Err(McpError::Transport(error)) if attempt == 0 => {
                    self.evict(&server.name, &session);
                    last_error = error;
                }
                Err(McpError::Transport(error)) => return Err(error),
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
        self.call_tool_cancellable(registered, arguments, &mut |_| {}, &|| false)
    }

    pub fn call_tool_with_progress(
        &self,
        registered: &McpTool,
        arguments: &Value,
        on_progress: &mut dyn FnMut(&str),
    ) -> Result<String, String> {
        self.call_tool_cancellable(registered, arguments, on_progress, &|| false)
    }

    pub fn call_tool_cancellable(
        &self,
        registered: &McpTool,
        arguments: &Value,
        on_progress: &mut dyn FnMut(&str),
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<String, String> {
        self.call_tool_content_cancellable(registered, arguments, on_progress, should_cancel)
            .map(|output| output.display_text())
    }

    pub fn call_tool_content_cancellable(
        &self,
        registered: &McpTool,
        arguments: &Value,
        on_progress: &mut dyn FnMut(&str),
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<McpToolOutput, String> {
        let server = self
            .server(&registered.server)
            .ok_or_else(|| format!("MCP server `{}` is not configured", registered.server))?;
        let remote = registered.remote_name.clone();
        self.with_session(server, |session| {
            session.call_tool(&remote, arguments, on_progress, Some(should_cancel))
        })
    }
}
