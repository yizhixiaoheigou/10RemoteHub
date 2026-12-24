//! 补键组件 on Windows: keys Windows drops, recovered from BthPort ETW Event 402.
//!
//! Some Bluetooth remotes send input reports Windows' HID stack never delivers (wrong length, or
//! keyboard usages it ignores such as Back `0xF1` and volume `0x80`/`0x81`). BthPort traces every
//! ACL packet (provider `8a1f9517-…`, keyword `HCIRAW`), but reading that trace needs admin and
//! its payload bytes appear only with `EtwLogSensitiveData=1` under
//! `HKLM\SYSTEM\CurrentControlSet\Services\BthPort\Parameters`, effective after a restart.
//!
//! So the component is a LocalSystem service (`10RemoteHubKeyTap`, installed once with UAC by
//! `10RemoteHubDriverService.exe --install-keytap`). It runs the ETW session and serves the app on
//! `127.0.0.1` (port in `%ProgramData%\10RemoteHub\keytap.port`): the app names the remote it
//! talks to (an [`EtwTarget`] line), the service binds that LE connection through the app's own
//! capability query and forwards only that remote's short notifications ([`EtwBinder`]). Nothing
//! from any other Bluetooth device leaves the service.

pub use remotehub_core::recovered_keys::{EtwBinder, EtwBinderEvent, EtwTarget};

/// Windows service name of the 补键组件.
pub const KEYTAP_SERVICE_NAME: &str = "10RemoteHubKeyTap";

/// Installed / running state of the 补键组件.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct KeyTapState {
    pub installed: bool,
    pub running: bool,
    /// Installed, but its BthPort settings were written after this boot: Windows must restart
    /// once before the dropped keys can be read.
    pub restart_needed: bool,
}

#[cfg(target_os = "windows")]
pub use service::{install_keytap, keytap_state, run_keytap_service, uninstall_keytap};
#[cfg(target_os = "windows")]
pub use client::{EtwKeys, EtwKeysEvent, EtwKeysHandle};

/// `%ProgramData%\10RemoteHub\keytap.port`.
#[cfg(target_os = "windows")]
fn port_file() -> std::path::PathBuf {
    let base = std::env::var_os("ProgramData").unwrap_or_else(|| "C:\\ProgramData".into());
    std::path::Path::new(&base).join("10RemoteHub").join("keytap.port")
}

#[cfg(target_os = "windows")]
fn wide(s: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

#[cfg(target_os = "windows")]
mod service {
    use super::{EtwBinder, EtwTarget, KEYTAP_SERVICE_NAME, KeyTapState, port_file, wide};
    use crate::winuhid::ipc_acl;
    use std::io::{BufReader, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Arc, Mutex, OnceLock};
    use std::thread;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Diagnostics::Etw::{
        CONTROLTRACE_HANDLE, CloseTrace, ControlTraceW, EVENT_CONTROL_CODE_ENABLE_PROVIDER,
        EVENT_RECORD, EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_LOGFILEW, EVENT_TRACE_PROPERTIES,
        EVENT_TRACE_REAL_TIME_MODE, EnableTraceEx2, OpenTraceW, PROCESS_TRACE_MODE_EVENT_RECORD,
        PROCESS_TRACE_MODE_REAL_TIME, PROCESSTRACE_HANDLE, PROPERTY_DATA_DESCRIPTOR, ProcessTrace,
        StartTraceW, TdhGetProperty, TdhGetPropertySize, WNODE_FLAG_TRACED_GUID,
    };
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, REG_DWORD, RegCloseKey, RegCreateKeyExW,
        RegDeleteValueW, RegQueryInfoKeyW, RegQueryValueExW, RegSetValueExW,
    };
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, ControlService, CreateServiceW, DeleteService, OpenSCManagerW,
        OpenServiceW, QueryServiceStatus, RegisterServiceCtrlHandlerExW, SC_MANAGER_ALL_ACCESS,
        SC_MANAGER_CONNECT, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_ALL_ACCESS,
        SERVICE_AUTO_START, SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_ERROR_NORMAL,
        SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS, SERVICE_STATUS_HANDLE,
        SERVICE_STOPPED, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS, SetServiceStatus,
        StartServiceCtrlDispatcherW, StartServiceW,
    };
    use windows_sys::core::GUID;

    /// Microsoft-Windows-BTH-BTHPORT.
    const BTHPORT_PROVIDER: GUID = GUID::from_u128(0x8a1f9517_3a8c_4a9e_a018_4f17a200f277);
    const HCIRAW_KEYWORD: u64 = 0x8000_0000_0000_0000;
    const TRACE_LEVEL_INFORMATION: u8 = 4;
    const EVENT_HCIRAW: u16 = 402;
    /// `LogFileMode` flag: `FlushTimer` is in milliseconds (keys must not wait a second).
    const EVENT_TRACE_USE_MS_FLUSH_TIMER: u32 = 0x0000_0010;
    const SESSION_NAME: &str = "10RemoteHub-KeyTap";
    const BTHPORT_PARAMETERS: &str = "SYSTEM\\CurrentControlSet\\Services\\BthPort\\Parameters";
    /// Values that make Event 402 carry payload bytes (applied by BthPort after a restart).
    const BTHPORT_VALUES: [(&str, u32); 3] =
        [("EtwLogSensitiveData", 1), ("MaxEtwBytes", 1024), ("EtwDropLargeEvents", 0)];

    // ---- registry ---------------------------------------------------------------------------

    fn read_dword(key: HKEY, name: &str) -> Option<u32> {
        let (mut ty, mut val, mut len) = (0u32, 0u32, 4u32);
        let n = wide(name);
        // SAFETY: reads one DWORD into `val`.
        let rc = unsafe {
            RegQueryValueExW(key, n.as_ptr(), std::ptr::null(), &mut ty, (&mut val as *mut u32).cast(), &mut len)
        };
        (rc == ERROR_SUCCESS && ty == REG_DWORD).then_some(val)
    }

    fn open_bthport(write: bool) -> Option<HKEY> {
        let path = wide(BTHPORT_PARAMETERS);
        let mut key: HKEY = std::ptr::null_mut();
        let access = if write { KEY_READ | KEY_WRITE } else { KEY_READ };
        // SAFETY: standard create-or-open of a registry key.
        let rc = unsafe {
            RegCreateKeyExW(
                HKEY_LOCAL_MACHINE,
                path.as_ptr(),
                0,
                std::ptr::null(),
                0,
                access,
                std::ptr::null(),
                &mut key,
                std::ptr::null_mut(),
            )
        };
        (rc == ERROR_SUCCESS).then_some(key)
    }

    /// Set the BthPort values; returns whether any changed (a restart is then needed).
    fn configure_bthport() -> Result<bool, String> {
        let key = open_bthport(true).ok_or("无法写入蓝牙驱动参数（需要管理员授权）")?;
        let mut changed = false;
        for (name, value) in BTHPORT_VALUES {
            if read_dword(key, name) == Some(value) {
                continue;
            }
            let n = wide(name);
            // SAFETY: writes one DWORD value.
            let rc = unsafe {
                RegSetValueExW(key, n.as_ptr(), 0, REG_DWORD, (&value as *const u32).cast(), 4)
            };
            if rc != ERROR_SUCCESS {
                unsafe { RegCloseKey(key) };
                return Err(format!("写入蓝牙驱动参数 {name} 失败（错误码 {rc}）"));
            }
            changed = true;
        }
        unsafe { RegCloseKey(key) };
        Ok(changed)
    }

    /// Whether the BthPort parameters were written after this boot: BthPort reads them only when
    /// it loads, so values set since then (by this install or an earlier one) still need a restart.
    fn bthport_written_since_boot() -> bool {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetTickCount64() -> u64;
        }
        let Some(key) = open_bthport(false) else { return false };
        let mut written = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let n = std::ptr::null_mut::<u32>;
        // SAFETY: only the last-write time is requested.
        let rc = unsafe {
            RegQueryInfoKeyW(key, std::ptr::null_mut(), n(), std::ptr::null(), n(), n(), n(), n(), n(), n(), n(), &mut written)
        };
        unsafe { RegCloseKey(key) };
        if rc != ERROR_SUCCESS {
            return false;
        }
        // FILETIME counts 100 ns since 1601; the Unix epoch is 11644473600 s later.
        let written_unix_ms = ((u64::from(written.dwHighDateTime) << 32 | u64::from(written.dwLowDateTime)) / 10_000)
            .saturating_sub(11_644_473_600_000);
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let boot_ms = now_ms.saturating_sub(unsafe { GetTickCount64() });
        written_unix_ms > boot_ms
    }

    fn unconfigure_bthport() {
        if let Some(key) = open_bthport(true) {
            for (name, _) in BTHPORT_VALUES {
                let n = wide(name);
                unsafe { RegDeleteValueW(key, n.as_ptr()) };
            }
            unsafe { RegCloseKey(key) };
        }
    }

    // ---- service install / state -------------------------------------------------------------

    struct Sc(*mut core::ffi::c_void);
    impl Drop for Sc {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CloseServiceHandle(self.0) };
            }
        }
    }

    pub fn keytap_state() -> KeyTapState {
        let mgr = Sc(unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT) });
        if mgr.0.is_null() {
            return KeyTapState::default();
        }
        let name = wide(KEYTAP_SERVICE_NAME);
        let svc = Sc(unsafe { OpenServiceW(mgr.0, name.as_ptr(), SERVICE_QUERY_STATUS) });
        if svc.0.is_null() {
            return KeyTapState::default();
        }
        let mut st: SERVICE_STATUS = unsafe { std::mem::zeroed() };
        let ok = unsafe { QueryServiceStatus(svc.0, &mut st) } != 0;
        KeyTapState {
            installed: true,
            running: ok && st.dwCurrentState == SERVICE_RUNNING,
            restart_needed: bthport_written_since_boot(),
        }
    }

    /// Elevated: set BthPort values, create and start the service. Returns whether a restart is
    /// needed before payload bytes appear.
    pub fn install_keytap(exe: &std::path::Path) -> Result<bool, String> {
        let restart_required = configure_bthport()? || bthport_written_since_boot();
        let mgr = Sc(unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_ALL_ACCESS) });
        if mgr.0.is_null() {
            return Err("无法打开 Windows 服务管理器（需要管理员授权）".into());
        }
        let name = wide(KEYTAP_SERVICE_NAME);
        let mut svc = Sc(unsafe { OpenServiceW(mgr.0, name.as_ptr(), SERVICE_ALL_ACCESS) });
        if svc.0.is_null() {
            let display = wide("10RemoteHub 补键组件");
            let bin = wide(&format!("\"{}\" --keytap-service", exe.display()));
            svc = Sc(unsafe {
                CreateServiceW(
                    mgr.0,
                    name.as_ptr(),
                    display.as_ptr(),
                    SERVICE_ALL_ACCESS,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    bin.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                )
            });
            if svc.0.is_null() {
                let err = unsafe { windows_sys::Win32::Foundation::GetLastError() };
                return Err(format!("创建补键组件服务失败（错误码 {err}）"));
            }
        }
        let mut st: SERVICE_STATUS = unsafe { std::mem::zeroed() };
        let running = unsafe { QueryServiceStatus(svc.0, &mut st) } != 0 && st.dwCurrentState == SERVICE_RUNNING;
        if !running && unsafe { StartServiceW(svc.0, 0, std::ptr::null()) } == 0 {
            let err = unsafe { windows_sys::Win32::Foundation::GetLastError() };
            return Err(format!("启动补键组件服务失败（错误码 {err}）"));
        }
        Ok(restart_required)
    }

    /// Elevated: stop and delete the service, remove the BthPort values.
    pub fn uninstall_keytap() -> Result<(), String> {
        let mgr = Sc(unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_ALL_ACCESS) });
        if !mgr.0.is_null() {
            let name = wide(KEYTAP_SERVICE_NAME);
            let svc = Sc(unsafe { OpenServiceW(mgr.0, name.as_ptr(), SERVICE_ALL_ACCESS) });
            if !svc.0.is_null() {
                let mut st: SERVICE_STATUS = unsafe { std::mem::zeroed() };
                unsafe { ControlService(svc.0, SERVICE_CONTROL_STOP, &mut st) };
                for _ in 0..20 {
                    if unsafe { QueryServiceStatus(svc.0, &mut st) } == 0 || st.dwCurrentState == SERVICE_STOPPED {
                        break;
                    }
                    thread::sleep(Duration::from_millis(200));
                }
                if unsafe { DeleteService(svc.0) } == 0 {
                    let err = unsafe { windows_sys::Win32::Foundation::GetLastError() };
                    return Err(format!("删除补键组件服务失败（错误码 {err}）"));
                }
            }
        }
        unconfigure_bthport();
        let _ = std::fs::remove_file(port_file());
        Ok(())
    }

    // ---- ETW session -------------------------------------------------------------------------

    /// Packets from the ETW callback (which has no context pointer) to the forwarding loop.
    static PACKETS: OnceLock<Mutex<Sender<(u8, Vec<u8>)>>> = OnceLock::new();

    fn property(record: *const EVENT_RECORD, name: &str) -> Option<Vec<u8>> {
        let n = wide(name);
        let desc = PROPERTY_DATA_DESCRIPTOR {
            PropertyName: n.as_ptr() as u64,
            ArrayIndex: u32::MAX,
            Reserved: 0,
        };
        let mut size = 0u32;
        // SAFETY: TDH reads the event record ETW handed to the callback.
        if unsafe { TdhGetPropertySize(record, 0, std::ptr::null(), 1, &desc, &mut size) } != ERROR_SUCCESS || size == 0 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        let rc = unsafe { TdhGetProperty(record, 0, std::ptr::null(), 1, &desc, size, buf.as_mut_ptr()) };
        (rc == ERROR_SUCCESS).then_some(buf)
    }

    unsafe extern "system" fn on_event(record: *mut EVENT_RECORD) {
        // SAFETY: ETW passes a valid record for the duration of the callback.
        let header = unsafe { &(*record).EventHeader };
        if header.EventDescriptor.Id != EVENT_HCIRAW {
            return;
        }
        let packet = match (property(record, "BIP_Type"), property(record, "BIP_Data")) {
            (Some(kind), Some(data)) if kind.len() == 1 => Some((kind[0], data)),
            // Version 0 layout without a manifest: `?? ?? ?? kind | len u32 | data`.
            _ if header.EventDescriptor.Version == 0 => unsafe {
                let len = usize::from((*record).UserDataLength);
                let ptr = (*record).UserData as *const u8;
                if len > 8 && !ptr.is_null() {
                    let raw = std::slice::from_raw_parts(ptr, len);
                    let declared = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]) as usize;
                    (declared == len - 8).then(|| (raw[3], raw[8..].to_vec()))
                } else {
                    None
                }
            },
            _ => None,
        };
        if let (Some(p), Some(tx)) = (packet, PACKETS.get()) {
            let _ = tx.lock().unwrap().send(p);
        }
    }

    struct Session {
        properties: Vec<u8>,
        handle: CONTROLTRACE_HANDLE,
    }

    fn properties_buffer() -> Vec<u8> {
        let name = wide(SESSION_NAME);
        let size = std::mem::size_of::<EVENT_TRACE_PROPERTIES>() + name.len() * 2;
        let mut buf = vec![0u8; size];
        // SAFETY: the buffer is large enough and zeroed; only plain fields are set.
        unsafe {
            let p = buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
            (*p).Wnode.BufferSize = size as u32;
            (*p).Wnode.Flags = WNODE_FLAG_TRACED_GUID;
            (*p).Wnode.ClientContext = 1;
            (*p).LogFileMode = EVENT_TRACE_REAL_TIME_MODE | EVENT_TRACE_USE_MS_FLUSH_TIMER;
            (*p).FlushTimer = 20;
            (*p).BufferSize = 16;
            (*p).LoggerNameOffset = std::mem::size_of::<EVENT_TRACE_PROPERTIES>() as u32;
        }
        buf
    }

    fn start_session() -> Result<Session, String> {
        let name = wide(SESSION_NAME);
        let mut properties = properties_buffer();
        let mut handle = CONTROLTRACE_HANDLE { Value: 0 };
        // A session left over from a previous run is stopped first.
        let mut rc = unsafe { StartTraceW(&mut handle, name.as_ptr(), properties.as_mut_ptr().cast()) };
        if rc == 183 {
            let mut stop = properties_buffer();
            unsafe {
                ControlTraceW(CONTROLTRACE_HANDLE { Value: 0 }, name.as_ptr(), stop.as_mut_ptr().cast(), EVENT_TRACE_CONTROL_STOP)
            };
            properties = properties_buffer();
            rc = unsafe { StartTraceW(&mut handle, name.as_ptr(), properties.as_mut_ptr().cast()) };
        }
        if rc != ERROR_SUCCESS {
            return Err(format!("StartTrace failed: {rc}"));
        }
        let rc = unsafe {
            EnableTraceEx2(
                handle,
                &BTHPORT_PROVIDER,
                EVENT_CONTROL_CODE_ENABLE_PROVIDER,
                TRACE_LEVEL_INFORMATION,
                HCIRAW_KEYWORD,
                0,
                0,
                std::ptr::null(),
            )
        };
        if rc != ERROR_SUCCESS {
            let mut stop = properties_buffer();
            unsafe { ControlTraceW(handle, name.as_ptr(), stop.as_mut_ptr().cast(), EVENT_TRACE_CONTROL_STOP) };
            return Err(format!("EnableTraceEx2 failed: {rc}"));
        }
        Ok(Session { properties, handle })
    }

    impl Drop for Session {
        fn drop(&mut self) {
            let name = wide(SESSION_NAME);
            unsafe {
                ControlTraceW(self.handle, name.as_ptr(), self.properties.as_mut_ptr().cast(), EVENT_TRACE_CONTROL_STOP)
            };
        }
    }

    /// Blocks while the session delivers events (until it is stopped).
    fn consume() -> Result<(), String> {
        let mut name = wide(SESSION_NAME);
        let mut logfile: EVENT_TRACE_LOGFILEW = unsafe { std::mem::zeroed() };
        logfile.LoggerName = name.as_mut_ptr();
        logfile.Anonymous1.ProcessTraceMode = PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
        logfile.Anonymous2.EventRecordCallback = Some(on_event);
        let handle: PROCESSTRACE_HANDLE = unsafe { OpenTraceW(&mut logfile) };
        if handle.Value == u64::MAX {
            return Err("OpenTrace failed".into());
        }
        let rc = unsafe { ProcessTrace(&handle, 1, std::ptr::null(), std::ptr::null()) };
        unsafe { CloseTrace(handle) };
        if rc == ERROR_SUCCESS { Ok(()) } else { Err(format!("ProcessTrace failed: {rc}")) }
    }

    // ---- serving the app -----------------------------------------------------------------------

    fn diag(line: &str) {
        let path = port_file().with_file_name("keytap.log");
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if std::fs::metadata(&path).is_ok_and(|m| m.len() >= 256 * 1024) {
            let _ = std::fs::rename(&path, path.with_extension("log.1"));
        }
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(f, "{ts:.3} {line}");
        }
    }

    const MAX_KEYTAP_CLIENTS: usize = 4;
    const KEYTAP_AUTH_TIMEOUT: Duration = Duration::from_secs(3);
    const KEYTAP_MAX_LINE_BYTES: usize = 1024;

    struct KeyTapConnSlot(Arc<AtomicUsize>);
    impl KeyTapConnSlot {
        fn try_acquire(counter: &Arc<AtomicUsize>) -> Option<Self> {
            let mut cur = counter.load(Ordering::Relaxed);
            loop {
                if cur >= MAX_KEYTAP_CLIENTS {
                    return None;
                }
                match counter.compare_exchange_weak(
                    cur,
                    cur + 1,
                    Ordering::SeqCst,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => return Some(Self(Arc::clone(counter))),
                    Err(next) => cur = next,
                }
            }
        }
    }
    impl Drop for KeyTapConnSlot {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Serve one authenticated app connection at a time: read its target lines, write its remote's reports.
    /// Audit P1-2 + P2-9: requires per-launch random `AUTH <token>` before accepting targets or
    /// claiming the active slot, and tags each connection with a monotonic `conn_id` so a stale
    /// disconnecting reader thread can never wipe out a newer connection.
    fn serve(
        listener: TcpListener,
        expected_token: String,
        packets: Receiver<(u8, Vec<u8>)>,
        stop: Arc<AtomicBool>,
    ) {
        let client: Arc<Mutex<Option<(u64, TcpStream, EtwBinder)>>> = Arc::new(Mutex::new(None));
        let accept_client = Arc::clone(&client);
        let accept_stop = Arc::clone(&stop);
        let next_conn_id = Arc::new(AtomicU64::new(1));
        let active_conns = Arc::new(AtomicUsize::new(0));
        thread::spawn(move || {
            for stream in listener.incoming() {
                if accept_stop.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let Some(slot) = KeyTapConnSlot::try_acquire(&active_conns) else {
                    let _ = stream.shutdown(Shutdown::Both);
                    continue;
                };
                let read_client = Arc::clone(&accept_client);
                let tok = expected_token.clone();
                let conn_ids = Arc::clone(&next_conn_id);
                let conn_stop = Arc::clone(&accept_stop);
                thread::spawn(move || {
                    let _slot = slot;
                    let _ = stream.set_nodelay(true);
                    let _ = stream.set_read_timeout(Some(KEYTAP_AUTH_TIMEOUT));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                    let Ok(reader_stream) = stream.try_clone() else {
                        return;
                    };
                    let mut writer = stream;
                    let mut reader = BufReader::new(reader_stream);
                    let auth_deadline = Instant::now() + KEYTAP_AUTH_TIMEOUT;
                    let auth_line = match ipc_acl::read_bounded_line(
                        &mut reader,
                        KEYTAP_MAX_LINE_BYTES,
                        Some(auth_deadline),
                    ) {
                        Ok(Some(l)) => l,
                        _ => return,
                    };
                    let authed = auth_line
                        .trim()
                        .strip_prefix("AUTH ")
                        .is_some_and(|t| t.trim() == tok);
                    if !authed {
                        let _ = writer.write_all(b"ERR unauthorized\n");
                        let _ = writer.flush();
                        return;
                    }
                    if writer.write_all(b"OK\n").is_err() || writer.flush().is_err() {
                        return;
                    }
                    let _ = reader.get_ref().set_read_timeout(Some(Duration::from_secs(30)));
                    let my_id = conn_ids.fetch_add(1, Ordering::SeqCst);
                    diag("app connected");
                    *read_client.lock().unwrap_or_else(|e| e.into_inner()) =
                        Some((my_id, writer, EtwBinder::default()));

                    while !conn_stop.load(Ordering::SeqCst) {
                        let line = match ipc_acl::read_bounded_line(
                            &mut reader,
                            KEYTAP_MAX_LINE_BYTES,
                            None,
                        ) {
                            Ok(None) => break,
                            Ok(Some(l)) => l,
                            Err(e)
                                if e.kind() == std::io::ErrorKind::WouldBlock
                                    || e.kind() == std::io::ErrorKind::TimedOut =>
                            {
                                continue;
                            }
                            Err(_) => break,
                        };
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let target = EtwTarget::from_line(trimmed);
                        diag(&match &target {
                            Some(t) => format!("target set tx={:x}", t.tx_handle),
                            None => "target cleared".into(),
                        });
                        let mut guard = read_client.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some((id, stream, binder)) = guard.as_mut() {
                            if *id != my_id {
                                break;
                            }
                            for ev in binder.set_target(target) {
                                let _ = writeln!(stream, "{}", ev.to_line());
                            }
                        } else {
                            break;
                        }
                    }
                    diag("app disconnected");
                    let mut guard = read_client.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.as_ref().is_some_and(|(id, _, _)| *id == my_id) {
                        *guard = None;
                    }
                });
            }
        });
        while !stop.load(Ordering::SeqCst) {
            let Ok((kind, data)) = packets.recv_timeout(Duration::from_millis(500)) else {
                continue;
            };
            let mut guard = client.lock().unwrap_or_else(|e| e.into_inner());
            let Some((_, stream, binder)) = guard.as_mut() else { continue };
            let was_bound = binder.is_bound();
            let events = binder.on_packet(kind, &data);
            if binder.is_bound() != was_bound {
                diag(if binder.is_bound() { "bound" } else { "unbound" });
            }
            for ev in events {
                if writeln!(stream, "{}", ev.to_line()).is_err() {
                    *guard = None;
                    break;
                }
            }
        }
    }

    // ---- service plumbing ----------------------------------------------------------------------

    static STATUS_HANDLE: OnceLock<usize> = OnceLock::new();
    static STOP: OnceLock<Arc<AtomicBool>> = OnceLock::new();

    fn report(state: u32) {
        let Some(&h) = STATUS_HANDLE.get() else { return };
        let mut st: SERVICE_STATUS = unsafe { std::mem::zeroed() };
        st.dwServiceType = SERVICE_WIN32_OWN_PROCESS;
        st.dwCurrentState = state;
        st.dwControlsAccepted = if state == SERVICE_RUNNING { SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN } else { 0 };
        unsafe { SetServiceStatus(h as SERVICE_STATUS_HANDLE, &st) };
    }

    unsafe extern "system" fn control(code: u32, _: u32, _: *mut core::ffi::c_void, _: *mut core::ffi::c_void) -> u32 {
        if code == SERVICE_CONTROL_STOP || code == SERVICE_CONTROL_SHUTDOWN {
            if let Some(stop) = STOP.get() {
                stop.store(true, Ordering::SeqCst);
            }
            // Ending the session makes ProcessTrace return.
            let name = wide(SESSION_NAME);
            let mut props = properties_buffer();
            unsafe {
                ControlTraceW(CONTROLTRACE_HANDLE { Value: 0 }, name.as_ptr(), props.as_mut_ptr().cast(), EVENT_TRACE_CONTROL_STOP)
            };
        }
        ERROR_SUCCESS
    }

    fn run_body() {
        let stop = Arc::clone(STOP.get_or_init(|| Arc::new(AtomicBool::new(false))));
        let (tx, rx) = channel();
        let _ = PACKETS.set(Mutex::new(tx));
        let listener = match TcpListener::bind("127.0.0.1:0") {
            Ok(l) => l,
            Err(e) => {
                diag(&format!("listen failed: {e}"));
                return;
            }
        };
        let token = uuid::Uuid::new_v4().simple().to_string();
        if let Ok(addr) = listener.local_addr() {
            let path = port_file();
            if let Err(e) =
                ipc_acl::write_ipc_port_file(&path, &format!("{}\n{}\n", addr.port(), token))
            {
                diag(&format!("port file write failed: {e}"));
                return;
            }
        }
        let serve_stop = Arc::clone(&stop);
        thread::spawn(move || serve(listener, token, rx, serve_stop));
        while !stop.load(Ordering::SeqCst) {
            match start_session() {
                Ok(session) => {
                    diag("trace started");
                    if let Err(e) = consume() {
                        diag(&e);
                    }
                    drop(session);
                }
                Err(e) => diag(&e),
            }
            if !stop.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_secs(5));
            }
        }
        let _ = std::fs::remove_file(port_file());
    }

    unsafe extern "system" fn service_main(_: u32, _: *mut *mut u16) {
        let name = wide(KEYTAP_SERVICE_NAME);
        let h = unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(control), std::ptr::null()) };
        if h.is_null() {
            return;
        }
        let _ = STATUS_HANDLE.set(h as usize);
        report(SERVICE_RUNNING);
        run_body();
        report(SERVICE_STOPPED);
    }

    /// Entry point of `10RemoteHubDriverService.exe --keytap-service` (started by the SCM).
    pub fn run_keytap_service() -> Result<(), String> {
        let mut name = wide(KEYTAP_SERVICE_NAME);
        let table = [
            SERVICE_TABLE_ENTRYW {
                lpServiceName: name.as_mut_ptr(),
                lpServiceProc: Some(service_main),
            },
            SERVICE_TABLE_ENTRYW {
                lpServiceName: std::ptr::null_mut(),
                lpServiceProc: None,
            },
        ];
        if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
            let err = unsafe { windows_sys::Win32::Foundation::GetLastError() };
            return Err(format!("StartServiceCtrlDispatcher failed: {err}"));
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
mod client {
    use super::{EtwBinderEvent, EtwTarget, port_file};
    use remotehub_core::model::RawKeyPacket;
    use remotehub_core::recovered_keys::KeyRecovery;
    use remotehub_core::source::SourceEvent;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpStream;
    use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    #[derive(Debug, Clone, PartialEq)]
    pub enum EtwKeysEvent {
        Source(SourceEvent),
        /// The remote's notifications arrive without bytes: restart Windows once.
        RestartNeeded,
        /// The service now knows the target; it binds on the link's next capability query.
        TargetSent,
    }

    enum Cmd {
        Line(u64, String),
        Closed(u64),
        SetTarget(Option<EtwTarget>),
        SetDevice(u16, u16),
        NativeDown,
        Shutdown,
    }

    fn connect(tx: &Sender<Cmd>, generation: u64) -> Option<TcpStream> {
        let content = std::fs::read_to_string(port_file()).ok()?;
        let (port, token) = crate::winuhid::parse_port_file_content(&content)?;
        let mut stream =
            TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(1))
                .ok()?;
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
        writeln!(stream, "AUTH {token}").ok()?;
        stream.flush().ok()?;
        let reader_clone = stream.try_clone().ok()?;
        let mut reader = BufReader::new(reader_clone);
        let mut ack = String::new();
        reader.read_line(&mut ack).ok()?;
        if ack.trim() != "OK" {
            return None;
        }
        let _ = reader.get_ref().set_read_timeout(None);
        let tx = tx.clone();
        thread::spawn(move || {
            for line in reader.lines() {
                let Ok(line) = line else { break };
                if tx.send(Cmd::Line(generation, line)).is_err() {
                    return;
                }
            }
            let _ = tx.send(Cmd::Closed(generation));
        });
        Some(stream)
    }

    fn run(rx: Receiver<Cmd>, tx: Sender<Cmd>, on_event: Box<dyn Fn(EtwKeysEvent) + Send>) {
        let epoch = Instant::now();
        let now = || epoch.elapsed().as_millis() as u64;
        let mut recovery = KeyRecovery::new("gatt");
        let mut target: Option<EtwTarget> = None;
        let mut device = (0u16, 0u16);
        let mut stream: Option<(u64, TcpStream)> = None;
        let mut generation = 0u64;
        let mut next_connect = Instant::now();
        let mut restart_reported = false;
        loop {
            let mut edges = Vec::new();
            let mut extra = Vec::new();
            match rx.recv_timeout(Duration::from_millis(30)) {
                Ok(Cmd::Line(g, line)) if stream.as_ref().is_some_and(|(sg, _)| *sg == g) => {
                    match EtwBinderEvent::from_line(&line) {
                        Some(EtwBinderEvent::Report { handle, value }) => {
                            edges = recovery.on_report(handle, &value, now());
                        }
                        Some(EtwBinderEvent::Unbound) => edges = recovery.reset(),
                        Some(EtwBinderEvent::Truncated) if !restart_reported => {
                            restart_reported = true;
                            extra.push(EtwKeysEvent::RestartNeeded);
                        }
                        _ => {}
                    }
                }
                Ok(Cmd::Line(..)) => {}
                Ok(Cmd::Closed(g)) => {
                    if stream.as_ref().is_some_and(|(sg, _)| *sg == g) {
                        stream = None;
                        edges = recovery.reset();
                        next_connect = Instant::now() + Duration::from_secs(3);
                    }
                }
                Ok(Cmd::SetTarget(t)) => {
                    edges = recovery.reset();
                    target = t;
                    if let Some((_, s)) = stream.as_mut() {
                        let line = target.as_ref().map_or_else(|| "target none".to_string(), EtwTarget::to_line);
                        if writeln!(s, "{line}").is_err() {
                            stream = None;
                        }
                    }
                }
                Ok(Cmd::SetDevice(v, p)) => device = (v, p),
                Ok(Cmd::NativeDown) => recovery.on_native_down(now()),
                Ok(Cmd::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
            edges.extend(recovery.tick(now()));
            if stream.is_none() && target.is_some() && Instant::now() >= next_connect {
                generation += 1;
                next_connect = Instant::now() + Duration::from_secs(5);
                if let Some(mut s) = connect(&tx, generation) {
                    if let Some(t) = &target {
                        if writeln!(s, "{}", t.to_line()).is_ok() {
                            extra.push(EtwKeysEvent::TargetSent);
                        }
                    }
                    stream = Some((generation, s));
                }
            }
            for (trigger, down) in edges {
                let hex = trigger.rsplit(':').next().unwrap_or_default().to_string();
                on_event(EtwKeysEvent::Source(SourceEvent::Key {
                    raw_packet: Some(RawKeyPacket {
                        source: "captured".into(),
                        transport: "os_hid_ble".into(),
                        vendor: device.0,
                        product: device.1,
                        interface: None,
                        report_id: None,
                        usage_page: None,
                        usage: None,
                        press_hex: if down { hex.clone() } else { String::new() },
                        release_hex: if down { String::new() } else { hex },
                    }),
                    trigger,
                    down,
                }));
            }
            for ev in extra {
                on_event(ev);
            }
        }
    }

    /// Cheap handle for other readers' callbacks: only queues commands.
    #[derive(Clone)]
    pub struct EtwKeysHandle {
        tx: Sender<Cmd>,
    }

    impl EtwKeysHandle {
        pub fn set_target(&self, target: Option<EtwTarget>) {
            let _ = self.tx.send(Cmd::SetTarget(target));
        }

        pub fn set_device(&self, vendor: u16, product: u16) {
            let _ = self.tx.send(Cmd::SetDevice(vendor, product));
        }

        pub fn on_native_down(&self) {
            let _ = self.tx.send(Cmd::NativeDown);
        }
    }

    /// App side of the 补键组件: connects to the service while a remote is followed.
    pub struct EtwKeys {
        tx: Sender<Cmd>,
        worker: Option<JoinHandle<()>>,
    }

    impl EtwKeys {
        pub fn new<F>(on_event: F) -> Self
        where
            F: Fn(EtwKeysEvent) + Send + Sync + 'static,
        {
            let (tx, rx) = channel();
            let worker_tx = tx.clone();
            let worker = thread::Builder::new()
                .name("etw-keys".into())
                .spawn(move || run(rx, worker_tx, Box::new(on_event)))
                .ok();
            Self { tx, worker }
        }

        pub fn handle(&self) -> EtwKeysHandle {
            EtwKeysHandle {
                tx: self.tx.clone(),
            }
        }
    }

    impl Drop for EtwKeys {
        fn drop(&mut self) {
            let _ = self.tx.send(Cmd::Shutdown);
            if let Some(w) = self.worker.take() {
                if w.thread().id() != thread::current().id() {
                    let _ = w.join();
                }
            }
        }
    }
}
