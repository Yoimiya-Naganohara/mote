# tiny-agent

Small, extensible Rust agent core. Keep the core small; features belong in
external process tools, MCP servers, hooks, or the serve protocol.

## Layout

- `src/agent.rs` — agent loop, tool dispatch, dynamic catalog, artifacts
- `src/provider/` — streaming HTTP and external process providers, SSE/JSON parsers
- `src/store.rs` — JSONL sessions
- `src/manifest.rs` / `src/tools/` — tool manifests, env filtering, one-shot processes, persistent workers
- `src/mcp/` — MCP stdio client and persistent connection pool
- `src/job.rs` — detached background job runner/client (`job-serve`)
- `src/hooks.rs` — before_turn / after_tool / after_turn hooks
- `src/config.rs` — config file/env loading
- `src/main.rs` — CLI (`run`, `chat`, `serve`, `sessions`, `tools`, `job`, `job-serve`)
- `tests/` — integration tests with mock providers and job runner
- `examples/` — example tool manifests/scripts

## Rules

- No UI, daemon, vector database, workflow graph or permission/sandbox system in the core.
- Tools are external executables + `*.tool.json`; any language. stdin JSON → stdout result.
- Extensions are rescanned at the start of each turn; invalid manifests warn and keep the previous catalog.
- Secret-looking env vars are stripped from tool/hook children unless listed in `inherit_env`.
- Large tool results go to `<home>/artifacts/` once over `max_tool_output_bytes`.
- Long jobs must stay in the detached `job-serve` process and persist records/logs under `<home>/jobs/`.
- Do not add restrictive limits by default; make them configurable (`0` disables where applicable).

## Checks

```sh
cargo fmt -- --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

Commit only files you edited; keep commits focused.
