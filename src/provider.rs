use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::time::Duration;

use serde_json::{Value, json};

use crate::store::ToolCall;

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
    let timeout = Duration::from_millis(provider.timeout_ms.max(1));
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(timeout.min(Duration::from_secs(15)))
        .timeout_read(timeout)
        .timeout_write(timeout)
        .build();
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
    fn classifies_retryable_errors() {
        assert!(is_retryable("provider HTTP 500: boom"));
        assert!(is_retryable("provider HTTP 429: slow down"));
        assert!(is_retryable("provider request failed: connection reset"));
        assert!(!is_retryable("provider HTTP 401: bad key"));
        assert!(!is_retryable("parse SSE event: bad"));
    }
}
