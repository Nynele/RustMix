# UI Framework Evaluation: `egui`/`eframe` vs `Iced` (RMX-5)

RustMix needs a native, low-bloat Windows desktop UI (no WebView/Tauri) capable of rendering a dense dark mixer: vertical faders, live level meters, dropdown selectors, app chips, and a horizontal ChatMix slider at high frame rates.

## Summary

**Chosen framework:** `egui` / `eframe` (0.29.x, `glow` backend).

| Criterion | `egui` / `eframe` | `Iced` |
|---|---|---|
| Live metering & custom drawing | Immediate-mode painter makes custom vertical meters, peak ticks, and faders straightforward and cheap. | Supported via `canvas`, more boilerplate for tight custom widgets. |
| Dense desktop mixer layout | Strong fit for compact, tool-style layouts and dynamic channel columns (`+ Add aux channel`). | Good for form/dashboard layouts; Elm architecture adds message boilerplate per strip/control. |
| Compile time & binary size | Moderate; `glow` feature avoids heavier `wgpu` dependency when not needed. | Heavier compile graph in many configurations. |
| Windows native support | First-class via `winit` + OpenGL (`glow`), no WebView runtime. | First-class via `winit` + `wgpu`/`tiny-skia`, no WebView runtime. |
| Iteration speed | Very fast for audio-tool UIs where layout changes often as backend features land. | Slower due to explicit `Message`/`update` wiring for every interactive widget. |
| Visual polish ceiling | Great for dense pro-audio / utility dark themes; custom styling takes minimal code. | Very clean retained-mode aesthetics, easier for consumer-style settings pages. |

## Rationale

1. **Audio-mixer ergonomics:** Immediate-mode UI maps naturally onto a live `MixerState` snapshot updated from a background audio thread without copying large widget trees or juggling message enums for dynamically added/removed Aux channels.
2. **Low overhead:** Using `eframe` with `default-features = false` and `features = ["default_fonts", "glow"]` keeps the dependency graph lean and avoids WebView/Electron bloat.
3. **Zero audio logic in UI:** Both crates remain strictly separated (`rustmix-core` holds pure domain state and ChatMix gain math; `apps/rustmix` only renders state and emits mutations).

## Re-evaluation trigger

If RustMix later needs complex native accessibility trees (UI Automation parity on Windows) or multi-window detached panels with richer retained-mode text/layout primitives, revisit `Iced` or `egui`'s evolving `accesskit` integration before shipping v1.
