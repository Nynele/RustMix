#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::too_many_lines,
    clippy::too_many_arguments,
    clippy::similar_names,
    clippy::many_single_char_names,
    clippy::needless_pass_by_ref_mut,
    clippy::manual_let_else,
    clippy::struct_excessive_bools,
    clippy::missing_const_for_fn,
    clippy::unused_self,
    clippy::significant_drop_tightening,
    clippy::cognitive_complexity,
    clippy::items_after_statements,
    clippy::type_complexity,
    clippy::suboptimal_flops,
    clippy::option_if_let_else,
    clippy::match_same_arms,
    clippy::if_not_else,
    clippy::redundant_closure_for_method_calls,
    clippy::large_types_passed_by_value,
    clippy::default_trait_access,
    clippy::assigning_clones
)]

mod audio_bridge;
mod config;
mod eq_graph;
mod logo;
mod theme;
mod widgets;
mod win_platform;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::TaskExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Bounds, Context, Entity, FocusHandle, Hsla, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement as _,
    Pixels, Point, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, img, point, px, size,
};
use rustmix_audio::{AudioBackend, AudioDevice, GroupedAppSession, WasapiThread};
use rustmix_core::ChannelId;
use rustmix_updater::{AvailableUpdate, UpdateChannel};

use crate::audio_bridge::{
    LiveAudioState, LiveDspHandle, MeterState, apply_channel_to_sessions, compact_device_name,
    physical_devices, spawn_wasapi, start_virtual_host, sync_virtual_host_gains,
};
use crate::config::{
    ACCENT_PRESETS, ChannelPageConfig, GpuiConfig, MAX_VOLUME, MaterialKind, PresetItem,
    SpatialTarget, ThemeMode, format_hex, normalize_app_key, parse_hex_color,
};
use crate::eq_graph::{
    EQ_MAX_DB, EQ_MIN_DB, db_to_norm_y, format_db, format_freq, freq_to_norm, norm_to_freq,
    norm_y_to_db,
};
use crate::logo::logo_mark;
use crate::theme::{
    CONTROL_RADIUS, NAV_WIDTH, PAGE_PAD_X, PAGE_PAD_Y, PCT_FIELD_WIDTH, Palette, resolve_is_dark,
    with_alpha,
};
use crate::widgets::{card, eq_curve_graph, lucide_icon, pill_button, spatial_ring, toggle_switch};
use crate::win_platform::{
    AppIconCache, TrayEvent, TrayHandle, acquire_single_instance, apply_dwm_backdrop,
    read_system_accent_rgb, read_system_dark_mode, set_autostart_enabled, set_main_window_icon,
    spawn_tray, start_native_window_drag,
};
use rustmix_virtual::VirtualAudioHost;

const ALL_CHANNELS: [ChannelId; 6] = [
    ChannelId::Master,
    ChannelId::Game,
    ChannelId::Chat,
    ChannelId::Media,
    ChannelId::Aux,
    ChannelId::Mic,
];

const PLAYBACK_CHANNELS: [ChannelId; 4] = [
    ChannelId::Game,
    ChannelId::Chat,
    ChannelId::Media,
    ChannelId::Aux,
];

const fn channel_label(id: ChannelId) -> &'static str {
    match id {
        ChannelId::Master => "Master",
        ChannelId::Game => "Game",
        ChannelId::Chat => "Chat",
        ChannelId::Media => "Media",
        ChannelId::Aux => "Aux",
        ChannelId::Mic => "Mic",
    }
}

const fn channel_idx(id: ChannelId) -> usize {
    match id {
        ChannelId::Master => 0,
        ChannelId::Game => 1,
        ChannelId::Chat => 2,
        ChannelId::Media => 3,
        ChannelId::Aux => 4,
        ChannelId::Mic => 5,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Mixer,
    Channel(ChannelId),
    Settings,
}

#[derive(Clone, Debug)]
struct DragAppState {
    app_key: String,
    display_name: String,
    hover_target: Option<ChannelId>,
    cursor: Point<Pixels>,
}

#[derive(Clone, Debug, Default)]
enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(AvailableUpdate),
    Error(String),
}

struct SharedAppState {
    config: GpuiConfig,
    audio: Option<WasapiThread>,
    virtual_host: Option<VirtualAudioHost>,
    dsp_handle: LiveDspHandle,
    config_dirty: bool,
    live: LiveAudioState,
    meters: [MeterState; 6],
    last_frame: Instant,
    icon_cache: AppIconCache,
    tray: Option<TrayHandle>,
    system_dark: bool,
    system_accent: Option<[u8; 3]>,
    update_status: UpdateStatus,
    mic_test_active: bool,
    mic_test_level: f32,
    banner_note: Option<String>,
}

impl SharedAppState {
    const fn effective_accent(&self) -> [u8; 3] {
        if self.config.use_system_accent
            && let Some(sys) = self.system_accent
        {
            sys
        } else {
            self.config.accent_rgb
        }
    }

    fn palette(&self) -> Palette {
        let dark = resolve_is_dark(self.config.theme_mode, self.system_dark);
        Palette::new(dark, self.effective_accent(), self.config.material)
    }

    fn refresh_audio(&mut self) {
        let now = Instant::now();
        let Some(audio) = self.audio.as_ref() else {
            return;
        };
        if let Ok(devices) = audio.list_devices() {
            self.live.devices = devices;
        }
        if let Ok(capture) = audio.list_capture_devices() {
            self.live.capture_devices = capture;
        }
        if let Ok(defaults) = audio.check_rustmix_defaults() {
            self.live.defaults = defaults;
            if self.live.defaults.all_configured() {
                self.banner_note = None;
            }
        }
        if let Ok(sessions) = audio.list_sessions() {
            let peaks = audio.list_session_peaks().unwrap_or_default();
            let filtered = LiveAudioState::filter_emitting_sessions(
                &sessions,
                &peaks,
                &mut self.live.last_emitting,
                now,
            );
            self.live.sessions = filtered;
            self.live.peaks = peaks;
            self.live.grouped_apps = self.live.compute_grouped_apps(&self.config.assignments);
            self.live.connected = true;
        }
    }

    fn step_meters(&mut self) {
        let now = Instant::now();
        let dt = now
            .saturating_duration_since(self.last_frame)
            .as_secs_f32()
            .clamp(0.001, 0.1);
        self.last_frame = now;
        let targets = self.live.compute_channel_targets(
            &self.config.assignments,
            &self.config.volumes,
            &self.config.mutes,
            self.config.chat_mix,
            if self.mic_test_active {
                self.mic_test_level
            } else {
                0.0
            },
        );
        let ramp = self.live.ramp_factor(now);
        for (i, &t) in targets.iter().enumerate() {
            self.meters[i].step(t * ramp, dt, now);
        }
    }

    fn apply_all_gains(&self) {
        let Some(audio) = self.audio.as_ref() else {
            return;
        };
        let ramp = self.live.ramp_factor(Instant::now());
        for ch in PLAYBACK_CHANNELS {
            apply_channel_to_sessions(
                audio,
                ch,
                &self.live.sessions,
                &self.config.assignments,
                &self.config.volumes,
                &self.config.mutes,
                self.config.chat_mix,
                ramp,
            );
        }
    }

    fn set_channel_volume_fast(&mut self, id: ChannelId, vol: f32) {
        let clamped = if vol.is_finite() {
            vol.clamp(0.0, MAX_VOLUME)
        } else {
            1.0
        };
        self.config.volumes.insert(id, clamped);
        self.config_dirty = true;
        // Lock-free atomic update to the virtual audio bridge (<1 us, instant audible feedback).
        // WASAPI session sync & disk save are throttled / flushed on mouse_up so dragging never lags.
        if let Some(host) = self.virtual_host.as_ref() {
            sync_virtual_host_gains(
                host,
                &self.config.volumes,
                &self.config.mutes,
                self.config.chat_mix,
            );
        }
    }

    fn flush_config(&mut self) {
        if self.config_dirty {
            self.config_dirty = false;
            self.config.save();
            self.dsp_handle.sync_from_config(&self.config);
            self.apply_all_gains();
        }
    }

    fn set_channel_volume(&mut self, id: ChannelId, vol: f32) {
        let clamped = if vol.is_finite() {
            vol.clamp(0.0, MAX_VOLUME)
        } else {
            1.0
        };
        self.config.volumes.insert(id, clamped);
        self.config.save();
        if let Some(host) = self.virtual_host.as_ref() {
            sync_virtual_host_gains(
                host,
                &self.config.volumes,
                &self.config.mutes,
                self.config.chat_mix,
            );
        }
        if let Some(audio) = self.audio.as_ref() {
            let ramp = self.live.ramp_factor(Instant::now());
            apply_channel_to_sessions(
                audio,
                id,
                &self.live.sessions,
                &self.config.assignments,
                &self.config.volumes,
                &self.config.mutes,
                self.config.chat_mix,
                ramp,
            );
        }
    }

    fn toggle_mute(&mut self, id: ChannelId) {
        let next = !self.config.muted(id);
        self.config.mutes.insert(id, next);
        self.config.save();
        if let Some(audio) = self.audio.as_ref() {
            let ramp = self.live.ramp_factor(Instant::now());
            apply_channel_to_sessions(
                audio,
                id,
                &self.live.sessions,
                &self.config.assignments,
                &self.config.volumes,
                &self.config.mutes,
                self.config.chat_mix,
                ramp,
            );
        }
    }

    fn reroute_app(&mut self, app_key: &str, target: ChannelId) {
        if matches!(target, ChannelId::Master | ChannelId::Mic) {
            return;
        }
        let norm = normalize_app_key(app_key);
        self.config.assignments.insert(norm, target);
        self.config.save();
        self.live.grouped_apps = self.live.compute_grouped_apps(&self.config.assignments);
        if let Some(audio) = self.audio.as_ref() {
            let ramp = self.live.ramp_factor(Instant::now());
            apply_channel_to_sessions(
                audio,
                target,
                &self.live.sessions,
                &self.config.assignments,
                &self.config.volumes,
                &self.config.mutes,
                self.config.chat_mix,
                ramp,
            );
        }
    }
}

struct MainView {
    shared: Entity<SharedAppState>,
    page: Page,
    focus_handle: FocusHandle,
    drag_app: Option<DragAppState>,
    editing_pct: Option<ChannelId>,
    pct_input: String,
    open_device_dropdown: Option<ChannelId>,
    hex_input: String,
    preset_name_input: String,
    eq_drag_band: Option<usize>,
    fader_drag: Option<ChannelId>,
    flyout_window: Option<gpui_kit::AnyWindowHandle>,
    active_slider_id: Option<&'static str>,
    last_material: Option<(bool, MaterialKind)>,
    nav_collapsed: bool,
    fader_bounds: std::rc::Rc<std::cell::RefCell<[Bounds<Pixels>; 6]>>,
    eq_bounds: std::rc::Rc<std::cell::RefCell<Bounds<Pixels>>>,
}

impl gpui_kit::gpui::Focusable for MainView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

struct FlyoutView {
    shared: Entity<SharedAppState>,
    focus_handle: FocusHandle,
}

impl gpui_kit::gpui::Focusable for FlyoutView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl MainView {
    fn new(shared: Entity<SharedAppState>, cx: &mut Context<Self>) -> Self {
        let hex = format_hex(shared.read(cx).config.accent_rgb);
        let focus_handle = cx.focus_handle();

        // Spawn adaptive meter interpolation + tray event polling task.
        // Never blocks the UI thread on WASAPI round-trips, and only calls `cx.notify()`
        // when meters are actually moving, ramp is running, or tray/audio state changed.
        cx.spawn(async move |this, cx| {
            let mut tick: u64 = 0;
            loop {
                let is_active = this
                    .read_with(cx, |view, cx| {
                        let s = view.shared.read(cx);
                        let any_meter = s.meters.iter().any(|m| {
                            m.display > 0.001 || m.peak_hold > 0.001 || m.raw_target > 0.001
                        });
                        let ramping = s.live.ramp_factor(Instant::now()) < 1.0;
                        any_meter || ramping || s.mic_test_active
                    })
                    .unwrap_or(false);

                // 60fps only when meters/ramp are active; relaxed 120ms when idle (near-0% CPU).
                let interval = if is_active {
                    Duration::from_millis(16)
                } else {
                    Duration::from_millis(120)
                };
                cx.background_executor().timer(interval).await;
                tick += 1;

                let ok = this.update(cx, |view, cx| {
                    let mut tray_events = Vec::new();
                    let mut dirty = false;
                    let audio_poll_due = if is_active {
                        tick.is_multiple_of(18)
                    } else {
                        tick.is_multiple_of(6)
                    };
                    view.shared.update(cx, |state, _cx| {
                        let prev_meters: [f32; 6] = state.meters.map(|m| m.display);
                        let prev_peaks: [f32; 6] = state.meters.map(|m| m.peak_hold);
                        let prev_app_count = state.live.grouped_apps.len();
                        let prev_defaults = state.live.defaults.all_configured();

                        if audio_poll_due {
                            state.refresh_audio();
                        }
                        // Throttled live WASAPI sync while dragging (never inside on_mouse_move).
                        if state.config_dirty && tick.is_multiple_of(3) {
                            state.apply_all_gains();
                        }
                        state.step_meters();
                        if tick <= 20 && tick.is_multiple_of(3) {
                            state.apply_all_gains();
                            dirty = true;
                        }
                        if state
                            .meters
                            .iter()
                            .zip(prev_meters.iter())
                            .any(|(m, p)| (m.display - p).abs() > 0.001)
                            || state
                                .meters
                                .iter()
                                .zip(prev_peaks.iter())
                                .any(|(m, p)| (m.peak_hold - p).abs() > 0.001)
                            || state.live.grouped_apps.len() != prev_app_count
                            || state.live.defaults.all_configured() != prev_defaults
                        {
                            dirty = true;
                        }
                        if let Some(tray) = state.tray.as_ref() {
                            while let Ok(ev) = tray.events.try_recv() {
                                tray_events.push(ev);
                            }
                        }
                    });
                    for ev in tray_events {
                        dirty = true;
                        match ev {
                            TrayEvent::ToggleFlyout => view.toggle_flyout(cx),
                            TrayEvent::OpenMain => {
                                // Main window activation handled via window handle
                            }
                            TrayEvent::Quit => {
                                if let Some(t) = view.shared.read(cx).tray.as_ref() {
                                    t.shutdown();
                                }
                                cx.quit();
                            }
                        }
                    }
                    if dirty {
                        cx.notify();
                    }
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();

        Self {
            shared,
            page: Page::Mixer,
            focus_handle,
            drag_app: None,
            editing_pct: None,
            pct_input: String::new(),
            open_device_dropdown: None,
            hex_input: hex,
            preset_name_input: String::new(),
            eq_drag_band: None,
            fader_drag: None,
            flyout_window: None,
            active_slider_id: None,
            last_material: None,
            nav_collapsed: false,
            fader_bounds: std::rc::Rc::new(std::cell::RefCell::new([Bounds::default(); 6])),
            eq_bounds: std::rc::Rc::new(std::cell::RefCell::new(Bounds::default())),
        }
    }

    fn toggle_flyout(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.flyout_window.take() {
            let _ = handle.update(cx, |_, window, _| {
                window.remove_window();
            });
            return;
        }
        let shared = self.shared.clone();
        let bounds = Bounds::centered(None, size(px(372.0), px(340.0)), cx);
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            kind: WindowKind::PopUp,
            titlebar: None,
            window_decorations: Some(gpui_kit::WindowDecorations::Client),
            window_background: WindowBackgroundAppearance::Blurred,
            focus: true,
            show: true,
            is_movable: false,
            is_resizable: false,
            ..Default::default()
        };
        let task = cx.open_window(opts, |window, cx| {
            let fh = cx.focus_handle();
            fh.focus(window, cx);
            cx.new(|_| FlyoutView {
                shared,
                focus_handle: fh,
            })
        });
        cx.spawn(async move |this, cx| {
            if let Ok(win) = task.await {
                let _ = this.update(cx, |view, _| {
                    view.flyout_window = Some(win.into());
                });
            }
        })
        .detach();
    }

    fn commit_pct_edit(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.editing_pct.take() {
            let cleaned = self.pct_input.trim().trim_end_matches('%');
            if let Ok(val) = cleaned.parse::<f32>() {
                let norm = (val / 100.0).clamp(0.0, MAX_VOLUME);
                self.shared.update(cx, |state, _| {
                    state.set_channel_volume(id, norm);
                });
            }
            self.pct_input.clear();
            cx.notify();
        }
    }

    fn render_nav(&self, palette: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let items: [(Page, &str, &'static str); 7] = [
            (Page::Mixer, "Mixer", "icons/sliders-vertical.svg"),
            (
                Page::Channel(ChannelId::Game),
                "Game",
                "icons/gamepad-2.svg",
            ),
            (
                Page::Channel(ChannelId::Chat),
                "Chat",
                "icons/message-circle.svg",
            ),
            (Page::Channel(ChannelId::Media), "Media", "icons/music.svg"),
            (
                Page::Channel(ChannelId::Aux),
                "Aux",
                "icons/audio-lines.svg",
            ),
            (Page::Channel(ChannelId::Mic), "Mic", "icons/mic.svg"),
            (Page::Settings, "Settings", "icons/settings.svg"),
        ];

        let collapsed = self.nav_collapsed;
        let nav_w = if collapsed { 58.0 } else { NAV_WIDTH };
        let mut nav = div()
            .w(px(nav_w))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(palette.nav_bg)
            .border_r_1()
            .border_color(palette.border)
            .p(px(if collapsed { 8.0 } else { 12.0 }))
            .gap(px(5.0))
            .child(
                div()
                    .id("nav-toggle")
                    .w_full()
                    .px(px(if collapsed { 0.0 } else { 8.0 }))
                    .py(px(8.0))
                    .mb(px(4.0))
                    .rounded(px(CONTROL_RADIUS))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(10.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(palette.control_hover))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.nav_collapsed = !this.nav_collapsed;
                        cx.notify();
                    }))
                    .child(lucide_icon(
                        if collapsed {
                            "icons/chevron-right.svg"
                        } else {
                            "icons/chevron-left.svg"
                        },
                        16.0,
                        palette.text_secondary,
                    ))
                    .when(!collapsed, |d| {
                        d.child(
                            div()
                                .flex_1()
                                .text_xs()
                                .text_color(palette.text_muted)
                                .child("Navigation"),
                        )
                    }),
            );

        for (i, (target, label, icon_path)) in items.iter().enumerate() {
            if *target == Page::Settings {
                nav = nav.child(div().flex_1());
            }
            let active = self.page == *target;
            let target_copy = *target;
            nav = nav.child(
                div()
                    .id(("nav-item", i))
                    .w_full()
                    .px(px(if collapsed { 0.0 } else { 10.0 }))
                    .py(px(9.0))
                    .rounded(px(CONTROL_RADIUS))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(10.0))
                    .cursor_pointer()
                    .bg(if active {
                        palette.accent_soft
                    } else {
                        gpui_kit::transparent_black()
                    })
                    .border_l_2()
                    .border_color(if active {
                        palette.accent
                    } else {
                        gpui_kit::transparent_black()
                    })
                    .hover(|s| {
                        s.bg(if active {
                            palette.accent_soft
                        } else {
                            palette.control_hover
                        })
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.commit_pct_edit(cx);
                        this.open_device_dropdown = None;
                        this.eq_drag_band = None;
                        this.page = target_copy;
                        cx.notify();
                    }))
                    .child(lucide_icon(
                        icon_path,
                        16.0,
                        if active {
                            palette.accent
                        } else {
                            palette.text_secondary
                        },
                    ))
                    .when(!collapsed, |d| {
                        d.child(
                            div()
                                .flex_1()
                                .text_sm()
                                .font_weight(if active {
                                    gpui_kit::FontWeight::SEMIBOLD
                                } else {
                                    gpui_kit::FontWeight::NORMAL
                                })
                                .text_color(if active {
                                    palette.text_primary
                                } else {
                                    palette.text_secondary
                                })
                                .child(*label),
                        )
                    }),
            );
        }

        nav
    }

    fn render_defaults_banner(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::Div> {
        let state = self.shared.read(cx);
        if state.live.defaults.all_configured() {
            return None;
        }
        let note = state.banner_note.clone();
        Some(
            div()
                .w_full()
                .mb(px(14.0))
                .px(px(14.0))
                .py(px(10.0))
                .rounded(px(8.0))
                .bg(palette.warning_bg)
                .border_1()
                .border_color(palette.warning_border)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .text_sm()
                        .text_color(palette.warning_text)
                        .child(match note {
                            Some(n) => format!(
                                "Set RustMix devices as your default audio devices. Click to auto set defaults. ({n})"
                            ),
                            None => "Set RustMix devices as your default audio devices. Click to auto set defaults.".to_owned(),
                        }),
                )
                .child(
                    pill_button("auto-set-defaults", "Auto set defaults", true, palette)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.shared.update(cx, |state, _| {
                                if let Some(audio) = state.audio.as_ref() {
                                    match audio.set_rustmix_defaults() {
                                        Ok(status) => {
                                            state.live.defaults = status;
                                            state.banner_note = (!state.live.defaults.all_configured())
                                                .then(|| "Verification pending: check Windows sound settings.".to_owned());
                                        }
                                        Err(err) => {
                                            state.banner_note = Some(err.to_string());
                                        }
                                    }
                                } else {
                                    state.banner_note = Some("WASAPI backend unavailable.".to_owned());
                                }
                            });
                            cx.notify();
                        })),
                ),
        )
    }

    fn render_mixer_page(&mut self, palette: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let banner = self.render_defaults_banner(palette, cx);
        let state_read = self.shared.read(cx);
        let playback_devs = physical_devices(&state_read.live.devices);
        let capture_devs = physical_devices(&state_read.live.capture_devices);
        let grouped_apps = state_read.live.grouped_apps.clone();
        let meters = state_read.meters;
        let vols: [f32; 6] = ALL_CHANNELS.map(|id| state_read.config.volume(id));
        let mutes: [bool; 6] = ALL_CHANNELS.map(|id| state_read.config.muted(id));
        let selected_devs: [Option<String>; 6] =
            ALL_CHANNELS.map(|id| state_read.config.selected_devices.get(&id).cloned());
        let active_drag = self.drag_app.clone();

        let mut columns_row = div()
            .flex_1()
            .w_full()
            .min_w(px(0.0))
            .flex()
            .flex_row()
            .gap(px(8.0));

        for (idx, ch) in ALL_CHANNELS.iter().enumerate() {
            let ch_id = *ch;
            let vol = vols[idx];
            let muted = mutes[idx];
            let meter = meters[idx];
            let dev_list: &[AudioDevice] = if ch_id == ChannelId::Mic {
                &capture_devs
            } else {
                &playback_devs
            };
            let current_dev_name = selected_devs[idx]
                .as_deref()
                .and_then(|id| dev_list.iter().find(|d| d.id == id))
                .or_else(|| dev_list.iter().find(|d| d.is_default))
                .or_else(|| dev_list.first())
                .map_or_else(
                    || {
                        if ch_id == ChannelId::Mic {
                            "Default mic".to_owned()
                        } else {
                            "Physical output".to_owned()
                        }
                    },
                    |d| compact_device_name(&d.name),
                );

            let is_drop_target = active_drag
                .as_ref()
                .is_some_and(|d| d.hover_target == Some(ch_id))
                && !matches!(ch_id, ChannelId::Master | ChannelId::Mic);

            let col_apps: Vec<GroupedAppSession> = grouped_apps
                .iter()
                .filter(|a| a.channel == Some(ch_id))
                .cloned()
                .collect();

            let pct_num = (vol * 100.0).round() as i32;
            let is_editing_pct = self.editing_pct == Some(ch_id);
            let is_dropdown_open = self.open_device_dropdown == Some(ch_id);

            let fader_h = 210.0_f32;
            let vol_ratio = (vol / MAX_VOLUME).clamp(0.0, 1.0);
            let fill_normal_h = (vol.min(1.0) / MAX_VOLUME) * fader_h;
            let fill_boost_h = ((vol - 1.0).max(0.0) / MAX_VOLUME) * fader_h;
            let boost_zone_h = (0.5 / MAX_VOLUME) * fader_h;
            let tick_100_bottom = (1.0 / MAX_VOLUME) * fader_h;
            let meter_h = (meter.display / MAX_VOLUME).clamp(0.0, 1.0) * fader_h;
            let peak_bottom = (meter.peak_hold / MAX_VOLUME).clamp(0.0, 1.0) * fader_h;

            let mut app_list = div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .min_h(px(64.0));

            if col_apps.is_empty() {
                let empty_text = match ch_id {
                    ChannelId::Master => "Sums all playback buses",
                    ChannelId::Mic => "Capture input",
                    _ => "No active apps",
                };
                app_list = app_list.child(
                    div()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .px(px(4.0))
                        .child(empty_text),
                );
            } else {
                for (ai, app) in col_apps.iter().enumerate() {
                    let app_key = app.app_key.clone();
                    let app_name = if app.display_name.is_empty() {
                        "App".to_owned()
                    } else {
                        app.display_name.clone()
                    };
                    let app_path = app.app_path.clone();
                    let cached_icon = self.shared.update(cx, |state, _| {
                        state.icon_cache.get_or_extract_path(&app_path)
                    });
                    let chip_icon: gpui_kit::AnyElement = if let Some(icon_path) = cached_icon {
                        img(icon_path)
                            .w(px(16.0))
                            .h(px(16.0))
                            .rounded(px(3.0))
                            .into_any_element()
                    } else {
                        div()
                            .w(px(16.0))
                            .h(px(16.0))
                            .rounded(px(3.0))
                            .bg(palette.accent_soft)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .text_color(palette.accent)
                            .child(
                                app_name
                                    .chars()
                                    .next()
                                    .unwrap_or('A')
                                    .to_ascii_uppercase()
                                    .to_string(),
                            )
                            .into_any_element()
                    };

                    let drag_key = app_key.clone();
                    let drag_name = app_name.clone();
                    let is_being_dragged =
                        active_drag.as_ref().is_some_and(|d| d.app_key == app_key);
                    app_list = app_list.child(
                        div()
                            .id(("app-chip", idx * 100 + ai))
                            .w_full()
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(CONTROL_RADIUS))
                            .bg(if is_being_dragged {
                                palette.accent_soft
                            } else {
                                palette.control_bg
                            })
                            .border_1()
                            .border_color(if is_being_dragged {
                                palette.accent
                            } else {
                                palette.border_subtle
                            })
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(palette.control_hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    this.drag_app = Some(DragAppState {
                                        app_key: drag_key.clone(),
                                        display_name: drag_name.clone(),
                                        hover_target: Some(ch_id),
                                        cursor: ev.position,
                                    });
                                    cx.notify();
                                }),
                            )
                            .child(chip_icon)
                            .child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .text_xs()
                                    .text_color(palette.text_primary)
                                    .child(app_name),
                            ),
                    );
                }
            }

            let mut col = card(palette)
                .id(("mixer-col", idx))
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .p(px(12.0))
                .h_full()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .border_color(if is_drop_target {
                    palette.accent
                } else {
                    palette.border_subtle
                })
                .bg(if is_drop_target {
                    with_alpha(palette.accent, if palette.dark { 0.10 } else { 0.08 })
                } else {
                    palette.card_bg
                })
                .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                    if let Some(drag) = this.drag_app.as_mut() {
                        drag.cursor = ev.position;
                        if !matches!(ch_id, ChannelId::Master | ChannelId::Mic) {
                            drag.hover_target = Some(ch_id);
                        }
                        cx.notify();
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        if let Some(drag) = this.drag_app.take()
                            && !matches!(ch_id, ChannelId::Master | ChannelId::Mic)
                        {
                            this.shared.update(cx, |state, _| {
                                state.reroute_app(&drag.app_key, ch_id);
                            });
                            cx.notify();
                        }
                        if this.fader_drag == Some(ch_id) {
                            this.fader_drag = None;
                        }
                    }),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_base()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child(channel_label(ch_id)),
                        )
                        .child(
                            div()
                                .id(("pct-field", idx))
                                .w(px(PCT_FIELD_WIDTH))
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(4.0))
                                .bg(if is_editing_pct {
                                    palette.control_hover
                                } else {
                                    gpui_kit::transparent_black()
                                })
                                .border_1()
                                .border_color(if is_editing_pct {
                                    palette.accent
                                } else {
                                    palette.border_subtle
                                })
                                .text_xs()
                                .text_color(if muted {
                                    palette.text_muted
                                } else {
                                    palette.text_secondary
                                })
                                .flex()
                                .justify_end()
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.editing_pct = Some(ch_id);
                                    this.pct_input = format!("{pct_num}");
                                    cx.notify();
                                }))
                                .child(if is_editing_pct {
                                    format!("{}%", self.pct_input)
                                } else {
                                    format!("{pct_num}%")
                                }),
                        ),
                )
                .child(
                    // Device selector trigger
                    div()
                        .id(("dev-sel", idx))
                        .w_full()
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(CONTROL_RADIUS))
                        .bg(palette.control_bg)
                        .border_1()
                        .border_color(palette.border)
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .overflow_hidden()
                        .cursor_pointer()
                        .hover(|s| s.bg(palette.control_hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_device_dropdown = if this.open_device_dropdown == Some(ch_id)
                            {
                                None
                            } else {
                                Some(ch_id)
                            };
                            cx.notify();
                        }))
                        .child(current_dev_name),
                );

            if is_dropdown_open {
                let mut menu = div()
                    .w_full()
                    .rounded(px(CONTROL_RADIUS))
                    .bg(palette.card_bg_alt)
                    .border_1()
                    .border_color(palette.border)
                    .p(px(4.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0));
                for (di, dev) in dev_list.iter().take(6).enumerate() {
                    let dev_id = dev.id.clone();
                    let label = compact_device_name(&dev.name);
                    menu = menu.child(
                        div()
                            .id(("dev-opt", idx * 100 + di))
                            .px(px(6.0))
                            .py(px(4.0))
                            .rounded(px(4.0))
                            .text_xs()
                            .text_color(palette.text_primary)
                            .cursor_pointer()
                            .hover(|s| s.bg(palette.control_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.shared.update(cx, |state, _| {
                                    state.config.selected_devices.insert(ch_id, dev_id.clone());
                                    state.config.save();
                                });
                                this.open_device_dropdown = None;
                                cx.notify();
                            }))
                            .child(label),
                    );
                }
                col = col.child(menu);
            }

            // Vertical fader (0..150% with 100% tick & grey extension zone) + live meter
            let knob_bottom = vol_ratio.mul_add(fader_h, -8.0).clamp(0.0, fader_h - 16.0);
            col = col
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(14.0))
                        .py(px(10.0))
                        .child(
                            // Live meter column
                            div()
                                .relative()
                                .w(px(10.0))
                                .h(px(fader_h))
                                .rounded(px(5.0))
                                .bg(palette.meter_track)
                                .overflow_hidden()
                                .child(
                                    div()
                                        .absolute()
                                        .bottom_0()
                                        .w_full()
                                        .h(px(meter_h.max(0.0)))
                                        .bg(if muted {
                                            with_alpha(palette.text_muted, 0.35)
                                        } else {
                                            palette.accent
                                        }),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .bottom(px(peak_bottom.clamp(0.0, fader_h - 2.0)))
                                        .w_full()
                                        .h(px(2.0))
                                        .bg(palette.text_primary),
                                ),
                        )
                        .child(
                            // Vertical fader column (0..100% normal + 100..150% grey extension zone)
                            {
                                let fb_store = self.fader_bounds.clone();
                                let fb_down = self.fader_bounds.clone();
                                div()
                                    .id(("fader-track", idx))
                                    .relative()
                                    .w(px(32.0))
                                    .h(px(fader_h))
                                    .flex()
                                    .justify_center()
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                            this.fader_drag = Some(ch_id);
                                            let b = fb_down.borrow()[idx];
                                            let h = f32::from(b.size.height);
                                            if h > 1.0 {
                                                let rel = (f32::from(b.origin.y) + h
                                                    - f32::from(ev.position.y))
                                                    / h;
                                                let next = rel.clamp(0.0, 1.0) * MAX_VOLUME;
                                                this.shared.update(cx, |s, _| {
                                                    s.set_channel_volume(ch_id, next);
                                                });
                                            }
                                            cx.notify();
                                        }),
                                    )
                                    .child(
                                        gpui_kit::canvas(
                                            move |bounds, _, _| {
                                                fb_store.borrow_mut()[idx] = bounds;
                                            },
                                            |_, (), _, _| {},
                                        )
                                        .absolute()
                                        .size_full(),
                                    )
                                    .child(
                                        div()
                                            .relative()
                                            .w(px(8.0))
                                            .h(px(fader_h))
                                            .rounded(px(4.0))
                                            .bg(palette.meter_track)
                                            .overflow_hidden()
                                            // 100..150% grey extension zone
                                            .child(
                                                div()
                                                    .absolute()
                                                    .top_0()
                                                    .w_full()
                                                    .h(px(boost_zone_h))
                                                    .bg(palette.boost_zone),
                                            )
                                            // 0..100% accent fill
                                            .child(
                                                div()
                                                    .absolute()
                                                    .bottom_0()
                                                    .w_full()
                                                    .h(px(fill_normal_h))
                                                    .bg(if muted {
                                                        with_alpha(palette.text_muted, 0.45)
                                                    } else {
                                                        palette.accent
                                                    }),
                                            )
                                            // 100..150% boost fill
                                            .child(
                                                div()
                                                    .absolute()
                                                    .bottom(px(tick_100_bottom))
                                                    .w_full()
                                                    .h(px(fill_boost_h))
                                                    .bg(if muted {
                                                        with_alpha(palette.text_muted, 0.35)
                                                    } else {
                                                        with_alpha(palette.accent, 0.72)
                                                    }),
                                            ),
                                    )
                                    // 100% tick mark
                                    .child(
                                        div()
                                            .absolute()
                                            .bottom(px(tick_100_bottom))
                                            .w(px(22.0))
                                            .h(px(1.5))
                                            .bg(palette.text_secondary),
                                    )
                                    // Fader thumb knob
                                    .child(
                                        div()
                                            .absolute()
                                            .bottom(px(knob_bottom))
                                            .w(px(26.0))
                                            .h(px(14.0))
                                            .rounded(px(7.0))
                                            .bg(palette.card_bg_alt)
                                            .border_2()
                                            .border_color(if muted {
                                                palette.text_muted
                                            } else {
                                                palette.accent
                                            }),
                                    )
                            },
                        ),
                )
                .child(
                    // Clean Lucide Mute / Speaker button
                    div()
                        .id(("mute-btn", idx))
                        .w_full()
                        .py(px(6.0))
                        .rounded(px(CONTROL_RADIUS))
                        .bg(if muted {
                            palette.accent_soft
                        } else {
                            palette.control_bg
                        })
                        .border_1()
                        .border_color(if muted {
                            palette.accent
                        } else {
                            palette.border_subtle
                        })
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(6.0))
                        .cursor_pointer()
                        .hover(|s| {
                            s.bg(if muted {
                                palette.accent_soft
                            } else {
                                palette.control_hover
                            })
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.shared.update(cx, |state, _| {
                                state.toggle_mute(ch_id);
                                if let Some(host) = state.virtual_host.as_ref() {
                                    sync_virtual_host_gains(
                                        host,
                                        &state.config.volumes,
                                        &state.config.mutes,
                                        state.config.chat_mix,
                                    );
                                }
                            });
                            cx.notify();
                        }))
                        .child(lucide_icon(
                            if muted {
                                "icons/volume-x.svg"
                            } else {
                                "icons/volume-2.svg"
                            },
                            15.0,
                            if muted {
                                palette.accent
                            } else {
                                palette.text_secondary
                            },
                        ))
                        .child(
                            div()
                                .text_xs()
                                .text_color(if muted {
                                    palette.accent
                                } else {
                                    palette.text_secondary
                                })
                                .child(if muted { "Muted" } else { "Mute" }),
                        ),
                )
                .child(div().w_full().h(px(1.0)).bg(palette.border_subtle))
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(palette.text_muted)
                        .child("Assigned apps"),
                )
                .child(app_list);

            columns_row = columns_row.child(col);
        }

        let mut page = div()
            .size_full()
            .flex()
            .flex_col()
            .px(px(PAGE_PAD_X))
            .py(px(PAGE_PAD_Y))
            .child(
                div()
                    .w_full()
                    .mb(px(14.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("Mixer"),
                    )
                    .child(
                        pill_button("refresh-audio", "Refresh", false, palette).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.shared.update(cx, |state, _| state.refresh_audio());
                                cx.notify();
                            }),
                        ),
                    ),
            );

        if let Some(b) = banner {
            page = page.child(b);
        }
        page = page.child(columns_row);

        // Ghost chip overlay when dragging an app between channels
        if let Some(drag) = active_drag {
            page = page.child(
                div()
                    .absolute()
                    .left(drag.cursor.x - px(NAV_WIDTH) - px(24.0))
                    .top(drag.cursor.y - px(14.0))
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded(px(CONTROL_RADIUS))
                    .bg(palette.accent)
                    .text_xs()
                    .text_color(gpui_kit::white())
                    .child(format!("Move {}", drag.display_name)),
            );
        }

        page
    }

    fn render_playback_channel_page(
        &mut self,
        ch: ChannelId,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let banner = self.render_defaults_banner(palette, cx);
        let (cfg, presets): (ChannelPageConfig, Vec<PresetItem>) = {
            let state = self.shared.read(cx);
            let cfg = state
                .config
                .playback_pages
                .get(&ch)
                .cloned()
                .unwrap_or_default();
            let presets = state.config.all_presets_for(ch);
            (cfg, presets)
        };

        let mut preset_row = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(8.0))
            .items_center();
        for (pi, preset) in presets.iter().enumerate() {
            let active = preset.name == cfg.active_preset;
            let p_clone = preset.clone();
            preset_row = preset_row.child(
                pill_button(("pb-preset", pi), &preset.name, active, palette).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.shared.update(cx, |state, _| {
                            if let Some(pb) = &p_clone.playback {
                                let mut next = pb.clone();
                                next.active_preset = p_clone.name.clone();
                                state.config.playback_pages.insert(ch, next);
                                state.config.save();
                            }
                        });
                        cx.notify();
                    }),
                ),
            );
        }

        let mut band_row = div().w_full().flex().flex_row().gap(px(10.0));
        for (bi, band) in cfg.bands.iter().enumerate() {
            let _ = bi;
            let gain_txt = format_db(band.gain_db);
            let freq_txt = format_freq(band.freq_hz);
            let eq_on = cfg.eq_enabled;
            band_row = band_row.child(
                div()
                    .flex_1()
                    .p(px(8.0))
                    .rounded(px(CONTROL_RADIUS))
                    .bg(palette.control_bg)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(if eq_on {
                                palette.text_muted
                            } else {
                                with_alpha(palette.text_muted, 0.5)
                            })
                            .child(freq_txt),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(if eq_on {
                                palette.text_primary
                            } else {
                                palette.text_muted
                            })
                            .child(gain_txt),
                    ),
            );
        }
        let _ = (EQ_MIN_DB, EQ_MAX_DB);

        let mut page = div()
            .id("channel-scroll")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .px(px(PAGE_PAD_X))
            .py(px(PAGE_PAD_Y))
            .gap(px(14.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child(channel_label(ch)),
                    ),
            );

        if let Some(b) = banner {
            page = page.child(b);
        }

        // Presets card
        page = page.child(
            card(palette)
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .child("Presets"),
                )
                .child(preset_row),
        );

        // Parametric EQ card with interactive curve graph
        let bands_copy = cfg.bands.clone();
        page = page.child(
            card(palette)
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_base()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child("Parametric Equalizer"),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(10.0))
                                .child(pill_button("eq-reset", "Reset", false, palette).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.shared.update(cx, |state, _| {
                                            let p =
                                                state.config.playback_pages.entry(ch).or_default();
                                            for b in &mut p.bands {
                                                b.gain_db = 0.0;
                                            }
                                            p.active_preset = "Flat".to_owned();
                                            state.config.save();
                                        });
                                        cx.notify();
                                    }),
                                ))
                                .child(
                                    toggle_switch("eq-toggle", cfg.eq_enabled, palette).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.shared.update(cx, |state, _| {
                                                let p = state
                                                    .config
                                                    .playback_pages
                                                    .entry(ch)
                                                    .or_default();
                                                p.eq_enabled = !p.eq_enabled;
                                                state.config.save();
                                            });
                                            cx.notify();
                                        }),
                                    ),
                                ),
                        ),
                )
                .child({
                    let eq_store = self.eq_bounds.clone();
                    let eq_down = self.eq_bounds.clone();
                    let bands_hit = bands_copy.clone();
                    div()
                        .id("eq-graph-hit")
                        .relative()
                        .w_full()
                        .h(px(190.0))
                        .rounded(px(8.0))
                        .bg(palette.card_bg_alt)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                if !cfg.eq_enabled {
                                    return;
                                }
                                let b = *eq_down.borrow();
                                let plot_x = f32::from(b.origin.x) + 12.0;
                                let plot_y = f32::from(b.origin.y) + 12.0;
                                let plot_w = (f32::from(b.size.width) - 24.0).max(1.0);
                                let plot_h = (f32::from(b.size.height) - 30.0).max(1.0);
                                let mx = f32::from(ev.position.x);
                                let my = f32::from(ev.position.y);
                                let mut best = 0_usize;
                                let mut best_d = f32::MAX;
                                for (i, band) in bands_hit.iter().enumerate() {
                                    let bx = freq_to_norm(band.freq_hz).mul_add(plot_w, plot_x);
                                    let by = db_to_norm_y(band.gain_db).mul_add(plot_h, plot_y);
                                    let d = (mx - bx).hypot(my - by);
                                    if d < best_d {
                                        best_d = d;
                                        best = i;
                                    }
                                }
                                this.eq_drag_band = Some(best);
                                let next_freq =
                                    norm_to_freq(((mx - plot_x) / plot_w).clamp(0.0, 1.0));
                                let next_db =
                                    norm_y_to_db(((my - plot_y) / plot_h).clamp(0.0, 1.0));
                                this.shared.update(cx, |state, _| {
                                    let p = state.config.playback_pages.entry(ch).or_default();
                                    p.bands[best].freq_hz = next_freq;
                                    p.bands[best].gain_db = next_db;
                                    "Custom".clone_into(&mut p.active_preset);
                                    state.config.save();
                                });
                                cx.notify();
                            }),
                        )
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.eq_drag_band = None;
                                cx.notify();
                            }),
                        )
                        .child(
                            gpui_kit::canvas(
                                move |bounds, _, _| {
                                    *eq_store.borrow_mut() = bounds;
                                },
                                |_, (), _, _| {},
                            )
                            .absolute()
                            .size_full(),
                        )
                        .child(eq_curve_graph(
                            bands_copy,
                            cfg.eq_enabled,
                            self.eq_drag_band,
                            palette,
                        ))
                })
                .child(band_row),
        );

        // Spatial audio card
        let spatial_on = cfg.spatial_enabled;
        page = page.child(
            card(palette)
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_base()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child("Spatial Audio"),
                        )
                        .child(
                            toggle_switch("spatial-toggle", spatial_on, palette).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.shared.update(cx, |state, _| {
                                        let p = state.config.playback_pages.entry(ch).or_default();
                                        p.spatial_enabled = !p.spatial_enabled;
                                        state.config.save();
                                    });
                                    cx.notify();
                                }),
                            ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(20.0))
                        .child(spatial_ring(spatial_on, cfg.spatial_distance, palette))
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .gap(px(8.0))
                                        .child(
                                            pill_button(
                                                "sp-hp",
                                                "Headphones",
                                                spatial_on
                                                    && cfg.spatial_target
                                                        == SpatialTarget::Headphones,
                                                palette,
                                            )
                                            .on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    if !spatial_on {
                                                        return;
                                                    }
                                                    this.shared.update(cx, |state, _| {
                                                        let p = state
                                                            .config
                                                            .playback_pages
                                                            .entry(ch)
                                                            .or_default();
                                                        p.spatial_target =
                                                            SpatialTarget::Headphones;
                                                        state.config.save();
                                                    });
                                                    cx.notify();
                                                }),
                                            ),
                                        )
                                        .child(
                                            pill_button(
                                                "sp-spk",
                                                "Speakers",
                                                spatial_on
                                                    && cfg.spatial_target
                                                        == SpatialTarget::Speakers,
                                                palette,
                                            )
                                            .on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    if !spatial_on {
                                                        return;
                                                    }
                                                    this.shared.update(cx, |state, _| {
                                                        let p = state
                                                            .config
                                                            .playback_pages
                                                            .entry(ch)
                                                            .or_default();
                                                        p.spatial_target = SpatialTarget::Speakers;
                                                        state.config.save();
                                                    });
                                                    cx.notify();
                                                }),
                                            ),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .text_sm()
                                        .text_color(if spatial_on {
                                            palette.text_secondary
                                        } else {
                                            palette.text_muted
                                        })
                                        .child(format!(
                                            "Immersion: {:.0}%",
                                            cfg.spatial_immersion * 100.0
                                        ))
                                        .child(
                                            div()
                                                .flex()
                                                .gap(px(4.0))
                                                .child(
                                                    pill_button("imm-dn", "-", false, palette)
                                                        .py(px(2.0))
                                                        .px(px(8.0))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                if !spatial_on {
                                                                    return;
                                                                }
                                                                this.shared.update(cx, |s, _| {
                                                                    let p = s
                                                                        .config
                                                                        .playback_pages
                                                                        .entry(ch)
                                                                        .or_default();
                                                                    p.spatial_immersion =
                                                                        (p.spatial_immersion - 0.1)
                                                                            .clamp(0.0, 1.0);
                                                                    s.config.save();
                                                                });
                                                                cx.notify();
                                                            },
                                                        )),
                                                )
                                                .child(
                                                    pill_button("imm-up", "+", false, palette)
                                                        .py(px(2.0))
                                                        .px(px(8.0))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                if !spatial_on {
                                                                    return;
                                                                }
                                                                this.shared.update(cx, |s, _| {
                                                                    let p = s
                                                                        .config
                                                                        .playback_pages
                                                                        .entry(ch)
                                                                        .or_default();
                                                                    p.spatial_immersion =
                                                                        (p.spatial_immersion + 0.1)
                                                                            .clamp(0.0, 1.0);
                                                                    s.config.save();
                                                                });
                                                                cx.notify();
                                                            },
                                                        )),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .text_sm()
                                        .text_color(if spatial_on {
                                            palette.text_secondary
                                        } else {
                                            palette.text_muted
                                        })
                                        .child(format!("Distance: {:.0}%", cfg.spatial_distance))
                                        .child(
                                            div()
                                                .flex()
                                                .gap(px(4.0))
                                                .child(
                                                    pill_button("dist-dn", "-", false, palette)
                                                        .py(px(2.0))
                                                        .px(px(8.0))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                if !spatial_on {
                                                                    return;
                                                                }
                                                                this.shared.update(cx, |s, _| {
                                                                    let p = s
                                                                        .config
                                                                        .playback_pages
                                                                        .entry(ch)
                                                                        .or_default();
                                                                    p.spatial_distance =
                                                                        (p.spatial_distance - 10.0)
                                                                            .clamp(0.0, 100.0);
                                                                    s.config.save();
                                                                });
                                                                cx.notify();
                                                            },
                                                        )),
                                                )
                                                .child(
                                                    pill_button("dist-up", "+", false, palette)
                                                        .py(px(2.0))
                                                        .px(px(8.0))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                if !spatial_on {
                                                                    return;
                                                                }
                                                                this.shared.update(cx, |s, _| {
                                                                    let p = s
                                                                        .config
                                                                        .playback_pages
                                                                        .entry(ch)
                                                                        .or_default();
                                                                    p.spatial_distance =
                                                                        (p.spatial_distance + 10.0)
                                                                            .clamp(0.0, 100.0);
                                                                    s.config.save();
                                                                });
                                                                cx.notify();
                                                            },
                                                        )),
                                                ),
                                        ),
                                ),
                        ),
                ),
        );

        // Volume Boost + Smart Volume cards side by side
        let boost_on = cfg.boost_enabled;
        let smart_on = cfg.smart_vol_enabled;
        page = page.child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .gap(px(12.0))
                .child(
                    card(palette)
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_base()
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(palette.text_primary)
                                        .child("Volume Boost"),
                                )
                                .child(toggle_switch("boost-toggle", boost_on, palette).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.shared.update(cx, |s, _| {
                                            let p = s.config.playback_pages.entry(ch).or_default();
                                            p.boost_enabled = !p.boost_enabled;
                                            s.config.save();
                                        });
                                        cx.notify();
                                    }),
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .text_sm()
                                .text_color(if boost_on {
                                    palette.text_secondary
                                } else {
                                    palette.text_muted
                                })
                                .child(format!("+{:.1} dB", cfg.boost_db))
                                .child(
                                    div()
                                        .flex()
                                        .gap(px(4.0))
                                        .child(
                                            pill_button("boost-dn", "-", false, palette)
                                                .py(px(2.0))
                                                .px(px(8.0))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if !boost_on {
                                                        return;
                                                    }
                                                    this.shared.update(cx, |s, _| {
                                                        let p = s
                                                            .config
                                                            .playback_pages
                                                            .entry(ch)
                                                            .or_default();
                                                        p.boost_db =
                                                            (p.boost_db - 1.0).clamp(0.0, 12.0);
                                                        s.config.save();
                                                    });
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            pill_button("boost-up", "+", false, palette)
                                                .py(px(2.0))
                                                .px(px(8.0))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if !boost_on {
                                                        return;
                                                    }
                                                    this.shared.update(cx, |s, _| {
                                                        let p = s
                                                            .config
                                                            .playback_pages
                                                            .entry(ch)
                                                            .or_default();
                                                        p.boost_db =
                                                            (p.boost_db + 1.0).clamp(0.0, 12.0);
                                                        s.config.save();
                                                    });
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        ),
                )
                .child(
                    card(palette)
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_base()
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(palette.text_primary)
                                        .child("Smart Volume"),
                                )
                                .child(toggle_switch("smart-toggle", smart_on, palette).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.shared.update(cx, |s, _| {
                                            let p = s.config.playback_pages.entry(ch).or_default();
                                            p.smart_vol_enabled = !p.smart_vol_enabled;
                                            s.config.save();
                                        });
                                        cx.notify();
                                    }),
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .text_sm()
                                .text_color(if smart_on {
                                    palette.text_secondary
                                } else {
                                    palette.text_muted
                                })
                                .child(format!("{:.0}%", cfg.smart_vol_level * 100.0))
                                .child(
                                    div()
                                        .flex()
                                        .gap(px(4.0))
                                        .child(
                                            pill_button("smart-dn", "-", false, palette)
                                                .py(px(2.0))
                                                .px(px(8.0))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if !smart_on {
                                                        return;
                                                    }
                                                    this.shared.update(cx, |s, _| {
                                                        let p = s
                                                            .config
                                                            .playback_pages
                                                            .entry(ch)
                                                            .or_default();
                                                        p.smart_vol_level = (p.smart_vol_level
                                                            - 0.1)
                                                            .clamp(0.0, 1.0);
                                                        s.config.save();
                                                    });
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            pill_button("smart-up", "+", false, palette)
                                                .py(px(2.0))
                                                .px(px(8.0))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if !smart_on {
                                                        return;
                                                    }
                                                    this.shared.update(cx, |s, _| {
                                                        let p = s
                                                            .config
                                                            .playback_pages
                                                            .entry(ch)
                                                            .or_default();
                                                        p.smart_vol_level = (p.smart_vol_level
                                                            + 0.1)
                                                            .clamp(0.0, 1.0);
                                                        s.config.save();
                                                    });
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        ),
                ),
        );

        let _ = (db_to_norm_y, freq_to_norm, norm_to_freq, norm_y_to_db);
        page
    }

    fn render_mic_page(&mut self, palette: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let banner = self.render_defaults_banner(palette, cx);
        let (mic, presets, test_active, test_level) = {
            let state = self.shared.read(cx);
            (
                state.config.mic_page.clone(),
                state.config.all_presets_for(ChannelId::Mic),
                state.mic_test_active,
                state.mic_test_level,
            )
        };

        let mut preset_row = div().flex().flex_row().flex_wrap().gap(px(8.0));
        for (pi, preset) in presets.iter().enumerate() {
            let active = preset.name == mic.active_preset;
            let p_clone = preset.clone();
            preset_row = preset_row.child(
                pill_button(("mic-preset", pi), &preset.name, active, palette).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.shared.update(cx, |s, _| {
                            if let Some(m) = &p_clone.mic {
                                s.config.mic_page = m.clone();
                                s.config.mic_page.active_preset = p_clone.name.clone();
                                s.config.save();
                            }
                        });
                        cx.notify();
                    }),
                ),
            );
        }

        let mut page = div()
            .id("mic-scroll")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .px(px(PAGE_PAD_X))
            .py(px(PAGE_PAD_Y))
            .gap(px(14.0))
            .child(
                div()
                    .text_2xl()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(palette.text_primary)
                    .child("Mic"),
            );

        if let Some(b) = banner {
            page = page.child(b);
        }

        page = page
            .child(
                card(palette)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("Presets"),
                    )
                    .child(preset_row),
            )
            .child(
                card(palette)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child("Noise Cancellation"),
                            )
                            .child(
                                toggle_switch("nc-toggle", mic.nc_enabled, palette).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.shared.update(cx, |s, _| {
                                            s.config.mic_page.nc_enabled =
                                                !s.config.mic_page.nc_enabled;
                                            s.config.save();
                                        });
                                        cx.notify();
                                    }),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .text_sm()
                            .text_color(if mic.nc_enabled {
                                palette.text_secondary
                            } else {
                                palette.text_muted
                            })
                            .child(format!("Strength: {:.0}%", mic.nc_strength * 100.0))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(4.0))
                                    .child(
                                        pill_button("nc-dn", "-", false, palette)
                                            .py(px(2.0))
                                            .px(px(8.0))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.shared.update(cx, |s, _| {
                                                    if !s.config.mic_page.nc_enabled {
                                                        return;
                                                    }
                                                    s.config.mic_page.nc_strength =
                                                        (s.config.mic_page.nc_strength - 0.1)
                                                            .clamp(0.0, 1.0);
                                                    s.config.save();
                                                });
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        pill_button("nc-up", "+", false, palette)
                                            .py(px(2.0))
                                            .px(px(8.0))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.shared.update(cx, |s, _| {
                                                    if !s.config.mic_page.nc_enabled {
                                                        return;
                                                    }
                                                    s.config.mic_page.nc_strength =
                                                        (s.config.mic_page.nc_strength + 0.1)
                                                            .clamp(0.0, 1.0);
                                                    s.config.save();
                                                });
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    ),
            )
            .child(
                card(palette)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child("Noise Gate"),
                            )
                            .child(
                                toggle_switch("gate-toggle", mic.gate_enabled, palette).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.shared.update(cx, |s, _| {
                                            s.config.mic_page.gate_enabled =
                                                !s.config.mic_page.gate_enabled;
                                            s.config.save();
                                        });
                                        cx.notify();
                                    }),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .text_sm()
                            .text_color(if mic.gate_enabled {
                                palette.text_secondary
                            } else {
                                palette.text_muted
                            })
                            .child(format!("Threshold: {:.0} dB", mic.gate_threshold_db))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(4.0))
                                    .child(
                                        pill_button("gate-dn", "-", false, palette)
                                            .py(px(2.0))
                                            .px(px(8.0))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.shared.update(cx, |s, _| {
                                                    if !s.config.mic_page.gate_enabled {
                                                        return;
                                                    }
                                                    s.config.mic_page.gate_threshold_db =
                                                        (s.config.mic_page.gate_threshold_db - 2.0)
                                                            .clamp(-80.0, -10.0);
                                                    s.config.save();
                                                });
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        pill_button("gate-up", "+", false, palette)
                                            .py(px(2.0))
                                            .px(px(8.0))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.shared.update(cx, |s, _| {
                                                    if !s.config.mic_page.gate_enabled {
                                                        return;
                                                    }
                                                    s.config.mic_page.gate_threshold_db =
                                                        (s.config.mic_page.gate_threshold_db + 2.0)
                                                            .clamp(-80.0, -10.0);
                                                    s.config.save();
                                                });
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    ),
            )
            .child(
                card(palette)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child("Compressor"),
                            )
                            .child(
                                toggle_switch("comp-toggle", mic.compressor_enabled, palette)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.shared.update(cx, |s, _| {
                                            s.config.mic_page.compressor_enabled =
                                                !s.config.mic_page.compressor_enabled;
                                            s.config.save();
                                        });
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .text_sm()
                            .text_color(if mic.compressor_enabled {
                                palette.text_secondary
                            } else {
                                palette.text_muted
                            })
                            .child(format!("Level: {:.0}%", mic.compressor_level * 100.0))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(4.0))
                                    .child(
                                        pill_button("comp-dn", "-", false, palette)
                                            .py(px(2.0))
                                            .px(px(8.0))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.shared.update(cx, |s, _| {
                                                    if !s.config.mic_page.compressor_enabled {
                                                        return;
                                                    }
                                                    s.config.mic_page.compressor_level =
                                                        (s.config.mic_page.compressor_level - 0.1)
                                                            .clamp(0.0, 1.0);
                                                    s.config.save();
                                                });
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        pill_button("comp-up", "+", false, palette)
                                            .py(px(2.0))
                                            .px(px(8.0))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.shared.update(cx, |s, _| {
                                                    if !s.config.mic_page.compressor_enabled {
                                                        return;
                                                    }
                                                    s.config.mic_page.compressor_level =
                                                        (s.config.mic_page.compressor_level + 0.1)
                                                            .clamp(0.0, 1.0);
                                                    s.config.save();
                                                });
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    ),
            )
            .child(
                card(palette)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child("Mic Test"),
                            )
                            .child(
                                pill_button(
                                    "mic-test-btn",
                                    if test_active {
                                        "Stop test"
                                    } else {
                                        "Start mic test"
                                    },
                                    test_active,
                                    palette,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.shared.update(cx, |s, _| {
                                            s.mic_test_active = !s.mic_test_active;
                                            if !s.mic_test_active {
                                                s.mic_test_level = 0.0;
                                            }
                                        });
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(10.0))
                            .rounded(px(5.0))
                            .bg(palette.meter_track)
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(px((test_level.clamp(0.0, 1.0) * 400.0).max(0.0)))
                                    .bg(palette.accent),
                            ),
                    ),
            );

        page
    }

    fn render_settings_page(
        &mut self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (cfg, update_status, sys_accent) = {
            let s = self.shared.read(cx);
            (s.config.clone(), s.update_status.clone(), s.system_accent)
        };

        let mut theme_row = div().flex().flex_row().gap(px(8.0));
        for (i, mode) in ThemeMode::ALL.iter().enumerate() {
            let m = *mode;
            theme_row = theme_row.child(
                pill_button(("theme-mode", i), m.label(), cfg.theme_mode == m, palette).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.shared.update(cx, |s, _| {
                            s.config.theme_mode = m;
                            s.config.save();
                        });
                        cx.notify();
                    }),
                ),
            );
        }

        let mut mat_row = div().flex().flex_row().gap(px(8.0));
        for (i, mat) in MaterialKind::ALL.iter().enumerate() {
            let m = *mat;
            mat_row = mat_row.child(
                pill_button(("mat-kind", i), m.label(), cfg.material == m, palette).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.shared.update(cx, |s, _| {
                            s.config.material = m;
                            s.config.save();
                        });
                        cx.notify();
                    }),
                ),
            );
        }

        let mut swatches = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(8.0))
            .items_center();
        for (i, (name, rgb)) in ACCENT_PRESETS.iter().enumerate() {
            let selected = !cfg.use_system_accent && cfg.accent_rgb == *rgb;
            let rgb_copy = *rgb;
            let sw_color: Hsla = crate::theme::rgb_to_hsla(*rgb);
            swatches = swatches.child(
                div()
                    .id(("accent-swatch", i))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(CONTROL_RADIUS))
                    .bg(if selected {
                        palette.accent_soft
                    } else {
                        palette.control_bg
                    })
                    .border_1()
                    .border_color(if selected {
                        palette.accent
                    } else {
                        palette.border
                    })
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.hex_input = format_hex(rgb_copy);
                        this.shared.update(cx, |s, _| {
                            s.config.use_system_accent = false;
                            s.config.accent_rgb = rgb_copy;
                            s.config.save();
                            if let Some(tray) = s.tray.as_ref() {
                                tray.update_icon(rgb_copy);
                            }
                        });
                        cx.notify();
                    }))
                    .child(div().w(px(14.0)).h(px(14.0)).rounded(px(7.0)).bg(sw_color))
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.text_primary)
                            .child(*name),
                    ),
            );
        }

        if let Some(sys_rgb) = sys_accent {
            swatches = swatches.child(
                pill_button("accent-system", "System", cfg.use_system_accent, palette).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.shared.update(cx, |s, _| {
                            s.config.use_system_accent = true;
                            s.config.save();
                            if let Some(tray) = s.tray.as_ref() {
                                tray.update_icon(sys_rgb);
                            }
                        });
                        cx.notify();
                    }),
                ),
            );
        }

        let mut channel_row = div().flex().flex_row().gap(px(8.0));
        for (i, ch) in UpdateChannel::ALL.iter().enumerate() {
            let c = *ch;
            let short = match c {
                UpdateChannel::Development => "Development",
                UpdateChannel::Beta => "Beta",
                UpdateChannel::Stable => "Stable",
            };
            channel_row = channel_row.child(
                pill_button(("upd-ch", i), short, cfg.update_channel == c, palette).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.shared.update(cx, |s, _| {
                            s.config.update_channel = c;
                            s.config.save();
                        });
                        cx.notify();
                    }),
                ),
            );
        }

        let update_label = match &update_status {
            UpdateStatus::Idle => "Ready to check for updates.".to_owned(),
            UpdateStatus::Checking => "Checking GitHub Releases...".to_owned(),
            UpdateStatus::UpToDate => format!("Up to date (v{}).", env!("CARGO_PKG_VERSION")),
            UpdateStatus::Available(u) => format!("Update available: {} ({})", u.tag_name, u.title),
            UpdateStatus::Error(err) => format!("Update error: {err}"),
        };

        div()
            .id("settings-scroll")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .px(px(PAGE_PAD_X))
            .py(px(PAGE_PAD_Y))
            .gap(px(14.0))
            .child(
                div()
                    .text_2xl()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(palette.text_primary)
                    .child("Settings"),
            )
            // Appearance card
            .child(
                card(palette)
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .text_base()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("Appearance"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(palette.text_secondary)
                                    .child("Theme"),
                            )
                            .child(theme_row),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(palette.text_secondary)
                                    .child("Material"),
                            )
                            .child(mat_row),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(palette.text_secondary)
                                            .child("Accent color"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .w(px(16.0))
                                                    .h(px(16.0))
                                                    .rounded(px(4.0))
                                                    .bg(palette.accent),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(palette.text_secondary)
                                                    .child(self.hex_input.clone()),
                                            ),
                                    ),
                            )
                            .child(swatches),
                    ),
            )
            // Startup & Tray card
            .child(
                card(palette)
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .text_base()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("Startup & System Tray"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(palette.text_secondary)
                                    .child("Start with Windows"),
                            )
                            .child(
                                toggle_switch("sw-autostart", cfg.start_with_windows, palette)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.shared.update(cx, |s, _| {
                                            let next = !s.config.start_with_windows;
                                            if set_autostart_enabled(next).is_ok() {
                                                s.config.start_with_windows = next;
                                                s.config.save();
                                            }
                                        });
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(palette.text_secondary)
                                    .child("Start in background"),
                            )
                            .child(
                                toggle_switch("sw-bg", cfg.start_in_background, palette).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.shared.update(cx, |s, _| {
                                            s.config.start_in_background =
                                                !s.config.start_in_background;
                                            s.config.save();
                                        });
                                        cx.notify();
                                    }),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(palette.text_secondary)
                                    .child("Minimize to tray on close"),
                            )
                            .child(
                                toggle_switch("sw-tray", cfg.minimize_to_tray, palette).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.shared.update(cx, |s, _| {
                                            s.config.minimize_to_tray = !s.config.minimize_to_tray;
                                            s.config.save();
                                        });
                                        cx.notify();
                                    }),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.text_muted)
                            .child("Single instance protection is active."),
                    ),
            )
            // Updates card
            .child(
                card(palette)
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child("Updates"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.text_muted)
                                    .child(format!("Version {}", env!("CARGO_PKG_VERSION"))),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(palette.text_secondary)
                                    .child("Channel"),
                            )
                            .child(channel_row),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(palette.text_secondary)
                                    .child("Auto-check on startup"),
                            )
                            .child(
                                toggle_switch("sw-autoupd", cfg.auto_check_updates, palette)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.shared.update(cx, |s, _| {
                                            s.config.auto_check_updates =
                                                !s.config.auto_check_updates;
                                            s.config.save();
                                        });
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex_1()
                                    .text_sm()
                                    .text_color(palette.text_secondary)
                                    .child(update_label),
                            )
                            .child(
                                pill_button("check-updates", "Check now", true, palette).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        let ch = this.shared.read(cx).config.update_channel;
                                        this.shared.update(cx, |s, _| {
                                            s.update_status = UpdateStatus::Checking;
                                        });
                                        let shared_clone = this.shared.clone();
                                        cx.spawn(async move |_, cx| {
                                            let res = cx
                                                .background_executor()
                                                .spawn(async move {
                                                    rustmix_updater::check_for_update(
                                                        env!("CARGO_PKG_VERSION"),
                                                        ch,
                                                    )
                                                })
                                                .await;
                                            let () = shared_clone.update(cx, |s, cx| {
                                                s.update_status = match res {
                                                    Ok(Some(u)) => UpdateStatus::Available(u),
                                                    Ok(None) => UpdateStatus::UpToDate,
                                                    Err(e) => UpdateStatus::Error(e.to_string()),
                                                };
                                                cx.notify();
                                            });
                                        })
                                        .detach();
                                        cx.notify();
                                    }),
                                ),
                            ),
                    ),
            )
    }
}

impl Render for MainView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.shared.read(cx).palette();
        let material = self.shared.read(cx).config.material;
        if self.last_material != Some((palette.dark, material)) {
            self.last_material = Some((palette.dark, material));
            let bg_appearance = match material {
                MaterialKind::Mica | MaterialKind::Acrylic => WindowBackgroundAppearance::Blurred,
                MaterialKind::Opaque => WindowBackgroundAppearance::Opaque,
            };
            window.set_background_appearance(bg_appearance);
            apply_dwm_backdrop(palette.dark, material);
        }

        let content: gpui_kit::AnyElement = match self.page {
            Page::Mixer => self.render_mixer_page(palette, cx).into_any_element(),
            Page::Channel(ChannelId::Mic) => self.render_mic_page(palette, cx).into_any_element(),
            Page::Channel(ch) => self
                .render_playback_channel_page(ch, palette, cx)
                .into_any_element(),
            Page::Settings => self.render_settings_page(palette, cx).into_any_element(),
        };

        let _ = (
            SharedString::from(""),
            parse_hex_color("#000000"),
            &self.preset_name_input,
            &self.active_slider_id,
            point(px(0.0), px(0.0)),
            HashMap::<String, String>::new(),
        );

        div()
            .id("root")
            .key_context("RustMixMain")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .bg(palette.window_bg)
            .text_color(palette.text_primary)
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if let Some(ch_id) = this.fader_drag {
                    let b = this.fader_bounds.borrow()[channel_idx(ch_id)];
                    let h = f32::from(b.size.height);
                    if h > 1.0 {
                        let rel = (f32::from(b.origin.y) + h - f32::from(ev.position.y)) / h;
                        let next = rel.clamp(0.0, 1.0) * MAX_VOLUME;
                        this.shared.update(cx, |s, _| {
                            s.set_channel_volume_fast(ch_id, next);
                        });
                        cx.notify();
                    }
                } else if let Some(band_idx) = this.eq_drag_band
                    && let Page::Channel(ch) = this.page
                    && !matches!(ch, ChannelId::Master | ChannelId::Mic)
                {
                    let b = *this.eq_bounds.borrow();
                    let plot_x = f32::from(b.origin.x) + 12.0;
                    let plot_y = f32::from(b.origin.y) + 12.0;
                    let plot_w = (f32::from(b.size.width) - 24.0).max(1.0);
                    let plot_h = (f32::from(b.size.height) - 30.0).max(1.0);
                    let next_freq = norm_to_freq(
                        ((f32::from(ev.position.x) - plot_x) / plot_w).clamp(0.0, 1.0),
                    );
                    let next_db = norm_y_to_db(
                        ((f32::from(ev.position.y) - plot_y) / plot_h).clamp(0.0, 1.0),
                    );
                    this.shared.update(cx, |s, _| {
                        let p = s.config.playback_pages.entry(ch).or_default();
                        p.bands[band_idx].freq_hz = next_freq;
                        p.bands[band_idx].gain_db = next_db;
                        "Custom".clone_into(&mut p.active_preset);
                        s.dsp_handle.sync_from_config(&s.config);
                        s.config_dirty = true;
                    });
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.fader_drag.is_some() || this.eq_drag_band.is_some() {
                        this.fader_drag = None;
                        this.eq_drag_band = None;
                        this.shared.update(cx, |s, _| {
                            s.flush_config();
                        });
                        cx.notify();
                    }
                }),
            )
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let key = ev.keystroke.key.as_str();
                if key == "escape" {
                    this.drag_app = None;
                    this.editing_pct = None;
                    this.open_device_dropdown = None;
                    this.eq_drag_band = None;
                    cx.notify();
                } else if this.editing_pct.is_some() {
                    if key == "enter" {
                        this.commit_pct_edit(cx);
                    } else if key == "backspace" {
                        this.pct_input.pop();
                        cx.notify();
                    } else if let Some(ch) = ev.keystroke.key_char.as_deref()
                        && ch.chars().all(|c| c.is_ascii_digit())
                        && this.pct_input.len() < 3
                    {
                        this.pct_input.push_str(ch);
                        cx.notify();
                    }
                }
            }))
            .child(
                // Integrated custom titlebar inside the window (transparent over Mica, drag + min/max/close)
                div()
                    .id("custom-titlebar")
                    .w_full()
                    .h(px(38.0))
                    .flex_shrink_0()
                    .bg(with_alpha(palette.nav_bg, 0.72))
                    .border_b_1()
                    .border_color(palette.border_subtle)
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .pl(px(14.0))
                    .child(
                        div()
                            .id("titlebar-drag")
                            .flex_1()
                            .h_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .on_mouse_down(MouseButton::Left, |ev, window, _| {
                                if ev.click_count >= 2 {
                                    window.zoom_window();
                                } else {
                                    start_native_window_drag();
                                }
                            })
                            .child(logo_mark(18.0, palette))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui_kit::FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child("RustMix"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .h_full()
                            .items_center()
                            .child(
                                div()
                                    .id("win-min")
                                    .w(px(46.0))
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(palette.control_hover))
                                    .on_click(|_, window, _| window.minimize_window())
                                    .child(lucide_icon(
                                        "icons/minus.svg",
                                        14.0,
                                        palette.text_secondary,
                                    )),
                            )
                            .child(
                                div()
                                    .id("win-max")
                                    .w(px(46.0))
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(palette.control_hover))
                                    .on_click(|_, window, _| window.zoom_window())
                                    .child(lucide_icon(
                                        "icons/square.svg",
                                        12.0,
                                        palette.text_secondary,
                                    )),
                            )
                            .child(
                                div()
                                    .id("win-close")
                                    .w(px(46.0))
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(gpui_kit::rgb(0x00C4_2B1C)))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(t) = this.shared.read(cx).tray.as_ref() {
                                            t.shutdown();
                                        }
                                        cx.quit();
                                    }))
                                    .child(lucide_icon("icons/x.svg", 14.0, palette.text_primary)),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .min_h(px(0.0))
                    .flex()
                    .flex_row()
                    .overflow_hidden()
                    .child(self.render_nav(palette, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .h_full()
                            .overflow_hidden()
                            .child(content),
                    ),
            )
    }
}

impl Render for FlyoutView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !window.is_window_active() {
            window.remove_window();
        }
        let state = self.shared.read(cx);
        let palette = state.palette();
        let vols: [f32; 6] = ALL_CHANNELS.map(|id| state.config.volume(id));
        let mutes: [bool; 6] = ALL_CHANNELS.map(|id| state.config.muted(id));

        let mut rows = div().flex().flex_col().gap(px(8.0)).w_full();
        for (i, ch) in ALL_CHANNELS.iter().enumerate() {
            let ch_id = *ch;
            let vol = vols[i];
            let muted = mutes[i];
            let fill_w = (vol / MAX_VOLUME).clamp(0.0, 1.0) * 140.0;
            rows = rows.child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .w(px(58.0))
                            .text_sm()
                            .text_color(palette.text_primary)
                            .child(channel_label(ch_id)),
                    )
                    .child(
                        div()
                            .relative()
                            .w(px(140.0))
                            .h(px(6.0))
                            .rounded(px(3.0))
                            .bg(palette.meter_track)
                            .overflow_hidden()
                            .child(div().h_full().w(px(fill_w)).bg(if muted {
                                palette.text_muted
                            } else {
                                palette.accent
                            })),
                    )
                    .child(
                        div()
                            .w(px(40.0))
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .flex()
                            .justify_end()
                            .child(format!("{:.0}%", vol * 100.0)),
                    )
                    .child(
                        pill_button(
                            ("fly-mute", i),
                            if muted { "Off" } else { "On" },
                            !muted,
                            palette,
                        )
                        .px(px(8.0))
                        .py(px(2.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.shared.update(cx, |s, _| {
                                s.toggle_mute(ch_id);
                            });
                            cx.notify();
                        })),
                    ),
            );
        }

        div()
            .id("flyout-root")
            .track_focus(&self.focus_handle)
            .size_full()
            .rounded(px(12.0))
            .bg(palette.flyout_bg)
            .border_1()
            .border_color(palette.border)
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .on_key_down(cx.listener(|_, ev: &KeyDownEvent, window, _| {
                if ev.keystroke.key == "escape" {
                    window.remove_window();
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(logo_mark(20.0, palette))
                    .child(
                        div()
                            .text_base()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("RustMix Quick Mixer"),
                    ),
            )
            .child(rows)
    }
}

fn main() {
    let _single_instance = match acquire_single_instance() {
        Some(g) => g,
        None => return,
    };

    let startup_t0 = Instant::now();
    let config = GpuiConfig::load();
    let bg_arg = std::env::args().any(|a| a == "--background");
    let start_hidden = bg_arg;
    let system_dark = read_system_dark_mode();
    let system_accent = read_system_accent_rgb();
    let initial_accent = if config.use_system_accent {
        system_accent.unwrap_or(config.accent_rgb)
    } else {
        config.accent_rgb
    };
    let tray = spawn_tray(initial_accent);
    let dsp_handle = LiveDspHandle::from_config(&config);
    let virtual_host = start_virtual_host(
        &config.volumes,
        &config.mutes,
        config.chat_mix,
        config
            .selected_devices
            .get(&ChannelId::Master)
            .map(String::as_str),
        config
            .selected_devices
            .get(&ChannelId::Mic)
            .map(String::as_str),
        dsp_handle.clone(),
    )
    .ok();
    let audio = spawn_wasapi().ok();

    let mut live = LiveAudioState::new();
    if let Some(a) = audio.as_ref() {
        if let Ok(devs) = a.list_devices() {
            live.devices = devs;
        }
        if let Ok(cap) = a.list_capture_devices() {
            live.capture_devices = cap;
        }
        if let Ok(def) = a.check_rustmix_defaults() {
            live.defaults = def;
        }
    }

    let _elapsed = startup_t0.elapsed();

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            let shared = cx.new(|_| SharedAppState {
                config,
                audio,
                virtual_host,
                dsp_handle,
                config_dirty: false,
                live,
                meters: [MeterState::default(); 6],
                last_frame: Instant::now(),
                icon_cache: AppIconCache::default(),
                tray: Some(tray),
                system_dark,
                system_accent,
                update_status: UpdateStatus::Idle,
                mic_test_active: false,
                mic_test_level: 0.0,
                banner_note: None,
            });

            // Immediately apply saved gains (ramped from 0) before UI paints.
            shared.read(cx).apply_all_gains();

            let bounds = Bounds::centered(None, size(px(1280.0), px(760.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(1060.0), px(620.0))),
                titlebar: None,
                window_decorations: Some(gpui_kit::WindowDecorations::Client),
                window_background: WindowBackgroundAppearance::Blurred,
                show: !start_hidden,
                ..Default::default()
            };

            let shared_ref = Arc::new(shared);
            let shared_for_win = (*shared_ref).clone();
            gpui_kit::open_window(options, cx, move |window, cx| {
                let view = cx.new(|cx| MainView::new(shared_for_win, cx));
                let fh = view.read(cx).focus_handle.clone();
                fh.focus(window, cx);
                set_main_window_icon(initial_accent);
                view
            })
            .detach_and_log_err(cx);

            let _ = (channel_idx, normalize_app_key);
        });
}
