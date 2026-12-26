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

use windows::Win32::Media::Audio::{EDataFlow, ERole, eCommunications, eConsole, eMultimedia};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::WinRT::RoGetActivationFactory;
use windows::core::{GUID, HRESULT, HSTRING, IUnknown, Interface, PCWSTR};

use crate::{AudioError, format_mmdevapi_device_path};

/// `CPolicyConfigClient` CLSID (`870af99c-171d-4f9e-af0d-e63df40c2bc9`).
const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870a_f99c_171d_4f9e_af0d_e63d_f40c_2bc9);

/// `IPolicyConfig` IID (`f8679f50-850a-41cf-9c72-430f290290c8`).
const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf867_9f50_850a_41cf_9c72_430f_2902_90c8);

/// `IAudioPolicyConfigFactory` `WinRT` IIDs (Win11 / Win10 1809+).
const IID_AUDIO_POLICY_CONFIG_WIN11: GUID =
    GUID::from_u128(0xab3d_4648_e242_459f_b02f_541c_7030_6324);
const IID_AUDIO_POLICY_CONFIG_WIN10: GUID =
    GUID::from_u128(0x2a59_116d_6c4f_45e0_a74f_707e_3fef_9258);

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

#[repr(C)]
struct IAudioPolicyConfigVtbl {
    // IUnknown (0..=2)
    query_interface: usize,
    add_ref: usize,
    release: unsafe extern "system" fn(this: *mut c_void) -> u32,
    // IInspectable (3..=5)
    get_iids: usize,
    get_runtime_class_name: usize,
    get_trust_level: usize,
    // Reserved slots (6..=24)
    _reserved: [usize; 19],
    /// Slot 25: `HRESULT SetPersistedDefaultAudioEndpoint(u32 pid, EDataFlow flow, ERole role, HSTRING device_id)`.
    set_persisted_default_audio_endpoint: unsafe extern "system" fn(
        this: *mut c_void,
        process_id: u32,
        flow: EDataFlow,
        role: ERole,
        device_id: *mut c_void,
    ) -> HRESULT,
}

#[repr(C)]
struct IAudioPolicyConfigRaw {
    vtable: *const IAudioPolicyConfigVtbl,
}

struct AudioPolicyConfigClient {
    ptr: *mut c_void,
}

impl AudioPolicyConfigClient {
    fn new() -> Result<Self, AudioError> {
        let class_id = HSTRING::from("Windows.Media.Internal.AudioPolicyConfig");
        let unknown: IUnknown = unsafe { RoGetActivationFactory(&class_id) }.map_err(|e| {
            AudioError::Backend(format!(
                "RoGetActivationFactory(AudioPolicyConfig) failed: {e}"
            ))
        })?;

        for iid in [IID_AUDIO_POLICY_CONFIG_WIN11, IID_AUDIO_POLICY_CONFIG_WIN10] {
            let mut ptr: *mut c_void = std::ptr::null_mut();
            let hr = unsafe { unknown.query(&raw const iid, &raw mut ptr) };
            if hr.is_ok() && !ptr.is_null() {
                return Ok(Self { ptr });
            }
        }

        Err(AudioError::Backend(
            "IAudioPolicyConfigFactory is unavailable on this Windows build".to_owned(),
        ))
    }

    fn set_persisted_default_audio_endpoint(
        &self,
        pid: u32,
        flow: EDataFlow,
        role: ERole,
        device_path: &HSTRING,
    ) -> Result<(), AudioError> {
        let raw = self.ptr.cast::<IAudioPolicyConfigRaw>();
        let hr = unsafe {
            let vtbl = &*(*raw).vtable;
            let raw_hstring = *std::ptr::from_ref(device_path).cast::<*mut c_void>();
            (vtbl.set_persisted_default_audio_endpoint)(self.ptr, pid, flow, role, raw_hstring)
        };
        if hr.is_err() {
            return Err(AudioError::Backend(format!(
                "SetPersistedDefaultAudioEndpoint(pid={pid}, role={}) failed: {hr:?}",
                role.0
            )));
        }
        Ok(())
    }
}

impl Drop for AudioPolicyConfigClient {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                let raw = self.ptr.cast::<IAudioPolicyConfigRaw>();
                let vtbl = &*(*raw).vtable;
                let _ = (vtbl.release)(self.ptr);
            }
        }
    }
}

/// Persists a per-process default audio endpoint across all three roles
/// (`eConsole`, `eMultimedia`, `eCommunications`) via `IAudioPolicyConfigFactory`.
pub fn set_app_default_endpoint_all_roles(
    pid: u32,
    endpoint_id: &str,
    flow: EDataFlow,
    is_capture: bool,
) -> Result<(), AudioError> {
    if pid == 0 {
        return Err(AudioError::Backend(
            "cannot reroute PID 0 (System Sounds)".to_owned(),
        ));
    }
    if endpoint_id.is_empty() {
        return Err(AudioError::Backend(
            "cannot reroute app to an empty endpoint id".to_owned(),
        ));
    }
    let device_path = HSTRING::from(format_mmdevapi_device_path(endpoint_id, is_capture));
    let client = AudioPolicyConfigClient::new()?;
    for role in ALL_ROLES {
        client.set_persisted_default_audio_endpoint(pid, flow, role, &device_path)?;
    }
    Ok(())
}
