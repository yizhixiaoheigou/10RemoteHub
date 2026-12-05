//! 补键组件 on macOS: keys BTLEServer drops, recovered from the `com.apple.bluetooth` log.
//!
//! BTLEServer discards input reports whose length differs from the remote's report map (a
//! `18D1:9450` `0x011B` remote sends 2 bytes where 3 are declared), but logs each report first.
//! The bytes show only after the user installs a logging profile (bundled
//! `RemoteHub-BluetoothLogging.mobileconfig`: private data + debug for `com.apple.bluetooth`
//! alone, removable in System Settings → General → Device Management). Without it the log hides
//! them, which tells us the remote sends keys the system never delivers.
//!
//! One `log stream` child runs only while a remote is followed. Reports are tied to that remote by
//! its CoreBluetooth identifier ([`BtleLogAttributor`]) and turned into keys by [`KeyRecovery`],
//! which stays silent for keys IOHID delivers itself.

use remotehub_core::model::RawKeyPacket;
use remotehub_core::recovered_keys::{AttributedLog, BtleLogAttributor, KeyRecovery};
use remotehub_core::source::SourceEvent;

/// A new add attempt may need the hint again, but not on every key press.
pub const KEYS_HIDDEN_REPEAT_MS: u64 = 30_000;

/// Identifier of the bundled logging profile.
pub const BLUETOOTH_LOGGING_PROFILE_ID: &str = "org.remotehub.bluetooth-logging";

/// The remote whose keys are recovered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtleLogTarget {
    /// CoreBluetooth identifier, as named in BTLEServer's dispatch lines.
    pub peripheral: String,
    pub vendor: u16,
    pub product: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BtleLogKeyEvent {
    Source(SourceEvent),
    /// The followed remote sent a key the system did not deliver while its bytes are hidden:
    /// the logging profile is missing (repeated at most every [`KEYS_HIDDEN_REPEAT_MS`]).
    KeysHidden,
}

/// Whether some installed profile turns on private `com.apple.bluetooth` logging (ours, or an
/// equivalent one). Reads `system_profiler`, which needs no root.
pub fn bluetooth_logging_profile_installed() -> bool {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/sbin/system_profiler")
            .args(["SPConfigurationProfileDataType", "-xml"])
            .output()
            .ok()
            .map(|o| profile_listing_enables_bluetooth_logging(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or(false)
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// `system_profiler SPConfigurationProfileDataType -xml` lists a logging payload that enables
/// private data for `com.apple.bluetooth`.
pub fn profile_listing_enables_bluetooth_logging(xml: &str) -> bool {
    xml.contains(BLUETOOTH_LOGGING_PROFILE_ID)
        || (xml.contains("com.apple.system.logging")
            && xml.contains("com.apple.bluetooth")
            && xml.contains("Enable-Private-Data"))
}

/// Platform-neutral state of the recovery: log lines and native key presses in, key events out.
pub struct BtleLogKeyState {
    target: Option<BtleLogTarget>,
    attributor: BtleLogAttributor,
    recovery: KeyRecovery,
    hidden_reported_ms: Option<u64>,
    /// A redacted report waiting to see whether IOHID delivered it.
    hidden_pending_ms: Option<u64>,
}

impl Default for BtleLogKeyState {
    fn default() -> Self {
        Self::new()
    }
}

impl BtleLogKeyState {
    pub fn new() -> Self {
        Self {
            target: None,
            attributor: BtleLogAttributor::default(),
            recovery: KeyRecovery::new("btle"),
            hidden_reported_ms: None,
            hidden_pending_ms: None,
        }
    }

    pub fn target(&self) -> Option<&BtleLogTarget> {
        self.target.as_ref()
    }

    pub fn set_target(&mut self, target: Option<BtleLogTarget>) -> Vec<BtleLogKeyEvent> {
        if target == self.target {
            return Vec::new();
        }
        let edges = self.recovery.reset();
        let out = self.keys(edges, 0);
        self.attributor.set_target(target.as_ref().map(|t| t.peripheral.as_str()));
        self.recovery = KeyRecovery::new("btle");
        self.hidden_reported_ms = None;
        self.hidden_pending_ms = None;
        self.target = target;
        out
    }

    fn keys(&self, edges: Vec<(String, bool)>, report_id: u8) -> Vec<BtleLogKeyEvent> {
        let (vendor, product) = self.target.as_ref().map_or((0, 0), |t| (t.vendor, t.product));
        edges
            .into_iter()
            .map(|(trigger, down)| {
                let hex = trigger.rsplit(':').next().unwrap_or_default().to_string();
                BtleLogKeyEvent::Source(SourceEvent::Key {
                    raw_packet: Some(RawKeyPacket {
                        source: "captured".into(),
                        transport: "os_hid_ble".into(),
                        vendor,
                        product,
                        interface: None,
                        report_id: (report_id != 0).then_some(report_id),
                        usage_page: None,
                        usage: None,
                        press_hex: if down { hex.clone() } else { String::new() },
                        release_hex: if down { String::new() } else { hex },
                    }),
                    trigger,
                    down,
                })
            })
            .collect()
    }

    pub fn on_line(&mut self, line: &str, now_ms: u64) -> Vec<BtleLogKeyEvent> {
        let Some(ev) = remotehub_core::recovered_keys::parse_btle_log_ndjson(line) else {
            return Vec::new();
        };
        match self.attributor.on_event(ev, now_ms) {
            Some(AttributedLog::Report { report_id, data }) => {
                let edges = self.recovery.on_report(u16::from(report_id), &data, now_ms);
                self.keys(edges, report_id)
            }
            Some(AttributedLog::Redacted) => {
                let quiet = self
                    .hidden_reported_ms
                    .is_some_and(|t| now_ms.saturating_sub(t) < KEYS_HIDDEN_REPEAT_MS);
                if !quiet && self.hidden_pending_ms.is_none() {
                    self.hidden_pending_ms = Some(now_ms);
                }
                Vec::new()
            }
            None => Vec::new(),
        }
    }

    /// IOHID delivered a key press from the followed remote.
    pub fn on_native_down(&mut self, now_ms: u64) {
        self.recovery.on_native_down(now_ms);
        self.hidden_pending_ms = None;
    }

    pub fn tick(&mut self, now_ms: u64) -> Vec<BtleLogKeyEvent> {
        let edges = self.recovery.tick(now_ms);
        let mut out = self.keys(edges, 0);
        if let Some(at) = self.hidden_pending_ms {
            if now_ms.saturating_sub(at) >= remotehub_core::recovered_keys::RECOVERY_SETTLE_MS * 3 {
                self.hidden_pending_ms = None;
                self.hidden_reported_ms = Some(now_ms);
                out.push(BtleLogKeyEvent::KeysHidden);
            }
        }
        out
    }
}

#[cfg(target_os = "macos")]
pub use native::{BtleLogKeys, BtleLogKeysHandle};

#[cfg(target_os = "macos")]
mod native {
    use super::{BtleLogKeyEvent, BtleLogKeyState, BtleLogTarget};
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    const PREDICATE: &str = "subsystem == \"com.apple.bluetooth\" AND (eventMessage BEGINSWITH \"Updated input report\" OR eventMessage BEGINSWITH \"Dispatching GATT\")";

    enum Cmd {
        Line(u64, String),
        StreamEnded(u64),
        SetTarget(Option<BtleLogTarget>),
        NativeDown,
        Shutdown,
    }

    struct Stream {
        child: Child,
        generation: u64,
    }

    impl Drop for Stream {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn start_stream(tx: &Sender<Cmd>, generation: u64) -> Option<Stream> {
        let mut child = Command::new("/usr/bin/log")
            .args(["stream", "--style", "ndjson", "--level", "debug", "--predicate", PREDICATE])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let stdout = child.stdout.take()?;
        let tx = tx.clone();
        thread::Builder::new()
            .name("btle-log-reader".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    if tx.send(Cmd::Line(generation, line)).is_err() {
                        return;
                    }
                }
                let _ = tx.send(Cmd::StreamEnded(generation));
            })
            .ok()?;
        Some(Stream { child, generation })
    }

    fn run(rx: Receiver<Cmd>, tx: Sender<Cmd>, on_event: Box<dyn Fn(BtleLogKeyEvent) + Send>) {
        let epoch = Instant::now();
        let now = || epoch.elapsed().as_millis() as u64;
        let mut state = BtleLogKeyState::new();
        let mut stream: Option<Stream> = None;
        let mut generation = 0u64;
        let mut restart_at: Option<Instant> = None;
        loop {
            let events = match rx.recv_timeout(Duration::from_millis(30)) {
                Ok(Cmd::Line(g, line)) if stream.as_ref().is_some_and(|s| s.generation == g) => {
                    state.on_line(&line, now())
                }
                Ok(Cmd::Line(..)) => Vec::new(),
                Ok(Cmd::StreamEnded(g)) => {
                    if stream.as_ref().is_some_and(|s| s.generation == g) {
                        stream = None;
                        restart_at = Some(Instant::now() + Duration::from_secs(2));
                    }
                    Vec::new()
                }
                Ok(Cmd::SetTarget(target)) => {
                    let follow = target.is_some();
                    let out = state.set_target(target);
                    if !follow {
                        stream = None;
                        restart_at = None;
                    } else if stream.is_none() {
                        restart_at = Some(Instant::now());
                    }
                    out
                }
                Ok(Cmd::NativeDown) => {
                    state.on_native_down(now());
                    Vec::new()
                }
                Ok(Cmd::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => Vec::new(),
            };
            let mut events = events;
            events.extend(state.tick(now()));
            if restart_at.is_some_and(|t| Instant::now() >= t) && state.target().is_some() {
                generation += 1;
                stream = start_stream(&tx, generation);
                restart_at = stream.is_none().then(|| Instant::now() + Duration::from_secs(10));
            }
            for ev in events {
                on_event(ev);
            }
        }
    }

    /// Cheap handle for other readers' callbacks: only queues commands.
    #[derive(Clone)]
    pub struct BtleLogKeysHandle {
        tx: Sender<Cmd>,
    }

    impl BtleLogKeysHandle {
        pub fn set_target(&self, target: Option<BtleLogTarget>) {
            let _ = self.tx.send(Cmd::SetTarget(target));
        }

        pub fn on_native_down(&self) {
            let _ = self.tx.send(Cmd::NativeDown);
        }
    }

    /// Owns the `log stream` child (only while a remote is followed) and the recovery state.
    pub struct BtleLogKeys {
        tx: Sender<Cmd>,
        worker: Option<JoinHandle<()>>,
    }

    impl BtleLogKeys {
        pub fn new<F>(on_event: F) -> Self
        where
            F: Fn(BtleLogKeyEvent) + Send + Sync + 'static,
        {
            let (tx, rx) = channel();
            let worker_tx = tx.clone();
            let worker = thread::Builder::new()
                .name("btle-log-keys".into())
                .spawn(move || run(rx, worker_tx, Box::new(on_event)))
                .ok();
            Self { tx, worker }
        }

        pub fn handle(&self) -> BtleLogKeysHandle {
            BtleLogKeysHandle {
                tx: self.tx.clone(),
            }
        }
    }

    impl Drop for BtleLogKeys {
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

#[cfg(test)]
mod tests {
    use super::*;

    const DEV: &str = "11111111-2222-3333-4444-55555555AAAA";

    fn target() -> BtleLogTarget {
        BtleLogTarget {
            peripheral: DEV.into(),
            vendor: 0x18D1,
            product: 0x9450,
        }
    }

    fn line(msg: &str) -> String {
        serde_json::json!({ "eventMessage": msg, "subsystem": "com.apple.bluetooth" }).to_string()
    }

    fn dispatch() -> String {
        line(&format!(
            "Dispatching GATT notification for device \"{DEV}\" to session \"com.apple.BTLEServer-central-1-2\""
        ))
    }

    fn keys(events: &[BtleLogKeyEvent]) -> Vec<(String, bool)> {
        events
            .iter()
            .filter_map(|e| match e {
                BtleLogKeyEvent::Source(SourceEvent::Key { trigger, down, .. }) => {
                    Some((trigger.clone(), *down))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn dropped_key_reports_become_learnable_keys_of_that_remote() {
        let mut s = BtleLogKeyState::new();
        s.set_target(Some(target()));
        s.on_line(&dispatch(), 0);
        assert!(s
            .on_line(&line("Updated input report for ID #2: {length = 2, bytes = 0x4200}"), 2)
            .is_empty());
        let press = s.tick(200);
        assert_eq!(keys(&press), vec![("btle:2:4200".to_string(), true)]);
        let BtleLogKeyEvent::Source(SourceEvent::Key { raw_packet: Some(p), .. }) = &press[0] else {
            panic!("key expected");
        };
        assert_eq!((p.vendor, p.product, p.transport.as_str()), (0x18D1, 0x9450, "os_hid_ble"));
        let release = s.on_line(&line("Updated input report for ID #2: {length = 2, bytes = 0x0000}"), 400);
        assert_eq!(keys(&release), vec![("btle:2:4200".to_string(), false)]);
    }

    #[test]
    fn hidden_bytes_of_an_undelivered_key_ask_for_the_profile_now_and_then() {
        let mut s = BtleLogKeyState::new();
        s.set_target(Some(target()));
        s.on_line(&dispatch(), 0);
        s.on_line(&line("Updated input report for ID #2: <private>"), 1);
        assert_eq!(s.tick(1_000), vec![BtleLogKeyEvent::KeysHidden]);
        s.on_line(&dispatch(), 2_000);
        s.on_line(&line("Updated input report for ID #2: <private>"), 2_001);
        assert!(s.tick(3_000).is_empty());
        // A later add attempt hears it again.
        s.on_line(&dispatch(), 40_000);
        s.on_line(&line("Updated input report for ID #2: <private>"), 40_001);
        assert_eq!(s.tick(41_000), vec![BtleLogKeyEvent::KeysHidden]);
    }

    #[test]
    fn hidden_bytes_of_a_key_iohid_delivered_are_fine() {
        let mut s = BtleLogKeyState::new();
        s.set_target(Some(target()));
        s.on_line(&dispatch(), 0);
        s.on_line(&line("Updated input report for ID #1: <private>"), 1);
        s.on_native_down(5);
        assert!(s.tick(1_000).is_empty());
    }

    #[test]
    fn voice_session_and_ble_mouse_reports_do_not_produce_remote_keys() {
        let mut s = BtleLogKeyState::new();
        s.set_target(Some(target()));
        // App's own CoreBluetooth session (e.g. ATV Voice) must not arm attribution.
        s.on_line(
            &line(&format!(
                "Dispatching GATT notification for device \"{DEV}\" to session \"org.remotehub.desktop-central-1-2\""
            )),
            0,
        );
        s.on_line(
            &line("Updated input report for ID #2: {length = 7, bytes = 0x0000ff0f000000}"),
            2,
        );
        assert!(s.tick(200).is_empty());

        // Interleaved BLE mouse + remote BTLEServer dispatches keep FIFO order.
        s.on_line(
            &line("Dispatching GATT notification for device \"99999999-2222-3333-4444-55555555BBBB\" to session \"com.apple.BTLEServer-central-1-2\""),
            300,
        );
        s.on_line(&dispatch(), 301);
        s.on_line(
            &line("Updated input report for ID #2: {length = 7, bytes = 0x0000ff0f000000}"),
            302,
        );
        s.on_line(
            &line("Updated input report for ID #2: {length = 2, bytes = 0x4300}"),
            303,
        );
        assert_eq!(keys(&s.tick(500)), vec![("btle:2:4300".to_string(), true)]);
    }

    #[test]
    fn profile_listing_detection() {
        assert!(profile_listing_enables_bluetooth_logging(
            "<string>org.remotehub.bluetooth-logging</string>"
        ));
        assert!(profile_listing_enables_bluetooth_logging(
            "com.apple.system.logging ... com.apple.bluetooth ... Enable-Private-Data"
        ));
        assert!(!profile_listing_enables_bluetooth_logging("com.apple.system.logging com.apple.bluetooth"));
    }
}
