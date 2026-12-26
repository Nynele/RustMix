# Changelog

All notable changes to RustMix are documented in this file.

## [0.2.0-beta.1] - 2026-12-26 (First Beta Release)

### Added
- **Device Manager (RMX-19 / RMX-20)**: per-channel priority ordering, disconnected historical device tracking across all Windows endpoint states (`DEVICE_STATEMASK_ALL`), automatic fallback switching, excluded devices (hidden from Mixer dropdowns), drag-to-reorder with floating Mixer-style ghost card, and `Configure…` shortcut from every Mixer device dropdown.
- **Windows-style connector icons**: generic endpoint classification using Windows enumerator/interface metadata (`Bluetooth`, `USB`, `HDMI / DP`, `Headphones`, `Headset`, `Microphone`, `Camera`, `Speakers`, `Digital / Optical`) with Segoe Fluent Icons.
- **Windows 11–style Settings navigation (RMX-20)**: top-level categories (`Application`, `System`, `Devices`) with `← Settings › <Category>` breadcrumb navigation.
- **Accent-tinted UI & Composition motion (RMX-18)**: custom accent dropdowns, toggles, and sliders (zero native blue flash), GPU Composition sidebar expand/collapse and sliding nav pill, interactive top-level setup guide overlay, chromatic hue wheel accent picker, and complete EN/ES localization with contributor guide (`docs/TRANSLATING.md`).
- **Updater & installer polish**: visible `/UPDATE` progress bar after UAC, sidebar `↓ Update` indicator replacing Guide when an update is available, and workspace/installer version validation.

### Fixed
- **Live hot-plug auto-switch**: disconnecting or reconnecting headphones/microphones automatically switches `Master`, `Game`, `Chat`, `Media`, `Aux`, `Mic`, and the physical WASAPI bridge within ~1.2s without restarting or clicking Refresh.
- **Device Manager downward drag reorder**: reordering now targets visible devices directly (`move_priority_to_target`) so hidden excluded devices no longer absorb downward moves, with live Y-delta hit-testing and top/bottom accent drop indicator bars.
- **Dropdown alignment & resize stability**: fixed main window lookup (`enum_main_cb`) so all Settings and Mixer dropdowns align to the pixel with their triggers across window resizes.
- **Device name formatting**: fixed `compact_device_name` nested parenthesis stripping (`strip_suffix(')')` instead of `trim_end_matches(')')`) so devices like `Nothing Headphone (a)` display cleanly in full.
- **Compact Mixer & dropdowns**: tightened dropdown rows (`24px`, `0px` spacing), auto-fitted widths, dynamic fader height scaling cleanly at `1280×720` and maximized, and compact `86px` `Assigned apps` area.
- **Cold-boot audio & cursor fixes**: root-cause `WM_SETCURSOR` subclassing preventing resize cursors over dropdowns, zero-blast muted ramp-in, and cold-boot WASAPI render/capture recovery.

## [0.1.4-dev.1] - 2026-12-26
- Single-brand integrated titlebar, live accent-tinted taskbar/tray icon, and real-icon draggable `Assigned apps` chips.

## [0.1.3-dev.1] - 2026-12-26
- Cold-boot audio recovery fix for real applications (Spotify/Discord) and physical output rebind.

## [0.1.0-dev.1] - 2026-12-26
- First development release with WinUI 3 mixer, 5 virtual USB/IP audio endpoints, per-channel EQ, mic DSP, autoupdater, and NSIS installer.
