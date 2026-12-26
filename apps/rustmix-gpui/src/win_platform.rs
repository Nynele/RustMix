use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    ToggleFlyout,
    OpenMain,
    Quit,
}

#[derive(Clone, Copy, Debug)]
pub enum TrayCommand {
    UpdateIcon([u8; 3]),
    Exit,
}

/// Handle to the native Windows system tray thread.
pub struct TrayHandle {
    pub events: Receiver<TrayEvent>,
    cmd_tx: Sender<TrayCommand>,
}

impl TrayHandle {
    pub fn update_icon(&self, accent_rgb: [u8; 3]) {
        let _ = self.cmd_tx.send(TrayCommand::UpdateIcon(accent_rgb));
    }

    pub fn shutdown(&self) {
        let _ = self.cmd_tx.send(TrayCommand::Exit);
    }
}

/// Guard holding the single-instance mutex for the lifetime of the process.
pub struct SingleInstanceGuard {
    #[cfg(windows)]
    handle: isize,
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        #[allow(unsafe_code)]
        unsafe {
            if self.handle != 0 {
                let _ = windows::Win32::Foundation::CloseHandle(
                    windows::Win32::Foundation::HANDLE(self.handle as *mut _),
                );
            }
        }
    }
}

/// In-memory cache of app icons extracted from `.exe` paths as cached PNG file paths.
#[derive(Default)]
pub struct AppIconCache {
    path_by_exe: HashMap<String, Option<PathBuf>>,
}

impl AppIconCache {
    pub fn get_or_extract_path(&mut self, exe_path: &str) -> Option<PathBuf> {
        if exe_path.is_empty() {
            return None;
        }
        let key = exe_path.to_ascii_lowercase();
        let entry = self.path_by_exe.entry(key.clone()).or_insert_with(|| {
            let png = extract_exe_icon_png(exe_path)?;
            let dir = std::env::temp_dir().join("rustmix-gpui-icons");
            let _ = std::fs::create_dir_all(&dir);
            let safe: String = key
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect();
            let path = dir.join(format!("{safe}.png"));
            std::fs::write(&path, png).ok()?;
            Some(path)
        });
        entry.clone()
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod win_impl {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::thread;

    use windows::Win32::Foundation::{
        COLORREF, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM,
    };
    use windows::Win32::Graphics::Dwm::{
        DWM_SYSTEMBACKDROP_TYPE, DWMSBT_AUTO, DWMSBT_MAINWINDOW, DWMSBT_NONE,
        DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
        DwmSetWindowAttribute,
    };
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, REG_SZ, RegCloseKey, RegDeleteValueW,
        RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    };
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::Controls::MARGINS;
    use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
    use windows::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
        SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW, Shell_NotifyIconW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
        DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, FindWindowW, GetCursorPos,
        GetIconInfo, HICON, HTCAPTION, ICON_BIG, ICON_SMALL, ICONINFO, IDC_ARROW, LoadCursorW,
        MF_STRING, MSG, PM_REMOVE, PeekMessageW, PostQuitMessage, RegisterClassW, SendMessageW,
        SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TrackPopupMenu,
        TranslateMessage, WM_APP, WM_LBUTTONUP, WM_NCLBUTTONDOWN, WM_RBUTTONUP, WM_SETICON,
        WNDCLASSW, WS_EX_TOOLWINDOW, WS_OVERLAPPEDWINDOW,
    };
    use windows::core::{PCWSTR, w};

    use super::{SingleInstanceGuard, TrayCommand, TrayEvent, TrayHandle};
    use crate::logo::render_logo_rgba;

    const WM_TRAYICON: u32 = WM_APP + 1;
    const MENU_OPEN: usize = 1001;
    const MENU_FLYOUT: usize = 1002;
    const MENU_QUIT: usize = 1003;

    fn wide_null(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub fn acquire_single_instance() -> Option<SingleInstanceGuard> {
        let name = wide_null(r"Local\RustMix-GPUI-SingleInstance");
        unsafe {
            let handle = CreateMutexW(None, false, PCWSTR(name.as_ptr())).ok()?;
            if windows::Win32::Foundation::GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = windows::Win32::Foundation::CloseHandle(handle);
                return None;
            }
            Some(SingleInstanceGuard {
                handle: handle.0 as isize,
            })
        }
    }

    pub fn read_system_dark_mode() -> bool {
        let subkey = wide_null(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
        let value_name = wide_null("AppsUseLightTheme");
        unsafe {
            let mut hkey = windows::Win32::System::Registry::HKEY::default();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                Some(0),
                KEY_READ,
                &raw mut hkey,
            )
            .is_err()
            {
                return true;
            }
            let mut data: u32 = 0;
            let mut data_len = std::mem::size_of::<u32>() as u32;
            let mut kind = REG_DWORD;
            let res = RegQueryValueExW(
                hkey,
                PCWSTR(value_name.as_ptr()),
                None,
                Some(&raw mut kind),
                Some((&raw mut data).cast()),
                Some(&raw mut data_len),
            );
            let _ = RegCloseKey(hkey);
            if res.is_ok() { data == 0 } else { true }
        }
    }

    pub fn read_system_accent_rgb() -> Option<[u8; 3]> {
        let subkey = wide_null(r"Software\Microsoft\Windows\DWM");
        let value_name = wide_null("ColorizationColor");
        unsafe {
            let mut hkey = windows::Win32::System::Registry::HKEY::default();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                Some(0),
                KEY_READ,
                &raw mut hkey,
            )
            .is_err()
            {
                return None;
            }
            let mut data: u32 = 0;
            let mut data_len = std::mem::size_of::<u32>() as u32;
            let mut kind = REG_DWORD;
            let res = RegQueryValueExW(
                hkey,
                PCWSTR(value_name.as_ptr()),
                None,
                Some(&raw mut kind),
                Some((&raw mut data).cast()),
                Some(&raw mut data_len),
            );
            let _ = RegCloseKey(hkey);
            if res.is_ok() {
                let r = ((data >> 16) & 0xFF) as u8;
                let g = ((data >> 8) & 0xFF) as u8;
                let b = (data & 0xFF) as u8;
                Some([r, g, b])
            } else {
                None
            }
        }
    }

    pub fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
        let subkey = wide_null(r"Software\Microsoft\Windows\CurrentVersion\Run");
        let value_name = wide_null("RustMix");
        unsafe {
            let mut hkey = windows::Win32::System::Registry::HKEY::default();
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                Some(0),
                KEY_WRITE,
                &raw mut hkey,
            )
            .ok()
            .map_err(|e| format!("open Run key: {e}"))?;
            let result = if enabled {
                let exe = std::env::current_exe().map_err(|e| e.to_string())?;
                let cmd = format!("\"{}\" --background", exe.display());
                let wide = wide_null(&cmd);
                let bytes = std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2);
                RegSetValueExW(
                    hkey,
                    PCWSTR(value_name.as_ptr()),
                    Some(0),
                    REG_SZ,
                    Some(bytes),
                )
                .ok()
                .map_err(|e| format!("set Run value: {e}"))
            } else {
                let _ = RegDeleteValueW(hkey, PCWSTR(value_name.as_ptr()));
                Ok(())
            };
            let _ = RegCloseKey(hkey);
            result
        }
    }

    fn create_hicon_from_rgba(size: u32, rgba: &[u8]) -> Option<HICON> {
        unsafe {
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: size as i32,
                    biHeight: -(size as i32), // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let hdc = GetDC(None);
            let hbm_color = CreateDIBSection(
                Some(hdc),
                &raw const bmi,
                DIB_RGB_COLORS,
                &raw mut bits,
                None,
                0,
            );
            let _ = ReleaseDC(None, hdc);
            let Ok(hbm_color) = hbm_color else {
                return None;
            };
            if !bits.is_null() {
                let dst = std::slice::from_raw_parts_mut(bits.cast::<u8>(), rgba.len());
                // Convert RGBA -> BGRA
                for i in (0..rgba.len()).step_by(4) {
                    dst[i] = rgba[i + 2];
                    dst[i + 1] = rgba[i + 1];
                    dst[i + 2] = rgba[i];
                    dst[i + 3] = rgba[i + 3];
                }
            }
            let hbm_mask =
                windows::Win32::Graphics::Gdi::CreateBitmap(size as i32, size as i32, 1, 1, None);
            let icon_info = ICONINFO {
                fIcon: true.into(),
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: hbm_mask,
                hbmColor: hbm_color,
            };
            let icon = CreateIconIndirect(&raw const icon_info).ok();
            let _ = DeleteObject(hbm_color.into());
            let _ = DeleteObject(hbm_mask.into());
            icon
        }
    }

    pub fn extract_exe_icon_png(exe_path: &str) -> Option<Vec<u8>> {
        let wide = wide_null(exe_path);
        unsafe {
            let mut shfi = SHFILEINFOW::default();
            let ret = SHGetFileInfoW(
                PCWSTR(wide.as_ptr()),
                Default::default(),
                Some(&raw mut shfi),
                std::mem::size_of::<SHFILEINFOW>() as u32,
                SHGFI_ICON | SHGFI_LARGEICON,
            );
            if ret == 0 || shfi.hIcon.is_invalid() {
                return None;
            }
            let hicon = shfi.hIcon;
            let mut info = ICONINFO::default();
            if GetIconInfo(hicon, &raw mut info).is_err() {
                let _ = DestroyIcon(hicon);
                return None;
            }

            let size = 32_u32;
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: size as i32,
                    biHeight: -(size as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bgra = vec![0u8; (size * size * 4) as usize];
            let hdc_screen = GetDC(None);
            let hdc_mem = CreateCompatibleDC(Some(hdc_screen));
            let old = SelectObject(hdc_mem, info.hbmColor.into());
            let mut bmi_mut = bmi;
            let lines = GetDIBits(
                hdc_mem,
                info.hbmColor,
                0,
                size,
                Some(bgra.as_mut_ptr().cast()),
                &raw mut bmi_mut,
                DIB_RGB_COLORS,
            );
            SelectObject(hdc_mem, old);
            let _ = DeleteDC(hdc_mem);
            let _ = ReleaseDC(None, hdc_screen);
            if !info.hbmColor.is_invalid() {
                let _ = DeleteObject(info.hbmColor.into());
            }
            if !info.hbmMask.is_invalid() {
                let _ = DeleteObject(info.hbmMask.into());
            }
            let _ = DestroyIcon(hicon);
            if lines == 0 {
                return None;
            }
            // BGRA -> RGBA
            let mut rgba = vec![0u8; bgra.len()];
            for i in (0..bgra.len()).step_by(4) {
                rgba[i] = bgra[i + 2];
                rgba[i + 1] = bgra[i + 1];
                rgba[i + 2] = bgra[i];
                rgba[i + 3] = bgra[i + 3];
            }
            let img = image::RgbaImage::from_raw(size, size, rgba)?;
            let mut png_bytes = Vec::new();
            let mut cursor = std::io::Cursor::new(&mut png_bytes);
            img.write_to(&mut cursor, image::ImageFormat::Png).ok()?;
            Some(png_bytes)
        }
    }

    thread_local! {
        static TRAY_SENDER: std::cell::RefCell<Option<Sender<TrayEvent>>> = const { std::cell::RefCell::new(None) };
    }

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_TRAYICON {
            let ev = (lparam.0 & 0xFFFF) as u32;
            match ev {
                WM_LBUTTONUP => {
                    TRAY_SENDER.with(|cell| {
                        if let Some(tx) = cell.borrow().as_ref() {
                            let _ = tx.send(TrayEvent::ToggleFlyout);
                        }
                    });
                    return LRESULT(0);
                }
                WM_RBUTTONUP => {
                    unsafe {
                        let Ok(menu) = CreatePopupMenu() else {
                            return LRESULT(0);
                        };
                        let _ = AppendMenuW(menu, MF_STRING, MENU_OPEN, w!("Open RustMix"));
                        let _ = AppendMenuW(menu, MF_STRING, MENU_FLYOUT, w!("Quick mixer"));
                        let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, w!("Quit"));
                        let mut pt = POINT::default();
                        let _ = GetCursorPos(&raw mut pt);
                        let _ = SetForegroundWindow(hwnd);
                        let cmd = TrackPopupMenu(
                            menu,
                            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD,
                            pt.x,
                            pt.y,
                            Some(0),
                            hwnd,
                            None,
                        );
                        let _ = DestroyMenu(menu);
                        TRAY_SENDER.with(|cell| {
                            if let Some(tx) = cell.borrow().as_ref() {
                                match cmd.0 as usize {
                                    MENU_OPEN => {
                                        let _ = tx.send(TrayEvent::OpenMain);
                                    }
                                    MENU_FLYOUT => {
                                        let _ = tx.send(TrayEvent::ToggleFlyout);
                                    }
                                    MENU_QUIT => {
                                        let _ = tx.send(TrayEvent::Quit);
                                    }
                                    _ => {}
                                }
                            }
                        });
                    }
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    pub fn set_main_window_icon(accent_rgb: [u8; 3]) {
        unsafe {
            if let Ok(hwnd) = FindWindowW(None, w!("RustMix"))
                && !hwnd.is_invalid()
            {
                let rgba_sm = render_logo_rgba(16, accent_rgb);
                let rgba_lg = render_logo_rgba(32, accent_rgb);
                if let Some(icon_sm) = create_hicon_from_rgba(16, &rgba_sm) {
                    SendMessageW(
                        hwnd,
                        WM_SETICON,
                        Some(WPARAM(ICON_SMALL as usize)),
                        Some(LPARAM(icon_sm.0 as isize)),
                    );
                }
                if let Some(icon_lg) = create_hicon_from_rgba(32, &rgba_lg) {
                    SendMessageW(
                        hwnd,
                        WM_SETICON,
                        Some(WPARAM(ICON_BIG as usize)),
                        Some(LPARAM(icon_lg.0 as isize)),
                    );
                }
            }
        }
    }

    /// Initiates a native Windows drag on the main window so moving works reliably with Aero Snap.
    pub fn start_native_window_drag() {
        unsafe {
            if let Ok(hwnd) = FindWindowW(None, w!("RustMix"))
                && !hwnd.is_invalid()
            {
                let _ = ReleaseCapture();
                SendMessageW(
                    hwnd,
                    WM_NCLBUTTONDOWN,
                    Some(WPARAM(HTCAPTION as usize)),
                    Some(LPARAM(0)),
                );
            }
        }
    }

    /// Applies native Windows 11 DWM Mica / Acrylic / Opaque backdrop, dark/light titlebar,
    /// rounded corners, and extends the glass frame into the client area.
    pub fn apply_dwm_backdrop(dark: bool, material: crate::config::MaterialKind) {
        unsafe {
            if let Ok(hwnd) = FindWindowW(None, w!("RustMix"))
                && !hwnd.is_invalid()
            {
                let dark_val: i32 = i32::from(dark);
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_USE_IMMERSIVE_DARK_MODE,
                    (&raw const dark_val).cast(),
                    std::mem::size_of::<i32>() as u32,
                );
                let corner = DWMWCP_ROUND;
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    (&raw const corner).cast(),
                    std::mem::size_of::<i32>() as u32,
                );
                let backdrop: DWM_SYSTEMBACKDROP_TYPE = match material {
                    crate::config::MaterialKind::Mica => DWMSBT_MAINWINDOW,
                    crate::config::MaterialKind::Acrylic => DWMSBT_TRANSIENTWINDOW,
                    crate::config::MaterialKind::Opaque => DWMSBT_NONE,
                };
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_SYSTEMBACKDROP_TYPE,
                    (&raw const backdrop).cast(),
                    std::mem::size_of::<DWM_SYSTEMBACKDROP_TYPE>() as u32,
                );
                let margins = match material {
                    crate::config::MaterialKind::Opaque => MARGINS {
                        cxLeftWidth: 0,
                        cxRightWidth: 0,
                        cyTopHeight: 0,
                        cyBottomHeight: 0,
                    },
                    _ => MARGINS {
                        cxLeftWidth: -1,
                        cxRightWidth: -1,
                        cyTopHeight: -1,
                        cyBottomHeight: -1,
                    },
                };
                let _ = DwmExtendFrameIntoClientArea(hwnd, &raw const margins);
                let _ = DWMSBT_AUTO;
            }
        }
    }

    pub fn spawn_tray(initial_accent: [u8; 3]) -> TrayHandle {
        let (ev_tx, ev_rx): (Sender<TrayEvent>, Receiver<TrayEvent>) = mpsc::channel();
        let (cmd_tx, cmd_rx): (Sender<TrayCommand>, Receiver<TrayCommand>) = mpsc::channel();

        thread::Builder::new()
            .name("rustmix-tray".to_owned())
            .spawn(move || unsafe {
                TRAY_SENDER.with(|cell| {
                    *cell.borrow_mut() = Some(ev_tx);
                });

                let Ok(hinstance) = GetModuleHandleW(None) else {
                    return;
                };
                let class_name = w!("RustMixGpuiTrayWnd");
                let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(tray_wnd_proc),
                    hInstance: hinstance.into(),
                    lpszClassName: class_name,
                    hCursor: cursor,
                    ..Default::default()
                };
                let _ = RegisterClassW(&raw const wc);

                let Ok(hwnd) = CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    class_name,
                    w!("RustMix Tray"),
                    WS_OVERLAPPEDWINDOW,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    Some(hinstance.into()),
                    None,
                ) else {
                    return;
                };

                let rgba = render_logo_rgba(32, initial_accent);
                let mut current_icon = create_hicon_from_rgba(32, &rgba).unwrap_or_default();
                let mut tip = [0u16; 128];
                let tip_src = wide_null("RustMix");
                for (dst, src) in tip.iter_mut().zip(tip_src.iter()) {
                    *dst = *src;
                }

                let mut nid = NOTIFYICONDATAW {
                    cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: hwnd,
                    uID: 1,
                    uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
                    uCallbackMessage: WM_TRAYICON,
                    hIcon: current_icon,
                    szTip: tip,
                    ..Default::default()
                };
                let _ = Shell_NotifyIconW(NIM_ADD, &raw const nid);

                let mut msg = MSG::default();
                loop {
                    while PeekMessageW(&raw mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&raw const msg);
                        DispatchMessageW(&raw const msg);
                    }
                    let mut should_exit = false;
                    while let Ok(cmd) = cmd_rx.try_recv() {
                        match cmd {
                            TrayCommand::UpdateIcon(rgb) => {
                                let new_rgba = render_logo_rgba(32, rgb);
                                if let Some(new_icon) = create_hicon_from_rgba(32, &new_rgba) {
                                    let old_icon = current_icon;
                                    current_icon = new_icon;
                                    nid.hIcon = current_icon;
                                    nid.uFlags = NIF_ICON;
                                    let _ = Shell_NotifyIconW(NIM_MODIFY, &raw const nid);
                                    if !old_icon.is_invalid() {
                                        let _ = DestroyIcon(old_icon);
                                    }
                                }
                            }
                            TrayCommand::Exit => {
                                should_exit = true;
                            }
                        }
                    }
                    if should_exit {
                        break;
                    }
                    thread::sleep(std::time::Duration::from_millis(40));
                }

                let _ = Shell_NotifyIconW(NIM_DELETE, &raw const nid);
                if !current_icon.is_invalid() {
                    let _ = DestroyIcon(current_icon);
                }
                let _ = DestroyWindow(hwnd);
                PostQuitMessage(0);
                let _ = COLORREF(0);
            })
            .ok();

        TrayHandle {
            events: ev_rx,
            cmd_tx,
        }
    }
}

#[cfg(not(windows))]
mod win_impl {
    use std::sync::mpsc;

    use super::{SingleInstanceGuard, TrayCommand, TrayEvent, TrayHandle};

    pub const fn acquire_single_instance() -> Option<SingleInstanceGuard> {
        Some(SingleInstanceGuard {})
    }

    pub const fn read_system_dark_mode() -> bool {
        true
    }

    pub const fn read_system_accent_rgb() -> Option<[u8; 3]> {
        None
    }

    pub const fn set_autostart_enabled(_enabled: bool) -> Result<(), String> {
        Ok(())
    }

    pub const fn extract_exe_icon_png(_exe_path: &str) -> Option<Vec<u8>> {
        None
    }

    pub const fn set_main_window_icon(_accent_rgb: [u8; 3]) {}

    pub const fn start_native_window_drag() {}

    pub const fn apply_dwm_backdrop(_dark: bool, _material: crate::config::MaterialKind) {}

    pub fn spawn_tray(_initial_accent: [u8; 3]) -> TrayHandle {
        let (_ev_tx, events): (mpsc::Sender<TrayEvent>, mpsc::Receiver<TrayEvent>) =
            mpsc::channel();
        let (cmd_tx, _cmd_rx): (mpsc::Sender<TrayCommand>, mpsc::Receiver<TrayCommand>) =
            mpsc::channel();
        TrayHandle { events, cmd_tx }
    }
}

pub use win_impl::{
    acquire_single_instance, apply_dwm_backdrop, extract_exe_icon_png, read_system_accent_rgb,
    read_system_dark_mode, set_autostart_enabled, set_main_window_icon, spawn_tray,
    start_native_window_drag,
};
