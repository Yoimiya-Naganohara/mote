use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};

use crate::config::ProviderProcessConfig;
use crate::store::ToolCall;
use crate::tools::{child_env_for, run_process};

#[derive(Clone, Debug, Default)]
pub struct ChatResult {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
}

pub struct Provider {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub headers: std::collections::HashMap<String, String>,
    pub timeout_ms: u64,
    pub max_retries: usize,
}

pub struct ProcessProvider {
    pub command: String,
    pub args: Vec<String>,
    pub env: std::collections::HashMap<String, String>,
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
        mut on_text: impl FnMut(&str),
    ) -> Result<ChatResult, String> {
        let request = json!({
            "model": model,
            "messages": messages,
            "tools": tools,
            "stream": true,
        });
        let envs = child_env_for(&self.inherit_env, &self.env);
        let attempts = self.max_retries.saturating_add(1);
        let mut last_error = String::new();
        for attempt in 0..attempts {
            let output = match run_process(
                &self.command,
                &self.args,
                envs.clone(),
                None,
                &format!("{request}\n"),
                self.timeout_ms.max(1),
            ) {
                Ok(output) => output,
                Err(error) => {
                    last_error = format!("provider process: {error}");
                    if attempt + 1 >= attempts {
                        return Err(last_error);
                    }
                    std::thread::sleep(Duration::from_millis(
                        200u64.saturating_mul(1u64 << attempt.min(4)).min(3000),
                    ));
                    continue;
                }
            };
            if !output.status.success() {
                let detail = if output.stderr.trim().is_empty() {
                    output.stdout.trim()
                } else {
                    output.stderr.trim()
                };
                last_error = format!(
                    "provider process exited {}: {detail}",
                    output.status.code().unwrap_or(-1)
                );
                if attempt + 1 >= attempts {
                    return Err(last_error);
                }
                std::thread::sleep(Duration::from_millis(
                    200u64.saturating_mul(1u64 << attempt.min(4)).min(3000),
                ));
                continue;
            }
            let mut result = ChatResult::default();
            for line in output.stdout.lines() {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                let value: Value = serde_json::from_str(line)
                    .map_err(|error| format!("provider process event: {error}: {line}"))?;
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
                        return Err(format!("provider process error: {message}"));
                    }
                    "done" => break,
                    _ => {}
                }
            }
            return Ok(result);
        }
        Err(last_error)
    }
}

fn is_retryable(error: &str) -> bool {
    error.starts_with("provider HTTP 429")
        || error.starts_with("provider HTTP 5")
        || error.starts_with("provider request failed")
        || error.contains("timed out")
        || error.contains("connection")
}

pub fn chat_url(base_url: &str) -> String {
    let base = base_url.trim_end_matches('/');
    if base.ends_with("/chat/completions") {
        base.to_owned()
    } else {
        format!("{base}/chat/completions")
    }
}

pub fn stream_chat(
    provider: &Provider,
    messages: &[Value],
    tools: &[Value],
    mut on_text: impl FnMut(&str),
) -> Result<ChatResult, String> {
    let attempts = provider.max_retries.saturating_add(1);
    let mut last_error = String::new();
    for attempt in 0..attempts {
        let mut emitted = false;
        let result = stream_once(provider, messages, tools, &mut |text| {
            emitted = true;
            on_text(text);
        });
        match result {
            Ok(result) => return Ok(result),
            Err(error) => {
                let retryable = is_retryable(&error);
                last_error = error;
                if emitted || !retryable || attempt + 1 >= attempts {
                    return Err(last_error);
                }
                let backoff = 200u64.saturating_mul(1u64 << attempt.min(4));
                std::thread::sleep(Duration::from_millis(backoff.min(3000)));
            }
        }
    }
    Err(last_error)
}

fn http_agent(timeout_ms: u64) -> ureq::Agent {
    static AGENTS: OnceLock<Mutex<HashMap<u64, ureq::Agent>>> = OnceLock::new();
    let map = AGENTS.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(agent) = map
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(&timeout_ms)
    {
        return agent.clone();
    }
    let timeout = Duration::from_millis(timeout_ms.max(1));
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(timeout.min(Duration::from_secs(15)))
        .timeout_read(timeout)
        .timeout_write(timeout)
        .build();
    map.lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(timeout_ms, agent.clone());
    agent
}

fn stream_once(
    provider: &Provider,
    messages: &[Value],
    tools: &[Value],
    on_text: &mut dyn FnMut(&str),
) -> Result<ChatResult, String> {
    let mut body = json!({
        "model": provider.model,
        "messages": messages,
        "stream": true,
    });
    if !tools.is_empty()
        && let Some(object) = body.as_object_mut()
    {
        object.insert(String::from("tools"), Value::Array(tools.to_vec()));
    }
    let agent = http_agent(provider.timeout_ms);
    let mut request = agent
        .post(&chat_url(&provider.base_url))
        .set("content-type", "application/json");
    for (key, value) in &provider.headers {
        if !key.eq_ignore_ascii_case("content-type") && !key.eq_ignore_ascii_case("authorization") {
            request = request.set(key, value);
        }
    }
    if !provider.api_key.trim().is_empty() {
        request = request.set(
            "authorization",
            &format!("Bearer {}", provider.api_key.trim()),
        );
    }
    let response = match request.send_string(&body.to_string()) {
        Ok(response) => response,
        Err(ureq::Error::Status(code, response)) => {
            let text = response.into_string().unwrap_or_default();
            let detail = text.trim();
            if detail.is_empty() {
                return Err(format!("provider HTTP {code}"));
            }
            return Err(format!("provider HTTP {code}: {detail}"));
        }
        Err(error) => return Err(format!("provider request failed: {error}")),
    };
    let content_type = response
        .header("content-type")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let result = if content_type.contains("text/event-stream") {
        let reader = response.into_reader();
        parse_sse_stream(BufReader::new(reader), on_text)?
    } else {
        let text = response
            .into_string()
            .map_err(|error| format!("read provider response: {error}"))?;
        parse_json_response(&text, on_text)?
    };
    Ok(result)
}

pub fn parse_sse_stream<R: BufRead>(
    mut reader: R,
    on_text: &mut (impl FnMut(&str) + ?Sized),
) -> Result<ChatResult, String> {
    let mut result = ChatResult::default();
    let mut line = String::new();
    let mut pending_calls: BTreeMap<u64, ToolCall> = Default::default();
    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|error| format!("read SSE: {error}"))?;
        if read == 0 {
            break;
        }
        let trimmed = line.trim();
        let Some(data) = trimmed.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data == "[DONE]" {
            break;
        }
        if data.is_empty() {
            continue;
        }
        let value: Value = serde_json::from_str(data)
            .map_err(|error| format!("parse SSE event: {error}: {data}"))?;
        if let Some(error) = value.get("error") {
            return Err(format!("provider stream error: {error}"));
        }
        let Some(choice) = value
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|choices| choices.first())
        else {
            continue;
        };
        let delta = choice.get("delta").or_else(|| choice.get("message"));
        if let Some(delta) = delta {
            if let Some(text) = delta.get("content").and_then(Value::as_str)
                && !text.is_empty()
            {
                result.text.push_str(text);
                on_text(text);
            }
            if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
                for (position, call) in calls.iter().enumerate() {
                    let index = call
                        .get("index")
                        .and_then(Value::as_u64)
                        .unwrap_or(position as u64);
                    let entry = pending_calls.entry(index).or_insert_with(|| ToolCall {
                        id: String::new(),
                        name: String::new(),
                        arguments: String::new(),
                    });
                    if let Some(id) = call.get("id").and_then(Value::as_str)
                        && !id.is_empty()
                    {
                        entry.id = id.to_owned();
                    }
                    let function = call.get("function");
                    if let Some(name) = function
                        .and_then(|item| item.get("name"))
                        .and_then(Value::as_str)
                        && !name.is_empty()
                    {
                        entry.name = name.to_owned();
                    }
                    if let Some(arguments) = function
                        .and_then(|item| item.get("arguments"))
                        .and_then(Value::as_str)
                    {
                        entry.arguments.push_str(arguments);
                    }
                }
            }
        }
    }
    result.tool_calls = pending_calls.into_values().collect();
    Ok(result)
}

pub fn parse_json_response(
    text: &str,
    on_text: &mut (impl FnMut(&str) + ?Sized),
) -> Result<ChatResult, String> {
    let value: Value =
        serde_json::from_str(text).map_err(|error| format!("parse provider JSON: {error}"))?;
    if let Some(error) = value.get("error") {
        return Err(format!("provider error: {error}"));
    }
    let Some(message) = value
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"))
    else {
        return Err(String::from("provider response has no message"));
    };
    let mut result = ChatResult::default();
    if let Some(content) = message.get("content").and_then(Value::as_str)
        && !content.is_empty()
    {
        result.text = content.to_owned();
        on_text(content);
    }
    if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
        for call in calls {
            let id = call.get("id").and_then(Value::as_str).unwrap_or_default();
            let function = call.get("function");
            let name = function
                .and_then(|item| item.get("name"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let arguments = function
                .and_then(|item| item.get("arguments"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            result.tool_calls.push(ToolCall {
                id: id.to_owned(),
                name: name.to_owned(),
                arguments: arguments.to_owned(),
            });
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn joins_chat_url() {
        assert_eq!(
            chat_url("http://127.0.0.1:9/v1/"),
            "http://127.0.0.1:9/v1/chat/completions"
        );
        assert_eq!(
            chat_url("http://x/v1/chat/completions"),
            "http://x/v1/chat/completions"
        );
    }

    #[test]
    fn parses_streamed_text_and_tool_calls() {
        let sse = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"hel\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"function\":{\"name\":\"echo\",\"arguments\":\"{\\\"text\\\":\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"hi\\\"}\"}}]}}]}\n\n",
            "data: [DONE]\n\n"
        );
        let mut streamed = String::new();
        let result = parse_sse_stream(Cursor::new(sse), &mut |text| streamed.push_str(text))
            .expect("parse SSE");
        assert_eq!(streamed, "hello");
        assert_eq!(result.text, "hello");
        assert_eq!(result.tool_calls.len(), 1);
        assert_eq!(result.tool_calls[0].id, "c1");
        assert_eq!(result.tool_calls[0].name, "echo");
        assert_eq!(result.tool_calls[0].arguments, "{\"text\":\"hi\"}");
    }

    #[test]
    fn parses_non_stream_json_response() {
        let body = json!({
            "choices": [{
                "message": {
                    "content": "done",
                    "tool_calls": [{
                        "id": "c2",
                        "function": { "name": "job", "arguments": "{\"operation\":\"list\"}" }
                    }]
                }
            }]
        })
        .to_string();
        let result = parse_json_response(&body, &mut |_| {}).expect("parse JSON");
        assert_eq!(result.text, "done");
        assert_eq!(result.tool_calls[0].name, "job");
    }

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
            env: std::collections::HashMap::new(),
            inherit_env: Vec::new(),
            timeout_ms: 5000,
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
    fn retries_transient_http_errors_before_streaming() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            for attempt in 0..2 {
                let (mut stream, _) = listener.accept().expect("accept");
                let mut buffer = Vec::new();
                let mut chunk = [0u8; 4096];
                let header_end = loop {
                    let read = stream.read(&mut chunk).expect("read request");
                    if read == 0 {
                        break None;
                    }
                    buffer.extend_from_slice(&chunk[..read]);
                    if let Some(position) =
                        buffer.windows(4).position(|window| window == b"\r\n\r\n")
                    {
                        break Some(position + 4);
                    }
                };
                if let Some(header_end) = header_end {
                    let headers = String::from_utf8_lossy(&buffer[..header_end]);
                    let length = headers
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            if name.eq_ignore_ascii_case("content-length") {
                                value.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    while buffer.len() < header_end + length {
                        let read = stream.read(&mut chunk).expect("read body");
                        if read == 0 {
                            break;
                        }
                        buffer.extend_from_slice(&chunk[..read]);
                    }
                }
                if attempt == 0 {
                    let _ = stream.write_all(
                        b"HTTP/1.1 500 Internal Server Error\r\nContent-Type: text/plain\r\nContent-Length: 4\r\nConnection: close\r\n\r\nfail",
                    );
                } else {
                    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}"
                    );
                    let _ = stream.write_all(response.as_bytes());
                }
                let _ = stream.flush();
            }
        });
        let provider = Provider {
            base_url: format!("http://127.0.0.1:{port}"),
            api_key: String::new(),
            model: String::from("m"),
            headers: std::collections::HashMap::new(),
            timeout_ms: 5000,
            max_retries: 1,
        };
        let mut text = String::new();
        let result = stream_chat(&provider, &[], &[], |delta| text.push_str(delta))
            .expect("retry should succeed");
        assert_eq!(text, "ok");
        assert_eq!(result.text, "ok");
        server.join().expect("server");
    }

    #[test]
    fn classifies_retryable_errors() {
        assert!(is_retryable("provider HTTP 500: boom"));
        assert!(is_retryable("provider HTTP 429: slow down"));
        assert!(is_retryable("provider request failed: connection reset"));
        assert!(!is_retryable("provider HTTP 401: bad key"));
        assert!(!is_retryable("parse SSE event: bad"));
    }
}
