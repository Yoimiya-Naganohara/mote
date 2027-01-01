# mote-chat-rune

A standalone Rune desktop and Android client for `mote`, built around
`examples/http-bridge.js` and the local `mote serve` protocol. The UI is a
separate workspace so the `mote` Rust core and single-binary release stay free
of GUI dependencies.

## Run on Windows

Build the release binary and start the local bridge from the repository root:

```powershell
cargo build --release --locked
node examples/http-bridge.js
```

In another terminal:

```powershell
cargo run --manifest-path examples/mote-chat-rune/Cargo.toml
```

The bridge defaults to `http://127.0.0.1:8787`. Override it with
`MOTE_BRIDGE_URL`; if the bridge was started with `MOTE_BRIDGE_TOKEN` or
`MOTE_BRIDGE_TOKEN_FILE`, set the same `MOTE_BRIDGE_TOKEN` in the app
environment.

The window lists `mote` sessions, loads transcript history, streams replies and
tool activity, and can cancel the active turn.

## Run on Android (localhost over adb reverse)

Keep `mote` and the bridge running on the PC, then expose the bridge's loopback
port to a USB-connected device or emulator:

```sh
adb reverse tcp:8787 tcp:8787
```

Prerequisites:

- `ANDROID_HOME` with a platform and build-tools (`aapt2`, `d8`, `zipalign`,
  `apksigner`)
- Android NDK (`ANDROID_NDK_LATEST_HOME` or `$ANDROID_HOME/ndk/*`)
- `kotlinc` and `keytool` on `PATH`
- `rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android`

Build a debug APK without Gradle:

```sh
rune android build --abi arm64-v8a
# or: rune android build --abi x86_64
```

Install and launch it on the connected device/emulator; the app connects to
`http://127.0.0.1:8787`. Cleartext traffic is enabled for this localhost
development path; use a token/TLS bridge before exposing it beyond loopback.

## Verify

```sh
cargo test --locked --manifest-path examples/mote-chat-rune/Cargo.toml -p app
```

The offline `bridge` tests use a local mock HTTP/SSE server and do not require a
running `mote` process.

## Automated end-to-end smoke

Build both executables, then run the repeatable smoke script:

```sh
cargo build --locked
cargo build --locked --manifest-path examples/mote-chat-rune/Cargo.toml
node examples/mote-chat-rune/scripts/e2e-smoke.js \
  --mote-bin target/debug/mote.exe \
  --app-bin examples/mote-chat-rune/target/debug/mote-chat-rune.exe
```

The script creates an isolated temporary `MOTE_HOME` and deterministic provider,
starts `examples/http-bridge.js` on an ephemeral localhost port with a random
bearer token, drives `mote-chat-rune` headlessly with
`--script --realtime --tree`, and asserts:

- send/streaming: user `hello e2e` and assistant `echo: hello e2e` appear, the title/status pill settles on the conversation title (`hello e2e`) or `Ready` and is no longer `Generating…`
- history/cancel: the previous reply reloads via `/sessions/export`, `slow cancel` starts, the second send tap stops it, partial `chunk0...` reply is retained and status is `Cancelled`
- multi-session: a `slow background` turn keeps running while New chat starts another session, `hello parallel` completes `echo: hello parallel` in the active chat, and the first session remains visible in the sidebar
- settings session: tapping the sidebar Settings entry opens the settings page without removing the sidebar, tapping the API nav item renders the API type/Base URL/API key/Model fields, and the chat composer is replaced
- image attachment/history: tapping Attach, answering the native file dialog with a >256 KiB PNG, sending a caption, verifying the provider receives the OpenAI image block, then reloading the session and rendering the offloaded artifact image through the bridge endpoint

It prints `RUNE_E2E_SMOKE_OK` and cleans up processes/temp files. The manual
`Rune Smoke` workflow (`.github/workflows/rune-smoke.yml`, `workflow_dispatch`)
runs the same build, helper tests and smoke on `windows-latest`.

The Windows UI can also be driven manually with
`mote-chat-rune.exe --script script.json --realtime --duration 4 --tree tree.json`.
The script focuses `draft`, types text, and taps `send` (which becomes the stop
button while a turn is running).

The client ports the abus Rune chat visual shell: a frameless translucent
acrylic desktop window using Rune's `Titlebar` band (native OS
minimize/maximize/close controls, resize edges, Aero Snap and a drag region;
Windows acrylic backdrop with an opaque fallback when unavailable) with a
floating title pill, Chats toggle and refresh
button, a floating sidebar with conversation search and New chat, accent-filled
user bubbles and translucent assistant/error bubbles with asymmetric corners,
an expandable Activity card for tool events, and a rounded composer that floats
over the transcript. Attach images through the image button (native picker),
drag/drop or clipboard paste; pending images show bounded thumbnails with
remove buttons, are kept per-session alongside drafts, can be sent without text,
and render in user bubbles. History reloads stored `content_parts`; offloaded
artifact images are fetched from `GET /artifacts/media/<file>` on the bridge. Multiple sessions keep independent transcripts, drafts,
activity and in-flight streams: switching chats or starting a new one while a
turn is running moves the background turn to the sidebar (`Generating…`) and
returns to it when reselected. Sidebar rows support double-click/icon rename and
two-click delete confirmation, and a full-width Settings entry in the sidebar footer. Settings opens as a session in the main column and covers the window titlebar (the sidebar stays visible and highlights Settings): it follows the HTML design exactly with a centered 1056pt shell, 256pt rail, 728pt page column, Back to chat, subtle transparent rail search, 28pt nav rows, select-style Theme/API-type dropdowns, 22pt accent swatches, 30×18 switches, 28pt inputs, 20pt card rows and a stacked single-column layout below 800pt width. Pages are Appearance, Chat, API, Connection and About; changes persist theme (System/Light/Dark), accent (Blue/Graphite/Green/Pink), Enter-sends, Follow-latest, API type (OpenAI-compatible/OpenAI/Anthropic), Base URL, API key and Model in `chat-rune.json` under `MOTE_HOME` or `~/.mote`; selecting a chat, New chat or Back to chat returns to the conversation. The shell also matches the design: 272pt sidebar, left-aligned 30pt title pill next to the Chats toggle, only the Settings titlebar button (no refresh/Copy chat), assistant replies as plain OpenCode-style Markdown without a bubble, and a compact activity timeline with summary grammar, 2pt nested rail, 28pt tool rows and a single-line `Ran … · Read …` summary. Hovered messages expose Copy/Copied (via Rune
`Tx::copy` with a timed confirmation), error messages offer Dismiss/Retry, and
the last reply offers Regenerate. New chat starts a fresh session, unsent drafts
are kept per session while switching, and session lists refresh quietly after
turns without overriding status (for example `Cancelled`).

Android packaging was verified with `rune android build --abi arm64-v8a` using
Android SDK/NDK, JDK, and a Kotlin compiler at `KOTLIN_HOME` (or `kotlinc` on
`PATH`); the resulting debug APK is v2/v3 signed and contains
`lib/arm64-v8a/libmote_chat_rune.so`.

### Automated Android APK check

```sh
node examples/mote-chat-rune/scripts/android-apk-check.js
# optional existing rune CLI:
node examples/mote-chat-rune/scripts/android-apk-check.js --rune-bin target/debug/rune.exe
```

The check downloads seven pinned Kotlin 2.5.0 compiler jars from Maven Central
and verifies each SHA-256 before creating a private `KOTLIN_HOME`; installs the
pinned Rune CLI (`cargo install --debug --locked --git ... --rev ... rune-cli`)
unless `--rune-bin`/`RUNE_BIN` is provided; ensures the
`aarch64-linux-android` Rust target; builds `app-arm64-v8a.apk`; then asserts
with `jar tf`, `aapt2 dump badging` and `apksigner.jar` that the APK contains
`AndroidManifest.xml`, `classes.dex`, `lib/arm64-v8a/libmote_chat_rune.so`,
package `com.yoimiya.mote`, launchable activity `dev.rune.RuneActivity`,
`INTERNET` permission, `arm64-v8a` ABI and verified v2/v3 signatures. It prints
`ANDROID_APK_CHECK_OK`. The manual `Android APK` workflow
(`.github/workflows/android-apk.yml`, `workflow_dispatch`) runs the same check
on `windows-latest`. Repository consistency and version-drift audits verify the
Kotlin 2.5.0 pin, the seven Maven jar SHA-256 hashes and README references, and
compare the Kotlin version against Maven Central's highest stable release.

## Rune pin

Rune is pre-release and has no standalone crates.io release for this framework,
so the workspace pins one upstream `dev` revision (`rune`, `rune-kit`, and
`rune-theme-opencode` together). `.rune-pin.json` records the same commit for
`rune check --pins-only`.
