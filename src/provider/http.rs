use std::collections::HashMap;
use std::io::BufReader;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};

use super::parse::{parse_json_response, parse_sse_stream_cancellable};
use super::{ChatResult, retry_delay_ms};
use crate::cancel::CANCELLED;

pub struct Provider {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub headers: HashMap<String, String>,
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
    on_text: impl FnMut(&str),
) -> Result<ChatResult, String> {
    stream_chat_cancellable(provider, messages, tools, on_text, || false)
}

pub fn stream_chat_cancellable(
    provider: &Provider,
    messages: &[Value],
    tools: &[Value],
    mut on_text: impl FnMut(&str),
    should_cancel: impl Fn() -> bool,
) -> Result<ChatResult, String> {
    let attempts = provider.max_retries.saturating_add(1);
    let mut last_error = String::new();
    for attempt in 0..attempts {
        if should_cancel() {
            return Err(CANCELLED.to_owned());
        }
        let mut emitted = false;
        let result = stream_once(
            provider,
            messages,
            tools,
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
                let retryable = is_retryable(&error);
                last_error = error;
                if emitted || !retryable || attempt + 1 >= attempts {
                    return Err(last_error);
                }
                std::thread::sleep(Duration::from_millis(retry_delay_ms(attempt)));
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
    let mut builder = ureq::Agent::config_builder().http_status_as_error(false);
    if timeout_ms > 0 {
        let timeout = Duration::from_millis(timeout_ms);
        builder = builder
            .timeout_connect(Some(timeout.min(Duration::from_secs(15))))
            .timeout_per_read(Some(timeout))
            .timeout_per_write(Some(timeout));
    }
    let agent = ureq::Agent::new_with_config(builder.build());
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
    should_cancel: &dyn Fn() -> bool,
) -> Result<ChatResult, String> {
    if should_cancel() {
        return Err(CANCELLED.to_owned());
    }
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
        .header("content-type", "application/json");
    for (key, value) in &provider.headers {
        if !key.eq_ignore_ascii_case("content-type") && !key.eq_ignore_ascii_case("authorization") {
            request = request.header(key.as_str(), value.as_str());
        }
    }
    if !provider.api_key.trim().is_empty() {
        let bearer = format!("Bearer {}", provider.api_key.trim());
        request = request.header("authorization", bearer.as_str());
    }
    let payload = body.to_string();
    let response = match request.send(payload.as_str()) {
        Ok(response) => response,
        Err(error) => return Err(format!("provider request failed: {error}")),
    };
    if should_cancel() {
        return Err(CANCELLED.to_owned());
    }
    let status = response.status().as_u16();
    if status >= 400 {
        let mut body = response.into_body();
        let text = body.read_to_string().unwrap_or_default();
        let detail = text.trim();
        if detail.is_empty() {
            return Err(format!("provider HTTP {status}"));
        }
        return Err(format!("provider HTTP {status}: {detail}"));
    }
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let result = if content_type.contains("text/event-stream") {
        let reader = response.into_body().into_reader();
        parse_sse_stream_cancellable(BufReader::new(reader), on_text, should_cancel)?
    } else {
        let mut body = response.into_body();
        let text = body
            .read_to_string()
            .map_err(|error| format!("read provider response: {error}"))?;
        if should_cancel() {
            return Err(CANCELLED.to_owned());
        }
        parse_json_response(&text, on_text)?
    };
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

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
            headers: HashMap::new(),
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
