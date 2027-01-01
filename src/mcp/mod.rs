//! Minimal MCP stdio client with a persistent connection pool.

mod client;
mod pool;

pub use client::{McpSession, McpToolOutput};
pub use pool::{McpPool, McpTool};
