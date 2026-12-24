//! macOS CoreAudio virtual microphone bridge (`RemoteHubAudio.driver`).
//!
//! Feeds 16 kHz mono signed 16-bit LE PCM into `10RemoteHub Audio Feed` via AudioToolbox
//! AudioQueue, and temporarily routes the system default input to `10RemoteHub Microphone`
//! with automatic restoration on `stop()` or Drop.

#[cfg(not(target_os = "macos"))]
use crate::helper_ipc::virtual_mic_plugin_installed;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const MAC_AUDIO_RECOVERY_FILE: &str = "mac-audio-recovery.json";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MacAudioRecovery {
    pub switched_to_uid: String,
    pub original_uid: String,
}

fn persist_recovery_record(dir: &Path, rec: &MacAudioRecovery) {
    if let Ok(bytes) = serde_json::to_vec(rec) {
        let _ = remotehub_core::model::atomic_write_with_mode(
            &dir.join(MAC_AUDIO_RECOVERY_FILE),
            &bytes,
            Some(0o600),
        );
    }
}

fn load_recovery_record(dir: &Path) -> Option<MacAudioRecovery> {
    let raw = std::fs::read(dir.join(MAC_AUDIO_RECOVERY_FILE)).ok()?;
    serde_json::from_slice(&raw).ok()
}

fn clear_recovery_record(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(MAC_AUDIO_RECOVERY_FILE));
}

pub const FEED_DEVICE_NAME: &str = "10RemoteHub Audio Feed";
pub const MIC_DEVICE_NAME: &str = "10RemoteHub Microphone";
pub const MIC_DEVICE_UID: &str = "RemoteHubAudioDevice_UID";

/// macOS IMEs (e.g. DoubaoIme) debounce `kAudioHardwarePropertyDefaultInputDevice` by ~300 ms;
/// waiting 340 ms after switching the default input prevents mid-utterance capture restarts.
pub const MAC_POST_SWITCH_TRIGGER_DELAY_MS: u64 = 340;

/// True when a macOS CoreAudio `kAudioDevicePropertyModelUID` string (e.g.
/// `"Mic Device:1915:1025"`) belongs to the USB device with `(vendor, product)`.
pub fn model_uid_matches_vid_pid(model_uid: &str, vendor: u16, product: u16) -> bool {
    if vendor == 0 && product == 0 {
        return false;
    }
    let suffix = format!(":{vendor:04X}:{product:04X}");
    let up = model_uid.trim().to_ascii_uppercase();
    up.ends_with(&suffix)
}

/// Read-only probe: true when macOS currently exposes an active standard USB audio input device
/// (UAC microphone) belonging to `(vendor, product)`.
pub fn has_usb_audio_mic_for_vid_pid(vendor: u16, product: u16) -> bool {
    #[cfg(target_os = "macos")]
    {
        native::find_usb_audio_mic_for_vid_pid(vendor, product).is_some()
    }
    #[cfg(not(target_os = "macos"))]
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

#[cfg(target_os = "macos")]
mod native {
    use super::*;
    use std::collections::VecDeque;
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::Arc;

    type AudioObjectID = u32;
    type AudioDeviceID = u32;
    type OSStatus = i32;

    const K_AUDIO_OBJECT_SYSTEM_OBJECT: AudioObjectID = 1;
    const K_AUDIO_HARDWARE_PROPERTY_DEVICES: u32 = u32::from_be_bytes(*b"dev#");
    const K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE: u32 = u32::from_be_bytes(*b"dIn ");
    const K_AUDIO_DEVICE_PROPERTY_DEVICE_NAME_CFSTRING: u32 = u32::from_be_bytes(*b"lnam");
    const K_AUDIO_DEVICE_PROPERTY_DEVICE_UID: u32 = u32::from_be_bytes(*b"uid ");
    const K_AUDIO_DEVICE_PROPERTY_MODEL_UID: u32 = u32::from_be_bytes(*b"muid");
    const K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL: u32 = u32::from_be_bytes(*b"glob");
    const K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN: u32 = 0;

    const K_AUDIO_FORMAT_LINEAR_PCM: u32 = u32::from_be_bytes(*b"lpcm");
    const K_LINEAR_PCM_FORMAT_FLAG_IS_SIGNED_INTEGER: u32 = 1 << 2;
    const K_LINEAR_PCM_FORMAT_FLAG_IS_PACKED: u32 = 1 << 3;
    const K_AUDIO_QUEUE_PROPERTY_CURRENT_DEVICE: u32 = u32::from_be_bytes(*b"aqcd");

    #[repr(C)]
    struct AudioObjectPropertyAddress {
        selector: u32,
        scope: u32,
        element: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct AudioStreamBasicDescription {
        sample_rate: f64,
        format_id: u32,
        format_flags: u32,
        bytes_per_packet: u32,
        frames_per_packet: u32,
        bytes_per_frame: u32,
        channels_per_frame: u32,
        bits_per_channel: u32,
        reserved: u32,
    }

    #[repr(C)]
    struct AudioQueueBuffer {
        audio_data_bytes_capacity: u32,
        audio_data: *mut u8,
        audio_data_byte_size: u32,
        user_data: *mut c_void,
        packet_description_capacity: u32,
        packet_descriptions: *mut c_void,
        packet_description_count: u32,
    }

    #[link(name = "CoreAudio", kind = "framework")]
    unsafe extern "C" {
        fn AudioObjectGetPropertyDataSize(
            in_object_id: AudioObjectID,
            in_address: *const AudioObjectPropertyAddress,
            in_qualifier_data_size: u32,
            in_qualifier_data: *const c_void,
            out_data_size: *mut u32,
        ) -> OSStatus;
        fn AudioObjectGetPropertyData(
            in_object_id: AudioObjectID,
            in_address: *const AudioObjectPropertyAddress,
            in_qualifier_data_size: u32,
            in_qualifier_data: *const c_void,
            io_data_size: *mut u32,
            out_data: *mut c_void,
        ) -> OSStatus;
        fn AudioObjectSetPropertyData(
            in_object_id: AudioObjectID,
            in_address: *const AudioObjectPropertyAddress,
            in_qualifier_data_size: u32,
            in_qualifier_data: *const c_void,
            in_data_size: u32,
            in_data: *const c_void,
        ) -> OSStatus;
    }

    #[link(name = "AudioToolbox", kind = "framework")]
    unsafe extern "C" {
        fn AudioQueueNewOutput(
            in_format: *const AudioStreamBasicDescription,
            in_callback_proc: extern "C" fn(*mut c_void, *mut c_void, *mut AudioQueueBuffer),
            in_user_data: *mut c_void,
            in_callback_run_loop: *const c_void,
            in_callback_run_loop_mode: *const c_void,
            in_flags: u32,
            out_aq: *mut *mut c_void,
        ) -> OSStatus;
        fn AudioQueueSetProperty(
            in_aq: *mut c_void,
            in_id: u32,
            in_data: *const c_void,
            in_data_size: u32,
        ) -> OSStatus;
        fn AudioQueueAllocateBuffer(
            in_aq: *mut c_void,
            in_buffer_byte_size: u32,
            out_buffer: *mut *mut AudioQueueBuffer,
        ) -> OSStatus;
        fn AudioQueueEnqueueBuffer(
            in_aq: *mut c_void,
            in_buffer: *mut AudioQueueBuffer,
            in_num_packet_descs: u32,
            in_packet_descs: *const c_void,
        ) -> OSStatus;
        fn AudioQueueStart(in_aq: *mut c_void, in_start_time: *const c_void) -> OSStatus;
        fn AudioQueueStop(in_aq: *mut c_void, in_immediate: u8) -> OSStatus;
        fn AudioQueueDispose(in_aq: *mut c_void, in_immediate: u8) -> OSStatus;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringGetLength(the_string: *const c_void) -> isize;
        fn CFStringGetCString(
            the_string: *const c_void,
            buffer: *mut u8,
            buffer_size: isize,
            encoding: u32,
        ) -> u8;
        fn CFStringCreateWithBytes(
            alloc: *const c_void,
            bytes: *const u8,
            num_bytes: isize,
            encoding: u32,
            is_external: u8,
        ) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    fn cfstring_to_string(cf: *const c_void) -> Option<String> {
        if cf.is_null() {
            return None;
        }
        unsafe {
            let len = CFStringGetLength(cf);
            let cap = (len as usize) * 4 + 1;
            let mut buf = vec![0u8; cap];
            let ok = CFStringGetCString(cf, buf.as_mut_ptr(), cap as isize, K_CF_STRING_ENCODING_UTF8);
            if ok == 0 {
                return None;
            }
            let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            String::from_utf8(buf[..nul].to_vec()).ok()
        }
    }

    fn device_cfstring_prop(dev: AudioDeviceID, selector: u32) -> Option<String> {
        let addr = AudioObjectPropertyAddress {
            selector,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let mut cf: *const c_void = ptr::null();
        let mut sz = std::mem::size_of::<*const c_void>() as u32;
        let st = unsafe {
            AudioObjectGetPropertyData(
                dev,
                &addr,
                0,
                ptr::null(),
                &mut sz,
                (&mut cf as *mut *const c_void).cast(),
            )
        };
        if st != 0 || cf.is_null() {
            return None;
        }
        let s = cfstring_to_string(cf);
        unsafe { CFRelease(cf) };
        s
    }

    fn list_devices() -> Vec<AudioDeviceID> {
        let addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_HARDWARE_PROPERTY_DEVICES,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let mut sz = 0u32;
        if unsafe { AudioObjectGetPropertyDataSize(K_AUDIO_OBJECT_SYSTEM_OBJECT, &addr, 0, ptr::null(), &mut sz) } != 0
            || sz == 0
        {
            return Vec::new();
        }
        let count = (sz as usize) / std::mem::size_of::<AudioDeviceID>();
        let mut ids = vec![0u32; count];
        if unsafe {
            AudioObjectGetPropertyData(
                K_AUDIO_OBJECT_SYSTEM_OBJECT,
                &addr,
                0,
                ptr::null(),
                &mut sz,
                ids.as_mut_ptr().cast(),
            )
        } != 0
        {
            return Vec::new();
        }
        ids
    }

    pub fn device_uid(dev: AudioDeviceID) -> Option<String> {
        device_cfstring_prop(dev, K_AUDIO_DEVICE_PROPERTY_DEVICE_UID)
    }

    pub fn find_device_by_uid(target_uid: &str) -> Option<AudioDeviceID> {
        list_devices().into_iter().find(|&dev| {
            device_cfstring_prop(dev, K_AUDIO_DEVICE_PROPERTY_DEVICE_UID)
                .as_deref()
                == Some(target_uid)
        })
    }

    /// Audit P1-10: recover the user's original default input device if a previous session crashed
    /// (SIGKILL / power loss) while the default input was temporarily switched.
    pub fn recover_default_input_from_disk(dir: &Path) {
        let Some(rec) = load_recovery_record(dir) else {
            return;
        };
        let Some(cur_uid) = get_default_input().and_then(device_uid) else {
            return;
        };
        if cur_uid != rec.switched_to_uid {
            clear_recovery_record(dir);
            return;
        }
        if let Some(orig_id) = find_device_by_uid(&rec.original_uid) {
            if set_default_input(orig_id) {
                clear_recovery_record(dir);
            }
        }
    }

    pub fn find_virtual_mic_device() -> Option<(AudioDeviceID, String)> {
        let devices = list_devices();
        // 1. Exact CoreAudio Device UID exposed by RemoteHubAudio.driver (most reliable)
        for &dev in &devices {
            if let Some(uid) = device_cfstring_prop(dev, K_AUDIO_DEVICE_PROPERTY_DEVICE_UID) {
                if uid == MIC_DEVICE_UID {
                    return Some((dev, uid));
                }
            }
        }
        // 2. Name fallback
        for &dev in &devices {
            if let Some(name) = device_cfstring_prop(dev, K_AUDIO_DEVICE_PROPERTY_DEVICE_NAME_CFSTRING)
            {
                if name.contains(MIC_DEVICE_NAME) || name.contains(FEED_DEVICE_NAME) {
                    if let Some(uid) = device_cfstring_prop(dev, K_AUDIO_DEVICE_PROPERTY_DEVICE_UID) {
                        return Some((dev, uid));
                    }
                }
            }
        }
        None
    }

    const K_AUDIO_DEVICE_PROPERTY_STREAM_CONFIGURATION: u32 = u32::from_be_bytes(*b"slay");
    const K_AUDIO_DEVICE_PROPERTY_SCOPE_INPUT: u32 = u32::from_be_bytes(*b"inpt");
    const K_AUDIO_DEVICE_PROPERTY_SCOPE_OUTPUT: u32 = u32::from_be_bytes(*b"outp");

    #[repr(C)]
    struct AudioBuffer {
        number_channels: u32,
        data_byte_size: u32,
        data: *mut c_void,
    }

    fn device_has_streams_in_scope(dev: AudioDeviceID, scope: u32) -> bool {
        let addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_DEVICE_PROPERTY_STREAM_CONFIGURATION,
            scope,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let mut sz = 0u32;
        if unsafe { AudioObjectGetPropertyDataSize(dev, &addr, 0, ptr::null(), &mut sz) } != 0
            || sz < std::mem::size_of::<u32>() as u32
        {
            return false;
        }
        let mut raw = vec![0u8; sz as usize];
        if unsafe {
            AudioObjectGetPropertyData(dev, &addr, 0, ptr::null(), &mut sz, raw.as_mut_ptr().cast())
        } != 0
        {
            return false;
        }
        if raw.len() < 4 {
            return false;
        }
        let num_buffers = u32::from_ne_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize;
        // On 64-bit macOS AudioBufferList has 4-byte mNumberBuffers + 4-byte padding before AudioBuffer[0].
        let buf_offset = std::mem::align_of::<AudioBuffer>().max(4);
        let buf_size = std::mem::size_of::<AudioBuffer>();
        for i in 0..num_buffers {
            let start = buf_offset + i * buf_size;
            if start + buf_size > raw.len() {
                break;
            }
            let ch = u32::from_ne_bytes([
                raw[start],
                raw[start + 1],
                raw[start + 2],
                raw[start + 3],
            ]);
            if ch > 0 {
                return true;
            }
        }
        false
    }

    fn device_has_output_streams(dev: AudioDeviceID) -> bool {
        device_has_streams_in_scope(dev, K_AUDIO_DEVICE_PROPERTY_SCOPE_OUTPUT)
    }

    fn device_has_input_streams(dev: AudioDeviceID) -> bool {
        device_has_streams_in_scope(dev, K_AUDIO_DEVICE_PROPERTY_SCOPE_INPUT)
    }

    /// Find an active standard USB Audio Class (UAC) microphone matching `(vendor, product)`.
    pub fn find_usb_audio_mic_for_vid_pid(
        vendor: u16,
        product: u16,
    ) -> Option<(AudioDeviceID, String, String)> {
        if vendor == 0 && product == 0 {
            return None;
        }
        for dev in list_devices() {
            if !device_has_input_streams(dev) {
                continue;
            }
            let Some(model_uid) = device_cfstring_prop(dev, K_AUDIO_DEVICE_PROPERTY_MODEL_UID) else {
                continue;
            };
            if model_uid_matches_vid_pid(&model_uid, vendor, product) {
                let uid = device_cfstring_prop(dev, K_AUDIO_DEVICE_PROPERTY_DEVICE_UID)
                    .unwrap_or_else(|| model_uid.clone());
                let name = device_cfstring_prop(dev, K_AUDIO_DEVICE_PROPERTY_DEVICE_NAME_CFSTRING)
                    .unwrap_or_else(|| uid.clone());
                return Some((dev, uid, name));
            }
        }
        None
    }

    pub fn list_output_devices() -> Vec<remotehub_runtime::AudioOutputDeviceInfo> {
        let mut out = Vec::new();
        for dev in list_devices() {
            if !device_has_output_streams(dev) {
                continue;
            }
            let Some(uid) = device_cfstring_prop(dev, K_AUDIO_DEVICE_PROPERTY_DEVICE_UID) else {
                continue;
            };
            let name = device_cfstring_prop(dev, K_AUDIO_DEVICE_PROPERTY_DEVICE_NAME_CFSTRING)
                .unwrap_or_else(|| uid.clone());
            let is_vm = uid == MIC_DEVICE_UID
                || name.contains(MIC_DEVICE_NAME)
                || name.contains(FEED_DEVICE_NAME);
            out.push(remotehub_runtime::AudioOutputDeviceInfo {
                id: uid,
                name,
                is_virtual_mic: is_vm,
            });
        }
        out
    }

    pub fn find_target_output_device(output_device: Option<&str>) -> Option<(AudioDeviceID, String)> {
        if let Some(raw_wanted) = output_device.map(str::trim).filter(|s| !s.is_empty()) {
            let decoded = remotehub_core::model::decode_legacy_v03_output_device(raw_wanted);
            let candidates: Vec<String> = if decoded != raw_wanted {
                vec![raw_wanted.to_ascii_lowercase(), decoded.to_ascii_lowercase()]
            } else {
                vec![raw_wanted.to_ascii_lowercase()]
            };
            for dev in list_devices() {
                if !device_has_output_streams(dev) {
                    continue;
                }
                let uid = device_cfstring_prop(dev, K_AUDIO_DEVICE_PROPERTY_DEVICE_UID);
                let name = device_cfstring_prop(dev, K_AUDIO_DEVICE_PROPERTY_DEVICE_NAME_CFSTRING);
                let matched_uid = uid
                    .as_deref()
                    .is_some_and(|u| candidates.iter().any(|c| u.eq_ignore_ascii_case(c)));
                let matched_name = name
                    .as_deref()
                    .is_some_and(|n| candidates.iter().any(|c| n.eq_ignore_ascii_case(c)));
                if matched_uid || matched_name {
                    if let Some(u) = uid {
                        return Some((dev, u));
                    }
                }
            }
            // Explicit output device was requested and NOT found: NEVER silently fall back to bundled mic!
            return None;
        }
        find_virtual_mic_device()
    }

    fn get_default_input() -> Option<AudioDeviceID> {
        let addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let mut dev: AudioDeviceID = 0;
        let mut sz = std::mem::size_of::<AudioDeviceID>() as u32;
        let st = unsafe {
            AudioObjectGetPropertyData(
                K_AUDIO_OBJECT_SYSTEM_OBJECT,
                &addr,
                0,
                ptr::null(),
                &mut sz,
                (&mut dev as *mut AudioDeviceID).cast(),
            )
        };
        (st == 0 && dev != 0).then_some(dev)
    }

    fn set_default_input(dev: AudioDeviceID) -> bool {
        let addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        unsafe {
            AudioObjectSetPropertyData(
                K_AUDIO_OBJECT_SYSTEM_OBJECT,
                &addr,
                0,
                ptr::null(),
                std::mem::size_of::<AudioDeviceID>() as u32,
                (&dev as *const AudioDeviceID).cast(),
            ) == 0
        }
    }

    struct RingState {
        pcm: Mutex<VecDeque<u8>>,
    }

    extern "C" fn aq_callback(
        user_data: *mut c_void,
        queue: *mut c_void,
        buffer: *mut AudioQueueBuffer,
    ) {
        if user_data.is_null() || queue.is_null() || buffer.is_null() {
            return;
        }
        unsafe {
            let ring = &*(user_data as *const RingState);
            let buf = &mut *buffer;
            let cap = buf.audio_data_bytes_capacity as usize;
            let slice = std::slice::from_raw_parts_mut(buf.audio_data, cap);
            slice.fill(0);
            if let Ok(mut q) = ring.pcm.lock() {
                let n = q.len().min(cap);
                for dst in slice.iter_mut().take(n) {
                    if let Some(b) = q.pop_front() {
                        *dst = b;
                    }
                }
            }
            buf.audio_data_byte_size = cap as u32;
            let _ = AudioQueueEnqueueBuffer(queue, buffer, 0, ptr::null());
        }
    }

    pub struct LiveStream {
        queue: *mut c_void,
        ring: Arc<RingState>,
        raw_ring_ptr: *const RingState,
        mic_id: AudioDeviceID,
        previous_input: Option<AudioDeviceID>,
        state_dir: Option<PathBuf>,
        gain_db: f32,
        /// Total delay (ms) from `LiveStream::start` entry until the OS default-input switch has
        /// settled for `MAC_POST_SWITCH_TRIGGER_DELAY_MS` (compensates for cold CoreAudio setup).
        post_switch_delay_ms: u64,
    }

    unsafe impl Send for LiveStream {}

    impl LiveStream {
        pub fn start(
            gain_db: f32,
            switch_default_input: bool,
            output_device: Option<&str>,
            state_dir: Option<PathBuf>,
        ) -> Result<Self, (String, Option<(AudioDeviceID, AudioDeviceID)>)> {
            let start_t = std::time::Instant::now();
            let (mic_id, feed_uid) = find_target_output_device(output_device).ok_or_else(|| {
                let msg = if let Some(wanted) =
                    output_device.map(str::trim).filter(|s| !s.is_empty())
                {
                    format!("未找到指定的音频输出设备「{wanted}」，请检查音频路由设置。")
                } else {
                    "虚拟麦克风驱动未加载，请重新安装 10RemoteHub 安装包或重启电脑。".to_string()
                };
                (msg, None)
            })?;

            let (previous_input, post_switch_delay_ms) = if switch_default_input {
                let prev = get_default_input().ok_or_else(|| {
                    (
                        "无法读取当前系统默认输入设备，已拒绝改写默认麦克风以保护原设置。"
                            .to_string(),
                        None,
                    )
                })?;
                if prev != mic_id {
                    // Audit P1-10: persist original default input UID BEFORE mutating CoreAudio
                    // so a crash/SIGKILL during speech is cleanly restored on next startup.
                    if let (Some(dir), Some(orig_uid), Some(to_uid)) =
                        (state_dir.as_deref(), device_uid(prev), device_uid(mic_id))
                    {
                        persist_recovery_record(
                            dir,
                            &MacAudioRecovery {
                                switched_to_uid: to_uid,
                                original_uid: orig_uid,
                            },
                        );
                    }
                    if !set_default_input(mic_id) {
                        if let Some(dir) = state_dir.as_deref() {
                            clear_recovery_record(dir);
                        }
                        return Err(("无法切换系统默认输入设备到虚拟麦克风。".to_string(), None));
                    }
                    let switch_overhead_ms = (start_t.elapsed().as_millis() as u64).min(500);
                    (
                        Some(prev),
                        switch_overhead_ms.saturating_add(MAC_POST_SWITCH_TRIGGER_DELAY_MS),
                    )
                } else {
                    (None, 0)
                }
            } else {
                (None, 0)
            };

            let restore_if_still_ours =
                |prev_opt: Option<AudioDeviceID>| -> (&'static str, Option<(AudioDeviceID, AudioDeviceID)>) {
                    if let Some(prev) = prev_opt {
                        match get_default_input() {
                            Some(cur) if cur == mic_id => {
                                if !set_default_input(prev) {
                                    return (
                                        "（警告：恢复原系统默认麦克风失败，请在系统声音设置中手动还原）",
                                        Some((mic_id, prev)),
                                    );
                                }
                                if let Some(dir) = state_dir.as_deref() {
                                    clear_recovery_record(dir);
                                }
                            }
                            Some(_) => {
                                if let Some(dir) = state_dir.as_deref() {
                                    clear_recovery_record(dir);
                                }
                            }
                            None => {
                                return (
                                    "（警告：无法确认是否已恢复原系统默认麦克风，将在下次操作时重试）",
                                    Some((mic_id, prev)),
                                );
                            }
                        }
                    }
                    ("", None)
                };

            let asbd = AudioStreamBasicDescription {
                sample_rate: 16_000.0,
                format_id: K_AUDIO_FORMAT_LINEAR_PCM,
                format_flags: K_LINEAR_PCM_FORMAT_FLAG_IS_SIGNED_INTEGER
                    | K_LINEAR_PCM_FORMAT_FLAG_IS_PACKED,
                bytes_per_packet: 2,
                frames_per_packet: 1,
                bytes_per_frame: 2,
                channels_per_frame: 1,
                bits_per_channel: 16,
                reserved: 0,
            };

            let ring = Arc::new(RingState {
                pcm: Mutex::new(VecDeque::with_capacity(32_000)),
            });
            let raw_ring_ptr = Arc::into_raw(Arc::clone(&ring));
            let mut queue: *mut c_void = ptr::null_mut();

            let st = unsafe {
                AudioQueueNewOutput(
                    &asbd,
                    aq_callback,
                    raw_ring_ptr as *mut c_void,
                    ptr::null(),
                    ptr::null(),
                    0,
                    &mut queue,
                )
            };
            if st != 0 || queue.is_null() {
                unsafe { drop(Arc::from_raw(raw_ring_ptr)) };
                let (note, un_restored) = restore_if_still_ours(previous_input);
                return Err((format!("无法启动虚拟麦克风音频流 (OSStatus={st}){note}"), un_restored));
            }

            let setup_res: Result<(), String> = unsafe {
                let uid_cf = CFStringCreateWithBytes(
                    ptr::null(),
                    feed_uid.as_ptr(),
                    feed_uid.len() as isize,
                    K_CF_STRING_ENCODING_UTF8,
                    0,
                );
                if uid_cf.is_null() {
                    Err("无法构建虚拟麦克风设备标识".to_string())
                } else {
                    let set_st = AudioQueueSetProperty(
                        queue,
                        K_AUDIO_QUEUE_PROPERTY_CURRENT_DEVICE,
                        (&uid_cf as *const *const c_void).cast(),
                        std::mem::size_of::<*const c_void>() as u32,
                    );
                    CFRelease(uid_cf);
                    if set_st != 0 {
                        Err(format!("无法绑定虚拟麦克风输出流 (OSStatus={set_st})"))
                    } else {
                        for _ in 0..3 {
                            let mut buf: *mut AudioQueueBuffer = ptr::null_mut();
                            if AudioQueueAllocateBuffer(queue, 1280, &mut buf) == 0 && !buf.is_null()
                            {
                                std::ptr::write_bytes((*buf).audio_data, 0, 1280);
                                (*buf).audio_data_byte_size = 1280;
                                let _ = AudioQueueEnqueueBuffer(queue, buf, 0, ptr::null());
                            }
                        }
                        let start_st = AudioQueueStart(queue, ptr::null());
                        if start_st != 0 {
                            Err(format!("虚拟麦克风启动失败 (OSStatus={start_st})"))
                        } else {
                            Ok(())
                        }
                    }
                }
            };

            if let Err(err) = setup_res {
                unsafe {
                    let _ = AudioQueueDispose(queue, 1);
                    drop(Arc::from_raw(raw_ring_ptr));
                }
                let (note, un_restored) = restore_if_still_ours(previous_input);
                return Err((format!("{err}{note}"), un_restored));
            }

            Ok(Self {
                queue,
                ring,
                raw_ring_ptr,
                mic_id,
                previous_input,
                state_dir,
                gain_db,
                post_switch_delay_ms,
            })
        }

        /// Switch system default input temporarily to a remote's own standard USB microphone
        /// without starting any AudioQueue playback or requiring `RemoteHubAudio.driver`.
        pub fn start_usb_mic(
            vendor: u16,
            product: u16,
            switch_default_input: bool,
            state_dir: Option<PathBuf>,
        ) -> Result<Self, (String, Option<(AudioDeviceID, AudioDeviceID)>)> {
            let Some((mic_id, mic_uid, _name)) = find_usb_audio_mic_for_vid_pid(vendor, product) else {
                return Err((
                    format!(
                        "未找到遥控器（{vendor:04X}:{product:04X}）对应的 USB 麦克风，请确认接收器已插稳。"
                    ),
                    None,
                ));
            };
            let mut previous_input = None;
            let mut post_switch_delay_ms = 0;
            if switch_default_input {
                if let Some(prev) = get_default_input() {
                    if prev != mic_id {
                        if let (Some(dir), Some(orig_uid)) =
                            (state_dir.as_deref(), device_uid(prev))
                        {
                            persist_recovery_record(
                                dir,
                                &MacAudioRecovery {
                                    switched_to_uid: mic_uid,
                                    original_uid: orig_uid,
                                },
                            );
                        }
                        if set_default_input(mic_id) {
                            previous_input = Some(prev);
                            post_switch_delay_ms = MAC_POST_SWITCH_TRIGGER_DELAY_MS;
                        } else {
                            if let Some(dir) = state_dir.as_deref() {
                                clear_recovery_record(dir);
                            }
                            return Err((
                                "无法临时切换系统默认输入到遥控器的 USB 麦克风，请在系统「声音 → 输入」中检查。".into(),
                                None,
                            ));
                        }
                    }
                }
            }
            Ok(Self {
                queue: ptr::null_mut(),
                ring: Arc::new(RingState {
                    pcm: Mutex::new(VecDeque::new()),
                }),
                raw_ring_ptr: ptr::null(),
                mic_id,
                previous_input,
                state_dir,
                gain_db: 0.0,
                post_switch_delay_ms,
            })
        }

        /// Push PCM into ring buffer; returns `true` when delivered without overflow, `false` when queued audio was dropped.
        pub fn feed(&self, pcm: &[u8]) -> bool {
            let scaled = apply_gain_pcm16_le(pcm, self.gain_db);
            let mut dropped = false;
            if let Ok(mut q) = self.ring.pcm.lock() {
                let len = q.len();
                if len > 64_000 {
                    q.drain(..len - 32_000);
                    dropped = true;
                }
                q.extend(&scaled);
            }
            !dropped
        }

        pub fn post_switch_delay_ms(&self) -> u64 {
            self.post_switch_delay_ms
        }

        pub fn stop_checked(&mut self) -> Result<(), String> {
            // Drain queued tail audio up to 80 ms so the last spoken syllable is not clipped
            if !self.queue.is_null() {
                for _ in 0..8 {
                    let empty = self.ring.pcm.lock().map(|q| q.is_empty()).unwrap_or(true);
                    if empty {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            unsafe {
                if !self.queue.is_null() {
                    let _ = AudioQueueStop(self.queue, 1);
                    let _ = AudioQueueDispose(self.queue, 1);
                    self.queue = ptr::null_mut();
                }
                if !self.raw_ring_ptr.is_null() {
                    drop(Arc::from_raw(self.raw_ring_ptr));
                    self.raw_ring_ptr = ptr::null();
                }
            }
            // Distinguish (a) confirmed restored -> clear, (b) user explicitly switched to another
            // mic -> clear, (c) current default unreadable or restore failed -> KEEP `previous_input`
            // for retry and report truthful error!
            if let Some(prev) = self.previous_input {
                match get_default_input() {
                    Some(cur) if cur == self.mic_id => {
                        if set_default_input(prev) {
                            self.previous_input = None;
                            if let Some(dir) = self.state_dir.as_deref() {
                                clear_recovery_record(dir);
                            }
                        } else {
                            return Err(
                                "录制结束后未能自动还原系统默认麦克风，请在系统「声音 → 输入」中手动切回原麦克风。"
                                    .to_string(),
                            );
                        }
                    }
                    Some(_) => {
                        // User manually switched default microphone during recording; respect their choice.
                        self.previous_input = None;
                        if let Some(dir) = self.state_dir.as_deref() {
                            clear_recovery_record(dir);
                        }
                    }
                    None => {
                        return Err(
                            "录制结束后无法读取当前系统默认麦克风状态，无法确认是否已还原，请在系统「声音 → 输入」中检查。"
                                .to_string(),
                        );
                    }
                }
            }
            Ok(())
        }
        pub fn take_pending_restore(&mut self) -> Option<(AudioDeviceID, AudioDeviceID)> {
            self.previous_input.take().map(|prev| (self.mic_id, prev))
        }
    }

    pub fn restore_pending_default_input(mic_id: AudioDeviceID, prev: AudioDeviceID) -> Result<(), String> {
        match get_default_input() {
            Some(cur) if cur == mic_id => {
                if set_default_input(prev) {
                    Ok(())
                } else {
                    Err(
                        "录制结束后未能自动还原系统默认麦克风，请在系统「声音 → 输入」中手动切回原麦克风。"
                            .to_string(),
                    )
                }
            }
            Some(_) => Ok(()),
            None => Err(
                "录制结束后无法读取当前系统默认麦克风状态，无法确认是否已还原，请在系统「声音 → 输入」中检查。"
                    .to_string(),
            ),
        }
    }

    impl Drop for LiveStream {
        fn drop(&mut self) {
            let _ = self.stop_checked();
        }
    }
}

pub struct MacAudioBridge {
    #[cfg(target_os = "macos")]
    active: Mutex<Option<native::LiveStream>>,
    /// Preserves any un-restored `(virtual_mic_id, original_input_id)` independently across
    /// sessions so a subsequent `start_with_device` NEVER loses the user's original microphone!
    #[cfg(target_os = "macos")]
    pending_restore: Mutex<Option<(u32, u32)>>,
    #[cfg(not(target_os = "macos"))]
    active: Mutex<bool>,
    state_dir: Mutex<Option<PathBuf>>,
}

impl Default for MacAudioBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl MacAudioBridge {
    pub fn new() -> Self {
        Self {
            #[cfg(target_os = "macos")]
            active: Mutex::new(None),
            #[cfg(target_os = "macos")]
            pending_restore: Mutex::new(None),
            #[cfg(not(target_os = "macos"))]
            active: Mutex::new(false),
            state_dir: Mutex::new(None),
        }
    }

    pub fn set_state_dir(&self, dir: &Path) {
        if let Ok(mut guard) = self.state_dir.lock() {
            *guard = Some(dir.to_path_buf());
        }
        #[cfg(target_os = "macos")]
        native::recover_default_input_from_disk(dir);
    }

    fn current_state_dir(&self) -> Option<PathBuf> {
        self.state_dir.lock().ok().and_then(|g| g.clone())
    }

    pub fn is_virtual_mic_ready(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            native::find_virtual_mic_device().is_some()
        }
        #[cfg(not(target_os = "macos"))]
        {
            virtual_mic_plugin_installed(None)
        }
    }

    pub fn is_device_ready(&self, output_device: Option<&str>) -> Result<(), String> {
        let wanted = output_device.map(str::trim).filter(|s| !s.is_empty());
        #[cfg(target_os = "macos")]
        {
            if native::find_target_output_device(wanted).is_some() {
                Ok(())
            } else if let Some(name) = wanted {
                Err(format!(
                    "未找到指定的音频输出设备「{name}」，请检查音频路由设置或改选「用电脑麦克风」。"
                ))
            } else {
                Err(
                    "虚拟麦克风尚未就绪，请在「语音」页检查虚拟麦克风或改选「用电脑麦克风」。"
                        .to_string(),
                )
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            if wanted.is_some() || self.is_virtual_mic_ready() {
                Ok(())
            } else {
                Err(
                    "虚拟麦克风尚未就绪，请在「语音」页检查虚拟麦克风或改选「用电脑麦克风」。"
                        .to_string(),
                )
            }
        }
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
        #[cfg(target_os = "macos")]
        {
            let mut guard = self.active.lock().unwrap();
            let mut pending = self.pending_restore.lock().unwrap();
            if let Some(mut prev) = guard.take() {
                if prev.stop_checked().is_err() {
                    if let Some(pair) = prev.take_pending_restore() {
                        pending.get_or_insert(pair);
                    }
                }
            }
            let state_dir = self.current_state_dir();
            if let Some((mic_id, orig_prev)) = *pending {
                if native::restore_pending_default_input(mic_id, orig_prev).is_ok() {
                    *pending = None;
                    if let Some(dir) = state_dir.as_deref() {
                        clear_recovery_record(dir);
                    }
                }
            }
            let effective_switch = switch_default_input && pending.is_none();
            match native::LiveStream::start_usb_mic(vendor, product, effective_switch, state_dir) {
                Ok(stream) => {
                    *guard = Some(stream);
                    Ok(())
                }
                Err((msg, un_restored)) => {
                    if let Some(pair) = un_restored {
                        pending.get_or_insert(pair);
                    }
                    Err(msg)
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (vendor, product, switch_default_input);
            Err("当前平台暂不支持标准 USB 麦克风自动切换".into())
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
        #[cfg(target_os = "macos")]
        {
            let mut guard = self.active.lock().unwrap();
            let mut pending = self.pending_restore.lock().unwrap();
            if let Some(mut prev) = guard.take() {
                if prev.stop_checked().is_err() {
                    if let Some(pair) = prev.take_pending_restore() {
                        // Preserve the earliest un-restored user mic!
                        pending.get_or_insert(pair);
                    }
                }
            }
            let state_dir = self.current_state_dir();
            if let Some((mic_id, orig_prev)) = *pending {
                if native::restore_pending_default_input(mic_id, orig_prev).is_ok() {
                    *pending = None;
                    if let Some(dir) = state_dir.as_deref() {
                        clear_recovery_record(dir);
                    }
                }
            }
            // If an earlier session's original user microphone is still un-restored, do NOT
            // capture the virtual mic as the new "previous_input" — keep `pending` intact!
            let effective_switch = switch_default_input && pending.is_none();
            match native::LiveStream::start(gain_db, effective_switch, output_device, state_dir) {
                Ok(stream) => {
                    *guard = Some(stream);
                    Ok(())
                }
                Err((msg, un_restored)) => {
                    // Preserve any un-restored default mic even when startup itself failed (R6-14)!
                    if let Some(pair) = un_restored {
                        pending.get_or_insert(pair);
                    }
                    Err(msg)
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (gain_db, switch_default_input, output_device);
            let _ = virtual_mic_plugin_installed(None);
            *self.active.lock().unwrap() = true;
            Ok(())
        }
    }

    pub fn list_output_devices(&self) -> Vec<remotehub_runtime::AudioOutputDeviceInfo> {
        #[cfg(target_os = "macos")]
        {
            native::list_output_devices()
        }
        #[cfg(not(target_os = "macos"))]
        {
            Vec::new()
        }
    }

    pub fn feed_pcm16k(&self, pcm: &[u8]) -> Result<(), String> {
        self.feed_pcm16k_tracked(pcm).map(|_| ())
    }

    pub fn feed_pcm16k_tracked(&self, pcm: &[u8]) -> Result<bool, String> {
        #[cfg(target_os = "macos")]
        {
            if let Some(s) = self.active.lock().unwrap().as_ref() {
                return Ok(s.feed(pcm));
            }
            Ok(true)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = pcm;
            Ok(true)
        }
    }

    pub fn post_switch_trigger_delay_ms(&self) -> u64 {
        #[cfg(target_os = "macos")]
        {
            if let Some(s) = self.active.lock().unwrap().as_ref() {
                return s.post_switch_delay_ms();
            }
        }
        0
    }

    pub fn stop(&self) {
        let _ = self.stop_checked();
    }

    pub fn stop_checked(&self) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        {
            let mut guard = self.active.lock().unwrap();
            let mut pending = self.pending_restore.lock().unwrap();
            let mut first_err: Option<String> = None;
            if let Some(mut s) = guard.take() {
                if let Err(err) = s.stop_checked() {
                    if let Some(pair) = s.take_pending_restore() {
                        pending.get_or_insert(pair);
                    }
                    first_err = Some(err);
                }
            }
            let state_dir = self.current_state_dir();
            if let Some((mic_id, orig_prev)) = *pending {
                match native::restore_pending_default_input(mic_id, orig_prev) {
                    Ok(()) => {
                        *pending = None;
                        if let Some(dir) = state_dir.as_deref() {
                            clear_recovery_record(dir);
                        }
                    }
                    Err(err) => {
                        if first_err.is_none() {
                            first_err = Some(err);
                        }
                    }
                }
            }
            if let Some(err) = first_err {
                return Err(err);
            }
            Ok(())
        }
        #[cfg(not(target_os = "macos"))]
        {
            *self.active.lock().unwrap() = false;
            Ok(())
        }
    }
}

impl Drop for MacAudioBridge {
    fn drop(&mut self) {
        let _ = self.stop_checked();
    }
}

#[cfg(test)]
mod usb_mic_tests {
    use super::{
        MacAudioRecovery, clear_recovery_record, load_recovery_record, model_uid_matches_vid_pid,
        persist_recovery_record,
    };

    #[test]
    fn coreaudio_model_uid_matches_usb_vid_pid_case_insensitively() {
        assert!(model_uid_matches_vid_pid("Mic Device:1915:1025", 0x1915, 0x1025));
        assert!(model_uid_matches_vid_pid("mic device:1915:1025", 0x1915, 0x1025));
        assert!(!model_uid_matches_vid_pid("DJI MIC MINI:2CA3:4011", 0x1915, 0x1025));
        assert!(!model_uid_matches_vid_pid("RemoteHubAudioDevice_ModelUID", 0x1915, 0x1025));
        assert!(!model_uid_matches_vid_pid("Mic Device:0000:0000", 0, 0));
    }

    #[test]
    fn audio_recovery_record_persists_loads_and_clears() {
        let dir = std::env::temp_dir().join(format!("rh-mac-audio-rec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(load_recovery_record(&dir), None);
        let rec = MacAudioRecovery {
            switched_to_uid: "RemoteHubAudioDevice_UID".into(),
            original_uid: "BuiltInMicrophoneDevice".into(),
        };
        persist_recovery_record(&dir, &rec);
        assert_eq!(load_recovery_record(&dir), Some(rec));
        clear_recovery_record(&dir);
        assert_eq!(load_recovery_record(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
