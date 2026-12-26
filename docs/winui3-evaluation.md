# WinUI 3 (`windows-reactor`) Evaluation & Benchmarks (RMX-5)

## Measured comparison (Windows x64, `--release`, 4 s after launch)

Both binaries launched cleanly with `#![windows_subsystem = "windows"]` (no console window) and stayed running with zero crashes.

| Metric | `rustmix.exe` (`egui` / `eframe` 0.29.1) | `rustmix-winui.exe` (`windows-reactor 0.101.0` WinUI 3) |
|---|---:|---:|
| Release binary size | **5.63 MB** | **3.59 MB** *(−36%)* |
| Working set (RAM @ 4 s idle) | **95.7 MB** | **116.5 MB** *(+21.7%)* |
| CPU time (@ 4 s idle) | **0.42 s** | **0.83 s** |
| Native Mica backdrop | Simulated | Real Windows 11 Mica |
| Controls | Custom immediate-mode | Native WinUI 3 (`NavigationView`, `InfoBar`, `Expander`, `ToggleSwitch`, `ComboBox`, `Slider`) |
| C# / XAML / WebView | None | None (100% pure Rust) |

*Note: Idle measurements were taken on the developer's Windows 11 host (with `Microsoft.WindowsAppRuntime.2` 2.6.4–2.7.2 installed) right after cold launch before user interaction. Re-measure after steady-state idle when removing `egui`.*

## Self-contained Windows App SDK packaging

By default, `rustmix-winui` is **framework-dependent** (requires `Microsoft.WindowsAppRuntime.2` `2.6.4+` on the target PC) so dev/CI builds stay fast and small.

To produce a **self-contained** build that ships the private Windows App Runtime alongside `rustmix-winui.exe` (preventing `0xc0000135` on clean machines without the runtime installed):

```powershell
cargo build --release -p rustmix-winui --features self-contained
```

`apps/rustmix-winui/build.rs` invokes `windows_reactor_setup::as_self_contained()` when the `self-contained` feature is enabled:
- Stages the runtime DLLs and subdirectories into `target\release\` and embeds the deployment manifest.
- First build needs network access plus Windows `curl.exe` and `tar.exe`; downloads are cached under `%LOCALAPPDATA%`.
- Distribute the **entire** staged `target\release\` directory layout (not just the `.exe` alone).
