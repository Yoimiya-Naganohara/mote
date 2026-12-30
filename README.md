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
  "max_tool_output_bytes": 65536,
  "request_timeout_ms": 120000,
  "max_retries": 2,
  "max_context_messages": 0,
  "lazy_tools": false,
  "extensions": ["extensions"],
  "mcp_servers": [
    { "name": "files", "command": "npx", "args": ["-y", "@modelcontextprotocol/server-filesystem", "D:/work"] }
  ],
  "hooks": [
    { "event": "before_turn", "command": "node", "args": ["hook.js"], "timeout_ms": 5000 }
  ],
  "headers": { "x-opencode-session": "tiny-agent" }
}
```

Environment overrides:

- `TINY_AGENT_HOME` (default `~/.tiny-agent`)
- `TINY_AGENT_BASE_URL`, `TINY_AGENT_MODEL`, `TINY_AGENT_API_KEY`, `TINY_AGENT_API_KEY_ENV`
- `TINY_AGENT_SYSTEM`
- `TINY_AGENT_HEADERS` (JSON object of extra provider headers, e.g. `{"x-opencode-session":"tiny-agent"}`)
- `TINY_AGENT_EXTENSIONS` (`;` on Windows, `:` on Unix)
- `TINY_AGENT_REQUEST_TIMEOUT_MS`, `TINY_AGENT_MAX_RETRIES`, `TINY_AGENT_MAX_CONTEXT_MESSAGES`
- `TINY_AGENT_LAZY_TOOLS` (`1`/`true` enables lazy tool discovery)

Built-in `tool_find` searches tool names/descriptions and returns matching definitions; with `lazy_tools: true` only `tool_find` plus tools activated during the turn are advertised, so large catalogs do not flood the prompt.

## External provider process

Instead of HTTP, configure `provider_process` (command + optional `args`, `env`, `inherit_env`). The core spawns it per turn, writes one JSON request on stdin (`{model, messages, tools, stream}`), and reads NDJSON events on stdout:

```json
{"type":"text_delta","text":"..."}
{"type":"tool_call","id":"call_1","name":"echo","arguments":{"text":"hi"}}
{"type":"done"}
```

`arguments` may be a JSON object or a JSON string. `{"type":"error","message":"..."}` or a nonzero exit returns an error; transient spawn/exit failures retry per `max_retries`. See `examples/provider-echo.js`. When `provider_process` is set, HTTP `base_url`/`api_key` are ignored; streaming callbacks fire after the process exits in this simple v1 protocol.

Provider retries transient failures (connection errors, timeouts, HTTP 429/5xx) with exponential backoff, only before any text was streamed. `max_context_messages` (default `0` = unlimited) trims the API view to recent messages without dropping an orphan tool result; stored sessions keep the full transcript.

Environment API keys are trimmed of surrounding whitespace and quotes (PowerShell env files sometimes include quotes).

## Commands

```sh
tiny-agent run --session demo "hello"
tiny-agent chat --session demo
tiny-agent serve
tiny-agent sessions
tiny-agent inspect [--session ID] [--prompt TEXT] [--json]
tiny-agent tools
tiny-agent job '{"operation":"start","command":"echo hi"}'
```

`run`/`chat` stream answer text to stdout; tool activity goes to stderr.
`serve` reads one JSON request per line and writes JSON events:

```json
{"type":"send","id":1,"session":"demo","text":"hello"}
{"type":"list_sessions","id":2}
{"type":"list_tools","id":3}
{"type":"mount","id":4,"dir":"D:/my-tools"}
{"type":"unmount","id":5,"dir":"D:/my-tools"}
{"type":"reload","id":6}
```

Events: `text_delta`, `tool_call`, `tool_result`, then `done` or `error`; management requests reply with `tools`, `sessions`, `reloaded`, `context` or `error`.

`tiny-agent inspect [--session ID] [--prompt TEXT] [--json]` (or serve `{"type":"inspect","session":"...","prompt":"..."}`) previews the exact model context without calling the provider or modifying the session: system prompt, trimmed stored messages, advertised tools, character/token estimate and configured hooks.

## Dynamic mounting

- Extension manifest directories are rescanned at the start of every turn: dropping or removing a `*.tool.json` in a configured extension directory takes effect on the next turn with no restart, and an invalid manifest only warns while keeping the previous catalog.
- Tool scripts are executed fresh per call, so editing the script takes effect on the next tool call.
- `serve` can also mount/unmount extra directories at runtime (`mount`/`unmount`) and reload config/MCP tools (`reload`); `mount` directories are process-local until added to `extensions` in config.
- CLI `chat`/`run` watch `config.json` mtime per turn and hot-reload model/provider/headers/hooks/lazy_tools/extensions/mcp_servers when it changes; invalid config warns and keeps the previous state. Provider-process/HTTP configs take effect next turn; `provider_process` scripts are spawned per turn so editing the script also takes effect next turn.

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

Examples in `examples/`: `echo.tool.json` + `echo.js` (basic contract), `memory.tool.json` + `memory.js` (a small JSON-file long-term memory extension, no core changes). Paths in manifest `args` resolve from the current working directory. Tool output larger than `max_tool_output_bytes` (default 64 KiB; `0` disables) is written in full to `<home>/artifacts/` and the model gets the head plus the artifact path.

## Hooks

Optional external process hooks in `hooks` (fail-open; failures warn on stderr and continue):

- `before_turn`: stdin `{event,session,text}`; stdout plain text becomes extra context for this turn, or JSON `{"context":"...","text":"..."}` (`text` replaces the user prompt, `context` is appended to the system prompt).
- `after_tool`: stdin `{event,session,tool,arguments,result}`; stdout plain text or JSON `{"result":"..."}` replaces the tool result (redaction/filtering).
- `after_turn`: stdin `{event,session,text,answer}`; output ignored.

Each hook gets sanitized environment plus `TINY_AGENT_HOME` and `TINY_AGENT_SESSION`; `timeout_ms` defaults to 5 s per hook.

## MCP

Configure `mcp_servers` in `config.json`. On startup the agent handshakes each server, lists its tools, and registers them as `mcp__<server>__<tool>`. Sessions are kept alive per server and reused across calls (a failed request evicts the session and reconnects once); processes are killed when the agent exits. Missing/failed servers print a warning and do not block the agent; `reload` in `serve` re-discovers tools.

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

This is v0.1: core loop, sessions, manifest tools, MCP, hooks, artifact offload, background jobs, CLI and serve protocol. Deliberately absent: UI, built-in memory/RAG (the `examples/memory.*` extension shows the intended path), workflow graphs, permissions/sandbox, provider-specific auth beyond OpenAI-compatible bearer, MCP connection pooling. Add those as separate extensions/clients rather than in the core.
