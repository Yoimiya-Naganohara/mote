use std::path::PathBuf;

use serde_json::{Value, json};

use crate::config::Config;
use crate::job;
use crate::manifest::ToolSet;
use crate::mcp::{self, McpTool};
use crate::provider::{Provider, stream_chat};
use crate::store::{SessionStore, StoredMessage, ToolCall as StoredToolCall};
use crate::tools::run_tool;

#[derive(Clone, Debug)]
pub enum AgentEvent {
    TextDelta(String),
    ToolCall { name: String, arguments: Value },
    ToolResult { name: String, text: String },
}

pub trait EventSink {
    fn event(&mut self, event: AgentEvent);
}

pub struct NullSink;
impl EventSink for NullSink {
    fn event(&mut self, _event: AgentEvent) {}
}

pub struct Agent {
    config: Config,
    home: PathBuf,
    store: SessionStore,
    manifests: ToolSet,
    mcp_servers: Vec<crate::config::McpServerConfig>,
    mcp_tools: Vec<McpTool>,
}

impl Agent {
    pub fn new(config: Config, home: PathBuf) -> Result<Self, String> {
        let extension_dirs = config.extension_paths(&home);
        let manifests = ToolSet::load(&extension_dirs)?;
        let mcp_servers = config.mcp_servers.clone();
        let (mcp_tools, errors) = mcp::discover_tools(&mcp_servers);
        for error in errors {
            eprintln!("warning: {error}");
        }
        let store = SessionStore::new(&home);
        Ok(Self {
            config,
            home,
            store,
            manifests,
            mcp_servers,
            mcp_tools,
        })
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn home(&self) -> &std::path::Path {
        &self.home
    }

    pub fn store(&self) -> &SessionStore {
        &self.store
    }

    pub fn manifests(&self) -> &ToolSet {
        &self.manifests
    }

    pub fn mcp_tools(&self) -> &[McpTool] {
        &self.mcp_tools
    }

    fn tool_definitions(&self) -> Vec<Value> {
        let mut definitions = self.manifests.definitions();
        definitions.extend(self.mcp_tools.iter().map(McpTool::definition));
        definitions.push(job::job_tool_definition());
        definitions
    }

    pub fn run_turn(
        &self,
        session: &str,
        input: &str,
        sink: &mut dyn EventSink,
    ) -> Result<String, String> {
        let mut messages = self.store.load(session)?;
        let user = StoredMessage::user(input);
        self.store.append(session, &user)?;
        messages.push(user);

        let mut api_messages: Vec<Value> = Vec::new();
        if !self.config.system.trim().is_empty() {
            api_messages.push(json!({ "role": "system", "content": self.config.system }));
        }
        for message in &messages {
            api_messages.push(stored_to_api(message));
        }

        let provider = Provider {
            base_url: self.config.base_url.clone(),
            api_key: self.config.api_key(),
            model: self.config.model.clone(),
        };
        let tools = self.tool_definitions();
        let max_rounds = self.config.max_tool_rounds.max(1);

        for _ in 0..max_rounds {
            let result = stream_chat(&provider, &api_messages, &tools, |delta| {
                sink.event(AgentEvent::TextDelta(delta.to_owned()));
            })?;
            let assistant = StoredMessage::assistant(
                if result.text.is_empty() {
                    None
                } else {
                    Some(result.text.clone())
                },
                result.tool_calls.clone(),
            );
            self.store.append(session, &assistant)?;
            api_messages.push(stored_to_api(&assistant));
            if result.tool_calls.is_empty() {
                return Ok(result.text);
            }
            for (index, call) in result.tool_calls.iter().enumerate() {
                let call_id = if call.id.is_empty() {
                    format!("call_{index}")
                } else {
                    call.id.clone()
                };
                let arguments = match serde_json::from_str::<Value>(&call.arguments) {
                    Ok(value) => value,
                    Err(error) => {
                        let text = format!("tool error: invalid arguments JSON: {error}");
                        sink.event(AgentEvent::ToolCall {
                            name: call.name.clone(),
                            arguments: json!({ "raw": call.arguments }),
                        });
                        sink.event(AgentEvent::ToolResult {
                            name: call.name.clone(),
                            text: text.clone(),
                        });
                        let tool_message = StoredMessage::tool(&call_id, &call.name, text);
                        self.store.append(session, &tool_message)?;
                        api_messages.push(stored_to_api(&tool_message));
                        continue;
                    }
                };
                sink.event(AgentEvent::ToolCall {
                    name: call.name.clone(),
                    arguments: arguments.clone(),
                });
                let text = self.execute_tool(session, &call.name, &arguments);
                sink.event(AgentEvent::ToolResult {
                    name: call.name.clone(),
                    text: text.clone(),
                });
                let tool_message = StoredMessage::tool(&call_id, &call.name, text);
                self.store.append(session, &tool_message)?;
                api_messages.push(stored_to_api(&tool_message));
            }
        }
        Err(format!(
            "tool loop exceeded {max_rounds} rounds without a final answer"
        ))
    }

    fn execute_tool(&self, session: &str, name: &str, arguments: &Value) -> String {
        if name == "job" {
            return job::handle_tool(&self.home, session, arguments).to_string();
        }
        if name.starts_with("mcp__") {
            if let Some(tool) = self
                .mcp_tools
                .iter()
                .find(|tool| tool.registered_name == name)
            {
                return match mcp::call_tool(&self.mcp_servers, tool, arguments) {
                    Ok(text) => text,
                    Err(error) => format!("tool error: {error}"),
                };
            }
            return format!("tool error: unknown MCP tool `{name}`");
        }
        let Some(manifest) = self.manifests.find(name) else {
            return format!("tool error: unknown tool `{name}`");
        };
        match run_tool(manifest, arguments, self.config.tool_timeout_ms) {
            Ok(text) => text,
            Err(error) => format!("tool error: {error}"),
        }
    }
}

pub fn stored_to_api(message: &StoredMessage) -> Value {
    match message.role.as_str() {
        "assistant" => {
            let mut value = json!({
                "role": "assistant",
                "content": message.content.clone().map(Value::String).unwrap_or(Value::Null),
            });
            if let Some(calls) = &message.tool_calls
                && !calls.is_empty()
                && let Some(object) = value.as_object_mut()
            {
                let calls: Vec<Value> = calls
                    .iter()
                    .map(|call| {
                        json!({
                            "id": call.id,
                            "type": "function",
                            "function": {
                                "name": call.name,
                                "arguments": call.arguments,
                            }
                        })
                    })
                    .collect();
                object.insert(String::from("tool_calls"), Value::Array(calls));
            }
            value
        }
        "tool" => json!({
            "role": "tool",
            "tool_call_id": message.tool_call_id,
            "content": message.content.clone().unwrap_or_default(),
        }),
        role => json!({
            "role": role,
            "content": message.content.clone().unwrap_or_default(),
        }),
    }
}

pub fn tool_calls_arg(calls: &[StoredToolCall]) -> Vec<(String, String)> {
    calls
        .iter()
        .map(|call| (call.name.clone(), call.arguments.clone()))
        .collect()
}
