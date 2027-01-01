//! Thin HTTP/SSE client for `examples/http-bridge.js`.
//!
//! The UI works the same on Windows (local bridge) and Android (`adb reverse`
//! makes the PC bridge available at `127.0.0.1:8787`).

use base64::Engine as _;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Bridge {
    base_url: String,
    token: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: String,
    pub title: String,
    pub updated_at: u64,
    pub message_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaAttachment {
    pub kind: String,
    pub mime_type: String,
    pub data: Option<String>,
    pub artifact: Option<String>,
    pub name: String,
}

impl MediaAttachment {
    pub fn image(mime_type: impl Into<String>, data: String, name: impl Into<String>) -> Self {
        Self {
            kind: String::from("image"),
            mime_type: mime_type.into(),
            data: Some(data),
            artifact: None,
            name: name.into(),
        }
    }

    pub fn base64_data(&self) -> Option<&str> {
        self.data.as_deref()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryMessage {
    pub role: String,
    pub text: String,
    pub media: Vec<MediaAttachment>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamEvent {
    Delta(String),
    ToolCall { name: String, arguments: String },
    ToolProgress { name: String, text: String },
    ToolResult { name: String, text: String },
    Done { text: String },
    Error { message: String, cancelled: bool },
}

impl Bridge {
    pub fn new(base_url: impl Into<String>, token: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            token: token.into(),
        }
    }

    pub fn from_env() -> Self {
        let base_url = std::env::var("MOTE_BRIDGE_URL")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| String::from("http://127.0.0.1:8787"));
        let token = std::env::var("MOTE_BRIDGE_TOKEN").ok().unwrap_or_default();
        Self::new(base_url, token)
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn sessions(&self) -> Result<Vec<SessionInfo>, String> {
        let value = self.get_json("/sessions")?;
        Ok(parse_sessions_response(&value))
    }

    pub fn history(&self, session: &str) -> Result<Vec<HistoryMessage>, String> {
        let value = self.post_json("/sessions/export", &json!({ "session": session }))?;
        let mut messages = parse_export_messages(&value);
        self.resolve_artifacts(&mut messages);
        Ok(messages)
    }

    fn resolve_artifacts(&self, messages: &mut [HistoryMessage]) {
        for message in messages {
            for media in &mut message.media {
                if media.data.is_some() {
                    continue;
                }
                let Some(name) = media
                    .artifact
                    .as_deref()
                    .and_then(|artifact| artifact.strip_prefix("artifacts/media/"))
                else {
                    continue;
                };
                if name.is_empty()
                    || !name
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
                    || name.contains("..")
                {
                    continue;
                }
                if let Ok(bytes) = self.get_bytes(&format!("/artifacts/media/{name}")) {
                    media.data = Some(base64::engine::general_purpose::STANDARD.encode(bytes));
                }
            }
        }
    }

    pub fn cancel(&self, session: &str) -> Result<(), String> {
        let _ = self.post_json("/cancel", &json!({ "session": session }))?;
        Ok(())
    }

    pub fn rename(&self, session: &str, title: &str) -> Result<(), String> {
        let _ = self.post_json(
            "/sessions/rename",
            &json!({ "session": session, "title": title }),
        )?;
        Ok(())
    }

    pub fn delete(&self, session: &str) -> Result<(), String> {
        let _ = self.post_json("/sessions/delete", &json!({ "session": session }))?;
        Ok(())
    }

    pub fn send<F>(
        &self,
        session: &str,
        text: &str,
        media: &[MediaAttachment],
        on_event: &mut F,
    ) -> Result<(), String>
    where
        F: FnMut(StreamEvent),
    {
        let mut payload = json!({ "session": session, "text": text });
        let parts: Vec<Value> = media
            .iter()
            .filter_map(|attachment| {
                let data = attachment.base64_data()?;
                let mut part = json!({
                    "type": attachment.kind,
                    "mime_type": attachment.mime_type,
                    "data": data,
                });
                if !attachment.name.trim().is_empty() {
                    part["name"] = Value::String(attachment.name.clone());
                }
                Some(part)
            })
            .collect();
        if !parts.is_empty() {
            payload["media"] = Value::Array(parts);
        }
        let body = payload.to_string();
        let response = self.post_raw("/send", &body)?;
        let mut body = response.into_body();
        let reader = BufReader::new(body.as_reader());
        parse_sse_reader(reader, on_event)
    }

    fn get_bytes(&self, path: &str) -> Result<Vec<u8>, String> {
        let url = format!("{}{path}", self.base_url);
        let mut request = http_agent().get(&url);
        if !self.token.is_empty() {
            let auth = format!("Bearer {}", self.token);
            request = request.header("authorization", auth.as_str());
        }
        let mut response = request
            .call()
            .map_err(|error| format!("GET {path} failed: {error}"))?;
        let status = response.status().as_u16();
        if status >= 400 {
            return Err(format!("GET {path} HTTP {status}"));
        }
        let mut bytes = Vec::new();
        response
            .body_mut()
            .as_reader()
            .read_to_end(&mut bytes)
            .map_err(|error| format!("GET {path} read failed: {error}"))?;
        Ok(bytes)
    }

    fn get_json(&self, path: &str) -> Result<Value, String> {
        let url = format!("{}{path}", self.base_url);
        let mut request = http_agent().get(&url);
        if !self.token.is_empty() {
            let auth = format!("Bearer {}", self.token);
            request = request.header("authorization", auth.as_str());
        }
        let mut response = request
            .call()
            .map_err(|error| format!("GET {path} failed: {error}"))?;
        let status = response.status().as_u16();
        let body = response
            .body_mut()
            .read_to_string()
            .map_err(|error| format!("GET {path} read failed: {error}"))?;
        if status >= 400 {
            return Err(http_error("GET", path, status, &body));
        }
        serde_json::from_str(&body).map_err(|error| format!("GET {path} invalid JSON: {error}"))
    }

    fn post_json(&self, path: &str, payload: &Value) -> Result<Value, String> {
        let response = self.post_raw(path, &payload.to_string())?;
        let mut body = response.into_body();
        let text = body
            .read_to_string()
            .map_err(|error| format!("POST {path} read failed: {error}"))?;
        serde_json::from_str(&text).map_err(|error| format!("POST {path} invalid JSON: {error}"))
    }

    fn post_raw(
        &self,
        path: &str,
        payload: &str,
    ) -> Result<ureq::http::Response<ureq::Body>, String> {
        let url = format!("{}{path}", self.base_url);
        let mut request = http_agent()
            .post(&url)
            .header("content-type", "application/json");
        if !self.token.is_empty() {
            let auth = format!("Bearer {}", self.token);
            request = request.header("authorization", auth.as_str());
        }
        let response = request
            .send(payload)
            .map_err(|error| format!("POST {path} failed: {error}"))?;
        let status = response.status().as_u16();
        if status >= 400 {
            let mut body = response.into_body();
            let text = body.read_to_string().unwrap_or_default();
            return Err(http_error("POST", path, status, &text));
        }
        Ok(response)
    }
}

fn http_agent() -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_per_read(Some(Duration::from_secs(300)))
        .build();
    ureq::Agent::new_with_config(config)
}

fn http_error(method: &str, path: &str, status: u16, body: &str) -> String {
    let detail = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| {
            value
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| body.trim().to_owned());
    let detail: String = detail.chars().take(300).collect();
    if detail.is_empty() {
        format!("{method} {path} HTTP {status}")
    } else {
        format!("{method} {path} HTTP {status}: {detail}")
    }
}

pub fn parse_sessions_response(value: &Value) -> Vec<SessionInfo> {
    if let Some(details) = value.get("details").and_then(Value::as_array) {
        let sessions: Vec<SessionInfo> = details
            .iter()
            .filter_map(|detail| {
                let id = detail.get("id")?.as_str()?.to_owned();
                let title = detail
                    .get("title")
                    .and_then(Value::as_str)
                    .filter(|title| !title.is_empty())
                    .unwrap_or(&id)
                    .to_owned();
                Some(SessionInfo {
                    id,
                    title,
                    updated_at: detail
                        .get("updated_at")
                        .and_then(Value::as_u64)
                        .unwrap_or(0),
                    message_count: detail
                        .get("message_count")
                        .and_then(Value::as_u64)
                        .unwrap_or(0) as usize,
                })
            })
            .collect();
        if !sessions.is_empty()
            || value
                .get("sessions")
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty)
        {
            return sessions;
        }
    }
    value
        .get("sessions")
        .and_then(Value::as_array)
        .map(|sessions| {
            sessions
                .iter()
                .filter_map(Value::as_str)
                .map(|id| SessionInfo {
                    id: id.to_owned(),
                    title: id.to_owned(),
                    updated_at: 0,
                    message_count: 0,
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_export_messages(value: &Value) -> Vec<HistoryMessage> {
    value
        .get("messages")
        .and_then(Value::as_array)
        .map(|messages| {
            messages
                .iter()
                .filter_map(|message| {
                    let role = message.get("role")?.as_str()?;
                    if role != "user" && role != "assistant" {
                        return None;
                    }
                    let text = message.get("content").and_then(Value::as_str).unwrap_or("");
                    let media: Vec<MediaAttachment> = message
                        .get("content_parts")
                        .and_then(Value::as_array)
                        .map(|parts| {
                            parts
                                .iter()
                                .filter_map(|block| {
                                    let kind = block.get("type")?.as_str()?;
                                    if !matches!(kind, "image" | "audio" | "file") {
                                        return None;
                                    }
                                    Some(MediaAttachment {
                                        kind: kind.to_owned(),
                                        mime_type: block
                                            .get("mime_type")
                                            .and_then(Value::as_str)
                                            .unwrap_or("application/octet-stream")
                                            .to_owned(),
                                        data: block
                                            .get("data")
                                            .and_then(Value::as_str)
                                            .map(str::to_owned),
                                        artifact: block
                                            .get("artifact")
                                            .and_then(Value::as_str)
                                            .map(str::to_owned),
                                        name: block
                                            .get("name")
                                            .and_then(Value::as_str)
                                            .unwrap_or("")
                                            .to_owned(),
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    if text.is_empty() && media.is_empty() {
                        return None;
                    }
                    Some(HistoryMessage {
                        role: role.to_owned(),
                        text: text.to_owned(),
                        media,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_sse_reader<R: BufRead, F: FnMut(StreamEvent)>(
    reader: R,
    on_event: &mut F,
) -> Result<(), String> {
    let mut data = String::new();
    for line in reader.lines() {
        let line = line.map_err(|error| format!("SSE read failed: {error}"))?;
        if line.is_empty() {
            if !data.is_empty() {
                if let Some(event) = parse_sse_data(&data) {
                    on_event(event);
                }
                data.clear();
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
        }
    }
    if !data.is_empty()
        && let Some(event) = parse_sse_data(&data)
    {
        on_event(event);
    }
    Ok(())
}

pub fn parse_sse_data(data: &str) -> Option<StreamEvent> {
    let value: Value = serde_json::from_str(data).ok()?;
    match value.get("type").and_then(Value::as_str)? {
        "event" => match value.get("event").and_then(Value::as_str)? {
            "text_delta" => Some(StreamEvent::Delta(
                value
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
            )),
            "tool_call" => Some(StreamEvent::ToolCall {
                name: value
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                arguments: match value.get("arguments") {
                    Some(Value::String(text)) => text.clone(),
                    Some(other) => other.to_string(),
                    None => String::new(),
                },
            }),
            "tool_progress" => Some(StreamEvent::ToolProgress {
                name: value
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                text: value
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
            }),
            "tool_result" => Some(StreamEvent::ToolResult {
                name: value
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                text: value
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
            }),
            _ => None,
        },
        "done" => Some(StreamEvent::Done {
            text: value
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
        }),
        "error" => Some(StreamEvent::Error {
            message: value
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("mote error")
                .to_owned(),
            cancelled: value
                .get("cancelled")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    fn read_request(stream: &mut std::net::TcpStream) -> String {
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 1024];
        let header_end = loop {
            let read = stream.read(&mut chunk).expect("read request");
            assert!(read > 0, "connection closed before request headers");
            buffer.extend_from_slice(&chunk[..read]);
            if let Some(index) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                break index + 4;
            }
        };
        let headers = String::from_utf8_lossy(&buffer[..header_end]).to_ascii_lowercase();
        let content_length = headers
            .lines()
            .find_map(|line| line.strip_prefix("content-length:"))
            .and_then(|value| value.trim().parse::<usize>().ok())
            .unwrap_or(0);
        while buffer.len() < header_end + content_length {
            let read = stream.read(&mut chunk).expect("read body");
            assert!(read > 0, "connection closed before request body");
            buffer.extend_from_slice(&chunk[..read]);
        }
        String::from_utf8_lossy(&buffer).into_owned()
    }

    fn serve_once(
        status: &'static str,
        content_type: &'static str,
        body: String,
        captured: mpsc::Sender<String>,
    ) -> String {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let request = read_request(&mut stream);
            let _ = captured.send(request);
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream
                .write_all(response.as_bytes())
                .expect("write response");
            stream.flush().expect("flush response");
        });
        format!("http://127.0.0.1:{port}")
    }

    #[test]
    fn loads_sessions_and_export_messages() {
        let (tx, rx) = mpsc::channel();
        let base = serve_once(
            "200 OK",
            "application/json",
            r#"{"sessions":["s1"],"details":[{"id":"s1","title":"Hello","updated_at":42,"message_count":2}]}"#
                .to_owned(),
            tx,
        );
        let bridge = Bridge::new(base, "secret");
        let sessions = bridge.sessions().expect("sessions");
        assert_eq!(
            sessions,
            vec![SessionInfo {
                id: "s1".to_owned(),
                title: "Hello".to_owned(),
                updated_at: 42,
                message_count: 2,
            }]
        );
        let request = rx.recv().expect("request");
        assert!(request.starts_with("GET /sessions HTTP/1.1"));
        assert!(
            request
                .to_ascii_lowercase()
                .contains("authorization: bearer secret")
        );

        let (tx, rx) = mpsc::channel();
        let base = serve_once(
            "200 OK",
            "application/json",
            r#"{"messages":[{"role":"user","content":"hi"},{"role":"tool","content":"x"},{"role":"assistant","content":"hello"},{"role":"assistant"}]}"#
                .to_owned(),
            tx,
        );
        let bridge = Bridge::new(base, "");
        let history = bridge.history("s1").expect("history");
        assert_eq!(
            history,
            vec![
                HistoryMessage {
                    role: "user".to_owned(),
                    text: "hi".to_owned(),
                    media: Vec::new(),
                },
                HistoryMessage {
                    role: "assistant".to_owned(),
                    text: "hello".to_owned(),
                    media: Vec::new(),
                },
            ]
        );
        let request = rx.recv().expect("request");
        assert!(request.starts_with("POST /sessions/export HTTP/1.1"));
        assert!(request.contains(r#""session":"s1""#));
    }

    #[test]
    fn streams_send_events_from_sse() {
        let body = [
            ": connected",
            "",
            r#"event: text_delta
data: {"type":"event","event":"text_delta","text":"hel"}"#,
            "",
            r#"event: text_delta
data: {"type":"event","event":"text_delta","text":"lo"}"#,
            "",
            r#"event: tool_call
data: {"type":"event","event":"tool_call","name":"read","arguments":{"path":"a"}}"#,
            "",
            r#"event: tool_progress
data: {"type":"event","event":"tool_progress","name":"read","text":"reading"}"#,
            "",
            r#"event: tool_result
data: {"type":"event","event":"tool_result","name":"read","text":"ok"}"#,
            "",
            r#"event: done
data: {"type":"done","text":"hello"}"#,
            "",
        ]
        .join("\n");
        let (tx, rx) = mpsc::channel();
        let base = serve_once("200 OK", "text/event-stream", body, tx);
        let bridge = Bridge::new(base, "");
        let mut events = Vec::new();
        bridge
            .send("s1", "hi", &[], &mut |event| events.push(event))
            .expect("send");
        assert_eq!(
            events,
            vec![
                StreamEvent::Delta("hel".to_owned()),
                StreamEvent::Delta("lo".to_owned()),
                StreamEvent::ToolCall {
                    name: "read".to_owned(),
                    arguments: r#"{"path":"a"}"#.to_owned(),
                },
                StreamEvent::ToolProgress {
                    name: "read".to_owned(),
                    text: "reading".to_owned(),
                },
                StreamEvent::ToolResult {
                    name: "read".to_owned(),
                    text: "ok".to_owned(),
                },
                StreamEvent::Done {
                    text: "hello".to_owned(),
                },
            ]
        );
        let request = rx.recv().expect("request");
        assert!(request.starts_with("POST /send HTTP/1.1"));
        assert!(request.contains(r#""session":"s1""#));
        assert!(request.contains(r#""text":"hi""#));

        let (tx, rx) = mpsc::channel();
        let body = [
            ": connected",
            "",
            r#"event: done
data: {"type":"done","text":"seen"}"#,
            "",
        ]
        .join("\n");
        let base = serve_once("200 OK", "text/event-stream", body, tx);
        let bridge = Bridge::new(base, "");
        let media = [MediaAttachment::image(
            "image/png",
            "aGVsbG8=".into(),
            "a.png",
        )];
        bridge
            .send("s1", "look", &media, &mut |_| {})
            .expect("media send");
        let request = rx.recv().expect("media request");
        assert!(request.contains(r#""media":[{""#));
        assert!(request.contains(r#""mime_type":"image/png""#));
        assert!(request.contains(r#""data":"aGVsbG8=""#));
        assert!(request.contains(r#""name":"a.png""#));
    }

    #[test]
    fn parses_export_media_blocks() {
        let value = serde_json::json!({
            "messages": [
                {
                    "role": "user",
                    "content": "look",
                    "content_parts": [
                        { "type": "image", "mime_type": "image/png", "data": "aGVsbG8=", "name": "a.png" },
                        { "type": "audio", "mime_type": "audio/wav", "artifact": "artifacts/media/a.wav" }
                    ]
                },
                {
                    "role": "user",
                    "content": "",
                    "content_parts": [
                        { "type": "image", "mime_type": "image/jpeg", "data": "eA==" }
                    ]
                },
                { "role": "assistant", "content": "ok" },
                { "role": "assistant" }
            ]
        });
        let messages = parse_export_messages(&value);
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0].media.len(), 2);
        assert_eq!(messages[0].media[0].kind, "image");
        assert_eq!(messages[0].media[0].data.as_deref(), Some("aGVsbG8="));
        assert_eq!(
            messages[0].media[1].artifact.as_deref(),
            Some("artifacts/media/a.wav")
        );
        assert_eq!(messages[1].text, "");
        assert_eq!(messages[1].media.len(), 1);
    }

    #[test]
    fn renames_and_deletes_sessions() {
        let (tx, rx) = mpsc::channel();
        let base = serve_once(
            "200 OK",
            "application/json",
            r#"{"type":"renamed","session":"s1","title":"New title"}"#.to_owned(),
            tx,
        );
        Bridge::new(base, "secret")
            .rename("s1", "New title")
            .expect("rename");
        let request = rx.recv().expect("request");
        assert!(request.starts_with("POST /sessions/rename HTTP/1.1"));
        assert!(request.contains(r#""session":"s1""#));
        assert!(request.contains(r#""title":"New title""#));
        assert!(
            request
                .to_ascii_lowercase()
                .contains("authorization: bearer secret")
        );

        let (tx, rx) = mpsc::channel();
        let base = serve_once(
            "200 OK",
            "application/json",
            r#"{"type":"deleted","session":"s1"}"#.to_owned(),
            tx,
        );
        Bridge::new(base, "").delete("s1").expect("delete");
        let request = rx.recv().expect("request");
        assert!(request.starts_with("POST /sessions/delete HTTP/1.1"));
        assert!(request.contains(r#""session":"s1""#));
    }

    #[test]
    fn reports_cancel_and_http_errors() {
        let (tx, _rx) = mpsc::channel();
        let base = serve_once(
            "200 OK",
            "application/json",
            r#"{"type":"cancelled","count":1}"#.to_owned(),
            tx,
        );
        Bridge::new(base, "").cancel("s1").expect("cancel");

        let (tx, _rx) = mpsc::channel();
        let base = serve_once(
            "401 Unauthorized",
            "application/json",
            r#"{"error":"unauthorized"}"#.to_owned(),
            tx,
        );
        let error = Bridge::new(base, "")
            .sessions()
            .expect_err("unauthorized must fail");
        assert!(error.contains("401"), "{error}");
        assert!(error.contains("unauthorized"), "{error}");
    }

    #[test]
    fn parses_error_sse_event() {
        assert_eq!(
            parse_sse_data(r#"{"type":"error","message":"cancelled","cancelled":true}"#),
            Some(StreamEvent::Error {
                message: "cancelled".to_owned(),
                cancelled: true,
            })
        );
    }
}
