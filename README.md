# RustMix

**Every app. Its own channel.**

A lightweight, native Windows audio mixer written in Rust. Route every app to its own channel — Game, Chat, Media, Aux, and Mic — with per-channel volume, mute, presets, and ChatMix, without the bloat.

> See [docs/architecture.md](docs/architecture.md) for the honest breakdown of what works on Windows 11 without a custom driver (Phase 1: WASAPI session control) vs what requires a signed virtual audio driver (Phase 2: virtual endpoints, per-channel EQ, and virtual microphone).

## Workspace Layout

```text
Cargo.toml                  # workspace definition and shared lints
crates/
  rustmix-core/             # pure domain model: channels, profiles, routing rules, ChatMix math
  rustmix-audio/            # Windows audio adapter: WASAPI sessions/devices behind safe traits
  rustmix-dsp/              # DSP building blocks: gain, EQ, mixing graph (no Windows COM)
apps/
  rustmix/                  # main desktop binary
docs/
  architecture.md           # RMX-1 architecture spike & decision document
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
