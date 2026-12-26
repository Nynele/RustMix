# RustMix

**Every app. Its own channel.**

A lightweight, native Windows audio mixer written in Rust. This repository is currently at the workspace scaffold stage: it provides core domain types, a stub audio backend trait, a sample-gain primitive, and Windows CI.

- **Planned for Phase 1 (no custom driver):** per-app volume/mute control grouped into logical channels (Game, Chat, Media, Aux, Mic), ChatMix, and profiles using WASAPI session APIs.
- **Planned for Phase 2 (signed virtual audio driver):** virtual channel endpoints, per-channel output-path EQ, and a virtual microphone.

> See `docs/architecture.md` (added in **RMX-1**, PR #2) for the breakdown of what works on Windows 11 without a custom driver vs what requires a signed virtual audio driver.

## Workspace Layout

```text
Cargo.toml                  # workspace definition and shared lints
crates/
  rustmix-core/             # pure domain model: channels, profiles, routing rules, ChatMix math
  rustmix-audio/            # Windows audio adapter boundary: AudioBackend trait + stub backend
  rustmix-dsp/              # DSP primitives: currently apply_gain (EQ/mixing graph planned)
apps/
  rustmix/                  # main desktop binary scaffold
```

### Boundaries

- `rustmix-core` has no Windows COM dependencies and is unit-testable on any OS.
- `rustmix-audio` isolates all Win32/COM/WASAPI interop behind safe traits (`AudioBackend`).
- `rustmix-dsp` operates purely on sample slices so DSP code is deterministic and hardware-independent.

## Development

Prerequisites: Rust stable toolchain (`x86_64-pc-windows-msvc` on Windows).

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace
```

## Contributing Conventions

- One Linear issue (`RMX-*`) = one branch = one pull request.
- Branch naming includes the issue identifier, e.g. `nynele/rmx-3-sesiones-wasapi`.
- Nothing merges to `main` without review/approval.
- Keep CI green (`fmt`, `clippy -D warnings`, tests, Windows build).

## License

Licensed under the [PolyForm Noncommercial License 1.0.0](LICENSE).
