# tiny-agent UML

These diagrams use [Mermaid](https://mermaid.js.org/), which renders directly in
GitHub, VS Code, and most Markdown viewers. They describe the current core:
single-binary CLI / library, JSONL sessions, streaming providers, manifest/MCP
tools, hooks, persistent workers, and detached background jobs.

---

## 1. Component diagram

```mermaid
flowchart LR
    subgraph Clients["Entry points / Clients"]
        CLI["tiny-agent CLI<br/>run · chat · sessions · tools · job"]
        SERVE["tiny-agent serve<br/>JSONL protocol"]
        LIB["Rust library<br/>tiny_agent"]
        JOBRUN["job-serve<br/>detached runner"]
    end

    subgraph Core["tiny-agent core"]
        AGENT["Agent<br/>turn loop · catalog · artifacts"]
        CONFIG["Config<br/>file + env override"]
        STORE["SessionStore<br/>JSONL + cache"]
        MANIFEST["ToolSet / ToolManifest<br/>*.tool.json"]
        TOOLS["tools<br/>env · process · persistent worker"]
        PROVIDER["provider<br/>HTTP · process · SSE/JSON parser"]
        HOOKS["hooks<br/>before_turn · after_tool · after_turn"]
        MCP["McpPool / McpSession<br/>stdio JSON-RPC"]
        JOB["job module<br/>tool handler + runner RPC"]
    end

    subgraph External["External processes / services"]
        LLM["OpenAI-compatible HTTP API"]
        PROV["provider_process<br/>NDJSON child"]
        TOOLP["One-shot tool process"]
        WORKER["Persistent tool worker"]
        MCPP["MCP stdio server"]
        HOOKP["Hook process"]
        SHELL["Shell job subprocess"]
    end

    subgraph Disk["<home>"]
        CFG[("config.json")]
        SESS[("sessions/*.jsonl")]
        ART[("artifacts/")]
        JOBS[("jobs/jobs · logs · runner.json")]
    end

    CLI --> AGENT
    SERVE --> AGENT
    LIB --> AGENT
    CLI --> CONFIG
    SERVE --> CONFIG
    JOBRUN <--> JOBS

    AGENT --> CONFIG
    AGENT --> STORE
    AGENT --> MANIFEST
    AGENT --> TOOLS
    AGENT --> PROVIDER
    AGENT --> HOOKS
    AGENT --> MCP
    AGENT --> JOB

    CONFIG --> CFG
    STORE --> SESS
    AGENT --> ART
    JOB <--> JOBS
    JOB --> JOBRUN

    PROVIDER --> LLM
    PROVIDER --> PROV
    TOOLS --> TOOLP
    TOOLS --> WORKER
    MCP --> MCPP
    HOOKS --> HOOKP
    JOB --> SHELL
```

---

## 2. Class diagram

```mermaid
classDiagram
    class Config {
        +String base_url
        +String model
        +String api_key_env
        +String api_key
        +String system
        +usize max_tool_rounds
        +u64 tool_timeout_ms
        +Vec~String~ extensions
        +Vec~McpServerConfig~ mcp_servers
        +Vec~HookConfig~ hooks
        +usize max_tool_output_bytes
        +Map headers
        +u64 request_timeout_ms
        +usize max_retries
        +usize max_context_messages
        +bool lazy_tools
        +Option~ProviderProcessConfig~ provider_process
        +load() Result
        +load_from(home) Result~Config~
        +api_key() String
        +extension_paths(home) Vec~PathBuf~
    }

    class Agent {
        -RwLock~Config~ config
        -PathBuf home
        -SessionStore store
        -Mutex extension_dirs
        -Mutex extra_dirs
        -RwLock~Catalog~ catalog
        -RwLock~McpPool~ mcp_pool
        -Mutex config_mtime
        +new(config, home) Result~Agent~
        +run_turn(session, input, sink) Result~String~
        +reload_config() Result
        +reload_mcp() Vec~String~
        +reload_all() Result
        +mount_extension_dir(dir) Result
        +unmount_extension_dir(dir) Result
        +tool_names() Vec~String~
        +find_tool_definitions(args) Value
    }

    class Catalog {
        +ToolSet manifests
        +Vec~McpTool~ mcp_tools
    }

    class SessionStore {
        -PathBuf dir
        -Mutex cache
        +new(home) SessionStore
        +validate_id(id) Result
        +load(session) Result
        +append(session, message) Result
        +list() Result
    }

    class StoredMessage {
        +String role
        +Option~String~ content
        +Option~String~ tool_call_id
        +Option~String~ name
        +Option tool_calls
        +u64 at
        +user(text) StoredMessage
        +assistant(content, calls) StoredMessage
        +tool(call_id, name, content) StoredMessage
    }

    class ToolCall {
        +String id
        +String name
        +String arguments
    }

    class ToolManifest {
        +String name
        +String description
        +Value parameters
        +String command
        +Vec~String~ args
        +Map env
        +Vec~String~ inherit_env
        +Option~String~ cwd
        +bool dangerous
        +bool persistent
        +PathBuf path
        +definition() Value
    }

    class ToolSet {
        +Vec~ToolManifest~ tools
        +Vec~String~ manifest_paths
        +load(dirs) Result~ToolSet~
        +find(name) Option~ToolManifest~
        +definitions() Vec~Value~
    }

    class Provider {
        +String base_url
        +String api_key
        +String model
        +Map headers
        +u64 timeout_ms
        +usize max_retries
    }

    class ProcessProvider {
        +String command
        +Vec~String~ args
        +Map env
        +Vec~String~ inherit_env
        +u64 timeout_ms
        +usize max_retries
        +from_config(config, timeout_ms, max_retries) ProcessProvider
        +stream_chat(model, messages, tools, on_text) Result~ChatResult~
    }

    class ChatResult {
        +String text
        +Vec~ToolCall~ tool_calls
    }

    class McpPool {
        -Vec~McpServerConfig~ servers
        -Mutex sessions
        +new(servers) McpPool
        +discover_tools() Result
        +call_tool(tool, arguments) Result~String~
    }

    class McpSession {
        -McpServerConfig server
        -Child child
        -ChildStdin stdin
        -Receiver lines
        -u64 next_id
        -connect(server) Result~McpSession~
        -request(method, params) Result~Value~
        -list_tools() Result
        -call_tool(name, arguments) Result~String~
    }

    class McpTool {
        +String registered_name
        +String server
        +String remote_name
        +String description
        +Value parameters
        +definition() Value
    }

    class HookConfig {
        +String event
        +String command
        +Vec~String~ args
        +Map env
        +Option~u64~ timeout_ms
    }

    class ProcessOutput {
        +ExitStatus status
        +String stdout
        +String stderr
    }

    class JobRecord {
        +String id
        +String state
        +String session
        +String label
        +String command
        +String cwd
        +u64 timeout_ms
        +Option~u32~ pid
        +u64 created_at
        +u64 started_at
        +u64 updated_at
        +Option~u64~ finished_at
        +Option~i32~ exit_code
        +String error
        +String log_path
        +Option~bool~ cancel_requested
        +Option~bool~ timed_out
    }

    Agent *-- Config
    Agent *-- SessionStore
    Agent *-- Catalog
    Catalog *-- ToolSet
    Catalog o-- McpTool
    Agent *-- McpPool
    Agent ..> Provider : creates per turn
    Agent ..> ProcessProvider : optional per turn
    Agent ..> HookConfig : runs hooks
    Agent ..> ProcessOutput : via tools
    Agent ..> JobRecord : via job tool

    SessionStore ..> StoredMessage : persists
    StoredMessage *-- ToolCall
    ToolSet *-- ToolManifest

    Provider ..> ChatResult
    ProcessProvider ..> ChatResult
    ChatResult *-- ToolCall

    McpPool *-- McpSession : pooled by server
    McpPool *-- McpTool : discovers
```

---

## 3. Core turn sequence

```mermaid
sequenceDiagram
    autonumber
    actor User
    participant CLI as CLI / serve / library
    participant Agent
    participant Config
    participant Store as SessionStore
    participant Hooks as hooks
    participant Catalog as ToolSet / McpPool
    participant Provider as HTTP or process provider
    participant Tool as tools::run_tool / job / MCP
    participant Sink as EventSink

    User->>CLI: send(session, input)
    CLI->>Agent: run_turn(session, input, sink)
    Agent->>Agent: refresh_config_lenient()
    Agent->>Agent: refresh_manifests_lenient()
    Agent->>Config: read current snapshot
    Agent->>Store: load(session)
    Agent->>Hooks: before_turn(hooks, input)
    Hooks-->>Agent: text + contexts
    Agent->>Store: append(user message)
    Agent->>Agent: build system + trimmed API messages

    loop up to max_tool_rounds
        Agent->>Catalog: advertised tools (lazy / tool_find)
        Agent->>Provider: stream_chat(messages, tools, on_text)
        Provider-->>Sink: TextDelta events
        Provider-->>Agent: ChatResult(text, tool_calls)
        Agent->>Store: append(assistant message)

        alt no tool calls
            Agent->>Hooks: after_turn(...)
            Agent-->>CLI: final answer
        end

        loop each tool call
            Agent->>Sink: ToolCall event
            alt tool_find
                Agent->>Agent: search definitions + activate lazy tools
            else lazy tool not active
                Agent->>Agent: return tool error
            else job / MCP / manifest tool
                Agent->>Tool: execute
                Tool-->>Agent: raw result
            end
            Agent->>Hooks: after_tool(...)  (fail-open)
            Agent->>Agent: offload oversized output to artifacts
            Agent->>Sink: ToolResult event
            Agent->>Store: append(tool message)
        end
    end
```

---

## 4. Tool dispatch flow

```mermaid
flowchart TD
    A["execute_tool(session, name, args, config)"] --> B{"name is job?"}
    B -- yes --> J["job::handle_tool()<br/>RPC to detached job-serve"]
    J --> Z["return string result"]
    B -- no --> C{"name starts with mcp__?"}
    C -- yes --> M["McpPool::call_tool(tool, args)"]
    M --> M2{"session request ok?"}
    M2 -- yes --> Z
    M2 -- "no (evict + reconnect once)" --> M
    C -- no --> D{"manifest found in ToolSet?"}
    D -- no --> E["tool error: unknown tool"]
    D -- yes --> F{"manifest.persistent?"}
    F -- no --> P["run_process one-shot<br/>stdin JSON -> stdout"]
    P --> Z
    F -- yes --> W["acquire worker<br/>key = manifest path / fingerprint"]
    W --> W2{"fingerprint unchanged?"}
    W2 -- yes --> W3["reuse worker process"]
    W2 -- no --> W4["spawn new worker<br/>drop old worker tree"]
    W3 --> W5["NDJSON call<br/>timeout_ms=0 means unlimited"]
    W4 --> W5
    W5 --> W6{"result or transport error?"}
    W6 -- result --> Z
    W6 -- "transport error (retry once)" --> W
    W6 -- "worker error response" --> E2["return tool error (no retry)"]
    P --> Z
```

---

## 5. `provider_process` streaming sequence

```mermaid
sequenceDiagram
    autonumber
    participant Agent
    participant PP as ProcessProvider
    participant Child as provider process
    participant Out as stdout reader thread
    participant Err as stderr reader thread

    Agent->>PP: stream_chat(model, messages, tools, on_text)
    PP->>PP: build NDJSON request + filtered env
    loop attempts = max_retries + 1
        PP->>Child: spawn with piped stdin/stdout/stderr
        PP->>Child: write one JSON request, then close stdin
        par stdout
            Child-->>Out: line {"type":"text_delta"|"tool_call"|"error"|"done"}
            Out-->>PP: line via mpsc channel
            PP-->>Agent: on_text(delta) immediately
        and stderr
            Child-->>Err: stderr bytes
        end
        alt done
            PP->>Child: wait for exit (bounded by timeout_ms)
            PP-->>Agent: Ok(ChatResult)
        else timeout / protocol error / non-zero exit
            PP->>Child: kill process tree
            alt no text emitted and attempts remain
                PP->>Child: retry with backoff
            else emitted or no attempts left
                PP-->>Agent: Err(message)
            end
        end
    end
```

---

## 6. `serve` protocol sequence

```mermaid
sequenceDiagram
    autonumber
    actor Frontend as Thin frontend / SDK
    participant Serve as tiny-agent serve
    participant Agent
    participant Sink as PrintSink(EventSink)
    participant Notify as stdout JSONL

    Frontend->>Serve: {"type":"send","id":1,"session":"demo","text":"hi"}
    Serve->>Agent: run_turn(session, text, sink)
    loop while turn runs
        Agent->>Sink: TextDelta / ToolCall / ToolResult
        Sink->>Notify: {"type":"event","event":"...","id":1,...}
        Notify-->>Frontend: stream event
    end
    alt success
        Agent-->>Serve: answer
        Serve->>Notify: {"type":"done","id":1,"session":"demo","text":"..."}
    else error
        Serve->>Notify: {"type":"error","id":1,"session":"demo","message":"..."}
    end

    Frontend->>Serve: list_sessions / list_tools / reload / mount / unmount
    Serve->>Agent: management request
    Agent-->>Serve: result
    Serve->>Notify: sessions / tools / reloaded / error
```

---

## 7. Background job lifecycle

```mermaid
stateDiagram-v2
    [*] --> running : start_job\n(command validated, process spawned)
    running --> succeeded : process exits 0\n(not cancelled, not timed out)
    running --> failed : non-zero exit\nor spawn/wait error
    running --> failed : timeout_ms exceeded\n(timed_out = true)
    running --> cancelled : cancel requested\n(process tree killed)
    succeeded --> [*]
    failed --> [*]
    cancelled --> [*]

    note right of running
        State is persisted in <home>/jobs/jobs/<id>.json.
        Runner survives host exits; on runner restart,
        running records are re-adopted or marked failed.
    end note
```

---

## 8. Dynamic reload and mounting

```mermaid
sequenceDiagram
    autonumber
    actor Caller as CLI / serve
    participant Agent
    participant Config as config.json
    participant FS as extension directories
    participant MCP as McpPool
    participant Worker as Workers

    Caller->>Agent: reload / reload_all()
    Agent->>Config: read config.json (mtime check)
    Config-->>Agent: new Config snapshot
    Agent->>FS: scan *.tool.json recursively
    FS-->>Agent: ToolSet (or warn & keep old on error)
    Agent->>MCP: rebuild pool from config.mcp_servers
    MCP-->>Agent: discover_tools() + warnings
    Agent-->>Caller: tool names

    Caller->>Agent: mount(dir) / unmount(dir)
    Agent->>FS: update extra_dirs + rescan
    Agent-->>Caller: tool names

    Note over Worker: Persistent workers compare manifest + script\nfile metadata each call and replace the worker\nwhen files change (no restart).
```
