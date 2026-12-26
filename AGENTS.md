# Repository Guidelines

## Project Structure

Sonvirel is a Windows microphone processor. The CLI (`src/main.rs`) and Tauri desktop app (`gui/src-tauri/src/`) share the Rust engine exposed by `src/lib.rs`. Keep audio behavior in the shared engine so both interfaces produce the same output.

- `src/audio/` handles WASAPI and the KS connection to SonvirelMic. Keep the packet layout aligned with `driver/fifo.h`.
- `src/dsp/` contains signal processors. `src/pipeline.rs` coordinates live processing, and `src/resample.rs` converts sample rates.
- `gui/src/` contains the React frontend. Keep `api.ts` and `types.ts` aligned with Tauri commands and payloads.
- `gui/src-tauri/icons/` holds application icons. The README screenshot lives in `docs/`.

## Build and Development

Use Windows 10 or 11 x64 with Rust 1.85+ (MSVC). The GUI requires Node.js 20+ and WebView2. Use a signed SonvirelMic package for native routing tests.

Run these commands from the repository root in PowerShell.

- `.\driver\build.ps1` runs FIFO tests and builds an unsigned x64 package with MSVC and the WDK.
- `cargo run -- devices` lists audio endpoints.
- `cargo build --release` builds the CLI at `target/release/sonvirel.exe`.
- `.\build-gui.ps1` builds the desktop app and replaces the root `Sonvirel.exe`.

From `gui/`, run `npm ci` to install locked dependencies. Use `npm run tauri dev` to launch the desktop app or `npm run build` to type-check and bundle the frontend.

## Coding Style

Use four spaces in Rust, `snake_case` for functions and modules, and `PascalCase` for types. Check formatting with `cargo fmt --check` in each modified crate. In TypeScript, use two spaces, double quotes, `camelCase` functions, and `PascalCase` components.

## Testing

Run `cargo test` from the root. Place Rust `#[test]` cases alongside the implementation and name them after observable behavior, such as `raw_is_transparent`. No coverage threshold is configured.

For routing changes, follow `driver/README.md` and check the legacy WASAPI route through CABLE Input using `probe` on CABLE Output. Check mute, pause, and underrun counts. Keep recordings and generated binaries out of Git.

## Commits and Pull Requests

Use short imperative subjects such as `Preserve silence after microphone disconnect`. Target `main`, explain the behavior change, link relevant issues, and list checks performed. Include screenshots for visible GUI changes and device details for hardware tests.
