# Contributing to Freefall

Thanks for helping. Freefall is MIT-licensed; copyright is held by **Freefall contributors**.

## Project layout

| Path | Role |
|------|------|
| `crates/core` | Agent loop, LLM streaming, parser, safety, config API |
| `crates/desktop` | OS integration: a11y, screenshots, input |
| `crates/voice` | Local Whisper capture and OS text-to-speech |
| `app/` | Tauri v2 UI (pill, overlay, settings) |

`crates/core/src/types.rs` is the **frozen contract** between crates and the app. Do not change it without team agreement—report issues instead.

## Setup

1. Rust toolchain (see `rust-toolchain.toml` if present) and Node.js for `app/`.
2. Platform libraries for desktop crates (X11/Wayland on Linux, etc.)—see [docs/platforms.md](docs/platforms.md).
3. `cargo test --workspace` from the repo root.
4. `cd app && npm install && npm run build && npm run typecheck`.

CI runs `cargo test --workspace` and `tauri build` on macOS, Windows, and Ubuntu 22.04.

## Code expectations

- No stubs, fake results, or committed secrets.
- Prefer small, focused changes; match existing style.
- Comments only for non-obvious behavior.
- **Do not** run integration tests that move the real mouse, type, or open apps on a developer machine unless you explicitly opt in—core loop tests use mocks.

## Pull requests

1. Describe what changed and why.
2. Note platform(s) tested.
3. Link related issues if any.
4. Keep API keys and personal paths out of logs and screenshots.

## Releases

Tagged `v*` pushes trigger draft GitHub releases with platform bundles via `release.yml`. Signing/notarization policy may evolve; unsigned artifacts are documented in the README.

## Questions

Open a GitHub issue for bugs, design discussion, or documentation fixes.