<div align="center">
  <img src="assets/logo.png" alt="RustMix logo" width="160" />

  <h1>RustMix</h1>

  <p><strong>Every app. Its own channel.</strong></p>

  <p>
    <a href="https://github.com/Nynele/RustMix/actions/workflows/ci.yml">
      <img src="https://github.com/Nynele/RustMix/actions/workflows/ci.yml/badge.svg?branch=development" alt="CI" />
    </a>
    <a href="LICENSE">
      <img src="https://img.shields.io/badge/license-PolyForm%20Noncommercial%201.0.0-orange.svg" alt="License: PolyForm Noncommercial 1.0.0" />
    </a>
    <img src="https://img.shields.io/badge/Rust-stable%20(2024%20edition)-b7410e.svg" alt="Rust stable" />
    <img src="https://img.shields.io/badge/platform-Windows%2011-0078D6.svg" alt="Windows 11" />
  </p>
</div>

RustMix is a lightweight, native Windows audio mixer written in Rust—built to give every app its own channel without the bloat of heavy web-based suites.

> **Current status:** Early foundation stage. This branch (`development`) is actively receiving the initial architecture decision document, Cargo workspace scaffold, and Phase 1 modules. Capabilities listed below distinguish clearly between what is planned for **Phase 1 (no custom driver)** and what requires **Phase 2 (a signed virtual audio driver)**.

## Planned Features & Scope

### Phase 1 — Driverless (WASAPI / Core Audio)

No kernel driver installation required; works with standard Windows audio primitives (plus an isolated undocumented adapter for per-app endpoint selection):

- Per-app audio session discovery and live monitoring (volume, mute, peak levels)
- Logical channel grouping (Game, Chat, Media, Aux, Mic) with per-channel volume and mute applied to member sessions
- ChatMix balance control between Game and Chat groups
- Profiles and presets persisted to disk
- Microphone capture and DSP processing on streams RustMix captures directly
- Best-effort per-app output endpoint routing via an isolated `IAudioPolicyConfigFactory` adapter (with graceful fallback when unsupported)

### Phase 2 — Virtual Audio Devices (Signed Driver Milestone)

Capabilities that Windows 11 cannot expose without a **signed virtual audio driver** (or an audited, signed third-party virtual device):

- System-wide virtual playback endpoints (`RustMix Game`, `RustMix Chat`, `RustMix Media`, `RustMix Aux`)
- Inserted per-channel EQ and DSP in the output path (virtual endpoint → user-mode DSP → physical output)
- System-wide virtual microphone / mixed stream capture endpoint

See `docs/architecture.md` (RMX-1) for full trade-offs, latency budgets, and signing considerations.

## Screenshots

_Screenshots will be added once the native mixer UI lands on `development`._

## Build from Source

### Prerequisites

- Windows 10/11 (x64)
- Rust stable toolchain (`x86_64-pc-windows-msvc`) — install via [rustup.rs](https://rustup.rs/)

### Clone & Build

Once the workspace scaffold (RMX-2) is merged into `development`:

```powershell
git clone https://github.com/Nynele/RustMix.git
cd RustMix
git checkout development

cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace
```

> Binary installers and prerelease builds will be published under [GitHub Releases](https://github.com/Nynele/RustMix/releases) when the first beta tag is cut.

## Branch Model

| Branch | Purpose | Tags |
| --- | --- | --- |
| `development` | Active integration & bleeding-edge changes | — |
| `beta` | Release candidates & prerelease testing | `vX.Y.Z-beta.N` |
| `main` | Stable, verified releases | `vX.Y.Z` |

All pull requests target `development` by default and are promoted `development` → `beta` → `main`. Nothing merges without review and green CI.

## Roadmap

- [x] **RMX-1:** Architecture spike & Windows 11 feasibility document (`docs/architecture.md`, PR #2)
- [x] **RMX-2:** Cargo workspace scaffold & Windows CI (PR #6)
- [ ] **Phase 1 Core:** WASAPI session enumeration, channel routing, volume/mute propagation, ChatMix, profile persistence, native mixer UI, microphone capture/DSP
- [ ] **Phase 1 Polish:** Packaging, tray integration, global hotkeys, first `beta` prerelease
- [ ] **Phase 2 Milestone:** Signed virtual audio driver, inserted per-channel EQ/DSP, virtual microphone

## Contributing

Contributions are welcome! Please read [CONTRIBUTING.md](CONTRIBUTING.md) for our branch model, naming conventions (`nynele/rmx-<issue>-<slug>`), commit style, PR checklist, and release process.

Please note that this project follows the [Contributor Covenant Code of Conduct](CODE_OF_CONDUCT.md). Security vulnerabilities should be reported following [SECURITY.md](SECURITY.md).

## License

RustMix is licensed under the [PolyForm Noncommercial License 1.0.0](LICENSE).
