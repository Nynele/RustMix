# Contributing to RustMix

Thank you for your interest in contributing to **RustMix**! Please follow the guidelines below so reviews stay fast, builds stay green, and our scope stays honest.

## Branch Model & Promotion Flow

RustMix uses a three-branch promotion model:

```text
feature/fix branch  ──►  development  ──►  beta  ──►  main
```

| Branch | Purpose | Version Tags |
| --- | --- | --- |
| `development` | Active integration and bleeding-edge development | — |
| `beta` | Stabilization and prerelease testing | `vX.Y.Z-beta.N` |
| `main` | Stable releases only | `vX.Y.Z` |

- Always branch from **`development`** and open your PR against **`development`**.
- Changes are promoted `development` → `beta` → `main` via dedicated promotion PRs.
- Nothing merges directly into `development`, `beta`, or `main` without review approval and passing CI.

## Issue & Branch Naming

- **One issue = one branch = one PR.** Keep changes focused and reviewable.
- Name branches with the Linear issue identifier:
  ```text
  nynele/rmx-<issue>-<short-slug>
  ```
  Examples:
  - `nynele/rmx-3-wasapi-sessions`
  - `nynele/rmx-8-chatmix`
  - `nynele/rmx-branding-readme`

## Commit Style

Use [Conventional Commits](https://www.conventionalcommits.org/):

- `feat(rmx-<id>): ...` — new functionality
- `fix(rmx-<id>): ...` — bug fix
- `docs(rmx-<id>): ...` — documentation only
- `chore(rmx-<id>): ...` — build, CI, tooling, scaffold
- `refactor(rmx-<id>): ...` — code change that neither fixes a bug nor adds a feature
- `test(rmx-<id>): ...` — adding or updating tests

Example:
```text
feat(rmx-3): enumerate active WASAPI playback sessions
```

## Pull Request Requirements

Every PR must meet the following before merging:

1. **Green CI:** `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `cargo build --workspace` pass on Windows.
2. **Reviews addressed:** All **Sourcery** (and human/reviewer) comments are either fixed or replied to with a clear rationale.
3. **Honest scope:** Never claim a feature works (e.g. per-channel output-path EQ or virtual endpoints) if it is simulated or depends on a future driver milestone.
4. **Tests included:** Add or update unit tests for domain/DSP logic and describe manual Windows verification for audio/UI changes.
5. **Screenshots:** Include screenshots or short clips for UI changes.
6. **Linked issue:** Reference the corresponding `RMX-*` issue in the PR description.

## Code Style & Checks

- **Formatting:** Always run `cargo fmt --all`. CI enforces `cargo fmt --all -- --check`.
- **Linting:** CI enforces `cargo clippy --workspace --all-targets -- -D warnings`.
- **Unsafe code:** Keep Win32/COM/`unsafe` isolated inside the audio adapter crate behind safe traits.
- **No bloat:** Native Rust only; do not introduce WebView/Tauri or always-on telemetry without written justification and maintainer approval.

## UI Design Rules

- **No left vertical accent/indicator bars:** Never place left vertical accent or indicator bars inside alerts, banners, menus, hover states, or cards anywhere in the app (including red/accent bars on Mixer infobars or context-menu hover pills). Use clean full-width borders, subtle background tints, and rounded pill highlights instead.
- **User accent everywhere:** All interactive accents (toggles, sliders, active pills, dropdown hover/selection) must use the user's configured accent color — never hardcoded native blue.

## Running Tests

From the repository root on Windows (`x86_64-pc-windows-msvc`):

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace
```

## Versioning & Releases

RustMix follows [Semantic Versioning](https://semver.org/) (`MAJOR.MINOR.PATCH`):

1. **Prereleases (`beta`):**
   - When `development` is ready for broader testing, open a PR `development` → `beta`.
   - Once merged and CI is green, tag the commit on `beta` as `vX.Y.Z-beta.N` (e.g. `v0.1.0-beta.1`) and publish a GitHub prerelease.
2. **Stable releases (`main`):**
   - After beta testing passes with no blocking issues, open a PR `beta` → `main`.
   - Once merged and CI is green, tag the commit on `main` as `vX.Y.Z` (e.g. `v0.1.0`) and publish a GitHub release with release notes.
