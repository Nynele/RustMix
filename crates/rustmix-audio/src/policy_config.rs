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

/// `IAudioPolicyConfigFactory` IID on Windows 11 21H2+ (`ab3d4648-e242-459f-b02f-541c70306324`).
const IID_AUDIO_POLICY_CONFIG_FACTORY_WIN11: GUID =
    GUID::from_u128(0xab3d_4648_e242_459f_b02f_541c70306324);

/// `DEVINTERFACE_AUDIO_RENDER` (`{e6327cad-dcec-4949-ae8a-991e976a79d2}`).
const DEVINTERFACE_AUDIO_RENDER: &str = "{e6327cad-dcec-4949-ae8a-991e976a79d2}";

/// Converts a raw MMDevAPI endpoint ID (`{0.0.0.00000000}.{guid}`) into the
/// WinRT device interface string expected by `SetPersistedDefaultAudioEndpoint`.
fn format_winrt_render_device_id(mmdev_id: &str) -> String {
    if mmdev_id.starts_with(r"\\?\SWD#MMDEVAPI#") {
        mmdev_id.to_owned()
    } else {
        format!(r"\\?\SWD#MMDEVAPI#{mmdev_id}#{DEVINTERFACE_AUDIO_RENDER}")
    }
}

/// Routes a running process (`pid`) to a specific Windows render endpoint across
/// all roles (`eConsole`, `eMultimedia`, `eCommunications`) via
/// `Windows.Media.Internal.AudioPolicyConfig::SetPersistedDefaultAudioEndpoint`.
pub fn set_app_render_endpoint(pid: u32, mmdev_device_id: &str) -> Result<(), AudioError> {
    use windows::Win32::Media::Audio::{EDataFlow, eRender};
    use windows::Win32::System::WinRT::RoGetActivationFactory;

    if pid == 0 {
        return Err(AudioError::Backend(
            "cannot route system idle process (PID 0)".to_owned(),
        ));
    }
    if mmdev_device_id.is_empty() {
        return Err(AudioError::Backend(
            "cannot route app to an empty device id".to_owned(),
        ));
    }

    let class_id = HSTRING::from("Windows.Media.Internal.AudioPolicyConfig");
    let factory: IUnknown =
        unsafe { RoGetActivationFactory(&class_id) }.map_err(|e| {
            AudioError::Backend(format!(
                "RoGetActivationFactory(AudioPolicyConfig) failed: {e}"
            ))
        })?;

    let mut ptr: *mut c_void = std::ptr::null_mut();
    let hr = unsafe { factory.query(&IID_AUDIO_POLICY_CONFIG_FACTORY_WIN11, &raw mut ptr) };
    if hr.is_err() || ptr.is_null() {
        return Err(AudioError::Backend(format!(
            "IAudioPolicyConfigFactory (Win11) unavailable: {hr:?}"
        )));
    }

    type SetPersistedFn = unsafe extern "system" fn(
        this: *mut c_void,
        pid: u32,
        flow: EDataFlow,
        role: ERole,
        device_id: *mut c_void,
    ) -> HRESULT;

    let vtbl_ptr = unsafe { *ptr.cast::<*const usize>() };
    let set_persisted: SetPersistedFn = unsafe { std::mem::transmute(*vtbl_ptr.add(25)) };
    let release: unsafe extern "system" fn(this: *mut c_void) -> u32 =
        unsafe { std::mem::transmute(*vtbl_ptr.add(2)) };

    let winrt_id = HSTRING::from(format_winrt_render_device_id(mmdev_device_id));
    let raw_hstring: *mut c_void = unsafe { std::mem::transmute_copy(&winrt_id) };

    let mut first_err = None;
    for role in ALL_ROLES {
        let res = unsafe { set_persisted(ptr, pid, eRender, role, raw_hstring) };
        if res.is_err() && first_err.is_none() {
            first_err = Some(AudioError::Backend(format!(
                "SetPersistedDefaultAudioEndpoint(pid={pid}, role={}) failed: {res:?}",
                role.0
            )));
        }
    }

    unsafe {
        let _ = release(ptr);
    }

    match first_err {
        Some(err) => Err(err),
        None => Ok(()),
    }
}
