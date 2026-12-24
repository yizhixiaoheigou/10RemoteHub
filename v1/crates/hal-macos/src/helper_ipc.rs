//! Authenticated Unix-domain-socket IPC client & protocol for `remotehub-mac-helper`
//! (privileged macOS USB `0416:0602` collector) and CoreAudio virtual-mic presence probe.

#[cfg(target_os = "macos")]
use remotehub_codec_g7221::Decoder as G7221Decoder;
use remotehub_core::diagnostics::CollectorStage;
#[cfg(target_os = "macos")]
use remotehub_core::hid_reports::HidReports;
#[cfg(target_os = "macos")]
use remotehub_core::model::RawKeyPacket;
#[cfg(target_os = "macos")]
use remotehub_core::protocols::{RECEIVER_0416_0601, RECEIVER_0416_0602};
use remotehub_core::source::SourceEvent;
use remotehub_core::source::HealthCode;
#[cfg(target_os = "macos")]
use remotehub_core::source::{ChannelHealth, SourceStatus, TransportKind};
use serde::{Deserialize, Serialize};
#[cfg(target_os = "macos")]
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "macos")]
use std::sync::mpsc::Receiver;
use std::sync::mpsc::{self, Sender};
#[cfg(target_os = "macos")]
use std::thread;
use std::thread::JoinHandle;
#[cfg(target_os = "macos")]
use std::time::{Duration, Instant};

pub const DEFAULT_AUDIO_PLUGIN_PATH: &str =
    "/Library/Audio/Plug-Ins/HAL/RemoteHubAudio.driver";
pub const HELPER_INSTALL_DIR: &str = "/Library/PrivilegedHelperTools/10RemoteHub";
pub const HELPER_LAUNCHD_PLIST: &str = "/Library/LaunchDaemons/org.remotehub.mac-helper.plist";
pub const HELPER_SOCKET_PATH: &str = "/var/run/org.remotehub.mac-helper.sock";
pub const HELPER_PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HelperRequest {
    Ping,
    SetVoice { active: bool },
    /// Restart macOS `coreaudiod` so an already-installed `RemoteHubAudio.driver` registers
    /// `10RemoteHub Microphone` (Issue #33 cold-boot AMFI recovery).
    ReloadAudio,
    Shutdown,
}

fn default_receiver_product() -> u16 {
    0x0602
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HelperEvent {
    Pong {
        version: u32,
        keys_ready: bool,
        voice_ready: bool,
    },
    Ready {
        interfaces: u8,
        audio: bool,
        #[serde(default = "default_receiver_product")]
        product: u16,
    },
    Descriptor {
        interface: u8,
        hex: String,
    },
    Report {
        interface: u8,
        hex: String,
    },
    Audio {
        hex: String,
    },
    Key {
        trigger: String,
        down: bool,
    },
    /// The receiver's own voice key report (`01 82 03`), see `SourceEvent::ReceiverVoiceKey`.
    VoiceKey {
        down: bool,
    },
    VoiceStart,
    VoicePcm16k {
        bytes: Vec<u8>,
    },
    VoiceEnd,
    ReloadAudioResult {
        ok: bool,
        detail: String,
    },
    Error {
        stage: String,
        detail: String,
    },
}

pub fn virtual_mic_plugin_installed(custom_path: Option<&Path>) -> bool {
    let p = custom_path
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_AUDIO_PLUGIN_PATH));
    p.exists()
}

pub fn mac_helper_installed() -> bool {
    Path::new(HELPER_INSTALL_DIR).join("device-capture").is_file()
        && Path::new(HELPER_LAUNCHD_PLIST).is_file()
}

/// Ask the privileged `remotehub-mac-helper` LaunchDaemon to reload `coreaudiod` without a
/// password prompt (Issue #33: recovers `10RemoteHub Microphone` after macOS 15 cold-boot AMFI
/// race). Returns `Err` when the helper is absent, outdated, or rejects the request so callers
/// can fall back cleanly to a standard macOS admin prompt.
#[cfg(target_os = "macos")]
pub fn reload_coreaudio_via_helper() -> Result<(), String> {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;

    let mut stream = UnixStream::connect(HELPER_SOCKET_PATH)
        .map_err(|e| format!("无法连接系统辅助服务：{e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let req = serde_json::to_string(&HelperRequest::ReloadAudio)
        .map_err(|e| format!("序列化重载请求失败：{e}"))?;
    writeln!(stream, "{req}").map_err(|e| format!("发送重载请求失败：{e}"))?;
    stream
        .flush()
        .map_err(|e| format!("刷新重载请求失败：{e}"))?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let n = reader
        .read_line(&mut line)
        .map_err(|e| format!("读取辅助服务响应失败：{e}"))?;
    if n == 0 {
        return Err("辅助服务未返回结果".to_string());
    }
    match serde_json::from_str::<HelperEvent>(line.trim()) {
        Ok(HelperEvent::ReloadAudioResult { ok: true, .. }) => Ok(()),
        Ok(HelperEvent::ReloadAudioResult { ok: false, detail }) => Err(detail),
        Ok(HelperEvent::Error { detail, .. }) => Err(detail),
        _ => Err("辅助服务版本较旧，不支持一键重载音频服务".to_string()),
    }
}

#[cfg(not(target_os = "macos"))]
pub fn reload_coreaudio_via_helper() -> Result<(), String> {
    Err("仅支持 macOS".to_string())
}

/// Parse structured `(CollectorStage, interface, errno)` from `Capture.c` / helper error messages
/// so open, set-configuration, absent-device, and per-interface claim failures are faithfully distinguished.
pub fn classify_helper_error(stage: &str, detail: &str) -> (CollectorStage, Option<u8>, Option<i32>) {
    let parsed_errno = detail
        .rsplit_once('(')
        .and_then(|(_, tail)| tail.strip_suffix(')'))
        .and_then(|num| num.trim().parse::<i32>().ok());
    let low_stage = stage.to_ascii_lowercase();
    let low_detail = detail.to_ascii_lowercase();
    let combined = format!("{low_stage} {low_detail}");

    let iface = combined
        .split("interface ")
        .nth(1)
        .and_then(|rest| {
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse::<u8>().ok()
        });

    let mapped_stage = if combined.contains("no_device") || combined.contains("not present") {
        CollectorStage::NoDevice
    } else if combined.contains("claim") {
        match iface {
            Some(3) => CollectorStage::VoiceClaimFailed,
            Some(4) => CollectorStage::KeyClaimFailed,
            _ => CollectorStage::ClaimFailed,
        }
    } else if combined.contains("set configuration")
        || combined.contains("read configuration")
        || combined.contains("validate configuration")
        || combined.contains("hid descriptor")
        || combined.contains("open device")
        || combined.contains("detach")
    {
        CollectorStage::SessionError
    } else if combined.contains("voice") && combined.contains("read") {
        CollectorStage::VoiceReadStopped
    } else if combined.contains("read") || combined.contains("transfer") {
        CollectorStage::KeyReadStopped
    } else if combined.contains("command") || combined.contains("write") {
        CollectorStage::CommandFailed
    } else {
        CollectorStage::SessionError
    };

    (mapped_stage, iface, parsed_errno)
}

/// Receiver status after a helper `error`/`warning` line, or `None` when the connection is not
/// affected. `Capture.c` reports a voice handshake the receiver never completed as a `warning`
/// while the session keeps running and keys keep working; v0.3.1 only showed a toast for it.
/// Treating it as a broken connection told the user to replug a receiver that was fine
/// (2026-11-27 19:18, right after switching back to `0416:0602`).
pub fn helper_error_key_status(stage: &str, detail: &str) -> Option<(HealthCode, String)> {
    if stage == "warning" {
        return None;
    }
    if stage == "busy" {
        return Some((
            HealthCode::DeviceBusy,
            "后台采集组件正忙，5 秒后将自动重试。".to_string(),
        ));
    }
    Some(if detail.contains("NO_DEVICE") {
        (HealthCode::WaitingForDevice, "等待 USB 接收器插入。".to_string())
    } else if detail.contains("NOT_FOUND") || detail.contains("read configuration") {
        (
            HealthCode::DriverInterfaceInactive,
            "USB 接收器连接需要重新唤醒，请拔下 USB 接收器重新插入一次。".to_string(),
        )
    } else if detail.contains("ACCESS") || detail.contains("BUSY") {
        (
            HealthCode::DeviceBusy,
            "USB 接收器正被系统或其他程序占用，请稍候或重新插拔一次。".to_string(),
        )
    } else if detail.contains("read HID descriptor") {
        (
            HealthCode::IoError,
            "读取 USB 接收器 HID 描述符失败（设备仍在连接中），请尝试更换直连 USB 口或导出诊断日志反馈。".to_string(),
        )
    } else if detail.contains("validate configuration") || detail.contains("NOT_SUPPORTED") {
        (
            HealthCode::DriverInterfaceInactive,
            "该批次 USB 接收器的接口结构暂未适配，请导出诊断日志反馈以补充适配。".to_string(),
        )
    } else {
        (
            HealthCode::IoError,
            "USB 接收器通信异常，请点击「重新检测」；若仍失败请更换 USB 口或导出诊断日志。".to_string(),
        )
    })
}

/// The receiver must stay needed this long before a session starts (switching remotes back and
/// forth does not open and close it).
pub const RECEIVER_WANT_SETTLE: std::time::Duration = std::time::Duration::from_secs(2);
/// Minimum quiet time between sessions: each one detaches and re-attaches the receiver's kernel
/// HID driver, and fast churn has panicked IOHIDFamily before.
pub const RECEIVER_SESSION_GAP: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WantDecision {
    /// Not needed: open nothing.
    Idle,
    /// Needed, but waiting for the need to settle or for the gap after the last session.
    Settling,
    /// Needed again after a pause: re-arm one attempt.
    BecameWanted,
    /// Proceed with the normal connect policy.
    Go,
}

/// Debounces "is the receiver needed" for the helper client loop.
#[derive(Debug, Clone, Default)]
pub struct ReceiverWantGate {
    wanted_since: Option<std::time::Instant>,
    armed: bool,
    last_end: Option<std::time::Instant>,
}

impl ReceiverWantGate {
    pub fn observe(&mut self, wanted: bool, now: std::time::Instant) -> WantDecision {
        if !wanted {
            self.wanted_since = None;
            self.armed = false;
            return WantDecision::Idle;
        }
        let since = *self.wanted_since.get_or_insert(now);
        if now.duration_since(since) < RECEIVER_WANT_SETTLE
            || self
                .last_end
                .is_some_and(|t| now.duration_since(t) < RECEIVER_SESSION_GAP)
        {
            return WantDecision::Settling;
        }
        if !self.armed {
            self.armed = true;
            return WantDecision::BecameWanted;
        }
        WantDecision::Go
    }

    pub fn on_session_end(&mut self, now: std::time::Instant) {
        self.last_end = Some(now);
    }
}

/// How long the receiver must be missing from the IORegistry before a replug re-arms
/// automatic connection (v0.3.1 `ABSENCE_GRACE`).
pub const RECEIVER_ABSENCE_GRACE: std::time::Duration = std::time::Duration::from_secs(3);
/// Delay before the single automatic retry after a transient USB I/O failure (v0.3.1 `recovery_timer`).
pub const RECEIVER_TRANSIENT_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(750);
/// Delay before the single retry after a timeout: the receiver was usually still being set up by
/// the system (re-enumerated after a previous session handed it back), so give that time.
pub const RECEIVER_TIMEOUT_RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(5);
/// The receiver must be seen present this long before a session takes it over. Handing it back
/// to the system re-enumerates it (~10 s); taking it over while the system HID drivers were still
/// starting timed out (2026-11-27 19:09, right after an update install).
pub const RECEIVER_PRESENT_SETTLE: std::time::Duration = std::time::Duration::from_secs(8);

/// `0416:0602` connection policy ported from v0.3.1 `controller_remotes.py`.
///
/// Every helper session detaches the receiver's kernel HID driver and re-attaches it on exit, so
/// sessions must never be restarted in a loop (two kernel panics in IOHIDFamily on 2026-11-27 were
/// triggered by 1.2 s reconnect churn). Rules:
/// - connect automatically once per plug-in, and only while the receiver is in the IORegistry;
/// - connect only after the receiver has been present for `RECEIVER_PRESENT_SETTLE`;
/// - after a transient `LIBUSB_ERROR_IO` / `NO_DEVICE` / `TIMEOUT`, retry at most once;
/// - any other failure waits for the user's「重新检测」(`request_retry`) or a real replug.
#[derive(Debug, Clone, Default)]
pub struct ReceiverConnectPolicy {
    attempted: bool,
    transient_retries: u8,
    retry_at: Option<std::time::Instant>,
    absent_since: Option<std::time::Instant>,
    present_since: Option<std::time::Instant>,
}

impl ReceiverConnectPolicy {
    pub fn request_retry(&mut self) {
        self.attempted = false;
        self.transient_retries = 0;
        self.retry_at = None;
    }

    pub fn observe_presence(&mut self, present: bool, now: std::time::Instant) {
        if present {
            self.absent_since = None;
            self.present_since.get_or_insert(now);
            return;
        }
        self.present_since = None;
        let since = *self.absent_since.get_or_insert(now);
        if now.duration_since(since) >= RECEIVER_ABSENCE_GRACE {
            // Unplugged for real: the next plug-in starts automatically again.
            self.attempted = false;
            self.transient_retries = 0;
            self.retry_at = None;
        }
    }

    pub fn should_connect(&self, present: bool, now: std::time::Instant) -> bool {
        present
            && !self.attempted
            && self.retry_at.is_none_or(|t| now >= t)
            && self
                .present_since
                .is_none_or(|t| now.duration_since(t) >= RECEIVER_PRESENT_SETTLE)
    }

    pub fn on_attempt(&mut self) {
        self.attempted = true;
        self.retry_at = None;
    }

    /// Audit P2-11: when the root helper replies `stage="busy"` (another session still owns the
    /// capture slot), do NOT burn the single per-plug-in auto-connect attempt — schedule a 5 s
    /// delayed retry automatically.
    pub fn on_helper_busy(&mut self, now: std::time::Instant) {
        self.attempted = false;
        self.retry_at = Some(now + RECEIVER_TIMEOUT_RETRY_DELAY);
    }

    pub fn on_session_end(
        &mut self,
        reached_ready: bool,
        error: Option<&str>,
        now: std::time::Instant,
    ) {
        if reached_ready {
            self.transient_retries = 0;
        }
        let transient = error.is_some_and(is_transient_receiver_error);
        if transient && self.transient_retries < 1 {
            self.transient_retries += 1;
            self.attempted = false;
            let delay = if error.is_some_and(|e| e.contains("LIBUSB_ERROR_TIMEOUT")) {
                RECEIVER_TIMEOUT_RETRY_DELAY
            } else {
                RECEIVER_TRANSIENT_RETRY_DELAY
            };
            self.retry_at = Some(now + delay);
        }
    }

    pub fn waiting_for_user(&self) -> bool {
        self.attempted
    }
}

pub fn is_transient_receiver_error(detail: &str) -> bool {
    detail.contains("LIBUSB_ERROR_IO")
        || detail.contains("LIBUSB_ERROR_NO_DEVICE")
        || detail.contains("LIBUSB_ERROR_TIMEOUT")
}

/// Read-only IORegistry presence check: never opens, claims, or resets the device.
pub fn usb_device_present(vendor: u16, product: u16) -> bool {
    #[cfg(target_os = "macos")]
    {
        io_registry::usb_device_present(vendor, product)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (vendor, product);
        false
    }
}

#[cfg(target_os = "macos")]
mod io_registry {
    use std::ffi::c_void;
    use std::ptr;

    type CFIndex = isize;
    const K_CF_NUMBER_SINT32_TYPE: i32 = 3;
    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithBytes(
            alloc: *const c_void,
            bytes: *const u8,
            num_bytes: CFIndex,
            encoding: u32,
            is_external: u8,
        ) -> *const c_void;
        fn CFNumberCreate(alloc: *const c_void, the_type: i32, value_ptr: *const c_void) -> *const c_void;
        fn CFDictionarySetValue(dict: *mut c_void, key: *const c_void, value: *const c_void);
        fn CFRelease(cf: *const c_void);
    }

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOServiceMatching(name: *const std::ffi::c_char) -> *mut c_void;
        fn IOServiceGetMatchingServices(main_port: u32, matching: *mut c_void, existing: *mut u32) -> i32;
        fn IOIteratorNext(iterator: u32) -> u32;
        fn IOObjectRelease(object: u32) -> i32;
    }

    unsafe fn cf_str(s: &str) -> *const c_void {
        unsafe {
            CFStringCreateWithBytes(
                ptr::null(),
                s.as_ptr(),
                s.len() as CFIndex,
                K_CF_STRING_ENCODING_UTF8,
                0,
            )
        }
    }

    pub fn usb_device_present(vendor: u16, product: u16) -> bool {
        unsafe {
            let matching = IOServiceMatching(c"IOUSBHostDevice".as_ptr());
            if matching.is_null() {
                return false;
            }
            for (key, value) in [("idVendor", vendor as i32), ("idProduct", product as i32)] {
                let k = cf_str(key);
                let v = CFNumberCreate(
                    ptr::null(),
                    K_CF_NUMBER_SINT32_TYPE,
                    (&value as *const i32).cast(),
                );
                if !k.is_null() && !v.is_null() {
                    CFDictionarySetValue(matching, k, v);
                }
                if !k.is_null() {
                    CFRelease(k);
                }
                if !v.is_null() {
                    CFRelease(v);
                }
            }
            let mut iter: u32 = 0;
            // Consumes `matching`.
            if IOServiceGetMatchingServices(0, matching, &mut iter) != 0 || iter == 0 {
                return false;
            }
            let mut found = false;
            loop {
                let svc = IOIteratorNext(iter);
                if svc == 0 {
                    break;
                }
                found = true;
                IOObjectRelease(svc);
            }
            IOObjectRelease(iter);
            found
        }
    }
}

pub fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    let s = hex.trim();
    if s.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for pair in s.as_bytes().chunks_exact(2) {
        let hi = (pair[0] as char).to_digit(16)? as u8;
        let lo = (pair[1] as char).to_digit(16)? as u8;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

/// Lightweight cloneable command handle for `MacHelperCollector` that does NOT own the worker
/// `JoinHandle`, avoiding any self-join deadlock if dropped inside a callback (R6-09).
#[derive(Clone)]
pub struct MacHelperVoiceHandle {
    voice_tx: Sender<bool>,
}

impl MacHelperVoiceHandle {
    pub fn set_voice_active(&self, active: bool) {
        let _ = self.voice_tx.send(active);
    }
}

/// Live client connecting to `/var/run/org.remotehub.mac-helper.sock` to drive the root
/// `device-capture` worker for `0416:0602` (full 5-interface keys including `#` + G.722.1 voice).
pub struct MacHelperCollector {
    stop_flag: Arc<AtomicBool>,
    retry_flag: Arc<AtomicBool>,
    /// Whether the receiver is needed (it belongs to the remote in use, or an add flow tests it).
    /// Off by default: an unneeded receiver is not opened, and an open one is released.
    wanted: Arc<AtomicBool>,
    voice_tx: Sender<bool>,
    worker: Option<JoinHandle<()>>,
}

impl MacHelperCollector {
    pub fn spawn<F>(on_event: F) -> Self
    where
        F: Fn(SourceEvent) + Send + Sync + 'static,
    {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let retry_flag = Arc::new(AtomicBool::new(false));
        let wanted = Arc::new(AtomicBool::new(false));
        let (voice_tx, voice_rx) = mpsc::channel::<bool>();

        #[cfg(target_os = "macos")]
        let worker = {
            let stop_bg = Arc::clone(&stop_flag);
            let retry_bg = Arc::clone(&retry_flag);
            let wanted_bg = Arc::clone(&wanted);
            let cb = Arc::new(on_event);
            thread::Builder::new()
                .name("remotehub-mac-helper-client".to_string())
                .spawn(move || run_client_loop(stop_bg, retry_bg, wanted_bg, voice_rx, cb))
                .ok()
        };

        #[cfg(not(target_os = "macos"))]
        let worker = {
            let _ = (on_event, voice_rx);
            None
        };

        Self {
            stop_flag,
            retry_flag,
            wanted,
            voice_tx,
            worker,
        }
    }

    /// Open the receiver only while it is needed; turning this off ends the session so the
    /// helper releases the receiver. Changes are debounced in the client loop.
    pub fn set_wanted(&self, wanted: bool) {
        self.wanted.store(wanted, Ordering::SeqCst);
    }

    /// User-initiated「重新检测」: re-arm one connection attempt (never loops by itself).
    pub fn request_retry(&self) {
        self.retry_flag.store(true, Ordering::SeqCst);
    }

    pub fn voice_handle(&self) -> MacHelperVoiceHandle {
        MacHelperVoiceHandle {
            voice_tx: self.voice_tx.clone(),
        }
    }

    pub fn set_voice_active(&self, active: bool) {
        let _ = self.voice_tx.send(active);
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(h) = self.worker.take() {
            if h.thread().id() != std::thread::current().id() {
                let _ = h.join();
            }
        }
    }
}

impl Drop for MacHelperCollector {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(target_os = "macos")]
fn receiver_source_id(product: u16) -> String {
    format!("usb:0416:{product:04x}")
}

#[cfg(target_os = "macos")]
fn receiver_status(product: u16, code: HealthCode, hint: &str) -> SourceEvent {
    SourceEvent::StatusChanged(SourceStatus {
        source_id: receiver_source_id(product),
        transport: TransportKind::UsbDirect,
        keys: ChannelHealth::Unavailable {
            code,
            hint: hint.to_string(),
        },
        voice: ChannelHealth::NotApplicable,
        exclusive_keys: false,
    })
}

#[cfg(target_os = "macos")]
fn run_client_loop(
    stop: Arc<AtomicBool>,
    retry: Arc<AtomicBool>,
    wanted: Arc<AtomicBool>,
    voice_rx: Receiver<bool>,
    on_event: Arc<dyn Fn(SourceEvent) + Send + Sync>,
) {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;

    const PRESENCE_POLL: Duration = Duration::from_secs(2);
    let mut policy = ReceiverConnectPolicy::default();
    let mut last_reported: Option<&'static str> = None;
    let report = |last: &mut Option<&'static str>, key: &'static str, ev: SourceEvent| {
        if *last != Some(key) {
            *last = Some(key);
            on_event(ev);
        }
    };
    let mut gate = ReceiverWantGate::default();

    while !stop.load(Ordering::Relaxed) {
        if retry.swap(false, Ordering::SeqCst) {
            policy.request_retry();
            last_reported = None;
        }
        let now = Instant::now();
        // Track presence even while another remote is in use: a receiver we handed back is
        // re-enumerated by the system (~10 s offline), and switching back must still wait for it
        // to settle instead of trusting a presence time from before.
        let present_pid = if usb_device_present(RECEIVER_0416_0602.0, RECEIVER_0416_0602.1) {
            Some(RECEIVER_0416_0602.1)
        } else if usb_device_present(RECEIVER_0416_0601.0, RECEIVER_0416_0601.1) {
            Some(RECEIVER_0416_0601.1)
        } else {
            None
        };
        let present = present_pid.is_some();
        let mut active_pid = present_pid.unwrap_or(RECEIVER_0416_0602.1);
        policy.observe_presence(present, now);
        match gate.observe(wanted.load(Ordering::SeqCst), now) {
            WantDecision::Idle => {
                last_reported = None;
                thread::sleep(Duration::from_millis(200));
                continue;
            }
            WantDecision::Settling => {
                thread::sleep(Duration::from_millis(200));
                continue;
            }
            WantDecision::BecameWanted => {
                // Needed again (remote switched back, or an add flow tests it): allow a fresh
                // attempt even though this plug-in already had one.
                policy.request_retry();
                last_reported = None;
                continue;
            }
            WantDecision::Go => {}
        }
        if !policy.should_connect(present, now) {
            if !present {
                report(
                    &mut last_reported,
                    "absent",
                    receiver_status(active_pid, HealthCode::WaitingForDevice, "等待 USB 接收器插入。"),
                );
            }
            // A failed attempt keeps its error status until「重新检测」or a replug.
            sleep_interruptible_or_retry(&stop, &retry, PRESENCE_POLL);
            continue;
        }

        let Ok(stream) = UnixStream::connect(HELPER_SOCKET_PATH) else {
            // The root helper is not up yet (boot) or not installed; connecting is harmless,
            // so this does not consume the once-per-plug-in attempt.
            report(
                &mut last_reported,
                "helper_missing",
                receiver_status(
                    active_pid,
                    HealthCode::DriverInterfaceInactive,
                    "后台读取组件未运行，请稍候；若持续出现请重新安装 10RemoteHub 安装包。",
                ),
            );
            sleep_interruptible_or_retry(&stop, &retry, PRESENCE_POLL);
            continue;
        };
        policy.on_attempt();
        // A「重新检测」pressed during this session must not re-arm another attempt after it ends.
        retry.store(false, Ordering::SeqCst);
        last_reported = None;
        let mut session_ready = false;
        let mut session_error: Option<String> = None;
        let mut session_busy = false;

        let _ = stream.set_read_timeout(Some(Duration::from_millis(80)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
        let Ok(mut writer) = stream.try_clone() else {
            policy.on_session_end(false, None, Instant::now());
            continue;
        };
        let mut reader = BufReader::new(stream);
        let mut parsers: HashMap<u8, HidReports> = HashMap::new();
        let mut decoder = MacUsbAudioDecoder::new();
        let mut last_ping = Instant::now() - Duration::from_secs(5);
        let mut line = String::new();
        let mut released_unwanted = false;
        let mut restart_requested = false;

        while !stop.load(Ordering::Relaxed) {
            if !wanted.load(Ordering::SeqCst) {
                // Another remote is in use now: end the session so the helper releases the receiver.
                released_unwanted = true;
                break;
            }
            if retry.load(Ordering::SeqCst) {
                // 「重新检测」while connected: the session can be up while the remote is silent
                // (2026-11-27 19:18), so end it; the outer loop re-arms one attempt, still paced
                // by the session gap and the settle time.
                restart_requested = true;
                break;
            }
            if last_ping.elapsed() >= Duration::from_secs(2) {
                let msg = serde_json::to_string(&HelperRequest::Ping).unwrap_or_default();
                if writeln!(writer, "{msg}").is_err() || writer.flush().is_err() {
                    break;
                }
                last_ping = Instant::now();
            }

            while let Ok(active) = voice_rx.try_recv() {
                let msg = serde_json::to_string(&HelperRequest::SetVoice { active })
                    .unwrap_or_default();
                if writeln!(writer, "{msg}").is_err() || writer.flush().is_err() {
                    break;
                }
            }

            match reader.read_line(&mut line) {
                Ok(0) => break, // Helper disconnected
                Ok(_) => {
                    let completed = std::mem::take(&mut line);
                    let trimmed = completed.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let Ok(ev) = serde_json::from_str::<HelperEvent>(trimmed) else {
                        continue;
                    };
                    match ev {
                        HelperEvent::Pong { .. } => {}
                        HelperEvent::Descriptor { interface, hex } => {
                            if let Some(bytes) = decode_hex(&hex) {
                                if let Ok(p) = HidReports::parse(&bytes) {
                                    parsers.insert(interface, p);
                                }
                            }
                        }
                        HelperEvent::Ready { audio, product, .. } => {
                            active_pid = product;
                            decoder.set_product(product);
                            session_ready = true;
                            on_event(SourceEvent::StatusChanged(SourceStatus {
                                source_id: receiver_source_id(active_pid),
                                transport: TransportKind::UsbDirect,
                                keys: ChannelHealth::Ready,
                                voice: if audio {
                                    ChannelHealth::Ready
                                } else {
                                    ChannelHealth::NotApplicable
                                },
                                exclusive_keys: true,
                            }));
                        }
                        HelperEvent::Report { interface, hex } => {
                            if let (Some(parser), Some(bytes)) =
                                (parsers.get_mut(&interface), decode_hex(&hex))
                            {
                                let report_id = parser.has_ids.then(|| bytes.first().copied()).flatten();
                                if let Ok(edges) = parser.decode(&bytes) {
                                    for (trigger, down) in edges {
                                        let parsed_usage = RawKeyPacket::parse_hid_trigger(&trigger);
                                        let raw_packet = RawKeyPacket {
                                            source: "captured".to_string(),
                                            transport: "usb_direct".to_string(),
                                            vendor: RECEIVER_0416_0602.0,
                                            product: active_pid,
                                            interface: Some(interface),
                                            report_id,
                                            usage_page: parsed_usage.map(|(p, _)| p),
                                            usage: parsed_usage.map(|(_, u)| u),
                                            press_hex: if down { hex.clone() } else { String::new() },
                                            release_hex: if down { String::new() } else { hex.clone() },
                                        };
                                        on_event(SourceEvent::Key {
                                            trigger,
                                            down,
                                            raw_packet: Some(raw_packet),
                                        });
                                    }
                                }
                            }
                        }
                        HelperEvent::Key { trigger, down } => {
                            on_event(SourceEvent::Key {
                                trigger,
                                down,
                                raw_packet: None,
                            });
                        }
                        HelperEvent::VoiceKey { down } => {
                            on_event(SourceEvent::ReceiverVoiceKey { down });
                        }
                        HelperEvent::VoiceStart => {
                            decoder.reset();
                            on_event(SourceEvent::VoiceStart);
                        }
                        HelperEvent::Audio { hex } => {
                            if let Some(bytes) = decode_hex(&hex) {
                                if let Some(pcm) = decoder.decode_frame(&bytes) {
                                    on_event(SourceEvent::VoicePcm16k(pcm));
                                }
                            }
                        }
                        HelperEvent::VoicePcm16k { bytes } => {
                            if !bytes.is_empty() {
                                on_event(SourceEvent::VoicePcm16k(bytes));
                            }
                        }
                        HelperEvent::VoiceEnd => {
                            on_event(SourceEvent::VoiceEnd);
                        }
                        HelperEvent::Error { stage, detail } => {
                            if stage == "busy" {
                                session_busy = true;
                            } else if stage == "error" {
                                session_error = Some(detail.clone());
                            }
                            let (diag_stage, diag_iface, parsed_errno) =
                                classify_helper_error(&stage, &detail);
                            on_event(SourceEvent::CollectorDiagnostic {
                                stage: diag_stage,
                                interface: diag_iface,
                                errno: parsed_errno,
                            });
                            let Some((code, hint)) = helper_error_key_status(&stage, &detail)
                            else {
                                continue;
                            };
                            on_event(SourceEvent::StatusChanged(SourceStatus {
                                source_id: receiver_source_id(active_pid),
                                transport: TransportKind::UsbDirect,
                                keys: ChannelHealth::Unavailable { code, hint },
                                voice: ChannelHealth::NotApplicable,
                                exclusive_keys: false,
                            }));
                            if session_busy {
                                break;
                            }
                        }
                        HelperEvent::ReloadAudioResult { .. } => {}
                    }
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    if line.len() > 64 * 1024 {
                        line.clear();
                        break;
                    }
                }
                Err(_) => break,
            }
        }

        let bye = serde_json::to_string(&HelperRequest::Shutdown).unwrap_or_default();
        let _ = writeln!(writer, "{bye}");
        let _ = writer.flush();
        on_event(SourceEvent::Disconnected);
        if session_busy {
            policy.on_helper_busy(Instant::now());
        } else {
            policy.on_session_end(session_ready, session_error.as_deref(), Instant::now());
        }
        gate.on_session_end(Instant::now());
        if session_error.is_none()
            && !session_busy
            && !stop.load(Ordering::Relaxed)
            && !released_unwanted
            && !restart_requested
        {
            on_event(receiver_status(
                active_pid,
                HealthCode::IoError,
                "USB 接收器读取已停止，请点击「重新检测」；若仍失败，请拔下接收器重新插入。",
            ));
        }
    }
}

#[cfg(target_os = "macos")]
struct MacUsbAudioDecoder {
    decoder: G7221Decoder,
    last_seq: Option<u32>,
    is_0601: bool,
}

#[cfg(target_os = "macos")]
impl MacUsbAudioDecoder {
    fn new() -> Self {
        Self {
            decoder: G7221Decoder::new(),
            last_seq: None,
            is_0601: false,
        }
    }

    fn set_product(&mut self, product: u16) {
        self.is_0601 = product == RECEIVER_0416_0601.1;
    }

    fn reset(&mut self) {
        self.decoder.reset();
        self.last_seq = None;
    }

    /// Decode one 64-byte `01 81` frame from `Capture.c`, aligning filler/sequence handling
    /// with `remotehub_core::protocols::Usb0416VoiceSession`:
    /// - For `0416:0601`, drop explicit end frames (`(bytes[2] & 0x0F) == 0 && bytes[3] == 0xFF`)
    ///   and decode `&bytes[6..46]` directly without `bytes[46..50]` sequence/filler checks;
    /// - For `0416:0602`, skip `0xFFFFFFFF` filler frames (`XFDA400_B` / `XFDAG01_B`) and
    ///   reset on genuine counter restart to 0 (not on 8-bit `255 -> 0` wrap or double-0 open).
    fn decode_frame(&mut self, bytes: &[u8]) -> Option<Vec<u8>> {
        if bytes.len() != 64 || bytes[0] != 0x01 || bytes[1] != 0x81 {
            return None;
        }
        if self.is_0601 {
            if (bytes[2] & 0x0F) == 0 && bytes[3] == 0xFF {
                return None;
            }
            return self.decoder.decode(&bytes[6..46]).ok().map(|pcm| pcm.to_vec());
        }
        let seq = u32::from_le_bytes([bytes[46], bytes[47], bytes[48], bytes[49]]);
        if seq == u32::MAX {
            return None;
        }
        let wrapped_u8 = seq == 0 && self.last_seq == Some(255);
        let restarted = seq == 0 && self.last_seq.is_some() && !wrapped_u8;
        if restarted && self.last_seq != Some(0) {
            self.decoder.reset();
        }
        self.last_seq = Some(seq);
        self.decoder.decode(&bytes[6..46]).ok().map(|pcm| pcm.to_vec())
    }
}

#[cfg(target_os = "macos")]
fn sleep_interruptible_or_retry(stop: &AtomicBool, retry: &AtomicBool, total: Duration) {
    let step = Duration::from_millis(50);
    let mut rem = total;
    while !stop.load(Ordering::Relaxed) && !retry.load(Ordering::Relaxed) && !rem.is_zero() {
        let d = rem.min(step);
        thread::sleep(d);
        rem = rem.saturating_sub(d);
    }
}

#[cfg(test)]
mod helper_error_tests {
    use super::*;

    #[test]
    fn classify_helper_error_preserves_operation_interface_and_errno() {
        assert_eq!(
            classify_helper_error("set configuration", "set configuration: LIBUSB_ERROR_ACCESS (-3)"),
            (CollectorStage::SessionError, None, Some(-3))
        );
        assert_eq!(
            classify_helper_error("open", "open device: LIBUSB_ERROR_NO_DEVICE (-4)"),
            (CollectorStage::NoDevice, None, Some(-4))
        );
        assert_eq!(
            classify_helper_error("claim", "claim interface 4: LIBUSB_ERROR_BUSY (-6)"),
            (CollectorStage::KeyClaimFailed, Some(4), Some(-6))
        );
        assert_eq!(
            classify_helper_error("claim", "claim interface 3: LIBUSB_ERROR_ACCESS (-3)"),
            (CollectorStage::VoiceClaimFailed, Some(3), Some(-3))
        );
        assert_eq!(
            classify_helper_error(
                "error",
                "collector read HID descriptor interface 0 length 63: LIBUSB_ERROR_IO (-1)"
            ),
            (CollectorStage::SessionError, Some(0), Some(-1))
        );
        let desc_status = helper_error_key_status(
            "error",
            "collector read HID descriptor interface 0 length 63: LIBUSB_ERROR_IO (-1)",
        )
        .unwrap();
        assert_eq!(desc_status.0, HealthCode::IoError);
        assert!(desc_status.1.contains("HID 描述符"));
    }

    #[test]
    fn voice_handshake_warning_keeps_the_receiver_connected() {
        assert_eq!(helper_error_key_status("warning", "voice handshake timeout"), None);
        assert_eq!(
            helper_error_key_status("error", "voice handshake: LIBUSB_ERROR_IO (-1)").map(|s| s.0),
            Some(HealthCode::IoError)
        );
        assert_eq!(
            helper_error_key_status("error", "open device: LIBUSB_ERROR_NO_DEVICE (-4)").map(|s| s.0),
            Some(HealthCode::WaitingForDevice)
        );
    }

    use std::time::{Duration, Instant};

    #[test]
    fn receiver_policy_connects_once_per_plug_in() {
        let t0 = Instant::now();
        let mut p = ReceiverConnectPolicy::default();
        assert!(!p.should_connect(false, t0), "never connect while the receiver is absent");
        assert!(p.should_connect(true, t0));
        p.on_attempt();
        p.on_session_end(false, Some("collector claim interface 2: LIBUSB_ERROR_ACCESS (-3)"), t0);
        // A hard failure must not be retried on later presence polls.
        for s in 1..60u64 {
            let now = t0 + Duration::from_secs(s * 2);
            p.observe_presence(true, now);
            assert!(!p.should_connect(true, now));
        }
        assert!(p.waiting_for_user());
    }

    #[test]
    fn receiver_is_taken_over_only_after_it_settles_and_a_timeout_retries_once_later() {
        let t0 = Instant::now();
        let mut p = ReceiverConnectPolicy::default();
        // Re-enumerated receiver (after the previous session handed it back): wait 8 s.
        p.observe_presence(true, t0);
        assert!(!p.should_connect(true, t0 + Duration::from_secs(6)), "system drivers still starting");
        assert!(p.should_connect(true, t0 + RECEIVER_PRESENT_SETTLE));
        let t1 = t0 + RECEIVER_PRESENT_SETTLE;
        p.on_attempt();
        p.on_session_end(
            false,
            Some("collector read HID descriptor interface 2 length 52: LIBUSB_ERROR_TIMEOUT (-7)"),
            t1,
        );
        assert!(!p.should_connect(true, t1 + Duration::from_secs(1)), "timeouts wait longer");
        let t2 = t1 + RECEIVER_TIMEOUT_RETRY_DELAY;
        assert!(p.should_connect(true, t2), "one automatic retry");
        p.on_attempt();
        p.on_session_end(false, Some("LIBUSB_ERROR_TIMEOUT"), t2);
        assert!(!p.should_connect(true, t2 + Duration::from_secs(60)), "then wait for the user");
        // Unplugged and plugged back: settle again before taking it over.
        p.observe_presence(false, t2 + Duration::from_secs(61));
        p.observe_presence(false, t2 + Duration::from_secs(65));
        let t3 = t2 + Duration::from_secs(66);
        p.observe_presence(true, t3);
        assert!(!p.should_connect(true, t3 + Duration::from_secs(1)));
        assert!(p.should_connect(true, t3 + RECEIVER_PRESENT_SETTLE));
    }

    #[test]
    fn switching_back_waits_for_the_receiver_the_system_re_enumerated() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut p = ReceiverConnectPolicy::default();
        p.observe_presence(true, t0);
        p.on_attempt();
        // Another remote is used: the session ends and the receiver is handed back, so the
        // system re-enumerates it (offline ~10 s). Presence is still observed meanwhile.
        p.on_session_end(true, None, at(20));
        for s in 21..31 {
            p.observe_presence(false, at(s));
        }
        p.observe_presence(true, at(31));
        // Switched back to 0416 (BecameWanted re-arms one attempt).
        p.request_retry();
        p.observe_presence(true, at(33));
        assert!(!p.should_connect(true, at(33)), "re-enumerated 2 s ago: system drivers still starting");
        assert!(p.should_connect(true, at(31) + RECEIVER_PRESENT_SETTLE));
    }

    #[test]
    fn receiver_policy_retries_transient_io_exactly_once() {
        let t0 = Instant::now();
        let mut p = ReceiverConnectPolicy::default();
        p.on_attempt();
        p.on_session_end(false, Some("collector read receiver: LIBUSB_ERROR_IO (-1)"), t0);
        assert!(!p.should_connect(true, t0), "waits the recovery delay first");
        let t1 = t0 + RECEIVER_TRANSIENT_RETRY_DELAY;
        assert!(p.should_connect(true, t1));
        p.on_attempt();
        p.on_session_end(false, Some("collector read receiver: LIBUSB_ERROR_IO (-1)"), t1);
        assert!(!p.should_connect(true, t1 + Duration::from_secs(10)));
    }

    #[test]
    fn receiver_policy_ready_session_resets_transient_budget() {
        let t0 = Instant::now();
        let mut p = ReceiverConnectPolicy::default();
        p.on_attempt();
        p.on_session_end(false, Some("LIBUSB_ERROR_NO_DEVICE"), t0);
        let t1 = t0 + RECEIVER_TRANSIENT_RETRY_DELAY;
        p.on_attempt();
        // This retry reached ready, then the link dropped transiently: one more retry is allowed.
        p.on_session_end(true, Some("LIBUSB_ERROR_IO"), t1);
        assert!(p.should_connect(true, t1 + RECEIVER_TRANSIENT_RETRY_DELAY));
    }

    #[test]
    fn receiver_is_opened_only_while_needed_and_never_churned() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut g = ReceiverWantGate::default();
        assert_eq!(g.observe(false, at(0)), WantDecision::Idle, "not the remote in use: closed");
        assert_eq!(g.observe(true, at(100)), WantDecision::Settling);
        assert_eq!(g.observe(true, at(1_900)), WantDecision::Settling, "needs 2 s of steady need");
        assert_eq!(g.observe(true, at(2_200)), WantDecision::BecameWanted);
        assert_eq!(g.observe(true, at(2_400)), WantDecision::Go);
        // Switched away: session ends; switching straight back waits out the 5 s gap.
        assert_eq!(g.observe(false, at(3_000)), WantDecision::Idle);
        g.on_session_end(at(3_100));
        assert_eq!(g.observe(true, at(3_200)), WantDecision::Settling);
        assert_eq!(g.observe(true, at(6_000)), WantDecision::Settling, "inside the 5 s gap");
        // Flapping does not restart the settle clock early.
        assert_eq!(g.observe(false, at(6_500)), WantDecision::Idle);
        assert_eq!(g.observe(true, at(6_600)), WantDecision::Settling);
        assert_eq!(g.observe(true, at(8_700)), WantDecision::BecameWanted, "2 s steady and 5 s after end");
    }

    #[test]
    fn receiver_policy_replug_and_user_retry_rearm() {
        let t0 = Instant::now();
        let mut p = ReceiverConnectPolicy::default();
        p.on_attempt();
        p.on_session_end(false, Some("collector claim interface 4: LIBUSB_ERROR_BUSY (-6)"), t0);
        // A brief absence (< grace) does not re-arm.
        p.observe_presence(false, t0);
        p.observe_presence(true, t0 + Duration::from_secs(1));
        assert!(!p.should_connect(true, t0 + Duration::from_secs(1)));
        // A real unplug (>= grace) re-arms the next plug-in.
        p.observe_presence(false, t0 + Duration::from_secs(2));
        p.observe_presence(false, t0 + Duration::from_secs(2) + RECEIVER_ABSENCE_GRACE);
        assert!(p.should_connect(true, t0 + Duration::from_secs(6)));
        p.on_attempt();
        p.on_session_end(false, Some("LIBUSB_ERROR_ACCESS"), t0 + Duration::from_secs(6));
        assert!(!p.should_connect(true, t0 + Duration::from_secs(7)));
        p.request_retry();
        assert!(p.should_connect(true, t0 + Duration::from_secs(7)));
    }

    #[test]
    fn receiver_policy_session_without_error_is_not_retried() {
        let t0 = Instant::now();
        let mut p = ReceiverConnectPolicy::default();
        p.on_attempt();
        p.on_session_end(true, None, t0);
        assert!(!p.should_connect(true, t0 + Duration::from_secs(30)));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_usb_audio_decoder_skips_filler_and_preserves_state_across_u8_wrap() {
        let filler = decode_hex(
            "018100ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
        )
        .unwrap();
        let mut f255 = decode_hex(
            "0181011000006ddab6e52006a144028090d04cee061853e3346c198c77ab8a689784c51a24c660eddfc0aeece9bb010000000001000000000000000000000000",
        )
        .unwrap();
        let mut f0 = decode_hex(
            "018101020000babde6040ef0786ef742b2a464e165776231a820f698baac8d6adccdca77cbd87733a752a2fae9fb020000000001000000000000000000000000",
        )
        .unwrap();
        f255[46..50].copy_from_slice(&255u32.to_le_bytes());
        f0[46..50].copy_from_slice(&0u32.to_le_bytes());

        let mut dec = MacUsbAudioDecoder::new();
        assert!(dec.decode_frame(&filler).is_none(), "filler frame must be skipped");
        let pcm1 = dec.decode_frame(&f255).expect("real frame 255 decodes");
        let pcm2 = dec.decode_frame(&f0).expect("wrapped frame 0 decodes");
        assert_eq!(pcm1.len(), 640);
        assert_eq!(pcm2.len(), 640);
        assert!(dec.decode_frame(&filler).is_none(), "trailing filler must be skipped");

        // Compare against a continuous decoder without reset: 255 -> 0 must match byte-for-byte.
        let mut raw = G7221Decoder::new();
        let _ = raw.decode(&f255[6..46]).unwrap();
        let expected_pcm2 = raw.decode(&f0[6..46]).unwrap().to_vec();
        assert_eq!(pcm2, expected_pcm2, "u8 counter wrap 255->0 must not reset decoder");

        // Genuine restart (e.g. stale seq 12 -> 0) DOES reset decoder.
        let mut f12 = f255.clone();
        f12[46..50].copy_from_slice(&12u32.to_le_bytes());
        dec.reset();
        let _ = dec.decode_frame(&f12).unwrap();
        let pcm_restarted = dec.decode_frame(&f0).unwrap();
        let mut fresh = G7221Decoder::new();
        let expected_fresh = fresh.decode(&f0[6..46]).unwrap().to_vec();
        assert_eq!(pcm_restarted, expected_fresh, "non-wrap restart to 0 resets decoder");
    }
}
