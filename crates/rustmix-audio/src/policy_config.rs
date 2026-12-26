//! Undocumented `IPolicyConfig` COM wrapper for setting default audio endpoints.
//!
//! `IPolicyConfig` (`f8679f50-850a-41cf-9c72-430f290290c8`) and `CPolicyConfigClient`
//! (`870af99c-171d-4f9e-af0d-e63df40c2bc9`) are undocumented Windows Core Audio
//! interfaces used on Windows 7–11 to switch default playback/recording endpoints
//! across roles without requiring a signed driver or elevation.
//!
//! Kept isolated here so callers can feature-detect and fall back to manual
//! Windows Sound Settings if Microsoft ever changes the interface.

use std::ffi::c_void;

use windows::Win32::Media::Audio::{ERole, eCommunications, eConsole, eMultimedia};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::core::{GUID, HRESULT, HSTRING, IUnknown, Interface, PCWSTR};

use crate::AudioError;

/// `CPolicyConfigClient` CLSID (`870af99c-171d-4f9e-af0d-e63df40c2bc9`).
const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870a_f99c_171d_4f9e_af0d_e63d_f40c_2bc9);

/// `IPolicyConfig` IID (`f8679f50-850a-41cf-9c72-430f290290c8`).
const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf867_9f50_850a_41cf_9c72_430f_2902_90c8);

/// All three Windows audio endpoint roles.
pub const ALL_ROLES: [ERole; 3] = [eConsole, eMultimedia, eCommunications];

#[repr(C)]
struct IPolicyConfigVtbl {
    query_interface: usize,
    add_ref: usize,
    release: unsafe extern "system" fn(this: *mut c_void) -> u32,
    get_mix_format: usize,
    get_device_format: usize,
    reset_device_format: usize,
    set_device_format: usize,
    get_processing_period: usize,
    set_processing_period: usize,
    get_share_mode: usize,
    set_share_mode: usize,
    get_property_value: usize,
    set_property_value: usize,
    /// Slot 13: `HRESULT SetDefaultEndpoint(PCWSTR wszDeviceId, ERole eRole)`.
    set_default_endpoint:
        unsafe extern "system" fn(this: *mut c_void, device_id: PCWSTR, role: ERole) -> HRESULT,
    set_endpoint_visibility: usize,
}

#[repr(C)]
struct IPolicyConfigRaw {
    vtable: *const IPolicyConfigVtbl,
}

struct PolicyConfigClient {
    ptr: *mut c_void,
}

impl PolicyConfigClient {
    fn new() -> Result<Self, AudioError> {
        let unknown: IUnknown =
            unsafe { CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL) }.map_err(
                |e| AudioError::Backend(format!("CoCreateInstance(CPolicyConfigClient): {e}")),
            )?;

        let mut ptr: *mut c_void = std::ptr::null_mut();
        let hr = unsafe { unknown.query(&IID_IPOLICY_CONFIG, &raw mut ptr) };
        if hr.is_err() || ptr.is_null() {
            return Err(AudioError::Backend(format!(
                "IPolicyConfig is unavailable on this Windows version: {hr:?}"
            )));
        }
        Ok(Self { ptr })
    }

    fn set_default_endpoint(&self, device_id: &str, role: ERole) -> Result<(), AudioError> {
        let wide = HSTRING::from(device_id);
        let raw = self.ptr.cast::<IPolicyConfigRaw>();
        let hr = unsafe {
            let vtbl = &*(*raw).vtable;
            (vtbl.set_default_endpoint)(self.ptr, PCWSTR(wide.as_ptr()), role)
        };
        if hr.is_err() {
            return Err(AudioError::Backend(format!(
                "IPolicyConfig::SetDefaultEndpoint({device_id}, role={}) failed: {hr:?}",
                role.0
            )));
        }
        Ok(())
    }
}

impl Drop for PolicyConfigClient {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                let raw = self.ptr.cast::<IPolicyConfigRaw>();
                let vtbl = &*(*raw).vtable;
                let _ = (vtbl.release)(self.ptr);
            }
        }
    }
}

/// Sets `device_id` as the default Windows endpoint for all roles
/// (`eConsole`, `eMultimedia`, `eCommunications`).
pub fn set_default_endpoint_all_roles(device_id: &str) -> Result<(), AudioError> {
    if device_id.is_empty() {
        return Err(AudioError::Backend(
            "cannot set default audio endpoint with an empty device id".to_owned(),
        ));
    }
    let client = PolicyConfigClient::new()?;
    for role in ALL_ROLES {
        client.set_default_endpoint(device_id, role)?;
    }
    Ok(())
}
