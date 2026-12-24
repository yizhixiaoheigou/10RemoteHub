//! Keys the operating system drops, recovered from a layer below its HID stack.
//!
//! Some Bluetooth remotes send input reports whose length differs from their own report map, and
//! macOS (BTLEServer) or Windows then discard them. The reports are still visible lower down:
//! macOS logs them (`com.apple.bluetooth`, readable once a logging profile is installed) and
//! Windows traces them (BthPort ETW, admin only). This module turns such reports into key edges:
//!
//! - [`parse_btle_log_ndjson`] / [`BtleLogAttributor`]: macOS log lines, attributed to one remote.
//! - [`KeyRecovery`]: report payloads to opaque trigger codes, dropping keys the OS delivers itself
//!   (seen on the native path at the same moment), so a remote whose keys partly work never fires
//!   twice. Triggers are learned on the photo like any other key, so no per-model key table exists.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// A recovered press waits this long for the same key on the native path before it fires.
pub const RECOVERY_SETTLE_MS: u64 = 120;
/// A native key press this close to a recovered one means the OS delivers that key itself.
pub const NATIVE_COVER_WINDOW_MS: u64 = 120;
/// A macOS log report belongs to the device named by a dispatch line at most this much earlier.
pub const BTLE_LOG_ATTRIBUTION_MS: u64 = 100;
/// Upper bound on queued `BTLEServer` dispatches waiting for their `Updated input report` line.
const MAX_PENDING_DISPATCHES: usize = 32;

/// One `com.apple.bluetooth` log message relevant to input reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BtleLogEvent {
    /// `Dispatching GATT notification for device "<uuid>" to session "…"`.
    Dispatch { device: String },
    /// `Updated input report for ID #<n>: {length = <l>, bytes = 0x<hex>}` (payload without the id).
    Report { report_id: u8, data: Vec<u8> },
    /// The same report line with its bytes hidden: private log data is not enabled.
    Redacted,
}

/// Parse one `log stream --style ndjson` line.
pub fn parse_btle_log_ndjson(line: &str) -> Option<BtleLogEvent> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    parse_btle_log_message(v.get("eventMessage")?.as_str()?)
}

/// Parse one `com.apple.bluetooth` event message.
pub fn parse_btle_log_message(msg: &str) -> Option<BtleLogEvent> {
    if msg.starts_with("Dispatching GATT") {
        let rest = msg.split_once(" for device \"")?.1;
        let (device, after_device) = rest.split_once('"')?;
        // Only `com.apple.BTLEServer` owns HOGP and logs `Updated input report`. Notifications
        // dispatched to other CoreBluetooth centrals (e.g. our own ATV Voice session) never
        // produce an input report and would otherwise arm attribution for an unrelated BLE HID
        // device's next report.
        let session = after_device.split_once(" to session \"")?.1.split_once('"')?.0;
        if !session.starts_with("com.apple.BTLEServer") {
            return None;
        }
        return (!device.is_empty()).then(|| BtleLogEvent::Dispatch {
            device: device.to_ascii_uppercase(),
        });
    }
    let rest = msg.strip_prefix("Updated input report for ID #")?;
    let (id, body) = rest.split_once(':')?;
    let report_id: u8 = id.trim().parse().ok()?;
    let body = body.trim();
    if body.contains("<private>") {
        return Some(BtleLogEvent::Redacted);
    }
    let length: usize = body
        .split_once("length = ")?
        .1
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()?;
    let hex: String = body
        .split_once("bytes = 0x")?
        .1
        .chars()
        .take_while(|c| c.is_ascii_hexdigit() || *c == ' ')
        .filter(|c| !c.is_whitespace())
        .collect();
    if hex.len() != length * 2 {
        // Long values are elided (`…`) in the description; never guess the missing bytes.
        return None;
    }
    let data = (0..length)
        .map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    Some(BtleLogEvent::Report { report_id, data })
}

/// What a log line means for the remote being followed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttributedLog {
    Report { report_id: u8, data: Vec<u8> },
    /// A report from this remote arrived with hidden bytes: the logging profile is missing.
    Redacted,
}

/// Ties report lines to one remote: each report consumes the oldest fresh `BTLEServer` dispatch
/// in FIFO order, so concurrent BLE HID devices (such as a Bluetooth mouse) do not steal the
/// remote's attribution. A release (all-zero report) that comes without its own dispatch line is
/// accepted only while this remote holds a key and no other device spoke since.
#[derive(Debug, Default)]
pub struct BtleLogAttributor {
    target: Option<String>,
    pending_dispatches: VecDeque<(String, u64)>,
    holding: bool,
    other_since_press: bool,
}

impl BtleLogAttributor {
    pub fn set_target(&mut self, device: Option<&str>) {
        let device = device.map(str::to_ascii_uppercase);
        if device != self.target {
            *self = Self {
                target: device,
                ..Self::default()
            };
        }
    }

    pub fn target(&self) -> Option<&str> {
        self.target.as_deref()
    }

    pub fn on_event(&mut self, ev: BtleLogEvent, now_ms: u64) -> Option<AttributedLog> {
        let target = self.target.clone()?;
        match ev {
            BtleLogEvent::Dispatch { device } => {
                if device != target {
                    self.other_since_press = true;
                }
                self.prune_stale_dispatches(now_ms);
                if self.pending_dispatches.len() >= MAX_PENDING_DISPATCHES {
                    self.pending_dispatches.pop_front();
                }
                self.pending_dispatches.push_back((device, now_ms));
                None
            }
            BtleLogEvent::Redacted => {
                let ours = self.take_fresh_dispatch(now_ms).is_some_and(|d| d == target);
                ours.then_some(AttributedLog::Redacted)
            }
            BtleLogEvent::Report { report_id, data } => {
                let release = data.iter().all(|&b| b == 0);
                let ours = match self.take_fresh_dispatch(now_ms) {
                    Some(dev) => dev == target,
                    None => release && self.holding && !self.other_since_press,
                };
                if !ours {
                    return None;
                }
                self.holding = !release;
                if !release {
                    self.other_since_press = false;
                }
                Some(AttributedLog::Report { report_id, data })
            }
        }
    }

    fn prune_stale_dispatches(&mut self, now_ms: u64) {
        while let Some((_, at)) = self.pending_dispatches.front() {
            if now_ms.saturating_sub(*at) > BTLE_LOG_ATTRIBUTION_MS {
                self.pending_dispatches.pop_front();
            } else {
                break;
            }
        }
    }

    fn take_fresh_dispatch(&mut self, now_ms: u64) -> Option<String> {
        self.prune_stale_dispatches(now_ms);
        self.pending_dispatches.pop_front().map(|(dev, _)| dev)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeldState {
    /// Waiting [`RECOVERY_SETTLE_MS`] for the native path to show the same press.
    Pending { at_ms: u64 },
    Emitted,
    /// The OS delivers this key itself: stay silent.
    Covered,
}

/// Turns recovered report payloads into key edges, keeping quiet for keys the OS delivers.
///
/// A payload that is all zero releases the key held on its channel; any other payload is one key,
/// named `<prefix>:<channel hex>:<payload hex>` (for example `btle:2:4200`).
#[derive(Debug)]
pub struct KeyRecovery {
    prefix: &'static str,
    covered: BTreeSet<String>,
    last_native_down_ms: Option<u64>,
    held: BTreeMap<u16, (String, HeldState)>,
}

impl KeyRecovery {
    pub fn new(prefix: &'static str) -> Self {
        Self {
            prefix,
            covered: BTreeSet::new(),
            last_native_down_ms: None,
            held: BTreeMap::new(),
        }
    }

    pub fn trigger(&self, channel: u16, payload: &[u8]) -> String {
        let hex: String = payload.iter().map(|b| format!("{b:02x}")).collect();
        format!("{}:{channel:x}:{hex}", self.prefix)
    }

    /// The same remote delivered a key press through the OS: any recovered press waiting right
    /// now is that key.
    pub fn on_native_down(&mut self, now_ms: u64) {
        self.last_native_down_ms = Some(now_ms);
        for (trigger, state) in self.held.values_mut() {
            if let HeldState::Pending { at_ms } = *state {
                if now_ms.saturating_sub(at_ms) <= NATIVE_COVER_WINDOW_MS {
                    self.covered.insert(trigger.clone());
                    *state = HeldState::Covered;
                }
            }
        }
    }

    pub fn on_report(&mut self, channel: u16, payload: &[u8], now_ms: u64) -> Vec<(String, bool)> {
        let mut out = Vec::new();
        if payload.iter().all(|&b| b == 0) {
            if let Some((trigger, state)) = self.held.remove(&channel) {
                match state {
                    HeldState::Emitted => out.push((trigger, false)),
                    // A tap shorter than the settle time that the OS never showed.
                    HeldState::Pending { .. } => {
                        out.push((trigger.clone(), true));
                        out.push((trigger, false));
                    }
                    HeldState::Covered => {}
                }
            }
            return out;
        }
        let trigger = self.trigger(channel, payload);
        if let Some((held, state)) = self.held.get(&channel) {
            if *held == trigger {
                return out;
            }
            if *state == HeldState::Emitted {
                out.push((held.clone(), false));
            }
        }
        let native_just_now = self
            .last_native_down_ms
            .is_some_and(|t| now_ms.saturating_sub(t) <= NATIVE_COVER_WINDOW_MS);
        let state = if self.covered.contains(&trigger) {
            HeldState::Covered
        } else if native_just_now {
            self.covered.insert(trigger.clone());
            HeldState::Covered
        } else {
            HeldState::Pending { at_ms: now_ms }
        };
        self.held.insert(channel, (trigger, state));
        out
    }

    /// Fire presses that waited out [`RECOVERY_SETTLE_MS`] without a native twin.
    pub fn tick(&mut self, now_ms: u64) -> Vec<(String, bool)> {
        let mut out = Vec::new();
        for (trigger, state) in self.held.values_mut() {
            if let HeldState::Pending { at_ms } = *state {
                if now_ms.saturating_sub(at_ms) >= RECOVERY_SETTLE_MS {
                    *state = HeldState::Emitted;
                    out.push((trigger.clone(), true));
                }
            }
        }
        out
    }

    /// The remote went away: release what was pressed and forget per-connection state.
    pub fn reset(&mut self) -> Vec<(String, bool)> {
        let out = self
            .held
            .values()
            .filter(|(_, s)| *s == HeldState::Emitted)
            .map(|(t, _)| (t.clone(), false))
            .collect();
        self.held.clear();
        self.last_native_down_ms = None;
        out
    }
}

/// Windows BthPort ETW Event 402 (`HCIRAW`) packet kinds (`BIP_Type`).
pub const BTHPORT_HCI_EVENT: u8 = 2;
pub const BTHPORT_ACL_RECEIVED: u8 = 3;
pub const BTHPORT_ACL_SENT: u8 = 4;

/// ATT opcodes the 补键组件 looks at.
const ATT_WRITE_REQ: u8 = 0x12;
const ATT_NOTIFY: u8 = 0x1B;
const ATT_INDICATE: u8 = 0x1D;
const ATT_WRITE_CMD: u8 = 0x52;

/// One BthPort packet that matters for key recovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BthPortPacket {
    /// An ATT write (sent) or notification (received) on LE connection `connection`.
    Att {
        sent: bool,
        connection: u16,
        opcode: u8,
        handle: u16,
        value: Vec<u8>,
        /// Windows cut the value off (sensitive data not enabled for BthPort yet).
        truncated: bool,
    },
    Disconnected { connection: u16 },
}

/// Parse one Event 402 packet: HCI Disconnection Complete, or an ACL frame on the ATT channel
/// (`handle/flags, ACL length, L2CAP length, CID 0x0004, ATT…`).
pub fn parse_bthport_packet(kind: u8, packet: &[u8]) -> Option<BthPortPacket> {
    let le16 = |i: usize| u16::from_le_bytes([packet[i], packet[i + 1]]);
    match kind {
        BTHPORT_HCI_EVENT => (packet.len() >= 6 && packet[0] == 0x05 && packet[1] == 0x04 && packet[2] == 0x00)
            .then(|| BthPortPacket::Disconnected {
                connection: le16(3) & 0x0FFF,
            }),
        BTHPORT_ACL_RECEIVED | BTHPORT_ACL_SENT => {
            if packet.len() < 11 {
                return None;
            }
            let header = le16(0);
            let acl_len = usize::from(le16(2));
            let l2cap_len = usize::from(le16(4));
            if header & 0xD000 != 0 || acl_len != l2cap_len + 4 || le16(6) != 0x0004 || l2cap_len < 3 {
                return None;
            }
            let att = &packet[8..];
            let opcode = att[0];
            if !matches!(opcode, ATT_WRITE_REQ | ATT_NOTIFY | ATT_INDICATE | ATT_WRITE_CMD) {
                return None;
            }
            let truncated = att.len() < l2cap_len;
            let att = &att[..att.len().min(l2cap_len)];
            Some(BthPortPacket::Att {
                sent: kind == BTHPORT_ACL_SENT,
                connection: header & 0x0FFF,
                opcode,
                handle: u16::from_le_bytes([att[1], att[2]]),
                value: att[3..].to_vec(),
                truncated,
            })
        }
        _ => None,
    }
}

/// The remote whose dropped keys the Windows 补键组件 recovers, as the app's own GATT link sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EtwTarget {
    /// ATT handle the app writes its voice commands to; its first write ties the LE connection.
    pub tx_handle: u16,
    /// The exact bytes of that first write (the ATV Voice capability query).
    pub first_write: Vec<u8>,
    /// Handles that carry voice, not keys.
    pub voice_handles: Vec<u16>,
}

impl EtwTarget {
    /// One line of the app → 补键组件 protocol: `target <tx> <first write> <voice handles>`.
    pub fn to_line(&self) -> String {
        let hex: String = self.first_write.iter().map(|b| format!("{b:02x}")).collect();
        let voice: Vec<String> = self.voice_handles.iter().map(|h| format!("{h:x}")).collect();
        format!("target {:x} {hex} {}", self.tx_handle, voice.join(","))
    }

    pub fn from_line(line: &str) -> Option<Self> {
        let mut parts = line.split_whitespace();
        if parts.next()? != "target" {
            return None;
        }
        let tx_handle = u16::from_str_radix(parts.next()?, 16).ok()?;
        if tx_handle == 0 {
            return None;
        }
        let hex = parts.next()?;
        if hex.len() % 2 != 0 || hex.len() > 64 {
            return None;
        }
        let first_write = (0..hex.len() / 2)
            .map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16))
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        // Audit P1-2: only bind on the fixed ATV Voice capability query so the keytap service
        // cannot be asked to match arbitrary ATT writes on unrelated Bluetooth devices.
        if first_write != crate::protocols::AtvVoiceSession::caps_command() {
            return None;
        }
        let voice_handles = parts
            .next()
            .unwrap_or_default()
            .split(',')
            .filter(|s| !s.is_empty())
            .map(|h| u16::from_str_radix(h, 16))
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        if voice_handles.len() > 8 {
            return None;
        }
        Some(Self {
            tx_handle,
            first_write,
            voice_handles,
        })
    }
}

/// What the 补键组件 forwards about the followed remote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EtwBinderEvent {
    /// A short notification on the remote's connection, not on a voice handle.
    Report { handle: u16, value: Vec<u8> },
    /// The remote's notifications arrive without their bytes: BthPort sensitive logging is not
    /// in effect yet (it applies after a restart). Reported once per binding.
    Truncated,
    /// The connection the remote was bound to went away.
    Unbound,
}

impl EtwBinderEvent {
    pub fn to_line(&self) -> String {
        match self {
            Self::Report { handle, value } => {
                let hex: String = value.iter().map(|b| format!("{b:02x}")).collect();
                format!("report {handle:x} {hex}")
            }
            Self::Truncated => "truncated".into(),
            Self::Unbound => "unbound".into(),
        }
    }

    pub fn from_line(line: &str) -> Option<Self> {
        let mut parts = line.split_whitespace();
        match parts.next()? {
            "report" => {
                let handle = u16::from_str_radix(parts.next()?, 16).ok()?;
                let hex = parts.next()?;
                let value = (0..hex.len() / 2)
                    .map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16))
                    .collect::<Result<Vec<_>, _>>()
                    .ok()?;
                Some(Self::Report { handle, value })
            }
            "truncated" => Some(Self::Truncated),
            "unbound" => Some(Self::Unbound),
            _ => None,
        }
    }
}

/// Ties Event 402 traffic to one remote and lets through only its key notifications.
///
/// Packets carry only a connection handle; the app's own capability query to the remote
/// (`tx_handle` + `first_write`) shows up as a sent packet and binds that connection. Nothing from
/// other connections (a Bluetooth keyboard, say) ever leaves the 补键组件.
#[derive(Debug, Default)]
pub struct EtwBinder {
    target: Option<EtwTarget>,
    connection: Option<u16>,
    truncated_reported: bool,
}

impl EtwBinder {
    pub fn is_bound(&self) -> bool {
        self.connection.is_some()
    }

    /// A (re)connected link names its handles; the binding waits for its first write.
    pub fn set_target(&mut self, target: Option<EtwTarget>) -> Vec<EtwBinderEvent> {
        let was_bound = self.connection.take().is_some();
        self.truncated_reported = false;
        self.target = target;
        if was_bound { vec![EtwBinderEvent::Unbound] } else { Vec::new() }
    }

    pub fn on_packet(&mut self, kind: u8, packet: &[u8]) -> Vec<EtwBinderEvent> {
        let Some(target) = self.target.as_ref() else {
            return Vec::new();
        };
        match parse_bthport_packet(kind, packet) {
            Some(BthPortPacket::Disconnected { connection }) if Some(connection) == self.connection => {
                self.connection = None;
                vec![EtwBinderEvent::Unbound]
            }
            Some(BthPortPacket::Att {
                sent: true,
                connection,
                opcode: ATT_WRITE_CMD | ATT_WRITE_REQ,
                handle,
                value,
                ..
            }) if handle == target.tx_handle && value == target.first_write => {
                let rebound = self.connection.is_some_and(|c| c != connection);
                self.connection = Some(connection);
                if rebound { vec![EtwBinderEvent::Unbound] } else { Vec::new() }
            }
            Some(BthPortPacket::Att {
                sent: false,
                connection,
                opcode: ATT_NOTIFY | ATT_INDICATE,
                handle,
                value,
                truncated,
            }) if Some(connection) == self.connection && !target.voice_handles.contains(&handle) => {
                if truncated {
                    if self.truncated_reported {
                        return Vec::new();
                    }
                    self.truncated_reported = true;
                    return vec![EtwBinderEvent::Truncated];
                }
                // Key reports are short; anything longer on another handle is not a key.
                if value.is_empty() || value.len() > 16 {
                    return Vec::new();
                }
                vec![EtwBinderEvent::Report { handle, value }]
            }
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_messages_parse_into_dispatch_report_and_redacted() {
        assert_eq!(
            parse_btle_log_message(
                "Dispatching GATT notification for device \"11111111-2222-3333-4444-55555555aaaa\" to session \"com.apple.BTLEServer-central-634-17\""
            ),
            Some(BtleLogEvent::Dispatch {
                device: "11111111-2222-3333-4444-55555555AAAA".into()
            })
        );
        assert_eq!(
            parse_btle_log_message("Updated input report for ID #2: {length = 2, bytes = 0x4200}"),
            Some(BtleLogEvent::Report {
                report_id: 2,
                data: vec![0x42, 0x00]
            })
        );
        assert_eq!(
            parse_btle_log_message("Updated input report for ID #1: {length = 1, bytes = 0x03}"),
            Some(BtleLogEvent::Report {
                report_id: 1,
                data: vec![0x03]
            })
        );
        assert_eq!(
            parse_btle_log_message("Updated input report for ID #2: <private>"),
            Some(BtleLogEvent::Redacted)
        );
        // Elided long values are not guessed.
        assert_eq!(
            parse_btle_log_message(
                "Updated input report for ID #3: {length = 20, bytes = 0x01020304 05060708 ... 11121314 }"
            ),
            None
        );
        assert_eq!(parse_btle_log_message("Something else"), None);
        let line = r#"{"eventMessage":"Updated input report for ID #2: {length = 2, bytes = 0x0000}","subsystem":"com.apple.bluetooth"}"#;
        assert_eq!(
            parse_btle_log_ndjson(line),
            Some(BtleLogEvent::Report {
                report_id: 2,
                data: vec![0, 0]
            })
        );
    }

    fn dispatch(dev: &str) -> BtleLogEvent {
        BtleLogEvent::Dispatch { device: dev.into() }
    }

    fn report(data: &[u8]) -> BtleLogEvent {
        BtleLogEvent::Report {
            report_id: 2,
            data: data.to_vec(),
        }
    }

    #[test]
    fn reports_count_only_right_after_the_remotes_dispatch_line() {
        let mut a = BtleLogAttributor::default();
        a.set_target(Some("aaaa"));
        assert_eq!(a.on_event(dispatch("AAAA"), 0), None);
        assert!(matches!(a.on_event(report(&[0x42, 0]), 5), Some(AttributedLog::Report { .. })));
        // A release without its own dispatch line still belongs to the held key.
        assert!(matches!(a.on_event(report(&[0, 0]), 200), Some(AttributedLog::Report { .. })));
        // Another device's report is ignored, and so is a stale dispatch.
        a.on_event(dispatch("BBBB"), 300);
        assert_eq!(a.on_event(report(&[0x42, 0]), 305), None);
        a.on_event(dispatch("AAAA"), 400);
        assert_eq!(a.on_event(report(&[0x42, 0]), 600), None);
    }

    #[test]
    fn an_orphan_release_is_dropped_once_another_device_spoke() {
        let mut a = BtleLogAttributor::default();
        a.set_target(Some("AAAA"));
        a.on_event(dispatch("AAAA"), 0);
        a.on_event(report(&[0x42, 0]), 2);
        a.on_event(dispatch("BBBB"), 50);
        a.on_event(BtleLogEvent::Report { report_id: 1, data: vec![1] }, 52);
        assert_eq!(a.on_event(report(&[0, 0]), 100), None);
    }

    #[test]
    fn redacted_bytes_from_the_remote_mean_the_profile_is_missing() {
        let mut a = BtleLogAttributor::default();
        a.set_target(Some("AAAA"));
        a.on_event(dispatch("AAAA"), 0);
        assert_eq!(a.on_event(BtleLogEvent::Redacted, 3), Some(AttributedLog::Redacted));
        a.on_event(dispatch("BBBB"), 10);
        assert_eq!(a.on_event(BtleLogEvent::Redacted, 12), None);
        // Without a target nothing is attributed.
        let mut none = BtleLogAttributor::default();
        assert_eq!(none.on_event(report(&[0x42, 0]), 0), None);
    }

    #[test]
    fn non_btleserver_dispatch_sessions_are_ignored() {
        assert_eq!(
            parse_btle_log_message(
                "Dispatching GATT notification for device \"11111111-2222-3333-4444-55555555aaaa\" to session \"org.remotehub.desktop-central-12-3\""
            ),
            None
        );
        assert_eq!(
            parse_btle_log_message(
                "Dispatching GATT notification for device \"11111111-2222-3333-4444-55555555aaaa\""
            ),
            None
        );
    }

    #[test]
    fn interleaved_ble_hid_dispatches_preserve_fifo_attribution() {
        let mut a = BtleLogAttributor::default();
        a.set_target(Some("REMOTE"));
        // Another BLE HID device (e.g. a Bluetooth mouse) dispatches right before the remote.
        assert_eq!(a.on_event(dispatch("MOUSE"), 0), None);
        assert_eq!(a.on_event(dispatch("REMOTE"), 1), None);
        // The mouse's 7-byte report consumes MOUSE, not REMOTE.
        assert_eq!(
            a.on_event(report(&[0x00, 0x00, 0xff, 0x0f, 0x00, 0x00, 0x00]), 2),
            None
        );
        // The remote's actual key report still consumes REMOTE.
        assert_eq!(
            a.on_event(report(&[0x43, 0x00]), 3),
            Some(AttributedLog::Report {
                report_id: 2,
                data: vec![0x43, 0x00],
            })
        );
        // Stale dispatches ahead of a fresh one are pruned rather than stealing attribution.
        a.on_event(dispatch("MOUSE"), 100);
        a.on_event(dispatch("REMOTE"), 250);
        assert_eq!(
            a.on_event(report(&[0x42, 0x00]), 255),
            Some(AttributedLog::Report {
                report_id: 2,
                data: vec![0x42, 0x00],
            })
        );
    }

    #[test]
    fn a_dropped_key_fires_after_the_settle_time_and_releases() {
        let mut k = KeyRecovery::new("btle");
        assert!(k.on_report(2, &[0x42, 0x00], 0).is_empty());
        assert!(k.tick(50).is_empty());
        assert_eq!(k.tick(RECOVERY_SETTLE_MS), vec![("btle:2:4200".to_string(), true)]);
        assert!(k.on_report(2, &[0x42, 0x00], 150).is_empty(), "repeat report is not a new press");
        assert_eq!(k.on_report(2, &[0, 0], 300), vec![("btle:2:4200".to_string(), false)]);
    }

    #[test]
    fn a_quick_tap_still_gives_press_and_release() {
        let mut k = KeyRecovery::new("btle");
        k.on_report(2, &[0x42, 0x00], 0);
        assert_eq!(
            k.on_report(2, &[0, 0], 60),
            vec![("btle:2:4200".to_string(), true), ("btle:2:4200".to_string(), false)]
        );
    }

    #[test]
    fn keys_the_os_delivers_stay_silent_in_either_order() {
        let mut k = KeyRecovery::new("btle");
        // Native first.
        k.on_native_down(1_000);
        assert!(k.on_report(1, &[0x03, 0x00], 1_010).is_empty());
        assert!(k.tick(1_500).is_empty());
        assert!(k.on_report(1, &[0, 0], 1_600).is_empty());
        // Recovered first, native shortly after.
        k.on_report(1, &[0x07, 0x00], 5_000);
        k.on_native_down(5_030);
        assert!(k.tick(5_500).is_empty());
        assert!(k.on_report(1, &[0, 0], 5_600).is_empty());
        // Learned as covered: later presses wait for nothing and never fire.
        k.on_report(1, &[0x07, 0x00], 9_000);
        assert!(k.tick(9_500).is_empty());
        // A different key the OS drops still fires.
        k.on_report(1, &[0, 0], 9_600);
        k.on_report(1, &[0x0b, 0x00], 9_700);
        assert_eq!(k.tick(9_900), vec![("btle:1:0b00".to_string(), true)]);
    }

    #[test]
    fn switching_keys_without_release_ends_the_first() {
        let mut k = KeyRecovery::new("gatt");
        k.on_report(0x29, &[0x42, 0x00], 0);
        k.tick(200);
        assert_eq!(
            k.on_report(0x29, &[0x41, 0x00], 300),
            vec![("gatt:29:4200".to_string(), false)]
        );
        assert_eq!(k.tick(500), vec![("gatt:29:4100".to_string(), true)]);
        assert_eq!(k.reset(), vec![("gatt:29:4100".to_string(), false)]);
    }

    fn acl(conn: u16, att: &[u8]) -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(&(conn | 0x2000).to_le_bytes());
        p.extend_from_slice(&((att.len() + 4) as u16).to_le_bytes());
        p.extend_from_slice(&(att.len() as u16).to_le_bytes());
        p.extend_from_slice(&4u16.to_le_bytes());
        p.extend_from_slice(att);
        p
    }

    fn etw_target() -> EtwTarget {
        EtwTarget {
            tx_handle: 0x0036,
            first_write: vec![0x0A, 0x01, 0x00, 0x00, 0x03, 0x03],
            voice_handles: vec![0x0038, 0x003B],
        }
    }

    #[test]
    fn bthport_packets_parse_att_and_disconnect() {
        let p = acl(0x0040, &[0x1B, 0x29, 0x00, 0x42, 0x00]);
        assert_eq!(
            parse_bthport_packet(BTHPORT_ACL_RECEIVED, &p),
            Some(BthPortPacket::Att {
                sent: false,
                connection: 0x0040,
                opcode: 0x1B,
                handle: 0x0029,
                value: vec![0x42, 0x00],
                truncated: false
            })
        );
        // Windows without sensitive logging keeps only the ATT header.
        let mut cut = p.clone();
        cut.truncate(11);
        assert!(matches!(
            parse_bthport_packet(BTHPORT_ACL_RECEIVED, &cut),
            Some(BthPortPacket::Att { truncated: true, .. })
        ));
        assert_eq!(
            parse_bthport_packet(BTHPORT_HCI_EVENT, &[0x05, 0x04, 0x00, 0x40, 0x00, 0x13]),
            Some(BthPortPacket::Disconnected { connection: 0x0040 })
        );
        // Not the ATT channel.
        let mut other = p;
        other[6] = 0x05;
        assert_eq!(parse_bthport_packet(BTHPORT_ACL_RECEIVED, &other), None);
    }

    #[test]
    fn etw_binder_follows_the_connection_our_capability_query_went_to() {
        let mut b = EtwBinder::default();
        b.set_target(Some(etw_target()));
        let key = acl(0x0040, &[0x1B, 0x29, 0x00, 0x42, 0x00]);
        // Unbound: nothing leaves.
        assert!(b.on_packet(BTHPORT_ACL_RECEIVED, &key).is_empty());
        let caps = acl(0x0040, &[0x52, 0x36, 0x00, 0x0A, 0x01, 0x00, 0x00, 0x03, 0x03]);
        b.on_packet(BTHPORT_ACL_SENT, &caps);
        assert!(b.is_bound());
        let report = EtwBinderEvent::Report { handle: 0x29, value: vec![0x42, 0x00] };
        assert_eq!(b.on_packet(BTHPORT_ACL_RECEIVED, &key), vec![report.clone()]);
        assert_eq!(EtwBinderEvent::from_line(&report.to_line()), Some(report));
        // Voice control notifications and other connections stay inside.
        let ctl = acl(0x0040, &[0x1B, 0x3B, 0x00, 0x04, 0x03, 0x02, 0x07]);
        assert!(b.on_packet(BTHPORT_ACL_RECEIVED, &ctl).is_empty());
        let keyboard = acl(0x0041, &[0x1B, 0x29, 0x00, 0x41, 0x00]);
        assert!(b.on_packet(BTHPORT_ACL_RECEIVED, &keyboard).is_empty());
        // Disconnect unbinds.
        assert_eq!(
            b.on_packet(BTHPORT_HCI_EVENT, &[0x05, 0x04, 0x00, 0x40, 0x00, 0x13]),
            vec![EtwBinderEvent::Unbound]
        );
        assert!(!b.is_bound());
    }

    #[test]
    fn etw_target_round_trips_as_a_line() {
        let t = etw_target();
        assert_eq!(EtwTarget::from_line(&t.to_line()), Some(t));
        assert_eq!(EtwTarget::from_line("target zz 00 1"), None);
        // Arbitrary non-ATV-caps write bytes must be rejected (Audit P1-2).
        assert_eq!(EtwTarget::from_line("target 36 01020304 38"), None);
        assert_eq!(EtwTarget::from_line("target 0 0a0100000303 38"), None);
    }

    #[test]
    fn cut_off_notifications_ask_for_a_restart_once() {
        let mut b = EtwBinder::default();
        b.set_target(Some(etw_target()));
        let caps = acl(0x0040, &[0x52, 0x36, 0x00, 0x0A, 0x01, 0x00, 0x00, 0x03, 0x03]);
        b.on_packet(BTHPORT_ACL_SENT, &caps);
        let mut key = acl(0x0040, &[0x1B, 0x29, 0x00, 0x42, 0x00]);
        key.truncate(11);
        assert_eq!(b.on_packet(BTHPORT_ACL_RECEIVED, &key), vec![EtwBinderEvent::Truncated]);
        assert!(b.on_packet(BTHPORT_ACL_RECEIVED, &key).is_empty());
    }
}
