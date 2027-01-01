use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{BufRead, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::thread;

use base64::Engine as _;
use serde_json::{Value, json};

use mote::agent::{Agent, AgentEvent, EventSink};
use mote::cancel::{CANCELLED, CancelToken};
use mote::config::Config;
use mote::content::ContentBlock;
use mote::manifest::ToolSet;
use mote::store::SessionStore;

const PROTOCOL_VERSION: u32 = 1;
const SERVE_CAPABILITIES: &[&str] = &[
    "send",
    "hello",
    "cancel",
    "list_sessions",
    "list_tools",
    "inspect",
    "rename",
    "delete",
    "export",
    "mount",
    "unmount",
    "reload",
];

struct PrintSink {
    show_tools: bool,
}

impl EventSink for PrintSink {
    fn event(&mut self, event: AgentEvent) {
        match event {
            AgentEvent::TextDelta(text) => {
                print!("{text}");
                let _ = std::io::stdout().flush();
            }
            AgentEvent::ToolCall { name, arguments } => {
                if self.show_tools {
                    eprintln!("[tool] {name} {}", compact(&arguments, 160));
                }
            }
            AgentEvent::ToolProgress { name, text } => {
                if self.show_tools {
                    eprintln!("[progress] {name} {}", compact(&Value::String(text), 160));
                }
            }
            AgentEvent::ToolResult { name, text } => {
                if self.show_tools {
                    eprintln!("[result] {name} {}", compact(&Value::String(text), 160));
                }
            }
        }
    }
}

fn command_inspect(args: &[String]) -> Result<(), String> {
    let mut session = String::from("default");
    let mut prompt: Option<String> = None;
    let mut json_output = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--session" => {
                index += 1;
                if let Some(value) = args.get(index) {
                    session = value.clone();
                }
            }
            "--prompt" => {
                index += 1;
                prompt = args.get(index).cloned();
            }
            "--json" => json_output = true,
            other => {
                if prompt.is_none() {
                    prompt = Some(other.to_owned());
                } else if let Some(current) = prompt.as_mut() {
                    current.push(' ');
                    current.push_str(other);
                }
            }
        }
        index += 1;
    }
    let agent = load_agent()?;
    let context = agent.inspect_context(&session, prompt.as_deref())?;
    if json_output {
        println!(
            "{}",
            serde_json::to_string_pretty(&context).unwrap_or_default()
        );
        return Ok(());
    }
    println!(
        "session: {}",
        context["session"].as_str().unwrap_or_default()
    );
    println!("model:   {}", context["model"].as_str().unwrap_or_default());
    println!(
        "base:    {}",
        context["base_url"].as_str().unwrap_or_default()
    );
    println!(
        "stored:  {} message(s), omitted {}",
        context["stored_messages"], context["omitted_messages"]
    );
    println!(
        "context: ~{} chars, ~{} tokens",
        context["context_chars"], context["approx_tokens"]
    );
    if let Some(tools) = context["tool_names"].as_array() {
        let names: Vec<&str> = tools.iter().filter_map(|tool| tool.as_str()).collect();
        println!("tools:   {}", names.join(", "));
    }
    if let Some(hooks) = context["hooks"].as_array()
        && !hooks.is_empty()
    {
        let names: Vec<&str> = hooks.iter().filter_map(|hook| hook.as_str()).collect();
        println!("hooks:   {}", names.join(", "));
    }
    println!("\n--- messages ---");
    if let Some(messages) = context["messages"].as_array() {
        for message in messages {
            let role = message["role"].as_str().unwrap_or_default();
            let content = match &message["content"] {
                Value::String(text) => text.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            let preview: String = content.chars().take(400).collect();
            if !preview.is_empty() {
                println!("[{role}] {preview}");
            }
            if message.get("tool_calls").is_some() {
                println!("  tool_calls: {}", message["tool_calls"]);
            }
        }
    }
    Ok(())
}

struct ServeSink {
    session: String,
    id: Option<Value>,
    out: Arc<Mutex<std::io::Stdout>>,
}

impl EventSink for ServeSink {
    fn event(&mut self, event: AgentEvent) {
        let value = match event {
            AgentEvent::TextDelta(text) => json!({
                "type": "event",
                "event": "text_delta",
                "session": self.session,
                "id": self.id,
                "text": text,
            }),
            AgentEvent::ToolCall { name, arguments } => json!({
                "type": "event",
                "event": "tool_call",
                "session": self.session,
                "id": self.id,
                "name": name,
                "arguments": arguments,
            }),
            AgentEvent::ToolProgress { name, text } => json!({
                "type": "event",
                "event": "tool_progress",
                "session": self.session,
                "id": self.id,
                "name": name,
                "text": text,
            }),
            AgentEvent::ToolResult { name, text } => json!({
                "type": "event",
                "event": "tool_result",
                "session": self.session,
                "id": self.id,
                "name": name,
                "text": text,
            }),
        };
        write_json(&self.out, &value);
    }
}

fn write_json(out: &Mutex<std::io::Stdout>, value: &Value) {
    let mut stdout = out.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = writeln!(stdout, "{value}");
    let _ = stdout.flush();
}

struct SendJob {
    id: Option<Value>,
    session: String,
    text: String,
    parts: Vec<ContentBlock>,
    cancel: CancelToken,
}

struct SessionQueue {
    active: bool,
    jobs: VecDeque<SendJob>,
}

struct ActiveSend {
    session: String,
    cancel: CancelToken,
}

struct ServeState {
    out: Arc<Mutex<std::io::Stdout>>,
    queues: Mutex<HashMap<String, SessionQueue>>,
    active: Mutex<HashMap<String, ActiveSend>>,
}

fn request_key(id: &Option<Value>) -> String {
    serde_json::to_string(&id.clone().unwrap_or(Value::Null)).unwrap_or_default()
}

fn cancel_sends(state: &ServeState, target: Option<&Value>, session: Option<&str>) -> usize {
    let target_key = target.map(|value| serde_json::to_string(value).unwrap_or_default());
    let mut cancelled = 0;
    let queues = state
        .queues
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for queue in queues.values() {
        for job in &queue.jobs {
            let target_matches = target_key
                .as_deref()
                .is_some_and(|key| request_key(&job.id) == key);
            let session_matches = session.is_some_and(|value| job.session == value);
            if target_matches || session_matches {
                job.cancel.cancel();
                cancelled += 1;
            }
        }
    }
    let active = state
        .active
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for (key, entry) in active.iter() {
        let target_matches = target_key.as_deref().is_some_and(|value| key == value);
        let session_matches = session.is_some_and(|value| entry.session == value);
        if target_matches || session_matches {
            entry.cancel.cancel();
            cancelled += 1;
        }
    }
    cancelled
}

fn enqueue_send(
    state: &Arc<ServeState>,
    agent: &Arc<Agent>,
    job: SendJob,
) -> Option<thread::JoinHandle<()>> {
    let session = job.session.clone();
    let start_worker = {
        let mut queues = state
            .queues
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let queue = queues
            .entry(session.clone())
            .or_insert_with(|| SessionQueue {
                active: false,
                jobs: VecDeque::new(),
            });
        queue.jobs.push_back(job);
        if queue.active {
            false
        } else {
            queue.active = true;
            true
        }
    };
    if !start_worker {
        return None;
    }
    let state = state.clone();
    let agent = agent.clone();
    Some(thread::spawn(move || {
        run_session_queue(state, agent, session);
    }))
}

fn run_session_queue(state: Arc<ServeState>, agent: Arc<Agent>, session: String) {
    loop {
        let job = {
            let mut queues = state
                .queues
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(queue) = queues.get_mut(&session) else {
                return;
            };
            if let Some(job) = queue.jobs.pop_front() {
                let mut active = state
                    .active
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                active.insert(
                    request_key(&job.id),
                    ActiveSend {
                        session: job.session.clone(),
                        cancel: job.cancel.clone(),
                    },
                );
                Some(job)
            } else {
                queues.remove(&session);
                None
            }
        };
        let Some(job) = job else {
            return;
        };
        let key = request_key(&job.id);
        let mut sink = ServeSink {
            session: job.session.clone(),
            id: job.id.clone(),
            out: state.out.clone(),
        };
        let mut job = job;
        let parts = std::mem::take(&mut job.parts);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            agent.run_turn_parts_cancellable(&job.session, &job.text, parts, &mut sink, &job.cancel)
        }));
        state
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&key);
        let response = match result {
            Ok(Ok(answer)) => json!({
                "type": "done",
                "id": job.id,
                "session": job.session,
                "text": answer,
            }),
            Ok(Err(error)) => {
                if error == CANCELLED {
                    json!({
                        "type": "error",
                        "id": job.id,
                        "session": job.session,
                        "message": error,
                        "cancelled": true,
                    })
                } else {
                    json!({
                        "type": "error",
                        "id": job.id,
                        "session": job.session,
                        "message": error,
                    })
                }
            }
            Err(_) => json!({
                "type": "error",
                "id": job.id,
                "session": job.session,
                "message": "internal error: turn panicked",
            }),
        };
        write_json(&state.out, &response);
    }
}

fn compact(value: &Value, max: usize) -> String {
    let text = value.to_string().replace('\n', " ");
    if text.chars().count() > max {
        let trunc: String = text.chars().take(max.saturating_sub(1)).collect();
        format!("{trunc}…")
    } else {
        text
    }
}

fn usage() -> &'static str {
    "mote — a small, extensible agent core

USAGE:
  mote run [--session ID] [--image FILE] [--audio FILE] [--file FILE] <prompt>
                                     run one turn (media flags may repeat)
  mote chat [--session ID]           interactive chat (one prompt per line)
  mote serve                         JSON-lines protocol on stdin/stdout
  mote sessions                      list saved sessions
  mote inspect [--session ID] [--prompt TEXT] [--json]
                                           inspect the model context preview
  mote tools                         list discovered extension tools
  mote job '<json>'                  call the built-in job tool (debugging)
  mote job-serve ...                 internal detached job runner
  mote --version | --help

ENV:
  MOTE_HOME         data dir (default ~/.mote)
  MOTE_BASE_URL     OpenAI-compatible base URL
  MOTE_MODEL        model name
  MOTE_API_KEY      API key
  MOTE_API_KEY_ENV  env var holding the API key (default OPENAI_API_KEY)
  MOTE_SYSTEM       system prompt
  MOTE_EXTENSIONS   extension dirs separated by ; (Windows) or : (Unix)"
}

fn load_agent() -> Result<Agent, String> {
    let (config, home) = Config::load()?;
    Agent::new(config, home)
}

fn parse_common(args: &[String]) -> (Option<String>, Vec<String>) {
    let mut session = None;
    let mut rest = Vec::new();
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--session" {
            index += 1;
            session = args.get(index).cloned();
        } else {
            rest.push(args[index].clone());
        }
        index += 1;
    }
    (session, rest)
}

fn split_media_args(args: &[String]) -> Result<(Vec<ContentBlock>, Vec<String>), String> {
    let mut media = Vec::new();
    let mut rest = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let kind = match args[index].as_str() {
            "--image" => Some("image"),
            "--audio" => Some("audio"),
            "--file" => Some("file"),
            _ => None,
        };
        if let Some(kind) = kind {
            index += 1;
            let path = args
                .get(index)
                .ok_or_else(|| format!("`--{kind}` needs a file path"))?;
            media.push(read_media_block(kind, Path::new(path))?);
        } else {
            rest.push(args[index].clone());
        }
        index += 1;
    }
    Ok((media, rest))
}

fn read_media_block(kind: &str, path: &Path) -> Result<ContentBlock, String> {
    let bytes = fs::read(path).map_err(|error| format!("read {}: {error}", path.display()))?;
    let mime_type = mime_for_path(path, kind);
    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .map(str::to_owned);
    let block = match kind {
        "image" => ContentBlock::image(mime_type, data),
        "audio" => ContentBlock::audio(mime_type, data),
        _ => ContentBlock::file(mime_type, data),
    };
    Ok(match block {
        ContentBlock::Image {
            mime_type,
            data,
            artifact,
            ..
        } => ContentBlock::Image {
            mime_type,
            data,
            artifact,
            name,
        },
        ContentBlock::Audio {
            mime_type,
            data,
            artifact,
            ..
        } => ContentBlock::Audio {
            mime_type,
            data,
            artifact,
            name,
        },
        ContentBlock::File {
            mime_type,
            data,
            artifact,
            ..
        } => ContentBlock::File {
            mime_type,
            data,
            artifact,
            name,
        },
        other => other,
    })
}

fn mime_for_path(path: &Path, kind: &str) -> String {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mime = match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "m4a" => "audio/mp4",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "pdf" => "application/pdf",
        "txt" => "text/plain",
        "json" => "application/json",
        _ => match kind {
            "image" => "application/octet-stream",
            "audio" => "application/octet-stream",
            _ => "application/octet-stream",
        },
    };
    mime.to_owned()
}

fn command_run(args: &[String]) -> Result<(), String> {
    let (session, rest) = parse_common(args);
    let (media, rest) = split_media_args(&rest)?;
    let prompt = rest.join(" ");
    if prompt.trim().is_empty() && media.is_empty() {
        return Err(String::from("`run` needs a prompt or a media file"));
    }
    let session = session.unwrap_or_else(|| String::from("default"));
    let agent = load_agent()?;
    let mut sink = PrintSink { show_tools: true };
    if media.is_empty() {
        agent.run_turn(&session, &prompt, &mut sink)?;
    } else {
        agent.run_turn_with_parts(&session, &prompt, media, &mut sink)?;
    }
    println!();
    Ok(())
}

fn command_chat(args: &[String]) -> Result<(), String> {
    use std::io::BufRead;
    let (session, _) = parse_common(args);
    let session = session.unwrap_or_else(|| String::from("default"));
    let agent = load_agent()?;
    eprintln!("mote chat (session: {session}) — Ctrl+Z then Enter to exit");
    let stdin = std::io::stdin();
    let mut reader = stdin.lock();
    let mut bytes = Vec::new();
    loop {
        eprint!("> ");
        let _ = std::io::stderr().flush();
        bytes.clear();
        let read = reader
            .read_until(b'\n', &mut bytes)
            .map_err(|error| format!("read stdin: {error}"))?;
        if read == 0 {
            eprintln!();
            break;
        }
        let line = String::from_utf8_lossy(&bytes);
        let prompt = line.trim();
        if prompt.is_empty() {
            continue;
        }
        let mut sink = PrintSink { show_tools: true };
        if let Err(error) = agent.run_turn(&session, prompt, &mut sink) {
            eprintln!("error: {error}");
        }
        println!();
    }
    Ok(())
}

fn command_serve() -> Result<(), String> {
    let agent = Arc::new(load_agent()?);
    let out = Arc::new(Mutex::new(std::io::stdout()));
    let state = Arc::new(ServeState {
        out: out.clone(),
        queues: Mutex::new(HashMap::new()),
        active: Mutex::new(HashMap::new()),
    });
    let stdin = std::io::stdin();
    let mut workers: Vec<thread::JoinHandle<()>> = Vec::new();
    for line in stdin.lock().lines() {
        let line = line.map_err(|error| format!("read stdin: {error}"))?;
        if line.trim().is_empty() {
            continue;
        }
        let request: Value = match serde_json::from_str(&line) {
            Ok(value) => value,
            Err(error) => {
                write_json(
                    &out,
                    &json!({ "type": "error", "message": format!("invalid request JSON: {error}") }),
                );
                continue;
            }
        };
        let id = request.get("id").cloned();
        let kind = request
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match kind {
            "send" => {
                let text = request
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let session = request
                    .get("session")
                    .and_then(Value::as_str)
                    .unwrap_or("default")
                    .to_owned();
                let parts = match request.get("media").or_else(|| request.get("parts")) {
                    None | Some(Value::Null) => Vec::new(),
                    Some(value) => match serde_json::from_value::<Vec<ContentBlock>>(value.clone())
                    {
                        Ok(parts) => parts,
                        Err(error) => {
                            write_json(
                                &out,
                                &json!({
                                    "type": "error",
                                    "id": id,
                                    "session": session,
                                    "message": format!("invalid media: {error}"),
                                }),
                            );
                            continue;
                        }
                    },
                };
                if parts.iter().any(ContentBlock::is_text) {
                    write_json(
                        &out,
                        &json!({
                            "type": "error",
                            "id": id,
                            "session": session,
                            "message": "media only accepts image, audio or file blocks; put text in `text`",
                        }),
                    );
                    continue;
                }
                if text.trim().is_empty() && parts.is_empty() {
                    write_json(
                        &out,
                        &json!({ "type": "error", "id": id, "session": session, "message": "text is required" }),
                    );
                    continue;
                }
                let job = SendJob {
                    id,
                    session,
                    text: text.to_owned(),
                    parts,
                    cancel: CancelToken::new(),
                };
                if let Some(worker) = enqueue_send(&state, &agent, job) {
                    workers.push(worker);
                }
            }
            "cancel" => {
                let target = request.get("target");
                let session = request.get("session").and_then(Value::as_str);
                let response = if target.is_none() && session.is_none() {
                    json!({
                        "type": "error",
                        "id": id,
                        "message": "cancel requires target or session",
                    })
                } else {
                    let count = cancel_sends(&state, target, session);
                    json!({
                        "type": "cancelled",
                        "id": id,
                        "target": target.cloned(),
                        "session": session,
                        "count": count,
                    })
                };
                write_json(&out, &response);
            }
            "hello" | "ping" => {
                let response = json!({
                    "type": "hello",
                    "id": id,
                    "protocol": PROTOCOL_VERSION,
                    "version": env!("CARGO_PKG_VERSION"),
                    "capabilities": SERVE_CAPABILITIES,
                });
                write_json(&out, &response);
            }
            "list_sessions" => {
                let response = match agent.store().list_details() {
                    Ok(details) => {
                        let sessions: Vec<String> =
                            details.iter().map(|summary| summary.id.clone()).collect();
                        json!({
                            "type": "sessions",
                            "id": id,
                            "sessions": sessions,
                            "details": details,
                        })
                    }
                    Err(error) => json!({ "type": "error", "id": id, "message": error }),
                };
                write_json(&out, &response);
            }
            "list_tools" => {
                let response = json!({ "type": "tools", "id": id, "tools": agent.tool_names() });
                write_json(&out, &response);
            }
            "rename" => {
                let session = request
                    .get("session")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let new_session = request
                    .get("new_session")
                    .and_then(Value::as_str)
                    .filter(|value| !value.trim().is_empty());
                let title = request.get("title").and_then(Value::as_str);
                let response = if session.trim().is_empty()
                    || (new_session.is_none() && title.is_none())
                {
                    json!({
                        "type": "error",
                        "id": id,
                        "message": "rename requires session and title or new_session",
                    })
                } else {
                    let result = (|| -> Result<Value, String> {
                        if let Some(title) = title {
                            agent.store().set_title(session, title)?;
                        }
                        let final_session = if let Some(new_session) = new_session {
                            agent.store().rename_id(session, new_session)?;
                            new_session
                        } else {
                            session
                        };
                        let summary = agent.store().summary(final_session)?;
                        Ok(json!({
                            "type": "renamed",
                            "id": id,
                            "session": summary.id,
                            "title": summary.title,
                        }))
                    })();
                    match result {
                        Ok(value) => value,
                        Err(error) => {
                            json!({ "type": "error", "id": id, "session": session, "message": error })
                        }
                    }
                };
                write_json(&out, &response);
            }
            "delete" => {
                let session = request
                    .get("session")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let response = if session.trim().is_empty() {
                    json!({ "type": "error", "id": id, "message": "session is required" })
                } else {
                    match agent.store().delete(session) {
                        Ok(true) => json!({ "type": "deleted", "id": id, "session": session }),
                        Ok(false) => json!({
                            "type": "error",
                            "id": id,
                            "session": session,
                            "message": format!("session `{session}` not found"),
                        }),
                        Err(error) => {
                            json!({ "type": "error", "id": id, "session": session, "message": error })
                        }
                    }
                };
                write_json(&out, &response);
            }
            "export" => {
                let session = request
                    .get("session")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let response = if session.trim().is_empty() {
                    json!({ "type": "error", "id": id, "message": "session is required" })
                } else {
                    let result = (|| -> Result<Value, String> {
                        let summary = agent.store().summary(session)?;
                        let messages = agent.store().load(session)?;
                        Ok(json!({
                            "type": "export",
                            "id": id,
                            "session": session,
                            "title": summary.title,
                            "updated_at": summary.updated_at,
                            "message_count": messages.len(),
                            "messages": messages,
                        }))
                    })();
                    match result {
                        Ok(value) => value,
                        Err(error) => {
                            json!({ "type": "error", "id": id, "session": session, "message": error })
                        }
                    }
                };
                write_json(&out, &response);
            }
            "inspect" => {
                let session = request
                    .get("session")
                    .and_then(Value::as_str)
                    .unwrap_or("default");
                let prompt = request.get("prompt").and_then(Value::as_str);
                let response = match agent.inspect_context(session, prompt) {
                    Ok(context) => json!({ "type": "context", "id": id, "context": context }),
                    Err(error) => {
                        json!({ "type": "error", "id": id, "session": session, "message": error })
                    }
                };
                write_json(&out, &response);
            }
            "reload" => {
                let response = match agent.reload_all() {
                    Ok(tools) => json!({ "type": "reloaded", "id": id, "tools": tools }),
                    Err(error) => json!({ "type": "error", "id": id, "message": error }),
                };
                write_json(&out, &response);
            }
            "mount" => {
                let dir = request.get("dir").and_then(Value::as_str).unwrap_or("");
                let response = match agent.mount_extension_dir(dir) {
                    Ok(tools) => json!({ "type": "reloaded", "id": id, "tools": tools }),
                    Err(error) => json!({ "type": "error", "id": id, "message": error }),
                };
                write_json(&out, &response);
            }
            "unmount" => {
                let dir = request.get("dir").and_then(Value::as_str).unwrap_or("");
                let response = match agent.unmount_extension_dir(dir) {
                    Ok(tools) => json!({ "type": "reloaded", "id": id, "tools": tools }),
                    Err(error) => json!({ "type": "error", "id": id, "message": error }),
                };
                write_json(&out, &response);
            }
            other => {
                let response = json!({
                    "type": "error",
                    "id": id,
                    "message": format!("unknown request type `{other}`"),
                });
                write_json(&out, &response);
            }
        }
    }
    for worker in workers {
        let _ = worker.join();
    }
    Ok(())
}

fn command_sessions() -> Result<(), String> {
    let (_, home) = Config::load()?;
    let store = SessionStore::new(&home);
    for id in store.list()? {
        println!("{id}");
    }
    Ok(())
}

fn command_job(args: &[String]) -> Result<(), String> {
    let raw = args.join(" ");
    let arguments: Value = serde_json::from_str(if raw.trim().is_empty() { "{}" } else { &raw })
        .map_err(|error| format!("invalid job JSON: {error}"))?;
    let (_, home) = Config::load()?;
    let session = mote::config::env_value("SESSION").unwrap_or_else(|| String::from("default"));
    let response = mote::job::handle_tool(&home, &session, &arguments);
    println!("{response}");
    Ok(())
}

fn command_tools() -> Result<(), String> {
    let (config, home) = Config::load()?;
    let dirs = config.extension_paths(&home);
    let set = ToolSet::load(&dirs)?;
    let tools: Vec<Value> = set
        .tools
        .iter()
        .map(|tool| {
            json!({
                "name": tool.name,
                "description": tool.description,
                "command": tool.command,
                "args": tool.args,
                "persistent": tool.persistent,
                "dangerous": tool.dangerous,
                "path": tool.path.to_string_lossy(),
            })
        })
        .collect();
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({ "tools": tools })).unwrap_or_default()
    );
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("job-serve") {
        mote::job::serve(&args[1..]);
    }
    if args.is_empty() || matches!(args[0].as_str(), "--help" | "-h" | "help") {
        println!("{}", usage());
        return ExitCode::SUCCESS;
    }
    if matches!(args[0].as_str(), "--version" | "-V") {
        println!("mote {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let result = match args[0].as_str() {
        "run" => command_run(&args[1..]),
        "chat" => command_chat(&args[1..]),
        "serve" => command_serve(),
        "sessions" => command_sessions(),
        "inspect" => command_inspect(&args[1..]),
        "tools" => command_tools(),
        "job" => command_job(&args[1..]),
        other => Err(format!("unknown command `{other}`; try --help")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
