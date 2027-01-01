# mote

A small, extensible agent core:

- Rust single binary (library + CLI)
- JSONL sessions under `~/.mote`
- OpenAI-compatible streaming provider
- Tool extensions = `*.tool.json` manifest + external process (any language)
- MCP stdio client as a second tool source
- Built-in detached background `job` tool that keeps running after the agent exits
- JSON-lines `serve` protocol for thin frontends/SDKs

No UI, daemon, vector database, permission system, or graph runtime is built in.

## Build & run

```sh
cargo build --release --locked
./target/release/mote --help
```

Requirements: Rust (edition 2024, 1.88+). Node/Python only if your own extensions use them.

## Config

`~/.mote/config.json` (all fields optional):

```json
{
  "base_url": "https://api.openai.com/v1",
  "model": "gpt-4o-mini",
  "api_key_env": "OPENAI_API_KEY",
  "system": "You are a concise assistant.",
  "max_tool_rounds": 16,
  "tool_timeout_ms": 30000,
  "max_tool_output_bytes": 65536,
  "max_inline_media_bytes": 262144,
  "max_media_bytes": 0,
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
  "headers": { "x-opencode-session": "mote" }
}
```

Environment overrides:

- `MOTE_HOME` (default `~/.mote`)
- `MOTE_BASE_URL`, `MOTE_MODEL`, `MOTE_API_KEY`, `MOTE_API_KEY_ENV`
- `MOTE_SYSTEM`
- `MOTE_HEADERS` (JSON object of extra provider headers, e.g. `{"x-opencode-session":"mote"}`)
- `MOTE_EXTENSIONS` (`;` on Windows, `:` on Unix)
- `MOTE_REQUEST_TIMEOUT_MS`, `MOTE_MAX_RETRIES`, `MOTE_MAX_CONTEXT_MESSAGES`
- `MOTE_MAX_INLINE_MEDIA_BYTES` (default `262144`; larger inline media offloaded to `artifacts/media/`, `0` keeps all inline) and `MOTE_MAX_MEDIA_BYTES` (default `0` = no limit)
- `MOTE_LAZY_TOOLS` (`1`/`true` enables lazy tool discovery)
- `MOTE_WORKER_IDLE_MS` (default `300000`; `0` disables idle reaping of persistent tool workers)
- `MOTE_WORKER_LIMIT` (default `64`; `0` disables the pool size cap)
- `MOTE_WORKER_INSTANCES` (default `1`; max concurrent persistent workers per manifest, extra instances spawn on demand when calls overlap; `0` allows one per concurrent call)
- `MOTE_SESSION_CACHE_LIMIT` (default `128`; `0` disables the in-memory session cache)
- `MOTE_JOBS_IDLE_MS` (default `600000`; `0` disables idle runner exit)
- `MOTE_JOBS_START_RETRIES` (default `3`; retries transient Windows `Win32_Process.Create returned 8` startup failures; `0` disables retries)
- `MOTE_JOBS_START_BACKOFF_MS` (default `250`; base exponential backoff in ms capped at `5000`; `0` disables delay)
- `MOTE_MCP_TIMEOUT_MS` (default `30000`; fallback when an MCP server has no `timeout_ms`)
- `MOTE_MCP_IDLE_MS` (default `300000`; lazily reap cached MCP server sessions idle longer than this on the next MCP operation; `0` disables)

Legacy `TINY_AGENT_*` environment variables and the `~/.tiny-agent` home directory are still accepted when the `MOTE_*` variable or `~/.mote` directory is absent, so existing configs and sessions keep working.

Built-in `tool_find` searches tool names/descriptions and returns matching definitions; with `lazy_tools: true` only `tool_find` plus tools activated during the turn are advertised, so large catalogs do not flood the prompt.

## External provider process

Instead of HTTP, configure `provider_process` (command + optional `args`, `env`, `inherit_env`). The core spawns it per turn, writes one JSON request on stdin (`{model, messages, tools, stream}`), and reads NDJSON events on stdout:

```json
{"type":"text_delta","text":"..."}
{"type":"tool_call","id":"call_1","name":"echo","arguments":{"text":"hi"}}
{"type":"done"}
```

`arguments` may be a JSON object or a JSON string. `{"type":"error","message":"..."}` or a nonzero exit returns an error; transient spawn/exit failures retry per `max_retries` before any text is emitted. See `examples/provider-echo.js`. When `provider_process` is set, HTTP `base_url`/`api_key` are ignored; NDJSON stdout lines are parsed as they arrive so `text_delta` streams live, and the child process tree is killed on timeout or protocol errors.

`examples/provider-anthropic.js` is a dependency-free adapter for the Anthropic Messages streaming API. Configure it as `provider_process` with `command: "node"`, `args: ["examples/provider-anthropic.js"]` and env `ANTHROPIC_API_KEY` (or `MOTE_ANTHROPIC_API_KEY`), optional `ANTHROPIC_BASE_URL` (default `https://api.anthropic.com`), `ANTHROPIC_VERSION` (default `2023-06-01`) and `ANTHROPIC_MAX_TOKENS` (default `4096`). It translates OpenAI-style system/user/assistant/tool messages (including `image_url` blocks as Anthropic base64 images, with audio/file blocks summarized as text) and tool definitions to Anthropic `system`/`messages`/`tools`, streams `text_delta`, buffers `tool_use` input JSON into `tool_call` events, and maps tool results back for multi-turn tool use.

Provider retries transient failures (connection errors, timeouts, HTTP 429/5xx) with exponential backoff, only before any text was streamed. `max_context_messages` (default `0` = unlimited) trims the API view to recent messages without dropping an orphan tool result; stored sessions keep the full transcript.

Environment API keys are trimmed of surrounding whitespace and quotes (PowerShell env files sometimes include quotes).

## Commands

```sh
mote run --session demo "hello"
mote run --session demo --image photo.png "describe this image"
mote chat --session demo
mote serve
mote sessions
mote tools
mote job '{"operation":"start","command":"echo hi"}'
```

`run`/`chat` stream answer text to stdout; tool activity goes to stderr. `run` accepts repeatable `--image FILE`, `--audio FILE` and `--file FILE` flags, sending the files as media content blocks (prompt text may be omitted when media is supplied).
`serve` is mote's own JSONL protocol (not OpenAI/MCP): it reads one JSON request per line from stdin and writes one JSON object per line to stdout. Multiple sessions may send concurrently; turns for the same session run strictly in arrival order, while turns for different sessions run in parallel. Management requests are handled without waiting for running turns.

```json
{"type":"hello","id":1}
{"type":"send","id":2,"session":"demo","text":"hello"}
{"type":"send","id":15,"session":"demo","text":"describe","media":[{"type":"image","mime_type":"image/png","data":"<base64>"}]}
{"type":"cancel","id":3,"target":2}
{"type":"cancel","id":4,"session":"demo"}
{"type":"list_sessions","id":5}
{"type":"list_tools","id":6}
{"type":"inspect","id":7,"session":"demo"}
{"type":"rename","id":8,"session":"demo","title":"My chat"}
{"type":"rename","id":9,"session":"demo","new_session":"renamed-demo"}
{"type":"delete","id":10,"session":"renamed-demo"}
{"type":"export","id":11,"session":"demo"}
{"type":"mount","id":12,"dir":"D:/my-tools"}
{"type":"unmount","id":13,"dir":"D:/my-tools"}
{"type":"reload","id":14}
```

`hello` (or `ping`) returns protocol metadata:
```json
{"type":"hello","id":1,"protocol":1,"version":"0.4.0","capabilities":["send","hello","cancel","list_sessions","list_tools","inspect","rename","delete","export","mount","unmount","reload"]}
```

For `send`, events are `text_delta`, `tool_call`, `tool_progress`, `tool_result`, then `done` or `error`, each carrying the request `id` and `session`. `text` is optional when `media` blocks are supplied; blocks are `image`, `audio`, or `file` with `mime_type` plus inline base64 `data` or an `artifact` path restricted to a single file directly under `artifacts/media/` (put text in `text`, not in `media`). Inline media larger than `max_inline_media_bytes` is written under `<home>/artifacts/media/` and referenced from the message's `content_parts`; text-only messages keep the existing string `content` JSONL format. HTTP providers receive OpenAI-compatible content arrays (`text`, `image_url`, `input_audio`, `file` data URLs); `provider-anthropic.js` converts image blocks (including image blocks in tool results) to Anthropic base64 images and summarizes audio/file blocks as text. `cancel` matches an in-flight or queued send by `target` (the send request's `id`) and/or `session`; it replies with `{"type":"cancelled","id":...,"count":N}` and the aborted send ends with an `error` whose `message` is `"cancelled"` and `cancelled: true`. Cancellation is cooperative: provider streams check between chunks, process/persistent/MCP tools terminate, and a transcript interrupted mid-tool still records cancelled tool results so the next turn stays valid.

`list_sessions` keeps the legacy `sessions: [id]` array and adds `details: [{id,title,updated_at,message_count}]` (title falls back to the first user message when unset). `rename` can update `title` and/or move the session file to `new_session`; `delete` removes the session and metadata; `export` returns `{type:"export", session, title, updated_at, message_count, messages}`. Management requests reply with `tools`, `sessions`, `context`, `renamed`, `deleted`, `export`, `reloaded` or `error`. Protocol version is currently `1`; the machine-readable v1 schema is in `docs/serve-protocol.schema.json`.

### Node SDK example

`examples/serve-client.js` provides a dependency-free `MoteClient` wrapper over the JSONL `serve` protocol (`examples/serve-client.d.ts` has TypeScript declarations):

```js
const { MoteClient } = require('./examples/serve-client.js');
const client = new MoteClient({ cwd: process.cwd() });
const hello = await client.hello();
const controller = new AbortController();
const answer = await client.send('demo', 'hello', {
  signal: controller.signal,
  onEvent: (event) => console.log(event.event),
});
await client.close();
```

It exposes `hello`, `send` (with events + abort-to-cancel), `cancel`, `listSessions`, `rename`, `deleteSession`, `exportSession`, `inspect`, `mount`, `unmount`, `reload`.

Protocol TypeScript declarations (`examples/serve-protocol.generated.d.ts`) are generated from `docs/serve-protocol.schema.json` and the SDK declarations import them. Regenerate or verify them with:

```sh
node scripts/generate-protocol-types.js
node scripts/generate-protocol-types.js --check
```

### HTTP bridge example

`node examples/http-bridge.js [port]` wraps a local `mote serve` child process with a small HTTP/SSE adapter (default `127.0.0.1:8787`; use port `0` for an ephemeral port, printed as the bound URL on startup):

- `GET /health`, `GET /tools`, `GET /sessions`, `GET /artifacts/media/<file>` (authenticated raw artifact bytes with MIME sniffed from the extension; the real path must stay inside `<home>/artifacts/media/`)
- `POST /inspect` with `{session, prompt}`
- `POST /cancel` with `{target?, session?}`
- `POST /sessions/rename` with `{session, title?, new_session?}`
- `POST /sessions/delete` with `{session}`
- `POST /sessions/export` with `{session}`
- `POST /send` with `{session, text?, media?}` → `text/event-stream` forwarding `tool_call`, `tool_progress`, `tool_result`, `text_delta`, `done` / `error`

Environment: `MOTE_BRIDGE_TOKEN` (optional bearer token required for all endpoints except `/health`; compared timing-safely, or read from `MOTE_BRIDGE_TOKEN_FILE`), `MOTE_BRIDGE_HOST` (bind host, default `127.0.0.1`; warns if non-loopback without a token), `MOTE_BRIDGE_HEARTBEAT_MS` (SSE keep-alive comment interval, default `15000`, `0` disables), `MOTE_BRIDGE_MAX_BODY_BYTES` (request body limit, default 4 MiB; `0` disables, oversized requests get `413`), `MOTE_BIN` (override binary path). JSON responses include `cache-control: no-store` and `x-content-type-options: nosniff`. Client disconnects cancel the corresponding turn; this is a local example, so add TLS at a reverse proxy before exposing it beyond localhost.

### Rune desktop and Android client

`examples/mote-chat-rune/` is a separate Rune workspace (not part of the root Cargo package) that provides a native desktop window and Android app over the HTTP bridge with the abus Rune visual shell: acrylic desktop window with native minimize/maximize/close controls, title pill and floating sidebar, conversation search, multi-session switching with background turns and per-session drafts, New chat, session rename/delete, a Settings session (sidebar/titlebar entry with OpenCode-style Back to chat/search rail and Appearance/Chat/API/Connection/About pages, persisted theme/accent/Enter-sends/follow and API type/Base URL/API key/Model fields, compact stacked layout on narrow widths), accent user bubbles and plain Markdown assistant replies, image attachments (native picker, drag/drop, clipboard paste, thumbnail preview/remove, media-only or captioned sends, sent thumbnails, and history loading where artifact images are fetched from the bridge), an OpenCode-style activity timeline (summary grammar, nested rail, 28pt tool rows), and a floating rounded composer, Copy/Copied, error Dismiss and Retry/Regenerate, cancel, and transcript loading/streaming over the bridge (Copy chat and the refresh button were removed to match the design). On Windows run `node examples/http-bridge.js` then `cargo run --manifest-path examples/mote-chat-rune/Cargo.toml`; set `MOTE_BRIDGE_URL` / `MOTE_BRIDGE_TOKEN` if needed. On Android build with `rune android build --abi arm64-v8a` and connect over localhost using `adb reverse tcp:8787 tcp:8787`; see `examples/mote-chat-rune/README.md`. The repeatable Windows headless smoke test is `node examples/mote-chat-rune/scripts/e2e-smoke.js` (also available via the manual `Rune Smoke` workflow) and asserts real `mote serve` + `http-bridge.js` send, history, cancel and concurrent multi-session flows in the rendered Rune tree. The repeatable Android APK check is `node examples/mote-chat-rune/scripts/android-apk-check.js` (also available via the manual `Android APK` workflow): it installs SHA-256-pinned Kotlin 2.5.0 compiler jars, installs the pinned Rune CLI when needed, runs `rune android build --abi arm64-v8a`, and verifies contents, manifest metadata and v2/v3 signatures with `jar`, `aapt2` and `apksigner.jar`. Rune is pre-release and pinned to an upstream git revision in that workspace; the root `mote` binary and release workflow do not depend on it.

## Dynamic mounting

- Extension manifest directories are rescanned at the start of every turn: dropping or removing a `*.tool.json` in a configured extension directory takes effect on the next turn with no restart, and an invalid manifest only warns while keeping the previous catalog.
- Tool scripts are executed fresh per call, so editing the script takes effect on the next tool call. Persistent workers are keyed by manifest path plus manifest/script file metadata, so rewriting the manifest or worker script replaces the worker on the next call.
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
- stdout: result text (UTF-8); to return media, print a JSON envelope `{"mote_content":[...]}` containing `ContentBlock`s (`text`, `image`, `audio`, `file` with `mime_type` and base64 `data` or `artifact`) — core splits text from media, stores tool `content_parts`, and sends OpenAI-compatible content blocks to the provider
- exit code `0` = success; nonzero stderr/stdout becomes a tool error
- optional `env`, `inherit_env`, `cwd`, `dangerous`
- optional `progress_stderr: true`: for one-shot tools, stream non-empty stderr lines as `AgentEvent::ToolProgress` / serve `tool_progress` events while the process runs; stderr is still kept for failure diagnostics.
- optional `persistent: true`: keep long-lived worker processes and exchange NDJSON lines — request `{"arguments": {...}}`, response `{"result": "..."}` or `{"error": "..."}`, and optional `{"progress": "..."}` lines emitted before the final response; workers exit on stdin EOF. Calls reuse an idle worker (serialized per worker); overlapping calls spawn extra workers up to `MOTE_WORKER_INSTANCES` (default 1; `0` = one per concurrent call) and queue on the least recently used worker otherwise. Normal tool errors are not retried, transport failures reconnect once, and `timeout_ms: 0` waits without a timeout. The pooled workers are capped at 64 (`MOTE_WORKER_LIMIT`; `0` disables the cap) with LRU idle eviction and are reaped after `MOTE_WORKER_IDLE_MS` (default 5 minutes; `0` disables reaping). Progress lines surface as `AgentEvent::ToolProgress` / serve `tool_progress` events. Example: `echo-worker.tool.json` + `echo-worker.js`; `examples/devtools` runs `read_file`, `write_file` and `sh` as persistent workers (much lower per-call latency than spawning a process each call); `read_file` returns text for text files and a `mote_content` image block for PNG/JPEG/GIF/WebP files.
- secret-looking environment variables are stripped unless listed in `inherit_env`
- tool names `job`, `tool_find` and the `mcp__` prefix are reserved
- `timeout_ms` defaults to config `tool_timeout_ms` (30 s)

When one assistant turn emits multiple tool calls, independent calls run concurrently and their results are stored and emitted in the original call order. Batches containing `tool_find` stay sequential so lazy tool activation remains deterministic.

Examples in `examples/`: `echo.tool.json` + `echo.js` (basic contract), `echo-worker.tool.json` + `echo-worker.js` (persistent worker contract), `memory.tool.json` + `memory.js` (a small JSON-file long-term memory extension, no core changes), `devtools/` (`read_file`, `write_file`, `sh` backed by `devtools.js`; persistent workers; Windows `sh` prefers `pwsh` when on PATH, falls back to `powershell.exe`, keeps one PowerShell host alive across worker calls (`MOTE_SHELL_PERSISTENT=0` restores per-call spawn, `MOTE_SHELL` overrides the shell)), `subagent/` (`subagent.tool.json` + `subagent.js`: run a child `mote run` turn in an isolated session), `provider-echo.js` + `provider-anthropic.js` (external provider process examples), `http-bridge.js` (local HTTP/SSE adapter around `mote serve`), `mote-chat-rune/` (separate Rune desktop + Android client workspace over the HTTP bridge), `serve-client.js` + `.d.ts` (Node SDK example), and `packages/hello/` (versioned extension package example).

### External sub-agents

`examples/subagent/subagent.tool.json` exposes a `subagent` tool backed entirely by `examples/subagent/subagent.js` — no core changes. It runs `mote run --session <child> <prompt>` as a child process, returns the child's final answer, and supports optional `session`, `cwd` and `timeout_ms` arguments. Recursion is capped by `MOTE_SUBAGENT_MAX_DEPTH` (default `2`; `MOTE_SUBAGENT_DEPTH` tracks the current depth), and `MOTE_BIN` can override the `mote` executable path. Child stderr is emitted as tool progress (`progress_stderr: true`).

### Extension packages

`scripts/install-extension.js` installs versioned local extension packages into `<home>/extensions` (or `--target DIR`), with idempotent same-version installs, upgrade replacement, listing, removal and path-traversal validation. A package directory contains `mote-package.json` with `name`, `version`, `description` and `files` (relative paths), e.g. `examples/packages/hello/`.

```sh
node scripts/install-extension.js install examples/packages/hello
node scripts/install-extension.js list
node scripts/install-extension.js remove hello
```

Installed tools are discovered recursively on the next turn; if you use a custom `extensions` list in `config.json`, pass `--target` pointing at that directory or add the install target to `extensions`. Paths in manifest `args` resolve from the current working directory; run from the repo root or use absolute paths / `cwd`. Tool output larger than `max_tool_output_bytes` (default 64 KiB; `0` disables) is written in full to `<home>/artifacts/` and the model gets the head plus the artifact path.

## Hooks

Optional external process hooks in `hooks` (fail-open; failures warn on stderr and continue):

- `before_turn`: stdin `{event,session,text}`; stdout plain text becomes extra context for this turn, or JSON `{"context":"...","text":"..."}` (`text` replaces the user prompt, `context` is appended to the system prompt).
- `after_tool`: stdin `{event,session,tool,arguments,result}`; stdout plain text or JSON `{"result":"..."}` replaces the tool result (redaction/filtering).
- `after_turn`: stdin `{event,session,text,answer}`; output ignored.

Each hook gets sanitized environment plus `MOTE_HOME` and `MOTE_SESSION`; `timeout_ms` defaults to 5 s per hook.

## MCP

Configure `mcp_servers` in `config.json`. On startup the agent handshakes each server, lists its tools, and registers them as `mcp__<server>__<tool>`. Sessions are kept alive per server and reused across calls (a transport failure evicts the session and reconnects once; server-reported tool/JSON-RPC errors do not replay the call); processes are killed when the agent exits. MCP servers get the sanitized environment: explicit `env` entries plus non-secret inherited variables; secret-looking inherited variables (`KEY`, `TOKEN`, `SECRET`, `PASSWORD`, `AUTH`, ...) are stripped unless listed in `inherit_env`. `notifications/progress` messages from `tools/call` surface as `AgentEvent::ToolProgress` / serve `tool_progress` events. MCP `text`, `image` and `audio` tool-result blocks are preserved: media becomes tool `content_parts` (with the same inline/artifact rules) and provider content arrays. Missing/failed servers print a warning and do not block the agent; `reload` in `serve` re-discovers tools.

## Background jobs

The built-in `job` tool manages shell jobs through a detached runner (`mote job-serve`, started on demand):

- `start`: `command` (shell command), optional `cwd`, `timeout_ms` (0/omitted = unlimited), `label`, `shell`, `env`; returns `job_id`, `log_path`
- `status`, `wait` (`timeout_ms` default 30000, `0` waits until done; returns `wait_timed_out: true` if still running at the deadline), `follow` (`job_id`; streams new log lines as `tool_progress` while running, optional `timeout_ms` default 30000 / `0` unlimited, returns the final log tail and `follow_timed_out: true` on deadline), `list` (current session; `all: true` for every session), `logs` (`lines` tail), `cancel`

State lives in `<home>/jobs/jobs/*.json`; logs in `<home>/jobs/logs/*.log`. On Windows the runner is created through WMI (`Win32_Process.Create`) outside the host Job Object; transient `Win32_Process.Create returned 8` startup failures are retried with bounded exponential backoff (default 3 retries, 250 ms base, 5 s cap; `MOTE_JOBS_START_RETRIES` and `MOTE_JOBS_START_BACKOFF_MS` override, `0` disables retries/delay). On Unix the runner starts in its own process group and job state/logs are restricted to the owner (`0600` files, `0700` job directories). It exits after 10 idle minutes without running jobs (`MOTE_JOBS_IDLE_MS` overrides). Jobs are tagged with the current session.

## Tests

```sh
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo fmt -- --check
```

Cargo build/test/clippy, coverage, packaging, SBOM metadata and preflight commands use `--locked` so the committed `Cargo.lock` must remain unchanged; `cargo fmt` and `cargo audit` do not accept `--locked` and never modify the lockfile.

`.gitattributes` enforces LF line endings (`* text=auto eol=lf`) with explicit rules for `.node-version`, shell, JavaScript/TypeScript, Rust, TOML, YAML, JSON, Markdown, PowerShell and lockfiles; `tests/workflow-pins.js` verifies the rules and rejects tracked text files containing CR bytes.

Run the unified local pre-release checks (version metadata, fmt, clippy, tests, generated protocol types, workflow policy, release build and binary `--version`):

```sh
node scripts/preflight.js
node scripts/preflight.js --skip-build   # CI test jobs use this
node scripts/preflight.js --list         # validate metadata + print planned commands
```

Reproducible-build verification (clean same-path rebuild comparison; Windows uses `/Brepro` via `.cargo/config.toml`):

```sh
node scripts/verify-reproducible.js                          # two isolated rebuilds
node scripts/verify-reproducible.js --target <rust-target>   # compare existing build with rebuild
```

CI Ubuntu and every Release package job run `verify-reproducible.js --target <target>` before attestation/upload.

CI `lint` job runs `actionlint` on all workflows, `zizmor .github/workflows` workflow-security analysis, `shellcheck scripts/*.sh tests/*.sh`, and `scripts/lint-powershell.ps1` over `scripts/` and `tests/`; `shellcheck` v0.12.0 is installed through pinned `taiki-e/install-action` with explicit checksum verification and no fallback, `actionlint` v1.7.12 by checksum-verified `scripts/install-actionlint.sh`, `zizmor` v1.34.0 by checksum-verified `scripts/install-zizmor.sh`, and PSScriptAnalyzer v1.25.0 by checksum-verified `scripts/install-psscriptanalyzer.ps1`.

Dependency supply-chain checks (also run by CI):

```sh
cargo install cargo-audit --version 0.23.0 --locked
cargo install cargo-deny --version 0.22.3 --locked
cargo audit
cargo deny --locked check all   # advisories/bans/licenses/sources policy in deny.toml
```

CI and Security workflows pin `cargo-audit` v0.23.0, `cargo-deny` v0.22.3, `cargo-llvm-cov` v0.9.4, and `shellcheck` v0.12.0 through `taiki-e/install-action` with explicit `checksum: true` and `fallback: none`; `tests/workflow-pins.js` rejects unpinned tools or fallback-enabled installs.

CI, Security and Release workflows pin Rust to `1.101.0` via `dtolnay/rust-toolchain`, with `rustfmt, clippy` components for the test job and `llvm-tools-preview` for coverage; `rust-toolchain.toml` pins the same `1.101.0` channel with `profile = "minimal"` and `components = ["rustfmt", "clippy"]`, and `tests/workflow-pins.js` enforces consistency between the toolchain file and all workflow Rust pins.

CI also has an `msrv` job pinned to Rust `1.88.0` matching `Cargo.toml` `rust-version`; it sets `RUSTUP_TOOLCHAIN=1.88.0` to override the repository toolchain file, prints the active versions, runs `cargo build --release --locked`, and runs `cargo test --locked`. Workflow policy tests enforce the 1.88.0 MSRV pin alongside the main 1.101.0 pins.

Jobs that run repository Node scripts pin Node.js `26.15.1` through SHA-pinned `actions/setup-node` v7.2.0 (`8fccf151e3ba8038c300f83b40c8fd1e94f9c5ce`) with `package-manager-cache: false`; `.node-version` pins the same `26.15.1` version, and workflow policy tests require consistency with every setup-node pin and reject unpinned or alternate versions.

Workflows declare deny-all top-level `permissions: {}`, every job declares explicit least-privilege permissions (read-only by default; write scopes limited to release attestation/publish and CodeQL analysis), and every `actions/checkout` sets `persist-credentials: false`; `tests/workflow-pins.js` enforces the exact permission map, safe trigger allowlist (`push`, `pull_request`, `schedule`, `workflow_dispatch`) and checkout credential hardening.

A scheduled `Security` workflow (`.github/workflows/security.yml`, Mondays 06:00 UTC and manual `workflow_dispatch`) runs `cargo audit`, `cargo deny --locked check all`, workflow/repository policy tests, pinned gitleaks full-history secret scanning, and a `version-drift` job that checks `Cargo.lock` updates (`cargo update --dry-run`), workflow `tool@version` pins, `.node-version` against latest Node.js LTS, `rust-toolchain.toml` against latest Rust stable, and every checksum-pinned installer script version, publishing a Markdown update-hints report to the job step summary; all jobs use pinned actions and explicit permissions/timeouts.

`deny.toml` pins full Cargo policy: advisory DB URL with an empty ignore list, duplicate-version and wildcard bans denied, an explicit license allowlist, and crates.io-only source allowlisting; `tests/workflow-pins.js` enforces the `cargo deny --locked check all` command and pinned configuration. The same policy test statically validates `Cargo.lock` version 4, the single root package version, and every external package's crates.io source and SHA-256 checksum.

CI and Security `deny` jobs also run pinned `cargo-machete` v0.10.1 installed by checksum-verified `scripts/install-cargo-machete.sh` (`cargo machete --skip-target-dir`) to reject unused dependencies, and pinned `cargo-semver-checks` v0.52.0 installed by checksum-verified `scripts/install-cargo-semver-checks.sh`; `scripts/check-semver.sh` fetches full history and compares the API against the previous release tag when HEAD is tagged (otherwise the latest reachable tag). The Release `verify-version` pre-gate runs the same `cargo-machete` and `cargo-semver-checks` checks plus pinned `cargo-audit` v0.23.0 and `cargo-deny` v0.22.3 (`cargo audit`, `cargo deny --locked check all`) before `package` can start. Workflow policy tests enforce installer pins/hashes, baseline logic, full-history checkout and commands.

The CI workflow also supports manual `workflow_dispatch` runs in addition to push/PR triggers.

Workflow policy tests also enforce an explicit action repository allowlist (`actions/attest-build-provenance`, `actions/checkout`, `actions/dependency-review-action`, `actions/download-artifact`, `actions/setup-node`, `actions/upload-artifact`, `dtolnay/rust-toolchain`, `github/codeql-action`, `taiki-e/install-action`); every external `uses:` entry must use an allowlisted repository pinned to a 40-char commit SHA, and `docker://` actions are rejected.

Repository consistency policy tests (`tests/repo-consistency.js`, run by preflight, Security policy and Rust CLI tests) validate Cargo/CHANGELOG/README release versions, `.node-version`, `rust-toolchain.toml`, MSRV and installer tool version/SHA-256 pins against workflow and README examples.

Version-drift audits (`scripts/audit-version-drift.js`, helper tests in `tests/audit-version-drift.js` run by preflight, Security policy and Rust CLI tests, scheduled Security `version-drift` job) report `cargo update --dry-run` `Cargo.lock` updates, workflow tool pins against crates.io/GitHub releases, workflow GitHub Action SHA pins against upstream latest release/tags and tag commit SHAs (including major-only `# vN` comments and non-version pins), `.node-version` against latest Node.js LTS, `rust-toolchain.toml` against latest Rust stable, installer script versions against upstream releases, and the Android APK check's Kotlin compiler version against Maven Central stable metadata plus all seven Maven jar SHA-256 checksums; `--output FILE` writes a Markdown report and audit errors fail the job after the report is published. Every external action pin must be a 40-char SHA with a parseable `# vX[.Y[.Z]]` version comment, or use the controlled non-version comment allowlist (`dtolnay/rust-toolchain` toolchain version and `taiki-e/install-action` tool name); `tests/workflow-pins.js` and the drift parser reject missing, malformed or conflicting comments and enforce that allowlist entries are used. `tests/repo-consistency.js` additionally validates `android-apk-check.js` Kotlin pin/versioned jar URLs/seven unique hashes against README references.

CI and Security also include a `secret-scan` job using gitleaks v8.30.1 installed by checksum-verified `scripts/install-gitleaks.sh` (`fetch-depth: 0`, redacted output, `--exit-code 1`); workflow policy tests enforce the pin, command, full-history checkout and least-privilege permissions.

A `Dependency Review` workflow (`.github/workflows/dependency-review.yml`, pull requests targeting `master`) runs pinned `actions/dependency-review-action` v5.0.1 (`bbc44d14a204704ccc493733616cd1e93a0321ec`) with `fail-on-severity: high`, deny-all top-level permissions, `contents: read` job permissions and a 10-minute timeout.

A `CodeQL` workflow (`.github/workflows/codeql.yml`, push/PR on master, Mondays 07:00 UTC and manual `workflow_dispatch`) analyzes JavaScript/TypeScript with pinned `github/codeql-action` v4 actions, explicit minimal permissions (`security-events: write` only in the analyze job) and a 30-minute timeout.

Dependabot opens weekly grouped update PRs for Cargo dependencies and GitHub Actions via `.github/dependabot.yml` with cooldown settings (`default-days: 7`, `semver-major-days: 30`, `semver-minor-days: 7`, `semver-patch-days: 3`); `tests/workflow-pins.js` validates workflow permissions/timeouts, action SHA pinning, the Dependabot update plan and the exact cooldown map.

Benchmark local `serve` throughput and tool overhead (requires release build and Node):

```sh
cargo build --release --locked
node scripts/bench.js
node scripts/bench.js 50 --check   # regression gate (MOTE_BENCH_MIN_TPS / MOTE_BENCH_MAX_WORKER_P95_MS)
```

Package a local release archive into `dist/` (`mote-v<version>-<target>.zip` on Windows / `.tar.gz` on Unix plus sha256). Set `MOTE_TARGET` to cross-package a non-host rust target (with `CARGO_TARGET_DIR` honored):

```sh
bash scripts/package.sh        # Unix
pwsh scripts/package.ps1       # Windows
MOTE_TARGET=x86_64-apple-darwin bash scripts/package.sh
```

Pushing a `v*` tag runs the Release workflow: an early `verify-version` job runs `scripts/verify-release-tag.js`, pinned `cargo-audit`, pinned `cargo-deny` (`cargo deny --locked check all`), pinned `cargo-machete` and pinned `cargo-semver-checks` (with full git history and Rust 1.101.0) and blocks packaging unless the tag matches `Cargo.toml`, `Cargo.lock` and `CHANGELOG.md`, the dependency audit/policy passes, dependencies are all used and the API is SemVer-compatible; then it builds and packages Linux x64, Windows x64 and macOS arm64/x64, attests build provenance for each archive/checksum, verifies every SHA-256 checksum, generates a CycloneDX 1.5 SBOM (`mote-v<version>-sbom.cdx.json`) from `cargo metadata` and includes it in `SHA256SUMS`, writes and attests the combined `SHA256SUMS` asset and attests the SBOM, runs `scripts/verify-release.js` (SHA256SUMS + sidecar checksums, SBOM validation, `gh attestation verify` for all four archives, `.sha256` sidecars, SBOM and `SHA256SUMS`, rejects unexpected unverified files, and runs extraction/smoke checks including Linux `mote --version`; Windows `package.ps1` also extracts and runs `mote.exe --version`, and macOS packaging extracts/runs the host-architecture `mote --version` before upload), and publishes the archives, SBOM and checksums as GitHub Release assets. Verify downloaded assets with `sha256sum -c SHA256SUMS` and/or:

```sh
gh release download v0.4.0 -R Yoimiya-Naganohara/mote -D release-artifacts
node scripts/verify-release.js release-artifacts --version v0.4.0
```

```sh
gh attestation verify mote-v0.4.0-x86_64-unknown-linux-gnu.tar.gz -R Yoimiya-Naganohara/mote
gh attestation verify mote-v0.4.0-sbom.cdx.json -R Yoimiya-Naganohara/mote
```

Install a published release binary into `<home>/bin` (`~/.mote/bin`), verifying the release SHA-256 automatically:

```sh
node scripts/install.js                                       # latest GitHub release
node scripts/install.js --version v0.4.0                     # specific tag
node scripts/install.js --version v0.4.0 --verify-attestation # require gh attestation verify
node scripts/install.js --sbom-dir ./sbom --verify-attestation # also download + verify SBOM
node scripts/install.js --dir ./bin --force                   # custom directory / overwrite
```

`--verify-attestation` (or `MOTE_VERIFY_ATTESTATION=1`) requires the GitHub `gh` CLI and verifies the downloaded archive against the repository and `.github/workflows/release.yml` signer workflow before extraction; when `--sbom-dir DIR` (or `MOTE_SBOM_DIR`) is set, the release SBOM is downloaded to `DIR` and also verified before extraction/installation, and the JSON result includes `sbom`. `MOTE_GH_BIN` can override the `gh` executable path.

Supported targets: Windows x64 (`.zip`), Linux x64 (`.tar.gz`), macOS arm64/x64 (`.tar.gz`). `--repo`, `--api-base` and `--download-base` (or env `MOTE_REPO`, `MOTE_API_BASE`, `MOTE_DOWNLOAD_BASE`) override GitHub endpoints.

### Optional code signing

Packaging scripts sign release binaries only when the corresponding environment variables (mapped from repository secrets/vars in the Release workflow) are set; otherwise they print `code signing ... skipped` and produce unsigned artifacts as before. Partial signing settings fail fast.

- Windows Authenticode: `MOTE_WINDOWS_PFX_BASE64`, `MOTE_WINDOWS_PFX_PASSWORD`, optional `MOTE_WINDOWS_TIMESTAMP_URL` (`vars.MOTE_WINDOWS_TIMESTAMP_URL`, default `http://timestamp.digicert.com`). `scripts/sign-windows.ps1` signs `mote.exe` before zipping and requires a valid signature.
- macOS: `MOTE_MACOS_SIGN_IDENTITY` enables `scripts/sign-macos.sh` (`codesign --force --options runtime --timestamp`); optional certificate import uses `MOTE_MACOS_CERT_P12_BASE64`, `MOTE_MACOS_CERT_PASSWORD`, `MOTE_MACOS_KEYCHAIN_PASSWORD` with a temporary keychain; optional notarization uses `MOTE_MACOS_NOTARY_APPLE_ID`, `MOTE_MACOS_NOTARY_TEAM_ID`, `MOTE_MACOS_NOTARY_PASSWORD` with `xcrun notarytool submit --wait`.
- CI `signing` job (Windows + macOS) generates self-signed code-signing certificates and runs `tests/signing-windows.ps1` / `tests/signing-macos.sh`: it signs a small Rust fixture with the real signing scripts, verifies the signature, confirms a tampered binary fails verification, and confirms a wrong PFX password is rejected. Test-only `-AllowUntrusted`/`-NoTimestamp` and `--no-timestamp` switches are used for self-signed fixtures; production packaging keeps strict verification and timestamping.

## Scope / next steps

This is the 0.4.x line: core loop, sessions, manifest tools (including persistent workers), MCP, hooks, artifact offload, multimodal content blocks, background jobs, CLI and serve protocol. Deliberately absent: UI, built-in memory/RAG (the `examples/memory.*` extension shows the intended path), workflow graphs, permissions/sandbox, provider-specific auth beyond OpenAI-compatible bearer. Add those as separate extensions/clients rather than in the core.
