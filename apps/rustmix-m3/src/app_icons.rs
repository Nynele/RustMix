//! Real Windows executable icon extraction into crisp 32x32 RGBA Iced image handles.
//!
//! Uses `SHGetFileInfoW` + `GetDIBits` directly in memory (zero temp files, zero black
//! boxes, cached per executable path).

use std::collections::HashMap;
use std::ffi::c_void;

use iced::widget::image::Handle;

const ICON_SIZE: usize = 32;

/// Extract a cached 32x32 RGBA `image::Handle` from a Windows executable path.
#[cfg(target_os = "windows")]
#[allow(
    unsafe_code,
    clippy::too_many_lines,
    clippy::items_after_statements,
    clippy::struct_field_names,
    clippy::cast_possible_wrap
)]
pub fn extract_exe_icon(
    cache: &mut HashMap<String, Option<Handle>>,
    exe_path: &str,
) -> Option<Handle> {
    let key = exe_path.trim().to_ascii_lowercase();
    if key.is_empty() {
        return None;
    }
    if let Some(hit) = cache.get(&key) {
        return hit.clone();
    }

    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    #[repr(C)]
    struct ShFileInfoW {
        h_icon: *mut c_void,
        i_icon: i32,
        dw_attributes: u32,
        sz_display_name: [u16; 260],
        sz_type_name: [u16; 80],
    }

    #[repr(C)]
    struct IconInfo {
        f_icon: i32,
        x_hotspot: u32,
        y_hotspot: u32,
        hbm_mask: *mut c_void,
        hbm_color: *mut c_void,
    }

    #[repr(C)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHGetFileInfoW(
            psz_path: *const u16,
            dw_file_attributes: u32,
            psfi: *mut ShFileInfoW,
            cb_file_info: u32,
            u_flags: u32,
        ) -> usize;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetIconInfo(h_icon: *mut c_void, piconinfo: *mut IconInfo) -> i32;
        fn DestroyIcon(h_icon: *mut c_void) -> i32;
    }
    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
        fn DeleteDC(hdc: *mut c_void) -> i32;
        fn DeleteObject(ho: *mut c_void) -> i32;
        fn GetDIBits(
            hdc: *mut c_void,
            hbm: *mut c_void,
            start: u32,
            c_lines: u32,
            lpv_bits: *mut u8,
            lpbmi: *mut BitmapInfoHeader,
            usage: u32,
        ) -> i32;
    }

    const SHGFI_ICON: u32 = 0x0000_0100;
    const SHGFI_LARGEICON: u32 = 0x0000_0000;

    let wide: Vec<u16> = OsStr::new(exe_path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let mut result: Option<Handle> = None;

    unsafe {
        let mut sfi = std::mem::zeroed::<ShFileInfoW>();
        let ok = SHGetFileInfoW(
            wide.as_ptr(),
            0,
            &raw mut sfi,
            u32::try_from(size_of::<ShFileInfoW>()).unwrap_or(0),
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if ok != 0 && !sfi.h_icon.is_null() {
            let mut ii = std::mem::zeroed::<IconInfo>();
            if GetIconInfo(sfi.h_icon, &raw mut ii) != 0 && !ii.hbm_color.is_null() {
                let hdc = CreateCompatibleDC(std::ptr::null_mut());
                if !hdc.is_null() {
                    // Negative height requests a top-down 32-bit BGRA bitmap.
                    let mut bmi = BitmapInfoHeader {
                        bi_size: 40,
                        bi_width: ICON_SIZE as i32,
                        bi_height: -(ICON_SIZE as i32),
                        bi_planes: 1,
                        bi_bit_count: 32,
                        bi_compression: 0,
                        bi_size_image: (ICON_SIZE * ICON_SIZE * 4) as u32,
                        bi_x_pels_per_meter: 0,
                        bi_y_pels_per_meter: 0,
                        bi_clr_used: 0,
                        bi_clr_important: 0,
                    };
                    let mut buf = vec![0u8; ICON_SIZE * ICON_SIZE * 4];
                    let lines = GetDIBits(
                        hdc,
                        ii.hbm_color,
                        0,
                        ICON_SIZE as u32,
                        buf.as_mut_ptr(),
                        &raw mut bmi,
                        0,
                    );
                    if lines > 0 {
                        // Convert BGRA -> RGBA and detect if any pixel has alpha > 0.
                        let mut any_alpha = false;
                        for px in buf.as_chunks_mut::<4>().0 {
                            px.swap(0, 2);
                            if px[3] > 0 {
                                any_alpha = true;
                            }
                        }
                        if any_alpha {
                            result =
                                Some(Handle::from_rgba(ICON_SIZE as u32, ICON_SIZE as u32, buf));
                        }
                    }
                    let _ = DeleteDC(hdc);
                }
                if !ii.hbm_color.is_null() {
                    let _ = DeleteObject(ii.hbm_color);
                }
                if !ii.hbm_mask.is_null() {
                    let _ = DeleteObject(ii.hbm_mask);
                }
            }
            let _ = DestroyIcon(sfi.h_icon);
        }
    }

    cache.insert(key, result.clone());
    result
}

#[cfg(not(target_os = "windows"))]
pub fn extract_exe_icon(
    _cache: &mut HashMap<String, Option<Handle>>,
    _exe_path: &str,
) -> Option<Handle> {
    None
}
