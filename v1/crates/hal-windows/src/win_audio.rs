//! Windows virtual-microphone audio bridge (`VB-CABLE` `CABLE Input` waveOut + COM `IPolicyConfig`
//! temporary default recording device switching & automatic restoration).
//!
//! Mirrors 0.3.2 `win_audio_route.py` + `audio.py` with zero external dependencies.

use std::sync::Mutex;

/// True when a Windows PnP device/parent instance ID (e.g. `USB\VID_1915&PID_1025&MI_00\...`)
/// belongs to `(vendor, product)`.
pub fn pnp_id_matches_vid_pid(instance_id: &str, vendor: u16, product: u16) -> bool {
    if vendor == 0 && product == 0 {
        return false;
    }
    let needle = format!("VID_{vendor:04X}&PID_{product:04X}");
    instance_id.to_ascii_uppercase().contains(&needle)
}

/// Read-only probe: true when Windows currently exposes an active standard USB audio capture
/// endpoint (UAC microphone) belonging to `(vendor, product)`.
pub fn has_usb_audio_mic_for_vid_pid(vendor: u16, product: u16) -> bool {
    #[cfg(target_os = "windows")]
    {
        native::find_usb_audio_capture_endpoint_for_vid_pid(vendor, product).is_some()
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (vendor, product);
        false
    }
}

/// Scale signed 16-bit little-endian PCM by `gain_db` with safe saturation.
pub fn apply_gain_pcm16_le(pcm: &[u8], gain_db: f32) -> Vec<u8> {
    if (gain_db - 0.0).abs() < 0.05 {
        return pcm.to_vec();
    }
    let scale = 10.0f32.powf(gain_db.clamp(-12.0, 30.0) / 20.0);
    let mut out = Vec::with_capacity(pcm.len());
    for chunk in pcm.chunks_exact(2) {
        let sample = i16::from_le_bytes([chunk[0], chunk[1]]) as f32;
        let scaled = (sample * scale).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        out.extend_from_slice(&scaled.to_le_bytes());
    }
    out
}

pub fn is_cable_render_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("cable input")
        || (lower.contains("vb-audio") && lower.contains("input"))
        || (lower.contains("voicemeeter") && lower.contains("input"))
        || (lower.contains("virtual cable") && lower.contains("input"))
        || lower.contains("10remotehub")
}

pub fn is_cable_capture_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.contains("cable input") {
        return false;
    }
    lower.contains("cable output")
        || (lower.contains("vb-audio") && lower.contains("output"))
        || (lower.contains("voicemeeter") && lower.contains("output"))
        || (lower.contains("virtual cable") && lower.contains("output"))
        || lower.contains("10remotehub")
}

/// Strict matcher for the bundled official VB-CABLE render endpoint (`CABLE Input (VB-Audio Virtual Cable)`).
/// Requires BOTH the `cable input` endpoint name AND explicit VB-Audio / VB-CABLE driver identity
/// (supporting Windows 31-char waveOut `szPname` truncation like `"CABLE Input (VB-Audio Virtual C"`),
/// while rejecting Voicemeeter AND unrelated third-party `"Studio Cable Input (Example Audio)"` endpoints.
pub fn is_strict_vbcable_render_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if lower.contains("voicemeeter") || lower.contains("cable output") {
        return false;
    }
    let has_vb_identity = lower.contains("vb-audio") || lower.contains("vb-cable");
    has_vb_identity
        && (lower.contains("cable input")
            || (lower.contains("virtual cable") && lower.contains("input")))
}

/// Strict matcher for the bundled official VB-CABLE capture endpoint (`CABLE Output (VB-Audio Virtual Cable)`).
pub fn is_strict_vbcable_capture_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if lower.contains("voicemeeter") || lower.contains("cable input") {
        return false;
    }
    let has_vb_identity = lower.contains("vb-audio") || lower.contains("vb-cable");
    has_vb_identity
        && (lower.contains("cable output")
            || (lower.contains("virtual cable") && lower.contains("output")))
}

/// Snapshot of non-VB-CABLE system default playback (`render`) and recording (`capture`)
/// audio endpoint IDs taken prior to installing VB-CABLE so Windows PnP cannot hijack
/// the user's speakers or microphone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioDefaultsSnapshot {
    pub render: Vec<(u32, String)>,
    pub capture: Vec<(u32, String)>,
    /// Roles whose default render/capture endpoint could not be read before VB-CABLE install.
    pub unreadable_render: Vec<u32>,
    pub unreadable_capture: Vec<u32>,
}

/// Detailed result of checking/restoring system default audio endpoints after VB-CABLE install.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AudioRestoreOutcome {
    pub attempted: usize,
    pub restored: usize,
    pub failed: usize,
}

/// Only preserve original non-VB-CABLE endpoints (including physical devices or Voicemeeter!) as restore targets.
pub fn should_save_original_endpoint(is_render: bool, friendly_name: &str) -> bool {
    if is_render {
        !is_strict_vbcable_render_name(friendly_name)
    } else {
        !is_strict_vbcable_capture_name(friendly_name)
    }
}

/// Restore a default audio role ONLY when Windows switched it onto a standard VB-CABLE endpoint.
pub fn should_restore_hijacked_endpoint(
    is_render: bool,
    current_id: &str,
    current_name: &str,
    saved_id: &str,
) -> bool {
    if current_id == saved_id {
        return false;
    }
    if is_render {
        is_strict_vbcable_render_name(current_name)
    } else {
        is_strict_vbcable_capture_name(current_name)
    }
}

/// Match a user-chosen audio device name strictly (case-insensitive exact match, plus Windows
/// `WAVEOUTCAPSW.szPname` 31-UTF-16-code-unit truncation prefix match) without loose arbitrary
/// substring collisions.
pub fn matches_explicit_audio_device(candidate: &str, wanted: &str) -> bool {
    let w = wanted.trim().to_ascii_lowercase();
    if w.is_empty() {
        return false;
    }
    let c = candidate.trim().to_ascii_lowercase();
    if c == w {
        return true;
    }
    // Exact Windows "<EndpointName> (<DriverName>)" short-name match (e.g. "VoiceMeeter Input"
    // matching "VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)"), never arbitrary substrings.
    if c.strip_prefix(&w).is_some_and(|rest| rest.starts_with(" (")) {
        return true;
    }
    // Win32 waveOutGetDevCapsW truncates `szPname` to 31 UTF-16 code units (MAXPNAMELEN - 1).
    let cand_raw_u16 = candidate.encode_utf16().count();
    let want_raw_u16 = wanted.encode_utf16().count();
    if cand_raw_u16 == 31 && want_raw_u16 > 31 && w.starts_with(&c) {
        return true;
    }
    if want_raw_u16 == 31 && cand_raw_u16 > 31 && c.starts_with(&w) {
        return true;
    }
    false
}

/// Plan safe per-role default capture switching:
/// - Never overwrites a role whose current default endpoint could not be read (`None`) so it can always be restored.
/// - Returns `Ok((to_switch, already_target_count))` or `Err` when no readable role is available.
pub fn plan_safe_capture_switch(
    current_roles: &[(u32, Option<String>)],
    target_endpoint_id: &str,
) -> Result<(Vec<(u32, String)>, usize), String> {
    let mut to_switch = Vec::new();
    let mut already = 0usize;
    for (role, prev_opt) in current_roles {
        match prev_opt {
            Some(prev) if prev == target_endpoint_id => {
                already += 1;
            }
            Some(prev) => {
                to_switch.push((*role, prev.clone()));
            }
            None => {
                // Skip unreadable role instead of clobbering it without a restorable original ID.
            }
        }
    }
    if to_switch.is_empty() && already == 0 {
        return Err("无法读取当前系统默认麦克风，已拒绝覆盖以保护原设置；请先确认已连接默认录音设备或改为手动指定。".to_string());
    }
    Ok((to_switch, already))
}

/// Check whether BOTH render (`CABLE Input`) AND capture (`CABLE Output`) endpoints of standard
/// VB-CABLE are live and ready (never satisfied by Voicemeeter alone or a render-only orphan).
pub fn is_vbcable_installed() -> bool {
    #[cfg(target_os = "windows")]
    {
        native::find_strict_vbcable_waveout_id().is_some()
            && native::find_strict_vbcable_capture_endpoint().is_some()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Snapshot current non-VB-CABLE default playback and recording devices across all Windows audio roles.
pub fn snapshot_default_audio_endpoints() -> AudioDefaultsSnapshot {
    #[cfg(target_os = "windows")]
    {
        native::snapshot_default_audio_endpoints()
    }
    #[cfg(not(target_os = "windows"))]
    {
        AudioDefaultsSnapshot::default()
    }
}

/// Restore any default playback or recording role that Windows switched to standard VB-CABLE.
pub fn restore_default_audio_endpoints_if_hijacked(
    snapshot: &AudioDefaultsSnapshot,
) -> AudioRestoreOutcome {
    #[cfg(target_os = "windows")]
    {
        native::restore_default_audio_endpoints_if_hijacked(snapshot)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = snapshot;
        AudioRestoreOutcome::default()
    }
}

#[cfg(target_os = "windows")]
mod native {
    use super::*;
    use crate::wasapi::{TakeGuard, TakeReport, WasapiWriter};
    use std::ffi::{OsStr, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use windows_sys::Win32::Media::Audio::{
        HWAVEOUT, WAVEOUTCAPSW, waveOutGetDevCapsW, waveOutGetNumDevs, waveOutMessage,
    };

    // Microsoft SDK mmddk.h: DRV_RESERVED (0x0800) + 17 = DRV_QUERYFUNCTIONINSTANCEID, + 18 = ...SIZE.
    const DRV_QUERYFUNCTIONINSTANCEID: u32 = 0x0800 + 17;
    const DRV_QUERYFUNCTIONINSTANCEIDSIZE: u32 = 0x0800 + 18;

    const CLSCTX_ALL: u32 = 0x17;
    const E_RENDER: u32 = 0;
    const E_CAPTURE: u32 = 1;
    const DEVICE_STATE_ACTIVE: u32 = 0x0000_0001;
    const ROLES: [u32; 3] = [0, 1, 2]; // eConsole, eMultimedia, eCommunications

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct PropertyKey {
        fmtid: Guid,
        pid: u32,
    }

    // PKEY_Device_FriendlyName = {a45c254e-df1c-4efd-8020-67d146a850e0}, pid 14
    const PKEY_DEVICE_FRIENDLY_NAME: PropertyKey = PropertyKey {
        fmtid: Guid {
            data1: 0xa45c_254e,
            data2: 0xdf1c,
            data3: 0x4efd,
            data4: [0x80, 0x20, 0x67, 0xd1, 0x46, 0xa8, 0x50, 0xe0],
        },
        pid: 14,
    };

    #[repr(C)]
    struct PropVariant {
        vt: u16,
        reserved1: u16,
        reserved2: u16,
        reserved3: u16,
        ptr_val: *mut u16,
        pad: usize,
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_co_init: u32) -> i32;
        fn CoUninitialize();
        fn CLSIDFromString(lpsz: *const u16, pclsid: *mut Guid) -> i32;
        fn CoCreateInstance(
            rclsid: *const Guid,
            p_unk_outer: *mut c_void,
            dw_cls_context: u32,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> i32;
        fn CoTaskMemFree(pv: *mut c_void);
        fn PropVariantClear(pvar: *mut PropVariant) -> i32;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    unsafe fn from_wide_ptr(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        unsafe {
            while *ptr.add(len) != 0 && len < 4096 {
                len += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
        }
    }

    fn from_wide_nul(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len])
    }

    fn parse_guid_str(s: &str) -> Option<Guid> {
        let w = to_wide(s);
        let mut g = Guid {
            data1: 0,
            data2: 0,
            data3: 0,
            data4: [0; 8],
        };
        let hr = unsafe { CLSIDFromString(w.as_ptr(), &mut g) };
        (hr == 0).then_some(g)
    }

    struct ComGuard(bool);
    impl ComGuard {
        fn enter() -> Self {
            // COINIT_APARTMENTTHREADED = 0x2
            let hr = unsafe { CoInitializeEx(ptr::null_mut(), 0x2) };
            Self(hr == 0 || hr == 1)
        }
    }
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    unsafe fn com_release(obj: *mut c_void) {
        if obj.is_null() {
            return;
        }
        unsafe {
            let vtbl = *(obj as *const *const *const c_void);
            let release: unsafe extern "system" fn(*mut c_void) -> u32 =
                std::mem::transmute(*vtbl.add(2));
            release(obj);
        }
    }

    unsafe fn create_com(clsid_str: &str, iid_str: &str) -> Option<*mut c_void> {
        let clsid = parse_guid_str(clsid_str)?;
        let iid = parse_guid_str(iid_str)?;
        let mut out: *mut c_void = ptr::null_mut();
        let hr = unsafe { CoCreateInstance(&clsid, ptr::null_mut(), CLSCTX_ALL, &iid, &mut out) };
        (hr == 0 && !out.is_null()).then_some(out)
    }

    unsafe fn mmdevice_get_id(dev: *mut c_void) -> Option<String> {
        unsafe {
            let vtbl = *(dev as *const *const *const c_void);
            // IMMDevice::GetId = vtable[5]
            let get_id: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> i32 =
                std::mem::transmute(*vtbl.add(5));
            let mut wstr: *mut u16 = ptr::null_mut();
            if get_id(dev, &mut wstr) != 0 || wstr.is_null() {
                return None;
            }
            let s = from_wide_ptr(wstr);
            CoTaskMemFree(wstr.cast());
            (!s.is_empty()).then_some(s)
        }
    }

    unsafe fn mmdevice_friendly_name(dev: *mut c_void) -> Option<String> {
        unsafe {
            let vtbl = *(dev as *const *const *const c_void);
            // IMMDevice::OpenPropertyStore = vtable[4]
            let open_store: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 =
                std::mem::transmute(*vtbl.add(4));
            let mut store: *mut c_void = ptr::null_mut();
            if open_store(dev, 0 /* STGM_READ */, &mut store) != 0 || store.is_null() {
                return None;
            }
            let st_vtbl = *(store as *const *const *const c_void);
            // IPropertyStore::GetValue = vtable[5]
            let get_val: unsafe extern "system" fn(*mut c_void, *const PropertyKey, *mut PropVariant) -> i32 =
                std::mem::transmute(*st_vtbl.add(5));
            let mut pv = PropVariant {
                vt: 0,
                reserved1: 0,
                reserved2: 0,
                reserved3: 0,
                ptr_val: ptr::null_mut(),
                pad: 0,
            };
            let name = if get_val(store, &PKEY_DEVICE_FRIENDLY_NAME, &mut pv) == 0 && pv.vt == 31
            // VT_LPWSTR = 31
            {
                let s = from_wide_ptr(pv.ptr_val);
                let _ = PropVariantClear(&mut pv);
                (!s.is_empty()).then_some(s)
            } else {
                let _ = PropVariantClear(&mut pv);
                None
            };
            com_release(store);
            name
        }
    }

    fn current_default_endpoint(data_flow: u32, role: u32) -> Option<(String, String)> {
        let _com = ComGuard::enter();
        unsafe {
            let enumerator = create_com(
                "{BCDE0395-E52F-467C-8E3D-C4579291692E}",
                "{A95664D2-9614-4F35-A746-DE8DB63617E6}",
            )?;
            let vtbl = *(enumerator as *const *const *const c_void);
            // IMMDeviceEnumerator::GetDefaultAudioEndpoint = vtable[4]
            let get_def: unsafe extern "system" fn(*mut c_void, u32, u32, *mut *mut c_void) -> i32 =
                std::mem::transmute(*vtbl.add(4));
            let mut dev: *mut c_void = ptr::null_mut();
            let info = if get_def(enumerator, data_flow, role, &mut dev) == 0 && !dev.is_null() {
                let id = mmdevice_get_id(dev);
                let name = mmdevice_friendly_name(dev).unwrap_or_default();
                com_release(dev);
                id.map(|id| (id, name))
            } else {
                None
            };
            com_release(enumerator);
            info
        }
    }

    fn current_default_capture(role: u32) -> Option<String> {
        current_default_endpoint(E_CAPTURE, role).map(|(id, _)| id)
    }

    pub fn snapshot_default_audio_endpoints() -> AudioDefaultsSnapshot {
        let mut snap = AudioDefaultsSnapshot::default();
        for role in ROLES {
            match current_default_endpoint(E_RENDER, role) {
                Some((id, name)) => {
                    if should_save_original_endpoint(true, &name) {
                        snap.render.push((role, id));
                    }
                }
                None => snap.unreadable_render.push(role),
            }
            match current_default_endpoint(E_CAPTURE, role) {
                Some((id, name)) => {
                    if should_save_original_endpoint(false, &name) {
                        snap.capture.push((role, id));
                    }
                }
                None => snap.unreadable_capture.push(role),
            }
        }
        snap
    }

    pub fn restore_default_audio_endpoints_if_hijacked(
        snapshot: &AudioDefaultsSnapshot,
    ) -> AudioRestoreOutcome {
        let mut outcome = AudioRestoreOutcome::default();
        // Any role that could not be read before VB-CABLE install remains unverified and MUST NOT
        // be silently counted as zero failures!
        let unreadable_before =
            snapshot.unreadable_render.len() + snapshot.unreadable_capture.len();
        outcome.attempted += unreadable_before;
        outcome.failed += unreadable_before;
        for (role, saved_id) in &snapshot.render {
            match current_default_endpoint(E_RENDER, *role) {
                Some((cur_id, cur_name)) => {
                    if should_restore_hijacked_endpoint(true, &cur_id, &cur_name, saved_id) {
                        outcome.attempted += 1;
                        if set_default_endpoint(saved_id, *role).is_ok() {
                            outcome.restored += 1;
                        } else {
                            outcome.failed += 1;
                        }
                    }
                }
                None => {
                    // Could not read current default endpoint: report unknown/failure rather than false success!
                    outcome.attempted += 1;
                    outcome.failed += 1;
                }
            }
        }
        for (role, saved_id) in &snapshot.capture {
            match current_default_endpoint(E_CAPTURE, *role) {
                Some((cur_id, cur_name)) => {
                    if should_restore_hijacked_endpoint(false, &cur_id, &cur_name, saved_id) {
                        outcome.attempted += 1;
                        if set_default_endpoint(saved_id, *role).is_ok() {
                            outcome.restored += 1;
                        } else {
                            outcome.failed += 1;
                        }
                    }
                }
                None => {
                    outcome.attempted += 1;
                    outcome.failed += 1;
                }
            }
        }
        outcome
    }

    pub fn list_render_endpoints() -> Vec<remotehub_runtime::AudioOutputDeviceInfo> {
        let _com = ComGuard::enter();
        let mut out = Vec::new();
        unsafe {
            let Some(enumerator) = create_com(
                "{BCDE0395-E52F-467C-8E3D-C4579291692E}",
                "{A95664D2-9614-4F35-A746-DE8DB63617E6}",
            ) else {
                return out;
            };
            let vtbl = *(enumerator as *const *const *const c_void);
            let enum_ep: unsafe extern "system" fn(*mut c_void, u32, u32, *mut *mut c_void) -> i32 =
                std::mem::transmute(*vtbl.add(3));
            let mut coll: *mut c_void = ptr::null_mut();
            if enum_ep(enumerator, E_RENDER, DEVICE_STATE_ACTIVE, &mut coll) == 0 && !coll.is_null()
            {
                let c_vtbl = *(coll as *const *const *const c_void);
                let get_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32 =
                    std::mem::transmute(*c_vtbl.add(3));
                let get_item: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 =
                    std::mem::transmute(*c_vtbl.add(4));
                let mut count = 0u32;
                if get_count(coll, &mut count) == 0 {
                    for i in 0..count {
                        let mut dev: *mut c_void = ptr::null_mut();
                        if get_item(coll, i, &mut dev) == 0 && !dev.is_null() {
                            if let (Some(id), Some(name)) =
                                (mmdevice_get_id(dev), mmdevice_friendly_name(dev))
                            {
                                let is_vm = is_strict_vbcable_render_name(&name);
                                out.push(remotehub_runtime::AudioOutputDeviceInfo {
                                    id,
                                    name,
                                    is_virtual_mic: is_vm,
                                });
                            }
                            com_release(dev);
                        }
                    }
                }
                com_release(coll);
            }
            com_release(enumerator);
        }
        out
    }

    fn find_capture_endpoint_by<F: Fn(&str) -> bool>(matcher: F) -> Option<String> {
        let _com = ComGuard::enter();
        unsafe {
            let enumerator = create_com(
                "{BCDE0395-E52F-467C-8E3D-C4579291692E}",
                "{A95664D2-9614-4F35-A746-DE8DB63617E6}",
            )?;
            let vtbl = *(enumerator as *const *const *const c_void);
            // IMMDeviceEnumerator::EnumAudioEndpoints = vtable[3]
            let enum_ep: unsafe extern "system" fn(*mut c_void, u32, u32, *mut *mut c_void) -> i32 =
                std::mem::transmute(*vtbl.add(3));
            let mut coll: *mut c_void = ptr::null_mut();
            let mut found = None;
            if enum_ep(enumerator, E_CAPTURE, DEVICE_STATE_ACTIVE, &mut coll) == 0 && !coll.is_null()
            {
                let c_vtbl = *(coll as *const *const *const c_void);
                // IMMDeviceCollection::GetCount = vtable[3], Item = vtable[4]
                let get_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32 =
                    std::mem::transmute(*c_vtbl.add(3));
                let get_item: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 =
                    std::mem::transmute(*c_vtbl.add(4));
                let mut count = 0u32;
                if get_count(coll, &mut count) == 0 {
                    for i in 0..count {
                        let mut dev: *mut c_void = ptr::null_mut();
                        if get_item(coll, i, &mut dev) == 0 && !dev.is_null() {
                            if let Some(name) = mmdevice_friendly_name(dev) {
                                if matcher(&name) {
                                    found = mmdevice_get_id(dev);
                                }
                            }
                            com_release(dev);
                            if found.is_some() {
                                break;
                            }
                        }
                    }
                }
                com_release(coll);
            }
            com_release(enumerator);
            found
        }
    }

    pub fn find_strict_vbcable_capture_endpoint() -> Option<String> {
        find_capture_endpoint_by(is_strict_vbcable_capture_name)
    }

    fn resolve_explicit_render_friendly_name(raw_wanted: &str) -> String {
        let decoded = remotehub_core::model::decode_legacy_v03_output_device(raw_wanted);
        for ep in list_render_endpoints() {
            if ep.id.eq_ignore_ascii_case(raw_wanted)
                || ep.id.eq_ignore_ascii_case(&decoded)
                || ep.name.eq_ignore_ascii_case(raw_wanted)
                || ep.name.eq_ignore_ascii_case(&decoded)
            {
                return ep.name;
            }
        }
        decoded
    }

    fn capture_endpoint_matches_vid_pid(endpoint_id: &str, vendor: u16, product: u16) -> bool {
        use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
            CM_Get_Device_IDW, CM_Get_Parent, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW,
            CR_SUCCESS,
        };
        let pnp = format!(r"SWD\MMDEVAPI\{endpoint_id}");
        let w = to_wide(&pnp);
        let mut devinst: u32 = 0;
        if unsafe { CM_Locate_DevNodeW(&mut devinst, w.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) }
            != CR_SUCCESS
        {
            return false;
        }
        let mut cur = devinst;
        for _ in 0..5 {
            let mut parent: u32 = 0;
            if unsafe { CM_Get_Parent(&mut parent, cur, 0) } != CR_SUCCESS || parent == 0 {
                break;
            }
            let mut buf = [0u16; 512];
            if unsafe { CM_Get_Device_IDW(parent, buf.as_mut_ptr(), buf.len() as u32, 0) }
                == CR_SUCCESS
            {
                let id = from_wide_nul(&buf);
                if pnp_id_matches_vid_pid(&id, vendor, product) {
                    return true;
                }
            }
            cur = parent;
        }
        false
    }

    pub fn find_usb_audio_capture_endpoint_for_vid_pid(vendor: u16, product: u16) -> Option<String> {
        if vendor == 0 && product == 0 {
            return None;
        }
        let _com = ComGuard::enter();
        unsafe {
            let enumerator = create_com(
                "{BCDE0395-E52F-467C-8E3D-C4579291692E}",
                "{A95664D2-9614-4F35-A746-DE8DB63617E6}",
            )?;
            let vtbl = *(enumerator as *const *const *const c_void);
            let enum_ep: unsafe extern "system" fn(*mut c_void, u32, u32, *mut *mut c_void) -> i32 =
                std::mem::transmute(*vtbl.add(3));
            let mut coll: *mut c_void = ptr::null_mut();
            let mut found = None;
            if enum_ep(enumerator, E_CAPTURE, DEVICE_STATE_ACTIVE, &mut coll) == 0 && !coll.is_null()
            {
                let c_vtbl = *(coll as *const *const *const c_void);
                let get_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32 =
                    std::mem::transmute(*c_vtbl.add(3));
                let get_item: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 =
                    std::mem::transmute(*c_vtbl.add(4));
                let mut count = 0u32;
                if get_count(coll, &mut count) == 0 {
                    for i in 0..count {
                        let mut dev: *mut c_void = ptr::null_mut();
                        if get_item(coll, i, &mut dev) == 0 && !dev.is_null() {
                            if let Some(id) = mmdevice_get_id(dev) {
                                if capture_endpoint_matches_vid_pid(&id, vendor, product) {
                                    found = Some(id);
                                    com_release(dev);
                                    break;
                                }
                            }
                            com_release(dev);
                        }
                    }
                }
                com_release(coll);
            }
            com_release(enumerator);
            found
        }
    }

    pub fn find_target_capture_endpoint(output_device: Option<&str>) -> Option<String> {
        if let Some(raw_wanted) = output_device.map(str::trim).filter(|s| !s.is_empty()) {
            let wanted = resolve_explicit_render_friendly_name(raw_wanted);
            // If user selected e.g. "CABLE Input (VB-Audio Virtual Cable)", look ONLY for its matching capture partner;
            // NEVER fall back to an unrelated standard VB-CABLE capture endpoint!
            let capture_hint = wanted
                .replace("Input", "Output")
                .replace("input", "output");
            if let Some(id) =
                find_capture_endpoint_by(|name| matches_explicit_audio_device(name, &capture_hint))
            {
                return Some(id);
            }
            return find_capture_endpoint_by(|name| matches_explicit_audio_device(name, &wanted));
        }
        find_strict_vbcable_capture_endpoint()
    }

    fn set_default_endpoint(endpoint_id: &str, role: u32) -> Result<(), String> {
        let _com = ComGuard::enter();
        unsafe {
            let policy = create_com(
                "{870AF99C-171D-4F9E-AF0D-E63DF40C2BC9}",
                "{F8679F50-850A-41CF-9C72-430F290290C8}",
            )
            .ok_or_else(|| "无法访问系统默认音频切换接口 (IPolicyConfig)".to_string())?;
            let vtbl = *(policy as *const *const *const c_void);
            // IPolicyConfig::SetDefaultEndpoint = vtable[13]
            let set_ep: unsafe extern "system" fn(*mut c_void, *const u16, u32) -> i32 =
                std::mem::transmute(*vtbl.add(13));
            let w_id = to_wide(endpoint_id);
            let hr = set_ep(policy, w_id.as_ptr(), role);
            com_release(policy);
            if hr < 0 {
                return Err(format!("切换系统默认麦克风失败 (0x{:08X})", hr as u32));
            }
        }
        Ok(())
    }

    fn find_waveout_id_by<F: Fn(&str) -> bool>(matcher: F) -> Option<(u32, String)> {
        unsafe {
            let count = waveOutGetNumDevs();
            for id in 0..count {
                let mut caps: WAVEOUTCAPSW = std::mem::zeroed();
                if waveOutGetDevCapsW(id as usize, &mut caps, std::mem::size_of::<WAVEOUTCAPSW>() as u32)
                    == 0
                {
                    let pname = caps.szPname;
                    let name = from_wide_nul(&pname);
                    if matcher(&name) {
                        return Some((id, name));
                    }
                }
            }
        }
        None
    }

    pub fn find_strict_vbcable_waveout_id() -> Option<(u32, String)> {
        find_waveout_id_by(is_strict_vbcable_render_name)
    }

    fn waveout_endpoint_id(dev_id: u32) -> Option<String> {
        unsafe {
            let mut bytes_needed: usize = 0;
            let rc_sz = waveOutMessage(
                dev_id as usize as HWAVEOUT,
                DRV_QUERYFUNCTIONINSTANCEIDSIZE,
                (&mut bytes_needed as *mut usize) as usize,
                0,
            );
            if rc_sz != 0 || !(2..=4096).contains(&bytes_needed) {
                return None;
            }
            let u16_len = bytes_needed.div_ceil(2);
            let mut buf = vec![0u16; u16_len];
            let rc_id = waveOutMessage(
                dev_id as usize as HWAVEOUT,
                DRV_QUERYFUNCTIONINSTANCEID,
                buf.as_mut_ptr() as usize,
                bytes_needed,
            );
            if rc_id != 0 {
                return None;
            }
            let s = from_wide_nul(&buf);
            (!s.is_empty()).then_some(s)
        }
    }

    /// Render endpoint ID of the chosen output device, or of standard VB-CABLE (CABLE Input).
    pub fn find_target_render_endpoint(output_device: Option<&str>) -> Option<String> {
        let endpoints = list_render_endpoints();
        if let Some(raw) = output_device.map(str::trim).filter(|s| !s.is_empty()) {
            let decoded = remotehub_core::model::decode_legacy_v03_output_device(raw);
            return endpoints
                .into_iter()
                .find(|ep| {
                    ep.id.eq_ignore_ascii_case(raw)
                        || ep.id.eq_ignore_ascii_case(&decoded)
                        || matches_explicit_audio_device(&ep.name, raw)
                        || matches_explicit_audio_device(&ep.name, &decoded)
                })
                .map(|ep| ep.id);
        }
        endpoints.into_iter().find(|ep| ep.is_virtual_mic).map(|ep| ep.id)
    }

    pub fn find_target_waveout_id(output_device: Option<&str>) -> Option<(u32, String)> {
        if let Some(raw_wanted) = output_device.map(str::trim).filter(|s| !s.is_empty()) {
            let decoded = remotehub_core::model::decode_legacy_v03_output_device(raw_wanted);
            // 1. Exact WASAPI Function Instance Endpoint ID match via `DRV_QUERYFUNCTIONINSTANCEID`
            //    (completely immune to 31-char `WAVEOUTCAPSW.szPname` truncation or name collisions!).
            let endpoints = list_render_endpoints();
            let resolved_ep = endpoints.iter().find(|ep| {
                ep.id.eq_ignore_ascii_case(raw_wanted)
                    || ep.id.eq_ignore_ascii_case(&decoded)
                    || ep.name.eq_ignore_ascii_case(raw_wanted)
                    || ep.name.eq_ignore_ascii_case(&decoded)
            });
            let wanted_ep_id = resolved_ep
                .map(|ep| ep.id.as_str())
                .or_else(|| raw_wanted.starts_with('{').then_some(raw_wanted))
                .or_else(|| decoded.starts_with('{').then_some(decoded.as_str()));

            if let Some(target_id) = wanted_ep_id {
                unsafe {
                    let count = waveOutGetNumDevs();
                    for id in 0..count {
                        if let Some(ep_id) = waveout_endpoint_id(id) {
                            if ep_id.eq_ignore_ascii_case(target_id) {
                                let mut caps: WAVEOUTCAPSW = std::mem::zeroed();
                                let name = if waveOutGetDevCapsW(
                                    id as usize,
                                    &mut caps,
                                    std::mem::size_of::<WAVEOUTCAPSW>() as u32,
                                ) == 0
                                {
                                    let pname = caps.szPname;
                                    from_wide_nul(&pname)
                                } else {
                                    resolved_ep.map(|e| e.name.clone()).unwrap_or_default()
                                };
                                return Some((id, name));
                            }
                        }
                    }
                }
            }

            // 2. Fallback: exact friendly name or exact 31-char waveOut `szPname` truncation match
            let resolved = resolved_ep
                .map(|e| e.name.as_str())
                .unwrap_or(decoded.as_str());
            return find_waveout_id_by(|name| {
                matches_explicit_audio_device(name, resolved)
                    || matches_explicit_audio_device(name, raw_wanted)
            });
        }
        find_strict_vbcable_waveout_id()
    }

    pub struct LiveWinAudio {
        writer: Option<WasapiWriter>,
        gain_db: f32,
        saved_defaults: Vec<(u32, String)>,
        target_endpoint: Option<String>,
        /// Default recording roles this take switched, and those already on the target mic.
        pub switched: usize,
        pub already_on_target: usize,
    }

    unsafe impl Send for LiveWinAudio {}

    /// Attempt to restore each saved capture role, retaining any role whose current status was
    /// unreadable or whose restore failed so a subsequent retry still has the recovery record.
    /// Returns `(remaining_to_retry, failed_roles)`.
    fn rollback_switched_capture_defaults(
        saved_defaults: &[(u32, String)],
        target_endpoint: Option<&str>,
    ) -> (Vec<(u32, String)>, Vec<u32>) {
        let mut remaining = Vec::new();
        let mut failed_roles = Vec::new();
        for (role, prev) in saved_defaults {
            match current_default_capture(*role) {
                Some(cur) if Some(cur.as_str()) == target_endpoint => {
                    if set_default_endpoint(prev, *role).is_err() {
                        remaining.push((*role, prev.clone()));
                        failed_roles.push(*role);
                    }
                }
                Some(_) => {
                    // User manually switched to a different microphone during recording; respect it.
                }
                None => {
                    // Current default endpoint could not be read: preserve recovery record and report failure!
                    remaining.push((*role, prev.clone()));
                    failed_roles.push(*role);
                }
            }
        }
        (remaining, failed_roles)
    }

    impl LiveWinAudio {
        pub fn start(
            gain_db: f32,
            switch_default_input: bool,
            output_device: Option<&str>,
            record: Option<std::path::PathBuf>,
            guard: Option<TakeGuard>,
            store: &crate::vmic_state::StateStore,
        ) -> Result<Self, (String, Option<PendingAudioRestore>)> {
            let render_id = find_target_render_endpoint(output_device).ok_or_else(|| {
                let msg = if let Some(wanted) =
                    output_device.map(str::trim).filter(|s| !s.is_empty())
                {
                    format!("未找到指定的音频输出设备「{wanted}」，请检查虚拟麦克风设置。")
                } else {
                    "未检测到标准 VB-CABLE 虚拟麦克风（CABLE Input），请先安装 VB-CABLE 或改选「用电脑麦克风」。"
                        .to_string()
                };
                (msg, None)
            })?;
            let capture_id = find_target_capture_endpoint(output_device);

            let mut saved_defaults: Vec<(u32, String)> = Vec::new();
            let mut target_endpoint = None;
            let mut already_on_target = 0;
            if switch_default_input {
                let ep = find_target_capture_endpoint(output_device).ok_or_else(|| {
                    (
                        "未检测到标准虚拟麦克风录音端（CABLE Output），请确认 VB-CABLE 已安装并重启电脑，或改选「用电脑麦克风」。"
                            .to_string(),
                        None,
                    )
                })?;
                let current_roles: Vec<(u32, Option<String>)> = ROLES
                    .iter()
                    .map(|&role| (role, current_default_capture(role)))
                    .collect();
                let (to_switch, already) =
                    plan_safe_capture_switch(&current_roles, &ep).map_err(|e| (e, None))?;
                already_on_target = already;
                // Audit P2-12: persist planned original default endpoints BEFORE mutating OS roles
                // so a crash/SIGKILL mid-switch still restores the user's mic on next startup.
                if !to_switch.is_empty() {
                    store.update(|s| {
                        s.capture_target = Some(ep.clone());
                        for pair in &to_switch {
                            if !s.capture_roles.contains(pair) {
                                s.capture_roles.push(pair.clone());
                            }
                        }
                    });
                }
                for (role, prev) in to_switch {
                    if let Err(err) = set_default_endpoint(&ep, role) {
                        let (rem, failed_rb) =
                            rollback_switched_capture_defaults(&saved_defaults, Some(&ep));
                        let rb_note = if failed_rb.is_empty() {
                            String::new()
                        } else {
                            format!(
                                "（警告：恢复原默认麦克风角色 {failed_rb:?} 失败，请在系统声音设置中检查）"
                            )
                        };
                        let un_restored = (!rem.is_empty()).then_some((rem, Some(ep)));
                        return Err((format!("{err}{rb_note}"), un_restored));
                    }
                    saved_defaults.push((role, prev));
                }
                target_endpoint = Some(ep);
            }

            let writer = match WasapiWriter::start(&render_id, capture_id, record, guard) {
                Ok(w) => w,
                Err(msg) => {
                    let (rem, failed_rb) = rollback_switched_capture_defaults(
                        &saved_defaults,
                        target_endpoint.as_deref(),
                    );
                    let rb_note = if failed_rb.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "（警告：恢复原默认麦克风角色 {failed_rb:?} 失败，请在系统声音设置中检查）"
                        )
                    };
                    let un_restored = (!rem.is_empty()).then_some((rem, target_endpoint));
                    return Err((format!("{msg}{rb_note}"), un_restored));
                }
            };

            Ok(Self {
                writer: Some(writer),
                gain_db,
                switched: saved_defaults.len(),
                saved_defaults,
                target_endpoint,
                already_on_target,
            })
        }

        /// Switch Windows default capture endpoints temporarily to a remote's own standard USB
        /// microphone (no virtual mic or WASAPI render playback needed).
        pub fn start_usb_mic(
            vendor: u16,
            product: u16,
            switch_default_input: bool,
            store: &crate::vmic_state::StateStore,
        ) -> Result<Self, (String, Option<PendingAudioRestore>)> {
            let ep = find_usb_audio_capture_endpoint_for_vid_pid(vendor, product).ok_or_else(|| {
                (
                    format!(
                        "未检测到遥控器（{vendor:04X}:{product:04X}）对应的 USB 麦克风，请确认接收器已插稳。"
                    ),
                    None,
                )
            })?;
            let mut saved_defaults: Vec<(u32, String)> = Vec::new();
            let mut target_endpoint = None;
            let mut already_on_target = 0;
            if switch_default_input {
                let current_roles: Vec<(u32, Option<String>)> = ROLES
                    .iter()
                    .map(|&role| (role, current_default_capture(role)))
                    .collect();
                let (to_switch, already) =
                    plan_safe_capture_switch(&current_roles, &ep).map_err(|e| (e, None))?;
                already_on_target = already;
                // Audit P2-12: persist planned original default endpoints BEFORE mutating OS roles.
                if !to_switch.is_empty() {
                    store.update(|s| {
                        s.capture_target = Some(ep.clone());
                        for pair in &to_switch {
                            if !s.capture_roles.contains(pair) {
                                s.capture_roles.push(pair.clone());
                            }
                        }
                    });
                }
                for (role, prev) in to_switch {
                    if let Err(err) = set_default_endpoint(&ep, role) {
                        let (rem, failed_rb) =
                            rollback_switched_capture_defaults(&saved_defaults, Some(&ep));
                        let rb_note = if failed_rb.is_empty() {
                            String::new()
                        } else {
                            format!(
                                "（警告：恢复原默认麦克风角色 {failed_rb:?} 失败，请在系统声音设置中检查）"
                            )
                        };
                        let un_restored = (!rem.is_empty()).then_some((rem, Some(ep)));
                        return Err((format!("{err}{rb_note}"), un_restored));
                    }
                    saved_defaults.push((role, prev));
                }
                target_endpoint = Some(ep);
            }
            Ok(Self {
                writer: None,
                gain_db: 0.0,
                switched: saved_defaults.len(),
                saved_defaults,
                target_endpoint,
                already_on_target,
            })
        }

        /// The default recording roles still to be switched back, and the endpoint they are on.
        pub fn restore_record(&self) -> (Vec<(u32, String)>, Option<String>) {
            (self.saved_defaults.clone(), self.target_endpoint.clone())
        }

        /// What the writer did to keep this take audible.
        pub fn report(&self) -> Option<TakeReport> {
            self.writer.as_ref().map(|w| w.report())
        }

        /// Another process records from the virtual mic's capture side.
        pub fn listening(&self) -> Option<bool> {
            self.writer.as_ref().and_then(|w| w.listening())
        }

        /// Returns `Ok(false)` when the writer already holds about ten seconds (the chunk is dropped).
        pub fn feed_tracked(&mut self, pcm: &[u8]) -> Result<bool, String> {
            if pcm.is_empty() {
                return Ok(true);
            }
            let Some(writer) = self.writer.as_mut() else {
                return Ok(true);
            };
            let data = apply_gain_pcm16_le(pcm, self.gain_db);
            let samples: Vec<i16> = data.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
            writer.push(&samples)
        }

        pub fn stop_checked(&mut self) -> Result<(), String> {
            // The session already waited for its queued audio; this only covers the last chunk.
            if let Some(writer) = self.writer.as_mut() {
                writer.stop(std::time::Duration::from_millis(500));
            }
            if self.saved_defaults.is_empty() {
                return Ok(());
            }
            let (remaining, failed) = rollback_switched_capture_defaults(
                &self.saved_defaults,
                self.target_endpoint.as_deref(),
            );
            self.saved_defaults = remaining;
            if self.saved_defaults.is_empty() {
                self.target_endpoint = None;
            }
            if failed.is_empty() {
                Ok(())
            } else {
                let role_names: Vec<&'static str> = failed
                    .iter()
                    .map(|r| match r {
                        0 => "控制台",
                        1 => "多媒体",
                        2 => "通信",
                        _ => "默认设备",
                    })
                    .collect();
                Err(format!(
                    "录制结束后未能确认并还原系统默认麦克风（{}），请在 Windows 声音设置中手动切回原麦克风。",
                    role_names.join("、")
                ))
            }
        }
        pub fn take_pending_restore(&mut self) -> Option<PendingAudioRestore> {
            if self.saved_defaults.is_empty() {
                None
            } else {
                Some((
                    std::mem::take(&mut self.saved_defaults),
                    self.target_endpoint.take(),
                ))
            }
        }
    }

    pub type PendingAudioRestore = (Vec<(u32, String)>, Option<String>);

    pub fn retry_pending_restore(
        saved_defaults: &[(u32, String)],
        target_endpoint: Option<&str>,
    ) -> (Vec<(u32, String)>, Result<(), String>) {
        let (remaining, failed) =
            rollback_switched_capture_defaults(saved_defaults, target_endpoint);
        if failed.is_empty() {
            (remaining, Ok(()))
        } else {
            let role_names: Vec<&'static str> = failed
                .iter()
                .map(|r| match r {
                    0 => "控制台",
                    1 => "多媒体",
                    2 => "通信",
                    _ => "默认设备",
                })
                .collect();
            (
                remaining,
                Err(format!(
                    "录制结束后未能确认并还原系统默认麦克风（{}），请在 Windows 声音设置中手动切回原麦克风。",
                    role_names.join("、")
                )),
            )
        }
    }

    impl Drop for LiveWinAudio {
        fn drop(&mut self) {
            let _ = self.stop_checked();
        }
    }
}

#[cfg(target_os = "windows")]
type PendingWinRestore = (Vec<(u32, String)>, Option<String>);

pub struct WinAudioBridge {
    /// 「录下遥控器的声音」: where each take is saved, while switched on.
    take_dir: Mutex<Option<std::path::PathBuf>>,
    /// What a take changed on the system, on disk until undone (see [`crate::vmic_state`]).
    store: std::sync::Arc<crate::vmic_state::StateStore>,
    #[cfg(target_os = "windows")]
    active: Mutex<Option<native::LiveWinAudio>>,
    /// Preserves any un-restored default-mic roles independently across sessions so a subsequent
    /// `start_with_device` NEVER overwrites or loses the user's original Windows microphone!
    #[cfg(target_os = "windows")]
    pending_restore: Mutex<Option<PendingWinRestore>>,
    #[cfg(not(target_os = "windows"))]
    active: Mutex<bool>,
}

impl Default for WinAudioBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl WinAudioBridge {
    pub fn new() -> Self {
        Self {
            take_dir: Mutex::new(None),
            store: std::sync::Arc::new(crate::vmic_state::StateStore::default()),
            #[cfg(target_os = "windows")]
            active: Mutex::new(None),
            #[cfg(target_os = "windows")]
            pending_restore: Mutex::new(None),
            #[cfg(not(target_os = "windows"))]
            active: Mutex::new(false),
        }
    }

    /// Keep the restore record in `config_dir`, and undo what an unfinished take (crash, kill or
    /// upgrade mid-take) left behind: the default microphone and other apps held muted.
    pub fn set_state_dir(&self, config_dir: &std::path::Path) {
        let left = self.store.open(config_dir);
        #[cfg(target_os = "windows")]
        {
            let mut notes = Vec::new();
            if !left.capture_roles.is_empty() && self.active.lock().unwrap().is_none() {
                let (remaining, res) =
                    native::retry_pending_restore(&left.capture_roles, left.capture_target.as_deref());
                notes.push(format!("default_mic={}", if res.is_ok() { "restored" } else { "restore_failed" }));
                let mut pending = self.pending_restore.lock().unwrap();
                *pending = (!remaining.is_empty()).then(|| (remaining, left.capture_target.clone()));
                self.persist_capture(None, pending.as_ref());
            }
            let mut endpoints: Vec<&String> = left.muted_sessions.iter().map(|(ep, _)| ep).collect();
            endpoints.dedup();
            let mut released = 0;
            for ep in endpoints {
                let ids: Vec<String> =
                    left.muted_sessions.iter().filter(|(e, _)| e == ep).map(|(_, id)| id.clone()).collect();
                let found = crate::wasapi::release_sessions(ep, &ids);
                released += found.len();
                self.store.update(|s| s.muted_sessions.retain(|(e, id)| !(e == ep && found.contains(id))));
            }
            if !left.muted_sessions.is_empty() {
                notes.push(format!("released_others={released}/{}", left.muted_sessions.len()));
            }
            if !notes.is_empty() {
                self.log(&format!("vmic startup after an unfinished take: {}", notes.join(" ")));
            }
        }
        #[cfg(not(target_os = "windows"))]
        let _ = left;
    }

    fn log(&self, line: &str) {
        if let Some(dir) = self.store.config_dir() {
            crate::vmic_state::append_voice_log(&dir, line);
        }
    }

    /// Write the default-microphone part of the restore record from what is open and pending.
    #[cfg(target_os = "windows")]
    fn persist_capture(&self, active: Option<&native::LiveWinAudio>, pending: Option<&PendingWinRestore>) {
        let (mut roles, mut target) = active.map(|a| a.restore_record()).unwrap_or_default();
        if let Some((saved, t)) = pending {
            for r in saved {
                if !roles.contains(r) {
                    roles.push(r.clone());
                }
            }
            if target.is_none() {
                target = t.clone();
            }
        }
        self.store.update(|s| {
            s.capture_target = (!roles.is_empty()).then_some(target).flatten();
            s.capture_roles = roles;
        });
    }

    /// End one take: stop it, switch the default microphone back, and log what was done.
    #[cfg(target_os = "windows")]
    fn finish_take(&self, s: &mut native::LiveWinAudio) -> Result<(), String> {
        let res = s.stop_checked();
        let mic = match (&res, s.switched, s.already_on_target) {
            (Err(_), _, _) => "restore_failed",
            (Ok(()), n, _) if n > 0 => "restored",
            (Ok(()), _, n) if n > 0 => "already_virtual_before_take",
            _ => "not_switched",
        };
        let summary = s
            .report()
            .map(|r| r.summary())
            .unwrap_or_else(|| "usb_audio_mic".to_string());
        self.log(&format!("vmic take {summary} default_mic={mic}"));
        res
    }

    pub fn has_usb_audio_mic(&self, vendor: u16, product: u16) -> bool {
        has_usb_audio_mic_for_vid_pid(vendor, product)
    }

    pub fn start_usb_mic(
        &self,
        vendor: u16,
        product: u16,
        switch_default_input: bool,
    ) -> Result<(), String> {
        #[cfg(target_os = "windows")]
        {
            let mut guard = self.active.lock().unwrap();
            let mut pending = self.pending_restore.lock().unwrap();
            if let Some(mut prev) = guard.take() {
                if self.finish_take(&mut prev).is_err() {
                    if let Some(rest) = prev.take_pending_restore() {
                        pending.get_or_insert(rest);
                    }
                }
            }
            if let Some((saved, target)) = pending.take() {
                let (remaining, res) =
                    native::retry_pending_restore(&saved, target.as_deref());
                if res.is_err() && !remaining.is_empty() {
                    *pending = Some((remaining, target));
                }
            }
            let effective_switch = switch_default_input && pending.is_none();
            match native::LiveWinAudio::start_usb_mic(vendor, product, effective_switch, &self.store) {
                Ok(stream) => {
                    self.persist_capture(Some(&stream), pending.as_ref());
                    *guard = Some(stream);
                    Ok(())
                }
                Err((msg, un_restored)) => {
                    if let Some(rest) = un_restored {
                        pending.get_or_insert(rest);
                    }
                    self.persist_capture(None, pending.as_ref());
                    Err(msg)
                }
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (vendor, product, switch_default_input);
            Err("当前平台暂不支持标准 USB 麦克风自动切换".into())
        }
    }

    pub fn is_virtual_mic_ready(&self) -> bool {
        is_vbcable_installed()
    }

    pub fn is_device_ready(&self, output_device: Option<&str>) -> Result<(), String> {
        let wanted = output_device.map(str::trim).filter(|s| !s.is_empty());
        #[cfg(target_os = "windows")]
        {
            if let Some(name) = wanted {
                if native::find_target_waveout_id(Some(name)).is_some() {
                    return Ok(());
                }
                return Err(format!(
                    "未找到指定的音频输出设备「{name}」，请检查虚拟麦克风设置或改选「用电脑麦克风」。"
                ));
            }
            if is_vbcable_installed() {
                Ok(())
            } else {
                Err(
                    "虚拟麦克风尚未就绪，请在「语音」页检查虚拟麦克风或改选「用电脑麦克风」。"
                        .to_string(),
                )
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            if wanted.is_some() || is_vbcable_installed() {
                Ok(())
            } else {
                Err(
                    "虚拟麦克风尚未就绪，请在「语音」页检查虚拟麦克风或改选「用电脑麦克风」。"
                        .to_string(),
                )
            }
        }
    }

    pub fn start(&self, gain_db: f32, switch_default_input: bool) -> Result<(), String> {
        self.start_with_device(gain_db, switch_default_input, None)
    }

    pub fn start_with_device(
        &self,
        gain_db: f32,
        switch_default_input: bool,
        output_device: Option<&str>,
    ) -> Result<(), String> {
        #[cfg(target_os = "windows")]
        {
            let mut guard = self.active.lock().unwrap();
            let mut pending = self.pending_restore.lock().unwrap();
            if let Some(mut prev) = guard.take() {
                if self.finish_take(&mut prev).is_err() {
                    if let Some(rest) = prev.take_pending_restore() {
                        pending.get_or_insert(rest);
                    }
                }
            }
            if let Some((saved, target)) = pending.take() {
                let (remaining, res) =
                    native::retry_pending_restore(&saved, target.as_deref());
                if res.is_err() && !remaining.is_empty() {
                    *pending = Some((remaining, target));
                }
            }
            // If an earlier session's original user microphone is still un-restored, do NOT
            // overwrite `pending` with the virtual mic as the new "saved_defaults"!
            let effective_switch = switch_default_input && pending.is_none();
            let record = self.take_dir.lock().unwrap().clone();
            let take_guard = crate::wasapi::TakeGuard {
                store: self.store.clone(),
                // Other apps are held off the standard virtual mic only, never a device the user picked.
                hold_others: output_device.is_none_or(|d| d.trim().is_empty()),
            };
            match native::LiveWinAudio::start(gain_db, effective_switch, output_device, record, Some(take_guard), &self.store) {
                Ok(stream) => {
                    self.persist_capture(Some(&stream), pending.as_ref());
                    *guard = Some(stream);
                    Ok(())
                }
                Err((msg, un_restored)) => {
                    // Preserve any un-restored capture default roles even when startup fails (R6-14)!
                    if let Some(rest) = un_restored {
                        pending.get_or_insert(rest);
                    }
                    self.persist_capture(None, pending.as_ref());
                    Err(msg)
                }
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (gain_db, switch_default_input, output_device, self.take_dir.lock().unwrap().is_some());
            *self.active.lock().unwrap() = true;
            Err("仅支持 Windows".to_string())
        }
    }

    pub fn feed_pcm16k_tracked(&self, pcm_le16: &[u8]) -> Result<bool, String> {
        #[cfg(target_os = "windows")]
        {
            if let Some(s) = self.active.lock().unwrap().as_mut() {
                s.feed_tracked(pcm_le16)
            } else {
                Ok(false)
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = pcm_le16;
            Ok(true)
        }
    }

    pub fn feed_pcm16k(&self, pcm_le16: &[u8]) -> Result<(), String> {
        self.feed_pcm16k_tracked(pcm_le16).map(|_| ())
    }

    /// 「录下遥控器的声音」: save every following take into `dir` (`None` switches it off).
    pub fn set_take_recording(&self, dir: Option<std::path::PathBuf>) {
        *self.take_dir.lock().unwrap() = dir;
    }

    /// During a take: whether another process records from the virtual mic (`None`: unknown).
    pub fn recognizer_listening(&self) -> Option<bool> {
        #[cfg(target_os = "windows")]
        {
            self.active.lock().unwrap().as_ref().and_then(|s| s.listening())
        }
        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    }

    /// 「检查虚拟声卡」: play a test tone into the output device and listen for it on its
    /// recording side. Refused while a take is open.
    pub fn check_loopback(&self, output_device: Option<&str>) -> Result<crate::wasapi::LoopbackReport, String> {
        #[cfg(target_os = "windows")]
        {
            if self.active.lock().unwrap().is_some() {
                return Err("正在语音输入，结束后再检查".into());
            }
            let render = native::find_target_render_endpoint(output_device)
                .ok_or("未找到虚拟麦克风的播放端（CABLE Input），请先安装 VB-CABLE")?;
            let capture = native::find_target_capture_endpoint(output_device)
                .ok_or("未找到虚拟麦克风的录音端（CABLE Output），请确认 VB-CABLE 已安装并重启电脑")?;
            crate::wasapi::run_loopback(&render, &capture)
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = output_device;
            Err("仅 Windows 支持".into())
        }
    }

    pub fn list_output_devices(&self) -> Vec<remotehub_runtime::AudioOutputDeviceInfo> {
        #[cfg(target_os = "windows")]
        {
            native::list_render_endpoints()
        }
        #[cfg(not(target_os = "windows"))]
        {
            Vec::new()
        }
    }

    pub fn stop(&self) {
        let _ = self.stop_checked();
    }

    pub fn stop_checked(&self) -> Result<(), String> {
        #[cfg(target_os = "windows")]
        {
            let mut guard = self.active.lock().unwrap();
            let mut pending = self.pending_restore.lock().unwrap();
            let mut first_err: Option<String> = None;
            if let Some(mut s) = guard.take() {
                if let Err(err) = self.finish_take(&mut s) {
                    if let Some(rest) = s.take_pending_restore() {
                        pending.get_or_insert(rest);
                    }
                    first_err = Some(err);
                }
            }
            if let Some((saved, target)) = pending.take() {
                let (remaining, res) =
                    native::retry_pending_restore(&saved, target.as_deref());
                if let Err(err) = res {
                    if !remaining.is_empty() {
                        *pending = Some((remaining, target));
                    }
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                }
            }
            self.persist_capture(None, pending.as_ref());
            if let Some(err) = first_err {
                return Err(err);
            }
            Ok(())
        }
        #[cfg(not(target_os = "windows"))]
        {
            *self.active.lock().unwrap() = false;
            Ok(())
        }
    }
}

impl Drop for WinAudioBridge {
    fn drop(&mut self) {
        let _ = self.stop_checked();
    }
}

#[cfg(test)]
mod usb_mic_tests {
    use super::pnp_id_matches_vid_pid;

    #[test]
    fn windows_pnp_ancestor_id_matches_usb_vid_pid() {
        assert!(pnp_id_matches_vid_pid(r"USB\VID_1915&PID_1025&MI_00\6&1234", 0x1915, 0x1025));
        assert!(pnp_id_matches_vid_pid(r"usb\vid_1915&pid_1025\7&abc", 0x1915, 0x1025));
        assert!(!pnp_id_matches_vid_pid(r"USB\VID_0416&PID_0602&MI_03\7&1", 0x1915, 0x1025));
        assert!(!pnp_id_matches_vid_pid(r"USB\VID_0000&PID_0000\1", 0, 0));
    }
}
