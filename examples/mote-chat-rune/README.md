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
cargo test --manifest-path examples/mote-chat-rune/Cargo.toml -p app
```

The offline `bridge` tests use a local mock HTTP/SSE server and do not require a
running `mote` process.

The Windows UI can also be driven headlessly against a real local bridge:
`mote-chat-rune.exe --script script.json --realtime --duration 4 --tree tree.json`.
The script focuses `draft`, types text, and taps `send` (which becomes the stop
button while a turn is running). With a deterministic provider, the tree
asserts the streamed reply, loaded history, and cancelled partial reply
(`status` shows `Cancelled`).

Android packaging was verified with `rune android build --abi arm64-v8a` using
Android SDK/NDK, JDK, and a Kotlin compiler at `KOTLIN_HOME` (or `kotlinc` on
`PATH`); the resulting debug APK is v2/v3 signed and contains
`lib/arm64-v8a/libmote_chat_rune.so`.

## Rune pin

Rune is pre-release and has no standalone crates.io release for this framework,
so the workspace pins one upstream `dev` revision (`rune`, `rune-kit`, and
`rune-theme-opencode` together). `.rune-pin.json` records the same commit for
`rune check --pins-only`.
