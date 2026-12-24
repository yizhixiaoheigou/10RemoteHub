//! Privileged macOS USB `0416:0602` LaunchDaemon (`remotehub-mac-helper`).
//!
//! Security & lifecycle (matching 0.3.2 `Daemon.m`):
//! - Runs as root via `/Library/LaunchDaemons/org.remotehub.mac-helper.plist` (installed inside the
//!   single `.pkg` password prompt; no Apple paid Developer Team ID required).
//! - Authenticates every Unix-socket peer via `getpeereid` + `SCDynamicStoreCopyConsoleUser`,
//!   allowing ONLY the active logged-in desktop console user (never root or remote/other users).
//! - Verifies fixed root-owned `0755` `device-capture` and `libusb-1.0.dylib` before spawning.
//! - Enforces a strict 6-second heartbeat lease and 3-second graceful shutdown so macOS kernel
//!   HID drivers are cleanly restored whenever the GUI exits or disconnects.

use remotehub_hal_macos::{
    DEFAULT_AUDIO_PLUGIN_PATH, HELPER_INSTALL_DIR, HELPER_PROTOCOL_VERSION, HELPER_SOCKET_PATH,
    HelperEvent, HelperRequest,
};
use serde_json::{Value, json};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--smoke") {
        println!(
            "{}",
            json!({
                "ok": true,
                "helper": "remotehub-mac-helper",
                "protocol_version": HELPER_PROTOCOL_VERSION,
                "socket": HELPER_SOCKET_PATH,
                "install_dir": HELPER_INSTALL_DIR,
            })
        );
        return ExitCode::SUCCESS;
    }

    #[cfg(target_os = "macos")]
    {
        daemon::run()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (
            HELPER_INSTALL_DIR,
            HELPER_PROTOCOL_VERSION,
            HELPER_SOCKET_PATH,
            HelperEvent::VoiceStart,
            HelperRequest::Ping,
            Value::Null,
        );
        println!("remotehub-mac-helper only runs on macOS.");
        ExitCode::SUCCESS
    }
}

#[cfg(target_os = "macos")]
mod daemon {
    use super::*;
    use std::ffi::c_void;
    use std::fs;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::os::unix::io::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};

    const MAX_HELPER_CONNS: usize = 8;
    const MAX_REQ_LINE_BYTES: usize = 4096;
    const HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(250);

    struct ConnSlot(Arc<AtomicUsize>);

    impl ConnSlot {
        fn try_acquire(counter: &Arc<AtomicUsize>) -> Option<Self> {
            let mut cur = counter.load(Ordering::Acquire);
            loop {
                if cur >= MAX_HELPER_CONNS {
                    return None;
                }
                match counter.compare_exchange_weak(
                    cur,
                    cur + 1,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => return Some(Self(Arc::clone(counter))),
                    Err(actual) => cur = actual,
                }
            }
        }
    }

    impl Drop for ConnSlot {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::AcqRel);
        }
    }

    enum LineRead {
        Line(String),
        Eof,
        Timeout,
        TooLong,
        Error,
    }

    fn read_bounded_line(
        reader: &mut BufReader<UnixStream>,
        max_bytes: usize,
        deadline: Option<Instant>,
    ) -> LineRead {
        let mut buf = Vec::with_capacity(256);
        loop {
            if let Some(dl) = deadline {
                let Some(rem) = dl.checked_duration_since(Instant::now()) else {
                    return LineRead::Timeout;
                };
                let _ = reader.get_ref().set_read_timeout(Some(rem));
            }
            let avail = match reader.fill_buf() {
                Ok(b) if b.is_empty() => {
                    return if buf.is_empty() {
                        LineRead::Eof
                    } else {
                        LineRead::Line(String::from_utf8_lossy(&buf).into_owned())
                    };
                }
                Ok(b) => b,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    if deadline.is_some() {
                        continue;
                    }
                    return LineRead::Timeout;
                }
                Err(_) => return LineRead::Error,
            };
            if let Some(pos) = avail.iter().position(|&b| b == b'\n') {
                let take = pos + 1;
                if buf.len().saturating_add(take) > max_bytes {
                    reader.consume(take);
                    return LineRead::TooLong;
                }
                buf.extend_from_slice(&avail[..take]);
                reader.consume(take);
                return LineRead::Line(String::from_utf8_lossy(&buf).into_owned());
            }
            let len = avail.len();
            if buf.len().saturating_add(len) > max_bytes {
                reader.consume(len);
                return LineRead::TooLong;
            }
            buf.extend_from_slice(avail);
            reader.consume(len);
        }
    }

    #[link(name = "SystemConfiguration", kind = "framework")]
    unsafe extern "C" {
        fn SCDynamicStoreCopyConsoleUser(
            store: *const c_void,
            uid: *mut u32,
            gid: *mut u32,
        ) -> *const c_void;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
    }
    unsafe extern "C" {
        fn getpeereid(fd: i32, euid: *mut u32, egid: *mut u32) -> i32;
    }

    fn is_console_user_peer(stream: &UnixStream) -> bool {
        let mut peer_uid: u32 = 0;
        let mut peer_gid: u32 = 0;
        let rc = unsafe { getpeereid(stream.as_raw_fd(), &mut peer_uid, &mut peer_gid) };
        if rc != 0 || peer_uid == 0 {
            return false;
        }
        let mut console_uid: u32 = 0;
        let mut console_gid: u32 = 0;
        let name = unsafe {
            SCDynamicStoreCopyConsoleUser(std::ptr::null(), &mut console_uid, &mut console_gid)
        };
        if !name.is_null() {
            unsafe { CFRelease(name) };
            peer_uid == console_uid
        } else {
            false
        }
    }

    fn is_protected_root_path(path: &Path, expect_dir: bool) -> bool {
        let Ok(meta) = fs::symlink_metadata(path) else {
            return false;
        };
        let kind_ok = if expect_dir {
            meta.is_dir()
        } else {
            meta.is_file()
        };
        kind_ok && meta.uid() == 0 && (meta.mode() & 0o022) == 0
    }

    const CAPTURE_LOG_DIR: &str = "/Library/Logs/10RemoteHub";
    const CAPTURE_LOG_PATH: &str = "/Library/Logs/10RemoteHub/capture.log";
    const CAPTURE_LOG_MAX_BYTES: u64 = 1024 * 1024;
    /// Minimum spacing between two `device-capture` sessions. Each session detaches and later
    /// re-attaches the receiver's kernel HID driver; rapid cycling panicked IOHIDFamily.
    const MIN_SESSION_SPACING: Duration = Duration::from_secs(5);

    /// Append one line to the root-owned capture log and push it to disk immediately, so the
    /// last steps before a hang or kernel panic survive the reboot. Key and audio payloads are
    /// never logged.
    pub(super) fn capture_log(line: &str) {
        let _ = fs::create_dir_all(CAPTURE_LOG_DIR);
        if fs::metadata(CAPTURE_LOG_PATH).is_ok_and(|m| m.len() > CAPTURE_LOG_MAX_BYTES) {
            let _ = fs::rename(CAPTURE_LOG_PATH, format!("{CAPTURE_LOG_PATH}.1"));
        }
        let Ok(mut f) = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(CAPTURE_LOG_PATH)
        else {
            return;
        };
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| format!("{}.{:03}", d.as_secs(), d.subsec_millis()))
            .unwrap_or_default();
        let _ = writeln!(f, "{stamp} {line}");
        let _ = f.sync_data();
    }

    /// Per-interface key report counts for the capture log (payloads stay unlogged). Twice on
    /// 2026-11-27 a session went silent after the receiver sent `01 86 01 0c`: it still answered
    /// voice syncs but no key worked, and the log could not tell whether reports still arrived.
    #[derive(Default)]
    struct ReportTally {
        counts: [u64; 8],
        last_summary: Option<Instant>,
    }

    impl ReportTally {
        fn note(&mut self, interface: u8, now: Instant) -> Option<String> {
            let slot = self.counts.get_mut(usize::from(interface))?;
            *slot += 1;
            if *slot == 1 {
                return Some(format!("first key report on interface {interface}"));
            }
            if self
                .last_summary
                .is_some_and(|t| now.duration_since(t) < Duration::from_secs(5))
            {
                return None;
            }
            self.last_summary = Some(now);
            let counts: Vec<String> = self
                .counts
                .iter()
                .enumerate()
                .filter(|(_, n)| **n > 0)
                .map(|(i, n)| format!("if{i}={n}"))
                .collect();
            Some(format!("key reports {}", counts.join(" ")))
        }
    }

    fn should_log_capture_line(line: &str) -> bool {
        !(line.starts_with("{\"type\":\"report\"")
            || line.starts_with("{\"type\":\"audio\"")
            || line.starts_with("{\"type\":\"descriptor\""))
    }

    fn translate_capture_line(line: &str) -> Option<HelperEvent> {
        let v: Value = serde_json::from_str(line).ok()?;
        let kind = v.get("type")?.as_str()?;
        match kind {
            "ready" => Some(HelperEvent::Ready {
                interfaces: v.get("interfaces").and_then(Value::as_u64).unwrap_or(4) as u8,
                audio: v.get("audio").and_then(Value::as_bool).unwrap_or(false),
                product: v.get("product").and_then(Value::as_u64).unwrap_or(0x0602) as u16,
            }),
            "descriptor" => Some(HelperEvent::Descriptor {
                interface: v.get("interface")?.as_u64()? as u8,
                hex: v.get("hex")?.as_str()?.to_string(),
            }),
            "report" => Some(HelperEvent::Report {
                interface: v.get("interface")?.as_u64()? as u8,
                hex: v.get("hex")?.as_str()?.to_string(),
            }),
            "audio" => Some(HelperEvent::Audio {
                hex: v.get("hex")?.as_str()?.to_string(),
            }),
            "voice_key" => Some(HelperEvent::VoiceKey {
                down: v.get("down")?.as_bool()?,
            }),
            "start" => Some(HelperEvent::VoiceStart),
            "end" => Some(HelperEvent::VoiceEnd),
            "error" | "warning" => Some(HelperEvent::Error {
                stage: kind.to_string(),
                detail: v
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_string(),
            }),
            _ => None,
        }
    }

    fn stop_child(mut child: Child) {
        // device-capture cancels its reads (up to 2 s), releases five interfaces and re-attaches
        // the kernel HID driver on 'X'; give that time before a kill leaves USB work in flight.
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = child.try_wait() {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
    }

    fn execute_reload_audio_checked(
        peer: &UnixStream,
        last_reload: &Mutex<Option<Instant>>,
    ) -> HelperEvent {
        if !is_console_user_peer(peer) {
            return HelperEvent::ReloadAudioResult {
                ok: false,
                detail: "当前会话无权执行音频服务重载（非控制台登录用户）".to_string(),
            };
        }
        if !Path::new(DEFAULT_AUDIO_PLUGIN_PATH).exists() {
            return HelperEvent::ReloadAudioResult {
                ok: false,
                detail: "未找到虚拟麦克风驱动文件，请重新运行 10RemoteHub 安装包".to_string(),
            };
        }
        {
            let guard = last_reload.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(prev) = *guard {
                if prev.elapsed() < Duration::from_secs(5) {
                    return HelperEvent::ReloadAudioResult {
                        ok: true,
                        detail: "核心音频服务刚刚已重载".to_string(),
                    };
                }
            }
        }
        capture_log("reloading coreaudiod on console user request");
        match Command::new("/usr/bin/killall").arg("coreaudiod").status() {
            Ok(st) if st.success() => {
                // Audit P2-12: only start the 5 s cooldown after `killall` actually succeeded,
                // so a failed reload does not cause immediate retries to falsely report success.
                let mut guard = last_reload.lock().unwrap_or_else(|e| e.into_inner());
                *guard = Some(Instant::now());
                HelperEvent::ReloadAudioResult {
                    ok: true,
                    detail: "已重启核心音频服务".to_string(),
                }
            }
            Ok(st) => HelperEvent::ReloadAudioResult {
                ok: false,
                detail: format!("重启核心音频服务失败（退出码 {:?}）", st.code()),
            },
            Err(e) => HelperEvent::ReloadAudioResult {
                ok: false,
                detail: format!("无法执行音频服务重载：{e}"),
            },
        }
    }

    fn handle_reload_audio(mut stream: UnixStream, last_reload: &Mutex<Option<Instant>>) {
        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
        let ev = execute_reload_audio_checked(&stream, last_reload);
        let _ = writeln!(stream, "{}", serde_json::to_string(&ev).unwrap_or_default());
        let _ = stream.flush();
    }

    fn handle_client(
        stream: UnixStream,
        mut reader: BufReader<UnixStream>,
        initial_req: Option<HelperRequest>,
        last_session: &mut Option<Instant>,
        last_reload: &Mutex<Option<Instant>>,
    ) {
        if !is_console_user_peer(&stream) {
            return;
        }
        let install_dir = Path::new(HELPER_INSTALL_DIR);
        let worker_path = install_dir.join("device-capture");
        let libusb_path = install_dir.join("libusb-1.0.dylib");
        if !is_protected_root_path(install_dir, true)
            || !is_protected_root_path(&worker_path, false)
            || !is_protected_root_path(&libusb_path, false)
        {
            if let Ok(mut w) = stream.try_clone() {
                let err = HelperEvent::Error {
                    stage: "verify".to_string(),
                    detail: "采集组件校验失败，请重新安装 10RemoteHub 安装包".to_string(),
                };
                let _ = writeln!(w, "{}", serde_json::to_string(&err).unwrap_or_default());
            }
            return;
        }

        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(1500)));
        // Audit P2-16: serialize all socket writes (forwarder events, Pong, ReloadAudioResult)
        // through a single mutex so concurrent threads never interleave partial JSON lines.
        let Ok(shared_writer) = stream.try_clone().map(|s| Arc::new(Mutex::new(s))) else {
            return;
        };
        let write_json_line = |writer: &Mutex<UnixStream>, text: &str| -> bool {
            let mut w = writer.lock().unwrap_or_else(|e| e.into_inner());
            writeln!(w, "{text}").is_ok() && w.flush().is_ok()
        };

        if let Some(prev) = *last_session {
            let since = prev.elapsed();
            if since < MIN_SESSION_SPACING {
                capture_log(&format!(
                    "session throttled: waiting {} ms before next capture",
                    (MIN_SESSION_SPACING - since).as_millis()
                ));
                thread::sleep(MIN_SESSION_SPACING - since);
            }
        }
        *last_session = Some(Instant::now());
        capture_log("session start");

        let Ok(mut child) = Command::new(&worker_path)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "en_US.UTF-8")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return;
        };

        let mut child_stdin = child.stdin.take();
        let child_stdout = child.stdout.take();
        let session_alive = Arc::new(AtomicBool::new(true));
        let keys_ready = Arc::new(AtomicBool::new(false));
        let voice_ready = Arc::new(AtomicBool::new(false));

        let alive_bg = Arc::clone(&session_alive);
        let kr_bg = Arc::clone(&keys_ready);
        let vr_bg = Arc::clone(&voice_ready);
        let writer_bg = Arc::clone(&shared_writer);
        let forwarder = thread::spawn(move || {
            let Some(out) = child_stdout else {
                alive_bg.store(false, Ordering::SeqCst);
                return;
            };
            let mut br = BufReader::new(out);
            let mut buf = String::new();
            let mut tally = ReportTally::default();
            let mut voice_audio_frames: u64 = 0;
            while alive_bg.load(Ordering::Relaxed) {
                buf.clear();
                match br.read_line(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if should_log_capture_line(buf.trim()) {
                            capture_log(buf.trim());
                        }
                        if let Some(ev) = translate_capture_line(buf.trim()) {
                            match &ev {
                                HelperEvent::Ready { audio, .. } => {
                                    kr_bg.store(true, Ordering::SeqCst);
                                    vr_bg.store(*audio, Ordering::SeqCst);
                                }
                                HelperEvent::Report { interface, .. } => {
                                    if let Some(msg) = tally.note(*interface, Instant::now()) {
                                        capture_log(&msg);
                                    }
                                }
                                HelperEvent::VoiceStart => {
                                    voice_audio_frames = 0;
                                }
                                HelperEvent::Audio { .. } => {
                                    voice_audio_frames += 1;
                                }
                                HelperEvent::VoiceEnd => {
                                    capture_log(&format!(
                                        "voice take audio_frames={voice_audio_frames}"
                                    ));
                                    voice_audio_frames = 0;
                                }
                                _ => {}
                            }
                            let line = serde_json::to_string(&ev).unwrap_or_default();
                            let ok = {
                                let mut w = writer_bg.lock().unwrap_or_else(|e| e.into_inner());
                                writeln!(w, "{line}").is_ok() && w.flush().is_ok()
                            };
                            if !ok {
                                break;
                            }
                        }
                    }
                }
            }
            alive_bg.store(false, Ordering::SeqCst);
        });

        let mut last_heartbeat = Instant::now();
        let mut pending_first = initial_req;
        while session_alive.load(Ordering::Relaxed) {
            if last_heartbeat.elapsed() > Duration::from_secs(6) {
                break;
            }
            let req = if let Some(first) = pending_first.take() {
                first
            } else {
                match read_bounded_line(&mut reader, MAX_REQ_LINE_BYTES, None) {
                    LineRead::Eof | LineRead::Error | LineRead::TooLong => break,
                    LineRead::Timeout => continue,
                    LineRead::Line(line) => {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let Ok(parsed) = serde_json::from_str::<HelperRequest>(trimmed) else {
                            continue;
                        };
                        parsed
                    }
                }
            };
            match req {
                HelperRequest::Ping => {
                    last_heartbeat = Instant::now();
                    let pong = HelperEvent::Pong {
                        version: HELPER_PROTOCOL_VERSION,
                        keys_ready: keys_ready.load(Ordering::Relaxed),
                        voice_ready: voice_ready.load(Ordering::Relaxed),
                    };
                    let text = serde_json::to_string(&pong).unwrap_or_default();
                    if !write_json_line(&shared_writer, &text) {
                        break;
                    }
                }
                HelperRequest::SetVoice { active } => {
                    last_heartbeat = Instant::now();
                    if let Some(stdin) = child_stdin.as_mut() {
                        let byte = if active { b"S" } else { b"T" };
                        if stdin.write_all(byte).is_err() || stdin.flush().is_err() {
                            break;
                        }
                    }
                }
                HelperRequest::ReloadAudio => {
                    last_heartbeat = Instant::now();
                    let ev = execute_reload_audio_checked(&stream, last_reload);
                    let text = serde_json::to_string(&ev).unwrap_or_default();
                    if !write_json_line(&shared_writer, &text) {
                        break;
                    }
                }
                HelperRequest::Shutdown => break,
            }
        }

        session_alive.store(false, Ordering::SeqCst);
        if let Some(mut stdin) = child_stdin.take() {
            let _ = stdin.write_all(b"X");
            let _ = stdin.flush();
        }
        stop_child(child);
        let _ = forwarder.join();
        capture_log("session end");
    }

    pub fn run() -> ExitCode {
        let sock_path = Path::new(HELPER_SOCKET_PATH);
        let _ = fs::remove_file(sock_path);
        let Ok(listener) = UnixListener::bind(sock_path) else {
            eprintln!("failed to bind {HELPER_SOCKET_PATH}");
            return ExitCode::FAILURE;
        };
        let _ = fs::set_permissions(sock_path, fs::Permissions::from_mode(0o666));

        capture_log("helper started");
        let capture_session_lock: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
        let last_audio_reload: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
        let active_conns = Arc::new(AtomicUsize::new(0));
        for stream in listener.incoming().flatten() {
            let Some(slot) = ConnSlot::try_acquire(&active_conns) else {
                continue;
            };
            let cap_lock = Arc::clone(&capture_session_lock);
            let reload_lock = Arc::clone(&last_audio_reload);
            let _ = thread::spawn(move || {
                let _slot = slot;
                if !is_console_user_peer(&stream) {
                    return;
                }
                let mut peek_reader = BufReader::new(match stream.try_clone() {
                    Ok(s) => s,
                    Err(_) => return,
                });
                let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
                let first_req = match read_bounded_line(
                    &mut peek_reader,
                    MAX_REQ_LINE_BYTES,
                    Some(deadline),
                ) {
                    LineRead::Line(line) => {
                        match serde_json::from_str::<HelperRequest>(line.trim()) {
                            Ok(req) => req,
                            Err(_) => return,
                        }
                    }
                    LineRead::Eof | LineRead::Timeout | LineRead::TooLong | LineRead::Error => {
                        return;
                    }
                };
                match first_req {
                    HelperRequest::ReloadAudio => {
                        handle_reload_audio(stream, &reload_lock);
                    }
                    HelperRequest::Ping => {
                        let mut last_session = match cap_lock.try_lock() {
                            Ok(guard) => guard,
                            Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
                            Err(std::sync::TryLockError::WouldBlock) => {
                                if let Ok(mut w) = stream.try_clone() {
                                    let _ = w.set_write_timeout(Some(Duration::from_millis(500)));
                                    let err = HelperEvent::Error {
                                        stage: "busy".to_string(),
                                        detail: "已有采集会话正在运行".to_string(),
                                    };
                                    let _ = writeln!(
                                        w,
                                        "{}",
                                        serde_json::to_string(&err).unwrap_or_default()
                                    );
                                    let _ = w.flush();
                                }
                                return;
                            }
                        };
                        handle_client(
                            stream,
                            peek_reader,
                            Some(HelperRequest::Ping),
                            &mut last_session,
                            &reload_lock,
                        );
                    }
                    HelperRequest::SetVoice { .. } | HelperRequest::Shutdown => {}
                }
            });
        }
        let _ = fs::remove_file(sock_path);
        ExitCode::SUCCESS
    }
}
