use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::client::{McpError, McpSession};
use crate::cancel::CANCELLED;
use crate::config::McpServerConfig;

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
        let server = self
            .server(&registered.server)
            .ok_or_else(|| format!("MCP server `{}` is not configured", registered.server))?;
        let remote = registered.remote_name.clone();
        self.with_session(server, |session| {
            session.call_tool(&remote, arguments, on_progress, Some(should_cancel))
        })
    }
}
