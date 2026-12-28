# AGENTS.md — RustMix

Rules for AI agents (and humans) working on RustMix. Read this file,
`README.md`, and `CONTRIBUTING.md` before making changes.

## Project

- RustMix is a lightweight, native Windows audio mixer written in Rust.
  It routes apps across Game, Chat, Media, Mic, and Aux channels with
  volume, mute, presets, and ChatMix, without the bloat.
  - **Phase 1 (WASAPI session mixer, no virtual driver):** volume,
    mute, and endpoint routing only; no per-channel EQ in normal
    shared-mode output (`ISimpleAudioVolume`; see `docs/architecture.md`).
  - **Phase 2 (`usbip-win2` virtual-audio bridge):** live per-channel
    EQ/DSP runs in `apps/rustmix/src/virtual_bridge.rs` on playback
    virtual channels (`Game`, `Chat`, `Media`, `Aux`). Never claim
    output EQ applies outside the virtual-bridge path.
- Keep it lightweight and native. Prefer fixing root causes over
  workarounds, and keep changes small, focused, and verifiable.
- Be honest about scope and limitations in issues, PRs, and release
  notes. Never claim a fix or feature works without evidence (tests,
  a running build, or a clear manual verification note).

## Tech stack: WinUI 3, pure Rust

- The packaged WinUI 3 frontend is `apps/rustmix-winui`, written in
  **pure Rust** using `windows-reactor` (not a direct `windows` crate
  dependency). No C#, no XAML app layer, no Electron, no web UI.
  The workspace also contains the legacy `egui`/`eframe` frontend at
  `apps/rustmix`; direct `windows` crate bindings live in low-level
  crates such as `crates/rustmix-audio`.
- Do not introduce another UI framework or a non-Rust application
  layer without explicit approval from Nynele.
- Audio code must respect the existing WASAPI/virtual-bridge
  architecture; do not bypass device exclusions or routing rules.

## Public identity

- Publicly, the maintainer is **Nynele** and the assistant account is
  **Nugget** (`Nugget-Muse`).
- **Never** use the maintainer's full/personal name in any public
  issue, PR, commit, comment, release note, or account profile.
  Only Nynele/Nugget.

## Issue tracking: Linear + GitHub, linked

- Every piece of work is tracked in **both Linear and GitHub**,
  and the two issues are **linked to each other** (cross-reference
  the Linear issue and the GitHub issue in both places).
- Keep both sides in sync: when one changes, update the other. If an
  update is interrupted and the two trackers diverge, reconcile both
  sides (or record the mismatch and block closeout until they match)
  before proceeding or closing the work.
- **Security exception:** never create public GitHub issues or
  cross-linked Linear issues for security vulnerabilities. Keep
  vulnerability reports strictly in GitHub Private Vulnerability
  Reporting per `SECURITY.md`.
- Every issue must have:
  - **Labels** (type/area, e.g. bug, enhancement, ui, audio, docs),
  - a **status** (e.g. triage, in progress, in review, done),
  - an **estimate** (size/effort) before work starts.
- PRs reference their linked GitHub issue (and Linear issue where
  applicable) and follow the PR template: summary, linked issue,
  scope & honest limitations, and the checklist.

## Branch workflow

- Flow: feature/fix branches → `development` → `beta` → `main`.
  PRs target `development` unless explicitly told otherwise.
- **`main` is stable: nothing goes to `main` without Nynele's
  explicit OK.** No direct commits, merges, or promotions to `main`
  on an agent's own initiative.
- CodeRabbit auto-reviews PRs targeting `development`/`beta`
  (see `.coderabbit.yaml`); address or explicitly answer its
  findings before merge.

## Development mode

- When running the app in development mode for testing or review,
  **leave the app open** when you finish, so Nynele can inspect
  the result. Do not close/kill the dev app unless asked—**except**
  when testing a later build: because `apps/rustmix-winui` enforces
  a single-instance guard (`apps/rustmix-winui/src/main.rs:10925-10940`,
  `11023-11031`) that signals the existing process and exits the new
  one, you have **standing permission** to stop the previous dev
  instance without asking, launch the new build, and leave the new
  instance open for inspection.
- Before opening a PR, run the relevant checks and report results
  honestly (e.g. `cargo fmt`, `cargo clippy`, `cargo test`), or
  state clearly why a check is N/A.

## EQ and UI design

- The EQ (equalizer) UI must follow the app's existing design
  language: native WinUI 3 / Fluent look, consistent spacing,
  typography, accent color, and control styling with the rest of
  RustMix. No one-off visual styles.
- UI changes need screenshots in the PR.
- Keep interactions smooth and native-feeling (e.g. the sliding
  hover pill in dropdowns); avoid jank, layout shifts, and
  non-standard controls.

## License

- RustMix is licensed under **GPL-3.0-only** (GNU General Public
  License v3.0 only; see `LICENSE`). It is OSI-approved open source:
  anyone may use, modify, and redistribute or sell it under
  GPL-3.0-only without close-sourcing it.
- Respect the license in all contributions and documentation:
  keep license notices intact, and do not relicense or add code
  whose license is incompatible with GPL-3.0-only. Do not alter
  third-party licenses (such as `usbip-win2`'s BSD 2-Clause
  license); third-party components are listed in
  `THIRD_PARTY_NOTICES.md`.
