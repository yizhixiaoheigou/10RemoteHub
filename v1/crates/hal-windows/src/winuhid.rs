//! Optional Windows driver-level virtual USB keyboard via WinUHid (MIT, Copyright (c) 2025
//! Cameron Gutman, <https://github.com/cgutman/WinUHid>).
//!
//! Why: Windows speech-input apps such as Doubao (default trigger: hold Right Alt) and elevated
//! admin windows ignore Win32 `SendInput` events carrying `LLKHF_INJECTED`. A UMDF virtual HID
//! keyboard (`Root\WinUHid`) emits real hardware HID keyboard reports with zero `LLKHF_INJECTED`
//! flag, requires no reboot, supports Secure Boot, and is completely optional/removable.
//!
//! Architecture:
//! - Because `WinUHidDriver.inf` restricts `\\.\WinUHid` to `Administrators` / `LocalSystem`, the
//!   desktop app (`10RemoteHub.exe`) stays non-elevated and talks over authenticated `127.0.0.1`
//!   loopback to the optional `10RemoteHubWinUHid` LocalSystem service
//!   (`10RemoteHubDriverService.exe --winuhid-service`).
//! - Pure-Rust Win32 `CreateFileW` + `DeviceIoControl` + `WriteFile` directly speaks the open
//!   `WinUHid` IOCTL protocol (`Public.h`), requiring zero C++ client DLLs or MSVC runtime DLLs.
//! - On client disconnect, crash, or shutdown, the service immediately submits an all-zero release
//!   report so no modifier (e.g. Right Alt) can ever remain stuck.

use serde::Serialize;

/// Windows SCM service name for the optional driver-level virtual keyboard helper.
pub const WINUHID_SERVICE_NAME: &str = "10RemoteHubWinUHid";

/// Dedicated VID/PID used by 10RemoteHub's virtual keyboard (open-source pid.codes test range).
/// Filtered out from `enumerate_win_hid_devices` so it never appears as an attachable remote.
pub const WINUHID_VIRTUAL_VID: u16 = 0x1209;
pub const WINUHID_VIRTUAL_PID: u16 = 0x10AE;

/// Required driver files bundled in `<install_dir>\winuhid\` (compiled from unmodified MIT WinUHid).
pub const WINUHID_DRIVER_FILES: [&str; 4] = [
    "WinUHidDriver.inf",
    "WinUHidDriver.cat",
    "WinUHidDriver.dll",
    "WinUHidCertificate.cer",
];

// WinUHid IOCTL codes from `WinUHid Driver/Public.h` (MIT License, Cameron Gutman).
// `CTL_CODE(FILE_DEVICE_UNKNOWN=0x22, 0x800+x, METHOD_BUFFERED=0, access)`
pub const IOCTL_WINUHID_SET_DEVICE_INFO: u32 = ctl_code(0x22, 0x800, 0, 2);
pub const IOCTL_WINUHID_SET_REPORT_DESCRIPTOR: u32 = ctl_code(0x22, 0x801, 0, 2);
pub const IOCTL_WINUHID_SET_INSTANCE_ID: u32 = ctl_code(0x22, 0x802, 0, 2);
pub const IOCTL_WINUHID_SET_HARDWARE_IDS: u32 = ctl_code(0x22, 0x803, 0, 2);
pub const IOCTL_WINUHID_CREATE_DEVICE: u32 = ctl_code(0x22, 0x804, 0, 2);
pub const IOCTL_WINUHID_START_DEVICE: u32 = ctl_code(0x22, 0x805, 0, 2);
pub const IOCTL_WINUHID_GET_INTERFACE_VERSION: u32 = ctl_code(0x22, 0x809, 0, 0);
pub const WINUHID_VERSION_LATEST: u32 = 1;

const fn ctl_code(device_type: u32, function: u32, method: u32, access: u32) -> u32 {
    (device_type << 16) | (access << 14) | (function << 2) | method
}

/// Standard 63-byte USB HID Boot Protocol Keyboard report descriptor (HID 1.11 Appendix B.1),
/// extended to usage 0x73 so F13–F24 are also representable alongside all 104 standard keys and
/// independent left/right modifier bits.
pub const BOOT_KEYBOARD_REPORT_DESCRIPTOR: [u8; 63] = [
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x06, // Usage (Keyboard)
    0xA1, 0x01, // Collection (Application)
    0x05, 0x07, //   Usage Page (Keyboard/Keypad)
    0x19, 0xE0, //   Usage Minimum (Left Control)
    0x29, 0xE7, //   Usage Maximum (Right GUI)
    0x15, 0x00, //   Logical Minimum (0)
    0x25, 0x01, //   Logical Maximum (1)
    0x75, 0x01, //   Report Size (1)
    0x95, 0x08, //   Report Count (8)
    0x81, 0x02, //   Input (Data, Var, Abs) - Modifier byte
    0x95, 0x01, //   Report Count (1)
    0x75, 0x08, //   Report Size (8)
    0x81, 0x01, //   Input (Const) - Reserved byte
    0x95, 0x05, //   Report Count (5)
    0x75, 0x01, //   Report Size (1)
    0x05, 0x08, //   Usage Page (LEDs)
    0x19, 0x01, //   Usage Minimum (Num Lock)
    0x29, 0x05, //   Usage Maximum (Kana)
    0x91, 0x02, //   Output (Data, Var, Abs) - LED report
    0x95, 0x01, //   Report Count (1)
    0x75, 0x03, //   Report Size (3)
    0x91, 0x01, //   Output (Const) - LED padding
    0x95, 0x06, //   Report Count (6)
    0x75, 0x08, //   Report Size (8)
    0x15, 0x00, //   Logical Minimum (0)
    0x25, 0x73, //   Logical Maximum (0x73 = F24)
    0x05, 0x07, //   Usage Page (Keyboard/Keypad)
    0x19, 0x00, //   Usage Minimum (0)
    0x29, 0x73, //   Usage Maximum (0x73 = F24)
    0x81, 0x00, //   Input (Data, Array) - 6KRO key slots
    0xC0, //       End Collection
];

/// Installed / runtime status of the optional Windows driver-level virtual keyboard.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct WinUHidState {
    pub supported: bool,
    pub package_present: bool,
    pub driver_installed: bool,
    pub service_running: bool,
    pub ready: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HidKeyToken {
    Modifier(u8),
    Key(u8),
}

/// Map canonical 10RemoteHub key name to USB HID Usage Page 7 modifier bit or key usage ID.
pub fn key_name_to_hid_keyboard(name: &str) -> Option<HidKeyToken> {
    let lower = name.trim().to_ascii_lowercase();
    let s = lower.as_str();
    match s {
        "ctrl" | "lctrl" | "control" => return Some(HidKeyToken::Modifier(0x01)),
        "shift" | "lshift" => return Some(HidKeyToken::Modifier(0x02)),
        "alt" | "lalt" | "option" => return Some(HidKeyToken::Modifier(0x04)),
        "cmd" | "lcmd" | "meta" | "win" | "super" => return Some(HidKeyToken::Modifier(0x08)),
        "rctrl" => return Some(HidKeyToken::Modifier(0x10)),
        "rshift" => return Some(HidKeyToken::Modifier(0x20)),
        "ralt" => return Some(HidKeyToken::Modifier(0x40)),
        "rcmd" | "rmeta" => return Some(HidKeyToken::Modifier(0x80)),
        _ => {}
    }

    if s.len() == 1 {
        let b = s.as_bytes()[0];
        if b.is_ascii_lowercase() {
            return Some(HidKeyToken::Key(0x04 + (b - b'a')));
        }
        if (b'1'..=b'9').contains(&b) {
            return Some(HidKeyToken::Key(0x1E + (b - b'1')));
        }
        if b == b'0' {
            return Some(HidKeyToken::Key(0x27));
        }
    }

    if let Some(rest) = s.strip_prefix('f') {
        if let Ok(n) = rest.parse::<u8>() {
            if (1..=12).contains(&n) {
                return Some(HidKeyToken::Key(0x3A + (n - 1)));
            }
            if (13..=24).contains(&n) {
                return Some(HidKeyToken::Key(0x68 + (n - 13)));
            }
        }
    }

    let usage = match s {
        "enter" | "return" => 0x28,
        "esc" | "escape" => 0x29,
        "backspace" => 0x2A,
        "tab" => 0x2B,
        "space" => 0x2C,
        "-" | "minus" => 0x2D,
        "=" | "equal" => 0x2E,
        "[" | "leftbracket" => 0x2F,
        "]" | "rightbracket" => 0x30,
        "\\" | "backslash" => 0x31,
        ";" | "semicolon" => 0x33,
        "'" | "quote" => 0x34,
        "`" | "grave" => 0x35,
        "," | "comma" => 0x36,
        "." | "period" => 0x37,
        "/" | "slash" => 0x38,
        "caps_lock" | "capslock" => 0x39,
        "print_screen" | "printscreen" => 0x46,
        "scroll_lock" => 0x47,
        "pause" => 0x48,
        "insert" => 0x49,
        "home" => 0x4A,
        "pageup" | "page_up" => 0x4B,
        "delete" | "del" => 0x4C,
        "end" => 0x4D,
        "pagedown" | "page_down" => 0x4E,
        "right" => 0x4F,
        "left" => 0x50,
        "down" => 0x51,
        "up" => 0x52,
        "num_lock" => 0x53,
        "num_div" => 0x54,
        "num_mul" => 0x55,
        "num_sub" => 0x56,
        "num_add" => 0x57,
        "num_enter" => 0x58,
        "num_1" => 0x59,
        "num_2" => 0x5A,
        "num_3" => 0x5B,
        "num_4" => 0x5C,
        "num_5" => 0x5D,
        "num_6" => 0x5E,
        "num_7" => 0x5F,
        "num_8" => 0x60,
        "num_9" => 0x61,
        "num_0" => 0x62,
        "num_dec" => 0x63,
        "menu" => 0x65,
        _ => return None,
    };
    Some(HidKeyToken::Key(usage))
}

/// Pure 6KRO USB HID keyboard report state machine.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HidKeyboardState {
    modifiers: u8,
    keys: [u8; 6],
}

impl HidKeyboardState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn report(&self) -> [u8; 8] {
        [
            self.modifiers,
            0,
            self.keys[0],
            self.keys[1],
            self.keys[2],
            self.keys[3],
            self.keys[4],
            self.keys[5],
        ]
    }

    pub fn is_empty(&self) -> bool {
        self.modifiers == 0 && self.keys.iter().all(|&k| k == 0)
    }

    pub fn apply(&mut self, key_names: &[String], down: bool) -> Result<[u8; 8], String> {
        let mut tokens = Vec::with_capacity(key_names.len());
        for name in key_names {
            let tok = key_name_to_hid_keyboard(name)
                .ok_or_else(|| format!("虚拟键盘不支持此按键：{name}"))?;
            tokens.push(tok);
        }
        for tok in tokens {
            match (tok, down) {
                (HidKeyToken::Modifier(bit), true) => self.modifiers |= bit,
                (HidKeyToken::Modifier(bit), false) => self.modifiers &= !bit,
                (HidKeyToken::Key(usage), true) => {
                    if !self.keys.contains(&usage) {
                        if let Some(slot) = self.keys.iter_mut().find(|k| **k == 0) {
                            *slot = usage;
                        }
                    }
                }
                (HidKeyToken::Key(usage), false) => {
                    for slot in &mut self.keys {
                        if *slot == usage {
                            *slot = 0;
                        }
                    }
                }
            }
        }
        Ok(self.report())
    }

    pub fn release_all(&mut self) -> [u8; 8] {
        self.modifiers = 0;
        self.keys = [0; 6];
        [0; 8]
    }
}

/// Encode key names for the WinUHid loopback line protocol (`SEND` / `TAP`), which uses `,` as
/// its delimiter. Maps a literal `","` key to its existing `"comma"` alias (already mapped to HID
/// usage `0x36` by `key_name_to_hid_keyboard`), preserving full compatibility with older running
/// `10RemoteHubWinUHid` services.
pub fn encode_wire_keys(keys: &[String]) -> String {
    keys.iter()
        .map(|k| {
            let trimmed = k.trim();
            if trimmed == "," { "comma" } else { trimmed }
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// Decode a comma-separated key list from a WinUHid loopback `SEND` / `TAP` command.
pub fn parse_wire_keys(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Split a combo into ordered `(modifiers, main_keys)` for realistic tap timing.
pub fn split_tap_keys(key_names: &[String]) -> Result<(Vec<String>, Vec<String>), String> {
    let mut mods = Vec::new();
    let mut mains = Vec::new();
    for name in key_names {
        let tok = key_name_to_hid_keyboard(name)
            .ok_or_else(|| format!("虚拟键盘不支持此按键：{name}"))?;
        match tok {
            HidKeyToken::Modifier(_) => mods.push(name.clone()),
            HidKeyToken::Key(_) => mains.push(name.clone()),
        }
    }
    Ok((mods, mains))
}

/// Check if a directory contains all 4 required WinUHid driver package files.
pub fn has_complete_driver_package(dir: &std::path::Path) -> bool {
    WINUHID_DRIVER_FILES
        .iter()
        .all(|name| dir.join(name).is_file())
}

/// Extract the 40-hex SHA-1 thumbprint from `certutil -dump <cer>` output (handles both English
/// "Cert Hash(sha1): ..." and Chinese "证书哈希(sha1): ...").
pub fn parse_certutil_sha1_thumbprint(output: &str) -> Option<String> {
    for line in output.lines() {
        let lower = line.to_ascii_lowercase();
        if !lower.contains("sha1") {
            continue;
        }
        let Some((_, rhs)) = line.split_once(':') else {
            continue;
        };
        let hex: String = rhs
            .chars()
            .filter(|c| c.is_ascii_hexdigit())
            .collect::<String>()
            .to_ascii_lowercase();
        if hex.len() == 40 {
            return Some(hex);
        }
    }
    None
}

/// Extract published `oemXX.inf` names whose Original Name matches `winuhiddriver.inf` from
/// `pnputil /enum-drivers` output (handles both English and Chinese Windows locales).
pub fn parse_pnputil_oem_infs_for_winuhid(output: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut current_oem: Option<String> = None;
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            current_oem = None;
            continue;
        }
        if let Some((_, rhs)) = trimmed.split_once(':') {
            let val = rhs.trim();
            let val_low = val.to_ascii_lowercase();
            if val_low.starts_with("oem") && val_low.ends_with(".inf") {
                current_oem = Some(val.to_string());
            } else if val_low.contains("winuhiddriver.inf") {
                if let Some(oem) = current_oem.take() {
                    if !found.iter().any(|x: &String| x.eq_ignore_ascii_case(&oem)) {
                        found.push(oem);
                    }
                }
            }
        }
    }
    found
}

/// Parse `%ProgramData%\10RemoteHub\winuhid.port` (`<port>\n<token>\n`).
pub fn parse_port_file_content(text: &str) -> Option<(u16, String)> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let port: u16 = lines.next()?.parse().ok()?;
    let token = lines.next()?.to_string();
    if port == 0 || token.len() < 16 {
        return None;
    }
    Some((port, token))
}

/// Shared Windows IPC ACL & bounded-line helpers used by both LocalSystem services
/// (`10RemoteHubWinUHid` and `10RemoteHubKeyTap`) so `%ProgramData%\10RemoteHub` directories,
/// staging folders, and `.port` auth token files resist pre-creation, junction hijacking, and
/// non-interactive/unprivileged token theft (Audit P1-1, P1-2, P1-3, P2-10).
#[cfg(target_os = "windows")]
pub(crate) mod ipc_acl {
    use std::ffi::{OsStr, c_void};
    use std::io::{self, BufRead};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr;
    use std::time::Instant;
    use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::{
        CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT,
        GetFileAttributesW, INVALID_FILE_ATTRIBUTES, WriteFile,
    };

    const SDDL_REVISION_1: u32 = 1;
    const SE_FILE_OBJECT: u32 = 1;
    const DACL_SECURITY_INFORMATION: u32 = 0x0000_0004;
    const PROTECTED_DACL_SECURITY_INFORMATION: u32 = 0x8000_0000;

    /// Protected DACL: SYSTEM + Builtin Administrators full control only (inherited to children).
    pub(crate) const SDDL_ADMIN_ONLY_DIR: &str = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";
    /// Protected DACL on `%ProgramData%\10RemoteHub`: SYSTEM + Admins full control, Interactive
    /// Users read+traverse only (blocks user pre-creation/write & non-interactive/network access).
    pub(crate) const SDDL_IPC_DIR: &str = "D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x1200a9;;;IU)";
    /// Protected DACL on `.port` files: SYSTEM + Admins full control, Interactive Users read-only.
    pub(crate) const SDDL_IPC_PORT_FILE: &str = "D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FR;;;IU)";

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            string_security_descriptor: *const u16,
            string_sd_revision: u32,
            security_descriptor: *mut *mut c_void,
            security_descriptor_size: *mut u32,
        ) -> i32;
        fn GetSecurityDescriptorDacl(
            p_security_descriptor: *mut c_void,
            lpb_dacl_present: *mut i32,
            p_dacl: *mut *mut c_void,
            lpb_dacl_defaulted: *mut i32,
        ) -> i32;
        fn SetNamedSecurityInfoW(
            p_object_name: *mut u16,
            object_type: u32,
            security_info: u32,
            psid_owner: *mut c_void,
            psid_group: *mut c_void,
            p_dacl: *mut c_void,
            p_sacl: *mut c_void,
        ) -> u32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(hmem: *mut c_void) -> *mut c_void;
    }

    fn to_wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(Some(0)).collect()
    }

    pub(crate) fn is_reparse_point(path: &Path) -> bool {
        let w = to_wide(path.as_os_str());
        let attrs = unsafe { GetFileAttributesW(w.as_ptr()) };
        attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }

    pub(crate) fn apply_sddl_dacl(path: &Path, sddl: &str) -> Result<(), String> {
        let sddl_w = to_wide(OsStr::new(sddl));
        let mut sd: *mut c_void = ptr::null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl_w.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                ptr::null_mut(),
            )
        } == 0
            || sd.is_null()
        {
            return Err(format!("构造安全描述符失败：{sddl}"));
        }
        let mut dacl_present: i32 = 0;
        let mut dacl: *mut c_void = ptr::null_mut();
        let mut dacl_defaulted: i32 = 0;
        let got = unsafe {
            GetSecurityDescriptorDacl(sd, &mut dacl_present, &mut dacl, &mut dacl_defaulted)
        };
        if got == 0 || dacl_present == 0 || dacl.is_null() {
            unsafe { LocalFree(sd) };
            return Err("读取安全描述符 DACL 失败".to_string());
        }
        let mut path_w = to_wide(path.as_os_str());
        let rc = unsafe {
            SetNamedSecurityInfoW(
                path_w.as_mut_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                dacl,
                ptr::null_mut(),
            )
        };
        unsafe { LocalFree(sd) };
        if rc != 0 {
            return Err(format!(
                "设置目录/文件安全权限失败（{}，错误码 {rc}）",
                path.display()
            ));
        }
        Ok(())
    }

    pub(crate) fn ensure_dir_with_sddl(dir: &Path, sddl: &str) -> Result<(), String> {
        if is_reparse_point(dir) {
            let _ = std::fs::remove_dir(dir);
            if is_reparse_point(dir) {
                return Err(format!("安全校验失败：检测到目录符号链接/挂载点 {}", dir.display()));
            }
        }
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("创建目录失败（{}）：{e}", dir.display()))?;
        if is_reparse_point(dir) {
            return Err(format!("安全校验失败：目录为符号链接/挂载点 {}", dir.display()));
        }
        apply_sddl_dacl(dir, sddl)
    }

    pub(crate) fn ensure_admin_only_dir(dir: &Path) -> Result<(), String> {
        ensure_dir_with_sddl(dir, SDDL_ADMIN_ONLY_DIR)
    }

    /// Create and write a `.port` file with protected Interactive-User read-only DACL from byte 0.
    pub(crate) fn write_ipc_port_file(path: &Path, content: &str) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            ensure_dir_with_sddl(parent, SDDL_IPC_DIR)?;
        }
        if is_reparse_point(path) || path.exists() {
            let _ = std::fs::remove_file(path);
            if is_reparse_point(path) {
                return Err(format!("安全校验失败：端口文件为符号链接 {}", path.display()));
            }
        }

        let sddl_w = to_wide(OsStr::new(SDDL_IPC_PORT_FILE));
        let mut sd: *mut c_void = ptr::null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl_w.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                ptr::null_mut(),
            )
        } == 0
            || sd.is_null()
        {
            return Err("构造端口文件安全描述符失败".to_string());
        }
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let path_w = to_wide(path.as_os_str());
        let handle = unsafe {
            CreateFileW(
                path_w.as_ptr(),
                GENERIC_WRITE,
                0,
                &sa,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL,
                ptr::null_mut(),
            )
        };
        unsafe { LocalFree(sd) };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return Err(format!("安全创建端口文件失败：{}", path.display()));
        }
        let bytes = content.as_bytes();
        let mut written: u32 = 0;
        let ok = unsafe {
            WriteFile(
                handle,
                bytes.as_ptr(),
                bytes.len() as u32,
                &mut written,
                ptr::null_mut(),
            )
        };
        unsafe { CloseHandle(handle) };
        if ok == 0 || written as usize != bytes.len() {
            let _ = std::fs::remove_file(path);
            return Err(format!("写入端口文件失败：{}", path.display()));
        }
        apply_sddl_dacl(path, SDDL_IPC_PORT_FILE)?;
        Ok(())
    }

    /// Read a newline-terminated UTF-8 line with strict byte cap and optional total deadline.
    pub(crate) fn read_bounded_line<R: BufRead>(
        reader: &mut R,
        max_bytes: usize,
        deadline: Option<Instant>,
    ) -> io::Result<Option<String>> {
        let mut out = Vec::with_capacity(128);
        loop {
            if let Some(dl) = deadline {
                if Instant::now() >= dl {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "line read deadline"));
                }
            }
            let buf = match reader.fill_buf() {
                Ok(b) => b,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            if buf.is_empty() {
                if out.is_empty() {
                    return Ok(None);
                }
                break;
            }
            if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
                let take = pos + 1;
                if out.len() + take > max_bytes {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long"));
                }
                out.extend_from_slice(&buf[..take]);
                reader.consume(take);
                break;
            }
            let n = buf.len();
            if out.len() + n > max_bytes {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long"));
            }
            out.extend_from_slice(buf);
            reader.consume(n);
        }
        String::from_utf8(out)
            .map(Some)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid utf-8"))
    }
}

#[cfg(target_os = "windows")]
pub use native::{
    default_bundled_winuhid_dir, install_winuhid, invalidate_client_cache, run_winuhid_service,
    try_release_all_keys, try_send_keys, try_tap_keys, uninstall_winuhid, winuhid_state,
};

#[cfg(target_os = "windows")]
mod native {
    use super::*;
    use std::ffi::OsStr;
    use std::io::{BufRead, BufReader, Write};
    use std::mem::size_of;
    use std::net::{TcpListener, TcpStream};
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        DIF_REGISTERDEVICE, DIGCF_ALLCLASSES, DIGCF_PRESENT, DIIRFLAG_FORCE_INF, DiInstallDriverW,
        DiUninstallDevice, HDEVINFO, SP_DEVINFO_DATA, SPDRP_HARDWAREID, SetupDiCallClassInstaller,
        SetupDiCreateDeviceInfoList, SetupDiCreateDeviceInfoW, SetupDiDestroyDeviceInfoList,
        SetupDiEnumDeviceInfo, SetupDiGetClassDevsW, SetupDiGetDeviceRegistryPropertyW,
        SetupDiGetINFClassW, SetupDiSetDeviceRegistryPropertyW,
    };
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE,
        INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING, WriteFile,
    };
    use windows_sys::Win32::System::IO::{DeviceIoControl, GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, ControlService, CreateServiceW, DeleteService, OpenSCManagerW,
        OpenServiceW, QueryServiceStatus, RegisterServiceCtrlHandlerExW, SC_MANAGER_ALL_ACCESS,
        SC_MANAGER_CONNECT, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_ALL_ACCESS,
        SERVICE_AUTO_START, SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_ERROR_NORMAL,
        SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS, SERVICE_STATUS_HANDLE,
        SERVICE_STOPPED, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS, SetServiceStatus,
        StartServiceCtrlDispatcherW, StartServiceW,
    };
    use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent};
    use windows_sys::core::GUID;

    const WINUHID_WIN32_PATH: &str = r"\\.\WinUHid";
    const ROOT_WINUHID_HWID: &str = r"Root\WinUHid";
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    #[repr(C)]
    struct WinUHidDeviceInfo {
        interface_version: u32,
        supported_events: u32,
        vendor_id: u16,
        product_id: u16,
        version_number: u16,
        container_id: GUID,
    }

    const _: () = assert!(size_of::<WinUHidDeviceInfo>() == 32);

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    fn wide_multi_sz(items: &[&str]) -> Vec<u16> {
        let mut out = Vec::new();
        for s in items {
            out.extend(OsStr::new(s).encode_wide());
            out.push(0);
        }
        out.push(0);
        out
    }

    fn program_data_dir() -> PathBuf {
        let base = std::env::var_os("ProgramData").unwrap_or_else(|| "C:\\ProgramData".into());
        Path::new(&base).join("10RemoteHub")
    }

    fn port_file() -> PathBuf {
        program_data_dir().join("winuhid.port")
    }

    fn installed_driver_dir() -> PathBuf {
        program_data_dir().join("winuhid")
    }

    pub fn default_bundled_winuhid_dir() -> Option<PathBuf> {
        let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
        let candidates = [
            exe_dir.join("winuhid"),
            exe_dir.join("resources").join("winuhid"),
            installed_driver_dir(),
        ];
        candidates.into_iter().find(|d| has_complete_driver_package(d))
    }

    struct Sc(windows_sys::Win32::System::Services::SC_HANDLE);
    impl Drop for Sc {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CloseServiceHandle(self.0) };
            }
        }
    }

    struct OwnedHandle(HANDLE);
    unsafe impl Send for OwnedHandle {}
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    // ---- Pure-Rust WinUHid virtual USB keyboard handle (used inside LocalSystem service) -----

    struct WinUHidKeyboardDevice {
        handle: OwnedHandle,
        event: OwnedHandle,
        state: HidKeyboardState,
    }

    impl WinUHidKeyboardDevice {
        fn open_and_start() -> Result<Self, String> {
            let path = wide(WINUHID_WIN32_PATH);
            let h = unsafe {
                CreateFileW(
                    path.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    std::ptr::null_mut(),
                )
            };
            if h.is_null() || h == INVALID_HANDLE_VALUE {
                let err = unsafe { GetLastError() };
                return Err(format!("无法打开 WinUHid 虚拟键盘驱动（错误码 {err}）"));
            }
            let handle = OwnedHandle(h);
            let ev_raw = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
            if ev_raw.is_null() {
                return Err("创建 WinUHid 异步事件失败".into());
            }
            let event = OwnedHandle(ev_raw);

            let info = WinUHidDeviceInfo {
                interface_version: WINUHID_VERSION_LATEST,
                supported_events: 0, // WINUHID_EVENT_NONE
                vendor_id: WINUHID_VIRTUAL_VID,
                product_id: WINUHID_VIRTUAL_PID,
                version_number: 0x0100,
                container_id: GUID {
                    data1: 0x10AE_2026,
                    data2: 0x4B42,
                    data3: 0x4849,
                    data4: [0x44, 0x31, 0x30, 0x52, 0x48, 0x55, 0x42, 0x01],
                },
            };
            let inst_id = wide("10RemoteHub-VirtualKeyboard");
            let dev = Self {
                handle,
                event,
                state: HidKeyboardState::new(),
            };
            dev.ioctl_in(
                IOCTL_WINUHID_SET_DEVICE_INFO,
                &info as *const _ as *const u8,
                size_of::<WinUHidDeviceInfo>() as u32,
            )?;
            dev.ioctl_in(
                IOCTL_WINUHID_SET_REPORT_DESCRIPTOR,
                BOOT_KEYBOARD_REPORT_DESCRIPTOR.as_ptr(),
                BOOT_KEYBOARD_REPORT_DESCRIPTOR.len() as u32,
            )?;
            dev.ioctl_in(
                IOCTL_WINUHID_SET_INSTANCE_ID,
                inst_id.as_ptr() as *const u8,
                (inst_id.len() * size_of::<u16>()) as u32,
            )?;
            dev.ioctl_in(IOCTL_WINUHID_CREATE_DEVICE, std::ptr::null(), 0)?;
            dev.ioctl_in(IOCTL_WINUHID_START_DEVICE, std::ptr::null(), 0)?;
            let _ = dev.write_report(&[0u8; 8]);
            Ok(dev)
        }

        fn ioctl_in(&self, code: u32, buf: *const u8, len: u32) -> Result<(), String> {
            unsafe { ResetEvent(self.event.0) };
            let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
            ov.hEvent = self.event.0;
            let mut returned = 0u32;
            let ok = unsafe {
                DeviceIoControl(
                    self.handle.0,
                    code,
                    buf as *const std::ffi::c_void,
                    len,
                    std::ptr::null_mut(),
                    0,
                    &mut returned,
                    &mut ov,
                )
            };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if err != ERROR_IO_PENDING {
                    return Err(format!("WinUHid IOCTL 0x{code:08X} 失败（错误码 {err}）"));
                }
                let waited =
                    unsafe { GetOverlappedResult(self.handle.0, &ov, &mut returned, 1) };
                if waited == 0 {
                    let err2 = unsafe { GetLastError() };
                    return Err(format!(
                        "WinUHid IOCTL 0x{code:08X} 等待失败（错误码 {err2}）"
                    ));
                }
            }
            Ok(())
        }

        fn write_report(&self, report: &[u8; 8]) -> Result<(), String> {
            unsafe { ResetEvent(self.event.0) };
            let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
            ov.hEvent = self.event.0;
            let mut written = 0u32;
            let ok = unsafe {
                WriteFile(
                    self.handle.0,
                    report.as_ptr(),
                    report.len() as u32,
                    &mut written,
                    &mut ov,
                )
            };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if err != ERROR_IO_PENDING {
                    return Err(format!("WinUHid 写入键盘报告失败（错误码 {err}）"));
                }
                let waited =
                    unsafe { GetOverlappedResult(self.handle.0, &ov, &mut written, 1) };
                if waited == 0 {
                    let err2 = unsafe { GetLastError() };
                    return Err(format!("WinUHid 等待写入失败（错误码 {err2}）"));
                }
            }
            Ok(())
        }

        fn send_keys(&mut self, keys: &[String], down: bool) -> Result<(), String> {
            let report = self.state.apply(keys, down)?;
            self.write_report(&report)
        }

        fn tap_keys(&mut self, keys: &[String]) -> Result<(), String> {
            let (mods, mains) = split_tap_keys(keys)?;
            if !mods.is_empty() {
                let rep = self.state.apply(&mods, true)?;
                self.write_report(&rep)?;
                if !mains.is_empty() {
                    std::thread::sleep(Duration::from_millis(12));
                }
            }
            if !mains.is_empty() {
                let rep = self.state.apply(&mains, true)?;
                self.write_report(&rep)?;
            }
            std::thread::sleep(Duration::from_millis(25));
            if !mains.is_empty() {
                let rep = self.state.apply(&mains, false)?;
                self.write_report(&rep)?;
            }
            if !mods.is_empty() {
                if !mains.is_empty() {
                    std::thread::sleep(Duration::from_millis(10));
                }
                let rep = self.state.apply(&mods, false)?;
                self.write_report(&rep)?;
            }
            Ok(())
        }

        fn release_all(&mut self) {
            if !self.state.is_empty() {
                let rep = self.state.release_all();
                let _ = self.write_report(&rep);
            }
        }
    }

    impl Drop for WinUHidKeyboardDevice {
        fn drop(&mut self) {
            let _ = self.write_report(&[0u8; 8]);
        }
    }

    // ---- Device/service inspection -----------------------------------------------------------

    /// Count present `Root\WinUHid` PnP device nodes by inspecting `SPDRP_HARDWAREID`
    /// (their generated Instance IDs are `ROOT\SYSTEM\000X` and do NOT contain "WINUHID").
    fn count_root_winuhid_devices() -> usize {
        let dev_info: HDEVINFO = unsafe {
            SetupDiGetClassDevsW(
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                DIGCF_ALLCLASSES | DIGCF_PRESENT,
            )
        };
        if dev_info == 0 || dev_info == INVALID_HANDLE_VALUE as isize {
            return 0;
        }
        let mut count = 0usize;
        let mut idx = 0u32;
        let mut dev_data: SP_DEVINFO_DATA = unsafe { std::mem::zeroed() };
        dev_data.cbSize = size_of::<SP_DEVINFO_DATA>() as u32;
        while unsafe { SetupDiEnumDeviceInfo(dev_info, idx, &mut dev_data) } != 0 {
            idx += 1;
            let mut buf = [0u16; 512];
            let mut req = 0u32;
            let ok = unsafe {
                SetupDiGetDeviceRegistryPropertyW(
                    dev_info,
                    &dev_data,
                    SPDRP_HARDWAREID,
                    std::ptr::null_mut(),
                    buf.as_mut_ptr() as *mut u8,
                    (buf.len() * size_of::<u16>()) as u32,
                    &mut req,
                )
            };
            if ok != 0 {
                let len = ((req as usize) / size_of::<u16>()).min(buf.len());
                let text = String::from_utf16_lossy(&buf[..len]).to_ascii_uppercase();
                if text.contains("ROOT\\WINUHID") {
                    count += 1;
                }
            }
        }
        unsafe { SetupDiDestroyDeviceInfoList(dev_info) };
        count
    }

    fn root_winuhid_device_present() -> bool {
        count_root_winuhid_devices() > 0
    }

    fn service_status_flags() -> (bool, bool) {
        let mgr = Sc(unsafe {
            OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT)
        });
        if mgr.0.is_null() {
            return (false, false);
        }
        let name = wide(WINUHID_SERVICE_NAME);
        let svc = Sc(unsafe { OpenServiceW(mgr.0, name.as_ptr(), SERVICE_QUERY_STATUS) });
        if svc.0.is_null() {
            return (false, false);
        }
        let mut st: SERVICE_STATUS = unsafe { std::mem::zeroed() };
        let ok = unsafe { QueryServiceStatus(svc.0, &mut st) } != 0;
        (true, ok && st.dwCurrentState == SERVICE_RUNNING)
    }

    pub fn winuhid_state() -> WinUHidState {
        let package_present = default_bundled_winuhid_dir().is_some();
        let driver_installed = root_winuhid_device_present();
        let (svc_installed, svc_running) = service_status_flags();
        let port_ready = svc_installed
            && svc_running
            && std::fs::read_to_string(port_file())
                .ok()
                .and_then(|t| parse_port_file_content(&t))
                .is_some();
        WinUHidState {
            supported: true,
            package_present,
            driver_installed,
            service_running: svc_running,
            ready: driver_installed && port_ready,
        }
    }

    // ---- Elevated install / uninstall (invoked inside 10RemoteHubDriverService.exe) ----------

    fn run_quiet_cmd(program: &str, args: &[&str]) -> Result<String, String> {
        use std::os::windows::process::CommandExt;
        let out = Command::new(program)
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("启动 {program} 失败：{e}"))?;
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
        .trim()
        .to_string();
        if out.status.success() {
            Ok(text)
        } else {
            Err(format!(
                "{program} 失败（退出码 {:?}）：{text}",
                out.status.code()
            ))
        }
    }

    fn ensure_root_winuhid_device(inf_path: &Path) -> Result<(), String> {
        if root_winuhid_device_present() {
            return Ok(());
        }
        let inf_w = wide(&inf_path.to_string_lossy());
        let mut class_guid: GUID = unsafe { std::mem::zeroed() };
        let mut class_name = [0u16; 64];
        let got = unsafe {
            SetupDiGetINFClassW(
                inf_w.as_ptr(),
                &mut class_guid,
                class_name.as_mut_ptr(),
                class_name.len() as u32,
                std::ptr::null_mut(),
            )
        };
        if got == 0 {
            let err = unsafe { GetLastError() };
            return Err(format!("读取 WinUHidDriver.inf 设备类失败（错误码 {err}）"));
        }
        let dev_info: HDEVINFO =
            unsafe { SetupDiCreateDeviceInfoList(&class_guid, std::ptr::null_mut()) };
        if dev_info == 0 || dev_info == INVALID_HANDLE_VALUE as isize {
            let err = unsafe { GetLastError() };
            return Err(format!("创建设备信息列表失败（错误码 {err}）"));
        }
        let result = (|| -> Result<(), String> {
            let mut dev_data: SP_DEVINFO_DATA = unsafe { std::mem::zeroed() };
            dev_data.cbSize = size_of::<SP_DEVINFO_DATA>() as u32;
            let create_ok = unsafe {
                SetupDiCreateDeviceInfoW(
                    dev_info,
                    class_name.as_ptr(),
                    &class_guid,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    1, // DICD_GENERATE_ID
                    &mut dev_data,
                )
            };
            if create_ok == 0 {
                let err = unsafe { GetLastError() };
                return Err(format!("创建 Root\\WinUHid 虚拟设备失败（错误码 {err}）"));
            }
            let hwids = wide_multi_sz(&[ROOT_WINUHID_HWID]);
            let prop_ok = unsafe {
                SetupDiSetDeviceRegistryPropertyW(
                    dev_info,
                    &mut dev_data,
                    SPDRP_HARDWAREID,
                    hwids.as_ptr() as *const u8,
                    (hwids.len() * size_of::<u16>()) as u32,
                )
            };
            if prop_ok == 0 {
                let err = unsafe { GetLastError() };
                return Err(format!("写入 Root\\WinUHid 硬件 ID 失败（错误码 {err}）"));
            }
            let reg_ok = unsafe {
                SetupDiCallClassInstaller(DIF_REGISTERDEVICE, dev_info, &mut dev_data)
            };
            if reg_ok == 0 {
                let err = unsafe { GetLastError() };
                return Err(format!("注册 Root\\WinUHid 虚拟设备失败（错误码 {err}）"));
            }
            Ok(())
        })();
        unsafe { SetupDiDestroyDeviceInfoList(dev_info) };
        result
    }

    fn remove_root_winuhid_devices() -> Result<(), String> {
        let dev_info: HDEVINFO = unsafe {
            SetupDiGetClassDevsW(
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                DIGCF_ALLCLASSES | DIGCF_PRESENT,
            )
        };
        if dev_info == 0 || dev_info == INVALID_HANDLE_VALUE as isize {
            return Ok(());
        }
        let mut idx = 0u32;
        let mut dev_data: SP_DEVINFO_DATA = unsafe { std::mem::zeroed() };
        dev_data.cbSize = size_of::<SP_DEVINFO_DATA>() as u32;
        while unsafe { SetupDiEnumDeviceInfo(dev_info, idx, &mut dev_data) } != 0 {
            idx += 1;
            let mut buf = [0u16; 512];
            let mut req = 0u32;
            let ok = unsafe {
                SetupDiGetDeviceRegistryPropertyW(
                    dev_info,
                    &dev_data,
                    SPDRP_HARDWAREID,
                    std::ptr::null_mut(),
                    buf.as_mut_ptr() as *mut u8,
                    (buf.len() * size_of::<u16>()) as u32,
                    &mut req,
                )
            };
            if ok != 0 {
                let text = String::from_utf16_lossy(&buf).to_ascii_uppercase();
                if text.contains("ROOT\\WINUHID") {
                    unsafe {
                        DiUninstallDevice(
                            std::ptr::null_mut(),
                            dev_info,
                            &mut dev_data,
                            0,
                            std::ptr::null_mut(),
                        );
                    }
                }
            }
        }
        unsafe { SetupDiDestroyDeviceInfoList(dev_info) };
        Ok(())
    }

    /// Elevated: trust cert, create `Root\WinUHid`, install UMDF driver, install & start service.
    pub fn install_winuhid(source_dir: &Path, helper_exe: &Path) -> Result<String, String> {
        if ipc_acl::is_reparse_point(source_dir) {
            return Err(format!(
                "安全校验失败：驱动源目录为符号链接/挂载点（{}）",
                source_dir.display()
            ));
        }
        if !has_complete_driver_package(source_dir) {
            return Err(format!(
                "未找到完整的 WinUHid 驱动文件包（目录：{}）",
                source_dir.display()
            ));
        }
        // Audit P1-3: lock `%ProgramData%\10RemoteHub` and its `winuhid` staging dir with
        // protected admin-only ACLs (refusing any pre-created reparse points/junctions) BEFORE
        // copying driver files, importing the certificate, or invoking `DiInstallDriverW`.
        ipc_acl::ensure_dir_with_sddl(&program_data_dir(), ipc_acl::SDDL_IPC_DIR)?;
        let dst = installed_driver_dir();
        ipc_acl::ensure_admin_only_dir(&dst)?;
        for f in WINUHID_DRIVER_FILES {
            let src_file = source_dir.join(f);
            let dst_file = dst.join(f);
            if ipc_acl::is_reparse_point(&src_file) {
                return Err(format!("安全校验失败：驱动源文件 {f} 为符号链接"));
            }
            if src_file != dst_file {
                if ipc_acl::is_reparse_point(&dst_file) || dst_file.exists() {
                    let _ = std::fs::remove_file(&dst_file);
                }
                std::fs::copy(&src_file, &dst_file)
                    .map_err(|e| format!("复制驱动文件 {f} 失败：{e}"))?;
            }
        }

        // Fast idempotent path: if exactly one `Root\WinUHid` node is present and the service
        // responds to PING, avoid calling `DiInstallDriverW` on a live in-use driver (which causes
        // Kernel-PnP Event 225 / spurious reboot prompts).
        if count_root_winuhid_devices() == 1 {
            let (svc_installed, svc_running) = service_status_flags();
            if svc_installed && svc_running {
                if let Ok(content) = std::fs::read_to_string(port_file()) {
                    if let Some((port, token)) = parse_port_file_content(&content) {
                        if ping_service(port, &token) {
                            return Ok(
                                "虚拟键盘驱动已就绪（无需重复安装或重启），所有语音输入法与快捷键均可直接生效。"
                                    .into(),
                            );
                        }
                    }
                }
            }
        }

        // Stop any running WinUHid service BEFORE updating/reinstalling the UMDF driver so
        // `\\.\WinUHid` is not held open (preventing PnP veto / Event 225 / reboot prompt),
        // and clean up duplicate `Root\WinUHid` nodes if a prior buggy run created >1.
        {
            let mgr = Sc(unsafe {
                OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_ALL_ACCESS)
            });
            if !mgr.0.is_null() {
                let name = wide(WINUHID_SERVICE_NAME);
                let svc = Sc(unsafe { OpenServiceW(mgr.0, name.as_ptr(), SERVICE_ALL_ACCESS) });
                if !svc.0.is_null() {
                    let mut st: SERVICE_STATUS = unsafe { std::mem::zeroed() };
                    let _ = unsafe { ControlService(svc.0, SERVICE_CONTROL_STOP, &mut st) };
                    for _ in 0..25 {
                        if unsafe { QueryServiceStatus(svc.0, &mut st) } == 0
                            || st.dwCurrentState == SERVICE_STOPPED
                        {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(120));
                    }
                }
            }
            if count_root_winuhid_devices() > 1 {
                let _ = remove_root_winuhid_devices();
            }
        }

        // 1. Trust the WinUHid UMDF signing certificate in LocalMachine Root + TrustedPublisher,
        //    and record its SHA-1 thumbprint so uninstall cleanly removes the certificate too.
        let cer_path = dst.join("WinUHidCertificate.cer");
        let cer_str = cer_path.to_string_lossy().to_string();
        if let Ok(dump) = run_quiet_cmd("certutil.exe", &["-dump", &cer_str]) {
            if let Some(thumb) = parse_certutil_sha1_thumbprint(&dump) {
                let _ = std::fs::write(dst.join("cert.thumbprint"), format!("{thumb}\n"));
            }
        }
        run_quiet_cmd("certutil.exe", &["-addstore", "-f", "Root", &cer_str])?;
        run_quiet_cmd(
            "certutil.exe",
            &["-addstore", "-f", "TrustedPublisher", &cer_str],
        )?;

        // 2. Create `Root\WinUHid` virtual device and install `WinUHidDriver.inf`.
        let inf_path = dst.join("WinUHidDriver.inf");
        ensure_root_winuhid_device(&inf_path)?;
        let inf_w = wide(&inf_path.to_string_lossy());
        let mut need_reboot = 0i32;
        let ok = unsafe {
            DiInstallDriverW(
                std::ptr::null_mut(),
                inf_w.as_ptr(),
                DIIRFLAG_FORCE_INF,
                &mut need_reboot,
            )
        };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            // Fallback to pnputil in case DiInstallDriverW needs store staging first.
            let inf_str = inf_path.to_string_lossy().to_string();
            run_quiet_cmd("pnputil.exe", &["/add-driver", &inf_str, "/install"]).map_err(
                |pnp_err| format!("安装 WinUHid 驱动失败（错误码 {err}；{pnp_err}）"),
            )?;
        }

        // 3. Create & start `10RemoteHubWinUHid` LocalSystem service.
        let mgr = Sc(unsafe {
            OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_ALL_ACCESS)
        });
        if mgr.0.is_null() {
            return Err("无法打开 Windows 服务管理器（需要管理员授权）".into());
        }
        let name = wide(WINUHID_SERVICE_NAME);
        let mut svc = Sc(unsafe { OpenServiceW(mgr.0, name.as_ptr(), SERVICE_ALL_ACCESS) });
        if svc.0.is_null() {
            let display = wide("10RemoteHub 驱动级虚拟键盘");
            let bin = wide(&format!("\"{}\" --winuhid-service", helper_exe.display()));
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
                let err = unsafe { GetLastError() };
                return Err(format!("创建虚拟键盘服务失败（错误码 {err}）"));
            }
        }
        let mut st: SERVICE_STATUS = unsafe { std::mem::zeroed() };
        let running = unsafe { QueryServiceStatus(svc.0, &mut st) } != 0
            && st.dwCurrentState == SERVICE_RUNNING;
        if !running && unsafe { StartServiceW(svc.0, 0, std::ptr::null()) } == 0 {
            let err = unsafe { GetLastError() };
            return Err(format!("启动虚拟键盘服务失败（错误码 {err}）"));
        }

        // 4. Wait up to 4 seconds for the service to open `\\.\WinUHid` and publish its port.
        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline {
            if let Ok(content) = std::fs::read_to_string(port_file()) {
                if let Some((port, token)) = parse_port_file_content(&content) {
                    if ping_service(port, &token) {
                        return Ok(
                            "虚拟键盘驱动已安装并就绪（无需重启），所有语音输入法（微信、讯飞、豆包、系统听写）与快捷键均可直接生效。"
                                .into(),
                        );
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        Err("虚拟键盘驱动已安装，但服务尚未就绪（请稍候点「重新检测」，或重启一次后重试）。".into())
    }

    /// Elevated: stop/delete service, remove `Root\WinUHid` virtual device, clean cached files.
    pub fn uninstall_winuhid() -> Result<String, String> {
        let mgr = Sc(unsafe {
            OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_ALL_ACCESS)
        });
        if !mgr.0.is_null() {
            let name = wide(WINUHID_SERVICE_NAME);
            let svc = Sc(unsafe { OpenServiceW(mgr.0, name.as_ptr(), SERVICE_ALL_ACCESS) });
            if !svc.0.is_null() {
                let mut st: SERVICE_STATUS = unsafe { std::mem::zeroed() };
                unsafe { ControlService(svc.0, SERVICE_CONTROL_STOP, &mut st) };
                for _ in 0..25 {
                    if unsafe { QueryServiceStatus(svc.0, &mut st) } == 0
                        || st.dwCurrentState == SERVICE_STOPPED
                    {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
                let _ = unsafe { DeleteService(svc.0) };
            }
        }
        let _ = std::fs::remove_file(port_file());
        let _ = remove_root_winuhid_devices();
        // Cleanly remove published WinUHidDriver.inf from Windows DriverStore.
        if let Ok(enum_out) = run_quiet_cmd("pnputil.exe", &["/enum-drivers"]) {
            for oem in parse_pnputil_oem_infs_for_winuhid(&enum_out) {
                let _ = run_quiet_cmd("pnputil.exe", &["/delete-driver", &oem, "/uninstall"]);
            }
        }
        // Cleanly remove our self-signed UMDF driver certificate from Root & TrustedPublisher.
        let dst = installed_driver_dir();
        let thumb = std::fs::read_to_string(dst.join("cert.thumbprint"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| s.len() == 40)
            .or_else(|| {
                let cer = dst.join("WinUHidCertificate.cer");
                let cer_str = cer.to_string_lossy().to_string();
                run_quiet_cmd("certutil.exe", &["-dump", &cer_str])
                    .ok()
                    .and_then(|out| parse_certutil_sha1_thumbprint(&out))
            });
        if let Some(t) = thumb {
            let _ = run_quiet_cmd("certutil.exe", &["-delstore", "Root", &t]);
            let _ = run_quiet_cmd("certutil.exe", &["-delstore", "TrustedPublisher", &t]);
        }
        let _ = std::fs::remove_dir_all(&dst);
        Ok("已彻底移除虚拟键盘驱动及对应证书，按键注入已恢复为系统默认模式。".into())
    }

    // ---- LocalSystem SCM service loop (`--winuhid-service`) ----------------------------------

    static SVC_STOP: AtomicBool = AtomicBool::new(false);
    static SVC_STATUS_HANDLE: AtomicUsize = AtomicUsize::new(0);

    fn set_svc_state(state: u32) {
        let h = SVC_STATUS_HANDLE.load(Ordering::SeqCst) as SERVICE_STATUS_HANDLE;
        if !h.is_null() {
            let mut st = SERVICE_STATUS {
                dwServiceType: SERVICE_WIN32_OWN_PROCESS,
                dwCurrentState: state,
                dwControlsAccepted: if state == SERVICE_RUNNING {
                    SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
                } else {
                    0
                },
                dwWin32ExitCode: 0,
                dwServiceSpecificExitCode: 0,
                dwCheckPoint: 0,
                dwWaitHint: 0,
            };
            unsafe { SetServiceStatus(h, &mut st) };
        }
    }

    unsafe extern "system" fn svc_ctrl_handler(
        control: u32,
        _event_type: u32,
        _event_data: *mut std::ffi::c_void,
        _context: *mut std::ffi::c_void,
    ) -> u32 {
        match control {
            SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
                SVC_STOP.store(true, Ordering::SeqCst);
                0
            }
            _ => 0,
        }
    }

    unsafe extern "system" fn svc_main(_argc: u32, _argv: *mut *mut u16) {
        let name = wide(WINUHID_SERVICE_NAME);
        let handle = unsafe {
            RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(svc_ctrl_handler), std::ptr::null())
        };
        SVC_STATUS_HANDLE.store(handle as usize, Ordering::SeqCst);
        set_svc_state(SERVICE_RUNNING);
        let _ = run_service_body();
        set_svc_state(SERVICE_STOPPED);
    }

    pub fn run_winuhid_service() -> Result<(), String> {
        SVC_STOP.store(false, Ordering::SeqCst);
        let name = wide(WINUHID_SERVICE_NAME);
        let table = [
            SERVICE_TABLE_ENTRYW {
                lpServiceName: name.as_ptr() as *mut u16,
                lpServiceProc: Some(svc_main),
            },
            SERVICE_TABLE_ENTRYW {
                lpServiceName: std::ptr::null_mut(),
                lpServiceProc: None,
            },
        ];
        let ok = unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) };
        if ok == 0 {
            // Allow direct interactive debug run if not launched by SCM
            return run_service_body();
        }
        Ok(())
    }

    const MAX_WINUHID_CLIENTS: usize = 4;
    const WINUHID_AUTH_TIMEOUT: Duration = Duration::from_secs(3);
    const WINUHID_MAX_LINE_BYTES: usize = 1024;

    struct ActiveClientGuard(Arc<AtomicUsize>);
    impl ActiveClientGuard {
        fn try_acquire(counter: &Arc<AtomicUsize>) -> Option<Self> {
            let mut cur = counter.load(Ordering::Relaxed);
            loop {
                if cur >= MAX_WINUHID_CLIENTS {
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
    impl Drop for ActiveClientGuard {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    fn run_service_body() -> Result<(), String> {
        let dev = Arc::new(Mutex::new(WinUHidKeyboardDevice::open_and_start()?));
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("虚拟键盘服务绑定端口失败：{e}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("设置非阻塞监听失败：{e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("读取监听端口失败：{e}"))?
            .port();
        let token = uuid::Uuid::new_v4().simple().to_string();
        let pf = port_file();
        // Audit P1-1: write port+token with protected Interactive-User read-only DACL from byte 0.
        ipc_acl::write_ipc_port_file(&pf, &format!("{port}\n{token}\n"))
            .map_err(|e| format!("写入虚拟键盘端口文件失败：{e}"))?;

        let active_clients = Arc::new(AtomicUsize::new(0));
        while !SVC_STOP.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => {
                    // Audit P2-10: cap concurrent TCP handlers to prevent unbounded thread spawning.
                    let Some(slot) = ActiveClientGuard::try_acquire(&active_clients) else {
                        let _ = stream.shutdown(std::net::Shutdown::Both);
                        continue;
                    };
                    let dev_clone = Arc::clone(&dev);
                    let tok_clone = token.clone();
                    std::thread::spawn(move || {
                        let _slot = slot;
                        handle_client(stream, &tok_clone, &dev_clone);
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }

        if let Ok(mut d) = dev.lock() {
            d.release_all();
        }
        let _ = std::fs::remove_file(&pf);
        Ok(())
    }

    fn handle_client(
        stream: TcpStream,
        expected_token: &str,
        dev: &Arc<Mutex<WinUHidKeyboardDevice>>,
    ) {
        // CRITICAL (Windows Winsock2): accepted sockets inherit non-blocking mode from
        // `listener.set_nonblocking(true)`! Switch back to blocking BEFORE cloning/reading,
        // otherwise `read_line` busy-spins at 100% CPU and truncates commands mid-line on WouldBlock!
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(WINUHID_AUTH_TIMEOUT));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
        let Ok(mut writer) = stream.try_clone() else {
            return;
        };
        let mut reader = BufReader::new(stream);
        let auth_deadline = Instant::now() + WINUHID_AUTH_TIMEOUT;
        let mut authed = false;

        loop {
            let line = match ipc_acl::read_bounded_line(
                &mut reader,
                WINUHID_MAX_LINE_BYTES,
                (!authed).then_some(auth_deadline),
            ) {
                Ok(None) => break,
                Ok(Some(l)) => l,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    if !authed || SVC_STOP.load(Ordering::Relaxed) {
                        break;
                    }
                    continue;
                }
                Err(_) => break,
            };
            let cmd = line.trim().to_string();
            if cmd.is_empty() {
                continue;
            }
            if !authed {
                if let Some(tok) = cmd.strip_prefix("AUTH ") {
                    if tok.trim() == expected_token {
                        authed = true;
                        let _ = reader.get_ref().set_read_timeout(Some(Duration::from_secs(30)));
                        let _ = writer.write_all(b"OK\n");
                        let _ = writer.flush();
                        continue;
                    }
                }
                let _ = writer.write_all(b"ERR unauthorized\n");
                let _ = writer.flush();
                break;
            }

            let resp: Result<(), String> = if cmd == "PING" {
                Ok(())
            } else if cmd == "RELEASE_ALL" {
                if let Ok(mut d) = dev.lock() {
                    d.release_all();
                }
                Ok(())
            } else if let Some(rest) = cmd.strip_prefix("SEND ") {
                let mut parts = rest.splitn(2, ' ');
                let dir = parts.next().unwrap_or("");
                let keys_raw = parts.next().unwrap_or("");
                let down = dir == "down";
                let keys = parse_wire_keys(keys_raw);
                if keys.is_empty() {
                    Ok(())
                } else {
                    match dev.lock() {
                        Ok(mut d) => d.send_keys(&keys, down),
                        Err(_) => Err("lock poisoned".into()),
                    }
                }
            } else if let Some(rest) = cmd.strip_prefix("TAP ") {
                let keys = parse_wire_keys(rest);
                if keys.is_empty() {
                    Ok(())
                } else {
                    match dev.lock() {
                        Ok(mut d) => d.tap_keys(&keys),
                        Err(_) => Err("lock poisoned".into()),
                    }
                }
            } else {
                Err("unknown command".into())
            };

            match resp {
                Ok(()) => {
                    if writer.write_all(b"OK\n").is_err() || writer.flush().is_err() {
                        break;
                    }
                }
                Err(msg) => {
                    let clean = msg.replace(['\r', '\n'], " ");
                    let wire = format!("ERR {clean}\n");
                    if writer.write_all(wire.as_bytes()).is_err() || writer.flush().is_err() {
                        break;
                    }
                }
            }
        }

        // Safety net: never leave any modifier/key held when the client disconnects!
        if authed {
            if let Ok(mut d) = dev.lock() {
                d.release_all();
            }
        }
    }

    // ---- Low-latency app-side client (used by win_keys::send_keys / tap_keys) ----------------

    struct ClientConn {
        writer: TcpStream,
        reader: BufReader<TcpStream>,
    }

    struct ClientSlot {
        conn: Option<ClientConn>,
        last_miss_at: Option<Instant>,
    }

    static CLIENT: OnceLock<Mutex<ClientSlot>> = OnceLock::new();

    fn client_slot() -> &'static Mutex<ClientSlot> {
        CLIENT.get_or_init(|| {
            Mutex::new(ClientSlot {
                conn: None,
                last_miss_at: None,
            })
        })
    }

    pub fn invalidate_client_cache() {
        if let Ok(mut slot) = client_slot().lock() {
            slot.conn = None;
            slot.last_miss_at = None;
        }
    }

    fn connect_and_auth(port: u16, token: &str) -> Option<ClientConn> {
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        let stream = TcpStream::connect_timeout(&addr, Duration::from_millis(250)).ok()?;
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(Duration::from_millis(400)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(300)));
        let mut writer = stream.try_clone().ok()?;
        let mut reader = BufReader::new(stream);
        let auth_wire = format!("AUTH {token}\n");
        writer.write_all(auth_wire.as_bytes()).ok()?;
        writer.flush().ok()?;
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        if line.trim() == "OK" {
            Some(ClientConn { writer, reader })
        } else {
            None
        }
    }

    fn ping_service(port: u16, token: &str) -> bool {
        let Some(mut conn) = connect_and_auth(port, token) else {
            return false;
        };
        if conn.writer.write_all(b"PING\n").is_err() || conn.writer.flush().is_err() {
            return false;
        }
        let mut line = String::new();
        conn.reader.read_line(&mut line).is_ok() && line.trim() == "OK"
    }

    fn send_command_with_retry(cmd: &str) -> Option<Result<(), String>> {
        let mut slot = client_slot().lock().ok()?;
        if slot.conn.is_none() {
            if let Some(miss) = slot.last_miss_at {
                if miss.elapsed() < Duration::from_millis(500) {
                    return None;
                }
            }
            let content = match std::fs::read_to_string(port_file()) {
                Ok(c) => c,
                Err(_) => {
                    slot.last_miss_at = Some(Instant::now());
                    return None;
                }
            };
            let Some((port, token)) = parse_port_file_content(&content) else {
                slot.last_miss_at = Some(Instant::now());
                return None;
            };
            match connect_and_auth(port, &token) {
                Some(c) => {
                    slot.conn = Some(c);
                    slot.last_miss_at = None;
                }
                None => {
                    slot.last_miss_at = Some(Instant::now());
                    return None;
                }
            }
        }

        let wire = format!("{cmd}\n");
        for attempt in 0..2 {
            let mut broken = false;
            if let Some(conn) = slot.conn.as_mut() {
                let send_ok = conn.writer.write_all(wire.as_bytes()).is_ok()
                    && conn.writer.flush().is_ok();
                if send_ok {
                    let mut resp = String::new();
                    if conn.reader.read_line(&mut resp).is_ok() {
                        let trimmed = resp.trim();
                        if trimmed == "OK" {
                            return Some(Ok(()));
                        }
                        if let Some(err) = trimmed.strip_prefix("ERR ") {
                            return Some(Err(err.to_string()));
                        }
                    }
                }
                broken = true;
            }
            if broken {
                slot.conn = None;
                if attempt == 0 {
                    if let Ok(content) = std::fs::read_to_string(port_file()) {
                        if let Some((port, token)) = parse_port_file_content(&content) {
                            slot.conn = connect_and_auth(port, &token);
                            if slot.conn.is_some() {
                                continue;
                            }
                        }
                    }
                }
                slot.last_miss_at = Some(Instant::now());
                return None;
            }
        }
        None
    }

    /// Returns `Some(Ok(()))` if injected via WinUHid, `None` if WinUHid is not active (caller
    /// should fall back to standard `SendInput`).
    pub fn try_send_keys(keys: &[String], down: bool) -> Option<Result<(), String>> {
        if keys.is_empty() || keys.iter().any(|k| key_name_to_hid_keyboard(k).is_none()) {
            return None;
        }
        let dir = if down { "down" } else { "up" };
        let cmd = format!("SEND {dir} {}", encode_wire_keys(keys));
        send_command_with_retry(&cmd)
    }

    pub fn try_tap_keys(keys: &[String]) -> Option<Result<(), String>> {
        if keys.is_empty() || keys.iter().any(|k| key_name_to_hid_keyboard(k).is_none()) {
            return None;
        }
        let cmd = format!("TAP {}", encode_wire_keys(keys));
        send_command_with_retry(&cmd)
    }

    pub fn try_release_all_keys() {
        let _ = send_command_with_retry("RELEASE_ALL");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ioctl_codes_match_winuhid_public_header_exact_values() {
        assert_eq!(IOCTL_WINUHID_SET_DEVICE_INFO, 0x0022_A000);
        assert_eq!(IOCTL_WINUHID_SET_REPORT_DESCRIPTOR, 0x0022_A004);
        assert_eq!(IOCTL_WINUHID_SET_INSTANCE_ID, 0x0022_A008);
        assert_eq!(IOCTL_WINUHID_SET_HARDWARE_IDS, 0x0022_A00C);
        assert_eq!(IOCTL_WINUHID_CREATE_DEVICE, 0x0022_A010);
        assert_eq!(IOCTL_WINUHID_START_DEVICE, 0x0022_A014);
        assert_eq!(IOCTL_WINUHID_GET_INTERFACE_VERSION, 0x0022_2024);
    }

    #[test]
    fn boot_keyboard_report_descriptor_parses_and_decodes_ralt_and_combos() {
        let mut parser = remotehub_core::hid_reports::HidReports::parse(
            &BOOT_KEYBOARD_REPORT_DESCRIPTOR,
        )
        .expect("Boot keyboard HID report descriptor must parse cleanly");

        let mut kb = HidKeyboardState::new();
        // Press standalone Right Alt (Doubao Windows voice trigger)
        let r_down = kb.apply(&["ralt".into()], true).unwrap();
        assert_eq!(r_down, [0x40, 0, 0, 0, 0, 0, 0, 0]);
        let ev_down = parser.decode(&r_down).unwrap();
        assert_eq!(ev_down, vec![("hid:7:230".to_string(), true)]);

        let r_up = kb.apply(&["ralt".into()], false).unwrap();
        assert_eq!(r_up, [0, 0, 0, 0, 0, 0, 0, 0]);
        let ev_up = parser.decode(&r_up).unwrap();
        assert_eq!(ev_up, vec![("hid:7:230".to_string(), false)]);

        // Ctrl + W combo + F24 + release_all safety
        let r_combo = kb.apply(&["ctrl".into(), "w".into(), "f24".into()], true).unwrap();
        assert_eq!(r_combo, [0x01, 0, 0x1A, 0x73, 0, 0, 0, 0]);
        assert!(!kb.is_empty());
        let r_cleared = kb.release_all();
        assert_eq!(r_cleared, [0; 8]);
        assert!(kb.is_empty());
    }

    #[test]
    fn every_standard_windows_key_maps_to_hid_keyboard_token() {
        let all_keys = [
            "a", "z", "0", "1", "9", "f1", "f12", "f13", "f24",
            "-", "=", "[", "]", "\\", ";", "'", "`", ",", ".", "/",
            "enter", "esc", "backspace", "tab", "space", "caps_lock",
            "print_screen", "scroll_lock", "pause", "insert", "home",
            "pageup", "delete", "end", "pagedown", "up", "down", "left", "right",
            "num_lock", "num_div", "num_mul", "num_sub", "num_add", "num_enter",
            "num_0", "num_1", "num_9", "num_dec", "menu",
            "ctrl", "shift", "alt", "cmd", "rctrl", "rshift", "ralt", "rcmd",
        ];
        for key in all_keys {
            assert!(
                key_name_to_hid_keyboard(key).is_some(),
                "Missing WinUHid HID keyboard mapping for '{key}'"
            );
        }
    }

    #[test]
    fn port_file_parser_and_tap_key_splitter_validate_inputs() {
        assert_eq!(
            parse_port_file_content("51234\n0123456789abcdef0123456789abcdef\n"),
            Some((51234, "0123456789abcdef0123456789abcdef".to_string()))
        );
        assert_eq!(parse_port_file_content("0\n0123456789abcdef"), None);
        assert_eq!(parse_port_file_content("51234\nshort"), None);

        let (mods, mains) = split_tap_keys(&["w".into(), "ctrl".into(), "shift".into()]).unwrap();
        assert_eq!(mods, vec!["ctrl", "shift"]);
        assert_eq!(mains, vec!["w"]);

        let cert_zh = "签名算法:\n证书哈希(sha1): 12 34 ab cd ef 01 23 45 67 89 ab cd ef 01 23 45 67 89 ab cd\n";
        assert_eq!(
            parse_certutil_sha1_thumbprint(cert_zh).as_deref(),
            Some("1234abcdef0123456789abcdef0123456789abcd")
        );
        let cert_en = "Cert Hash(sha1): AABBCCDD00112233445566778899AABBCCDDEEFF\r\n";
        assert_eq!(
            parse_certutil_sha1_thumbprint(cert_en).as_deref(),
            Some("aabbccdd00112233445566778899aabbccddeeff")
        );

        let pnp_zh = "\
发布名称:     oem42.inf
原始名称:     winuhiddriver.inf
提供程序名称: WinUHid Project

发布名称:     oem17.inf
原始名称:     other.inf
";
        assert_eq!(parse_pnputil_oem_infs_for_winuhid(pnp_zh), vec!["oem42.inf"]);
    }

    #[test]
    fn wire_protocol_round_trips_comma_single_combo_and_send_keys() {
        // Issue #38: literal "," must not be swallowed by the wire "," delimiter.
        let single_wire = encode_wire_keys(&[",".into()]);
        assert_eq!(single_wire, "comma");
        let parsed_single = parse_wire_keys(&single_wire);
        assert_eq!(parsed_single, vec!["comma"]);

        let mut kb = HidKeyboardState::new();
        let down_report = kb.apply(&parsed_single, true).unwrap();
        assert_eq!(down_report, [0, 0, 0x36, 0, 0, 0, 0, 0]);
        let up_report = kb.apply(&parsed_single, false).unwrap();
        assert_eq!(up_report, [0; 8]);
        assert!(kb.is_empty());

        // Combo `Ctrl+,` must keep both modifier and comma key.
        let combo_wire = encode_wire_keys(&["ctrl".into(), ",".into()]);
        assert_eq!(combo_wire, "ctrl,comma");
        let parsed_combo = parse_wire_keys(&combo_wire);
        assert_eq!(parsed_combo, vec!["ctrl", "comma"]);
        let (mods, mains) = split_tap_keys(&parsed_combo).unwrap();
        assert_eq!(mods, vec!["ctrl"]);
        assert_eq!(mains, vec!["comma"]);
        let combo_report = kb.apply(&parsed_combo, true).unwrap();
        assert_eq!(combo_report, [0x01, 0, 0x36, 0, 0, 0, 0, 0]);
        assert_eq!(kb.apply(&parsed_combo, false).unwrap(), [0; 8]);
        assert!(kb.is_empty());

        // Leading/trailing whitespace around `,` still encodes cleanly.
        assert_eq!(encode_wire_keys(&[" , ".into()]), "comma");
    }
}
