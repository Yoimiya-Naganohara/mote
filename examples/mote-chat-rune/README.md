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

It prints `RUNE_E2E_SMOKE_OK` and cleans up processes/temp files. The manual
`Rune Smoke` workflow (`.github/workflows/rune-smoke.yml`, `workflow_dispatch`)
runs the same build, helper tests and smoke on `windows-latest`.

The Windows UI can also be driven manually with
`mote-chat-rune.exe --script script.json --realtime --duration 4 --tree tree.json`.
The script focuses `draft`, types text, and taps `send` (which becomes the stop
button while a turn is running).

The client ports the abus Rune chat visual shell: a frameless translucent
acrylic desktop window (Windows acrylic backdrop; opaque fallback when the
backdrop is unavailable) with a floating title pill, Chats toggle and refresh
button, a floating sidebar with conversation search and New chat, accent-filled
user bubbles and translucent assistant/error bubbles with asymmetric corners,
an expandable Activity card for tool events, and a rounded composer that floats
over the transcript. Hovered messages expose Copy/Copied (via Rune `Tx::copy`
with a timed confirmation), error messages offer Dismiss/Retry, and the last
reply offers Regenerate. New chat starts a fresh session, unsent drafts are kept
per session while switching, and session lists refresh quietly after turns
without overriding status (for example `Cancelled`).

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
