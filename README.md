# tiny-agent

A small, extensible agent core:

- Rust single binary (library + CLI)
- JSONL sessions under `~/.tiny-agent`
- OpenAI-compatible streaming provider
- Tool extensions = `*.tool.json` manifest + external process (any language)
- MCP stdio client as a second tool source
- Built-in detached background `job` tool that keeps running after the agent exits
- JSON-lines `serve` protocol for thin frontends/SDKs

No UI, daemon, vector database, permission system, or graph runtime is built in.

## Build & run

```sh
cargo build --release
./target/release/tiny-agent --help
```

Requirements: Rust (edition 2024, 1.88+). Node/Python only if your own extensions use them.

## Config

`~/.tiny-agent/config.json` (all fields optional):

```json
{
  "base_url": "https://api.openai.com/v1",
  "model": "gpt-4o-mini",
  "api_key_env": "OPENAI_API_KEY",
  "system": "You are a concise assistant.",
  "max_tool_rounds": 16,
  "tool_timeout_ms": 30000,
  "extensions": ["extensions"],
  "mcp_servers": [
    { "name": "files", "command": "npx", "args": ["-y", "@modelcontextprotocol/server-filesystem", "D:/work"] }
  ]
}
```

Environment overrides:

- `TINY_AGENT_HOME` (default `~/.tiny-agent`)
- `TINY_AGENT_BASE_URL`, `TINY_AGENT_MODEL`, `TINY_AGENT_API_KEY`, `TINY_AGENT_API_KEY_ENV`
- `TINY_AGENT_SYSTEM`
- `TINY_AGENT_EXTENSIONS` (`;` on Windows, `:` on Unix)

## Commands

```sh
tiny-agent run --session demo "hello"
tiny-agent chat --session demo
tiny-agent serve
tiny-agent sessions
tiny-agent tools
tiny-agent job '{"operation":"start","command":"echo hi"}'
```

`run`/`chat` stream answer text to stdout; tool activity goes to stderr.
`serve` reads one JSON request per line and writes JSON events:

```json
{"type":"send","id":1,"session":"demo","text":"hello"}
{"type":"list_sessions","id":2}
```

Events: `text_delta`, `tool_call`, `tool_result`, then `done` or `error`.

## Tool extensions

Drop `*.tool.json` into an extension directory (searched recursively, depth 2):

```json
{
  "name": "echo",
  "description": "Echo arguments",
  "parameters": {
    "type": "object",
    "properties": { "text": { "type": "string" } },
    "required": ["text"]
  },
  "command": "node",
  "args": ["echo.js"]
}
```

Contract:

- stdin: one JSON object with the model's arguments
- stdout: result text (UTF-8)
- exit code `0` = success; nonzero stderr/stdout becomes a tool error
- optional `env`, `inherit_env`, `cwd`, `dangerous`
- secret-looking environment variables are stripped unless listed in `inherit_env`
- tool names `job` and `tool_find` are reserved
- `timeout_ms` defaults to config `tool_timeout_ms` (30 s)

Example `extensions/echo.tool.json` + `extensions/echo.js` are in `examples/`.

## MCP

Configure `mcp_servers` in `config.json`. On startup the agent handshakes each server, lists its tools, and registers them as `mcp__<server>__<tool>`. Model calls start a short-lived session, call `tools/call`, and clean up the server process. Missing/failed servers print a warning and do not block the agent.

## Background jobs

The built-in `job` tool manages shell jobs through a detached runner (`tiny-agent job-serve`, started on demand):

- `start`: `command` (shell command), optional `cwd`, `timeout_ms` (0/omitted = unlimited), `label`, `shell`, `env`; returns `job_id`, `log_path`
- `status`, `list` (current session; `all: true` for every session), `logs` (`lines` tail), `cancel`

State lives in `<home>/jobs/jobs/*.json`; logs in `<home>/jobs/logs/*.log`. On Windows the runner is created through WMI (`Win32_Process.Create`) outside the host Job Object; on Unix in its own process group. It exits after 10 idle minutes without running jobs (`TINY_AGENT_JOBS_IDLE_MS` overrides). Jobs are tagged with the current session.

## Tests

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt -- --check
```

## Scope / next steps

This is v0.1: core loop, sessions, manifest tools, MCP, background jobs, CLI and serve protocol. Deliberately absent: UI, memory/RAG, workflow graphs, permissions/sandbox, streaming hooks, provider-specific auth beyond OpenAI-compatible bearer, MCP connection pooling, artifact offload. Add those as separate extensions/clients rather than in the core.
