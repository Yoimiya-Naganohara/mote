use std::collections::BTreeMap;
use std::io::BufRead;

use serde_json::Value;

use super::ChatResult;
use crate::cancel::CANCELLED;
use crate::store::ToolCall;

pub fn parse_sse_stream<R: BufRead>(
    reader: R,
    on_text: &mut (impl FnMut(&str) + ?Sized),
) -> Result<ChatResult, String> {
    parse_sse_stream_cancellable(reader, on_text, &|| false)
}

pub fn parse_sse_stream_cancellable<R: BufRead>(
    mut reader: R,
    on_text: &mut (impl FnMut(&str) + ?Sized),
    should_cancel: &dyn Fn() -> bool,
) -> Result<ChatResult, String> {
    let mut result = ChatResult::default();
    let mut line = String::new();
    let mut pending_calls: BTreeMap<u64, ToolCall> = Default::default();
    loop {
        if should_cancel() {
            return Err(CANCELLED.to_owned());
        }
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|error| format!("read SSE: {error}"))?;
        if should_cancel() {
            return Err(CANCELLED.to_owned());
        }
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
    use serde_json::json;
    use std::io::Cursor;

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
    fn cancellable_sse_stops_after_current_chunk() {
        let sse = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"hel\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\n",
            "data: [DONE]\n\n"
        );
        let cancel = std::cell::Cell::new(false);
        let mut streamed = String::new();
        let error = parse_sse_stream_cancellable(
            Cursor::new(sse),
            &mut |text| {
                streamed.push_str(text);
                cancel.set(true);
            },
            &|| cancel.get(),
        )
        .expect_err("should cancel");
        assert_eq!(error, CANCELLED);
        assert_eq!(streamed, "hel");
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
}
