# AGENTS.md

## Commands

- `rune dev` — desktop hot reload / watch-and-restart
- `rune bundle` — desktop release bundle
- `rune check` — verify pins and `cargo check`
- `rune check --pins-only` — offline pin check (uses `.rune-pin.json` when present)
- `cargo test --manifest-path examples/mote-chat-rune/Cargo.toml -p app` — headless UI and offline bridge tests
- `rune android build --abi arm64-v8a` — build APK (no adb)

## Layout

- `src/main.rs` — thin native desktop binary (`mote-chat-rune` package)
- `crates/app/src/bridge.rs` — HTTP/SSE bridge client and offline tests
- `crates/app/src/lib.rs` — UI state, bridge threads, event handling, app specs
- `crates/app/src/view.rs` — hot-patchable Rune view
- `mobile/android` — AndroidManifest.xml + adaptive icon `res/`
- `rune.toml` `[android]` — packager paths for `rune android build`

## Conventions

- Keep `rune`, `rune-kit`, and `rune-theme-opencode` on one URL + rev.
- `ureq` is built with `default-features = false`: the GUI only talks to the loopback HTTP bridge, so no TLS stack is linked.
- Prefer `rune_theme_opencode::kit` semantic colors over raw hex.
- Pad with `Cx::safe_area()` and `Cx::keyboard_inset()`.
- Keep network and protocol work in `bridge.rs` with offline tests.

## Gotchas

- Do not vendor Rune Kotlin sources; `rune android` loads them from the workspace Rune pin via `cargo metadata`.
- Android reaches the PC bridge through `adb reverse tcp:8787 tcp:8787`; `localhost` on a phone is the phone itself.
- Prefer shared `CARGO_TARGET_DIR`; avoid `[build] target-dir` in `.cargo/config.toml`.
