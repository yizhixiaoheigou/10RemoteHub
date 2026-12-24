//! Complete macOS `PlatformBackend` implementation achieving 100% 0.3.2 desktop feature parity.

use crate::audio_bridge::MacAudioBridge;
use crate::helper_ipc::mac_helper_installed;
use crate::hidutil::apply_hidutil_suppression;
use crate::iohid_reader::enumerate_mac_hid_devices;
use crate::mac_ax::{
    mac_focus_chat_input, mac_list_app_menus, mac_list_running_apps, mac_pick_ui_element,
    mac_probe_ui_element, mac_run_app_menu, mac_run_ui_element,
};
use crate::mac_keys::{
    cg_mouse_button, cg_mouse_double_click, cg_move_mouse_delta, cg_repeat_keys, cg_scroll,
    cg_send_keys,
    cg_send_media, cg_symbolic_hotkey, cg_tap_keys, cg_type_text, mac_frontmost_bundle_id,
};
use crate::shortcuts::launch_mac_shortcut;
use remotehub_core::model::{MouseAction, UiElementOp, UiElementSpec};
use remotehub_runtime::{
    AppMenuEntry, DetectedDevice, LaunchableAppInfo, PermissionsSnapshot, PickedUiElement,
    PlatformBackend, RunningAppInfo, WindowOp, scan_usb_devices_readonly,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const LAUNCH_AGENT_LABEL: &str = "org.remotehub.desktop";
const START_HIDDEN_ARG: &str = "--start-hidden";
/// `identifier` in `tauri.conf.json`.
const APP_BUNDLE_ID: &str = "org.remotehub.desktop";

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn xml_unescape(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn build_launch_agent_plist_args(args: &[String]) -> String {
    let items: String = args
        .iter()
        .map(|arg| format!("    <string>{}</string>\n", xml_escape(arg)))
        .collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
  <key>Label</key><string>{LAUNCH_AGENT_LABEL}</string>\n\
  <key>ProgramArguments</key>\n\
  <array>\n\
{items}  </array>\n\
  <key>RunAtLoad</key><true/>\n\
</dict>\n\
</plist>\n"
    )
}

fn build_launch_agent_plist(exe: &str) -> String {
    build_launch_agent_plist_args(&[exe.to_string(), START_HIDDEN_ARG.to_string()])
}

#[cfg(test)]
fn extract_plist_program_arguments(plist: &str) -> Option<Vec<String>> {
    let key_idx = plist.find("<key>ProgramArguments</key>")?;
    let after_key = &plist[key_idx..];
    let array_start = after_key.find("<array>")? + "<array>".len();
    let array_body = &after_key[array_start..];
    let array_end = array_body.find("</array>")?;
    let mut rest = &array_body[..array_end];
    let mut args = Vec::new();
    while let Some(open) = rest.find("<string>") {
        let after_open = &rest[open + "<string>".len()..];
        let close = after_open.find("</string>")?;
        args.push(xml_unescape(&after_open[..close]));
        rest = &after_open[close + "</string>".len()..];
    }
    Some(args)
}

fn migrate_launch_agent_plist(existing: &str) -> Option<String> {
    let key_idx = existing.find("<key>ProgramArguments</key>")?;
    let after_key = &existing[key_idx..];
    let rel_array_start = after_key.find("<array>")? + "<array>".len();
    let array_body_start = key_idx + rel_array_start;
    let rel_array_end = existing[array_body_start..].find("</array>")?;
    let array_end = array_body_start + rel_array_end;
    let array_body = &existing[array_body_start..array_end];

    let mut rest = array_body;
    let mut args = Vec::new();
    while let Some(open) = rest.find("<string>") {
        let after_open = &rest[open + "<string>".len()..];
        let close = after_open.find("</string>")?;
        args.push(xml_unescape(&after_open[..close]));
        rest = &after_open[close + "</string>".len()..];
    }
    if args.is_empty() || args.iter().any(|arg| arg == START_HIDDEN_ARG) {
        return None;
    }

    let insertion = if array_body.contains('\n') {
        let indent = array_body
            .lines()
            .rev()
            .find_map(|line| {
                let trimmed = line.trim_start();
                trimmed
                    .starts_with("<string>")
                    .then(|| &line[..line.len() - trimmed.len()])
            })
            .unwrap_or("    ");
        let needs_leading_newline = !array_body.trim_end_matches([' ', '\t']).ends_with('\n');
        let prefix = if needs_leading_newline { "\n" } else { "" };
        let trailing_ws = array_body.len() - array_body.trim_end_matches([' ', '\t']).len();
        let insert_at = array_end - trailing_ws;
        let mut updated = String::with_capacity(existing.len() + indent.len() + 32);
        updated.push_str(&existing[..insert_at]);
        updated.push_str(prefix);
        updated.push_str(indent);
        updated.push_str("<string>");
        updated.push_str(START_HIDDEN_ARG);
        updated.push_str("</string>\n");
        updated.push_str(&existing[insert_at..]);
        return Some(updated);
    } else {
        format!("<string>{START_HIDDEN_ARG}</string>")
    };

    let mut updated = String::with_capacity(existing.len() + insertion.len());
    updated.push_str(&existing[..array_end]);
    updated.push_str(&insertion);
    updated.push_str(&existing[array_end..]);
    Some(updated)
}

pub struct MacPlatformBackend {
    audio: MacAudioBridge,
    chat_focus: crate::mac_chat_focus::MacChatFocus,
    #[cfg(feature = "mapping-e2e")]
    skip_hid_suppression: bool,
}

impl Default for MacPlatformBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MacPlatformBackend {
    pub fn new() -> Self {
        Self {
            audio: MacAudioBridge::new(),
            chat_focus: crate::mac_chat_focus::MacChatFocus::new(),
            #[cfg(feature = "mapping-e2e")]
            skip_hid_suppression: false,
        }
    }

    #[cfg(feature = "mapping-e2e")]
    pub fn for_mapping_e2e() -> Self {
        Self { skip_hid_suppression: true, ..Self::new() }
    }

    pub fn set_state_dir(&self, dir: &Path) {
        self.audio.set_state_dir(dir);
    }

    fn launch_agent_path() -> Option<PathBuf> {
        std::env::var_os("HOME").map(|h| {
            PathBuf::from(h)
                .join("Library")
                .join("LaunchAgents")
                .join(format!("{LAUNCH_AGENT_LABEL}.plist"))
        })
    }
}

#[cfg(target_os = "macos")]
fn check_accessibility_trusted() -> bool {
    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn AXIsProcessTrusted() -> u8;
    }
    unsafe { AXIsProcessTrusted() != 0 }
}

/// Ask macOS TCC to register the exact currently running app bundle in Accessibility
/// (equivalent to `AXIsProcessTrustedWithOptions({kAXTrustedCheckOptionPrompt: true})`).
#[cfg(target_os = "macos")]
fn prompt_accessibility_trust() -> bool {
    use std::ffi::c_void;
    use std::ptr;

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        static kAXTrustedCheckOptionPrompt: *const c_void;
        fn AXIsProcessTrustedWithOptions(options: *const c_void) -> u8;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFBooleanTrue: *const c_void;
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
        fn CFDictionaryCreate(
            allocator: *const c_void,
            keys: *const *const c_void,
            values: *const *const c_void,
            num_values: isize,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }

    unsafe {
        let keys = [kAXTrustedCheckOptionPrompt];
        let values = [kCFBooleanTrue];
        let dict = CFDictionaryCreate(
            ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            1,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks,
        );
        if dict.is_null() {
            return check_accessibility_trusted();
        }
        let trusted = AXIsProcessTrustedWithOptions(dict) != 0;
        CFRelease(dict);
        trusted
    }
}

#[cfg(not(target_os = "macos"))]
fn check_accessibility_trusted() -> bool {
    false
}

#[cfg(target_os = "macos")]
fn check_input_monitoring_granted() -> bool {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGPreflightListenEventAccess() -> u8;
    }
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOHIDCheckAccess(request_type: u32) -> u32;
    }
    // Check both CoreGraphics (matching V0.3.2) and IOKit listen access
    unsafe { CGPreflightListenEventAccess() != 0 || IOHIDCheckAccess(1) == 0 }
}

/// Ask macOS TCC to register the exact running app bundle in Input Monitoring.
#[cfg(target_os = "macos")]
fn request_input_monitoring_access() -> bool {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGRequestListenEventAccess() -> u8;
    }
    unsafe { CGRequestListenEventAccess() != 0 }
}

#[cfg(target_os = "macos")]
fn current_app_bundle_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors() {
            if ancestor.extension().and_then(|s| s.to_str()) == Some("app") {
                return ancestor.to_path_buf();
            }
        }
    }
    PathBuf::from("/Applications/10RemoteHub.app")
}

#[cfg(not(target_os = "macos"))]
fn check_input_monitoring_granted() -> bool {
    false
}

/// `CFBundleIdentifier` of an `.app` bundle (XML or binary Info.plist), without launching it.
fn app_bundle_id(app: &Path) -> Option<String> {
    let out = Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleIdentifier", "raw", "-o", "-"])
        .arg(app.join("Contents/Info.plist"))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !id.is_empty()).then_some(id)
}

/// `0:12: execution error: 当前窗口未提供可用的关闭按钮 (-2700)` → the message itself.
fn osascript_error_message(stderr: &str) -> String {
    if stderr.is_empty() || stderr.contains("(-1719)") || stderr.contains("(-25211)") {
        return "系统操作未成功，请确认已开启辅助功能权限".to_string();
    }
    if stderr.contains("(-1743)") {
        return "系统操作未成功，请在「隐私与安全性 → 自动化」里允许本软件控制 System Events".to_string();
    }
    let msg = stderr.rsplit("execution error: ").next().unwrap_or(stderr);
    let msg = match msg.rfind(" (-") {
        Some(i) if msg.ends_with(')') => &msg[..i],
        _ => msg,
    };
    msg.trim().to_string()
}

fn run_osascript(script: &str, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("/usr/bin/osascript");
    cmd.arg("-e").arg(script);
    for a in args {
        cmd.arg(a);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("无法执行系统自动化指令：{e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(osascript_error_message(&stderr));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

impl PlatformBackend for MacPlatformBackend {
    fn platform_name(&self) -> &'static str {
        "darwin"
    }

    fn send_keys(&self, keys: &[String], down: bool) -> Result<(), String> {
        cg_send_keys(keys, down)
    }

    fn tap_keys(&self, keys: &[String]) -> Result<(), String> {
        cg_tap_keys(keys)
    }

    fn repeat_keys(&self, keys: &[String]) -> Result<(), String> {
        cg_repeat_keys(keys)
    }

    fn send_media(&self, op: &str) -> Result<(), String> {
        cg_send_media(op)
    }

    fn scroll(&self, up: bool) -> Result<(), String> {
        cg_scroll(up)
    }

    fn mouse_button(&self, button: MouseAction, down: bool) -> Result<(), String> {
        cg_mouse_button(button, down)
    }

    fn mouse_double_click(&self) -> Result<(), String> {
        cg_mouse_double_click()
    }

    fn move_mouse_delta(&self, dx: i32, dy: i32) -> Result<(), String> {
        cg_move_mouse_delta(dx, dy)
    }

    fn type_text(&self, text: &str, enter: bool) -> Result<(), String> {
        cg_type_text(text, enter)
    }

    fn run_common(&self, target: &str) -> Result<(), String> {
        // 1. Media & Scroll & Settings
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
            Command::new("/usr/bin/open")
                .args(["-b", "com.apple.systempreferences"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| e.to_string())?;
            return Ok(());
        }
        // 2. macOS Symbolic Hotkeys (`CGSGetSymbolicHotKeyValue`)
        if cg_symbolic_hotkey(target)? {
            return Ok(());
        }
        // 3. Cross-platform standard macOS chords
        let chord: &[&str] = match target {
            "copy" => &["cmd", "c"],
            "paste" => &["cmd", "v"],
            "cut" => &["cmd", "x"],
            "undo" => &["cmd", "z"],
            "select_all" => &["cmd", "a"],
            "find" => &["cmd", "f"],
            "save" => &["cmd", "s"],
            "switch_app" => &["cmd", "tab"],
            "previous_app" => &["cmd", "shift", "tab"],
            "next_tab" => &["ctrl", "tab"],
            "previous_tab" => &["ctrl", "shift", "tab"],
            "next_window" => &["cmd", "`"],
            "previous_window" => &["cmd", "shift", "`"],
            "dock" => &["ctrl", "f3"],
            "system_search" => &["cmd", "space"],
            "show_desktop" => &["cmd", "f3"],
            "screenshot" => &["cmd", "shift", "5"],
            "page_up" => &["pageup"],
            "page_down" => &["pagedown"],
            "lock_screen" => &["ctrl", "cmd", "q"],
            "fullscreen" => &["ctrl", "cmd", "f"],
            "hide_current_app" => &["cmd", "h"],
            "overview" => &["ctrl", "up"],
            _ => return Err(format!("当前系统不支持操作：{target}")),
        };
        let keys: Vec<String> = chord.iter().map(|s| (*s).to_string()).collect();
        self.tap_keys(&keys)
    }

    /// 打开 / 收起 App (v0.3.1 `WindowController.toggle`): in the foreground → hide it;
    /// otherwise `open -a` launches it or brings a running copy up with its windows. The
    /// foreground app is matched by bundle identifier: process names differ from `.app` names
    /// (`Visual Studio Code.app` runs as `Code`).
    fn toggle_app(&self, path: &str) -> Result<(), String> {
        if !Path::new(path).exists() {
            return Err(format!("找不到应用：{path}"));
        }
        let target_id = app_bundle_id(Path::new(path));
        let frontmost = mac_frontmost_bundle_id();
        if let (Some(id), Some(front)) = (target_id.as_deref(), frontmost.as_deref()) {
            if id.eq_ignore_ascii_case(front) {
                let script = r#"
on run argv
    tell application "System Events" to set visible of (first application process whose bundle identifier is (item 1 of argv)) to false
end run
"#;
                run_osascript(script, &[id])?;
                return Ok(());
            }
        }
        Command::new("/usr/bin/open")
            .arg("-a")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("无法打开应用：{e}"))?;
        Ok(())
    }

    fn open_file(&self, path: &str, application: Option<&str>) -> Result<(), String> {
        if !Path::new(path).exists() {
            return Err(format!("找不到文件：{path}"));
        }
        let mut cmd = Command::new("/usr/bin/open");
        if let Some(app) = application {
            cmd.arg("-a").arg(app);
        }
        cmd.arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("无法打开文件：{e}"))?;
        Ok(())
    }

    fn window_op(&self, op: WindowOp) -> Result<(), String> {
        // v0.3.1 `close_current` / `minimize_current`: the keystroke would hit this app itself.
        if mac_frontmost_bundle_id().as_deref() == Some(APP_BUNDLE_ID) {
            return Err("当前前台是本软件；请切到要操作的应用后再按遥控器".to_string());
        }
        // v0.3.1 `MacWindows.close` / `minimize`: act on the front window itself (⌘W closes only
        // a tab in browsers, ⌘M is not bound everywhere).
        let script = match op {
            WindowOp::Close => r#"
tell application "System Events"
    tell (first application process whose frontmost is true)
        if (count of windows) is 0 then error "没有可关闭的窗口"
        set closeButtons to (buttons of window 1 whose subrole is "AXCloseButton")
        if (count of closeButtons) is 0 then error "当前窗口未提供可用的关闭按钮"
        perform action "AXPress" of item 1 of closeButtons
    end tell
end tell
"#,
            WindowOp::Minimize => r#"
tell application "System Events"
    tell (first application process whose frontmost is true)
        if (count of windows) is 0 then error "没有可收起的窗口"
        set value of attribute "AXMinimized" of window 1 to true
    end tell
end tell
"#,
            WindowOp::QuitApp => {
                return self.tap_keys(&["cmd".to_string(), "q".to_string()]);
            }
        };
        run_osascript(script, &[]).map(|_| ())
    }

    fn run_mac_shortcut(&self, name: &str) -> Result<(), String> {
        launch_mac_shortcut(name).map_err(|e| e.to_string())
    }

    fn list_mac_shortcuts(&self) -> Vec<String> {
        let Ok(out) = Command::new("/usr/bin/shortcuts").arg("list").output() else {
            return Vec::new();
        };
        if !out.status.success() {
            return Vec::new();
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut list = Vec::new();
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let trimmed = line.trim();
            if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
                list.push(trimmed.to_string());
            }
        }
        list
    }

    fn run_ui_element(
        &self,
        application: &str,
        op: UiElementOp,
        spec: &UiElementSpec,
    ) -> Result<(), String> {
        mac_run_ui_element(application, op, spec)
    }

    fn pick_ui_element(&self) -> Result<PickedUiElement, String> {
        mac_pick_ui_element()
    }

    fn probe_ui_element(
        &self,
        target_app: Option<&str>,
        op: UiElementOp,
    ) -> Result<Option<PickedUiElement>, String> {
        mac_probe_ui_element(target_app, op)
    }

    fn list_running_apps(&self) -> Vec<RunningAppInfo> {
        mac_list_running_apps()
    }

    fn list_launchable_apps(&self) -> Vec<LaunchableAppInfo> {
        let mut dirs: Vec<PathBuf> = vec![
            PathBuf::from("/Applications"),
            PathBuf::from("/System/Applications"),
            PathBuf::from("/System/Applications/Utilities"),
        ];
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join("Applications"));
        }
        let mut by_path: BTreeMap<String, LaunchableAppInfo> = BTreeMap::new();
        for dir in dirs {
            let Ok(entries) = fs::read_dir(dir) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("app") {
                    continue;
                }
                let Some(name) = path.file_stem().and_then(|s| s.to_str()) else { continue };
                if name.eq_ignore_ascii_case("10RemoteHub") {
                    continue;
                }
                let full = path.to_string_lossy().to_string();
                by_path.entry(full.clone()).or_insert_with(|| LaunchableAppInfo {
                    name: name.to_string(),
                    path: full,
                    source: "applications".to_string(),
                });
            }
        }
        let mut out: Vec<LaunchableAppInfo> = by_path.into_values().collect();
        out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        out
    }

    fn list_app_menus(&self, application: &str) -> Result<Vec<AppMenuEntry>, String> {
        mac_list_app_menus(application)
    }

    fn pick_path_dialog(&self, kind: &str) -> Result<Option<String>, String> {
        let script = if kind == "app" {
            r#"try
  POSIX path of (choose file with prompt "选择要切换的应用程序" of type {"com.apple.application-bundle"} default location (POSIX file "/Applications"))
on error number -128
  return ""
end try"#
        } else if kind == "folder" {
            r#"try
  POSIX path of (choose folder with prompt "选择要打开的文件夹")
on error number -128
  return ""
end try"#
        } else {
            r#"try
  POSIX path of (choose file with prompt "选择要打开的文件")
on error number -128
  return ""
end try"#
        };
        let out = run_osascript(script, &[])?;
        let trimmed = out.trim().trim_end_matches('/').to_string();
        if trimmed.is_empty() {
            Ok(None)
        } else {
            Ok(Some(trimmed))
        }
    }

    fn save_json_file_dialog(
        &self,
        title: &str,
        default_dir: Option<&std::path::Path>,
        default_name: &str,
    ) -> Result<Option<std::path::PathBuf>, String> {
        crate::file_dialog::mac_save_json_file_dialog(title, default_dir, default_name)
    }

    fn open_json_file_dialog(
        &self,
        title: &str,
        default_dir: Option<&std::path::Path>,
    ) -> Result<Option<std::path::PathBuf>, String> {
        crate::file_dialog::mac_open_json_file_dialog(title, default_dir)
    }

    fn run_app_menu(&self, application: &str, path: &[String]) -> Result<(), String> {
        mac_run_app_menu(application, path)
    }

    fn foreground_app_id(&self) -> Option<String> {
        mac_frontmost_bundle_id()
    }

    fn focus_chat_input(&self) -> Result<bool, String> {
        mac_focus_chat_input()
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
        self.chat_focus.scroll(app, history, composer, up);
        Ok(true)
    }

    fn probe_history_area(&self, target_app: Option<&str>) -> Result<Option<PickedUiElement>, String> {
        crate::mac_ax::mac_probe_history_area(target_app)
    }

    fn probe_composer(&self, target_app: Option<&str>) -> Result<Option<PickedUiElement>, String> {
        crate::mac_ax::mac_probe_composer(target_app)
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

    fn audio_post_switch_trigger_delay_ms(&self) -> u64 {
        self.audio.post_switch_trigger_delay_ms()
    }

    fn audio_stop(&self) {
        self.audio.stop();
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
        #[cfg(target_os = "macos")]
        {
            if !crate::helper_ipc::virtual_mic_plugin_installed(None) {
                return Err(
                    "未找到虚拟麦克风驱动文件，请重新运行 10RemoteHub 安装包完成安装。".to_string(),
                );
            }
            if self.audio.is_virtual_mic_ready() {
                return Ok("虚拟麦克风已就绪，无需重新加载。".to_string());
            }

            if crate::helper_ipc::reload_coreaudio_via_helper().is_err() {
                let out = Command::new("/usr/bin/osascript")
                    .args([
                        "-e",
                        "do shell script \"/usr/bin/killall coreaudiod\" with administrator privileges",
                    ])
                    .output()
                    .map_err(|e| format!("无法调用系统授权重启音频服务：{e}"))?;
                if !out.status.success() {
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    if stderr.contains("-128") || stderr.to_ascii_lowercase().contains("cancel") {
                        return Err("已取消重新加载虚拟麦克风。".to_string());
                    }
                    let detail = stderr.trim();
                    return Err(if detail.is_empty() {
                        "重启系统音频服务失败，请尝试重新运行 10RemoteHub 安装包。".to_string()
                    } else {
                        format!("重启系统音频服务失败：{detail}")
                    });
                }
            }

            // Wait for coreaudiod to restart and register `10RemoteHub Microphone`.
            for _ in 0..30 {
                std::thread::sleep(std::time::Duration::from_millis(200));
                if self.audio.is_virtual_mic_ready() {
                    return Ok(
                        "已重新加载虚拟麦克风驱动，10RemoteHub Microphone 已就绪。".to_string(),
                    );
                }
            }
            Err(
                "已重启系统音频服务，但仍未检测到 10RemoteHub Microphone，请尝试重新运行 10RemoteHub 安装包或重启电脑。"
                    .to_string(),
            )
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err("当前系统安装包已内置虚拟麦克风，无需单独安装。".to_string())
        }
    }

    fn autostart_enabled(&self) -> bool {
        Self::launch_agent_path().is_some_and(|p| p.exists())
    }

    fn set_autostart(&self, enabled: bool) -> Result<(), String> {
        let path = Self::launch_agent_path().ok_or_else(|| "无法定位用户目录".to_string())?;
        if !enabled {
            if path.exists() {
                fs::remove_file(&path).map_err(|e| e.to_string())?;
            }
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let exe = std::env::current_exe()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "/Applications/10RemoteHub.app/Contents/MacOS/10RemoteHub".into());
        let plist = build_launch_agent_plist(&exe);
        fs::write(&path, plist).map_err(|e| e.to_string())
    }

    fn migrate_autostart_if_needed(&self) -> Result<bool, String> {
        let Some(path) = Self::launch_agent_path() else {
            return Ok(false);
        };
        if !path.exists() {
            return Ok(false);
        }
        let existing = match fs::read_to_string(&path) {
            Ok(content) => content,
            Err(_) => return Ok(false),
        };
        let Some(updated) = migrate_launch_agent_plist(&existing) else {
            return Ok(false);
        };
        fs::write(&path, updated).map_err(|e| e.to_string())?;
        Ok(true)
    }

    fn permissions_status(&self) -> PermissionsSnapshot {
        PermissionsSnapshot {
            accessibility_granted: check_accessibility_trusted(),
            input_monitoring_granted: check_input_monitoring_granted(),
            virtual_mic_installed: self.audio.is_virtual_mic_ready(),
            driver_service_installed: mac_helper_installed(),
            platform: "darwin".to_string(),
        }
    }

    fn open_permission_settings(&self, kind: &str) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        {
            if kind == "reveal_app" {
                let app_path = current_app_bundle_path();
                Command::new("/usr/bin/open")
                    .arg("-R")
                    .arg(&app_path)
                    .spawn()
                    .map_err(|e| format!("无法在访达中显示应用：{e}"))?;
                return Ok(());
            }
            if kind == "reset_accessibility" || kind == "reset_input_monitoring" {
                let service = if kind == "reset_accessibility" {
                    "Accessibility"
                } else {
                    "ListenEvent"
                };
                let out = Command::new("/usr/bin/tccutil")
                    .args(["reset", service, LAUNCH_AGENT_LABEL])
                    .output()
                    .map_err(|e| format!("无法调用系统权限重置工具：{e}"))?;
                if !out.status.success() {
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    let detail = if stderr.is_empty() {
                        format!("退出码 {:?}", out.status.code())
                    } else {
                        stderr
                    };
                    return Err(format!(
                        "未能自动清除旧版权限记录（{detail}），请在系统设置里选中 10RemoteHub 点「−」移除后，再点「+」从应用程序重新添加。"
                    ));
                }
                if kind == "reset_accessibility" {
                    let _ = prompt_accessibility_trust();
                } else {
                    let _ = request_input_monitoring_access();
                }
            } else if kind == "accessibility" {
                let _ = prompt_accessibility_trust();
            } else if kind == "input_monitoring" {
                let _ = request_input_monitoring_access();
            }
        }

        let url = match kind {
            "accessibility" | "reset_accessibility" => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
            }
            "input_monitoring" | "reset_input_monitoring" => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent"
            }
            "bluetooth" => "x-apple.systempreferences:com.apple.BluetoothSettings",
            _ => "x-apple.systempreferences:com.apple.preference.security",
        };
        Command::new("/usr/bin/open")
            .arg(url)
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn focused_input_anchor(&self) -> remotehub_runtime::InputAnchor {
        crate::mac_ax::mac_focused_input_anchor()
    }

    fn list_unlisted_devices(&self) -> Vec<remotehub_runtime::UnlistedDevice> {
        crate::iohid_reader::enumerate_mac_unlisted_devices()
    }

    fn list_detected_devices(&self) -> Vec<DetectedDevice> {
        let mut by_key: BTreeMap<(String, u16, u16), DetectedDevice> = BTreeMap::new();
        // Prefer IOHIDManager results first (includes Bluetooth remotes & real OS Product names)
        for dev in enumerate_mac_hid_devices() {
            by_key.insert((dev.transport.clone(), dev.vendor, dev.product), dev);
        }
        // Merge USB scan results (catches 0416:0602 even if detached or custom HID)
        for dev in scan_usb_devices_readonly() {
            by_key
                .entry((dev.transport.clone(), dev.vendor, dev.product))
                .or_insert(dev);
        }
        by_key.into_values().collect()
    }

    fn sync_suppressed_keys(
        &self,
        vendor: u16,
        product: u16,
        triggers: &[String],
    ) -> Result<(), String> {
        #[cfg(feature = "mapping-e2e")]
        if self.skip_hid_suppression {
            return Ok(());
        }
        apply_hidutil_suppression(vendor, product, triggers).map_err(|e| e.to_string())
    }

    fn trigger_exclusive_takeover(&self, _enable: bool) -> Result<String, String> {
        Ok("macOS 专属按键屏蔽已自动启用，无需额外驱动切换。".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        build_launch_agent_plist, extract_plist_program_arguments, migrate_launch_agent_plist,
        osascript_error_message, START_HIDDEN_ARG,
    };

    #[test]
    fn osascript_errors_read_as_their_message() {
        assert_eq!(
            osascript_error_message("0:212: execution error: 当前窗口未提供可用的关闭按钮 (-2700)"),
            "当前窗口未提供可用的关闭按钮"
        );
        assert!(osascript_error_message(
            "execution error: System Events got an error: osascript is not allowed assistive access. (-1719)"
        )
        .contains("辅助功能"));
        assert!(osascript_error_message("").contains("辅助功能"));
    }

    #[test]
    fn launch_agent_plist_passes_start_hidden_and_escapes_xml() {
        let exe = "/Applications/10RemoteHub & Dev.app/Contents/MacOS/10RemoteHub";
        let plist = build_launch_agent_plist(exe);
        assert!(plist.contains("<string>/Applications/10RemoteHub &amp; Dev.app/Contents/MacOS/10RemoteHub</string>"));
        assert!(plist.contains("<string>--start-hidden</string>"));
        assert_eq!(
            extract_plist_program_arguments(&plist),
            Some(vec![exe.to_string(), START_HIDDEN_ARG.to_string()])
        );
    }

    #[test]
    fn migrate_launch_agent_plist_upgrades_legacy_entry_preserving_other_keys() {
        let legacy = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>org.remotehub.desktop</string>
  <key>Program</key><string>/Applications/10RemoteHub.app/Contents/MacOS/10RemoteHub</string>
  <key>ProgramArguments</key><array><string>/Applications/10RemoteHub.app/Contents/MacOS/10RemoteHub</string></array>
  <key>EnvironmentVariables</key><dict><key>FOO</key><string>bar</string></dict>
  <key>RunAtLoad</key><true/>
</dict>
</plist>
"#;
        let migrated =
            migrate_launch_agent_plist(legacy).expect("legacy plist should be migrated");
        assert_eq!(
            extract_plist_program_arguments(&migrated),
            Some(vec![
                "/Applications/10RemoteHub.app/Contents/MacOS/10RemoteHub".to_string(),
                START_HIDDEN_ARG.to_string(),
            ])
        );
        assert!(migrated.contains("<key>Program</key><string>/Applications/10RemoteHub.app/Contents/MacOS/10RemoteHub</string>"));
        assert!(migrated.contains("<key>EnvironmentVariables</key><dict><key>FOO</key><string>bar</string></dict>"));
        assert_eq!(migrate_launch_agent_plist(&migrated), None);
    }

    #[test]
    fn migrate_launch_agent_plist_handles_multiline_array_and_ignores_unrelated() {
        let multiline = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
  <key>Label</key><string>org.remotehub.desktop</string>
  <key>ProgramArguments</key>
  <array>
    <string>/Applications/10RemoteHub.app/Contents/MacOS/10RemoteHub</string>
  </array>
  <key>RunAtLoad</key><true/>
</dict>
</plist>
"#;
        let migrated =
            migrate_launch_agent_plist(multiline).expect("multiline plist should be migrated");
        assert_eq!(
            extract_plist_program_arguments(&migrated),
            Some(vec![
                "/Applications/10RemoteHub.app/Contents/MacOS/10RemoteHub".to_string(),
                START_HIDDEN_ARG.to_string(),
            ])
        );
        assert!(migrated.contains("    <string>--start-hidden</string>\n  </array>"));
        assert_eq!(migrate_launch_agent_plist(&migrated), None);
        assert_eq!(migrate_launch_agent_plist("bplist00binary"), None);
    }
}
