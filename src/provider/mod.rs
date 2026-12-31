//! Chat providers: OpenAI-compatible HTTP and external NDJSON processes.

mod http;
mod parse;
mod process;

pub use http::{Provider, chat_url, stream_chat, stream_chat_cancellable};
pub use parse::{parse_json_response, parse_sse_stream, parse_sse_stream_cancellable};
pub use process::ProcessProvider;

use crate::store::ToolCall;

#[derive(Clone, Debug, Default)]
pub struct ChatResult {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
}

/// Shared bounded exponential backoff for provider retries.
pub(super) fn retry_delay_ms(attempt: usize) -> u64 {
    let backoff = 200u64.saturating_mul(1u64 << attempt.min(4));
    backoff.min(3000)
}
