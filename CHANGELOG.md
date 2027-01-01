# Changelog

## 0.4.0 — 2027-01-02

### Changed
- Breaking (`StoredMessage` gains the public `content_parts` field to store multimodal blocks alongside the legacy `content` string); bumped from 0.3.x to 0.4.0 accordingly. Text-only JSONL sessions stay backward compatible.
- Media artifact references are restricted to a single file under `<home>/artifacts/media/`; traversal, absolute paths and paths outside that directory are rejected and covered by unit tests.

### Added
- Core multimodal message content blocks (`src/content.rs`): optional `media` blocks on `serve send` / `Agent::run_turn_with_parts` and `mote run --image/--audio/--file` for `image` / `audio` / `file` with inline base64 or artifact references, automatic offload above `max_inline_media_bytes` to `artifacts/media/`, OpenAI-compatible content arrays for HTTP/process providers, and Anthropic image translation in `examples/provider-anthropic.js`; text-only JSONL sessions and text-only tool results keep their existing string shape. `serve send` media accepts only non-text blocks.
- Persistent worker and example tool upgrades: `examples/devtools` (`read_file`/`write_file`/`sh`) and `examples/memory.js` now run as NDJSON `--worker` persistent processes, `sh` prefers `pwsh` and keeps a long-lived PowerShell host on Windows (`MOTE_SHELL_PERSISTENT=0` disables), and the worker pool supports configurable per-manifest concurrency via `MOTE_WORKER_INSTANCES` (default 1, `0` allows one per concurrent call).
- Tool and MCP media results: external tools can print a `{"mote_content":[...]}` `ContentBlock` envelope, MCP `text`/`image`/`audio` result blocks become tool `content_parts`, `read_file` in `examples/devtools` returns PNG/JPEG/GIF/WebP images as image blocks (bounded to 24 MiB), and `provider-anthropic.js` forwards tool-result images as Anthropic content blocks.
- Image attachments in `examples/mote-chat-rune`: native multi-file picker, drag/drop and clipboard paste, base64 upload through the bridge `/send` media field, bounded thumbnail previews with per-session pending drafts and remove buttons, media-only sends, sent-image bubbles, and history rendering that resolves artifact references through the new authenticated `GET /artifacts/media/<file>` bridge endpoint (real-path confined to `<home>/artifacts/media/`). The multi-session E2E smoke now also attaches a >256 KiB PNG, verifies the provider receives the image, reloads the session and renders the offloaded artifact image.
- Native window controls on desktop: the Rune client now uses `Titlebar::new(48.0)` with a custom titlebar band and `.window_drag()` instead of a borderless window, so Windows/Linux/macOS get the platform's own minimize/maximize/close controls, resize edges, Aero Snap, Alt+Space window menu and double-click maximize while keeping the acrylic backdrop; the view reserves `Cx::chrome_insets()` around the native caption buttons.
- True multi-session support in `examples/mote-chat-rune`: each session keeps its own transcript, running stream, activity state, status and draft; switching sessions or starting a new chat while a turn is running keeps the background turn alive and shows a `Generating…` indicator in the sidebar; stream and cancel events are tagged by session.
- Settings follows the HTML design as a session that covers the window titlebar while keeping the chat sidebar visible: a centered 1056pt shell with a 256pt rail, 728pt page column, subtle transparent rail search, Back to chat, 28pt nav rows, select-style Theme/API-type controls, 22pt accent swatches, 30×18 switches, 28pt inputs, 20pt card rows and a single-column layout below 800pt width. Pages are Appearance/Chat/API/Connection/About and persist System/Light/Dark theme, Blue/Graphite/Green/Pink accents, Enter-sends/Follow-latest toggles, and API type (OpenAI-compatible/OpenAI/Anthropic), Base URL, API key (secure input) and Model in `chat-rune.json` under `MOTE_HOME`/`~/.mote`; selecting a chat, New chat or Back to chat closes it.
- Session rename/delete actions in the sidebar (hover/active icons and double-click rename, two-click delete confirm) via `/sessions/rename` and `/sessions/delete`; the sidebar footer is a full-width Settings entry matching the design (Copy chat and the refresh button were removed). The shell now uses the 272pt sidebar, left-aligned title pill with only a Settings titlebar button, plain Markdown assistant replies, and the OpenCode-style activity timeline (summary grammar, nested rail, 28pt tool rows).
- Multi-session end-to-end smoke phase (`slow background` turn keeps streaming while a new chat completes `hello parallel`), a settings-session smoke phase (sidebar Settings entry opens the API page while the sidebar stays visible and the composer is replaced), an image attachment/history phase, 26 app tests including media preview/session-draft coverage and settings/API parse round-trip, search and session-switch close behavior.

## 0.3.51 — 2027-01-01

### Changed
- Port the abus Rune chat visual shell into `examples/mote-chat-rune`: frameless acrylic desktop window with `WindowBackdrop::Acrylic`, matte acrylic title pill/buttons, floating conversation sidebar with search and New chat, accent-filled user bubbles and translucent assistant/error bubbles with asymmetric corners, expandable tool Activity card, and a floating rounded composer with icon send/stop control. Add hover-revealed message actions, Copy/Copied, error Dismiss and Retry/Regenerate actions, and keep the existing localhost bridge protocol and Android layout unchanged. Expand headless UI tests to 13 and keep the Windows E2E smoke passing.

## 0.3.50 — 2027-01-01

### Added
- Bring the Rune client closer to the abus chat UX: add a sidebar New chat action with per-session in-memory drafts, quietly refresh sessions after completed/cancelled turns without overwriting status, add Copy message actions with a timed Copied confirmation (via Rune `Tx::copy`/`wake_after`), show a live tool Activity card from `tool_call`/`tool_progress`/`tool_result` events, use asymmetric chat bubble corners, and expand headless UI tests (9 app tests) plus end-to-end smoke verification.

## 0.3.49 — 2027-01-01

### Security
- Extend repository consistency and dependency-drift auditing to the Android APK toolchain: `tests/repo-consistency.js` validates `android-apk-check.js` `KOTLIN_HOME_VERSION`, seven unique Maven jar URLs/hashes, Kotlin artifact URL version matching and README Kotlin version references; `scripts/audit-version-drift.js` parses the same pins, selects the highest stable Kotlin version from Maven Central metadata, downloads all seven Maven jars and verifies their SHA-256 (`7/7`) with update hints/errors; add offline parser and Maven metadata fixture tests plus workflow-pins assertions.

## 0.3.48 — 2027-01-01

### Added
- Make Android APK verification repeatable in `examples/mote-chat-rune/scripts/android-apk-check.js`: installs seven SHA-256-pinned Kotlin 2.5.0 compiler jars from Maven Central into a private `KOTLIN_HOME`, installs the pinned Rune CLI via locked `cargo install --debug` unless `--rune-bin` is supplied, ensures `aarch64-linux-android`, runs `rune android build --abi arm64-v8a`, and verifies the APK with `jar tf`, `aapt2 dump badging` (package/activity/INTERNET/ABI) and `apksigner.jar` v2/v3 signature checks. Add manual `Android APK` workflow (Windows, locked actions/pins) with workflow-pins policy enforcing the workflow, pinned Kotlin hashes, Rune pin install, build command and APK assertions.

## 0.3.47 — 2027-01-01

### Added
- Solidify the Windows Rune client end-to-end smoke test in `examples/mote-chat-rune/scripts/e2e-smoke.js` with fixtures (`provider-e2e.js`, `script-send.json`, `script-cancel.json`): spawns a random-token local `http-bridge.js` over a temporary `MOTE_HOME`, drives the built Rune client headlessly with `--script --realtime --tree`, asserts send/streamed reply, history reload and cancel partial reply (`Cancelled`), resolves relative binary paths against the caller cwd, and cleans up process trees/temp files. Add manual `Rune Smoke` workflow (Windows, locked root/example builds and app tests) with workflow-pins policy checks and README instructions.

## 0.3.46 — 2027-01-01

### Added
- Complete Rune client verification: add `draft`/`status` keys and constrain the chat content column so the send control stays inside the window; verify `rune android build --abi arm64-v8a` builds a v2/v3-signed APK containing `libmote_chat_rune.so`; run a headless Windows Rune client smoke test against real `mote serve` + `examples/http-bridge.js` covering history load, streaming reply (`echo: hello e2e`) and cancel (partial `chunk0..` reply retained, status `Cancelled`).

## 0.3.45 — 2027-01-01

### Added
- Add `examples/mote-chat-rune/`, a standalone Rune desktop + Android client workspace over `examples/http-bridge.js`: session list, transcript export, SSE streaming replies/tool activity and cancel; `crates/app` includes an offline mock-server HTTP/SSE bridge test suite, Windows `cargo test` coverage, Android `aarch64-linux-android` cross-check, Android manifest INTERNET/cleartext-localhost configuration, and README instructions for `adb reverse tcp:8787 tcp:8787`. The workspace pins Rune `dev` rev `c6028c44ba49bd74ca8b29777b6505ec0688062b` and stays outside the root `mote` package/CI dependency graph.

## 0.3.44 — 2027-01-01

### Security
- Enforce action comment policy in both `scripts/audit-version-drift.js` and `tests/workflow-pins.js`: every external action pin must carry a parseable `# vX[.Y[.Z]]` version comment or a comment matching the controlled non-version allowlist (`dtolnay/rust-toolchain` toolchain version and `taiki-e/install-action` tool name), and external pins must be 40-char SHAs; missing, malformed or conflicting comments are rejected, unused allowlist entries fail policy, and offline tests cover every rejection path.

## 0.3.43 — 2027-01-01

### Security
- Extend `scripts/audit-version-drift.js` to parse every workflow GitHub Action 40-char SHA pin plus its version comment, resolve upstream latest semver release/tag (covering major-only comments and tags API fallback for CodeQL) and tag commit SHAs for non-version pins, report lagging or mismatched action pins with update hints, and refresh `dtolnay/rust-toolchain` to `v1` and `taiki-e/install-action` to `v2.91.14`; add offline fixture tests and workflow-pins policy assertions for the action drift parser/comparator.

## 0.3.42 — 2027-01-01

### Security
- Add scheduled dependency/tool version-drift auditing: `scripts/audit-version-drift.js` checks `cargo update --dry-run` for `Cargo.lock` updates, workflow `tool@version` pins (crates.io/GitHub releases), `.node-version` against latest Node.js LTS, `rust-toolchain.toml` against latest Rust stable, and checksum-pinned installer script versions, writing a Markdown update-hints report; the scheduled Security workflow runs it in a dedicated `version-drift` job (Rust 1.101.0, Node 26.15.1, read-only token, report published to the step summary) and policy tests enforce the job, report publication and helper tests.

## 0.3.41 — 2027-01-01

### Security
- Add repository consistency policy test (`tests/repo-consistency.js`) verifying Cargo.toml/Cargo.lock/CHANGELOG latest versions, README hello/release/attestation/installer version examples, `.node-version`, `rust-toolchain.toml` and MSRV references, installer script version/SHA-256 pins against README, and workflow tool pins against README; wire it into preflight, the Security policy job and Rust CLI tests.

## 0.3.40 — 2027-01-01

### Security
- Extend the Release `verify-version` pre-gate with pinned `cargo-audit` v0.23.0 and `cargo-deny` v0.22.3 (checksum-verified `taiki-e/install-action`, `fallback: none`), running `cargo audit` and `cargo deny --locked check all` before tag metadata, dependency and API checks; workflow policy tests enforce all gate commands so `package` cannot start unless they pass.

## 0.3.39 — 2027-01-01

### Security
- Move pinned `cargo-machete` and `cargo-semver-checks` checks into the Release `verify-version` pre-gate job (Rust 1.101.0, full-history checkout) so `package` depends on tag metadata, unused-dependency and API-compatibility verification before any artifact is built; workflow policy tests enforce the gate commands, checkout depth and dependency.

## 0.3.38 — 2027-01-01

### Security
- Add an explicit GitHub Action repository allowlist to workflow policy tests (`actions/attest-build-provenance`, `actions/checkout`, `actions/dependency-review-action`, `actions/download-artifact`, `actions/setup-node`, `actions/upload-artifact`, `dtolnay/rust-toolchain`, `github/codeql-action`, `taiki-e/install-action`); every external `uses:` must match the allowlist and `docker://` actions are rejected in addition to 40-char commit SHA pinning.

## 0.3.37 — 2027-01-01

### Security
- Add pinned `cargo-semver-checks` v0.52.0 API compatibility checks via checksum-verified `scripts/install-cargo-semver-checks.sh` and `scripts/check-semver.sh`; CI and Security `deny` jobs fetch full history and compare against the previous release tag when HEAD is tagged (otherwise the latest reachable tag), while workflow policy tests enforce installer pins/hash, baseline logic, full-history checkout and commands.

## 0.3.36 — 2026-12-31

### Security
- Add a pinned MSRV CI job using Rust 1.88.0 matching `Cargo.toml` `rust-version`, setting `RUSTUP_TOOLCHAIN=1.88.0` to override the repository 1.101.0 toolchain file, verifying the active toolchain, building with `--locked` and running `cargo test --locked`; workflow policy tests enforce the 1.88.0 MSRV pin alongside every 1.101.0 workflow pin.

## 0.3.35 — 2026-12-31

### Security
- Add pinned `cargo-machete` v0.10.1 unused-dependency check via checksum-verified `scripts/install-cargo-machete.sh` in CI and Security `deny` jobs (`cargo machete --skip-target-dir`); workflow policy tests enforce the installer pin/hash and job commands.

## 0.3.34 — 2026-12-31

### Security
- Add pinned `.node-version` (`26.15.1`) with LF enforcement; workflow policy tests require consistency between `.node-version` and every `actions/setup-node` pin across CI, Security and Release workflows.

## 0.3.33 — 2026-12-31

### Security
- Add pinned Dependency Review workflow for pull requests targeting `master`, using `actions/dependency-review-action` v5.0.1 pinned by commit SHA with `fail-on-severity: high`, deny-all top-level permissions, `contents: read` job permissions and an explicit timeout; workflow policy tests enforce the SHA, permissions, event and branch filters.
- Extend Release failure-path policy tests to require `package` to depend on `verify-version` and reject job-level `if` conditions, `continue-on-error` or `|| true` bypasses that could package when tag verification fails.

## 0.3.32 — 2026-12-31

### Security
- Add an early Release workflow `verify-version` job that runs `scripts/verify-release-tag.js` and blocks packaging unless the pushed `v*` tag matches `Cargo.toml`, `Cargo.lock` and a `CHANGELOG.md` section; workflow policy tests enforce the job, dependency and script checks.

## 0.3.31 — 2026-12-31

### Security
- Add static `Cargo.lock` integrity policy: lockfile version 4, exactly one root `mote` package matching `Cargo.toml`, every external package sourced exclusively from crates.io with a valid SHA-256 checksum, no duplicate package versions or git/path sources; enforced by workflow policy tests.
- Enable manual `workflow_dispatch` runs for the CI workflow.

## 0.3.30 — 2026-12-31

### Fixed
- Retry transient Windows job runner startup failures (`Win32_Process.Create returned 8`) with configurable bounded exponential backoff: `MOTE_JOBS_START_RETRIES` (default 3; `0` disables retries) and `MOTE_JOBS_START_BACKOFF_MS` (default 250 ms base, capped at 5000 ms; `0` disables delay). Added unit tests for policy parsing, exponential/capped backoff, retry success, retry exhaustion and non-transient failure handling.

## 0.3.29 — 2026-12-31

### Fixed
- Add `.gitattributes` enforcing LF line endings for all text files with explicit rules for shell, JavaScript/TypeScript, Rust, TOML, YAML, JSON, Markdown, PowerShell and lockfiles, preventing Windows CRLF conversion of shell scripts; repository policy tests verify the attribute rules and reject tracked text files containing CR bytes.

## 0.3.28 — 2026-12-31

### Security
- Extend cargo-deny from licenses/sources to full `cargo deny --locked check all` (advisories, bans, licenses, sources) in CI and Security; pin full policy in `deny.toml` (RustSec advisory DB URL, empty ignore list, deny duplicate versions/wildcards, explicit license/source allowlists) and enforce command/config in workflow policy tests.

## 0.3.27 — 2026-12-31

### Security
- Add pinned `rust-toolchain.toml` (`channel = "1.101.0"`, `profile = "minimal"`, `components = ["rustfmt", "clippy"]`) for reproducible local and CI toolchains; workflow policy tests enforce consistency between the toolchain file and all CI, Security and Release Rust pins.

## 0.3.26 — 2026-12-31

### Security
- Enforce `--locked` Cargo.lock usage on build/test/clippy/coverage/deny/packaging/SBOM-metadata commands in CI, Security, Release packaging and preflight; workflow policy tests reject unlocked lock-resolving Cargo invocations and verify scripts use locked commands.

## 0.3.25 — 2026-12-31

### Security
- Add Dependabot cooldown settings to both Cargo and GitHub Actions update entries (`default-days: 7`, `semver-major-days: 30`, `semver-minor-days: 7`, `semver-patch-days: 3`) to delay newly published dependency updates; workflow policy tests enforce the exact cooldown map for every Dependabot update.

## 0.3.24 — 2026-12-31

### Security
- Make workflow token permissions deny-by-default: top-level `permissions: {}` in CI, Security, Release and CodeQL workflows while every job retains explicit least-privilege scopes.
- Restrict workflow triggers to the allowlist `push`, `pull_request`, `schedule`, `workflow_dispatch`; workflow policy tests reject privileged/unsafe triggers such as `pull_request_target` or `workflow_run`.

### Fixed
- Make `tests/agent.rs` temporary directories unique per invocation with an atomic counter, preventing parallel Windows test runs from deleting each other's session data.

## 0.3.23 — 2026-12-31

### Security
- Add pinned gitleaks v8.30.1 secret scanning: checksum-verified `scripts/install-gitleaks.sh` installs the Linux x64 release binary, dedicated `secret-scan` jobs in CI and Security scan full git history with redaction, and workflow policy tests enforce the installer pin, command, full-history checkout and least-privilege permissions.

## 0.3.22 — 2026-12-31

### Security
- Add pinned zizmor v1.34.0 workflow-security static analysis: checksum-verified `scripts/install-zizmor.sh` installs the Linux release binary, the CI `lint` job audits `.github/workflows`, and workflow policy tests enforce the installer pin and command.
- Disable `package-manager-cache` on all `actions/setup-node` steps to prevent cache-poisoning findings in release workflows; policy tests require `package-manager-cache: false`.

## 0.3.21 — 2026-12-31

### Security
- Audit workflow token permissions: every job now declares exact least-privilege `permissions` scopes (workflow defaults remain `contents: read`; only release attestation/publish and CodeQL analysis jobs receive narrowly scoped write permissions), and every `actions/checkout` step sets `persist-credentials: false`. Workflow policy tests enforce the exact top-level/job permission map and reject checkouts that persist credentials or receive explicit tokens.

## 0.3.20 — 2026-12-31

### Security
- Pin Node.js 26.15.1 through SHA-pinned `actions/setup-node` v7.2.0 in every CI, Security and Release job that executes repository Node scripts; workflow policy tests reject missing/unpinned setup-node steps and jobs that invoke Node without it.

## 0.3.19 — 2026-12-31

### Security
- Pin the Rust toolchain to 1.101.0 across CI, Security and Release workflows, including `rustfmt` + `clippy` for tests and `llvm-tools-preview` for coverage; workflow policy tests enforce the toolchain version and exact component sets per job.

## 0.3.18 — 2026-12-31

### Security
- Pin every `taiki-e/install-action` tool version (`cargo-audit` 0.23.0, `cargo-deny` 0.22.3, `cargo-llvm-cov` 0.9.4, `shellcheck` 0.12.0) and explicitly require checksum verification with `fallback: none`; workflow policy tests reject unpinned tools, `checksum: false`, or fallback-enabled installs.

## 0.3.17 — 2026-12-31

### Security
- Extend the CI `lint` job with PSScriptAnalyzer v1.25.0 installed by checksum-verified `scripts/install-psscriptanalyzer.ps1`; `scripts/lint-powershell.ps1` analyzes all PowerShell scripts under `scripts/` and `tests/`, and workflow policy tests enforce the installer pin, checksum verification and lint command.

## 0.3.16 — 2026-12-31

### Security
- Add a pinned CI `lint` job installing `shellcheck` via `taiki-e/install-action` and `actionlint` v1.7.12 via checksum-verified `scripts/install-actionlint.sh`: actionlint validates all GitHub workflows and shellcheck validates `scripts/*.sh` and `tests/*.sh`; workflow policy tests enforce the job, installer pin and commands.

## 0.3.15 — 2026-12-31

### Added
- Reproducible-build verification via `scripts/verify-reproducible.js`: default mode performs two clean rebuilds in the same isolated target path, and `--target TARGET` compares the existing build with a clean same-path rebuild. Windows links use `/Brepro` via `.cargo/config.toml`; CI Ubuntu and all Release package jobs run the reproducibility check before artifacts are attested/uploaded.

### Security
- Add a CodeQL static-analysis workflow for JavaScript/TypeScript with pinned `github/codeql-action` v4 SHAs, explicit job permissions/timeout, weekly schedule and `workflow_dispatch`, plus workflow policy coverage.

## 0.3.14 — 2026-12-31

### Added
- Add `scripts/preflight.js` as a unified local pre-release check (metadata/version consistency, cargo fmt/clippy/test, generated protocol types, workflow policy, release build and binary `--version`). CI test jobs run it with `--skip-build`; `--list` plan and metadata checks are covered by `tests/preflight.js` and workflow policy tests.

## 0.3.13 — 2026-12-31

### Security
- Extract macOS signing/keychain handling into `scripts/sign-macos.sh` and add executable self-signed fixture tests in CI for Windows Authenticode and macOS codesign/keychain import. Tests verify successful signing, tampered-binary verification failure (`HashMismatch` / invalid signature) and wrong PFX password failure; production signing remains strict (`Valid` + timestamp).

## 0.3.12 — 2026-12-31

### Security
- `scripts/verify-release.js` now verifies `gh attestation verify` for `SHA256SUMS` and archive `.sha256` sidecars in addition to all four archives and the SBOM, and rejects unexpected unverified extra files in the release artifact directory; mock tests cover extra-file rejection and the expanded attestation set.

## 0.3.11 — 2026-12-31

### Security
- Add `scripts/verify-release.js` as a unified release verifier: validates `SHA256SUMS` and per-archive `.sha256` sidecars, SBOM structure, `gh attestation verify` for all four archives + SBOM, and extraction/smoke checks (including Linux `mote --version`). The Release publish job runs it before publishing; mock tests cover success, tampered checksums and attestation failure.

## 0.3.10 — 2026-12-31

### Security
- `scripts/install.js` adds optional `--sbom-dir DIR` / `MOTE_SBOM_DIR` to download `mote-v<version>-sbom.cdx.json`; with `--verify-attestation` or `MOTE_VERIFY_ATTESTATION=1` both the archive and SBOM are verified via `gh attestation verify` before extraction/installation, with mock tests for success and SBOM verification failure.

## 0.3.9 — 2026-12-31

### Security
- Release publish job generates a CycloneDX 1.5 JSON SBOM (`mote-v<version>-sbom.cdx.json`) from `cargo metadata`, includes it in `SHA256SUMS`, attests its build provenance, and publishes it as a GitHub Release asset. Policy tests verify the generator and workflow steps.

## 0.3.8 — 2026-12-31

### Security
- Add a scheduled weekly Security workflow (Monday 06:00 UTC plus `workflow_dispatch`) running `cargo audit`, `cargo deny check licenses sources`, and the workflow policy test with pinned actions, explicit permissions and job timeouts.
- macOS packaging now extracts the host-architecture `.tar.gz` archive in the package job and executes the packaged `mote --version`, requiring output `mote <version>` before artifact upload; cross-compiled macOS targets report skipped (validated by the publish smoke test).

## 0.3.7 — 2026-12-31

### Security
- Release publish job smoke-tests all four downloaded archives: validates archive layout/required files, executes the Linux binary `--version`, and checks Windows PE and macOS Mach-O headers. Windows packaging also extracts the zip and executes `mote.exe --version` before publishing.

## 0.3.6 — 2026-12-31

### Added
- `.github/dependabot.yml` enables weekly grouped updates for Cargo dependencies and GitHub Actions, validated by the workflow policy test.

### Changed
- HTTP provider migrated to ureq 3 (`http_status_as_error(false)` + explicit status/body handling, per-read/write timeouts and preserved retry classification).
- GitHub Actions `checkout`, `upload-artifact` and `download-artifact` updated to pinned v7.0.1 / v7.0.2 / v8.0.2 SHAs via Dependabot.

## 0.3.5 — 2026-12-31

### Security
- Optional Windows Authenticode (`scripts/sign-windows.ps1`) and macOS codesign/notarization hooks in the packaging scripts, gated on repository secrets; unsigned packaging remains the default and reported as skipped.

## 0.3.4 — 2026-12-31

### Security
- CI adds `cargo audit` and `cargo deny check licenses sources` supply-chain jobs using pinned actions; `deny.toml` defines the crate license/source allowlist and README documents local usage.
- CI and Release workflows declare explicit minimal top-level permissions and per-job timeouts; `tests/workflow-pins.js` enforces action SHA pinning, explicit permissions and bounded job timeouts.

## 0.3.3 — 2026-12-31

### Security
- Pin every external GitHub Action in `.github/workflows/ci.yml` and `release.yml` to an immutable commit SHA, enforced by the `tests/workflow-pins.js` policy test.

## 0.3.2 — 2026-12-31

### Added
- MCP pool lazily reaps idle server sessions on the next MCP operation (`MOTE_MCP_IDLE_MS`, default `300000`; `0` disables), never evicting sessions with in-flight calls.

### Security
- Release publish job emits a combined `SHA256SUMS` asset covering all platform archives and attests it alongside per-archive attestations.
- Release installer `--verify-attestation` / `MOTE_VERIFY_ATTESTATION=1` verifies downloaded archives with `gh attestation verify` (repo + release workflow signer) before extraction.

## 0.3.1 — 2026-12-31

### Security
- Release workflow now generates GitHub build provenance attestations (`actions/attest-build-provenance@v4`) for all platform archives and checksums; verify downloaded assets with `gh attestation verify <file> -R Yoimiya-Naganohara/mote`.

## 0.3.0 — 2026-12-31

### Added
- Configurable long-running resource limits: `MOTE_SESSION_CACHE_LIMIT`, `MOTE_WORKER_LIMIT`, `MOTE_MCP_TIMEOUT_MS`.
- Dependency-free Node SDK example (`examples/serve-client.js` + `.d.ts`) over the JSONL serve protocol; TypeScript protocol declarations generated from `docs/serve-protocol.schema.json` (`scripts/generate-protocol-types.js`, `--check` gate).
- Release packaging scripts (`scripts/package.sh` / `package.ps1`, `MOTE_TARGET` cross-target override) and tag-triggered release workflow publishing verified archives as GitHub Release assets for Linux x64, Windows x64 and macOS arm64/x64; cross-platform release installer (`scripts/install.js`) with automatic SHA-256 verification, latest/tag selection and atomic binary install; CI benchmark `--check` gate and line coverage threshold.
- Versioned extension package example (`examples/packages/hello/`) and local installer (`scripts/install-extension.js`: install/list/remove with upgrade/path-safety checks).
- External sub-agent example (`examples/subagent/`): delegates a task to a child `mote run` session with timeout, cwd and recursion-depth limits, no core changes.
- Anthropic Messages API provider adapter example (`examples/provider-anthropic.js`): external provider process translating messages/tools/tool results and streaming NDJSON events, covered by a mock-server end-to-end test.
- Opt-in `progress_stderr: true` on one-shot tool manifests streams stderr lines as tool progress events.
- `job` tool `follow` operation streams new log lines as tool progress while waiting for a background job.
- MCP servers now receive the same sanitized environment as tools/hooks (`env` + allowed non-secret inherited vars, optional `inherit_env` allowlist).
- On Unix, job runner metadata/records/logs are written `0600` and job directories `0700`.
- HTTP bridge example supports port `0` (ephemeral port) and prints the actual bound URL; integration test avoids port preallocation races.
- HTTP bridge hardening: timing-safe bearer token comparison, `MOTE_BRIDGE_TOKEN_FILE`, configurable `MOTE_BRIDGE_HOST` / `MOTE_BRIDGE_MAX_BODY_BYTES` (413 on overflow), `no-store`/`nosniff` response headers, and a non-loopback warning when running without a token.

## 0.2.0 — 2026-12-31

### Added
- `serve` protocol v1 metadata via `hello`/`ping`, machine-readable schema (`docs/serve-protocol.schema.json`).
- Multi-session concurrency in `serve`: different sessions run in parallel, same-session turns run in FIFO order.
- Cooperative turn cancellation (`cancel` request by `target` / `session`) across providers, process tools, persistent workers, MCP calls and `job wait`; cancelled tool transcripts remain valid.
- Tool progress events (`AgentEvent::ToolProgress`, serve `tool_progress`): persistent worker NDJSON `{"progress": ...}` lines and MCP `notifications/progress`.
- Session management: titles, `rename` (title and/or session id), `delete`, `export`, and `list_sessions.details` with `updated_at`/`message_count`.
- Local HTTP/SSE bridge example (`examples/http-bridge.js`): `/health`, `/tools`, `/sessions`, `/inspect`, `/send`, `/cancel`, session rename/delete/export; optional bearer token, SSE heartbeat, disconnect cancellation.
- Persistent worker pool capped at 64 with LRU idle eviction and configurable idle reaping (`MOTE_WORKER_IDLE_MS`).
- Bounded session cache and bounded process output drain after child exit.
- Local benchmark script (`scripts/bench.js`), CI workflow (Ubuntu + Windows) and coverage job.
- Project renamed to `mote` (crate/binary, `MOTE_*` env vars, `~/.mote`), with compatibility fallbacks for `TINY_AGENT_*` and `~/.tiny-agent`.

### Fixed
- Job runner startup race that could spawn duplicate detached runners.
- MCP tool/JSON-RPC errors no longer trigger reconnect/replay.
- HTTP/process provider timeouts can be disabled with `0`.
- `serve` `list_sessions` errors return JSON errors instead of exiting the process.
- Flaky descendant-held pipe timing tests replaced with deterministic platform checks.

### Changed
- `run_process` waits at most one second for pipe EOF after the main child exits.
- `serve` handles different sessions concurrently and isolates turn panics per session.

## 0.1.0

- Initial core: Rust single binary, JSONL sessions, OpenAI-compatible HTTP and external process providers, manifest tools, persistent workers, hooks, artifacts, MCP pool, detached background jobs, CLI and JSONL `serve` protocol.
