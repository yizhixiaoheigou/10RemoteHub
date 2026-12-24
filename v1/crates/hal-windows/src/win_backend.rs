//! Complete Windows `PlatformBackend` implementation + live SetupAPI/cfgmgr32 driver backend.

use crate::win_audio::WinAudioBridge;
use crate::win_hid_live::enumerate_win_hid_devices;
use crate::win_keys::{
    win_mouse_button, win_mouse_double_click, win_move_mouse_delta, win_scroll, win_send_keys,
    win_send_media, win_tap_keys, win_type_text,
};
use crate::win_uia::{
    win_focus_chat_input, win_list_app_menus, win_list_running_apps, win_pick_path_dialog,
    win_pick_ui_element, win_probe_ui_element, win_run_app_menu, win_run_ui_element,
};
#[cfg(target_os = "windows")]
use crate::winusb_ops::{
    LEGACY_SHARED_INTERFACE_GUID, MANAGED_REGISTRY_TAG, WinUsbBackend, WinUsbError,
    interface_guid_for,
};
use remotehub_core::model::{MouseAction, UiElementOp, UiElementSpec};
use remotehub_runtime::{
    AppMenuEntry, DetectedDevice, LaunchableAppInfo, PermissionsSnapshot, PickedUiElement,
    PlatformBackend, RunningAppInfo, WindowOp, scan_usb_devices_readonly,
};
use std::collections::BTreeMap;
use std::process::Command;
use std::sync::{Arc, Mutex};

/// Desktop and taskbar windows: WM_CLOSE there opens the shutdown dialog.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn is_shell_window_class(class: &str) -> bool {
    matches!(
        class,
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
    )
}

/// Processes hosting windows of other programs or of the shell (v0.3.1 `WinWindows.quit`):
/// closing every window of the process would hit unrelated windows.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn is_system_host_exe(exe: &str) -> bool {
    matches!(
        exe.to_ascii_lowercase().as_str(),
        "explorer.exe" | "applicationframehost.exe" | "shellexperiencehost.exe" | "winlogon.exe"
    )
}

/// Generic script/shell hosts whose filename alone must never match an unrelated running process
/// during `ToggleApp` filename fallback.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn is_generic_launcher_exe(exe: &str) -> bool {
    is_system_host_exe(exe)
        || matches!(
            exe.to_ascii_lowercase().as_str(),
            "cmd.exe"
                | "powershell.exe"
                | "pwsh.exe"
                | "conhost.exe"
                | "rundll32.exe"
                | "msiexec.exe"
                | "svchost.exe"
                | "wscript.exe"
                | "cscript.exe"
                | "javaw.exe"
                | "java.exe"
                | "python.exe"
                | "pythonw.exe"
        )
}

/// Normalize a Windows executable path for reliable comparison: trims quotes/whitespace,
/// strips `\\?\` extended-length prefixes, normalizes separators to `\`, collapses duplicate
/// slashes, and lowercases.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn normalize_win_path(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let replaced = trimmed.replace('/', "\\");
    let stripped = if let Some(rest) = replaced.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = replaced.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        replaced
    };
    let is_unc = stripped.starts_with(r"\\");
    let mut out = String::with_capacity(stripped.len());
    if is_unc {
        out.push_str(r"\\");
    }
    let body = if is_unc { stripped.trim_start_matches('\\') } else { stripped.as_str() };
    let mut prev_sep = false;
    for ch in body.chars() {
        if ch == '\\' {
            if !prev_sep {
                out.push('\\');
                prev_sep = true;
            }
        } else {
            out.push(ch);
            prev_sep = false;
        }
    }
    out.to_lowercase()
}

/// Extract a fallback-eligible lowercase `.exe` file name from a normalized path.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn exe_basename_for_match(normalized: &str) -> Option<String> {
    let name = normalized
        .rsplit(['\\', '/'])
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    if !name.ends_with(".exe") || is_generic_launcher_exe(name) {
        return None;
    }
    Some(name.to_string())
}

/// Known single-app executable renames on Windows (e.g. WeChat 3.x `WeChat.exe` -> 4.x `Weixin.exe`),
/// checked only after exact normalized path and exact filename matching find no running window.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn exe_alias_basename(exe_name: &str) -> Option<&'static str> {
    match exe_name {
        "wechat.exe" => Some("weixin.exe"),
        "weixin.exe" => Some("wechat.exe"),
        _ => None,
    }
}

/// Parent directory prefix of a normalized lowercase Windows path (without trailing backslash).
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn exe_dir_of(normalized: &str) -> Option<&str> {
    let idx = normalized.rfind('\\')?;
    let dir = &normalized[..idx];
    (!dir.is_empty()).then_some(dir)
}

/// Canonical app stem for Electron / auto-updating Windows launchers where the root launcher
/// (`WorkBuddy.exe`) spawns a versioned GUI window process (`versions\5.12.3\WorkBuddy-app.exe`).
/// Rejects overly generic stems so unrelated helpers never cross-match.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn canonical_electron_app_stem(exe_name: &str) -> Option<&str> {
    let stem = exe_name.strip_suffix(".exe")?;
    let base = stem.strip_suffix("-app").unwrap_or(stem);
    if base.is_empty()
        || matches!(
            base,
            "app"
                | "helper"
                | "launcher"
                | "update"
                | "updater"
                | "setup"
                | "electron"
                | "chrome"
                | "runtime"
                | "service"
                | "client"
                | "desktop"
                | "main"
        )
    {
        return None;
    }
    Some(base)
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn path_is_inside_dir(path_norm: &str, dir_norm: &str) -> bool {
    path_norm
        .strip_prefix(dir_norm)
        .is_some_and(|rest| rest.starts_with('\\'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
enum ExeMatchTier {
    ExactPath,
    SameFileName,
    SameDirAppVariant,
    AppSuffixVariant,
    KnownAlias,
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const TOGGLE_MATCH_TIERS: [ExeMatchTier; 5] = [
    ExeMatchTier::ExactPath,
    ExeMatchTier::SameFileName,
    ExeMatchTier::SameDirAppVariant,
    ExeMatchTier::AppSuffixVariant,
    ExeMatchTier::KnownAlias,
];

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn exe_path_matches(running_norm: &str, target_norm: &str, tier: ExeMatchTier) -> bool {
    if running_norm.is_empty() || target_norm.is_empty() {
        return false;
    }
    match tier {
        ExeMatchTier::ExactPath => running_norm == target_norm,
        ExeMatchTier::SameFileName => {
            let Some(target_name) = exe_basename_for_match(target_norm) else {
                return false;
            };
            exe_basename_for_match(running_norm).is_some_and(|r| r == target_name)
        }
        ExeMatchTier::SameDirAppVariant => {
            let (Some(target_name), Some(running_name)) = (
                exe_basename_for_match(target_norm),
                exe_basename_for_match(running_norm),
            ) else {
                return false;
            };
            let (Some(target_stem), Some(running_stem)) = (
                canonical_electron_app_stem(&target_name),
                canonical_electron_app_stem(&running_name),
            ) else {
                return false;
            };
            if target_stem != running_stem {
                return false;
            }
            let target_dir = exe_dir_of(target_norm);
            let running_dir = exe_dir_of(running_norm);
            target_dir.is_some_and(|d| path_is_inside_dir(running_norm, d))
                || running_dir.is_some_and(|d| path_is_inside_dir(target_norm, d))
        }
        ExeMatchTier::AppSuffixVariant => {
            let (Some(target_name), Some(running_name)) = (
                exe_basename_for_match(target_norm),
                exe_basename_for_match(running_norm),
            ) else {
                return false;
            };
            if target_name == running_name {
                return false;
            }
            if !(target_name.ends_with("-app.exe") || running_name.ends_with("-app.exe")) {
                return false;
            }
            canonical_electron_app_stem(&target_name)
                .zip(canonical_electron_app_stem(&running_name))
                .is_some_and(|(t, r)| t == r)
        }
        ExeMatchTier::KnownAlias => {
            let Some(target_name) = exe_basename_for_match(target_norm) else {
                return false;
            };
            let Some(alias) = exe_alias_basename(&target_name) else {
                return false;
            };
            exe_basename_for_match(running_norm).is_some_and(|r| r == alias)
        }
    }
}

/// Shortcut names that are clearly uninstallers or documentation rather than launchable apps.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn is_uninstaller_shortcut_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return true;
    }
    let low = trimmed.to_ascii_lowercase();
    trimmed.starts_with("卸载")
        || trimmed.contains("卸载 ")
        || trimmed.contains("使用手册")
        || trimmed.contains("说明文档")
        || low.starts_with("uninstall")
        || low.contains(" uninstall")
        || low.contains("uninst")
        || low.ends_with(" manual")
        || low.ends_with(" manuals")
        || low.ends_with(" documentation")
        || low.ends_with(" readme")
        || low.ends_with(" release notes")
        || low.ends_with(" help")
        || low == "readme"
        || low == "license"
}

#[cfg(any(target_os = "windows", test))]
const START_HIDDEN_ARG: &str = "--start-hidden";
/// Windows `Run` / `RunOnce` registry values have a documented 260-character limit.
#[cfg(any(target_os = "windows", test))]
const MAX_WIN_RUN_CMD_LEN: usize = 260;

#[cfg(any(target_os = "windows", test))]
fn format_win_autostart_command(exe: &str) -> Result<String, String> {
    let cmd = format!("\"{exe}\" {START_HIDDEN_ARG}");
    if cmd.encode_utf16().count() > MAX_WIN_RUN_CMD_LEN {
        return Err(format!(
            "安装路径过长，开机自启命令超过 Windows {MAX_WIN_RUN_CMD_LEN} 字符限制"
        ));
    }
    Ok(cmd)
}

#[cfg(any(target_os = "windows", test))]
fn split_win_command_tokens(cmd: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in cmd.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            c if c.is_whitespace() && !in_quotes => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

#[cfg(any(target_os = "windows", test))]
fn migrate_win_autostart_command(existing: &str) -> Option<String> {
    let trimmed = existing.trim();
    if trimmed.is_empty() {
        return None;
    }
    if split_win_command_tokens(trimmed)
        .iter()
        .any(|tok| tok == START_HIDDEN_ARG)
    {
        return None;
    }
    let migrated = format!("{trimmed} {START_HIDDEN_ARG}");
    if migrated.encode_utf16().count() > MAX_WIN_RUN_CMD_LEN {
        return None;
    }
    Some(migrated)
}

/// Hidden top-level helper/IME/IPC window classes that must never be shown when restoring a
/// tray-minimized application.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn is_hidden_helper_window_class(class: &str) -> bool {
    if matches!(
        class,
        "IME"
            | "MSCTFIME UI"
            | "OleMainThreadWndClass"
            | "GDI+ Hook Window Class"
            | "Tooltips_class32"
            | "Chrome_SystemMessageWindow"
            | "EdgeUiInputWndClass"
            | "CiceroUIWndFrame"
            | "DDEMLEvent"
    ) {
        return true;
    }
    let low = class.to_ascii_lowercase();
    low.contains("tooltip") || low.contains("messagewindow") || low.contains("msctfime")
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum AttachOutcome {
    #[default]
    None,
    SkippedMod,
    Ok,
    Fail,
}

#[cfg(any(target_os = "windows", test))]
impl AttachOutcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::SkippedMod => "skipped_mod",
            Self::Ok => "ok",
            Self::Fail => "fail",
        }
    }
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActivateMethod {
    Direct,
    Attach,
    SwitchToWindow,
}

#[cfg(any(target_os = "windows", test))]
impl ActivateMethod {
    fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Attach => "attach",
            Self::SwitchToWindow => "switch_to_window",
        }
    }
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ActivateTrace {
    ok: bool,
    method: Option<ActivateMethod>,
    mods: u8,
    attach_fg: AttachOutcome,
    attach_fg_err: u32,
    attach_tgt: AttachOutcome,
    attach_tgt_err: u32,
    polls: u8,
}

#[cfg(any(target_os = "windows", test))]
trait WindowActivatorOps {
    fn set_foreground(&mut self) -> bool;
    fn is_target_foreground(&mut self) -> bool;
    fn ensure_message_queue(&mut self);
    fn held_modifier_mask(&mut self) -> u8;
    fn attach_and_activate(&mut self) -> (AttachOutcome, u32, AttachOutcome, u32);
    fn switch_to_window(&mut self);
    fn sleep_poll(&mut self);
}

/// Layered Windows foreground activation (Issue #40):
/// 1. Plain `SetForegroundWindow` (verified against `GetForegroundWindow`, never blindly trusting a
///    taskbar-flash return).
/// 2. Ensure the background worker thread owns a Win32 message queue (`PeekMessageW`), then
///    briefly attach to both the foreground and target threads unless a modifier (e.g. a held voice
///    trigger) is down.
/// 3. Fall back to `SwitchToThisWindow(hwnd, TRUE)` — safe while modifiers are held and resilient
///    when `AttachThreadInput` fails on elevated/multi-process foreground apps — polling up to
///    ~300 ms (early-exiting as soon as foreground matches) for async Chromium/Electron/tray apps.
#[cfg(any(target_os = "windows", test))]
fn run_activate_sequence(ops: &mut impl WindowActivatorOps) -> ActivateTrace {
    let mut trace = ActivateTrace {
        ok: false,
        method: None,
        mods: 0,
        attach_fg: AttachOutcome::None,
        attach_fg_err: 0,
        attach_tgt: AttachOutcome::None,
        attach_tgt_err: 0,
        polls: 0,
    };

    let direct_ret = ops.set_foreground();
    if ops.is_target_foreground() {
        trace.ok = true;
        trace.method = Some(ActivateMethod::Direct);
        return trace;
    }
    if direct_ret {
        ops.sleep_poll();
        trace.polls += 1;
        if ops.is_target_foreground() {
            trace.ok = true;
            trace.method = Some(ActivateMethod::Direct);
            return trace;
        }
    }

    ops.ensure_message_queue();
    let mods = ops.held_modifier_mask();
    trace.mods = mods;

    if mods == 0 {
        let (fg_res, fg_err, tgt_res, tgt_err) = ops.attach_and_activate();
        trace.attach_fg = fg_res;
        trace.attach_fg_err = fg_err;
        trace.attach_tgt = tgt_res;
        trace.attach_tgt_err = tgt_err;
        if ops.is_target_foreground() {
            trace.ok = true;
            trace.method = Some(ActivateMethod::Attach);
            return trace;
        }
    } else {
        trace.attach_fg = AttachOutcome::SkippedMod;
        trace.attach_tgt = AttachOutcome::SkippedMod;
    }

    ops.switch_to_window();
    if ops.is_target_foreground() {
        trace.ok = true;
        trace.method = Some(ActivateMethod::SwitchToWindow);
        return trace;
    }
    // Audit P2-1: allow up to ~300 ms (30 x 10 ms) for async SWP_ASYNCWINDOWPOS / tray restore
    // / Electron multi-process activation, returning immediately on the first match.
    for _ in 0..30 {
        ops.sleep_poll();
        trace.polls += 1;
        if ops.is_target_foreground() {
            trace.ok = true;
            trace.method = Some(ActivateMethod::SwitchToWindow);
            return trace;
        }
    }
    trace
}

/// Strictly redacted diagnostic line for `logs/window-toggle.log` (zero app names, paths, or titles).
#[cfg(any(target_os = "windows", test))]
fn format_toggle_activate_log(
    trace: &ActivateTrace,
    from_tray: bool,
    was_iconic: bool,
    restored_ms: u32,
    windows: usize,
) -> String {
    if trace.ok {
        let method = trace.method.map(ActivateMethod::as_str).unwrap_or("unknown");
        format!(
            "toggle_app action=activate ok=true method={method} from_tray={from_tray} was_iconic={was_iconic} restored_ms={restored_ms} mods=0x{:02X} attach_fg={} attach_fg_err={} attach_tgt={} attach_tgt_err={} polls={} windows={windows}",
            trace.mods,
            trace.attach_fg.as_str(),
            trace.attach_fg_err,
            trace.attach_tgt.as_str(),
            trace.attach_tgt_err,
            trace.polls,
        )
    } else {
        let reason = if trace.mods != 0 {
            "modifier_held"
        } else if trace.attach_fg == AttachOutcome::Fail {
            "attach_failed"
        } else {
            "still_background"
        };
        format!(
            "toggle_app action=activate ok=false reason={reason} from_tray={from_tray} was_iconic={was_iconic} restored_ms={restored_ms} mods=0x{:02X} attach_fg={} attach_fg_err={} attach_tgt={} attach_tgt_err={} polls={} windows={windows}",
            trace.mods,
            trace.attach_fg.as_str(),
            trace.attach_fg_err,
            trace.attach_tgt.as_str(),
            trace.attach_tgt_err,
            trace.polls,
        )
    }
}

#[cfg(target_os = "windows")]
mod native {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Disable_DevNode, CM_Enable_DevNode, CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
        CM_Get_DevNode_Status,
        CM_GETIDLIST_FILTER_PRESENT, CM_Get_Device_ID_List_SizeW, CM_Get_Device_ID_ListW,
        CM_Get_Device_Interface_List_SizeW, CM_Get_Device_Interface_ListW, CM_Get_Device_IDW,
        CM_Get_Parent, CM_Locate_DevNodeW, CM_LOCATE_DEVNODE_NORMAL, CR_SUCCESS, DI_ENUMSINGLEINF,
        DI_FLAGSEX_ALLOWEXCLUDEDDRVS, DIOD_INHERIT_CLASSDRVS, DiInstallDevice, SP_DEVINFO_DATA,
        SP_DEVINSTALL_PARAMS_W, SP_DRVINFO_DATA_V2_W, SP_DRVINFO_DETAIL_DATA_W, SPDIT_CLASSDRIVER,
        SetupDiBuildDriverInfoList, SetupDiCreateDeviceInfoList, SetupDiDestroyDeviceInfoList,
        SetupDiEnumDriverInfoW, SetupDiGetDeviceInstallParamsW, SetupDiGetDriverInfoDetailW,
        SetupDiOpenDeviceInfoW, SetupDiSetDeviceInstallParamsW, SetupDiSetSelectedDriverW,
        SPDIT_COMPATDRIVER, SetupDiGetSelectedDriverW, SetupDiSelectBestCompatDrv,
    };
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_CANCELLED, GENERIC_READ, GENERIC_WRITE, GetLastError,
        INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, GetFullPathNameW,
        GetLongPathNameW, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, REG_MULTI_SZ, REG_SZ,
        RegCloseKey, RegCreateKeyW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
        RegSetValueExW,
    };
    use windows_sys::Win32::System::Shutdown::LockWorkStation;
    use windows_sys::Win32::System::Threading::{
        AttachThreadInput, GetCurrentThreadId, GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW, WaitForSingleObject,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
    };
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW, ShellExecuteW,
    };
    use windows_sys::Win32::Foundation::{BOOL, ERROR_ACCESS_DENIED, HWND, LPARAM, RECT};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GA_ROOTOWNER, GW_OWNER, GWL_EXSTYLE, GetAncestor, GetClassNameW,
        GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowPlacement, GetWindowRect,
        GetWindowTextLengthW, GetWindowThreadProcessId, HWND_TOP, IsHungAppWindow, IsIconic,
        IsWindowVisible, MSG, PM_NOREMOVE, PeekMessageW, PostMessageW, SW_HIDE, SW_MINIMIZE,
        SW_RESTORE, SW_SHOW, SW_SHOWNORMAL, SWP_ASYNCWINDOWPOS, SWP_NOMOVE, SWP_NOSIZE,
        SetForegroundWindow, SetWindowPos, ShowWindow, ShowWindowAsync, SwitchToThisWindow,
        WINDOWPLACEMENT, WM_CLOSE, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    };

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    fn from_wide_nul(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len])
    }

    pub fn foreground_exe_id() -> Option<String> {
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.is_null() {
            return None;
        }
        let mut pid: u32 = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid == 0 {
            return None;
        }
        exe_name_for_pid(pid).map(|name| format!("exe:{name}"))
    }

    /// True when the native Windows Alt+Tab switcher window currently holds foreground focus
    /// (mirrors v0.3.2 `app_switcher.py::win_switcher_open`).
    pub fn is_win_switcher_open() -> bool {
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.is_null() {
            return false;
        }
        let mut buf = [0u16; 128];
        let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        if n <= 0 {
            return false;
        }
        let len = (n as usize).min(buf.len());
        let class = String::from_utf16_lossy(&buf[..len]);
        matches!(
            class.as_str(),
            "XamlExplorerHostIslandWindow"
                | "MultitaskingViewFrame"
                | "TaskSwitcherWnd"
                | "ForegroundStaging"
        )
    }

    fn exe_name_for_pid(pid: u32) -> Option<String> {
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return None;
            }
            let mut buf = vec![0u16; 512];
            let mut size = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size);
            CloseHandle(handle);
            if ok == 0 || size == 0 {
                return None;
            }
            let full = String::from_utf16_lossy(&buf[..size as usize]);
            Some(
                std::path::Path::new(&full)
                    .file_name()?
                    .to_string_lossy()
                    .to_ascii_lowercase(),
            )
        }
    }

    fn class_name(hwnd: HWND) -> String {
        let mut buf = [0u16; 128];
        let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    /// v0.3.1 `WinWindows._eligible`: a visible, uncloaked application window, not a tool
    /// palette or an owned dialog.
    fn is_app_window(hwnd: HWND) -> bool {
        unsafe {
            if IsWindowVisible(hwnd) == 0 {
                return false;
            }
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if ex & WS_EX_TOOLWINDOW != 0 {
                return false;
            }
            if !GetWindow(hwnd, GW_OWNER).is_null() && ex & WS_EX_APPWINDOW == 0 {
                return false;
            }
            let mut cloaked: u32 = 0;
            let hr = DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED as _,
                (&mut cloaked as *mut u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
            !(hr == 0 && cloaked != 0)
        }
    }

    /// The foreground window and its process, refusing this app and the desktop / taskbar;
    /// `verb` names the operation in the refusal (关闭 / 收起).
    fn closable_foreground(verb: &str) -> Result<(HWND, u32), String> {
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.is_null() {
            return Err(format!("没有可{verb}的前台窗口"));
        }
        let mut pid: u32 = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid == 0 {
            return Err(format!("没有可{verb}的前台窗口"));
        }
        if pid == std::process::id() {
            return Err(format!("当前前台是本软件；请切到要{verb}的应用后再按遥控器"));
        }
        if super::is_shell_window_class(&class_name(hwnd)) {
            return Err(format!("桌面和任务栏不能通过遥控器{verb}"));
        }
        Ok((hwnd, pid))
    }

    fn post_close(hwnd: HWND) -> Result<(), String> {
        if unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) } != 0 {
            return Ok(());
        }
        if unsafe { GetLastError() } == ERROR_ACCESS_DENIED {
            return Err("当前前台窗口以管理员权限运行，普通权限程序无法关闭它".to_string());
        }
        Err("窗口未接受关闭请求".to_string())
    }

    /// 关闭当前窗口: ask the foreground window to close (WM_CLOSE keeps its save prompt).
    pub fn close_foreground_window() -> Result<(), String> {
        let (hwnd, _) = closable_foreground("关闭")?;
        post_close(hwnd)
    }

    /// 退出当前应用 (v0.3.1 `WinWindows.quit`): ask every window of the foreground process to
    /// close. Each shows its own unsaved-document prompt; apps set to stay in the tray may keep
    /// running in the background. Shell-hosted windows only get 「关闭当前窗口」.
    pub fn quit_foreground_app() -> Result<(), String> {
        let (hwnd, pid) = closable_foreground("关闭")?;
        if exe_name_for_pid(pid).is_some_and(|exe| super::is_system_host_exe(&exe)) {
            return Err("此窗口由系统宿主管理，请使用「关闭当前窗口」".to_string());
        }
        struct Search {
            pid: u32,
            found: Vec<HWND>,
        }
        unsafe extern "system" fn each(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let search = unsafe { &mut *(lparam as *mut Search) };
            let mut pid: u32 = 0;
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            if pid == search.pid && is_app_window(hwnd) {
                search.found.push(hwnd);
            }
            1
        }
        let mut search = Search { pid, found: Vec::new() };
        unsafe { EnumWindows(Some(each), (&mut search as *mut Search) as LPARAM) };
        if !search.found.contains(&hwnd) {
            search.found.insert(0, hwnd);
        }
        let mut first_err = None;
        for w in search.found {
            if let Err(e) = post_close(w) {
                first_err.get_or_insert(e);
            }
        }
        first_err.map_or(Ok(()), Err)
    }

    /// Target of a `.lnk` shortcut (IShellLink), or `None` when it has no file target
    /// (Store apps, special folders).
    pub fn resolve_shortcut(path: &str) -> Option<String> {
        use windows::Win32::System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize, IPersistFile, STGM_READ,
        };
        use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
        use windows::core::{HSTRING, Interface};
        // SAFETY: MTA initialisation of the calling thread, balanced below when it succeeded.
        let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let resolved = (|| {
            let link: IShellLinkW =
                unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.ok()?;
            let file: IPersistFile = link.cast().ok()?;
            unsafe { file.Load(&HSTRING::from(path), STGM_READ) }.ok()?;
            let mut buf = vec![0u16; 32768];
            unsafe { link.GetPath(&mut buf, ptr::null_mut(), 0) }.ok()?;
            Some(from_wide_nul(&buf)).filter(|p| !p.is_empty())
        })();
        if init.is_ok() {
            unsafe { CoUninitialize() };
        }
        resolved
    }

    fn expand_long_path(path: &str) -> String {
        let wide = to_wide(path);
        let mut full_buf = vec![0u16; 32768];
        let full_len = unsafe {
            GetFullPathNameW(wide.as_ptr(), full_buf.len() as u32, full_buf.as_mut_ptr(), ptr::null_mut())
        };
        let step1 = if full_len > 0 && (full_len as usize) < full_buf.len() {
            String::from_utf16_lossy(&full_buf[..full_len as usize])
        } else {
            path.to_string()
        };
        let wide1 = to_wide(&step1);
        let mut long_buf = vec![0u16; 32768];
        let long_len =
            unsafe { GetLongPathNameW(wide1.as_ptr(), long_buf.as_mut_ptr(), long_buf.len() as u32) };
        if long_len > 0 && (long_len as usize) < long_buf.len() {
            String::from_utf16_lossy(&long_buf[..long_len as usize])
        } else {
            step1
        }
    }

    fn normalized_exe_path(path: &str) -> String {
        normalize_win_path(&expand_long_path(path))
    }

    fn exe_path_for_pid(pid: u32) -> Option<String> {
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return None;
            }
            let mut buf = vec![0u16; 32768];
            let mut size = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size);
            CloseHandle(handle);
            (ok != 0 && size != 0).then(|| String::from_utf16_lossy(&buf[..size as usize]))
        }
    }

    /// Strict predicate for a restorable tray-hidden top-level main window (e.g. WeChat / Weixin
    /// closed to the notification area). Returns its area when eligible so the main window wins
    /// over smaller hidden widgets.
    fn tray_main_window_area(hwnd: HWND) -> Option<i64> {
        unsafe {
            if IsWindowVisible(hwnd) != 0 {
                return None;
            }
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if ex & WS_EX_TOOLWINDOW != 0 {
                return None;
            }
            if !GetWindow(hwnd, GW_OWNER).is_null() {
                return None;
            }
            let mut cloaked: u32 = 0;
            let hr = DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED as _,
                (&mut cloaked as *mut u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
            if hr == 0 && cloaked != 0 {
                return None;
            }
            if GetWindowTextLengthW(hwnd) <= 0 {
                return None;
            }
            if is_hidden_helper_window_class(&class_name(hwnd)) {
                return None;
            }
            let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            let mut w = 0i64;
            let mut h = 0i64;
            if GetWindowRect(hwnd, &mut r) != 0 {
                w = i64::from(r.right - r.left);
                h = i64::from(r.bottom - r.top);
            }
            if w < 200 || h < 150 {
                let mut wp: WINDOWPLACEMENT = std::mem::zeroed();
                wp.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
                if GetWindowPlacement(hwnd, &mut wp) != 0 {
                    let nr = wp.rcNormalPosition;
                    w = i64::from(nr.right - nr.left);
                    h = i64::from(nr.bottom - nr.top);
                }
            }
            (w >= 200 && h >= 150).then_some(w.saturating_mul(h))
        }
    }

    /// Application windows whose process matches `target_norm` at `tier`, topmost first.
    fn app_windows_of_tier(target_norm: &str, tier: ExeMatchTier) -> Vec<(HWND, u32)> {
        struct Search {
            target_norm: String,
            tier: ExeMatchTier,
            pids: BTreeMap<u32, bool>,
            found: Vec<(HWND, u32)>,
        }
        unsafe extern "system" fn each(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let search = unsafe { &mut *(lparam as *mut Search) };
            if !is_app_window(hwnd) {
                return 1;
            }
            let mut pid: u32 = 0;
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            if pid == 0 {
                return 1;
            }
            let target_norm = &search.target_norm;
            let tier = search.tier;
            let matches = *search.pids.entry(pid).or_insert_with(|| {
                exe_path_for_pid(pid).is_some_and(|p| {
                    exe_path_matches(&normalized_exe_path(&p), target_norm, tier)
                })
            });
            if matches {
                search.found.push((hwnd, pid));
            }
            1
        }
        let mut search = Search {
            target_norm: target_norm.to_string(),
            tier,
            pids: BTreeMap::new(),
            found: Vec::new(),
        };
        unsafe { EnumWindows(Some(each), (&mut search as *mut Search) as LPARAM) };
        search.found
    }

    /// Restorable tray-hidden main window of a running process matching `target_norm` at `tier`.
    fn tray_windows_of_tier(target_norm: &str, tier: ExeMatchTier) -> Vec<(HWND, u32)> {
        struct Search {
            target_norm: String,
            tier: ExeMatchTier,
            pids: BTreeMap<u32, bool>,
            found: Vec<(HWND, u32, i64)>,
        }
        unsafe extern "system" fn each(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let search = unsafe { &mut *(lparam as *mut Search) };
            let Some(area) = tray_main_window_area(hwnd) else {
                return 1;
            };
            let mut pid: u32 = 0;
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            if pid == 0 {
                return 1;
            }
            let target_norm = &search.target_norm;
            let tier = search.tier;
            let matches = *search.pids.entry(pid).or_insert_with(|| {
                exe_path_for_pid(pid).is_some_and(|p| {
                    exe_path_matches(&normalized_exe_path(&p), target_norm, tier)
                })
            });
            if matches {
                search.found.push((hwnd, pid, area));
            }
            1
        }
        let mut search = Search {
            target_norm: target_norm.to_string(),
            tier,
            pids: BTreeMap::new(),
            found: Vec::new(),
        };
        unsafe { EnumWindows(Some(each), (&mut search as *mut Search) as LPARAM) };
        search.found.sort_by(|a, b| b.2.cmp(&a.2));
        search.found.into_iter().map(|(h, p, _)| (h, p)).collect()
    }

    /// Find matching running windows for `exe` using ordered fallback:
    /// visible (exact path -> filename -> same-install-dir `*-app.exe` -> `*-app.exe` suffix ->
    /// known alias), then tray-hidden main window (same priority). Returns `(windows, from_tray)`.
    fn find_toggle_windows(exe: &str) -> (Vec<(HWND, u32)>, bool) {
        let target_norm = normalized_exe_path(exe);
        if target_norm.is_empty() {
            return (Vec::new(), false);
        }
        for tier in TOGGLE_MATCH_TIERS {
            let visible = app_windows_of_tier(&target_norm, tier);
            if !visible.is_empty() {
                return (visible, false);
            }
        }
        for tier in TOGGLE_MATCH_TIERS {
            let hidden = tray_windows_of_tier(&target_norm, tier);
            if !hidden.is_empty() {
                return (hidden, true);
            }
        }
        (Vec::new(), false)
    }

    /// Append one redacted line to `%LOCALAPPDATA%\RemoteHub\logs\window-toggle.log` (512 KiB cap).
    fn toggle_log_line(line: &str) {
        let Some(base) = std::env::var_os("LOCALAPPDATA") else {
            return;
        };
        let dir = std::path::Path::new(&base).join("RemoteHub").join("logs");
        let path = dir.join("window-toggle.log");
        let _ = std::fs::create_dir_all(&dir);
        if std::fs::metadata(&path).is_ok_and(|m| m.len() >= 512 * 1024) {
            let _ = std::fs::rename(&path, path.with_extension("log.1"));
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            use std::io::Write;
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0);
            let _ = f.write_all(format!("{ts:.3} {line}\n").as_bytes());
        }
    }

    fn is_shell_desktop_or_taskbar(hwnd: HWND) -> bool {
        if hwnd.is_null() {
            return false;
        }
        let mut buf = [0u16; 128];
        let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        if n <= 0 {
            return false;
        }
        let class = String::from_utf16_lossy(&buf[..(n as usize).min(buf.len())]);
        is_shell_window_class(&class)
    }

    struct LiveWindowActivator<'a> {
        hwnd: HWND,
        from_tray: bool,
        windows: &'a [(HWND, u32)],
    }

    impl WindowActivatorOps for LiveWindowActivator<'_> {
        fn set_foreground(&mut self) -> bool {
            unsafe { SetForegroundWindow(self.hwnd) != 0 }
        }

        fn is_target_foreground(&mut self) -> bool {
            let fg = unsafe { GetForegroundWindow() };
            if fg.is_null() || is_shell_desktop_or_taskbar(fg) {
                return false;
            }
            if fg == self.hwnd {
                return true;
            }
            // Audit P2-2: when restoring from tray, require foreground to be the target window
            // itself or owned by it (so a sibling floating popup does not mask an un-raised main
            // window). Also `is_shell_desktop_or_taskbar` above prevents explorer desktop/taskbar
            // from false-matching File Explorer windows.
            if self.from_tray {
                return unsafe { GetAncestor(fg, GA_ROOTOWNER) } == self.hwnd;
            }
            let mut fg_pid: u32 = 0;
            unsafe { GetWindowThreadProcessId(fg, &mut fg_pid) };
            fg_pid != 0 && self.windows.iter().any(|&(h, p)| h == fg || p == fg_pid)
        }

        fn ensure_message_queue(&mut self) {
            let mut msg: MSG = unsafe { std::mem::zeroed() };
            unsafe { PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_NOREMOVE) };
        }

        fn held_modifier_mask(&mut self) -> u8 {
            const MODS: [(u16, u8); 5] = [
                (VK_SHIFT, 0x01),
                (VK_CONTROL, 0x02),
                (VK_MENU, 0x04),
                (VK_LWIN, 0x08),
                (VK_RWIN, 0x10),
            ];
            let mut mask = 0u8;
            for (vk, bit) in MODS {
                if (unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000) != 0 {
                    mask |= bit;
                }
            }
            mask
        }

        fn attach_and_activate(&mut self) -> (AttachOutcome, u32, AttachOutcome, u32) {
            unsafe {
                let fg = GetForegroundWindow();
                let current = GetCurrentThreadId();
                let fg_thread = if fg.is_null() {
                    0
                } else {
                    GetWindowThreadProcessId(fg, ptr::null_mut())
                };
                let tgt_thread = GetWindowThreadProcessId(self.hwnd, ptr::null_mut());

                let (attach_fg, attach_fg_err) = if fg_thread != 0 && fg_thread != current {
                    if AttachThreadInput(current, fg_thread, 1) != 0 {
                        (AttachOutcome::Ok, 0)
                    } else {
                        (AttachOutcome::Fail, GetLastError())
                    }
                } else {
                    (AttachOutcome::None, 0)
                };

                let (attach_tgt, attach_tgt_err) =
                    if tgt_thread != 0 && tgt_thread != current && tgt_thread != fg_thread {
                        if AttachThreadInput(current, tgt_thread, 1) != 0 {
                            (AttachOutcome::Ok, 0)
                        } else {
                            (AttachOutcome::Fail, GetLastError())
                        }
                    } else {
                        (AttachOutcome::None, 0)
                    };

                if attach_fg == AttachOutcome::Ok
                    || attach_tgt == AttachOutcome::Ok
                    || fg_thread == current
                    || tgt_thread == current
                {
                    // Audit P1-1: use async SetWindowPos instead of synchronous BringWindowToTop
                    // so a hung/slow target UI thread can NEVER stall the engine mutex or input queues.
                    SetWindowPos(
                        self.hwnd,
                        HWND_TOP,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_ASYNCWINDOWPOS,
                    );
                    SetForegroundWindow(self.hwnd);
                }

                if attach_tgt == AttachOutcome::Ok {
                    AttachThreadInput(current, tgt_thread, 0);
                }
                if attach_fg == AttachOutcome::Ok {
                    AttachThreadInput(current, fg_thread, 0);
                }
                (attach_fg, attach_fg_err, attach_tgt, attach_tgt_err)
            }
        }

        fn switch_to_window(&mut self) {
            unsafe {
                SwitchToThisWindow(self.hwnd, 1);
            }
            if !self.is_target_foreground() {
                unsafe {
                    SetWindowPos(
                        self.hwnd,
                        HWND_TOP,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_ASYNCWINDOWPOS,
                    );
                    SetForegroundWindow(self.hwnd);
                }
            }
        }

        fn sleep_poll(&mut self) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// 打开 / 收起 App (v0.3.1 `WindowController.toggle`): not running → launch the target
    /// (shortcuts keep their arguments); in the foreground → minimize its windows; otherwise
    /// restore and bring up its topmost window (including tray-hidden main windows).
    /// Shortcuts are matched by the program they point at, with normalized path → filename → alias fallback.
    pub fn toggle_app(target: &str) -> Result<(), String> {
        let exe = if target.to_ascii_lowercase().ends_with(".lnk") {
            resolve_shortcut(target)
        } else {
            Some(target.to_string())
        };
        let (windows, from_tray) = exe
            .as_deref()
            .map(find_toggle_windows)
            .unwrap_or_else(|| (Vec::new(), false));
        let Some(&(top, _)) = windows.first() else {
            let res = shell_open(target);
            toggle_log_line(&format!("toggle_app action=launch ok={}", res.is_ok()));
            return res;
        };
        if !from_tray {
            let fg = unsafe { GetForegroundWindow() };
            let mut fg_pid: u32 = 0;
            if !fg.is_null() && !is_shell_desktop_or_taskbar(fg) {
                unsafe { GetWindowThreadProcessId(fg, &mut fg_pid) };
            }
            if fg_pid != 0 && windows.iter().any(|&(_, pid)| pid == fg_pid) {
                for &(hwnd, _) in &windows {
                    if unsafe { IsIconic(hwnd) } == 0 {
                        unsafe { ShowWindowAsync(hwnd, SW_MINIMIZE) };
                    }
                }
                toggle_log_line(&format!(
                    "toggle_app action=minimize ok=true windows={}",
                    windows.len()
                ));
                return Ok(());
            }
        } else {
            unsafe { ShowWindowAsync(top, SW_SHOW) };
        }
        let was_iconic = unsafe { IsIconic(top) } != 0;
        if was_iconic {
            unsafe { ShowWindowAsync(top, SW_RESTORE) };
        }
        let mut restored_ms = 0u32;
        if from_tray || was_iconic {
            while restored_ms < 80 {
                let iconic_done = !was_iconic || unsafe { IsIconic(top) } == 0;
                let visible_done = !from_tray || unsafe { IsWindowVisible(top) } != 0;
                if iconic_done && visible_done {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
                restored_ms += 10;
            }
        }
        // Audit P1-1: never attempt AttachThreadInput / activation against a hung UI thread.
        if unsafe { IsHungAppWindow(top) } != 0 {
            toggle_log_line(&format!(
                "toggle_app action=activate ok=false reason=target_hung from_tray={from_tray} was_iconic={was_iconic} restored_ms={restored_ms} windows={}",
                windows.len()
            ));
            return Err(
                "目标程序当前无响应，已跳过切窗以避免卡住遥控器；请等待该程序恢复或手动切换。"
                    .to_string(),
            );
        }
        let mut activator = LiveWindowActivator {
            hwnd: top,
            from_tray,
            windows: &windows,
        };
        let trace = run_activate_sequence(&mut activator);
        toggle_log_line(&format_toggle_activate_log(
            &trace,
            from_tray,
            was_iconic,
            restored_ms,
            windows.len(),
        ));
        if trace.ok {
            Ok(())
        } else {
            Err("未能将目标窗口切到前台（可能被系统前台保护拦截或前台为管理员窗口）；若频繁出现，可改用系统快捷键 Win + 数字 切换任务栏应用。".to_string())
        }
    }

    /// 收起当前窗口 (v0.3.1 `minimize_current`): never this app's own window or the desktop.
    pub fn minimize_foreground() -> Result<(), String> {
        let (hwnd, _) = closable_foreground("收起")?;
        unsafe { ShowWindow(hwnd, SW_MINIMIZE) };
        Ok(())
    }

    pub fn lock_workstation() -> Result<(), String> {
        let ok = unsafe { LockWorkStation() };
        if ok == 0 {
            return Err("锁屏失败".to_string());
        }
        Ok(())
    }

    /// Discover launchable Windows applications by merging currently running windows,
    /// user Desktop (including redirected OneDrive Desktop), hidden Public Desktop,
    /// and user/common Start Menu shortcuts, deduplicated by normalized target path.
    pub fn list_launchable_apps() -> Vec<LaunchableAppInfo> {
        use std::collections::HashSet;
        use std::path::{Path, PathBuf};
        use windows::Win32::System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ,
        };
        use windows::Win32::UI::Shell::{
            FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_PublicDesktop,
            IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellLink,
        };
        use windows::core::{GUID, HSTRING, Interface};

        fn known_folder(id: &GUID) -> Option<PathBuf> {
            unsafe {
                let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
                let s = raw.to_string().ok();
                CoTaskMemFree(Some(raw.0.cast()));
                s.filter(|p| !p.trim().is_empty()).map(PathBuf::from)
            }
        }

        fn collect_shortcuts(dir: &Path, depth: usize, out: &mut Vec<(String, PathBuf)>) {
            if out.len() >= 600 {
                return;
            }
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                if out.len() >= 600 {
                    break;
                }
                let path = entry.path();
                let Ok(ft) = entry.file_type() else { continue };
                if ft.is_dir() && depth > 0 {
                    collect_shortcuts(&path, depth - 1, out);
                    continue;
                }
                if !ft.is_file() {
                    continue;
                }
                let is_lnk = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
                if !is_lnk {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                if is_uninstaller_shortcut_name(stem) {
                    continue;
                }
                out.push((stem.trim().to_string(), path));
            }
        }

        // 1. Collect running visible application windows (excluding self and generic hosts).
        struct RunningSearch {
            self_pid: u32,
            seen_pids: HashSet<u32>,
            paths: Vec<String>,
        }
        unsafe extern "system" fn enum_running(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let s = unsafe { &mut *(lparam as *mut RunningSearch) };
            if !is_app_window(hwnd) {
                return 1;
            }
            let mut pid: u32 = 0;
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            if pid == 0 || pid == s.self_pid || !s.seen_pids.insert(pid) {
                return 1;
            }
            if let Some(p) = exe_path_for_pid(pid) {
                let norm = normalize_win_path(&p);
                if exe_basename_for_match(&norm).is_some() {
                    s.paths.push(p);
                }
            }
            1
        }
        let mut running = RunningSearch {
            self_pid: std::process::id(),
            seen_pids: HashSet::new(),
            paths: Vec::new(),
        };
        unsafe { EnumWindows(Some(enum_running), (&mut running as *mut RunningSearch) as LPARAM) };

        let running_norms: HashSet<String> = running
            .paths
            .iter()
            .map(|p| normalized_exe_path(p))
            .filter(|p| !p.is_empty())
            .collect();
        let running_names: HashSet<String> = running_norms
            .iter()
            .filter_map(|p| exe_basename_for_match(p))
            .collect();

        // Keyed by normalized launch path -> (priority, LaunchableAppInfo).
        // Lower priority number wins when merging duplicates (desktop > start_menu > running raw exe).
        let mut merged: BTreeMap<String, (u8, LaunchableAppInfo)> = BTreeMap::new();
        let mut insert_item = |key: String, rank: u8, name: String, path: String, source: &str| {
            if key.is_empty() || name.is_empty() || path.is_empty() {
                return;
            }
            if name.eq_ignore_ascii_case("10RemoteHub") {
                return;
            }
            match merged.get_mut(&key) {
                Some((existing_rank, existing)) => {
                    if rank < *existing_rank {
                        *existing_rank = rank;
                        existing.name = name;
                        existing.path = path;
                    }
                    if source == "running" {
                        existing.source = "running".to_string();
                    }
                }
                None => {
                    merged.insert(
                        key,
                        (
                            rank,
                            LaunchableAppInfo {
                                name,
                                path,
                                source: source.to_string(),
                            },
                        ),
                    );
                }
            }
        };

        // 2. Scan Desktop (personal + hidden Public Desktop) and Start Menu shortcuts in one COM scope.
        let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let link: Option<IShellLinkW> =
            unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.ok();
        let persist: Option<IPersistFile> = link.as_ref().and_then(|l| l.cast().ok());

        let resolve_lnk_with_args = |lnk: &Path| -> Option<(String, bool)> {
            let (l, pf) = (link.as_ref()?, persist.as_ref()?);
            let lnk_str = lnk.to_str()?;
            unsafe { pf.Load(&HSTRING::from(lnk_str), STGM_READ) }.ok()?;
            let mut path_buf = vec![0u16; 32768];
            unsafe { l.GetPath(&mut path_buf, ptr::null_mut(), 0) }.ok()?;
            let target = from_wide_nul(&path_buf);
            let mut args_buf = vec![0u16; 2048];
            let has_args = unsafe { l.GetArguments(&mut args_buf) }
                .ok()
                .map(|()| !from_wide_nul(&args_buf).trim().is_empty())
                .unwrap_or(false);
            Some((target, has_args))
        };

        let mut sources: Vec<(PathBuf, usize, u8, &str)> = Vec::new();
        if let Some(d) = known_folder(&FOLDERID_Desktop) {
            sources.push((d, 0, 1, "desktop"));
        }
        if let Some(d) = known_folder(&FOLDERID_PublicDesktop) {
            sources.push((d, 0, 1, "desktop"));
        }
        if let Some(d) = known_folder(&FOLDERID_Programs) {
            sources.push((d, 2, 2, "start_menu"));
        }
        if let Some(d) = known_folder(&FOLDERID_CommonPrograms) {
            sources.push((d, 2, 2, "start_menu"));
        }

        for (dir, depth, rank, src_label) in sources {
            let mut lnks = Vec::new();
            collect_shortcuts(&dir, depth, &mut lnks);
            for (name, lnk_path) in lnks {
                let lnk_str = lnk_path.to_string_lossy().to_string();
                let resolved = resolve_lnk_with_args(&lnk_path);
                let (launch_path, norm_key, is_running) = match resolved {
                    Some((target, has_args)) if !target.trim().is_empty() => {
                        let norm_t = normalized_exe_path(&target);
                        if !norm_t.ends_with(".exe") {
                            continue;
                        }
                        if is_uninstaller_shortcut_name(
                            Path::new(&target)
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or(""),
                        ) {
                            continue;
                        }
                        let base = exe_basename_for_match(&norm_t);
                        if base.is_none() && !has_args {
                            continue;
                        }
                        let active = running_norms.contains(&norm_t)
                            || base.as_deref().is_some_and(|b| running_names.contains(b));
                        let chosen = if !has_args && Path::new(&target).is_file() {
                            target
                        } else {
                            lnk_str
                        };
                        let key = if has_args {
                            normalize_win_path(&chosen)
                        } else {
                            norm_t
                        };
                        (chosen, key, active)
                    }
                    _ => {
                        // Store / shell shortcuts with empty file target stay launchable via `.lnk`.
                        let key = normalize_win_path(&lnk_str);
                        (lnk_str, key, false)
                    }
                };
                let effective_src = if is_running { "running" } else { src_label };
                insert_item(norm_key, rank, name, launch_path, effective_src);
            }
        }

        drop(persist);
        drop(link);
        if init.is_ok() {
            unsafe { CoUninitialize() };
        }

        // 3. Add any running apps that didn't have a Desktop/Start Menu shortcut.
        for path in running.paths {
            let norm = normalized_exe_path(&path);
            let stem = Path::new(&path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .trim()
                .to_string();
            insert_item(norm, 3, stem, path, "running");
        }

        let mut out: Vec<LaunchableAppInfo> = merged.into_values().map(|(_, info)| info).collect();
        let src_order = |s: &str| match s {
            "running" => 0u8,
            "desktop" => 1u8,
            "start_menu" => 2u8,
            _ => 3u8,
        };
        out.sort_by(|a, b| {
            src_order(&a.source)
                .cmp(&src_order(&b.source))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        out
    }

    pub fn shell_open(target: &str) -> Result<(), String> {
        let w_open = to_wide("open");
        let w_target = to_wide(target);
        let rc = unsafe {
            ShellExecuteW(
                ptr::null_mut(),
                w_open.as_ptr(),
                w_target.as_ptr(),
                ptr::null(),
                ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if (rc as isize) <= 32 {
            return Err(format!("无法打开目标：{target}"));
        }
        Ok(())
    }

    pub fn run_elevated_helper(
        exe: &std::path::Path,
        args: &str,
        timeout_ms: u32,
        action_label: &str,
    ) -> Result<(), String> {
        run_elevated_helper_with_stage(exe, args, timeout_ms, action_label, None, |_| {})
    }

    pub fn run_elevated_helper_with_stage<F>(
        exe: &std::path::Path,
        args: &str,
        timeout_ms: u32,
        action_label: &str,
        stage_file: Option<&std::path::Path>,
        mut on_confirm_stage: F,
    ) -> Result<(), String>
    where
        F: FnMut(Option<u64>),
    {
        const WAIT_OBJECT_0: u32 = 0x0000_0000;
        const WAIT_TIMEOUT: u32 = 0x0000_0102;
        if !exe.exists() {
            return Err("未找到驱动管理助手，请重新运行官方安装程序修复安装。".to_string());
        }
        let w_verb = to_wide("runas");
        let w_file = to_wide(&exe.to_string_lossy());
        let w_params = to_wide(args);
        let mut sei: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
        sei.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        sei.fMask = SEE_MASK_NOCLOSEPROCESS;
        sei.lpVerb = w_verb.as_ptr();
        sei.lpFile = w_file.as_ptr();
        sei.lpParameters = w_params.as_ptr();
        sei.nShow = SW_HIDE;

        let ok = unsafe { ShellExecuteExW(&mut sei) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_CANCELLED {
                return Err(format!("已取消管理员授权，未执行{action_label}。"));
            }
            return Err(format!("无法拉起管理员授权（错误码 {err}）。"));
        }

        if !sei.hProcess.is_null() {
            let deadline =
                std::time::Instant::now() + std::time::Duration::from_millis(u64::from(timeout_ms));
            let mut stage_notified = false;
            unsafe {
                loop {
                    let wait_rc = WaitForSingleObject(sei.hProcess, 150);
                    if wait_rc == WAIT_OBJECT_0 {
                        break;
                    }
                    if wait_rc == WAIT_TIMEOUT {
                        if !stage_notified {
                            if let Some(sf) = stage_file {
                                if let Ok(text) = std::fs::read_to_string(sf) {
                                    if let Some(rest) = text.trim().strip_prefix("awaiting_confirm:")
                                    {
                                        let secs = rest.trim().parse::<u64>().unwrap_or(20);
                                        on_confirm_stage(Some(secs));
                                        stage_notified = true;
                                    }
                                }
                            }
                        }
                        if std::time::Instant::now() >= deadline {
                            CloseHandle(sei.hProcess);
                            if stage_notified {
                                on_confirm_stage(None);
                            }
                            return Err(format!("{action_label}超时，请确认系统弹窗后再试。"));
                        }
                        continue;
                    }
                    break;
                }
                if stage_notified {
                    on_confirm_stage(None);
                }
                let mut exit_code: u32 = 1;
                let got = GetExitCodeProcess(sei.hProcess, &mut exit_code);
                CloseHandle(sei.hProcess);
                if got != 0 && exit_code != 0 {
                    return Err(format!("{action_label}未完成（退出码 {exit_code}）。"));
                }
            }
        }
        Ok(())
    }

    const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const RUN_VALUE: &str = "10RemoteHub";

    pub fn autostart_enabled() -> bool {
        let subkey = to_wide(RUN_SUBKEY);
        let val = to_wide(RUN_VALUE);
        unsafe {
            let mut hkey: HKEY = ptr::null_mut();
            if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
                return false;
            }
            let mut typ = 0u32;
            let mut sz = 0u32;
            let exists = RegQueryValueExW(
                hkey,
                val.as_ptr(),
                ptr::null(),
                &mut typ,
                ptr::null_mut(),
                &mut sz,
            ) == 0;
            RegCloseKey(hkey);
            exists
        }
    }

    pub fn set_autostart(enabled: bool) -> Result<(), String> {
        let subkey = to_wide(RUN_SUBKEY);
        let val = to_wide(RUN_VALUE);
        unsafe {
            let mut hkey: HKEY = ptr::null_mut();
            let rc = RegCreateKeyW(HKEY_CURRENT_USER, subkey.as_ptr(), &mut hkey);
            if rc != 0 {
                return Err(format!("无法写入开机自启注册表项 (err={rc})"));
            }
            let res = if enabled {
                let exe = std::env::current_exe()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| "10RemoteHub.exe".to_string());
                let cmd = match super::format_win_autostart_command(&exe) {
                    Ok(c) => c,
                    Err(err) => {
                        RegCloseKey(hkey);
                        return Err(err);
                    }
                };
                let w_cmd = to_wide(&cmd);
                RegSetValueExW(
                    hkey,
                    val.as_ptr(),
                    0,
                    REG_SZ,
                    w_cmd.as_ptr().cast(),
                    (w_cmd.len() * 2) as u32,
                )
            } else {
                let del = RegDeleteValueW(hkey, val.as_ptr());
                if del == 2 { 0 } else { del }
            };
            RegCloseKey(hkey);
            if res != 0 {
                return Err(format!("更新开机自启失败 (err={res})"));
            }
            Ok(())
        }
    }

    pub fn migrate_autostart_if_needed() -> Result<bool, String> {
        let subkey = to_wide(RUN_SUBKEY);
        let val = to_wide(RUN_VALUE);
        let existing = unsafe {
            let mut hkey: HKEY = ptr::null_mut();
            if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
                return Ok(false);
            }
            let mut typ = 0u32;
            let mut sz = 0u32;
            let query_rc = RegQueryValueExW(
                hkey,
                val.as_ptr(),
                ptr::null(),
                &mut typ,
                ptr::null_mut(),
                &mut sz,
            );
            if query_rc != 0 || typ != REG_SZ || sz == 0 || sz > 65_536 {
                RegCloseKey(hkey);
                return Ok(false);
            }
            let mut buf = vec![0u16; (sz as usize).div_ceil(2)];
            let read_rc = RegQueryValueExW(
                hkey,
                val.as_ptr(),
                ptr::null(),
                &mut typ,
                buf.as_mut_ptr().cast(),
                &mut sz,
            );
            RegCloseKey(hkey);
            if read_rc != 0 || typ != REG_SZ {
                return Ok(false);
            }
            let u16_len = (sz as usize / 2).min(buf.len());
            from_wide_nul(&buf[..u16_len])
        };

        let Some(updated) = super::migrate_win_autostart_command(&existing) else {
            return Ok(false);
        };
        unsafe {
            let mut hkey: HKEY = ptr::null_mut();
            let rc = RegCreateKeyW(HKEY_CURRENT_USER, subkey.as_ptr(), &mut hkey);
            if rc != 0 {
                return Err(format!("无法更新开机自启注册表项 (err={rc})"));
            }
            let w_cmd = to_wide(&updated);
            let res = RegSetValueExW(
                hkey,
                val.as_ptr(),
                0,
                REG_SZ,
                w_cmd.as_ptr().cast(),
                (w_cmd.len() * 2) as u32,
            );
            RegCloseKey(hkey);
            if res != 0 {
                return Err(format!("迁移开机自启失败 (err={res})"));
            }
        }
        Ok(true)
    }

    const CR_BUFFER_SMALL: u32 = 0x0000_001A;
    const ERROR_FILE_NOT_FOUND_U32: u32 = 2;
    const ERROR_PATH_NOT_FOUND_U32: u32 = 3;

    pub fn list_usb_instances_with_flags_checked(
        filter_upper: &str,
        flags: u32,
    ) -> Result<Vec<String>, u32> {
        let enum_name = to_wide("USB");
        unsafe {
            for _ in 0..4 {
                let mut len = 0u32;
                let cr_sz = CM_Get_Device_ID_List_SizeW(&mut len, enum_name.as_ptr(), flags);
                if cr_sz != CR_SUCCESS {
                    return Err(cr_sz);
                }
                if len == 0 {
                    return Ok(Vec::new());
                }
                if len > 524_288 {
                    return Err(0xFFFF_FFFF);
                }
                let mut buf = vec![0u16; len as usize];
                let cr_list = CM_Get_Device_ID_ListW(enum_name.as_ptr(), buf.as_mut_ptr(), len, flags);
                if cr_list == CR_BUFFER_SMALL {
                    // Device tree grew between Size and List calls; retry cleanly!
                    continue;
                }
                if cr_list != CR_SUCCESS {
                    return Err(cr_list);
                }
                let mut out = Vec::new();
                for slice in buf.split(|&c| c == 0) {
                    if slice.is_empty() {
                        continue;
                    }
                    let inst = String::from_utf16_lossy(slice);
                    if filter_upper.is_empty() || inst.to_ascii_uppercase().contains(filter_upper) {
                        out.push(inst);
                    }
                }
                return Ok(out);
            }
            Err(CR_BUFFER_SMALL)
        }
    }

    fn list_usb_instances_with_flags(filter_upper: &str, flags: u32) -> Vec<String> {
        list_usb_instances_with_flags_checked(filter_upper, flags).unwrap_or_default()
    }

    // Win32 cfgmgr32.h: CM_GETIDLIST_FILTER_ENUMERATOR = 0x00000001, CM_GETIDLIST_FILTER_PRESENT = 0x00000100.
    const CM_GETIDLIST_FILTER_ENUMERATOR: u32 = 0x0000_0001;
    // Win32 cfgmgr32.h: CR_NO_SUCH_DEVNODE = 0x0000000D (13).
    const CR_NO_SUCH_DEVNODE: u32 = 0x0000_000D;

    /// List present USB device instance IDs matching `filter_upper`.
    pub fn list_present_usb_instances(filter_upper: &str) -> Vec<String> {
        list_usb_instances_with_flags(
            filter_upper,
            CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT,
        )
    }

    /// Driver of one present USB device as Windows runs it right now: its service (`WinUSB`,
    /// `BTHUSB`, …; empty when none is bound) and its Device Manager problem code (0 = running).
    /// `None` when the device is not present.
    pub fn usb_device_driver_state(instance_id: &str) -> Option<(String, u32)> {
        let service = read_device_service_name(instance_id).unwrap_or_default();
        unsafe {
            let w = to_wide(instance_id);
            let mut devinst: u32 = 0;
            if CM_Locate_DevNodeW(&mut devinst, w.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) != CR_SUCCESS {
                return None;
            }
            let (mut status, mut problem) = (0u32, 0u32);
            if CM_Get_DevNode_Status(&mut status, &mut problem, devinst, 0) != CR_SUCCESS {
                return Some((service, 0));
            }
            Some((service, problem))
        }
    }

    /// `0416:0602` / `0416:0601` receiver as Windows sees it right now: `(plugged in, taken over)`.
    /// Taken over means `MI_03` (voice), `MI_04` (keyboard), and `MI_01` (Consumer Control media/Home
    /// keys, when exposed by the receiver) all run on WinUSB; receivers taken over by <=1.1.2 (only
    /// `MI_03` + `MI_04`, Issue #27) therefore ask for takeover again so Home stops opening the browser.
    pub fn usb_receiver_0416_state() -> (bool, bool) {
        const DN_STARTED: u32 = 0x0000_0008;
        let is_winusb_started = |id: &str| {
            read_device_service_name(id).is_some_and(|s| s.eq_ignore_ascii_case("WinUSB"))
                && unsafe {
                    let w = to_wide(id);
                    let mut devinst: u32 = 0;
                    let (mut status, mut problem) = (0u32, 0u32);
                    CM_Locate_DevNodeW(&mut devinst, w.as_ptr(), CM_LOCATE_DEVNODE_NORMAL)
                        == CR_SUCCESS
                        && CM_Get_DevNode_Status(&mut status, &mut problem, devinst, 0) == CR_SUCCESS
                        && status & DN_STARTED != 0
                        && problem == 0
                }
        };
        for filter in ["VID_0416&PID_0602", "VID_0416&PID_0601"] {
            let present = list_present_usb_instances(filter);
            if !present.is_empty() {
                return (
                    true,
                    crate::winusb_ops::is_0416_taken_over_with(&present, is_winusb_started),
                );
            }
        }
        (false, false)
    }

    /// Fallible present USB instance enumeration so ConfigMgr errors are never mistaken for empty device lists.
    pub fn list_present_usb_instances_checked(filter_upper: &str) -> Result<Vec<String>, u32> {
        list_usb_instances_with_flags_checked(
            filter_upper,
            CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT,
        )
    }

    /// List ALL USB device instance IDs (present AND unplugged/phantom) fallibly so uninstallation
    /// can clean `10RemoteHubManaged=1` bindings even if the receiver is unplugged at uninstall time.
    fn list_all_usb_instances_checked(filter_upper: &str) -> Result<Vec<String>, u32> {
        list_usb_instances_with_flags_checked(filter_upper, CM_GETIDLIST_FILTER_ENUMERATOR)
    }

    fn parse_guid(guid: &str) -> Option<windows_sys::core::GUID> {
        let clean = guid.trim().trim_start_matches('{').trim_end_matches('}');
        let parts: Vec<&str> = clean.split('-').collect();
        if parts.len() != 5 {
            return None;
        }
        let d1 = u32::from_str_radix(parts[0], 16).ok()?;
        let d2 = u16::from_str_radix(parts[1], 16).ok()?;
        let d3 = u16::from_str_radix(parts[2], 16).ok()?;
        let d4_hi = u16::from_str_radix(parts[3], 16).ok()?.to_be_bytes();
        let d4_lo = u64::from_str_radix(parts[4], 16).ok()?.to_be_bytes();
        Some(windows_sys::core::GUID {
            data1: d1,
            data2: d2,
            data3: d3,
            data4: [
                d4_hi[0], d4_hi[1], d4_lo[2], d4_lo[3], d4_lo[4], d4_lo[5], d4_lo[6], d4_lo[7],
            ],
        })
    }

    /// Distinguish `Ok(true)` (present), `Ok(false)` (confirmed `CR_NO_SUCH_DEVNODE`), and
    /// `Err(cr)` (ConfigMgr query failure — NEVER mistaken for "node removed").
    fn locate_devnode_present_checked(instance_id: &str) -> Result<bool, u32> {
        let w_inst = to_wide(instance_id);
        unsafe {
            let mut devinst: u32 = 0;
            let cr = CM_Locate_DevNodeW(&mut devinst, w_inst.as_ptr(), CM_LOCATE_DEVNODE_NORMAL);
            if cr == CR_SUCCESS {
                Ok(true)
            } else if cr == CR_NO_SUCH_DEVNODE {
                Ok(false)
            } else {
                Err(cr)
            }
        }
    }

    fn is_devnode_present(instance_id: &str) -> bool {
        matches!(locate_devnode_present_checked(instance_id), Ok(true))
    }

    fn read_device_service_name(instance_id: &str) -> Option<String> {
        let subkey = to_wide(&format!("SYSTEM\\CurrentControlSet\\Enum\\{instance_id}"));
        let val_name = to_wide("Service");
        unsafe {
            let mut hkey: HKEY = ptr::null_mut();
            if RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
                return None;
            }
            let mut typ = 0u32;
            let mut bytes = 0u32;
            let rc = RegQueryValueExW(
                hkey,
                val_name.as_ptr(),
                ptr::null(),
                &mut typ,
                ptr::null_mut(),
                &mut bytes,
            );
            if rc != 0 || typ != REG_SZ || bytes == 0 || bytes > 4096 {
                RegCloseKey(hkey);
                return None;
            }
            let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
            let rc2 = RegQueryValueExW(
                hkey,
                val_name.as_ptr(),
                ptr::null(),
                &mut typ,
                buf.as_mut_ptr().cast(),
                &mut bytes,
            );
            RegCloseKey(hkey);
            if rc2 != 0 {
                return None;
            }
            let svc = from_wide_nul(&buf).trim().to_string();
            if svc.is_empty() { None } else { Some(svc) }
        }
    }

    fn read_compatible_ids(instance_id: &str) -> Vec<String> {
        let subkey = to_wide(&format!("SYSTEM\\CurrentControlSet\\Enum\\{instance_id}"));
        let val_name = to_wide("CompatibleIDs");
        unsafe {
            let mut hkey: HKEY = ptr::null_mut();
            if RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
                return Vec::new();
            }
            let mut typ = 0u32;
            let mut bytes = 0u32;
            let rc = RegQueryValueExW(
                hkey,
                val_name.as_ptr(),
                ptr::null(),
                &mut typ,
                ptr::null_mut(),
                &mut bytes,
            );
            if rc != 0 || (typ != REG_MULTI_SZ && typ != REG_SZ) || bytes == 0 || bytes > 16_384 {
                RegCloseKey(hkey);
                return Vec::new();
            }
            let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
            let rc2 = RegQueryValueExW(
                hkey,
                val_name.as_ptr(),
                ptr::null(),
                &mut typ,
                buf.as_mut_ptr().cast(),
                &mut bytes,
            );
            RegCloseKey(hkey);
            if rc2 != 0 {
                return Vec::new();
            }
            buf.split(|&c| c == 0)
                .filter(|s| !s.is_empty())
                .map(String::from_utf16_lossy)
                .collect()
        }
    }

    /// Inspects Windows `Enum\{instance_id}\CompatibleIDs` (`REG_MULTI_SZ`) to verify the USB
    /// device/interface actually exposes USB Bluetooth HCI class (`E0/01/01`) rather than a Wi-Fi
    /// or HID device that merely shares a vendor ID (R5-12).
    pub fn is_usb_bt_hci_instance(instance_id: &str) -> bool {
        super::has_bt_hci_compatible_id(&read_compatible_ids(instance_id))
    }

    /// Inspects Windows `Enum\{instance_id}\CompatibleIDs` to detect USB Audio Class (`Class_01`)
    /// interfaces (such as UAC microphones on `1915:1025&MI_00`) that must NEVER be switched to WinUSB.
    pub fn is_usb_audio_instance(instance_id: &str) -> bool {
        super::has_usb_audio_compatible_id(&read_compatible_ids(instance_id))
    }

    /// Real Windows SetupAPI + cfgmgr32 + Registry implementation of `WinUsbBackend`.
    pub struct LiveWindowsDriverBackend;

    impl LiveWindowsDriverBackend {
        fn dev_params_key(instance_id: &str) -> String {
            format!("SYSTEM\\CurrentControlSet\\Enum\\{instance_id}\\Device Parameters")
        }

        /// WinUSB interface published under this interface's own GUID, or the shared GUID older
        /// alphas wrote.
        fn winusb_interface_active(&self, instance_id: &str) -> bool {
            self.is_guid_interface_active(instance_id, &interface_guid_for(instance_id))
                || self.is_guid_interface_active(instance_id, LEGACY_SHARED_INTERFACE_GUID)
        }

        fn clear_interface_guid(instance_id: &str) {
            let subkey = to_wide(&Self::dev_params_key(instance_id));
            let guid_val = to_wide("DeviceInterfaceGUIDs");
            unsafe {
                let mut hkey: HKEY = ptr::null_mut();
                if RegCreateKeyW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), &mut hkey) == 0 {
                    let _ = RegDeleteValueW(hkey, guid_val.as_ptr());
                    RegCloseKey(hkey);
                }
            }
        }

        /// Install the best-ranked stock driver on a present interface (what Device Manager's
        /// automatic driver update does), keeping the devnode. Removing the devnode instead
        /// drops a composite child until the device is physically replugged.
        fn install_best_stock_driver(instance_id: &str) -> Result<String, WinUsbError> {
            let w_inst = to_wide(instance_id);
            unsafe {
                let set = SetupDiCreateDeviceInfoList(ptr::null(), ptr::null_mut());
                if set == 0 || set == INVALID_HANDLE_VALUE as isize {
                    return Err(WinUsbError::RestoreFailed(format!(
                        "SetupDiCreateDeviceInfoList failed ({})",
                        GetLastError()
                    )));
                }
                let fail = |set, what: &str| {
                    let err = GetLastError();
                    SetupDiDestroyDeviceInfoList(set);
                    Err(WinUsbError::RestoreFailed(format!("{what} failed ({err})")))
                };
                let mut dev_data: SP_DEVINFO_DATA = std::mem::zeroed();
                dev_data.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
                if SetupDiOpenDeviceInfoW(set, w_inst.as_ptr(), ptr::null_mut(), 0, &mut dev_data) == 0
                {
                    return fail(set, "SetupDiOpenDeviceInfoW");
                }
                if SetupDiBuildDriverInfoList(set, &mut dev_data, SPDIT_COMPATDRIVER) == 0 {
                    return fail(set, "SetupDiBuildDriverInfoList(compat)");
                }
                if SetupDiSelectBestCompatDrv(set, &mut dev_data) == 0 {
                    return fail(set, "SetupDiSelectBestCompatDrv");
                }
                let mut drv: SP_DRVINFO_DATA_V2_W = std::mem::zeroed();
                drv.cbSize = std::mem::size_of::<SP_DRVINFO_DATA_V2_W>() as u32;
                if SetupDiGetSelectedDriverW(set, &mut dev_data, &mut drv) == 0 {
                    return fail(set, "SetupDiGetSelectedDriverW");
                }
                let desc = from_wide_nul(&drv.Description);
                if desc.to_ascii_lowercase().contains("winusb") {
                    SetupDiDestroyDeviceInfoList(set);
                    return Err(WinUsbError::RestoreFailed(format!(
                        "best compatible driver is still WinUSB ({desc})"
                    )));
                }
                let mut need_reboot: i32 = 0;
                let ok = DiInstallDevice(ptr::null_mut(), set, &dev_data, &drv, 0, &mut need_reboot);
                if ok == 0 {
                    return fail(set, "DiInstallDevice(stock driver)");
                }
                SetupDiDestroyDeviceInfoList(set);
                Ok(desc)
            }
        }

        /// Wait for the interface to run on a non-WinUSB service again.
        fn verify_stock_driver(&self, instance_id: &str) -> Result<(), WinUsbError> {
            let mut last_service: Option<String> = None;
            for _ in 0..20 {
                std::thread::sleep(std::time::Duration::from_millis(450));
                let present = is_devnode_present(instance_id);
                last_service = read_device_service_name(instance_id);
                if !self.winusb_interface_active(instance_id)
                    && present
                    && last_service
                        .as_deref()
                        .is_some_and(|s| !s.is_empty() && !s.eq_ignore_ascii_case("WinUSB"))
                {
                    return Ok(());
                }
            }
            if self.winusb_interface_active(instance_id) {
                return Err(WinUsbError::RestoreFailed(
                    "设备仍处于 WinUSB 驱动状态，请拔插接收器后再试".to_string(),
                ));
            }
            let svc_desc = last_service.unwrap_or_else(|| "未绑定".to_string());
            Err(WinUsbError::RestoreFailed(format!(
                "已移除 WinUSB，但系统默认驱动尚未重新上线（当前服务：{svc_desc}），请拔插接收器后再点「重新检测」"
            )))
        }

        /// `Ok(None)` when the stock driver could not even be selected (caller falls back);
        /// otherwise the verification result. Once the stock driver is configured, a failed
        /// restart (e.g. an app still holds the WinUSB handle) is fixed by a replug, so the
        /// devnode is left alone.
        fn restore_in_place(&mut self, instance_id: &str) -> Option<Result<(), WinUsbError>> {
            Self::clear_interface_guid(instance_id);
            if let Err(err) = Self::install_best_stock_driver(instance_id) {
                eprintln!("[10RemoteHub] in-place restore of {instance_id} failed: {err}; removing devnode");
                return None;
            }
            // DiInstallDevice only takes effect after the interface restarts.
            let _ = self.restart_devnode(instance_id);
            Some(self.verify_stock_driver(instance_id))
        }
    }

    impl WinUsbBackend for LiveWindowsDriverBackend {
        fn write_interface_guid(&mut self, instance_id: &str, guid: &str) -> Result<(), WinUsbError> {
            let subkey = to_wide(&Self::dev_params_key(instance_id));
            let name = to_wide("DeviceInterfaceGUIDs");
            // REG_MULTI_SZ requires double NUL terminator
            let mut val: Vec<u16> = OsStr::new(guid).encode_wide().collect();
            val.push(0);
            val.push(0);
            unsafe {
                let mut hkey: HKEY = ptr::null_mut();
                let rc = RegCreateKeyW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), &mut hkey);
                if rc != 0 {
                    return Err(WinUsbError::InstallFailed {
                        code: rc,
                        detail: "无法写入 DeviceInterfaceGUIDs（需要管理员权限）".to_string(),
                    });
                }
                let rc2 = RegSetValueExW(
                    hkey,
                    name.as_ptr(),
                    0,
                    REG_MULTI_SZ,
                    val.as_ptr().cast(),
                    (val.len() * 2) as u32,
                );
                RegCloseKey(hkey);
                if rc2 != 0 {
                    return Err(WinUsbError::InstallFailed {
                        code: rc2,
                        detail: "写入 DeviceInterfaceGUIDs 失败".to_string(),
                    });
                }
            }
            Ok(())
        }

        fn mark_managed(&mut self, instance_id: &str, managed: bool) -> Result<(), WinUsbError> {
            let subkey = to_wide(&Self::dev_params_key(instance_id));
            let name = to_wide(MANAGED_REGISTRY_TAG);
            unsafe {
                let mut hkey: HKEY = ptr::null_mut();
                let rc = RegCreateKeyW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), &mut hkey);
                if rc != 0 {
                    return Err(WinUsbError::InstallFailed {
                        code: rc,
                        detail: "无法标记 10RemoteHubManaged".to_string(),
                    });
                }
                let res = if managed {
                    let one: u32 = 1;
                    RegSetValueExW(
                        hkey,
                        name.as_ptr(),
                        0,
                        REG_DWORD,
                        (&one as *const u32).cast(),
                        4,
                    )
                } else {
                    let d = RegDeleteValueW(hkey, name.as_ptr());
                    if d == 2 { 0 } else { d }
                };
                RegCloseKey(hkey);
                if res != 0 {
                    return Err(WinUsbError::InstallFailed {
                        code: res,
                        detail: "更新 10RemoteHubManaged 标记失败".to_string(),
                    });
                }
            }
            Ok(())
        }

        fn install_inbox_winusb(&mut self, instance_id: &str) -> Result<bool, WinUsbError> {
            // Exact proven 0.3.2 SetupAPI official winusb.inf selection flow:
            // 1. Create DeviceInfoList -> configure DI_ENUMSINGLEINF + DI_FLAGSEX_ALLOWEXCLUDEDDRVS + winusb.inf
            // 2. Build SPDIT_CLASSDRIVER list on the set
            // 3. Open target devnode with DIOD_INHERIT_CLASSDRVS
            // 4. Enumerate drivers and select `usb\ms_comp_winusb` (or `WINUSB`)
            // 5. DiInstallDevice with the explicitly selected SP_DRVINFO_DATA_V2_W
            let w_inst = to_wide(instance_id);
            let win_dir = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
            let inf_path = format!("{win_dir}\\INF\\winusb.inf");
            let w_inf = to_wide(&inf_path);
            unsafe {
                let set = SetupDiCreateDeviceInfoList(ptr::null(), ptr::null_mut());
                if set == 0 || set == INVALID_HANDLE_VALUE as isize {
                    return Err(WinUsbError::InstallFailed {
                        code: GetLastError(),
                        detail: "SetupDiCreateDeviceInfoList failed".to_string(),
                    });
                }

                let mut params: SP_DEVINSTALL_PARAMS_W = std::mem::zeroed();
                params.cbSize = std::mem::size_of::<SP_DEVINSTALL_PARAMS_W>() as u32;
                let _ = SetupDiGetDeviceInstallParamsW(set, ptr::null(), &mut params);
                params.Flags |= DI_ENUMSINGLEINF;
                params.FlagsEx |= DI_FLAGSEX_ALLOWEXCLUDEDDRVS;
                let copy_len = w_inf.len().min(params.DriverPath.len());
                params.DriverPath[..copy_len].copy_from_slice(&w_inf[..copy_len]);
                if SetupDiSetDeviceInstallParamsW(set, ptr::null(), &params) == 0 {
                    let err = GetLastError();
                    SetupDiDestroyDeviceInfoList(set);
                    return Err(WinUsbError::InstallFailed {
                        code: err,
                        detail: "SetupDiSetDeviceInstallParamsW(winusb.inf) failed".to_string(),
                    });
                }

                if SetupDiBuildDriverInfoList(set, ptr::null_mut(), SPDIT_CLASSDRIVER) == 0 {
                    let err = GetLastError();
                    SetupDiDestroyDeviceInfoList(set);
                    return Err(WinUsbError::InstallFailed {
                        code: err,
                        detail: "SetupDiBuildDriverInfoList(winusb.inf) failed".to_string(),
                    });
                }

                let mut dev_data: SP_DEVINFO_DATA = std::mem::zeroed();
                dev_data.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
                let opened = SetupDiOpenDeviceInfoW(
                    set,
                    w_inst.as_ptr(),
                    ptr::null_mut(),
                    DIOD_INHERIT_CLASSDRVS,
                    &mut dev_data,
                );
                if opened == 0 {
                    let err = GetLastError();
                    SetupDiDestroyDeviceInfoList(set);
                    return Err(WinUsbError::DeviceNotFound(format!("{instance_id} (err={err})")));
                }

                // Pick `usb\ms_comp_winusb` or any entry whose description mentions WinUsb
                let mut chosen: Option<SP_DRVINFO_DATA_V2_W> = None;
                let mut fallback: Option<SP_DRVINFO_DATA_V2_W> = None;
                let mut idx = 0u32;
                loop {
                    let mut drv: SP_DRVINFO_DATA_V2_W = std::mem::zeroed();
                    drv.cbSize = std::mem::size_of::<SP_DRVINFO_DATA_V2_W>() as u32;
                    if SetupDiEnumDriverInfoW(set, &dev_data, SPDIT_CLASSDRIVER, idx, &mut drv) == 0
                    {
                        break;
                    }
                    let desc = from_wide_nul(&drv.Description).to_ascii_lowercase();
                    let mut detail_buf = vec![0u8; 2048];
                    let detail_ptr = detail_buf.as_mut_ptr() as *mut SP_DRVINFO_DETAIL_DATA_W;
                    (*detail_ptr).cbSize = std::mem::size_of::<SP_DRVINFO_DETAIL_DATA_W>() as u32;
                    let mut req_size = 0u32;
                    let _ = SetupDiGetDriverInfoDetailW(
                        set,
                        &dev_data,
                        &drv,
                        detail_ptr,
                        detail_buf.len() as u32,
                        &mut req_size,
                    );
                    let hw_off = std::mem::offset_of!(SP_DRVINFO_DETAIL_DATA_W, HardwareID);
                    let hw_u16_len = (detail_buf.len().saturating_sub(hw_off)) / 2;
                    let hw_slice = std::slice::from_raw_parts(
                        detail_buf.as_ptr().add(hw_off) as *const u16,
                        hw_u16_len,
                    );
                    let hwid = from_wide_nul(hw_slice).to_ascii_lowercase();
                    if hwid.contains("ms_comp_winusb") {
                        chosen = Some(drv);
                        break;
                    }
                    if fallback.is_none() && (desc.contains("winusb") || hwid.contains("winusb")) {
                        fallback = Some(drv);
                    }
                    idx += 1;
                }

                let Some(mut selected) = chosen.or(fallback) else {
                    SetupDiDestroyDeviceInfoList(set);
                    return Err(WinUsbError::InstallFailed {
                        code: 2,
                        detail: format!("未在 {inf_path} 中找到官方 WinUSB 驱动项"),
                    });
                };

                if SetupDiSetSelectedDriverW(set, &mut dev_data, &mut selected) == 0 {
                    let err = GetLastError();
                    SetupDiDestroyDeviceInfoList(set);
                    return Err(WinUsbError::InstallFailed {
                        code: err,
                        detail: "SetupDiSetSelectedDriverW(winusb) failed".to_string(),
                    });
                }

                let mut need_reboot: i32 = 0;
                let ok = DiInstallDevice(
                    ptr::null_mut(),
                    set,
                    &dev_data,
                    &selected,
                    0,
                    &mut need_reboot,
                );
                let err = GetLastError();
                SetupDiDestroyDeviceInfoList(set);
                if ok == 0 {
                    return Err(WinUsbError::InstallFailed {
                        code: err,
                        detail: format!("DiInstallDevice(winusb.inf) failed for {instance_id}"),
                    });
                }
                Ok(need_reboot != 0)
            }
        }

        fn is_guid_interface_active(&self, instance_id: &str, guid: &str) -> bool {
            let Some(g) = parse_guid(guid) else {
                return false;
            };
            let w_inst = to_wide(instance_id);
            let mut len: u32 = 0;
            let cr = unsafe {
                CM_Get_Device_Interface_List_SizeW(
                    &mut len,
                    &g,
                    w_inst.as_ptr(),
                    CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
                )
            };
            cr == CR_SUCCESS && len > 2
        }

        fn restart_devnode(&mut self, instance_id: &str) -> Result<(), WinUsbError> {
            let w_inst = to_wide(instance_id);
            unsafe {
                let mut devinst: u32 = 0;
                if CM_Locate_DevNodeW(&mut devinst, w_inst.as_ptr(), CM_LOCATE_DEVNODE_NORMAL)
                    != CR_SUCCESS
                {
                    return Err(WinUsbError::DeviceNotFound(instance_id.to_string()));
                }
                let _ = CM_Disable_DevNode(devinst, 0);
                std::thread::sleep(std::time::Duration::from_millis(250));
                let _ = CM_Enable_DevNode(devinst, 0);
                std::thread::sleep(std::time::Duration::from_millis(350));
            }
            Ok(())
        }

        fn parent_instance_id(&self, instance_id: &str) -> Option<String> {
            let w_inst = to_wide(instance_id);
            unsafe {
                let mut devinst: u32 = 0;
                if CM_Locate_DevNodeW(&mut devinst, w_inst.as_ptr(), CM_LOCATE_DEVNODE_NORMAL)
                    != CR_SUCCESS
                {
                    return None;
                }
                let mut parent: u32 = 0;
                if CM_Get_Parent(&mut parent, devinst, 0) != CR_SUCCESS {
                    return None;
                }
                let mut buf = vec![0u16; 260];
                if CM_Get_Device_IDW(parent, buf.as_mut_ptr(), buf.len() as u32, 0) != CR_SUCCESS {
                    return None;
                }
                Some(from_wide_nul(&buf))
            }
        }

        fn verify_usb_open(&self, instance_id: &str) -> bool {
            // Actually open the live WinUSB device interface path via CreateFileW so `verified_open`
            // proves real handle openability, not just registry/GUID presence.
            let Some(g) = parse_guid(&interface_guid_for(instance_id)) else {
                return false;
            };
            let w_inst = to_wide(instance_id);
            unsafe {
                let mut len: u32 = 0;
                if CM_Get_Device_Interface_List_SizeW(
                    &mut len,
                    &g,
                    w_inst.as_ptr(),
                    CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
                ) != CR_SUCCESS
                    || len <= 2
                    || len > 65_536
                {
                    return false;
                }
                let mut buf = vec![0u16; len as usize];
                if CM_Get_Device_Interface_ListW(
                    &g,
                    w_inst.as_ptr(),
                    buf.as_mut_ptr(),
                    len,
                    CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
                ) != CR_SUCCESS
                {
                    return false;
                }
                for slice in buf.split(|&c| c == 0) {
                    if slice.is_empty() {
                        continue;
                    }
                    let mut path_z = Vec::with_capacity(slice.len() + 1);
                    path_z.extend_from_slice(slice);
                    path_z.push(0);
                    let handle = CreateFileW(
                        path_z.as_ptr(),
                        GENERIC_READ | GENERIC_WRITE,
                        FILE_SHARE_READ | FILE_SHARE_WRITE,
                        ptr::null(),
                        OPEN_EXISTING,
                        FILE_FLAG_OVERLAPPED,
                        ptr::null_mut(),
                    );
                    if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
                        CloseHandle(handle);
                        return true;
                    }
                }
            }
            false
        }

        fn list_managed_instances_checked(&self) -> Result<Vec<String>, WinUsbError> {
            let mut managed = Vec::new();
            let tag = to_wide(MANAGED_REGISTRY_TAG);
            // Enumerate ALL USB instances (including unplugged/phantom devnodes) fallibly so
            // ConfigMgr/registry failures are NEVER mistaken for "zero managed devices"!
            let all_insts =
                list_usb_instances_with_flags_checked("", CM_GETIDLIST_FILTER_ENUMERATOR).map_err(
                    |cr| {
                        WinUsbError::RestoreFailed(format!(
                            "查询 Windows USB 设备清单失败 (ConfigMgr 0x{cr:08X})"
                        ))
                    },
                )?;
            for inst in all_insts {
                let subkey = to_wide(&Self::dev_params_key(&inst));
                unsafe {
                    let mut hkey: HKEY = ptr::null_mut();
                    let open_rc =
                        RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut hkey);
                    if open_rc == ERROR_FILE_NOT_FOUND_U32 || open_rc == ERROR_PATH_NOT_FOUND_U32 {
                        continue;
                    }
                    if open_rc != 0 {
                        return Err(WinUsbError::RestoreFailed(format!(
                            "读取设备管理标记失败 ({inst}, RegOpenKeyExW={open_rc})"
                        )));
                    }
                    let mut typ = 0u32;
                    let mut val: u32 = 0;
                    let mut sz = 4u32;
                    let q_rc = RegQueryValueExW(
                        hkey,
                        tag.as_ptr(),
                        ptr::null(),
                        &mut typ,
                        (&mut val as *mut u32).cast(),
                        &mut sz,
                    );
                    RegCloseKey(hkey);
                    if q_rc == 0 && val == 1 {
                        managed.push(inst);
                    } else if q_rc != 0
                        && q_rc != ERROR_FILE_NOT_FOUND_U32
                        && q_rc != ERROR_PATH_NOT_FOUND_U32
                    {
                        return Err(WinUsbError::RestoreFailed(format!(
                            "查询设备管理标记失败 ({inst}, RegQueryValueExW={q_rc})"
                        )));
                    }
                }
            }
            Ok(managed)
        }

        fn list_managed_instances(&self) -> Vec<String> {
            self.list_managed_instances_checked().unwrap_or_default()
        }

        fn restore_inbox_driver(&mut self, instance_id: &str) -> Result<(), WinUsbError> {
            let was_present_res = locate_devnode_present_checked(instance_id);
            if matches!(was_present_res, Ok(true)) {
                if let Some(result) = self.restore_in_place(instance_id) {
                    return result;
                }
            }
            let out = Command::new("pnputil.exe")
                .args(["/remove-device", instance_id])
                .output()
                .map_err(|e| WinUsbError::RestoreFailed(e.to_string()))?;
            // Clean stale WinUSB DeviceInterfaceGUIDs from Device Parameters if key still exists
            Self::clear_interface_guid(instance_id);
            if matches!(was_present_res, Ok(false)) {
                // Offline/unplugged managed device: removing phantom devnode + GUID ensures next plug-in
                // enumerates cleanly with the stock Windows inbox driver.
                // NEVER treat ConfigMgr query failures as "removed" — only clear ownership when BOTH
                // pnputil explicitly reports not-found AND ConfigMgr affirmatively proves absence!
                if !out.status.success() {
                    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    let combined = format!("{stdout} {stderr}").to_ascii_lowercase();
                    let explicitly_not_found = combined.contains("not found")
                        || combined.contains("no matching")
                        || combined.contains("0x80070490")
                        || combined.contains("找不到")
                        || combined.contains("不存在")
                        || combined.contains("cannot find");
                    let known_list = list_all_usb_instances_checked("").map_err(|cr| {
                        WinUsbError::RestoreFailed(format!(
                            "ConfigMgr 枚举设备列表失败 (cr=0x{cr:08X})，保留受管标记以防误清除"
                        ))
                    })?;
                    let still_known = known_list
                        .iter()
                        .any(|i| i.eq_ignore_ascii_case(instance_id));
                    let present_now = locate_devnode_present_checked(instance_id).map_err(|cr| {
                        WinUsbError::RestoreFailed(format!(
                            "ConfigMgr 查询设备节点状态失败 (cr=0x{cr:08X})，保留受管标记以防误清除"
                        ))
                    })?;
                    if !explicitly_not_found || still_known || present_now {
                        let detail = if !stderr.is_empty() {
                            stderr
                        } else if !stdout.is_empty() {
                            stdout
                        } else {
                            format!("pnputil 退出码 {:?}", out.status.code())
                        };
                        return Err(WinUsbError::RestoreFailed(detail));
                    }
                }
                return Ok(());
            }
            if let Err(cr) = was_present_res {
                if !out.status.success() {
                    return Err(WinUsbError::RestoreFailed(format!(
                        "ConfigMgr 定位节点失败 (cr=0x{cr:08X}) 且 pnputil 返回 {:?}",
                        out.status.code()
                    )));
                }
            }
            if !out.status.success() {
                return Err(WinUsbError::RestoreFailed(
                    String::from_utf8_lossy(&out.stderr).trim().to_string(),
                ));
            }
            // Fallback only: a removed composite child comes back on the next physical replug.
            let _ = Command::new("pnputil.exe").arg("/scan-devices").output();
            self.verify_stock_driver(instance_id)
        }
    }
}

/// Pure cross-platform check for USB Bluetooth HCI class (`E0/01/01`) inside Windows CompatibleIDs.
pub fn has_bt_hci_compatible_id(ids: &[String]) -> bool {
    ids.iter().any(|raw| {
        let up = raw.to_ascii_uppercase();
        up.contains("CLASS_E0&SUBCLASS_01&PROT_01")
    })
}

/// Pure cross-platform check for USB Audio Class (`Class_01`) inside Windows CompatibleIDs.
/// Matches `USB\Class_01`, `USB\Class_01&...`, and `USB\COMPAT_VID_xxxx&Class_01...` without
/// false-matching `SubClass_01`.
pub fn has_usb_audio_compatible_id(ids: &[String]) -> bool {
    ids.iter().any(|raw| {
        let up = raw.to_ascii_uppercase();
        up.contains("\\CLASS_01&")
            || up.contains("&CLASS_01&")
            || up.ends_with("\\CLASS_01")
            || up.ends_with("&CLASS_01")
    })
}

#[cfg(target_os = "windows")]
pub use native::{
    LiveWindowsDriverBackend, is_usb_audio_instance, is_usb_bt_hci_instance,
    list_present_usb_instances, list_present_usb_instances_checked, run_elevated_helper,
    usb_device_driver_state, usb_receiver_0416_state,
};

type SuppressionSink = Arc<dyn Fn(&[String]) + Send + Sync>;
type TakeoverConfirmSink = Arc<dyn Fn(bool, u64) + Send + Sync>;

pub struct WinPlatformBackend {
    audio: WinAudioBridge,
    suppression_sink: Mutex<Option<SuppressionSink>>,
    confirm_sink: Mutex<Option<TakeoverConfirmSink>>,
    pending_confirm_file: Mutex<Option<std::path::PathBuf>>,
    chat_focus: crate::win_chat_focus::WinChatFocus,
}

impl Default for WinPlatformBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl WinPlatformBackend {
    /// Keep the virtual mic's restore record in the app's config directory and undo what an
    /// unfinished take left behind (default microphone, other apps held muted).
    pub fn set_state_dir(&self, config_dir: &std::path::Path) {
        self.audio.set_state_dir(config_dir);
    }

    pub fn new() -> Self {
        Self {
            audio: WinAudioBridge::new(),
            suppression_sink: Mutex::new(None),
            confirm_sink: Mutex::new(None),
            pending_confirm_file: Mutex::new(None),
            chat_focus: crate::win_chat_focus::WinChatFocus::new(),
        }
    }

    pub fn attach_suppression_sink<F>(&self, sink: F)
    where
        F: Fn(&[String]) + Send + Sync + 'static,
    {
        *self.suppression_sink.lock().unwrap() = Some(Arc::new(sink));
    }

    pub fn attach_takeover_confirm_sink<F>(&self, sink: F)
    where
        F: Fn(bool, u64) + Send + Sync + 'static,
    {
        *self.confirm_sink.lock().unwrap() = Some(Arc::new(sink));
    }
}

impl PlatformBackend for WinPlatformBackend {
    fn platform_name(&self) -> &'static str {
        "win32"
    }

    fn send_keys(&self, keys: &[String], down: bool) -> Result<(), String> {
        win_send_keys(keys, down)
    }

    fn tap_keys(&self, keys: &[String]) -> Result<(), String> {
        win_tap_keys(keys)
    }

    fn send_media(&self, op: &str) -> Result<(), String> {
        win_send_media(op)
    }

    fn scroll(&self, up: bool) -> Result<(), String> {
        win_scroll(up)
    }

    fn mouse_button(&self, button: MouseAction, down: bool) -> Result<(), String> {
        win_mouse_button(button, down)
    }

    fn mouse_double_click(&self) -> Result<(), String> {
        win_mouse_double_click()
    }

    fn move_mouse_delta(&self, dx: i32, dy: i32) -> Result<(), String> {
        win_move_mouse_delta(dx, dy)
    }

    fn type_text(&self, text: &str, enter: bool) -> Result<(), String> {
        win_type_text(text, enter)
    }

    fn run_common(&self, target: &str) -> Result<(), String> {
        if matches!(
            target,
            "volume_up" | "volume_down" | "mute" | "play_pause" | "previous_track" | "next_track"
        ) {
            return self.send_media(target);
        }
        if target == "scroll_up" {
            return self.scroll(true);
        }
        if target == "scroll_down" {
            return self.scroll(false);
        }
        if target == "system_settings" {
            #[cfg(target_os = "windows")]
            return native::shell_open("ms-settings:");
            #[cfg(not(target_os = "windows"))]
            return Err("仅支持 Windows".to_string());
        }
        if target == "lock_screen" {
            #[cfg(target_os = "windows")]
            return native::lock_workstation();
            #[cfg(not(target_os = "windows"))]
            return Err("仅支持 Windows".to_string());
        }
        let chord: &[&str] = match target {
            "copy" => &["ctrl", "c"],
            "paste" => &["ctrl", "v"],
            "cut" => &["ctrl", "x"],
            "undo" => &["ctrl", "z"],
            "select_all" => &["ctrl", "a"],
            "find" => &["ctrl", "f"],
            "save" => &["ctrl", "s"],
            "switch_app" => &["alt", "tab"],
            "previous_app" => &["alt", "shift", "tab"],
            "next_tab" => &["ctrl", "tab"],
            "previous_tab" => &["ctrl", "shift", "tab"],
            "dock" => &["cmd", "t"],
            "system_search" => &["cmd", "s"],
            "show_desktop" => &["cmd", "d"],
            "screenshot" => &["cmd", "shift", "s"],
            "page_up" => &["pageup"],
            "page_down" => &["pagedown"],
            "lock_screen" => &["cmd", "l"],
            "fullscreen" => &["f11"],
            "hide_current_app" => &["cmd", "down"],
            "overview" => &["cmd", "tab"],
            "file_explorer" => &["cmd", "e"],
            "clipboard_history" => &["cmd", "v"],
            "win_input_switch" => &["cmd", "space"],
            "win_desktop_left" => &["ctrl", "cmd", "left"],
            "win_desktop_right" => &["ctrl", "cmd", "right"],
            "snap_left" => &["cmd", "left"],
            "snap_right" => &["cmd", "right"],
            "maximize_window" => &["cmd", "up"],
            "task_manager" => &["ctrl", "shift", "esc"],
            _ => return Err(format!("当前系统不支持操作：{target}")),
        };
        let keys: Vec<String> = chord.iter().map(|s| (*s).to_string()).collect();
        self.tap_keys(&keys)
    }

    fn toggle_app(&self, path: &str) -> Result<(), String> {
        #[cfg(target_os = "windows")]
        return native::toggle_app(path);
        #[cfg(not(target_os = "windows"))]
        {
            let _ = path;
            Err("仅支持 Windows".to_string())
        }
    }

    fn open_file(&self, path: &str, application: Option<&str>) -> Result<(), String> {
        if !std::path::Path::new(path).exists() {
            return Err(format!("找不到：{path}。文件可能已移动，或磁盘尚未连接。"));
        }
        if let Some(app) = application {
            // v0.3.1 `launch_command`: a shortcut picked as the program runs what it points at.
            #[cfg(target_os = "windows")]
            let app = if app.to_ascii_lowercase().ends_with(".lnk") {
                native::resolve_shortcut(app)
                    .filter(|p| std::path::Path::new(p).exists())
                    .ok_or_else(|| {
                        "指定打开方式请选择可执行文件 (.exe)，或指向有效程序的快捷方式".to_string()
                    })?
            } else {
                app.to_string()
            };
            Command::new(app)
                .arg(path)
                .spawn()
                .map_err(|e| format!("无法打开文件：{e}"))?;
            return Ok(());
        }
        #[cfg(target_os = "windows")]
        return native::shell_open(path);
        #[cfg(not(target_os = "windows"))]
        {
            let _ = path;
            Err("仅支持 Windows".to_string())
        }
    }

    fn window_op(&self, op: WindowOp) -> Result<(), String> {
        match op {
            WindowOp::Minimize => {
                #[cfg(target_os = "windows")]
                return native::minimize_foreground();
                #[cfg(not(target_os = "windows"))]
                Err("仅支持 Windows".to_string())
            }
            WindowOp::Close => {
                #[cfg(target_os = "windows")]
                return native::close_foreground_window();
                #[cfg(not(target_os = "windows"))]
                Err("仅支持 Windows".to_string())
            }
            WindowOp::QuitApp => {
                #[cfg(target_os = "windows")]
                return native::quit_foreground_app();
                #[cfg(not(target_os = "windows"))]
                Err("仅支持 Windows".to_string())
            }
        }
    }

    fn run_mac_shortcut(&self, _name: &str) -> Result<(), String> {
        Err("运行快捷指令仅支持 macOS".to_string())
    }

    fn list_mac_shortcuts(&self) -> Vec<String> {
        Vec::new()
    }

    fn run_ui_element(
        &self,
        application: &str,
        op: UiElementOp,
        spec: &UiElementSpec,
    ) -> Result<(), String> {
        win_run_ui_element(application, op, spec)
    }

    fn pick_ui_element(&self) -> Result<PickedUiElement, String> {
        win_pick_ui_element()
    }

    fn probe_ui_element(
        &self,
        target_app: Option<&str>,
        op: UiElementOp,
    ) -> Result<Option<PickedUiElement>, String> {
        win_probe_ui_element(target_app, op)
    }

    fn list_running_apps(&self) -> Vec<RunningAppInfo> {
        win_list_running_apps()
    }

    fn list_launchable_apps(&self) -> Vec<LaunchableAppInfo> {
        #[cfg(target_os = "windows")]
        return native::list_launchable_apps();
        #[cfg(not(target_os = "windows"))]
        Vec::new()
    }

    fn list_app_menus(&self, application: &str) -> Result<Vec<AppMenuEntry>, String> {
        win_list_app_menus(application)
    }

    fn pick_path_dialog(&self, kind: &str) -> Result<Option<String>, String> {
        win_pick_path_dialog(kind)
    }

    fn save_json_file_dialog(
        &self,
        title: &str,
        default_dir: Option<&std::path::Path>,
        default_name: &str,
    ) -> Result<Option<std::path::PathBuf>, String> {
        crate::file_dialog::win_save_json_file_dialog(title, default_dir, default_name)
    }

    fn open_json_file_dialog(
        &self,
        title: &str,
        default_dir: Option<&std::path::Path>,
    ) -> Result<Option<std::path::PathBuf>, String> {
        crate::file_dialog::win_open_json_file_dialog(title, default_dir)
    }

    fn run_app_menu(&self, application: &str, path: &[String]) -> Result<(), String> {
        win_run_app_menu(application, path)
    }

    fn foreground_app_id(&self) -> Option<String> {
        #[cfg(target_os = "windows")]
        return native::foreground_exe_id();
        #[cfg(not(target_os = "windows"))]
        None
    }

    fn is_app_switcher_open(&self) -> Option<bool> {
        #[cfg(target_os = "windows")]
        return Some(native::is_win_switcher_open());
        #[cfg(not(target_os = "windows"))]
        None
    }

    fn focus_chat_input(&self) -> Result<bool, String> {
        win_focus_chat_input()
    }

    fn chat_focus_on_switch(&self, app: &str, spec: Option<&UiElementSpec>) {
        self.chat_focus.on_switch(app, spec);
    }

    fn chat_focus_for_voice(&self, app: Option<&str>, spec: Option<&UiElementSpec>) {
        self.chat_focus.for_voice(app, spec);
    }

    fn scroll_chat_history(
        &self,
        app: &str,
        history: Option<&UiElementSpec>,
        composer: Option<&UiElementSpec>,
        up: bool,
    ) -> Result<bool, String> {
        #[cfg(target_os = "windows")]
        {
            self.chat_focus.scroll(app, history, composer, up);
            Ok(true)
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (app, history, composer, up);
            Ok(false)
        }
    }

    fn probe_history_area(&self, target_app: Option<&str>) -> Result<Option<PickedUiElement>, String> {
        #[cfg(target_os = "windows")]
        return crate::win_uia::native::chat::probe_history_area(target_app);
        #[cfg(not(target_os = "windows"))]
        {
            let _ = target_app;
            Err("仅支持 Windows".to_string())
        }
    }

    fn probe_composer(&self, target_app: Option<&str>) -> Result<Option<PickedUiElement>, String> {
        #[cfg(target_os = "windows")]
        return crate::win_uia::native::chat::probe_composer(target_app);
        #[cfg(not(target_os = "windows"))]
        {
            let _ = target_app;
            Err("仅支持 Windows".to_string())
        }
    }

    fn chat_focus_forget(&self, app: &str) {
        self.chat_focus.forget(app);
    }

    fn chat_focus_statuses(&self) -> Vec<remotehub_runtime::ChatFocusStatusEntry> {
        self.chat_focus.statuses()
    }

    fn audio_start(&self, gain_db: f32, switch_default_input: bool) -> Result<(), String> {
        self.audio.start(gain_db, switch_default_input)
    }

    fn audio_start_with_device(
        &self,
        gain_db: f32,
        switch_default_input: bool,
        output_device: Option<&str>,
    ) -> Result<(), String> {
        self.audio
            .start_with_device(gain_db, switch_default_input, output_device)
    }

    fn audio_start_usb_mic(
        &self,
        vendor: u16,
        product: u16,
        switch_default_input: bool,
    ) -> Result<(), String> {
        self.audio
            .start_usb_mic(vendor, product, switch_default_input)
    }

    fn has_usb_audio_mic(&self, vendor: u16, product: u16) -> bool {
        self.audio.has_usb_audio_mic(vendor, product)
    }

    fn audio_feed_pcm16k(&self, pcm_le16: &[u8]) -> Result<(), String> {
        self.audio.feed_pcm16k(pcm_le16)
    }

    fn audio_feed_pcm16k_tracked(&self, pcm_le16: &[u8]) -> Result<bool, String> {
        self.audio.feed_pcm16k_tracked(pcm_le16)
    }

    fn audio_stop(&self) {
        self.audio.stop();
    }

    fn set_voice_take_recording(&self, dir: Option<std::path::PathBuf>) -> bool {
        self.audio.set_take_recording(dir);
        true
    }

    fn check_virtual_mic(&self, output_device: Option<&str>) -> Result<remotehub_runtime::VirtualMicCheck, String> {
        self.audio.check_loopback(output_device).map(|r| remotehub_runtime::VirtualMicCheck {
            detected: r.detected,
            latency_ms: r.latency_ms,
            tone_over_baseline_db: r.tone_over_baseline_db,
        })
    }

    fn audio_recognizer_listening(&self) -> Option<bool> {
        self.audio.recognizer_listening()
    }

    fn audio_stop_checked(&self) -> Result<(), String> {
        self.audio.stop_checked()
    }

    fn list_audio_output_devices(&self) -> Vec<remotehub_runtime::AudioOutputDeviceInfo> {
        self.audio.list_output_devices()
    }

    fn is_virtual_mic_ready(&self) -> bool {
        self.audio.is_virtual_mic_ready()
    }

    fn is_audio_device_ready(&self, output_device: Option<&str>) -> Result<(), String> {
        self.audio.is_device_ready(output_device)
    }

    fn install_virtual_mic(&self) -> Result<String, String> {
        let exe = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("10RemoteHubDriverService.exe")))
            .unwrap_or_else(|| std::path::PathBuf::from("10RemoteHubDriverService.exe"));
        #[cfg(target_os = "windows")]
        {
            let out_file = std::env::temp_dir().join(format!(
                "remotehub-vbcable-{}-{}.json",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0)
            ));
            let args = format!("--install-vbcable --out \"{}\"", out_file.display());
            let run_res = native::run_elevated_helper(&exe, &args, 120_000, "安装虚拟麦克风");
            let parsed = std::fs::read_to_string(&out_file)
                .ok()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());
            let _ = std::fs::remove_file(&out_file);

            if let Err(err) = run_res {
                if let Some(msg) = parsed
                    .as_ref()
                    .and_then(|v| v.get("message").and_then(|m| m.as_str()))
                {
                    return Err(msg.to_string());
                }
                return Err(err);
            }
            let Some(v) = parsed else {
                return Err(
                    "虚拟麦克风安装助手未返回有效结果回执，请点击「重新检测」确认状态或重试。"
                        .to_string(),
                );
            };
            let ok = v.get("ok").and_then(|b| b.as_bool()).unwrap_or(false);
            let msg = v
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("")
                .to_string();
            if !ok {
                return Err(if msg.is_empty() {
                    "虚拟麦克风安装未完成，请重试或访问 www.vb-cable.com 手动安装。".to_string()
                } else {
                    msg
                });
            }
            Ok(if msg.is_empty() {
                "虚拟麦克风（VB-CABLE）已安装就绪，并已保留原有系统默认扬声器与麦克风。".to_string()
            } else {
                msg
            })
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = exe;
            Err("仅支持 Windows".to_string())
        }
    }

    fn autostart_enabled(&self) -> bool {
        #[cfg(target_os = "windows")]
        return native::autostart_enabled();
        #[cfg(not(target_os = "windows"))]
        false
    }

    fn set_autostart(&self, enabled: bool) -> Result<(), String> {
        #[cfg(target_os = "windows")]
        return native::set_autostart(enabled);
        #[cfg(not(target_os = "windows"))]
        {
            let _ = enabled;
            Err("仅支持 Windows".to_string())
        }
    }

    fn migrate_autostart_if_needed(&self) -> Result<bool, String> {
        #[cfg(target_os = "windows")]
        return native::migrate_autostart_if_needed();
        #[cfg(not(target_os = "windows"))]
        Ok(false)
    }

    fn permissions_status(&self) -> PermissionsSnapshot {
        let helper_path = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("10RemoteHubDriverService.exe")))
            .unwrap_or_else(|| std::path::PathBuf::from("10RemoteHubDriverService.exe"));
        PermissionsSnapshot {
            accessibility_granted: true,
            input_monitoring_granted: true,
            virtual_mic_installed: self.is_virtual_mic_ready(),
            driver_service_installed: helper_path.exists(),
            platform: "win32".to_string(),
        }
    }

    fn open_permission_settings(&self, kind: &str) -> Result<(), String> {
        if kind == "vbcable" {
            #[cfg(target_os = "windows")]
            return native::shell_open("https://vb-audio.com/Cable/");
            #[cfg(not(target_os = "windows"))]
            return Ok(());
        }
        if kind == "bluetooth" {
            #[cfg(target_os = "windows")]
            return native::shell_open("ms-settings:bluetooth");
            #[cfg(not(target_os = "windows"))]
            return Ok(());
        }
        self.run_common("system_settings")
    }

    fn list_unlisted_devices(&self) -> Vec<remotehub_runtime::UnlistedDevice> {
        crate::win_hid_live::list_rejected_bluetooth_remotes()
    }

    fn list_detected_devices(&self) -> Vec<DetectedDevice> {
        let mut by_key: BTreeMap<(String, u16, u16), DetectedDevice> = BTreeMap::new();
        for dev in enumerate_win_hid_devices() {
            by_key.insert((dev.transport.clone(), dev.vendor, dev.product), dev);
        }
        for dev in scan_usb_devices_readonly() {
            by_key
                .entry((dev.transport.clone(), dev.vendor, dev.product))
                .or_insert(dev);
        }
        #[cfg(target_os = "windows")]
        {
            let backend = native::LiveWindowsDriverBackend;
            let mut out = Vec::new();
            for mut dev in by_key.into_values() {
                if dev.transport != "USB" {
                    out.push(dev);
                    continue;
                }
                let filter = format!("VID_{:04X}&PID_{:04X}", dev.vendor, dev.product);
                let matches = native::list_present_usb_instances(&filter);
                if matches.is_empty() {
                    out.push(dev);
                    continue;
                }
                // Group present USB interfaces by distinct physical USB device parent (case-insensitive!
                // Windows `CM_Get_Parent` may return lowercase hex while `list_present_usb_instances`
                // returns uppercase for the exact same physical `USB\VID_XXXX&PID_YYYY\...` device).
                let mut parents = std::collections::BTreeMap::<String, String>::new();
                for inst in &matches {
                    let up = inst.to_ascii_uppercase();
                    let chosen = if up.contains("&MI_") {
                        backend.parent_instance_id(inst).unwrap_or_else(|| inst.clone())
                    } else {
                        inst.clone()
                    };
                    let key = chosen.to_ascii_uppercase();
                    parents.entry(key).or_insert(chosen);
                }
                if parents.len() <= 1 {
                    if let Some(inst) = parents.into_values().next().or_else(|| matches.into_iter().next()) {
                        dev.id = inst.clone();
                        dev.instance_id = Some(inst);
                    }
                    out.push(dev);
                } else {
                    for inst in parents.into_values() {
                        let tail = inst
                            .rsplit('\\')
                            .next()
                            .unwrap_or(&inst);
                        let short = if tail.len() > 10 {
                            &tail[tail.len() - 10..]
                        } else {
                            tail
                        };
                        let mut clone = dev.clone();
                        // Use stable Windows USB instance ID directly so replugging another unit
                        // never reassigns or swaps dropdown IDs!
                        clone.id = inst.clone();
                        clone.name = format!("{} [{}]", dev.name, short);
                        clone.instance_id = Some(inst);
                        out.push(clone);
                    }
                }
            }
            out
        }
        #[cfg(not(target_os = "windows"))]
        {
            by_key.into_values().collect()
        }
    }

    fn sync_suppressed_keys(
        &self,
        _vendor: u16,
        _product: u16,
        triggers: &[String],
    ) -> Result<(), String> {
        if let Some(sink) = self.suppression_sink.lock().unwrap().as_ref() {
            sink(triggers);
        }
        Ok(())
    }

    fn trigger_exclusive_takeover(&self, enable: bool) -> Result<String, String> {
        self.trigger_exclusive_takeover_for(enable, None, None, None)
    }

    fn trigger_exclusive_takeover_for(
        &self,
        enable: bool,
        vendor: Option<u16>,
        product: Option<u16>,
        instance_id: Option<&str>,
    ) -> Result<String, String> {
        let exe = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("10RemoteHubDriverService.exe")))
            .unwrap_or_else(|| std::path::PathBuf::from("10RemoteHubDriverService.exe"));
        let mut arg_parts = vec![if enable {
            "--install-takeover".to_string()
        } else {
            "--uninstall-restore".to_string()
        }];
        if let Some(inst) = instance_id.map(str::trim).filter(|s| !s.is_empty()) {
            if inst.contains('"') || inst.bytes().any(|b| b.is_ascii_control()) {
                return Err("目标设备实例标识格式无效".to_string());
            }
            arg_parts.push(format!("--instance \"{inst}\""));
        }
        if let (Some(v), Some(p)) = (vendor, product) {
            if v != 0 || p != 0 {
                arg_parts.push(format!("--vid {v:04X}"));
                arg_parts.push(format!("--pid {p:04X}"));
            }
        }
        #[cfg(target_os = "windows")]
        {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let out_file = std::env::temp_dir().join(format!(
                "remotehub-drv-{}-{stamp}.json",
                std::process::id(),
            ));
            arg_parts.push(format!("--out \"{}\"", out_file.display()));

            let confirm_sink = self.confirm_sink.lock().unwrap().clone();
            let (confirm_file, stage_file) = if enable && confirm_sink.is_some() {
                let cf = std::env::temp_dir().join(format!(
                    "remotehub-confirm-{}-{stamp}.txt",
                    std::process::id(),
                ));
                let sf = std::env::temp_dir().join(format!(
                    "remotehub-stage-{}-{stamp}.txt",
                    std::process::id(),
                ));
                arg_parts.push(format!("--confirm-file \"{}\"", cf.display()));
                arg_parts.push("--confirm-seconds 30".to_string());
                arg_parts.push(format!("--stage-file \"{}\"", sf.display()));
                *self.pending_confirm_file.lock().unwrap() = Some(cf.clone());
                (Some(cf), Some(sf))
            } else {
                (None, None)
            };

            let args = arg_parts.join(" ");
            let run_res = native::run_elevated_helper_with_stage(
                &exe,
                &args,
                // takeover + 30 s confirmation + rollback of two interfaces (each may restart the parent)
                120_000,
                if enable { "接管接收器" } else { "还原系统驱动" },
                stage_file.as_deref(),
                |secs_opt| {
                    if let Some(ref sink) = confirm_sink {
                        match secs_opt {
                            Some(secs) => sink(true, secs),
                            None => sink(false, 0),
                        }
                    }
                },
            );
            *self.pending_confirm_file.lock().unwrap() = None;
            if let Some(cf) = confirm_file {
                let _ = std::fs::remove_file(cf);
            }
            if let Some(sf) = stage_file {
                let _ = std::fs::remove_file(sf);
            }
            let parsed = std::fs::read_to_string(&out_file)
                .ok()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());
            let _ = std::fs::remove_file(&out_file);

            if let Err(err) = run_res {
                if let Some(msg) = parsed
                    .as_ref()
                    .and_then(|v| v.get("message").and_then(|m| m.as_str()))
                {
                    return Err(msg.to_string());
                }
                return Err(err);
            }
            let Some(v) = parsed else {
                return Err(
                    "驱动管理助手未返回有效结果回执，无法确认切换或恢复是否生效；请重新插拔设备后重试。"
                        .to_string(),
                );
            };
            let ok = v.get("ok").and_then(|b| b.as_bool()).unwrap_or(false);
            let msg = v
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("")
                .to_string();
            if !ok {
                return Err(if msg.is_empty() {
                    "接收器模式切换未完成，请检查设备是否已插入。".to_string()
                } else {
                    msg
                });
            }
            Ok(if msg.is_empty() {
                if enable {
                    "已接管接收器，并确认可以正常读取。".to_string()
                } else {
                    "已恢复系统默认驱动并验证通过。".to_string()
                }
            } else {
                msg
            })
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (exe, arg_parts, &self.confirm_sink);
            Ok(if enable {
                "专属接收组件已就绪。".to_string()
            } else {
                "已恢复系统默认驱动。".to_string()
            })
        }
    }

    fn confirm_exclusive_takeover(&self, keep: bool) -> Result<(), String> {
        let maybe_path = self.pending_confirm_file.lock().unwrap().clone();
        let Some(path) = maybe_path else {
            return Ok(());
        };
        std::fs::write(&path, if keep { "keep" } else { "revert" })
            .map_err(|e| format!("无法写入驱动确认指令：{e}"))
    }
}

#[cfg(test)]
mod window_op_tests {
    use super::*;

    #[test]
    fn desktop_and_taskbar_are_never_closed() {
        for class in ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd"] {
            assert!(is_shell_window_class(class), "{class}");
        }
        assert!(!is_shell_window_class("Notepad"));
        assert!(!is_shell_window_class("CabinetWClass"), "a File Explorer window may be closed");
    }

    #[test]
    fn quitting_skips_processes_that_host_other_windows() {
        assert!(is_system_host_exe("explorer.exe"));
        assert!(is_system_host_exe("ApplicationFrameHost.exe"));
        assert!(!is_system_host_exe("notepad.exe"));
    }

    #[test]
    fn toggle_app_normalizes_paths_and_matches_by_fallback_tiers() {
        assert_eq!(
            normalize_win_path(r#"  "\\?\C:/Program Files//Tencent/Weixin/Weixin.exe"  "#),
            r"c:\program files\tencent\weixin\weixin.exe"
        );
        assert_eq!(
            normalize_win_path(r"\\?\UNC\server\share\App\Foo.EXE"),
            r"\\server\share\app\foo.exe"
        );

        let target = normalize_win_path(r"C:\Program Files\Tencent\Weixin\Weixin.exe");
        let versioned = normalize_win_path(r"C:\Program Files\Tencent\Weixin\4.0.3.36\Weixin.exe");
        let wechat3 = normalize_win_path(r"D:\Program Files (x86)\Tencent\WeChat\WeChat.exe");

        assert!(exe_path_matches(&target, &target, ExeMatchTier::ExactPath));
        assert!(!exe_path_matches(&versioned, &target, ExeMatchTier::ExactPath));
        assert!(exe_path_matches(&versioned, &target, ExeMatchTier::SameFileName));
        assert!(!exe_path_matches(&wechat3, &target, ExeMatchTier::SameFileName));
        assert!(exe_path_matches(&wechat3, &target, ExeMatchTier::KnownAlias));

        // Issue #16: Electron / auto-updating launcher `Foo.exe` <-> `versions\*\Foo-app.exe`.
        let wb_launcher = normalize_win_path(r"C:\Users\Demo\AppData\Local\Programs\WorkBuddy\WorkBuddy.exe");
        let wb_window = normalize_win_path(
            r"C:\Users\Demo\AppData\Local\Programs\WorkBuddy\versions\5.12.3\WorkBuddy-app.exe",
        );
        let wb_other_dir = normalize_win_path(r"D:\Portable\WorkBuddy-app.exe");
        let other_app = normalize_win_path(r"C:\Users\Demo\AppData\Local\Programs\WorkBuddy\versions\5.12.3\Other-app.exe");
        let generic_launcher = normalize_win_path(r"C:\Tools\App\App.exe");
        let generic_variant = normalize_win_path(r"C:\Tools\App\versions\1.0\App-app.exe");

        assert!(!exe_path_matches(&wb_window, &wb_launcher, ExeMatchTier::ExactPath));
        assert!(!exe_path_matches(&wb_window, &wb_launcher, ExeMatchTier::SameFileName));
        assert!(exe_path_matches(&wb_window, &wb_launcher, ExeMatchTier::SameDirAppVariant));
        assert!(exe_path_matches(&wb_launcher, &wb_window, ExeMatchTier::SameDirAppVariant));
        assert!(!exe_path_matches(&wb_other_dir, &wb_launcher, ExeMatchTier::SameDirAppVariant));
        assert!(exe_path_matches(&wb_other_dir, &wb_launcher, ExeMatchTier::AppSuffixVariant));
        assert!(!exe_path_matches(&other_app, &wb_launcher, ExeMatchTier::SameDirAppVariant));
        assert!(!exe_path_matches(&other_app, &wb_launcher, ExeMatchTier::AppSuffixVariant));
        assert!(!exe_path_matches(&generic_variant, &generic_launcher, ExeMatchTier::SameDirAppVariant));
        assert!(!exe_path_matches(&generic_variant, &generic_launcher, ExeMatchTier::AppSuffixVariant));

        // Generic hosts and non-exe targets must never filename-match unrelated processes.
        assert_eq!(exe_basename_for_match(r"c:\windows\explorer.exe"), None);
        assert_eq!(exe_basename_for_match(r"c:\windows\system32\cmd.exe"), None);
        assert_eq!(exe_basename_for_match(r"d:\docs\projects"), None);
        assert!(is_hidden_helper_window_class("Chrome_SystemMessageWindow"));
        assert!(is_hidden_helper_window_class("MSCTFIME UI"));
        assert!(!is_hidden_helper_window_class("WeChatMainWndForPC"));

        assert!(is_uninstaller_shortcut_name("卸载 微信"));
        assert!(is_uninstaller_shortcut_name("Uninstall Listary"));
        assert!(is_uninstaller_shortcut_name("Python 3.12 Manuals"));
        assert!(!is_uninstaller_shortcut_name("微信"));
        assert!(!is_uninstaller_shortcut_name("WorkBuddy"));
        assert!(!is_uninstaller_shortcut_name("Visual Studio Code"));
    }

    #[test]
    fn win_autostart_command_includes_start_hidden_and_migrates_legacy() {
        let cmd = format_win_autostart_command(r"C:\Program Files\10RemoteHub\10RemoteHub.exe")
            .expect("normal install path should fit Windows Run limit");
        assert_eq!(
            cmd,
            r#""C:\Program Files\10RemoteHub\10RemoteHub.exe" --start-hidden"#
        );

        let legacy = r#""C:\Program Files\10RemoteHub\10RemoteHub.exe""#;
        let migrated = migrate_win_autostart_command(legacy)
            .expect("legacy Run value should be migrated");
        assert_eq!(migrated, cmd);
        assert_eq!(migrate_win_autostart_command(&migrated), None);
        assert_eq!(
            migrate_win_autostart_command(r#""C:\App\10RemoteHub.exe" --start-hidden-extra"#),
            Some(r#""C:\App\10RemoteHub.exe" --start-hidden-extra --start-hidden"#.to_string())
        );
        assert_eq!(migrate_win_autostart_command("   "), None);

        let deep_exe = format!(r"C:\{}\10RemoteHub.exe", "a".repeat(235));
        assert!(format_win_autostart_command(&deep_exe).is_err());
        let deep_legacy = format!("\"{deep_exe}\"");
        assert!(deep_legacy.encode_utf16().count() <= MAX_WIN_RUN_CMD_LEN);
        assert_eq!(migrate_win_autostart_command(&deep_legacy), None);
    }

    #[test]
    fn toggle_app_activate_sequence_verifies_foreground_and_falls_back_cleanly() {
        #[derive(Default)]
        struct FakeOps {
            direct_ret: bool,
            fg_after_direct: bool,
            fg_after_attach: bool,
            fg_after_switch_poll: Option<u8>,
            mods: u8,
            attach_outcome: (AttachOutcome, AttachOutcome),
            is_fg: bool,
            queue_ready: bool,
            attach_calls: u8,
            switch_calls: u8,
            switch_polls: u8,
        }

        impl WindowActivatorOps for FakeOps {
            fn set_foreground(&mut self) -> bool {
                if self.fg_after_direct {
                    self.is_fg = true;
                }
                self.direct_ret
            }
            fn is_target_foreground(&mut self) -> bool {
                self.is_fg
            }
            fn ensure_message_queue(&mut self) {
                self.queue_ready = true;
            }
            fn held_modifier_mask(&mut self) -> u8 {
                self.mods
            }
            fn attach_and_activate(&mut self) -> (AttachOutcome, u32, AttachOutcome, u32) {
                self.attach_calls += 1;
                if self.fg_after_attach {
                    self.is_fg = true;
                }
                let fg_err = if self.attach_outcome.0 == AttachOutcome::Fail { 5 } else { 0 };
                let tgt_err = if self.attach_outcome.1 == AttachOutcome::Fail { 5 } else { 0 };
                (self.attach_outcome.0, fg_err, self.attach_outcome.1, tgt_err)
            }
            fn switch_to_window(&mut self) {
                self.switch_calls += 1;
                if self.fg_after_switch_poll == Some(0) {
                    self.is_fg = true;
                }
            }
            fn sleep_poll(&mut self) {
                if self.switch_calls > 0 {
                    self.switch_polls += 1;
                    if self.fg_after_switch_poll == Some(self.switch_polls) {
                        self.is_fg = true;
                    }
                }
            }
        }

        // 1. Direct success stops immediately without initializing queue or attaching.
        let mut ops = FakeOps {
            direct_ret: true,
            fg_after_direct: true,
            ..Default::default()
        };
        let t = run_activate_sequence(&mut ops);
        assert!(t.ok && t.method == Some(ActivateMethod::Direct));
        assert!(!ops.queue_ready && ops.attach_calls == 0 && ops.switch_calls == 0);

        // 2. Direct flashes taskbar (returns true yet fg stays false) -> initializes queue, attaches, succeeds.
        let mut ops = FakeOps {
            direct_ret: true,
            fg_after_direct: false,
            fg_after_attach: true,
            attach_outcome: (AttachOutcome::Ok, AttachOutcome::Ok),
            ..Default::default()
        };
        let t = run_activate_sequence(&mut ops);
        assert!(t.ok && t.method == Some(ActivateMethod::Attach));
        assert!(ops.queue_ready && ops.attach_calls == 1 && ops.switch_calls == 0);
        let line = format_toggle_activate_log(&t, false, false, 0, 2);
        assert!(line.contains("ok=true method=attach") && line.contains("attach_fg=ok attach_fg_err=0 attach_tgt=ok attach_tgt_err=0"));

        // 3. Held modifier (e.g. Right Alt during voice playout tail) skips AttachThreadInput
        //    yet STILL succeeds via SwitchToThisWindow fallback (Issue #40)!
        let mut ops = FakeOps {
            mods: 0x04,
            fg_after_switch_poll: Some(2),
            ..Default::default()
        };
        let t = run_activate_sequence(&mut ops);
        assert!(t.ok && t.method == Some(ActivateMethod::SwitchToWindow));
        assert_eq!(ops.attach_calls, 0);
        assert_eq!(ops.switch_calls, 1);
        assert_eq!(t.attach_fg, AttachOutcome::SkippedMod);
        assert_eq!(t.polls, 2);

        // 4. AttachThreadInput fails (elevated/multi-process foreground) -> falls back to SwitchToThisWindow.
        let mut ops = FakeOps {
            attach_outcome: (AttachOutcome::Fail, AttachOutcome::Fail),
            fg_after_switch_poll: Some(0),
            ..Default::default()
        };
        let t = run_activate_sequence(&mut ops);
        assert!(t.ok && t.method == Some(ActivateMethod::SwitchToWindow));
        assert_eq!(ops.attach_calls, 1);
        assert_eq!(ops.switch_calls, 1);

        // 5. All 3 attempts still leave window in background -> ok=false with redacted diagnostic reason.
        let mut ops = FakeOps {
            attach_outcome: (AttachOutcome::Fail, AttachOutcome::None),
            ..Default::default()
        };
        let t = run_activate_sequence(&mut ops);
        assert!(!t.ok && t.method.is_none());
        let fail_line = format_toggle_activate_log(&t, false, true, 30, 3);
        assert!(fail_line.contains("ok=false reason=attach_failed"));
        assert!(fail_line.contains("attach_fg_err=5"));
        assert!(fail_line.contains("was_iconic=true restored_ms=30"));

        // 6. Slow async activation settling on poll 12 (~120 ms) still succeeds without false-failing macros (Audit P2-1).
        let mut slow = FakeOps {
            fg_after_switch_poll: Some(12),
            ..Default::default()
        };
        let t_slow = run_activate_sequence(&mut slow);
        assert!(t_slow.ok && t_slow.method == Some(ActivateMethod::SwitchToWindow) && t_slow.polls == 12);
    }
}
