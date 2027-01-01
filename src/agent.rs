use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::cancel::{CANCELLED, CancelToken};
use crate::config::Config;
use crate::content::{self, ContentBlock};
use crate::hooks;
use crate::job;
use crate::manifest::{ToolManifest, ToolSet};
use crate::mcp::{McpPool, McpTool};
use crate::provider::{ProcessProvider, Provider, stream_chat_cancellable};
use crate::store::{SessionStore, StoredMessage, ToolCall as StoredToolCall};
use crate::tools::run_tool_cancellable;

#[derive(Clone, Debug)]
pub enum AgentEvent {
    TextDelta(String),
    ToolCall { name: String, arguments: Value },
    ToolProgress { name: String, text: String },
    ToolResult { name: String, text: String },
}

pub trait EventSink {
    fn event(&mut self, event: AgentEvent);
}

pub struct NullSink;
impl EventSink for NullSink {
    fn event(&mut self, _event: AgentEvent) {}
}

struct Catalog {
    manifests: ToolSet,
    mcp_tools: Vec<McpTool>,
}

pub struct Agent {
    config: RwLock<Config>,
    home: PathBuf,
    store: SessionStore,
    extension_dirs: Mutex<Vec<PathBuf>>,
    extra_dirs: Mutex<Vec<PathBuf>>,
    catalog: RwLock<Catalog>,
    mcp_pool: RwLock<McpPool>,
    config_mtime: Mutex<Option<SystemTime>>,
}

impl Agent {
    pub fn new(config: Config, home: PathBuf) -> Result<Self, String> {
        let extension_dirs = config.extension_paths(&home);
        let manifests = ToolSet::load(&extension_dirs)?;
        let mcp_pool = McpPool::new(config.mcp_servers.clone());
        let (mcp_tools, errors) = mcp_pool.discover_tools();
        for error in errors {
            eprintln!("warning: {error}");
        }
        let store = SessionStore::new(&home);
        let mtime = fs::metadata(Config::config_file(&home))
            .and_then(|meta| meta.modified())
            .ok();
        Ok(Self {
            config: RwLock::new(config),
            home,
            store,
            extension_dirs: Mutex::new(extension_dirs),
            extra_dirs: Mutex::new(Vec::new()),
            catalog: RwLock::new(Catalog {
                manifests,
                mcp_tools,
            }),
            mcp_pool: RwLock::new(mcp_pool),
            config_mtime: Mutex::new(mtime),
        })
    }

    pub fn config(&self) -> Config {
        self.config
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn home(&self) -> &std::path::Path {
        &self.home
    }

    pub fn store(&self) -> &SessionStore {
        &self.store
    }

    pub fn manifests(&self) -> ToolSet {
        self.catalog
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .manifests
            .clone()
    }

    pub fn mcp_tools(&self) -> Vec<McpTool> {
        self.catalog
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .mcp_tools
            .clone()
    }

    pub fn tool_names(&self) -> Vec<String> {
        let catalog = self
            .catalog
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut names: Vec<String> = catalog
            .manifests
            .tools
            .iter()
            .map(|tool| tool.name.clone())
            .collect();
        names.extend(
            catalog
                .mcp_tools
                .iter()
                .map(|tool| tool.registered_name.clone()),
        );
        names
    }

    fn all_extension_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = self
            .extension_dirs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        dirs.extend(
            self.extra_dirs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .iter()
                .cloned(),
        );
        dirs
    }

    fn config_file_mtime(&self) -> Option<SystemTime> {
        fs::metadata(Config::config_file(&self.home))
            .and_then(|meta| meta.modified())
            .ok()
    }

    /// Reload `config.json` and replace the live config, extension dirs,
    /// manifests and MCP pool. Keeps the previous state if parsing/loading fails.
    pub fn reload_config(&self) -> Result<Vec<String>, String> {
        let new_config = Config::load_from(&self.home)?;
        let config_dirs = new_config.extension_paths(&self.home);
        let mut dirs = config_dirs.clone();
        dirs.extend(
            self.extra_dirs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .iter()
                .cloned(),
        );
        let manifests = ToolSet::load(&dirs)?;
        let pool = McpPool::new(new_config.mcp_servers.clone());
        let (mcp_tools, errors) = pool.discover_tools();
        for error in errors {
            eprintln!("warning: {error}");
        }
        *self
            .config
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = new_config;
        *self
            .extension_dirs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = config_dirs;
        *self
            .mcp_pool
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = pool;
        let mut catalog = self
            .catalog
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        catalog.manifests = manifests;
        catalog.mcp_tools = mcp_tools;
        drop(catalog);
        *self
            .config_mtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = self.config_file_mtime();
        Ok(self.tool_names())
    }

    fn refresh_config_lenient(&self) {
        let current = self.config_file_mtime();
        let seen = *self
            .config_mtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if current == seen {
            return;
        }
        if let Err(error) = self.reload_config() {
            eprintln!("warning: config reload skipped: {error}");
            *self
                .config_mtime
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = current;
        }
    }

    /// Explicitly rescan extension manifests and replace the catalog. Invalid
    /// manifests return an error and keep the previous catalog.
    pub fn refresh_tools(&self) -> Result<Vec<String>, String> {
        let manifests = ToolSet::load(&self.all_extension_dirs())?;
        self.catalog
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .manifests = manifests;
        Ok(self.tool_names())
    }

    /// Before each turn, pick up files added/removed in extension dirs. A bad
    /// manifest only warns and keeps the last good catalog.
    fn refresh_manifests_lenient(&self) {
        if let Err(error) = self.refresh_tools() {
            eprintln!("warning: extension refresh skipped: {error}");
        }
    }

    /// Re-run MCP discovery for the configured servers.
    pub fn reload_mcp(&self) -> Vec<String> {
        let (tools, errors) = self
            .mcp_pool
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .discover_tools();
        for error in errors {
            eprintln!("warning: {error}");
        }
        self.catalog
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .mcp_tools = tools;
        self.tool_names()
    }

    /// Reload config, rescan manifests and re-discover MCP tools.
    pub fn reload_all(&self) -> Result<Vec<String>, String> {
        self.reload_config()
    }

    /// Mount another manifest directory at runtime (persists only for this
    /// process; add it to `extensions` in config for permanent use).
    pub fn mount_extension_dir(&self, dir: impl Into<PathBuf>) -> Result<Vec<String>, String> {
        let path = dir.into();
        if !path.is_dir() {
            return Err(format!("extension dir not found: {}", path.display()));
        }
        let mut extra = self
            .extra_dirs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let configured = self
            .extension_dirs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(&path);
        if !extra.contains(&path) && !configured {
            extra.push(path);
        }
        drop(extra);
        self.refresh_tools()
    }

    pub fn unmount_extension_dir(&self, dir: &str) -> Result<Vec<String>, String> {
        let path = PathBuf::from(dir);
        self.extra_dirs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|item| item != &path);
        self.refresh_tools()
    }

    fn catalog_tool_definitions(&self) -> Vec<Value> {
        let catalog = self
            .catalog
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut definitions = catalog.manifests.definitions();
        definitions.extend(catalog.mcp_tools.iter().map(McpTool::definition));
        definitions.push(job::job_tool_definition());
        definitions
    }

    fn advertised_tools(&self, lazy: bool, active: &HashSet<String>) -> Vec<Value> {
        let mut definitions: Vec<Value> = self
            .catalog_tool_definitions()
            .into_iter()
            .filter(|definition| {
                !lazy
                    || definition["function"]["name"]
                        .as_str()
                        .is_some_and(|name| active.contains(name))
            })
            .collect();
        definitions.push(tool_find_definition());
        definitions
    }

    /// Search catalog tools by keyword. Returns (tool result JSON, matched names).
    pub fn find_tool_definitions(&self, arguments: &Value) -> (Value, Vec<String>) {
        let query = arguments
            .get("query")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let limit = arguments
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(10)
            .clamp(1, 50) as usize;
        let terms: Vec<&str> = query
            .split(|ch: char| ch.is_whitespace() || ch == ',')
            .map(str::trim)
            .filter(|term| !term.is_empty())
            .collect();
        let mut scored: Vec<(usize, String, Value)> = self
            .catalog_tool_definitions()
            .into_iter()
            .filter_map(|definition| {
                let function = definition.get("function")?;
                let name = function.get("name").and_then(Value::as_str)?;
                let description = function
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let haystack = format!("{name} {description}").to_ascii_lowercase();
                let score = if terms.is_empty() || terms == ["*"] {
                    if query == "*" || terms.is_empty() {
                        1
                    } else {
                        0
                    }
                } else {
                    terms
                        .iter()
                        .filter(|term| haystack.contains(**term))
                        .count()
                };
                if score > 0 {
                    Some((score, name.to_owned(), definition))
                } else {
                    None
                }
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        scored.truncate(limit);
        let matched: Vec<String> = scored.iter().map(|(_, name, _)| name.clone()).collect();
        let definitions: Vec<Value> = scored.into_iter().map(|(_, _, def)| def).collect();
        (json!({ "tools": definitions, "matches": matched }), matched)
    }

    /// Build a preview of the exact context sent to the model for a session
    /// (optionally with a hypothetical next user prompt). Does not call the
    /// provider, run hooks, or modify the stored session.
    pub fn inspect_context(&self, session: &str, prompt: Option<&str>) -> Result<Value, String> {
        self.refresh_config_lenient();
        self.refresh_manifests_lenient();
        let config = self.config();
        let mut stored = self.store.load(session)?;
        let stored_count = stored.len();
        if let Some(prompt) = prompt {
            stored.push(StoredMessage::user(prompt));
        }
        let (start, omitted) = context_start(&stored, config.max_context_messages);
        let mut system_parts = Vec::new();
        if !config.system.trim().is_empty() {
            system_parts.push(config.system.trim().to_owned());
        }
        if config.lazy_tools {
            system_parts.push(String::from(
                "Tool discovery is enabled: call tool_find with keywords first, then call the matching tool names.",
            ));
        }
        if omitted > 0 {
            system_parts.push(format!("[{omitted} earlier messages omitted from context]"));
        }
        let mut messages: Vec<Value> = Vec::new();
        if !system_parts.is_empty() {
            messages.push(json!({
                "role": "system",
                "content": system_parts.join("\n\n"),
            }));
        }
        for message in &stored[start..] {
            messages.push(stored_to_api_with_home(message, &self.home)?);
        }
        let tools = self.advertised_tools(config.lazy_tools, &HashSet::new());
        let tool_names: Vec<String> = tools
            .iter()
            .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_owned))
            .collect();
        let serialized = serde_json::to_string(&messages).unwrap_or_default();
        let chars = serialized.chars().count();
        Ok(json!({
            "session": session,
            "model": config.model,
            "base_url": config.base_url,
            "api": if config.provider_process.is_some() { "process" } else { "openai-compatible" },
            "lazy_tools": config.lazy_tools,
            "stored_messages": stored_count,
            "omitted_messages": omitted,
            "messages": messages,
            "tools": tools,
            "tool_names": tool_names,
            "context_chars": chars,
            "approx_tokens": chars / 4,
            "hooks": config.hooks.iter().map(|hook| hook.event.clone()).collect::<Vec<_>>(),
        }))
    }

    pub fn run_turn(
        &self,
        session: &str,
        input: &str,
        sink: &mut dyn EventSink,
    ) -> Result<String, String> {
        let cancel = CancelToken::new();
        self.run_turn_cancellable(session, input, sink, &cancel)
    }

    pub fn run_turn_with_parts(
        &self,
        session: &str,
        input: &str,
        parts: Vec<ContentBlock>,
        sink: &mut dyn EventSink,
    ) -> Result<String, String> {
        let cancel = CancelToken::new();
        self.run_turn_parts_cancellable(session, input, parts, sink, &cancel)
    }

    pub fn run_turn_cancellable(
        &self,
        session: &str,
        input: &str,
        sink: &mut dyn EventSink,
        cancel: &CancelToken,
    ) -> Result<String, String> {
        self.run_turn_parts_cancellable(session, input, Vec::new(), sink, cancel)
    }

    pub fn run_turn_parts_cancellable(
        &self,
        session: &str,
        input: &str,
        parts: Vec<ContentBlock>,
        sink: &mut dyn EventSink,
        cancel: &CancelToken,
    ) -> Result<String, String> {
        self.refresh_config_lenient();
        if cancel.is_cancelled() {
            return Err(CANCELLED.to_owned());
        }
        self.refresh_manifests_lenient();
        let config = self.config();
        let parts = content::normalize_media_blocks(
            &self.home,
            config.max_inline_media_bytes,
            config.max_media_bytes,
            parts,
        )?;
        let mut messages = self.store.load(session)?;
        let hook_input = hooks::before_turn(&config.hooks, &self.home, session, input);
        let user = StoredMessage::user_with_parts(&hook_input.text, parts);
        self.store.append(session, &user)?;
        messages.push(user);

        let mut system_parts = Vec::new();
        if !config.system.trim().is_empty() {
            system_parts.push(config.system.trim().to_owned());
        }
        if config.lazy_tools {
            system_parts.push(String::from(
                "Tool discovery is enabled: call tool_find with keywords first, then call the matching tool names.",
            ));
        }
        system_parts.extend(hook_input.contexts);
        let (start, omitted) = context_start(&messages, config.max_context_messages);
        if omitted > 0 {
            system_parts.push(format!("[{omitted} earlier messages omitted from context]"));
        }
        let mut api_messages: Vec<Value> = Vec::new();
        if !system_parts.is_empty() {
            api_messages.push(json!({
                "role": "system",
                "content": system_parts.join("\n\n"),
            }));
        }
        for message in &messages[start..] {
            api_messages.push(stored_to_api_with_home(message, &self.home)?);
        }

        let provider = Provider {
            base_url: config.base_url.clone(),
            api_key: config.api_key(),
            model: config.model.clone(),
            headers: config.headers.clone(),
            timeout_ms: config.request_timeout_ms,
            max_retries: config.max_retries,
        };
        let process_provider = config.provider_process.as_ref().map(|process| {
            ProcessProvider::from_config(process, config.request_timeout_ms, config.max_retries)
        });
        let max_rounds = config.max_tool_rounds.max(1);
        let lazy = config.lazy_tools;
        let mut active: HashSet<String> = HashSet::new();

        for _ in 0..max_rounds {
            if cancel.is_cancelled() {
                return Err(CANCELLED.to_owned());
            }
            let tools = self.advertised_tools(lazy, &active);
            let result = if let Some(process) = &process_provider {
                process.stream_chat_cancellable(
                    &config.model,
                    &api_messages,
                    &tools,
                    |delta| {
                        sink.event(AgentEvent::TextDelta(delta.to_owned()));
                    },
                    || cancel.is_cancelled(),
                )?
            } else {
                stream_chat_cancellable(
                    &provider,
                    &api_messages,
                    &tools,
                    |delta| {
                        sink.event(AgentEvent::TextDelta(delta.to_owned()));
                    },
                    || cancel.is_cancelled(),
                )?
            };
            if cancel.is_cancelled() {
                return Err(CANCELLED.to_owned());
            }
            let assistant = StoredMessage::assistant(
                if result.text.is_empty() {
                    None
                } else {
                    Some(result.text.clone())
                },
                result.tool_calls.clone(),
            );
            self.store.append(session, &assistant)?;
            api_messages.push(stored_to_api_with_home(&assistant, &self.home)?);
            if result.tool_calls.is_empty() {
                hooks::after_turn(
                    &config.hooks,
                    &self.home,
                    session,
                    &hook_input.text,
                    &result.text,
                );
                return Ok(result.text);
            }
            self.run_tool_batch(
                session,
                &result.tool_calls,
                &config,
                lazy,
                &mut active,
                cancel,
                sink,
                &mut api_messages,
            )?;
        }
        Err(format!(
            "tool loop exceeded {max_rounds} rounds without a final answer"
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn run_tool_batch(
        &self,
        session: &str,
        calls: &[StoredToolCall],
        config: &Config,
        lazy: bool,
        active: &mut HashSet<String>,
        cancel: &CancelToken,
        sink: &mut dyn EventSink,
        api_messages: &mut Vec<Value>,
    ) -> Result<(), String> {
        struct PreparedCall {
            id: String,
            name: String,
            arguments: Result<Value, String>,
        }

        let mut prepared = Vec::with_capacity(calls.len());
        for (index, call) in calls.iter().enumerate() {
            let call_id = if call.id.is_empty() {
                format!("call_{index}")
            } else {
                call.id.clone()
            };
            let arguments = match serde_json::from_str::<Value>(&call.arguments) {
                Ok(value) => Ok(value),
                Err(error) => Err(format!("tool error: invalid arguments JSON: {error}")),
            };
            let display_arguments = match &arguments {
                Ok(value) => value.clone(),
                Err(_) => json!({ "raw": call.arguments }),
            };
            sink.event(AgentEvent::ToolCall {
                name: call.name.clone(),
                arguments: display_arguments,
            });
            prepared.push(PreparedCall {
                id: call_id,
                name: call.name.clone(),
                arguments,
            });
        }

        let mut raw_results: Vec<Option<String>> = vec![None; prepared.len()];
        // `tool_find` mutates the active tool set, so a batch containing it
        // stays sequential to keep activation order deterministic.
        let sequential = prepared.iter().any(|call| call.name == "tool_find");
        if sequential {
            for (index, call) in prepared.iter().enumerate() {
                let Ok(arguments) = &call.arguments else {
                    continue;
                };
                let raw = if cancel.is_cancelled() {
                    format!("tool error: {CANCELLED}")
                } else if call.name == "tool_find" {
                    let (result, matched) = self.find_tool_definitions(arguments);
                    active.extend(matched);
                    result.to_string()
                } else if lazy && !active.contains(&call.name) {
                    format!(
                        "tool error: tool `{}` is not active; call tool_find first and use a returned name",
                        call.name
                    )
                } else {
                    self.execute_tool(
                        session,
                        &call.name,
                        arguments,
                        config,
                        cancel,
                        &mut |text| {
                            sink.event(AgentEvent::ToolProgress {
                                name: call.name.clone(),
                                text: text.to_owned(),
                            });
                        },
                    )
                };
                raw_results[index] = Some(raw);
            }
        } else {
            let mut runnable: Vec<(usize, &str, &Value)> = Vec::new();
            for (index, call) in prepared.iter().enumerate() {
                let Ok(arguments) = &call.arguments else {
                    continue;
                };
                if lazy && !active.contains(&call.name) {
                    raw_results[index] = Some(format!(
                        "tool error: tool `{}` is not active; call tool_find first and use a returned name",
                        call.name
                    ));
                } else {
                    runnable.push((index, call.name.as_str(), arguments));
                }
            }
            enum BatchMessage {
                Progress { name: String, text: String },
                Done { index: usize, raw: String },
            }
            let (tx, rx) = std::sync::mpsc::channel::<BatchMessage>();
            std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(runnable.len());
                for (index, name, arguments) in runnable {
                    let tx = tx.clone();
                    let cancel = cancel.clone();
                    let handle = scope.spawn(move || {
                        let mut progress = |text: &str| {
                            let _ = tx.send(BatchMessage::Progress {
                                name: name.to_owned(),
                                text: text.to_owned(),
                            });
                        };
                        let raw = self.execute_tool(
                            session,
                            name,
                            arguments,
                            config,
                            &cancel,
                            &mut progress,
                        );
                        let _ = tx.send(BatchMessage::Done { index, raw });
                    });
                    handles.push((index, name, handle));
                }
                drop(tx);
                while let Ok(message) = rx.recv() {
                    match message {
                        BatchMessage::Progress { name, text } => {
                            sink.event(AgentEvent::ToolProgress { name, text });
                        }
                        BatchMessage::Done { index, raw } => {
                            raw_results[index] = Some(raw);
                        }
                    }
                }
                for (index, name, handle) in handles {
                    match handle.join() {
                        Ok(()) => {
                            if raw_results[index].is_none() {
                                raw_results[index] = Some(format!(
                                    "tool error: tool `{name}` did not return a result"
                                ));
                            }
                        }
                        Err(_) => {
                            raw_results[index] =
                                Some(format!("tool error: tool `{name}` panicked"));
                        }
                    }
                }
            });
        }

        for (index, call) in prepared.iter().enumerate() {
            let (text, content_parts, event_text) = match &call.arguments {
                Err(error) => (error.clone(), Vec::new(), error.clone()),
                Ok(arguments) => {
                    let raw = raw_results[index]
                        .take()
                        .unwrap_or_else(|| format!("tool error: tool `{}` did not run", call.name));
                    let filtered = hooks::after_tool(
                        &config.hooks,
                        &self.home,
                        session,
                        &call.name,
                        arguments,
                        raw,
                    );
                    match content::parse_tool_content_envelope(&filtered) {
                        Ok(Some((mut text, media))) => {
                            text = offload_output(
                                &self.home,
                                &call.name,
                                text,
                                config.max_tool_output_bytes,
                            );
                            let parts = match content::normalize_media_blocks(
                                &self.home,
                                config.max_inline_media_bytes,
                                config.max_media_bytes,
                                media,
                            ) {
                                Ok(parts) => parts,
                                Err(error) => {
                                    if !text.is_empty() {
                                        text.push('\n');
                                    }
                                    text.push_str(&format!("[media error: {error}]"));
                                    Vec::new()
                                }
                            };
                            let event_text = match (text.trim().is_empty(), parts.is_empty()) {
                                (true, true) => String::new(),
                                (false, true) => text.clone(),
                                (true, false) => media_placeholders(&parts),
                                (false, false) => {
                                    format!("{text}\n{}", media_placeholders(&parts))
                                }
                            };
                            (text, parts, event_text)
                        }
                        Ok(None) => {
                            let text = offload_output(
                                &self.home,
                                &call.name,
                                filtered,
                                config.max_tool_output_bytes,
                            );
                            (text.clone(), Vec::new(), text)
                        }
                        Err(error) => {
                            let text = format!("tool error: {error}");
                            (text.clone(), Vec::new(), text)
                        }
                    }
                }
            };
            sink.event(AgentEvent::ToolResult {
                name: call.name.clone(),
                text: event_text,
            });
            let tool_message =
                StoredMessage::tool_with_parts(&call.id, &call.name, text, content_parts);
            self.store.append(session, &tool_message)?;
            api_messages.push(stored_to_api_with_home(&tool_message, &self.home)?);
        }
        if cancel.is_cancelled() {
            return Err(CANCELLED.to_owned());
        }
        Ok(())
    }

    fn execute_tool(
        &self,
        session: &str,
        name: &str,
        arguments: &Value,
        config: &Config,
        cancel: &CancelToken,
        on_progress: &mut dyn FnMut(&str),
    ) -> String {
        if cancel.is_cancelled() {
            return format!("tool error: {CANCELLED}");
        }
        if name == "job" {
            return job::handle_tool_with_progress(
                &self.home,
                session,
                arguments,
                &|| cancel.is_cancelled(),
                on_progress,
            )
            .to_string();
        }
        if name.starts_with("mcp__") {
            let tool = self
                .catalog
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .mcp_tools
                .iter()
                .find(|tool| tool.registered_name == name)
                .cloned();
            if let Some(tool) = tool {
                let pool = self
                    .mcp_pool
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                return match pool.call_tool_content_cancellable(
                    &tool,
                    arguments,
                    on_progress,
                    &|| cancel.is_cancelled(),
                ) {
                    Ok(output) => {
                        if output.media.is_empty() {
                            output.text
                        } else {
                            content::encode_tool_content(&output.text, output.media)
                        }
                    }
                    Err(error) => format!("tool error: {error}"),
                };
            }
            return format!("tool error: unknown MCP tool `{name}`");
        }
        let manifest: Option<ToolManifest> = self
            .catalog
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .manifests
            .find(name)
            .cloned();
        let Some(manifest) = manifest else {
            return format!("tool error: unknown tool `{name}`");
        };
        match run_tool_cancellable(
            &manifest,
            arguments,
            config.tool_timeout_ms,
            on_progress,
            &|| cancel.is_cancelled(),
        ) {
            Ok(text) => text,
            Err(error) => format!("tool error: {error}"),
        }
    }
}

fn media_placeholders(parts: &[ContentBlock]) -> String {
    parts
        .iter()
        .map(|block| match block {
            ContentBlock::Image { .. } => String::from("[image]"),
            ContentBlock::Audio { .. } => String::from("[audio]"),
            ContentBlock::File { .. } => String::from("[file]"),
            ContentBlock::Text { text } => text.clone(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn tool_find_definition() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "tool_find",
            "description": "Search and activate available tools by keyword. Query `*` lists all tools. Returns matching tool definitions including their JSON schemas; then call the matching tool by name.",
            "parameters": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Keywords describing the capability you need (or `*` for all)." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "description": "Max tools to return (default 10)." }
                },
                "required": ["query"]
            }
        }
    })
}

fn context_start(messages: &[StoredMessage], max_messages: usize) -> (usize, usize) {
    if max_messages == 0 || messages.len() <= max_messages {
        return (0, 0);
    }
    let mut start = messages.len() - max_messages;
    // Never leave an orphan tool result without the assistant call that asked
    // for it; dropping the pair is safer than sending an invalid transcript.
    while start < messages.len() && messages[start].role == "tool" {
        start += 1;
    }
    (start, start)
}

pub fn stored_to_api(message: &StoredMessage) -> Value {
    stored_to_api_with_home(message, Path::new(".")).unwrap_or_else(|error| {
        json!({
            "role": message.role,
            "content": format!("[media error: {error}]"),
        })
    })
}

pub fn stored_to_api_with_home(message: &StoredMessage, home: &Path) -> Result<Value, String> {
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
            Ok(value)
        }
        "tool" => {
            if message.content_parts.is_empty() {
                Ok(json!({
                    "role": "tool",
                    "tool_call_id": message.tool_call_id,
                    "content": message.content.clone().unwrap_or_default(),
                }))
            } else {
                Ok(json!({
                    "role": "tool",
                    "tool_call_id": message.tool_call_id,
                    "content": Value::Array(content::blocks_to_openai(
                        message.content.as_deref(),
                        &message.content_parts,
                        home,
                    )?),
                }))
            }
        }
        role => {
            let mut value = json!({
                "role": role,
                "content": message.content.clone().unwrap_or_default(),
            });
            if !message.content_parts.is_empty() && role == "user" {
                value["content"] = Value::Array(content::blocks_to_openai(
                    message.content.as_deref(),
                    &message.content_parts,
                    home,
                )?);
            }
            Ok(value)
        }
    }
}

pub fn tool_calls_arg(calls: &[StoredToolCall]) -> Vec<(String, String)> {
    calls
        .iter()
        .map(|call| (call.name.clone(), call.arguments.clone()))
        .collect()
}

static ARTIFACT_COUNTER: AtomicU64 = AtomicU64::new(0);

fn offload_output(home: &Path, tool: &str, text: String, max_bytes: usize) -> String {
    if max_bytes == 0 || text.len() <= max_bytes {
        return text;
    }
    let dir = home.join("artifacts");
    if let Err(error) = fs::create_dir_all(&dir) {
        eprintln!("warning: create artifacts dir: {error}");
        return text;
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    let count = ARTIFACT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let safe_tool: String = tool
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let path = dir.join(format!("{nanos:x}-{count}-{safe_tool}.txt"));
    if let Err(error) = fs::write(&path, &text) {
        eprintln!("warning: write artifact {}: {error}", path.display());
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n\n[output truncated: {} bytes total; full output saved to {}]",
        &text[..end],
        text.len(),
        path.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_tool_outputs_are_saved_as_artifacts() {
        let home = std::env::temp_dir().join(format!("mote-artifact-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let text = "x".repeat(100);
        let result = offload_output(&home, "echo", text.clone(), 10);
        assert!(result.starts_with("xxxxxxxxxx"));
        assert!(result.contains("full output saved to"));
        let path = result
            .rsplit_once("saved to ")
            .unwrap()
            .1
            .trim_end_matches(']');
        assert_eq!(fs::read_to_string(path).unwrap(), text);
        assert_eq!(offload_output(&home, "echo", text.clone(), 0), text);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn inspect_context_builds_a_preview_without_mutating_the_session() {
        let home = std::env::temp_dir().join(format!("mote-inspect-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        let config = Config {
            system: String::from("be brief"),
            extensions: vec![home.join("extensions").to_string_lossy().into_owned()],
            ..Config::default()
        };
        let agent = Agent::new(config, home.clone()).expect("agent");
        let preview = agent.inspect_context("s1", Some("hello")).expect("inspect");
        assert_eq!(preview["stored_messages"], 0);
        assert_eq!(preview["messages"][0]["role"], "system");
        assert_eq!(preview["messages"][1]["role"], "user");
        assert_eq!(preview["messages"][1]["content"], "hello");
        assert!(
            preview["tool_names"]
                .as_array()
                .unwrap()
                .iter()
                .any(|name| name == "tool_find")
        );
        assert!(agent.store().load("s1").unwrap().is_empty());
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn config_json_is_hot_reloaded() {
        let home = std::env::temp_dir().join(format!("mote-reload-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        fs::write(
            home.join("config.json"),
            json!({ "model": "model-a", "extensions": [] }).to_string(),
        )
        .unwrap();
        let config = Config::load_from(&home).expect("config");
        let agent = Agent::new(config, home.clone()).expect("agent");
        assert_eq!(agent.config().model, "model-a");
        fs::write(
            home.join("config.json"),
            json!({ "model": "model-b", "extensions": [] }).to_string(),
        )
        .unwrap();
        agent.reload_config().expect("reload");
        assert_eq!(agent.config().model, "model-b");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn tool_find_searches_manifest_and_job_tools() {
        let home = std::env::temp_dir().join(format!("mote-toolfind-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let extensions = home.join("extensions");
        fs::create_dir_all(&extensions).unwrap();
        fs::write(
            extensions.join("echo.tool.json"),
            json!({
                "name": "echo",
                "description": "Echo text",
                "command": "node",
                "args": ["echo.js"]
            })
            .to_string(),
        )
        .unwrap();
        let config = Config {
            extensions: vec![extensions.to_string_lossy().into_owned()],
            ..Config::default()
        };
        let agent = Agent::new(config, home.clone()).expect("agent");
        let (_, matched) = agent.find_tool_definitions(&json!({ "query": "echo" }));
        assert_eq!(matched, vec![String::from("echo")]);
        let (_, matched) = agent.find_tool_definitions(&json!({ "query": "background job" }));
        assert!(matched.contains(&String::from("job")), "{matched:?}");
        let (_, all) = agent.find_tool_definitions(&json!({ "query": "*", "limit": 50 }));
        assert!(all.contains(&String::from("echo")));
        assert!(all.contains(&String::from("job")));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn context_trim_does_not_leave_orphan_tool_messages() {
        let messages = vec![
            StoredMessage::user("hi"),
            StoredMessage::assistant(
                None,
                vec![StoredToolCall {
                    id: String::from("c1"),
                    name: String::from("echo"),
                    arguments: String::from("{}"),
                }],
            ),
            StoredMessage::tool("c1", "echo", String::from("ok")),
            StoredMessage::assistant(Some(String::from("done")), Vec::new()),
        ];
        let (start, omitted) = context_start(&messages, 2);
        assert_eq!(omitted, 3);
        assert_eq!(messages[start].role, "assistant");
        assert_eq!(context_start(&messages, 0), (0, 0));
        assert_eq!(context_start(&messages, 10), (0, 0));
    }

    #[test]
    fn manifests_are_dynamically_mounted_and_unmounted() {
        let home = std::env::temp_dir().join(format!("mote-dynamic-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let extensions = home.join("extensions");
        fs::create_dir_all(&extensions).unwrap();
        let config = Config {
            extensions: vec![extensions.to_string_lossy().into_owned()],
            ..Config::default()
        };
        let agent = Agent::new(config, home.clone()).expect("agent");
        assert!(agent.tool_names().is_empty());
        let manifest = json!({
            "name": "echo",
            "command": "node",
            "args": ["echo.js"]
        });
        fs::write(extensions.join("echo.tool.json"), manifest.to_string()).unwrap();
        let names = agent.refresh_tools().expect("refresh");
        assert_eq!(names, vec![String::from("echo")]);
        let extra = home.join("extra");
        fs::create_dir_all(&extra).unwrap();
        fs::write(
            extra.join("extra.tool.json"),
            json!({ "name": "extra", "command": "node" }).to_string(),
        )
        .unwrap();
        let names = agent.mount_extension_dir(&extra).expect("mount");
        assert!(names.contains(&String::from("echo")));
        assert!(names.contains(&String::from("extra")));
        let names = agent
            .unmount_extension_dir(&extra.to_string_lossy())
            .expect("unmount");
        assert_eq!(names, vec![String::from("echo")]);
        fs::remove_file(extensions.join("echo.tool.json")).unwrap();
        let names = agent.refresh_tools().expect("refresh after remove");
        assert!(names.is_empty());
        let _ = fs::remove_dir_all(&home);
    }
}
