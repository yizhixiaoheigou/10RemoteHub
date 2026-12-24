//! Schema v2 configuration model, strict validation, atomic storage, and lossless 0.3.x migration.
//!
//! Ablations vs v0.3.x:
//! - No runtime `is_fixed_model` special-casing anywhere (migrated into regular photo remotes).
//! - No runtime legacy `app` action kind (migrated automatically to `toggle_app`).
//! - Plain-language `VoicePreset` and `MicSource` replace stacked low-level voice flags in UI.

use crate::nine_key::validate_bindings;
use crate::protocols::{
    HID_MSBC_VOICE_KEY_USAGE, RECEIVER_0416_0602, VoiceProtocolId, is_usb_0416_receiver,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;
use uuid::Uuid;

pub const SCHEMA_VERSION: u32 = 2;
pub const BACKUP_FORMAT_V1: &str = "10remotehub.backup.v1";
pub const RECEIVER_0416_VOICE_TRIGGER: &str = "hid:7:62";
pub const MAX_REMOTES: usize = 24;
pub const MAX_PROFILES: usize = 24;
pub const MAX_CONNECTIONS: usize = 8;
pub const MAX_UNITS: usize = 16;
pub const MAX_BUTTONS: usize = 128;
pub const MAX_EXTRA_TRIGGERS: usize = 15;
pub const MAX_APP_LAYERS: usize = 32;
pub const GRID_SIZE: usize = 9;
pub const MAX_MACRO_STEPS: usize = 8;
pub const MAX_MACRO_DELAY_MS: u32 = 10_000;
pub const DEFAULT_MACRO_DELAY_MS: u32 = 120;
pub const MAX_TEXT_LENGTH: usize = 10_000;
pub const MAX_SHORTCUT_NAME_LENGTH: usize = 120;
pub const MAX_MENU_PATH_DEPTH: usize = 12;
pub const MAX_CONFIG_FILE_BYTES: u64 = 30_000_000;

/// Generic modifiers (sent as the left key) and their explicit right-hand variants, so a trigger
/// recorded on e.g. right Option reaches input methods that only listen to that side.
pub const MODIFIERS: [&str; 8] = ["ctrl", "alt", "shift", "cmd", "rctrl", "ralt", "rshift", "rcmd"];
pub const SPECIAL_KEYS: &[&str] = &[
    "enter",
    "esc",
    "tab",
    "space",
    "backspace",
    "caps_lock",
    "delete",
    "insert",
    "home",
    "end",
    "pageup",
    "pagedown",
    "up",
    "down",
    "left",
    "right",
    "print_screen",
    "scroll_lock",
    "pause",
    "menu",
    "num_lock",
    "num_div",
    "num_mul",
    "num_sub",
    "num_add",
    "num_enter",
    "num_dec",
    "num_0",
    "num_1",
    "num_2",
    "num_3",
    "num_4",
    "num_5",
    "num_6",
    "num_7",
    "num_8",
    "num_9",
];

/// Maximum number of unique keys allowed in a single chord (covers full 104/108-key selection).
pub const MAX_CHORD_KEYS: usize = 128;

pub const KEY_ROLES: [&str; 19] = [
    "up", "down", "left", "right", "ok", "back", "0", "1", "2", "3", "4", "5", "6", "7", "8", "9",
    "star", "hash", "voice",
];

pub const SELF_APP_IDS: [&str; 5] = [
    "org.remotehub.desktop",
    "exe:10remotehub.exe",
    "exe:remotehub.exe",
    "exe:10remotehub",
    "exe:remotehub",
];

pub const BLOCKED_UI_ROLES: [&str; 8] = [
    "AXSheet",
    "AXDialog",
    "AXMenu",
    "AXMenuItem",
    "AXMenuBar",
    "AXSecureTextField",
    "AXApplication",
    "AXWindow",
];

pub const COMMON_ACTIONS: [(&str, &str); 54] = [
    ("copy", "复制"),
    ("paste", "粘贴"),
    ("cut", "剪切"),
    ("undo", "撤销"),
    ("select_all", "全选"),
    ("find", "页面内查找"),
    ("save", "保存"),
    ("switch_app", "切换应用"),
    ("app_switcher", "显示所有应用并选择"),
    ("overview", "展示所有窗口"),
    ("screenshot", "截图"),
    ("next_tab", "下个标签页"),
    ("previous_app", "反向切换应用"),
    ("previous_tab", "上个标签页"),
    ("next_window", "应用下一窗口"),
    ("previous_window", "应用上一窗口"),
    ("dock", "聚焦 Dock"),
    ("system_search", "打开系统搜索"),
    ("system_settings", "打开系统设置"),
    ("show_desktop", "显示桌面"),
    ("scroll_up", "向上滚动"),
    ("scroll_down", "向下滚动"),
    ("page_up", "向上翻页"),
    ("page_down", "向下翻页"),
    ("volume_up", "音量 +"),
    ("volume_down", "音量 −"),
    ("mute", "静音"),
    ("play_pause", "播放 / 暂停"),
    ("previous_track", "上一首"),
    ("next_track", "下一首"),
    ("lock_screen", "锁屏"),
    ("fullscreen", "全屏"),
    ("hide_current_app", "隐藏当前应用"),
    // macOS symbolic hotkey additions
    ("app_overview", "展示当前应用窗口"),
    ("space_left", "切换到左侧桌面"),
    ("space_right", "切换到右侧桌面"),
    ("menu_bar", "聚焦菜单栏"),
    ("status_menu", "聚焦状态菜单"),
    ("toggle_dock", "显示 / 隐藏 Dock"),
    ("previous_input", "切换到上一输入法"),
    ("next_input", "切换到下一输入法"),
    ("finder_search", "在 Finder 中搜索"),
    ("focus_next_window", "聚焦下一个活跃窗口"),
    ("focus_toolbar", "聚焦窗口工具栏"),
    ("focus_floating", "聚焦浮动窗口"),
    ("screenshot_region", "区域截图"),
    ("screenshot_full", "全屏截图"),
    ("screenshot_region_clipboard", "区域截图到剪贴板"),
    ("screenshot_full_clipboard", "全屏截图到剪贴板"),
    // Windows-specific actions
    ("file_explorer", "打开文件资源管理器"),
    ("clipboard_history", "剪贴板历史"),
    ("win_input_switch", "切换输入法"),
    ("win_desktop_left", "切换到左侧虚拟桌面"),
    ("win_desktop_right", "切换到右侧虚拟桌面"),
];

pub const EXTRA_WIN_COMMON_ACTIONS: [(&str, &str); 4] = [
    ("snap_left", "窗口靠左分屏"),
    ("snap_right", "窗口靠右分屏"),
    ("maximize_window", "最大化当前窗口"),
    ("task_manager", "打开任务管理器"),
];

pub fn all_common_actions() -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::with_capacity(COMMON_ACTIONS.len() + EXTRA_WIN_COMMON_ACTIONS.len());
    out.extend_from_slice(&COMMON_ACTIONS);
    out.extend_from_slice(&EXTRA_WIN_COMMON_ACTIONS);
    out
}

pub fn is_valid_common_target(target: &str) -> bool {
    COMMON_ACTIONS.iter().any(|(k, _)| *k == target)
        || EXTRA_WIN_COMMON_ACTIONS.iter().any(|(k, _)| *k == target)
}

#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum ModelError {
    #[error("{0}")]
    Validation(String),
    #[error("configuration I/O error: {0}")]
    Io(String),
    #[error("configuration JSON error: {0}")]
    Json(String),
}

pub fn is_valid_key_token(token: &str) -> bool {
    if MODIFIERS.contains(&token) || SPECIAL_KEYS.contains(&token) {
        return true;
    }
    if token.len() == 1 {
        let b = token.as_bytes()[0];
        return matches!(
            b,
            b'a'..=b'z'
                | b'0'..=b'9'
                | b'-'
                | b'='
                | b'['
                | b']'
                | b'\\'
                | b';'
                | b'\''
                | b','
                | b'.'
                | b'/'
                | b'`'
        );
    }
    if let Some(rest) = token.strip_prefix('f') {
        if let Ok(n) = rest.parse::<u8>() {
            return (1..=24).contains(&n);
        }
    }
    false
}

pub fn validate_keys(
    keys: &[String],
    _allow_modifier_only: bool,
    platform: Option<&str>,
) -> Result<(), ModelError> {
    if keys.is_empty() || keys.len() > MAX_CHORD_KEYS {
        return Err(ModelError::Validation("请选择一个按键或组合键".to_string()));
    }
    let mut unique = BTreeSet::new();
    for k in keys {
        if !unique.insert(k.as_str()) || !is_valid_key_token(k) {
            return Err(ModelError::Validation(
                "组合键包含重复或不支持的按键".to_string(),
            ));
        }
    }
    if (platform == Some("macos") || platform == Some("darwin"))
        && keys
            .iter()
            .any(|k| matches!(k.as_str(), "f21" | "f22" | "f23" | "f24" | "print_screen"))
    {
        return Err(ModelError::Validation(
            "macOS 不支持这个按键，请选择 F1–F20 或其他按键".to_string(),
        ));
    }
    Ok(())
}

pub fn normalize_app_layer_id(app_id: &str) -> String {
    let raw = app_id.trim();
    if raw.is_empty() {
        return String::new();
    }
    if raw.len() >= 4 && raw[..4].eq_ignore_ascii_case("exe:") {
        let rest = raw[4..].trim().to_ascii_lowercase();
        if rest.is_empty() {
            String::new()
        } else {
            format!("exe:{rest}")
        }
    } else {
        raw.to_string()
    }
}

pub fn validate_app_layer_id(app_id: &str) -> Result<String, ModelError> {
    if app_id.contains('/') || app_id.contains('\\') || app_id.contains('\0') {
        return Err(ModelError::Validation("应用标识不能包含路径".to_string()));
    }
    let norm = normalize_app_layer_id(app_id);
    if norm.is_empty() {
        return Err(ModelError::Validation("应用标识格式无效".to_string()));
    }
    let rest = norm.strip_prefix("exe:").unwrap_or(&norm);
    if rest.is_empty()
        || rest.contains(':')
        || rest == "."
        || rest == ".."
        || rest.ends_with('.')
    {
        return Err(ModelError::Validation("应用标识格式无效".to_string()));
    }
    let valid_chars = if norm.starts_with("exe:") {
        rest.len() <= 181
            && rest.as_bytes()[0].is_ascii_alphanumeric()
            && rest.bytes().all(|b| {
                b.is_ascii_lowercase()
                    || b.is_ascii_digit()
                    || matches!(b, b'.' | b'_' | b' ' | b'(' | b')' | b'+' | b'-')
            })
    } else {
        (2..=200).contains(&rest.len())
            && rest.as_bytes()[0].is_ascii_alphanumeric()
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    };
    if !valid_chars {
        return Err(ModelError::Validation("应用标识格式无效".to_string()));
    }
    let lower = norm.to_ascii_lowercase();
    if SELF_APP_IDS.iter().any(|s| *s == lower) {
        return Err(ModelError::Validation(
            "不能为当前遥控器软件自身创建应用层".to_string(),
        ));
    }
    Ok(norm)
}

fn is_valid_trigger_code(code: &str) -> bool {
    if let Some(rest) = code.strip_prefix("hid:") {
        let mut parts = rest.split(':');
        let (Some(page), Some(usage), None) = (parts.next(), parts.next(), parts.next()) else {
            return false;
        };
        return matches!(page, "7" | "9" | "12")
            && (1..=5).contains(&usage.len())
            && usage.bytes().all(|b| b.is_ascii_digit());
    }
    if let Some(rest) = code.strip_prefix("win:") {
        let mut parts = rest.split(':');
        let (Some(vk), Some(flags), None) = (parts.next(), parts.next(), parts.next()) else {
            return false;
        };
        return (1..=5).contains(&vk.len())
            && vk.bytes().all(|b| b.is_ascii_digit())
            && matches!(flags, "0" | "2" | "4" | "6");
    }
    if let Some(rest) = code.strip_prefix("ev:") {
        return (1..=5).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_digit());
    }
    // ATV Voice key heard over the computer's own Bluetooth.
    if code == "atv:voice" {
        return true;
    }
    // Keys the 补键组件 recovers (`recovered_keys::KeyRecovery`): `<btle|gatt>:<channel hex>:<payload hex>`.
    if let Some(rest) = code.strip_prefix("btle:").or_else(|| code.strip_prefix("gatt:")) {
        let lower_hex = |s: &str| s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        let mut parts = rest.split(':');
        let (Some(channel), Some(payload), None) = (parts.next(), parts.next(), parts.next()) else {
            return false;
        };
        return (1..=4).contains(&channel.len())
            && lower_hex(channel)
            && (2..=32).contains(&payload.len())
            && payload.len() % 2 == 0
            && lower_hex(payload);
    }
    false
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HoldMode {
    Hold,
    Latch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseAction {
    Left,
    LeftDouble,
    Right,
    Middle,
}

impl MouseAction {
    pub fn is_single_button(self) -> bool {
        matches!(self, Self::Left | Self::Right | Self::Middle)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiElementOp {
    Press,
    Focus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct UiElementSpec {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub app_name: String,
    pub role: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    pub signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AppMenuSpec {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub app_name: String,
    pub path: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct NineKeySpec {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bindings: BTreeMap<String, String>,
}

/// Required control slots for Mouse Move Mode (`up`, `down`, `left`, `right`, `ok`).
pub const MOUSE_MOVE_REQUIRED_SLOTS: &[&str] = &["up", "down", "left", "right", "ok"];
/// All valid slots for Mouse Move Mode (5 required controls + optional `back` exit key).
pub const MOUSE_MOVE_ALL_SLOTS: &[&str] = &["up", "down", "left", "right", "ok", "back"];

/// Key bindings for Mouse Move Mode (`slot` -> `button.id`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MouseMoveSpec {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bindings: BTreeMap<String, String>,
}

pub fn validate_mouse_move_bindings(
    bindings: &BTreeMap<String, String>,
    opener_id: Option<&str>,
) -> Result<(), ModelError> {
    let mut used_ids = BTreeSet::new();
    for (slot, btn_id) in bindings {
        if !MOUSE_MOVE_ALL_SLOTS.contains(&slot.as_str()) {
            return Err(ModelError::Validation(format!(
                "鼠标移动模式键位名称无效：{slot}"
            )));
        }
        let id = btn_id.trim();
        if id.is_empty() || id.len() > 120 || id.contains('\0') {
            return Err(ModelError::Validation(
                "鼠标移动模式绑定的按键标识无效".to_string(),
            ));
        }
        if !used_ids.insert(id) {
            return Err(ModelError::Validation(
                "鼠标移动模式的同一颗按键不能重复绑定多个控制位".to_string(),
            ));
        }
        if let Some(oid) = opener_id {
            if MOUSE_MOVE_REQUIRED_SLOTS.contains(&slot.as_str()) && id == oid {
                return Err(ModelError::Validation(
                    "打开鼠标移动模式的按键不能同时作为方向键或确定键，否则无法退出".to_string(),
                ));
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridCell {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub action: Action,
}

impl GridCell {
    pub fn validate(&self, platform: Option<&str>) -> Result<(), ModelError> {
        if self.title.chars().count() > 60 || self.title.contains('\0') {
            return Err(ModelError::Validation("格位名称应为 0–60 字".to_string()));
        }
        if matches!(
            self.action,
            Action::Grid { .. }
                | Action::CheatSheet
                | Action::NineKey { .. }
                | Action::MouseMove { .. }
                | Action::Hold { .. }
                | Action::Voice
                | Action::RepeatSingle
                | Action::HoldSingle
        ) {
            return Err(ModelError::Validation("九宫格格位不支持此动作类型".to_string()));
        }
        if let Action::Common { target } = &self.action {
            if target == "app_switcher" {
                return Err(ModelError::Validation("九宫格格位不支持此常见操作".to_string()));
            }
        }
        self.action.validate(platform)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroStep {
    pub action: Action,
    #[serde(default = "default_macro_delay")]
    pub delay_ms: u32,
}

fn default_macro_delay() -> u32 {
    DEFAULT_MACRO_DELAY_MS
}

impl MacroStep {
    pub fn validate(&self, platform: Option<&str>) -> Result<(), ModelError> {
        if matches!(
            self.action,
            Action::None
                | Action::Macro { .. }
                | Action::Grid { .. }
                | Action::CheatSheet
                | Action::NineKey { .. }
                | Action::MouseMove { .. }
                | Action::Hold { .. }
                | Action::Voice
                | Action::CycleProfile
                | Action::RepeatSingle
                | Action::HoldSingle
        ) {
            return Err(ModelError::Validation("动作链步骤不支持此动作类型".to_string()));
        }
        if let Action::Common { target } = &self.action {
            if target == "app_switcher" {
                return Err(ModelError::Validation("动作链步骤不支持此常见操作".to_string()));
            }
        }
        if self.delay_ms > MAX_MACRO_DELAY_MS {
            return Err(ModelError::Validation(format!(
                "步骤等待时间应为 0–{MAX_MACRO_DELAY_MS} 毫秒"
            )));
        }
        self.action.validate(platform)
    }
}

/// Strongly-typed action union. Legacy `"kind": "app"` is automatically upgraded
/// to `Action::ToggleApp` on deserialization/migration so zero dead branches exist at runtime.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Action {
    #[default]
    None,
    Shortcut {
        keys: Vec<String>,
    },
    Common {
        target: String,
    },
    Hold {
        keys: Vec<String>,
        target: HoldMode,
    },
    ToggleApp {
        target: String,
    },
    File {
        target: String,
        application: String,
    },
    MinimizeWindow,
    CloseWindow,
    QuitApp,
    Voice,
    Text {
        text: String,
        enter: bool,
    },
    Grid {
        target: String,
        cells: Vec<GridCell>,
    },
    NineKey {
        spec: NineKeySpec,
    },
    CheatSheet,
    Macro {
        target: String,
        steps: Vec<MacroStep>,
    },
    CycleProfile,
    UiElement {
        application: String,
        target: UiElementOp,
        spec: UiElementSpec,
    },
    AppMenu {
        application: String,
        spec: AppMenuSpec,
    },
    Mouse {
        target: MouseAction,
    },
    /// Toggle keyboard/D-pad mouse cursor movement mode (`up`/`down`/`left`/`right`/`ok`, optional `back`).
    MouseMove {
        spec: MouseMoveSpec,
    },
    MacShortcut {
        target: String,
    },
    /// Long-press mode that continuously repeats this button's single-tap action while held.
    RepeatSingle,
    /// Long-press mode that keeps this button's single-tap shortcut pressed until release,
    /// like holding a real key (e.g. hold → to fast-forward a video).
    HoldSingle,
}

impl Action {
    pub fn kind_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Shortcut { .. } => "shortcut",
            Self::Common { .. } => "common",
            Self::Hold { .. } => "hold",
            Self::ToggleApp { .. } => "toggle_app",
            Self::File { .. } => "file",
            Self::MinimizeWindow => "minimize_window",
            Self::CloseWindow => "close_window",
            Self::QuitApp => "quit_app",
            Self::Voice => "voice",
            Self::Text { .. } => "text",
            Self::Grid { .. } => "grid",
            Self::NineKey { .. } => "nine_key",
            Self::CheatSheet => "cheat_sheet",
            Self::Macro { .. } => "macro",
            Self::CycleProfile => "cycle_profile",
            Self::UiElement { .. } => "ui_element",
            Self::AppMenu { .. } => "app_menu",
            Self::Mouse { .. } => "mouse",
            Self::MouseMove { .. } => "mouse_move",
            Self::MacShortcut { .. } => "mac_shortcut",
            Self::RepeatSingle => "repeat_single",
            Self::HoldSingle => "hold_single",
        }
    }

    pub fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    pub fn validate(&self, platform: Option<&str>) -> Result<(), ModelError> {
        match self {
            Self::None
            | Self::MinimizeWindow
            | Self::CloseWindow
            | Self::QuitApp
            | Self::Voice
            | Self::CheatSheet
            | Self::CycleProfile
            | Self::RepeatSingle
            | Self::HoldSingle => Ok(()),
            Self::Shortcut { keys } => validate_keys(keys, false, platform),
            Self::Common { target } => {
                if !is_valid_common_target(target) {
                    return Err(ModelError::Validation("请选择常见操作".to_string()));
                }
                Ok(())
            }
            Self::Hold { keys, .. } => {
                if keys.len() != 1 || !MODIFIERS.contains(&keys[0].as_str()) {
                    return Err(ModelError::Validation("只能选择一个修饰键".to_string()));
                }
                validate_keys(keys, true, platform)
            }
            Self::ToggleApp { target } => {
                if target.is_empty() || target.contains('\0') {
                    return Err(ModelError::Validation("请选择应用或文件".to_string()));
                }
                Ok(())
            }
            Self::File {
                target,
                application,
            } => {
                if target.is_empty() || target.contains('\0') {
                    return Err(ModelError::Validation("请选择应用或文件".to_string()));
                }
                if application.contains('\0') {
                    return Err(ModelError::Validation("打开方式无效".to_string()));
                }
                Ok(())
            }
            Self::Text { text, .. } => {
                let len = text.chars().count();
                if len == 0 || len > MAX_TEXT_LENGTH {
                    return Err(ModelError::Validation("请输入 1–10000 个字符".to_string()));
                }
                if text
                    .chars()
                    .any(|c| (c as u32) < 32 && !matches!(c, '\n' | '\r' | '\t'))
                {
                    return Err(ModelError::Validation(
                        "文本包含不支持的控制字符".to_string(),
                    ));
                }
                Ok(())
            }
            Self::Grid { target, cells } => {
                if target.chars().count() > 60 || target.contains('\0') {
                    return Err(ModelError::Validation("面板名称应为 0–60 字".to_string()));
                }
                if cells.len() != GRID_SIZE {
                    return Err(ModelError::Validation(format!(
                        "九宫格面板必须包含 {GRID_SIZE} 个格位"
                    )));
                }
                for cell in cells {
                    cell.validate(platform)?;
                }
                if cells.iter().all(|c| c.action.is_none()) {
                    return Err(ModelError::Validation("请至少为一个格位设置动作".to_string()));
                }
                Ok(())
            }
            Self::NineKey { spec } => {
                validate_bindings(&spec.bindings).map_err(|e| ModelError::Validation(e.to_string()))
            }
            Self::Macro { target, steps } => {
                if target.chars().count() > 60 || target.contains('\0') {
                    return Err(ModelError::Validation("动作链名称应为 0–60 字".to_string()));
                }
                if steps.is_empty() || steps.len() > MAX_MACRO_STEPS {
                    return Err(ModelError::Validation(format!(
                        "动作链需包含 1–{MAX_MACRO_STEPS} 个步骤"
                    )));
                }
                for step in steps {
                    step.validate(platform)?;
                }
                Ok(())
            }
            Self::UiElement {
                application, spec, ..
            } => {
                validate_app_layer_id(application)?;
                let role = &spec.role;
                let valid_role = role.starts_with("AX")
                    && (4..=42).contains(&role.len())
                    && role[2..].bytes().all(|b| b.is_ascii_alphabetic())
                    && !BLOCKED_UI_ROLES.contains(&role.as_str());
                if !valid_role {
                    return Err(ModelError::Validation("不支持的界面控件类型".to_string()));
                }
                if spec.signature.len() != 64
                    || !spec
                        .signature
                        .bytes()
                        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                {
                    return Err(ModelError::Validation("界面控件定位指纹无效".to_string()));
                }
                if spec.app_name.chars().count() > 100
                    || spec.app_name.contains('\0')
                    || spec.label.chars().count() > 80
                    || spec.label.contains('\0')
                {
                    return Err(ModelError::Validation("界面控件名称无效".to_string()));
                }
                Ok(())
            }
            Self::AppMenu { application, spec } => {
                if !application.is_empty() {
                    validate_app_layer_id(application)?;
                }
                if !(2..=MAX_MENU_PATH_DEPTH).contains(&spec.path.len())
                    || spec.path.iter().any(|p| {
                        let t = p.trim();
                        t.is_empty() || t.chars().count() > 80 || p.contains('\0')
                    })
                {
                    return Err(ModelError::Validation("应用菜单路径无效".to_string()));
                }
                if spec.app_name.chars().count() > 100 || spec.app_name.contains('\0') {
                    return Err(ModelError::Validation("应用名称无效".to_string()));
                }
                Ok(())
            }
            Self::Mouse { .. } => Ok(()),
            Self::MouseMove { spec } => validate_mouse_move_bindings(&spec.bindings, None),
            Self::MacShortcut { target } => {
                if target.trim().is_empty()
                    || target.chars().count() > MAX_SHORTCUT_NAME_LENGTH
                    || target.chars().any(|c| (c as u32) < 32)
                {
                    return Err(ModelError::Validation(
                        "请输入 1–120 字的快捷指令名称".to_string(),
                    ));
                }
                Ok(())
            }
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAction {
    #[serde(default = "default_none_kind")]
    kind: String,
    #[serde(default)]
    keys: Vec<String>,
    #[serde(default)]
    target: String,
    #[serde(default)]
    application: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    cells: Vec<GridCell>,
    #[serde(default)]
    steps: Vec<MacroStep>,
    #[serde(default)]
    enter: bool,
    #[serde(default)]
    spec: Value,
}

fn default_none_kind() -> String {
    "none".to_string()
}

fn spec_is_empty(v: &Value) -> bool {
    matches!(v, Value::Null) || matches!(v, Value::Object(m) if m.is_empty())
}

impl Serialize for Action {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = Map::new();
        map.insert("kind".into(), Value::String(self.kind_str().into()));
        match self {
            Self::None
            | Self::MinimizeWindow
            | Self::CloseWindow
            | Self::QuitApp
            | Self::Voice
            | Self::CheatSheet
            | Self::CycleProfile
            | Self::RepeatSingle
            | Self::HoldSingle => {}
            Self::Shortcut { keys } => {
                map.insert("keys".into(), serde_json::to_value(keys).unwrap());
            }
            Self::Common { target }
            | Self::ToggleApp { target }
            | Self::MacShortcut { target } => {
                map.insert("target".into(), Value::String(target.clone()));
            }
            Self::Hold { keys, target } => {
                map.insert("keys".into(), serde_json::to_value(keys).unwrap());
                map.insert("target".into(), serde_json::to_value(target).unwrap());
            }
            Self::File {
                target,
                application,
            } => {
                map.insert("target".into(), Value::String(target.clone()));
                if !application.is_empty() {
                    map.insert("application".into(), Value::String(application.clone()));
                }
            }
            Self::Text { text, enter } => {
                map.insert("text".into(), Value::String(text.clone()));
                if *enter {
                    map.insert("enter".into(), Value::Bool(true));
                }
            }
            Self::Grid { target, cells } => {
                if !target.is_empty() {
                    map.insert("target".into(), Value::String(target.clone()));
                }
                map.insert("cells".into(), serde_json::to_value(cells).unwrap());
            }
            Self::NineKey { spec } => {
                if !spec.bindings.is_empty() {
                    map.insert("spec".into(), serde_json::to_value(spec).unwrap());
                }
            }
            Self::MouseMove { spec } => {
                if !spec.bindings.is_empty() {
                    map.insert("spec".into(), serde_json::to_value(spec).unwrap());
                }
            }
            Self::Macro { target, steps } => {
                if !target.is_empty() {
                    map.insert("target".into(), Value::String(target.clone()));
                }
                map.insert("steps".into(), serde_json::to_value(steps).unwrap());
            }
            Self::UiElement {
                application,
                target,
                spec,
            } => {
                map.insert("application".into(), Value::String(application.clone()));
                map.insert("target".into(), serde_json::to_value(target).unwrap());
                map.insert("spec".into(), serde_json::to_value(spec).unwrap());
            }
            Self::AppMenu { application, spec } => {
                if !application.is_empty() {
                    map.insert("application".into(), Value::String(application.clone()));
                }
                map.insert("spec".into(), serde_json::to_value(spec).unwrap());
            }
            Self::Mouse { target } => {
                map.insert("target".into(), serde_json::to_value(target).unwrap());
            }
        }
        Value::Object(map).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Action {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawAction::deserialize(deserializer)?;
        let err = serde::de::Error::custom;
        if raw.enter && raw.kind != "text" {
            return Err(err("只有输入文本支持自动回车"));
        }
        if !matches!(
            raw.kind.as_str(),
            "ui_element" | "app_menu" | "nine_key" | "mouse_move"
        ) && !spec_is_empty(&raw.spec)
        {
            return Err(err("当前动作类型包含多余配置"));
        }
        if raw.kind != "grid" && !raw.cells.is_empty() {
            return Err(err("非九宫格动作不能包含格位数据"));
        }
        if raw.kind != "macro" && !raw.steps.is_empty() {
            return Err(err("非动作链不能包含步骤数据"));
        }

        match raw.kind.as_str() {
            "none" => Ok(Self::None),
            "shortcut" => Ok(Self::Shortcut { keys: raw.keys }),
            "common" => Ok(Self::Common { target: raw.target }),
            "hold" => {
                let target = match raw.target.as_str() {
                    "hold" => HoldMode::Hold,
                    "latch" => HoldMode::Latch,
                    _ => return Err(err("修饰键保持方式无效")),
                };
                Ok(Self::Hold {
                    keys: raw.keys,
                    target,
                })
            }
            // Legacy "app" automatically upgrades to ToggleApp.
            "toggle_app" | "app" => Ok(Self::ToggleApp { target: raw.target }),
            "file" => Ok(Self::File {
                target: raw.target,
                application: raw.application,
            }),
            "minimize_window" => Ok(Self::MinimizeWindow),
            "close_window" => Ok(Self::CloseWindow),
            "quit_app" => Ok(Self::QuitApp),
            "voice" => Ok(Self::Voice),
            "text" => Ok(Self::Text {
                text: raw.text,
                enter: raw.enter,
            }),
            "grid" => {
                if !raw.keys.is_empty() || !raw.application.is_empty() || !raw.text.is_empty() {
                    return Err(err("九宫格动作包含多余字段"));
                }
                Ok(Self::Grid {
                    target: raw.target,
                    cells: raw.cells,
                })
            }
            "nine_key" => {
                if !raw.keys.is_empty()
                    || !raw.target.is_empty()
                    || !raw.application.is_empty()
                    || !raw.text.is_empty()
                {
                    return Err(err("九键输入动作包含多余字段"));
                }
                let spec: NineKeySpec = if spec_is_empty(&raw.spec) {
                    NineKeySpec::default()
                } else {
                    serde_json::from_value(raw.spec).map_err(serde::de::Error::custom)?
                };
                Ok(Self::NineKey { spec })
            }
            "mouse_move" => {
                if !raw.keys.is_empty()
                    || !raw.target.is_empty()
                    || !raw.application.is_empty()
                    || !raw.text.is_empty()
                {
                    return Err(err("鼠标移动模式动作包含多余字段"));
                }
                let spec: MouseMoveSpec = if spec_is_empty(&raw.spec) {
                    MouseMoveSpec::default()
                } else {
                    serde_json::from_value(raw.spec).map_err(serde::de::Error::custom)?
                };
                Ok(Self::MouseMove { spec })
            }
            "cheat_sheet" => Ok(Self::CheatSheet),
            "macro" => {
                if !raw.keys.is_empty() || !raw.application.is_empty() || !raw.text.is_empty() {
                    return Err(err("动作链包含多余字段"));
                }
                Ok(Self::Macro {
                    target: raw.target,
                    steps: raw.steps,
                })
            }
            "cycle_profile" => {
                if !raw.keys.is_empty()
                    || !raw.target.is_empty()
                    || !raw.application.is_empty()
                    || !raw.text.is_empty()
                {
                    return Err(err("切换配置方案动作包含多余字段"));
                }
                Ok(Self::CycleProfile)
            }
            "ui_element" => {
                if !raw.keys.is_empty() || !raw.text.is_empty() {
                    return Err(err("界面控件动作包含多余字段"));
                }
                let target = match raw.target.as_str() {
                    "press" => UiElementOp::Press,
                    "focus" => UiElementOp::Focus,
                    _ => return Err(err("界面控件操作方式无效")),
                };
                let spec: UiElementSpec =
                    serde_json::from_value(raw.spec).map_err(serde::de::Error::custom)?;
                Ok(Self::UiElement {
                    application: raw.application,
                    target,
                    spec,
                })
            }
            "app_menu" => {
                if !raw.keys.is_empty() || !raw.target.is_empty() || !raw.text.is_empty() {
                    return Err(err("应用菜单动作包含多余字段"));
                }
                let spec: AppMenuSpec =
                    serde_json::from_value(raw.spec).map_err(serde::de::Error::custom)?;
                Ok(Self::AppMenu {
                    application: raw.application,
                    spec,
                })
            }
            "mouse" => {
                if !raw.keys.is_empty() || !raw.application.is_empty() || !raw.text.is_empty() {
                    return Err(err("鼠标动作包含多余字段"));
                }
                let target = match raw.target.as_str() {
                    "left" => MouseAction::Left,
                    "left_double" => MouseAction::LeftDouble,
                    "right" => MouseAction::Right,
                    "middle" => MouseAction::Middle,
                    _ => return Err(err("不支持的鼠标动作")),
                };
                Ok(Self::Mouse { target })
            }
            "mac_shortcut" => {
                if !raw.keys.is_empty() || !raw.application.is_empty() || !raw.text.is_empty() {
                    return Err(err("快捷指令动作包含多余字段"));
                }
                Ok(Self::MacShortcut { target: raw.target })
            }
            "repeat_single" => {
                if !raw.keys.is_empty()
                    || !raw.target.is_empty()
                    || !raw.application.is_empty()
                    || !raw.text.is_empty()
                {
                    return Err(err("连发单击动作包含多余字段"));
                }
                Ok(Self::RepeatSingle)
            }
            "hold_single" => {
                if !raw.keys.is_empty()
                    || !raw.target.is_empty()
                    || !raw.application.is_empty()
                    || !raw.text.is_empty()
                {
                    return Err(err("按住不放动作包含多余字段"));
                }
                Ok(Self::HoldSingle)
            }
            _ => Err(err("未知动作类型")),
        }
    }
}

// ---------------------------------------------------------------------------
// Voice Presets & Simplified Settings
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MicSource {
    #[default]
    Disabled,
    Computer,
    Remote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VoicePreset {
    #[default]
    SystemDictation,
    #[serde(rename = "wechat", alias = "we_chat")]
    WeChat,
    Doubao,
    #[serde(rename = "iflytek", alias = "i_flytek")]
    IFlytek,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TriggerMode {
    #[default]
    Hold,
    Toggle,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RecordMode {
    #[default]
    Hold,
    Toggle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputRouting {
    #[default]
    Auto,
    Fixed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceConfig {
    #[serde(default)]
    pub mic_source: MicSource,
    #[serde(default)]
    pub preset: VoicePreset,
    #[serde(default = "default_voice_keys")]
    pub trigger_keys: Vec<String>,
    #[serde(default)]
    pub trigger_mode: TriggerMode,
    #[serde(default)]
    pub record_mode: RecordMode,
    #[serde(default)]
    pub input_routing: InputRouting,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output_device: String,
    #[serde(default = "default_gain")]
    pub gain_db: f32,
    #[serde(default)]
    pub auto_focus: bool,
    #[serde(default = "default_true")]
    pub app_layers_enabled: bool,
}

fn default_voice_keys() -> Vec<String> {
    vec!["alt".to_string()]
}

fn default_gain() -> f32 {
    12.0
}

fn default_true() -> bool {
    true
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            mic_source: MicSource::Disabled,
            preset: VoicePreset::SystemDictation,
            trigger_keys: default_voice_keys(),
            trigger_mode: TriggerMode::Hold,
            record_mode: RecordMode::Hold,
            input_routing: InputRouting::Auto,
            output_device: String::new(),
            gain_db: default_gain(),
            auto_focus: false,
            app_layers_enabled: true,
        }
    }
}

/// Decode a V0.3.2 base64-encoded Qt audio device ID (from `controller_voice.py:207`) into a
/// readable UTF-8 endpoint/UID string when valid, while leaving plain device names intact.
pub fn decode_legacy_v03_output_device(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(decoded) = try_decode_base64_utf8_device_id(trimmed) {
        return decoded;
    }
    trimmed.to_string()
}

fn try_decode_base64_utf8_device_id(input: &str) -> Option<String> {
    if input.len() < 8
        || input.len() % 4 != 0
        || input.contains(' ')
        || input.contains('{')
        || input.contains('(')
    {
        return None;
    }
    let b64_val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for (ci, chunk) in bytes.chunks_exact(4).enumerate() {
        let is_last = ci + 1 == bytes.len() / 4;
        let a = b64_val(chunk[0])?;
        let b = b64_val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] == b'=' {
            if !is_last || chunk[3] != b'=' {
                return None;
            }
            break;
        }
        let c = b64_val(chunk[2])?;
        out.push((b << 4) | (c >> 2));
        if chunk[3] == b'=' {
            if !is_last {
                return None;
            }
            break;
        }
        let d = b64_val(chunk[3])?;
        out.push((c << 6) | d);
    }
    // Strip optional trailing NUL byte Qt sometimes appends on Windows WASAPI IDs
    while out.last() == Some(&0) {
        out.pop();
    }
    let s = std::str::from_utf8(&out).ok()?.trim();
    if s.is_empty() || s.chars().any(|c| c.is_control()) {
        return None;
    }
    // Accept decoded value if it clearly represents a platform audio device ID/name
    // (Windows WASAPI `{0.0.0...}`, macOS CoreAudio UID with `:`/`_`/`-`, Pulse/PipeWire sink, or padded base64).
    let looks_like_device_id = s.starts_with('{')
        || s.contains("}.{")
        || s.contains(':')
        || s.contains('.')
        || s.contains('_')
        || s.contains('-')
        || s.contains(' ')
        || input.ends_with('=');
    if looks_like_device_id {
        Some(s.to_string())
    } else {
        None
    }
}

impl VoiceConfig {
    pub fn validate(&self, platform: Option<&str>) -> Result<(), ModelError> {
        if !(0.0..=24.0).contains(&self.gain_db) || !self.gain_db.is_finite() {
            return Err(ModelError::Validation("语音增益无效".to_string()));
        }
        validate_keys(&self.trigger_keys, true, platform)
    }

    pub fn from_v03_map(map: &Map<String, Value>) -> Self {
        let mut cfg = Self::default();
        if let Some(src) = map.get("voice_source").and_then(Value::as_str) {
            cfg.mic_source = match src {
                "remote" => MicSource::Remote,
                "trigger" => MicSource::Computer,
                _ => MicSource::Disabled,
            };
        }
        if let Some(keys) = map.get("voice_keys").and_then(Value::as_str) {
            let parsed: Vec<String> = keys
                .split('+')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !parsed.is_empty() {
                cfg.trigger_keys = parsed;
            }
        }
        if let Some(mode) = map.get("voice_mode").and_then(Value::as_str) {
            cfg.trigger_mode = match mode {
                "toggle" => TriggerMode::Toggle,
                "manual" => TriggerMode::Manual,
                _ => TriggerMode::Hold,
            };
        }
        if let Some(rm) = map.get("record_mode").and_then(Value::as_str) {
            cfg.record_mode = match rm {
                "toggle" => RecordMode::Toggle,
                _ => RecordMode::Hold,
            };
        }
        if let Some(ir) = map.get("input_routing").and_then(Value::as_str) {
            cfg.input_routing = match ir {
                "fixed" => InputRouting::Fixed,
                _ => InputRouting::Auto,
            };
        }
        if let Some(out) = map.get("output").and_then(Value::as_str) {
            cfg.output_device = decode_legacy_v03_output_device(out);
        }
        if let Some(g) = map.get("gain").and_then(Value::as_f64) {
            cfg.gain_db = g as f32;
        }
        if let Some(af) = map.get("voice_auto_focus").and_then(Value::as_bool) {
            cfg.auto_focus = af;
        }
        if let Some(al) = map.get("app_layers_enabled").and_then(Value::as_bool) {
            cfg.app_layers_enabled = al;
        }
        cfg
    }
}

// ---------------------------------------------------------------------------
// RawKeyPacket, Button, AppLayer, Profile, Connection, Remote, RemoteLibrary
// ---------------------------------------------------------------------------

fn is_zero_u16(v: &u16) -> bool {
    *v == 0
}

/// Original hardware key packet metadata captured alongside a mapped button.
///
/// Preserved in `remotes.json` and full backup exports so users can safely back up
/// and re-import their complete configuration (including photos and initial hardware
/// reports) across upgrades or reinstalls.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RawKeyPacket {
    /// `"captured"` when recorded live from hardware ingress; `"derived"` when reconstructed
    /// from the canonical trigger code on backup export.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// `"usb_direct"` | `"os_hid"` | `"ble_direct"` | `"usb"` | `"bluetooth"`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub transport: String,
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub vendor: u16,
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub product: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report_id: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_page: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<u32>,
    /// Lowercase hex of the initial hardware key-down report bytes.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub press_hex: String,
    /// Lowercase hex of the matching hardware key-up report bytes when observed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub release_hex: String,
}

impl RawKeyPacket {
    pub fn bytes_to_hex(bytes: &[u8]) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(bytes.len() * 2);
        for &b in bytes {
            out.push(HEX[usize::from(b >> 4)] as char);
            out.push(HEX[usize::from(b & 0x0f)] as char);
        }
        out
    }

    pub fn parse_hid_trigger(trigger: &str) -> Option<(u32, u32)> {
        let rest = trigger.strip_prefix("hid:")?;
        let mut parts = rest.split(':');
        let page: u32 = parts.next()?.parse().ok()?;
        let usage: u32 = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some((page, usage))
    }

    pub fn is_captured(&self) -> bool {
        self.source == "captured"
    }

    pub fn is_empty(&self) -> bool {
        self.source.is_empty()
            && self.transport.is_empty()
            && self.vendor == 0
            && self.product == 0
            && self.interface.is_none()
            && self.report_id.is_none()
            && self.usage_page.is_none()
            && self.usage.is_none()
            && self.press_hex.is_empty()
            && self.release_hex.is_empty()
    }

    /// Reconstructs a canonical `hid:<page>:<usage>` trigger code when present.
    pub fn canonical_trigger(&self) -> Option<String> {
        let page = self.usage_page?;
        let usage = self.usage?;
        if matches!(page, 7 | 9 | 12) && usage > 0 && usage <= 0xFFFF {
            Some(format!("hid:{page}:{usage}"))
        } else {
            None
        }
    }

    /// Synthesizes a canonical initial HID packet from an existing trigger code for buttons
    /// created before live raw-packet recording was introduced.
    pub fn derive_from_trigger(
        trigger: &str,
        vendor: u16,
        product: u16,
        transport: &str,
    ) -> Option<Self> {
        if let Some((page, usage)) = Self::parse_hid_trigger(trigger) {
            let (press_hex, release_hex) = match page {
                7 if (224..=231).contains(&usage) => {
                    let mod_bit = 1u8 << (usage - 224);
                    (
                        Self::bytes_to_hex(&[mod_bit, 0, 0, 0, 0, 0, 0, 0]),
                        "0000000000000000".to_string(),
                    )
                }
                7 if usage <= 0xFF => (
                    Self::bytes_to_hex(&[0, 0, usage as u8, 0, 0, 0, 0, 0]),
                    "0000000000000000".to_string(),
                ),
                12 | 9 if usage <= 0xFFFF => {
                    let le = (usage as u16).to_le_bytes();
                    (Self::bytes_to_hex(&le), "0000".to_string())
                }
                _ => (String::new(), String::new()),
            };
            return Some(Self {
                source: "derived".to_string(),
                transport: transport.to_string(),
                vendor,
                product,
                interface: None,
                report_id: None,
                usage_page: Some(page),
                usage: Some(usage),
                press_hex,
                release_hex,
            });
        }
        if let Some(rest) = trigger.strip_prefix("win:") {
            let mut parts = rest.split(':');
            if let (Some(vk_s), Some(flags_s), None) = (parts.next(), parts.next(), parts.next()) {
                if let (Ok(vk), Ok(flags)) = (vk_s.parse::<u16>(), flags_s.parse::<u16>()) {
                    let mut press = [0u8; 4];
                    press[0..2].copy_from_slice(&vk.to_le_bytes());
                    press[2..4].copy_from_slice(&flags.to_le_bytes());
                    let mut release = [0u8; 4];
                    release[0..2].copy_from_slice(&vk.to_le_bytes());
                    release[2..4].copy_from_slice(&(flags | 0x01).to_le_bytes());
                    return Some(Self {
                        source: "derived".to_string(),
                        transport: transport.to_string(),
                        vendor,
                        product,
                        interface: None,
                        report_id: None,
                        usage_page: None,
                        usage: None,
                        press_hex: Self::bytes_to_hex(&press),
                        release_hex: Self::bytes_to_hex(&release),
                    });
                }
            }
        }
        None
    }

    /// Merges a newly observed hardware packet into this stored record.
    ///
    /// Returns `true` only when new information was recorded (so steady-state keypresses
    /// never cause redundant disk writes).
    pub fn merge_observed(&mut self, incoming: &RawKeyPacket, down: bool) -> bool {
        if incoming.is_empty() {
            return false;
        }
        let mut changed = false;
        let upgrading_to_captured = incoming.is_captured() && !self.is_captured();

        if upgrading_to_captured {
            self.source = "captured".to_string();
            changed = true;
        } else if self.source.is_empty() && !incoming.source.is_empty() {
            self.source = incoming.source.clone();
            changed = true;
        }

        if (upgrading_to_captured || self.transport.is_empty())
            && !incoming.transport.is_empty()
            && self.transport != incoming.transport
        {
            self.transport = incoming.transport.clone();
            changed = true;
        }
        if (upgrading_to_captured || self.vendor == 0)
            && incoming.vendor != 0
            && self.vendor != incoming.vendor
        {
            self.vendor = incoming.vendor;
            changed = true;
        }
        if (upgrading_to_captured || self.product == 0)
            && incoming.product != 0
            && self.product != incoming.product
        {
            self.product = incoming.product;
            changed = true;
        }
        if (upgrading_to_captured || self.interface.is_none())
            && incoming.interface.is_some()
            && self.interface != incoming.interface
        {
            self.interface = incoming.interface;
            changed = true;
        }
        if (upgrading_to_captured || self.report_id.is_none())
            && incoming.report_id.is_some()
            && self.report_id != incoming.report_id
        {
            self.report_id = incoming.report_id;
            changed = true;
        }
        if (upgrading_to_captured || self.usage_page.is_none())
            && incoming.usage_page.is_some()
            && self.usage_page != incoming.usage_page
        {
            self.usage_page = incoming.usage_page;
            changed = true;
        }
        if (upgrading_to_captured || self.usage.is_none())
            && incoming.usage.is_some()
            && self.usage != incoming.usage
        {
            self.usage = incoming.usage;
            changed = true;
        }
        if down {
            if !incoming.press_hex.is_empty()
                && (upgrading_to_captured || self.press_hex.is_empty())
                && self.press_hex != incoming.press_hex
            {
                self.press_hex = incoming.press_hex.clone();
                changed = true;
            }
            if upgrading_to_captured && incoming.release_hex.is_empty() && !self.release_hex.is_empty()
            {
                // Drop previously derived release bytes so the real hardware release packet records cleanly.
                self.release_hex.clear();
                changed = true;
            }
        } else if !incoming.release_hex.is_empty()
            && (upgrading_to_captured || self.release_hex.is_empty())
            && self.release_hex != incoming.release_hex
        {
            self.release_hex = incoming.release_hex.clone();
            changed = true;
        }
        changed
    }

    pub fn validate(&self) -> Result<(), ModelError> {
        if !matches!(self.source.as_str(), "" | "captured" | "derived") {
            return Err(ModelError::Validation("按键原始报文来源标识无效".to_string()));
        }
        if self.transport.len() > 32 {
            return Err(ModelError::Validation("按键原始报文通道标识无效".to_string()));
        }
        for hex in [&self.press_hex, &self.release_hex] {
            if hex.len() > 256
                || hex.len() % 2 != 0
                || !hex.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err(ModelError::Validation("按键原始报文十六进制数据无效".to_string()));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Button {
    #[serde(default = "new_id")]
    pub id: String,
    #[serde(default = "default_button_name")]
    pub name: String,
    #[serde(default)]
    pub trigger: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_triggers: Vec<String>,
    #[serde(default)]
    pub action: Action,
    #[serde(default)]
    pub double_action: Action,
    #[serde(default)]
    pub long_action: Action,
    #[serde(default = "default_rect")]
    pub rect: [f64; 4],
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_packet: Option<RawKeyPacket>,
}

fn new_id() -> String {
    Uuid::new_v4().simple().to_string()
}

fn default_button_name() -> String {
    "新按钮".to_string()
}

fn default_rect() -> [f64; 4] {
    [0.35, 0.4, 0.3, 0.12]
}

impl Button {
    pub fn all_triggers(&self) -> Vec<&str> {
        let mut out = Vec::with_capacity(1 + self.extra_triggers.len());
        if !self.trigger.is_empty() {
            out.push(self.trigger.as_str());
        }
        for extra in &self.extra_triggers {
            if !extra.is_empty() && !out.contains(&extra.as_str()) {
                out.push(extra.as_str());
            }
        }
        out
    }

    pub fn matches_trigger(&self, trigger: &str) -> bool {
        !trigger.is_empty()
            && (self.trigger == trigger || self.extra_triggers.iter().any(|t| t == trigger))
    }

    pub fn configurable(&self) -> bool {
        !matches!(self.id.as_str(), "tv-power" | "tv-tv")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GestureSlot {
    Single,
    Double,
    Long,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppLayer {
    #[serde(default = "new_id")]
    pub id: String,
    pub app_id: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// When true, 10RemoteHub pauses key interception and remapping while this app is focused
    /// (Issue #31: apps that natively handle remote controls).
    #[serde(default)]
    pub passthrough: bool,
    #[serde(default)]
    pub overrides: BTreeMap<String, BTreeMap<GestureSlot, Action>>,
}

pub fn effective_button(button: &Button, layer: Option<&AppLayer>) -> Button {
    let Some(layer) = layer else {
        return button.clone();
    };
    if !button.configurable() {
        return button.clone();
    }
    let Some(gestures) = layer.overrides.get(&button.id) else {
        return button.clone();
    };
    let single_act = gestures
        .get(&GestureSlot::Single)
        .cloned()
        .unwrap_or_else(|| button.action.clone());
    if matches!(single_act, Action::Mouse { .. }) {
        let mut out = button.clone();
        out.action = single_act;
        out.double_action = Action::None;
        out.long_action = Action::None;
        return out;
    }
    let mut out = button.clone();
    out.action = single_act;
    if let Some(d) = gestures.get(&GestureSlot::Double) {
        out.double_action = d.clone();
    }
    if let Some(l) = gestures.get(&GestureSlot::Long) {
        out.long_action = l.clone();
    }
    out
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    #[serde(default = "new_id")]
    pub id: String,
    #[serde(default = "default_profile_name")]
    pub name: String,
    #[serde(default = "default_vendor")]
    pub vendor: u16,
    #[serde(default = "default_product")]
    pub product: u16,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub image: String,
    #[serde(default)]
    pub buttons: Vec<Button>,
    #[serde(default)]
    pub app_layers: Vec<AppLayer>,
    #[serde(default = "default_profile_version")]
    pub version: u32,
}

fn default_profile_name() -> String {
    "默认方案".to_string()
}

fn default_vendor() -> u16 {
    RECEIVER_0416_0602.0
}

fn default_product() -> u16 {
    RECEIVER_0416_0602.1
}

fn default_profile_version() -> u32 {
    1
}

impl Profile {
    pub fn validate(&self, platform: Option<&str>) -> Result<(), ModelError> {
        if self.version != 1 {
            return Err(ModelError::Validation("不支持的配置版本".to_string()));
        }
        if self.name.trim().is_empty() || self.name.chars().count() > 100 {
            return Err(ModelError::Validation("设备名称应为 1–100 字".to_string()));
        }
        if self.buttons.len() > MAX_BUTTONS {
            return Err(ModelError::Validation(format!(
                "每个设备最多 {MAX_BUTTONS} 个按钮"
            )));
        }
        let mut ids = BTreeSet::new();
        let mut triggers = BTreeSet::new();
        let mut button_map = BTreeMap::new();
        for b in &self.buttons {
            if b.id.is_empty() || !ids.insert(b.id.as_str()) {
                return Err(ModelError::Validation("按钮标识重复或无效".to_string()));
            }
            button_map.insert(b.id.as_str(), b);
            if b.name.trim().is_empty() || b.name.chars().count() > 100 {
                return Err(ModelError::Validation("按钮名称无效".to_string()));
            }
            if b.trigger.len() > 200 {
                return Err(ModelError::Validation("实体按键标识无效".to_string()));
            }
            if !b.trigger.is_empty() && !triggers.insert(b.trigger.as_str()) {
                return Err(ModelError::Validation("同一实体键不能绑定两个按钮".to_string()));
            }
            if b.extra_triggers.len() > MAX_EXTRA_TRIGGERS {
                return Err(ModelError::Validation("附加实体按键标识无效".to_string()));
            }
            if !b.extra_triggers.is_empty() && b.trigger.is_empty() {
                return Err(ModelError::Validation("附加实体按键标识缺少主键码".to_string()));
            }
            for extra in &b.extra_triggers {
                if extra.is_empty() || extra.len() > 200 {
                    return Err(ModelError::Validation("实体按键标识无效".to_string()));
                }
                if !triggers.insert(extra.as_str()) {
                    return Err(ModelError::Validation("同一实体键不能绑定两个按钮".to_string()));
                }
            }
            if !b.role.is_empty() && !KEY_ROLES.contains(&b.role.as_str()) {
                return Err(ModelError::Validation("按钮角色标识无效".to_string()));
            }
            if let Some(pkt) = &b.raw_packet {
                pkt.validate()?;
            }
            let [x, y, w, h] = b.rect;
            if !x.is_finite()
                || !y.is_finite()
                || !w.is_finite()
                || !h.is_finite()
                || !(0.0..1.0).contains(&x)
                || !(0.0..1.0).contains(&y)
                || w <= 0.0
                || h <= 0.0
                || w > 1.0 - x + 1e-9
                || h > 1.0 - y + 1e-9
            {
                return Err(ModelError::Validation("按钮区域超出图片范围".to_string()));
            }
            b.action.validate(platform)?;
            b.double_action.validate(platform)?;
            b.long_action.validate(platform)?;
            for act in [&b.action, &b.double_action, &b.long_action] {
                if let Action::MouseMove { spec } = act {
                    validate_mouse_move_bindings(&spec.bindings, Some(&b.id))?;
                }
            }
            if matches!(b.action, Action::RepeatSingle)
                || matches!(b.double_action, Action::RepeatSingle)
            {
                return Err(ModelError::Validation(
                    "「连发单击动作」只能用于长按手势".to_string(),
                ));
            }
            if matches!(b.action, Action::HoldSingle)
                || matches!(b.double_action, Action::HoldSingle)
            {
                return Err(ModelError::Validation("「按住不放」只能用于长按手势".to_string()));
            }
            if matches!(b.double_action, Action::Voice) || matches!(b.long_action, Action::Voice) {
                return Err(ModelError::Validation("双击和长按不支持语音动作".to_string()));
            }
            if matches!(b.double_action, Action::Mouse { .. })
                || matches!(b.long_action, Action::Mouse { .. })
            {
                return Err(ModelError::Validation("双击和长按不支持鼠标按键".to_string()));
            }
            if let Action::Mouse { target } = b.action {
                if !target.is_single_button() {
                    return Err(ModelError::Validation(
                        "实体按键只支持绑定鼠标左键、右键或中键".to_string(),
                    ));
                }
                if !b.double_action.is_none() || !b.long_action.is_none() {
                    return Err(ModelError::Validation(
                        "绑定鼠标按键后不能同时设置双击或长按".to_string(),
                    ));
                }
            }
        }
        if self.app_layers.len() > MAX_APP_LAYERS {
            return Err(ModelError::Validation(format!(
                "每个设备最多 {MAX_APP_LAYERS} 个应用层"
            )));
        }
        let mut layer_ids = BTreeSet::new();
        let mut layer_apps = BTreeSet::new();
        for layer in &self.app_layers {
            if layer.id.is_empty() || layer.id.len() > 100 || !layer_ids.insert(layer.id.as_str()) {
                return Err(ModelError::Validation("应用层标识重复或无效".to_string()));
            }
            let norm_app = validate_app_layer_id(&layer.app_id)?;
            if !layer_apps.insert(norm_app.to_ascii_lowercase()) {
                return Err(ModelError::Validation("同一应用不能重复创建应用层".to_string()));
            }
            if layer.name.trim().is_empty() || layer.name.chars().count() > 100 {
                return Err(ModelError::Validation("应用层名称应为 1–100 字".to_string()));
            }
            for (btn_id, gestures) in &layer.overrides {
                let Some(btn) = button_map.get(btn_id.as_str()) else {
                    return Err(ModelError::Validation("应用层引用了不存在的按钮".to_string()));
                };
                if !btn.configurable() || btn.role == "voice" {
                    return Err(ModelError::Validation("固定按键不支持应用层覆盖".to_string()));
                }
                if gestures.is_empty() {
                    return Err(ModelError::Validation("应用层按键覆盖不能为空".to_string()));
                }
                for (slot, action) in gestures {
                    action.validate(platform)?;
                    if let Action::MouseMove { spec } = action {
                        validate_mouse_move_bindings(&spec.bindings, Some(&btn.id))?;
                    }
                    if matches!(action, Action::RepeatSingle) && *slot != GestureSlot::Long {
                        return Err(ModelError::Validation(
                            "「连发单击动作」只能用于长按手势".to_string(),
                        ));
                    }
                    if matches!(action, Action::HoldSingle) && *slot != GestureSlot::Long {
                        return Err(ModelError::Validation(
                            "「按住不放」只能用于长按手势".to_string(),
                        ));
                    }
                    if matches!(action, Action::Voice) && *slot != GestureSlot::Single {
                        return Err(ModelError::Validation("双击和长按不支持语音动作".to_string()));
                    }
                    if let Action::Mouse { target } = action {
                        if *slot != GestureSlot::Single {
                            return Err(ModelError::Validation(
                                "双击和长按不支持鼠标按键".to_string(),
                            ));
                        }
                        if !target.is_single_button() {
                            return Err(ModelError::Validation(
                                "实体按键只支持绑定鼠标左键、右键或中键".to_string(),
                            ));
                        }
                    }
                }
                if matches!(gestures.get(&GestureSlot::Single), Some(Action::Mouse { .. }))
                    && (gestures
                        .get(&GestureSlot::Double)
                        .is_some_and(|a| !a.is_none())
                        || gestures
                            .get(&GestureSlot::Long)
                            .is_some_and(|a| !a.is_none()))
                {
                    return Err(ModelError::Validation(
                        "绑定鼠标按键后不能同时设置双击或长按".to_string(),
                    ));
                }
            }
        }
        if self.image.len() > 12_000_000 {
            return Err(ModelError::Validation("设备图片过大".to_string()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ConnectionTransport {
    #[serde(rename = "USB", alias = "usb")]
    Usb,
    #[serde(rename = "蓝牙", alias = "ble", alias = "bluetooth")]
    Bluetooth,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connection {
    pub transport: ConnectionTransport,
    pub vendor: u16,
    pub product: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub units: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_id_source: Option<u8>,
}

impl Connection {
    pub fn is_bundled_receiver(&self) -> bool {
        self.transport == ConnectionTransport::Usb
            && is_usb_0416_receiver(self.vendor, self.product)
    }

    /// A Bluetooth connection whose units name a peer address belongs to a remote paired to our
    /// dongle; one without (macOS / Windows paired it) uses the computer's own Bluetooth.
    pub fn is_dongle_peer(&self) -> bool {
        self.transport == ConnectionTransport::Bluetooth && self.units.iter().any(|u| is_ble_address(u))
    }

    pub fn is_system_bluetooth(&self) -> bool {
        self.transport == ConnectionTransport::Bluetooth && !self.is_dongle_peer()
    }

    pub fn id_hex(&self) -> String {
        format!("{:04X}:{:04X}", self.vendor, self.product)
    }

    /// Compute lowercase SHA-256 hex `unit_key` matching V0.3.2 `remote_library.py` / `readers.py`.
    pub fn sha256_unit_key(raw: &str) -> String {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(raw.as_bytes());
        let mut out = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "{b:02x}");
        }
        out
    }

    /// Strict V0.3.2 parity admission check (`remote_library.py:78`):
    /// matches transport, (vendor, product), optional physical `units` restriction, and optional
    /// Bluetooth `vendor_id_source` (1 = Bluetooth SIG, 2 = USB-IF).
    pub fn accepts_hid_device(
        &self,
        transport: ConnectionTransport,
        vendor: u16,
        product: u16,
        unit_key: Option<&str>,
        vendor_id_source: Option<u8>,
    ) -> bool {
        if self.transport != transport || self.vendor != vendor || self.product != product {
            return false;
        }
        if !self.units.is_empty() {
            let Some(uk) = unit_key.filter(|s| !s.is_empty()) else {
                return false;
            };
            if !self.units.iter().any(|u| u.eq_ignore_ascii_case(uk)) {
                return false;
            }
        }
        if let Some(expected_src) = self.vendor_id_source {
            if vendor_id_source != Some(expected_src) {
                return false;
            }
        }
        true
    }

    pub fn validate(&self) -> Result<(), ModelError> {
        if self.units.len() > MAX_UNITS {
            return Err(ModelError::Validation("接收端标识无效".to_string()));
        }
        let mut seen = BTreeSet::new();
        for u in &self.units {
            let is_sha256 =
                u.len() == 64 && u.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
            let is_ble_mac = self.transport == ConnectionTransport::Bluetooth && is_ble_address(u);
            if (!is_sha256 && !is_ble_mac) || !seen.insert(u.to_ascii_lowercase()) {
                return Err(ModelError::Validation("接收端标识无效".to_string()));
            }
        }
        if let Some(src) = self.vendor_id_source {
            if !matches!(src, 1 | 2) || self.transport != ConnectionTransport::Bluetooth {
                return Err(ModelError::Validation("蓝牙厂商编号来源无效".to_string()));
            }
        }
        Ok(())
    }
}

/// `AA:BB:CC:DD:EE:FF`, the unit form of a remote paired to our dongle.
fn is_ble_address(u: &str) -> bool {
    u.len() == 17
        && u.as_bytes().chunks(3).enumerate().all(|(i, chunk)| {
            chunk.len() >= 2
                && chunk[0].is_ascii_hexdigit()
                && chunk[1].is_ascii_hexdigit()
                && (i == 5 || chunk.get(2) == Some(&b':'))
        })
}

/// A remote in Schema v2: completely unified, zero `is_fixed_model` runtime branches.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Remote {
    #[serde(default = "new_id")]
    pub id: String,
    pub name: String,
    pub connections: Vec<Connection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_protocol: Option<VoiceProtocolId>,
    #[serde(default)]
    pub voice: VoiceConfig,
    #[serde(default)]
    pub active_profile_id: String,
    pub profiles: Vec<Profile>,
}

impl Remote {
    pub fn active_profile(&self) -> Option<&Profile> {
        self.profiles
            .iter()
            .find(|p| p.id == self.active_profile_id)
            .or_else(|| self.profiles.first())
    }

    pub fn active_profile_mut(&mut self) -> Option<&mut Profile> {
        let idx = self
            .profiles
            .iter()
            .position(|p| p.id == self.active_profile_id)
            .unwrap_or(0);
        self.profiles.get_mut(idx)
    }

    pub fn supports_remote_mic(&self) -> bool {
        self.voice_protocol.is_some()
    }

    /// Whether the app should open this remote's voice service over the computer's own Bluetooth:
    /// it is paired to the system (not our dongle) and either speaks ATV Voice already or has a
    /// voice key marked on its photo but no protocol yet (the link then finds out). Remotes without
    /// either never trigger the Bluetooth permission prompt.
    pub fn wants_system_ble_voice(&self) -> bool {
        self.connections.iter().any(Connection::is_system_bluetooth)
            && match self.voice_protocol {
                Some(VoiceProtocolId::AtvVoice) => true,
                Some(_) => false,
                None => self.profiles.iter().any(|p| p.buttons.iter().any(|b| b.role == "voice")),
            }
    }

    /// Mirrors V0.3.2 `photo_template.py:bind_protocol_voice_key`:
    /// For protocols with a fixed voice-key code (`usb-0416-0602` receivers and `hid_msbc`
    /// remotes, both `hid:7:62`), automatically binds that trigger onto a photo-marked
    /// `role == "voice"` button whose trigger was left empty so users never need to press the
    /// physical voice key while adding the remote.
    pub fn bind_protocol_voice_keys(&mut self) {
        let is_0416 = self.voice_protocol == Some(VoiceProtocolId::Usb04160602)
            || self.connections.iter().any(Connection::is_bundled_receiver);
        let voice_trigger = if is_0416 {
            RECEIVER_0416_VOICE_TRIGGER
        } else if self.voice_protocol == Some(VoiceProtocolId::HidMsbc) {
            HID_MSBC_VOICE_KEY_USAGE
        } else {
            return;
        };
        for profile in &mut self.profiles {
            let Some(voice_idx) = profile.buttons.iter().position(|b| b.role == "voice") else {
                continue;
            };
            if profile.buttons[voice_idx].trigger.is_empty() {
                if let Some(learned_idx) = profile
                    .buttons
                    .iter()
                    .enumerate()
                    .find(|(idx, b)| *idx != voice_idx && b.matches_trigger(voice_trigger))
                    .map(|(idx, _)| idx)
                {
                    let learned_target = if learned_idx > voice_idx {
                        learned_idx - 1
                    } else {
                        learned_idx
                    };
                    let removed_id = profile.buttons.remove(voice_idx).id;
                    let promoted_id = {
                        let btn = &mut profile.buttons[learned_target];
                        btn.role = "voice".to_string();
                        btn.action = Action::Voice;
                        btn.double_action = Action::None;
                        btn.long_action = Action::None;
                        btn.id.clone()
                    };
                    // Fixed voice buttons cannot carry app-layer overrides; prune stale references
                    // cleanly so migrating an older 0416 library never fails whole-library validation.
                    for layer in &mut profile.app_layers {
                        layer.overrides.remove(&removed_id);
                        layer.overrides.remove(&promoted_id);
                    }
                } else {
                    let voice_id = {
                        let btn = &mut profile.buttons[voice_idx];
                        btn.trigger = voice_trigger.to_string();
                        btn.action = Action::Voice;
                        btn.double_action = Action::None;
                        btn.long_action = Action::None;
                        btn.id.clone()
                    };
                    for layer in &mut profile.app_layers {
                        layer.overrides.remove(&voice_id);
                    }
                }
            }
        }
    }

    pub fn validate(&self, platform: Option<&str>) -> Result<(), ModelError> {
        if self.id.is_empty()
            || self.id.len() > 64
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err(ModelError::Validation("遥控器标识无效".to_string()));
        }
        if self.name.trim().is_empty() || self.name.chars().count() > 100 {
            return Err(ModelError::Validation("遥控器名称应为 1–100 字".to_string()));
        }
        if self.connections.is_empty() || self.connections.len() > MAX_CONNECTIONS {
            return Err(ModelError::Validation(format!(
                "每只遥控器接受 1–{MAX_CONNECTIONS} 种接收端"
            )));
        }
        let mut kinds = BTreeSet::new();
        for c in &self.connections {
            c.validate()?;
            let key = (c.transport, c.vendor, c.product, c.vendor_id_source);
            if !kinds.insert(key) {
                return Err(ModelError::Validation("同一种接收端只能登记一次".to_string()));
            }
        }
        self.voice.validate(platform)?;
        if !self.supports_remote_mic() && self.voice.mic_source == MicSource::Remote {
            return Err(ModelError::Validation(
                "这只遥控器不支持遥控器麦克风".to_string(),
            ));
        }
        if self.profiles.is_empty() || self.profiles.len() > MAX_PROFILES {
            return Err(ModelError::Validation(format!(
                "每只遥控器保存 1–{MAX_PROFILES} 个配置方案"
            )));
        }
        let mut pids = BTreeSet::new();
        for p in &self.profiles {
            p.validate(platform)?;
            if !pids.insert(p.id.as_str()) {
                return Err(ModelError::Validation("配置方案标识重复".to_string()));
            }
            for b in &p.buttons {
                if b.configurable() {
                    for code in b.all_triggers() {
                        if !is_valid_trigger_code(code) {
                            return Err(ModelError::Validation("遥控器的实体键码无效".to_string()));
                        }
                    }
                }
            }
        }
        if !self.active_profile_id.is_empty() && !pids.contains(self.active_profile_id.as_str()) {
            return Err(ModelError::Validation("当前配置方案无效".to_string()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemoteLibrary {
    #[serde(default = "default_schema_version")]
    pub version: u32,
    #[serde(default)]
    pub remotes: Vec<Remote>,
    #[serde(default)]
    pub active: String,
    #[serde(default)]
    pub settings: Map<String, Value>,
}

fn default_schema_version() -> u32 {
    SCHEMA_VERSION
}

impl Default for RemoteLibrary {
    fn default() -> Self {
        Self {
            version: SCHEMA_VERSION,
            remotes: Vec::new(),
            active: String::new(),
            settings: Map::new(),
        }
    }
}

const MIGRATED_RECEIVER_REMOTE_ID: &str = "migrated-usb-0416-0602";

impl RemoteLibrary {
    pub fn active_remote(&self) -> Option<&Remote> {
        self.remotes.iter().find(|r| r.id == self.active)
    }

    /// Record the voice protocol recognized for a BLE peer on every remote that connects through
    /// it (its Bluetooth connection lists the address) and has no protocol yet, so remotes added
    /// before the protocol was built in pick it up on the next connect. Never overwrites a
    /// protocol already set. Returns whether anything changed.
    pub fn adopt_ble_voice_protocol(&mut self, address: &str, protocol: VoiceProtocolId) -> bool {
        let mut changed = false;
        for remote in &mut self.remotes {
            let uses_peer = remote.connections.iter().any(|c| {
                c.transport == ConnectionTransport::Bluetooth
                    && c.units.iter().any(|u| u.trim().eq_ignore_ascii_case(address))
            });
            if uses_peer && remote.voice_protocol.is_none() {
                remote.voice_protocol = Some(protocol);
                changed = true;
            }
        }
        changed
    }

    /// Record a voice protocol found over the computer's own Bluetooth on every remote paired to
    /// the system (no dongle address) whose Bluetooth connection has this PnP vendor/product and
    /// no protocol yet. Never overwrites a protocol already set. Returns whether anything changed.
    pub fn adopt_system_ble_voice_protocol(
        &mut self,
        vendor: u16,
        product: u16,
        protocol: VoiceProtocolId,
    ) -> bool {
        let mut changed = false;
        for remote in &mut self.remotes {
            let matches = remote
                .connections
                .iter()
                .any(|c| c.is_system_bluetooth() && (c.vendor, c.product) == (vendor, product));
            if matches && remote.voice_protocol.is_none() {
                remote.voice_protocol = Some(protocol);
                changed = true;
            }
        }
        changed
    }

    pub fn active_remote_mut(&mut self) -> Option<&mut Remote> {
        self.remotes.iter_mut().find(|r| r.id == self.active)
    }

    pub fn validate(&self, platform: Option<&str>) -> Result<(), ModelError> {
        if self.version != SCHEMA_VERSION {
            return Err(ModelError::Validation("不支持的配置版本".to_string()));
        }
        if self.remotes.len() > MAX_REMOTES {
            return Err(ModelError::Validation(format!(
                "最多保存 {MAX_REMOTES} 只遥控器"
            )));
        }
        let mut ids = BTreeSet::new();
        for r in &self.remotes {
            r.validate(platform)?;
            if !ids.insert(r.id.as_str()) {
                return Err(ModelError::Validation("遥控器标识无效".to_string()));
            }
        }
        if !self.remotes.is_empty() && (self.active.is_empty() || !ids.contains(self.active.as_str()))
        {
            return Err(ModelError::Validation("缺少当前遥控器".to_string()));
        }
        Ok(())
    }

    /// Losslessly parses either v1.0 Schema v2 or v0.3.x `remotes.json` (and v0.2.0 `profiles.json`).
    ///
    /// Automatically upgrades:
    /// - Legacy `model_id == "usb-0416-0602"` into regular photo remote with `voice_protocol = Some(Usb04160602)`
    /// - Legacy `Action` with `kind == "app"` into `Action::ToggleApp`
    /// - Legacy v0.3.x per-remote flat `voice` map into structured `VoiceConfig`
    pub fn from_json_str(text: &str) -> Result<Self, ModelError> {
        let root: Value =
            serde_json::from_str(text).map_err(|e| ModelError::Json(e.to_string()))?;
        let obj = root
            .as_object()
            .ok_or_else(|| ModelError::Validation("配置必须是对象".to_string()))?;

        // Check for v0.2.0 profiles.json (`version == 1` with `profiles` array)
        if obj.get("version").and_then(Value::as_u64) == Some(1)
            && obj.get("profiles").is_some()
            && obj.get("remotes").is_none()
        {
            return Self::migrate_from_v02(obj);
        }
        // Check for development-era learned-remotes.json (`version == 1` with `remotes` array)
        if obj.get("version").and_then(Value::as_u64) == Some(1) && obj.get("remotes").is_some() {
            let mut remotes = Vec::new();
            Self::merge_learned_remotes_v1(obj, &mut remotes)?;
            let active = remotes.first().map(|r| r.id.clone()).unwrap_or_default();
            let lib = Self {
                version: SCHEMA_VERSION,
                remotes,
                active,
                settings: Map::new(),
            };
            lib.validate(None)?;
            return Ok(lib);
        }

        let version = obj
            .get("version")
            .and_then(Value::as_u64)
            .ok_or_else(|| ModelError::Validation("不支持的配置版本".to_string()))?;
        if version != u64::from(SCHEMA_VERSION) {
            return Err(ModelError::Validation("不支持的配置版本".to_string()));
        }

        let raw_remotes = obj
            .get("remotes")
            .and_then(Value::as_array)
            .ok_or_else(|| ModelError::Validation("遥控器列表格式无效".to_string()))?;

        let mut remotes = Vec::with_capacity(raw_remotes.len());
        for raw_remote in raw_remotes {
            let mut remote = parse_or_migrate_remote(raw_remote)?;
            remote.bind_protocol_voice_keys();
            remotes.push(remote);
        }

        let active = match obj.get("active") {
            None => String::new(),
            Some(v) => v
                .as_str()
                .ok_or_else(|| ModelError::Validation("遥控器 active 字段无效".to_string()))?
                .to_string(),
        };
        let settings = match obj.get("settings") {
            None => Map::new(),
            Some(v) => v
                .as_object()
                .ok_or_else(|| ModelError::Validation("配置 settings 字段无效".to_string()))?
                .clone(),
        };

        let lib = Self {
            version: SCHEMA_VERSION,
            remotes,
            active,
            settings,
        };
        lib.validate(None)?;
        Ok(lib)
    }

    fn split_v02_settings(raw: &Map<String, Value>) -> (Map<String, Value>, Map<String, Value>) {
        const REMOTE_KEYS: &[&str] = &[
            "voice_source",
            "voice_keys",
            "voice_mode",
            "record_mode",
            "input_routing",
            "output",
            "gain",
            "codec",
            "voice_auto_focus",
            "guide_voice_choice",
            "guide_verified_voice",
            "app_layers_enabled",
            "active_profile_id",
        ];
        let mut shared = Map::new();
        let mut own = Map::new();
        for (k, v) in raw {
            if REMOTE_KEYS.contains(&k.as_str()) {
                own.insert(k.clone(), v.clone());
            } else {
                shared.insert(k.clone(), v.clone());
            }
        }
        (shared, own)
    }

    fn migrate_from_v02(obj: &Map<String, Value>) -> Result<Self, ModelError> {
        let raw_profiles = obj
            .get("profiles")
            .and_then(Value::as_array)
            .ok_or_else(|| ModelError::Validation("0.2.0 配置缺少 profiles".to_string()))?;
        let settings_map = match obj.get("settings") {
            None => Map::new(),
            Some(v) => v
                .as_object()
                .ok_or_else(|| ModelError::Validation("0.2.0 配置 settings 字段无效".to_string()))?
                .clone(),
        };
        let (shared_settings, own_settings) = Self::split_v02_settings(&settings_map);

        let mut receiver_profiles = Vec::new();
        for (idx, raw_p) in raw_profiles.iter().enumerate() {
            let mut val = raw_p.clone();
            // Derive a deterministic ID BEFORE Profile deserialization so missing legacy IDs
            // never synthesize random UUIDs across repeated read-only loads (R7-05)!
            if let Some(pm) = val.as_object_mut() {
                let missing = pm
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .is_none_or(str::is_empty);
                if missing {
                    let seed = format!(
                        "v02:{idx}:{}",
                        serde_json::to_string(raw_p).unwrap_or_default()
                    );
                    pm.insert(
                        "id".to_string(),
                        Value::String(Self::deterministic_migrated_id("migrated-v02", &seed)),
                    );
                }
            }
            let p: Profile =
                serde_json::from_value(val).map_err(|e| ModelError::Json(e.to_string()))?;
            if (p.vendor, p.product) == RECEIVER_0416_0602 {
                receiver_profiles.push(p);
            }
        }
        let mut remotes = Vec::new();
        if !receiver_profiles.is_empty() {
            let active_pid = own_settings
                .get("active_profile_id")
                .and_then(Value::as_str)
                .filter(|id| receiver_profiles.iter().any(|p| p.id == *id))
                .map(str::to_string)
                .unwrap_or_else(|| receiver_profiles[0].id.clone());
            let mut migrated = Remote {
                id: MIGRATED_RECEIVER_REMOTE_ID.to_string(),
                name: "遥控器 0416:0602".to_string(),
                connections: vec![Connection {
                    transport: ConnectionTransport::Usb,
                    vendor: RECEIVER_0416_0602.0,
                    product: RECEIVER_0416_0602.1,
                    units: Vec::new(),
                    vendor_id_source: None,
                }],
                voice_protocol: Some(VoiceProtocolId::Usb04160602),
                voice: VoiceConfig::from_v03_map(&own_settings),
                active_profile_id: active_pid,
                profiles: receiver_profiles,
            };
            migrated.bind_protocol_voice_keys();
            remotes.push(migrated);
        }
        let active = remotes.first().map(|r| r.id.clone()).unwrap_or_default();
        let lib = Self {
            version: SCHEMA_VERSION,
            remotes,
            active,
            settings: shared_settings,
        };
        lib.validate(None)?;
        Ok(lib)
    }

    fn is_fixed_model_profile(profile: &Profile) -> bool {
        // Exact match with V0.3.2 `desktop/remotehub/photo_template.py:23` + `tv-keymap.json`
        // (`keys` + `excluded`) so custom learned buttons like `tv-custom` are never misclassified (R7-04)!
        const FIXED_0416_BUTTON_IDS: &[&str] = &[
            "tv-power",
            "tv-tv",
            "tv-settings",
            "tv-mute",
            "tv-up",
            "tv-left",
            "tv-ok",
            "tv-right",
            "tv-down",
            "tv-menu",
            "tv-back",
            "tv-voice",
            "tv-channel-up",
            "tv-home",
            "tv-m",
            "tv-volume-down",
            "tv-channel-down",
            "tv-volume-up",
            "tv-number-1",
            "tv-number-2",
            "tv-number-3",
            "tv-number-4",
            "tv-number-5",
            "tv-number-6",
            "tv-number-7",
            "tv-number-8",
            "tv-number-9",
            "tv-number-#",
            "tv-number-0",
            "tv-number-*",
        ];
        (profile.vendor, profile.product) == RECEIVER_0416_0602
            && profile
                .buttons
                .iter()
                .any(|b| FIXED_0416_BUTTON_IDS.contains(&b.id.as_str()))
    }

    fn deterministic_migrated_id(prefix: &str, seed: &str) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(seed.as_bytes());
        let hex: String = hasher
            .finalize()
            .iter()
            .take(8)
            .map(|b| format!("{b:02x}"))
            .collect();
        format!("{prefix}-{hex}")
    }

    fn merge_learned_remotes_v1(
        obj: &Map<String, Value>,
        existing_remotes: &mut Vec<Remote>,
    ) -> Result<(), ModelError> {
        let raw_items = obj
            .get("remotes")
            .and_then(Value::as_array)
            .ok_or_else(|| ModelError::Validation("开发期遥控器配置格式无效".to_string()))?;
        if raw_items.len() > MAX_PROFILES {
            return Err(ModelError::Validation(format!(
                "最多保存 {MAX_PROFILES} 只遥控器"
            )));
        }
        let mut extra_remotes = Vec::with_capacity(raw_items.len());
        let mut seen_pids = BTreeSet::new();
        for (idx, item) in raw_items.iter().enumerate() {
            let item_obj = item
                .as_object()
                .ok_or_else(|| ModelError::Validation("开发期遥控器条目格式无效".to_string()))?;
            let raw_profile = item_obj
                .get("profile")
                .ok_or_else(|| ModelError::Validation("开发期遥控器缺少 profile".to_string()))?;
            let mut profile_val = raw_profile.clone();
            if let Some(pm) = profile_val.as_object_mut() {
                let missing = pm
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .is_none_or(str::is_empty);
                if missing {
                    let seed = format!(
                        "learned-profile:{idx}:{}",
                        serde_json::to_string(raw_profile).unwrap_or_default()
                    );
                    pm.insert(
                        "id".to_string(),
                        Value::String(Self::deterministic_migrated_id("migrated-lp", &seed)),
                    );
                }
            }
            let mut profile: Profile = serde_json::from_value(profile_val)
                .map_err(|e| ModelError::Json(format!("开发期遥控器 profile 无效：{e}")))?;
            if profile.id.is_empty() || !seen_pids.insert(profile.id.clone()) {
                return Err(ModelError::Validation("开发期遥控器标识无效".to_string()));
            }
            let transport_raw = item_obj
                .get("transport")
                .and_then(Value::as_str)
                .ok_or_else(|| ModelError::Validation("开发期遥控器缺少 transport".to_string()))?;
            let transport = match transport_raw {
                "USB" | "usb" => ConnectionTransport::Usb,
                "蓝牙" | "bluetooth" | "Bluetooth" => ConnectionTransport::Bluetooth,
                _ => {
                    return Err(ModelError::Validation("开发期遥控器连接方式无效".to_string()));
                }
            };
            let mut own_settings = match item_obj.get("settings") {
                None => Map::new(),
                Some(v) => Self::split_v02_settings(
                    v.as_object()
                        .ok_or_else(|| ModelError::Validation("开发期遥控器 settings 字段无效".to_string()))?,
                )
                .1,
            };
            if own_settings.get("voice_source").and_then(Value::as_str) == Some("remote") {
                own_settings.insert("voice_source".into(), Value::String("trigger".into()));
            }
            if let Some(vkeys) = item_obj.get("voice_keys").and_then(Value::as_array) {
                let parts: Vec<&str> = vkeys.iter().filter_map(Value::as_str).collect();
                if !parts.is_empty() && !own_settings.contains_key("voice_keys") {
                    own_settings.insert("voice_keys".into(), Value::String(parts.join("+")));
                }
            }
            // V0.3.2 parity (`remote_library.py:356`): merge fixed-model 0416:0602 learned profiles
            // directly into the migrated fixed-model receiver remote instead of creating a duplicate!
            if (profile.vendor, profile.product) == RECEIVER_0416_0602
                && transport == ConnectionTransport::Usb
                && Self::is_fixed_model_profile(&profile)
            {
                if let Some(receiver) = existing_remotes
                    .iter_mut()
                    .find(|r| r.id == MIGRATED_RECEIVER_REMOTE_ID)
                {
                    if receiver.profiles.len() < MAX_PROFILES {
                        let base_id = profile.id.clone();
                        let mut next_pid = Self::deterministic_migrated_id(
                            "migrated-profile",
                            &format!("learned:{idx}:{base_id}"),
                        );
                        let mut bump = 1usize;
                        while receiver.profiles.iter().any(|p| p.id == next_pid) {
                            next_pid = Self::deterministic_migrated_id(
                                "migrated-profile",
                                &format!("learned:{idx}:{base_id}:{bump}"),
                            );
                            bump += 1;
                        }
                        profile.id = next_pid;
                        receiver.profiles.push(profile);
                        receiver.bind_protocol_voice_keys();
                        continue;
                    }
                }
            }
            if (profile.vendor, profile.product) == RECEIVER_0416_0602
                && transport == ConnectionTransport::Usb
            {
                own_settings
                    .entry("voice_source".to_string())
                    .or_insert_with(|| Value::String("trigger".into()));
            }
            let voice = VoiceConfig::from_v03_map(&own_settings);
            let active_profile_id = profile.id.clone();
            let name = if profile.name.trim().is_empty() {
                "遥控器".to_string()
            } else {
                profile.name.clone()
            };
            let vendor = profile.vendor;
            let product = profile.product;
            let remote_id = Self::deterministic_migrated_id(
                "migrated-remote",
                &format!("learned:{idx}:{active_profile_id}:{transport_raw}:{vendor:04x}:{product:04x}"),
            );
            extra_remotes.push(Remote {
                id: remote_id,
                name,
                connections: vec![Connection {
                    transport,
                    vendor,
                    product,
                    units: Vec::new(),
                    vendor_id_source: None,
                }],
                voice_protocol: None,
                voice,
                active_profile_id,
                profiles: vec![profile],
            });
        }
        if let Some(active_val) = obj.get("active") {
            let Some(active_str) = active_val.as_str() else {
                return Err(ModelError::Validation("开发期遥控器 active 字段无效".to_string()));
            };
            if !active_str.is_empty() && !seen_pids.contains(active_str) {
                return Err(ModelError::Validation("开发期遥控器 active 标识不存在".to_string()));
            }
        }
        existing_remotes.extend(extra_remotes);
        Ok(())
    }

    pub fn to_json_pretty(&self, platform: Option<&str>) -> Result<String, ModelError> {
        self.validate(platform)?;
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| ModelError::Json(e.to_string()))?;
        if text.len() as u64 > MAX_CONFIG_FILE_BYTES {
            return Err(ModelError::Validation(
                "配置总量超过 30 MB，请减少图片大小".to_string(),
            ));
        }
        Ok(text)
    }

    /// Loads `remotes.json` from `dir` (caller MUST already hold `ConfigStoreLock` when concurrent
    /// writes are possible), or migrates read-only from legacy `profiles.json` + `learned-remotes.json`.
    pub fn load_from_dir_unlocked(dir: &Path) -> Result<(Self, Option<PathBuf>), ModelError> {
        let primary = dir.join("remotes.json");
        if primary.exists() {
            let meta = fs::metadata(&primary).map_err(|e| ModelError::Io(e.to_string()))?;
            if meta.len() > MAX_CONFIG_FILE_BYTES {
                return Err(ModelError::Validation("配置文件过大".to_string()));
            }
            let text = fs::read_to_string(&primary).map_err(|e| ModelError::Io(e.to_string()))?;
            return Ok((Self::from_json_str(&text)?, Some(primary)));
        }
        let legacy = dir.join("profiles.json");
        let learned = dir.join("learned-remotes.json");
        let has_legacy = legacy.exists();
        let has_learned = learned.exists();
        if !has_legacy && !has_learned {
            return Ok((Self::default(), None));
        }

        let mut remotes: Vec<Remote> = Vec::new();
        let mut shared_settings: Map<String, Value> = Map::new();
        let mut migrated_source: Option<PathBuf> = None;

        if has_legacy {
            let meta = fs::metadata(&legacy).map_err(|e| ModelError::Io(e.to_string()))?;
            if meta.len() > MAX_CONFIG_FILE_BYTES {
                return Err(ModelError::Validation("配置文件过大".to_string()));
            }
            let text = fs::read_to_string(&legacy).map_err(|e| ModelError::Io(e.to_string()))?;
            let migrated = Self::from_json_str(&text)?;
            remotes.extend(migrated.remotes);
            shared_settings = migrated.settings;
            migrated_source = Some(legacy);
        }
        if has_learned {
            let meta = fs::metadata(&learned).map_err(|e| ModelError::Io(e.to_string()))?;
            if meta.len() > MAX_CONFIG_FILE_BYTES {
                return Err(ModelError::Validation("配置文件过大".to_string()));
            }
            let text = fs::read_to_string(&learned).map_err(|e| ModelError::Io(e.to_string()))?;
            let raw: Value = serde_json::from_str(&text)
                .map_err(|e| ModelError::Json(format!("开发期遥控器配置已损坏或无法读取：{e}")))?;
            let obj = raw
                .as_object()
                .ok_or_else(|| ModelError::Validation("开发期遥控器配置已损坏或无法读取".to_string()))?;
            Self::merge_learned_remotes_v1(obj, &mut remotes)?;
            if migrated_source.is_none() {
                migrated_source = Some(learned);
            }
        }

        // Deduplicate remote names just like V0.3.2 `remote_library.py:333`
        let mut used_names = BTreeSet::new();
        for r in &mut remotes {
            let base = if r.name.trim().is_empty() {
                "遥控器".to_string()
            } else {
                r.name.trim().to_string()
            };
            let mut candidate = base.clone();
            let mut suffix = 2usize;
            while !used_names.insert(candidate.clone()) {
                candidate = format!("{base} {suffix}");
                suffix += 1;
            }
            r.name = candidate;
        }
        let active = remotes.first().map(|r| r.id.clone()).unwrap_or_default();
        let lib = Self {
            version: SCHEMA_VERSION,
            remotes,
            active,
            settings: shared_settings,
        };
        lib.validate(None)?;
        Ok((lib, migrated_source))
    }

    /// Loads `remotes.json` from `dir` under a shared OS file lock (replaying any interrupted
    /// dual-file commit journal INSIDE the lock so readers never see mixed generations, and
    /// gracefully falling back to read-only access on read-only directories), or migrates
    /// read-only from legacy `profiles.json` + `learned-remotes.json`.
    pub fn load_from_dir(dir: &Path) -> Result<(Self, Option<PathBuf>), ModelError> {
        if !dir.exists() {
            return Ok((Self::default(), None));
        }
        let _lock = acquire_consistent_read_lock(dir)?;
        Self::load_from_dir_unlocked(dir)
    }

    pub fn save_to_dir_unlocked(
        &self,
        dir: &Path,
        platform: Option<&str>,
    ) -> Result<PathBuf, ModelError> {
        let text = self.to_json_pretty(platform)?;
        fs::create_dir_all(dir).map_err(|e| ModelError::Io(e.to_string()))?;
        let target = dir.join("remotes.json");
        atomic_write(&target, text.as_bytes())?;
        Ok(target)
    }

    pub fn save_to_dir(&self, dir: &Path, platform: Option<&str>) -> Result<PathBuf, ModelError> {
        let text = self.to_json_pretty(platform)?;
        let _lock = ConfigStoreLock::lock_exclusive(dir)?;
        recover_pending_commit_journal_unlocked(dir)?;
        let target = dir.join("remotes.json");
        atomic_write(&target, text.as_bytes())?;
        Ok(target)
    }

    /// Optimistic-concurrency save (R6-03): acquires the exclusive OS lock, replays any pending
    /// journal, checks that `remotes.json`'s on-disk fingerprint still matches `expected_fp` (when
    /// provided), writes atomically, and returns the new on-disk fingerprint.
    pub fn save_to_dir_if_unchanged(
        &self,
        dir: &Path,
        platform: Option<&str>,
        expected_fp: Option<&str>,
    ) -> Result<String, ModelError> {
        let text = self.to_json_pretty(platform)?;
        let _lock = ConfigStoreLock::lock_exclusive(dir)?;
        recover_pending_commit_journal_unlocked(dir)?;
        if let Some(want) = expected_fp {
            let current = remotes_file_fingerprint_unlocked(dir)?;
            if current != want {
                return Err(ModelError::Validation(
                    "配置文件已被其他进程（如命令行工具）修改，请刷新后再保存以避免覆盖外部更改"
                        .to_string(),
                ));
            }
        }
        let target = dir.join("remotes.json");
        atomic_write(&target, text.as_bytes())?;
        Ok(sha256_bytes_hex(text.as_bytes()))
    }

    /// Merges or replaces configuration from a parsed backup bundle, raw `remotes.json`, or legacy profile.
    pub fn apply_imported_payload(
        &mut self,
        payload: ImportedConfigPayload,
        replace: bool,
    ) -> Result<ImportSummary, ModelError> {
        match payload {
            ImportedConfigPayload::Remotes {
                remotes: mut incoming,
                active: incoming_active,
                scope,
                settings: incoming_settings,
                ..
            } => {
                if incoming.is_empty() && !(scope == "library" && (replace || self.remotes.is_empty())) {
                    return Err(ModelError::Validation("备份文件中没有可导入的遥控器".to_string()));
                }
                let summary = summarize_remotes(&incoming);
                // Strip security-sensitive updater feed overrides from imported backups so an
                // untrusted config file can never silently redirect software updates (Audit P1-6).
                let sanitized_settings = incoming_settings.map(|mut map| {
                    map.remove("update_feed_url");
                    map
                });
                let apply_settings = |dst: &mut Map<String, Value>, replace_mode: bool| {
                    if replace_mode {
                        let preserved_feed = dst.get("update_feed_url").cloned();
                        *dst = sanitized_settings.unwrap_or_default();
                        if let Some(feed) = preserved_feed {
                            dst.insert("update_feed_url".to_string(), feed);
                        }
                    } else if let Some(src) = sanitized_settings {
                        if dst.is_empty() {
                            *dst = src;
                        } else {
                            for (k, v) in src {
                                dst.entry(k).or_insert(v);
                            }
                        }
                    }
                };
                let is_explicit_full_library_replace =
                    replace && (scope == "library" || incoming.len() > 1);
                let full_library_replace =
                    self.remotes.is_empty() || is_explicit_full_library_replace;
                if full_library_replace {
                    if incoming.len() > MAX_REMOTES {
                        return Err(ModelError::Validation(format!(
                            "最多保存 {MAX_REMOTES} 只遥控器"
                        )));
                    }
                    let chosen_active = if incoming.is_empty() {
                        String::new()
                    } else if incoming.iter().any(|r| r.id == incoming_active) {
                        incoming_active
                    } else {
                        incoming[0].id.clone()
                    };
                    self.remotes = incoming;
                    self.active = chosen_active;
                    // Only erase existing local preferences on an explicit full-library replace;
                    // importing the first remote into an empty library preserves local settings!
                    apply_settings(&mut self.settings, is_explicit_full_library_replace);
                    return Ok(summary);
                }

                if replace && scope == "remote" && incoming.len() == 1 {
                    let mut single = incoming.remove(0);
                    if let Some(cur) = self.active_remote_mut() {
                        single.id = cur.id.clone();
                        *cur = single;
                        apply_settings(&mut self.settings, false);
                        return Ok(summary);
                    }
                }

                // Append / merge mode: avoid ID collisions and switch active to the imported primary remote.
                let mut existing_ids: BTreeSet<String> =
                    self.remotes.iter().map(|r| r.id.clone()).collect();
                if self.remotes.len() + incoming.len() > MAX_REMOTES {
                    return Err(ModelError::Validation(format!(
                        "导入后遥控器数量将超过上限（最多 {MAX_REMOTES} 只）"
                    )));
                }
                let mut new_active = String::new();
                for mut rem in incoming {
                    let was_primary = rem.id == incoming_active;
                    if existing_ids.contains(&rem.id) {
                        rem.id = new_id();
                    }
                    existing_ids.insert(rem.id.clone());
                    if was_primary || new_active.is_empty() {
                        new_active = rem.id.clone();
                    }
                    self.remotes.push(rem);
                }
                if !new_active.is_empty() {
                    self.active = new_active;
                }
                apply_settings(&mut self.settings, false);
                Ok(summary)
            }
            ImportedConfigPayload::Profile(mut profile) => {
                let summary = summarize_profile(&profile);
                if self.remotes.is_empty() {
                    let profile_id = if profile.id.is_empty() {
                        new_id()
                    } else {
                        profile.id.clone()
                    };
                    profile.id = profile_id.clone();
                    let remote_id = new_id();
                    let uses_bundled = (profile.vendor, profile.product) == RECEIVER_0416_0602;
                    let remote_name = if profile.name.trim().is_empty() {
                        "导入的遥控器".to_string()
                    } else {
                        profile.name.clone()
                    };
                    let remote = Remote {
                        id: remote_id.clone(),
                        name: remote_name,
                        connections: vec![Connection {
                            transport: ConnectionTransport::Usb,
                            vendor: profile.vendor,
                            product: profile.product,
                            units: Vec::new(),
                            vendor_id_source: None,
                        }],
                        voice_protocol: uses_bundled.then_some(VoiceProtocolId::Usb04160602),
                        voice: VoiceConfig::default(),
                        active_profile_id: profile_id,
                        profiles: vec![profile],
                    };
                    self.remotes.push(remote);
                    self.active = remote_id;
                    return Ok(summary);
                }

                let remote = self
                    .active_remote_mut()
                    .ok_or_else(|| ModelError::Validation("缺少当前遥控器".to_string()))?;
                if replace {
                    if let Some(cur) = remote.active_profile_mut() {
                        profile.id = cur.id.clone();
                        *cur = profile;
                    }
                } else {
                    if remote.profiles.len() >= MAX_PROFILES {
                        return Err(ModelError::Validation(format!(
                            "每只遥控器最多保存 {MAX_PROFILES} 个配置方案"
                        )));
                    }
                    let existing_pids: BTreeSet<String> =
                        remote.profiles.iter().map(|p| p.id.clone()).collect();
                    if profile.id.is_empty() || existing_pids.contains(&profile.id) {
                        profile.id = new_id();
                    }
                    let new_pid = profile.id.clone();
                    remote.profiles.push(profile);
                    remote.active_profile_id = new_pid;
                }
                Ok(summary)
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Self-contained Backup Export & Smart Multi-Format Import
// ---------------------------------------------------------------------------

fn default_backup_scope() -> String {
    "remote".to_string()
}

/// Complete self-contained backup bundle (`10remotehub.backup.v1`):
/// embeds remote connections, voice settings, all profiles + embedded photos,
/// all button gestures + app layers, and every button's initial hardware `raw_packet`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemoteBackupBundle {
    pub format: String,
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub app_version: String,
    #[serde(default)]
    pub exported_at: u64,
    #[serde(default = "default_backup_scope")]
    pub scope: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub active: String,
    pub remotes: Vec<Remote>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_focus: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportSummary {
    pub imported_remotes: usize,
    pub imported_profiles: usize,
    pub imported_buttons: usize,
    pub raw_packets_present: usize,
    pub photos_present: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ImportedConfigPayload {
    Remotes {
        remotes: Vec<Remote>,
        active: String,
        scope: String,
        from_backup: bool,
        settings: Option<Map<String, Value>>,
        chat_focus: Option<Value>,
    },
    Profile(Profile),
}

/// Cross-process OS-backed file lock (`flock` on Unix, `LockFileEx` on Windows).
/// Never stolen while a live process holds it, never unlinked on drop, and released automatically
/// by the OS kernel if a process crashes.
pub struct ConfigStoreLock {
    _file: fs::File,
}

#[cfg(unix)]
mod os_file_lock {
    use std::fs::File;
    use std::io;
    use std::os::unix::io::AsRawFd;

    const LOCK_SH: i32 = 1;
    const LOCK_EX: i32 = 2;
    const LOCK_NB: i32 = 4;

    unsafe extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
    }

    pub fn lock(file: &File, exclusive: bool, non_blocking: bool) -> io::Result<bool> {
        let mut op = if exclusive { LOCK_EX } else { LOCK_SH };
        if non_blocking {
            op |= LOCK_NB;
        }
        loop {
            let rc = unsafe { flock(file.as_raw_fd(), op) };
            if rc == 0 {
                return Ok(true);
            }
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            if non_blocking && err.kind() == io::ErrorKind::WouldBlock {
                return Ok(false);
            }
            return Err(err);
        }
    }
}

#[cfg(windows)]
mod os_file_lock {
    use std::ffi::c_void;
    use std::fs::File;
    use std::io;
    use std::os::windows::io::AsRawHandle;

    const LOCKFILE_FAIL_IMMEDIATELY: u32 = 0x0000_0001;
    const LOCKFILE_EXCLUSIVE_LOCK: u32 = 0x0000_0002;
    const ERROR_LOCK_VIOLATION: i32 = 33;

    #[repr(C)]
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        h_event: *mut c_void,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LockFileEx(
            h_file: *mut c_void,
            dw_flags: u32,
            dw_reserved: u32,
            n_number_of_bytes_to_lock_low: u32,
            n_number_of_bytes_to_lock_high: u32,
            lp_overlapped: *mut Overlapped,
        ) -> i32;
    }

    pub fn lock(file: &File, exclusive: bool, non_blocking: bool) -> io::Result<bool> {
        let mut flags = 0u32;
        if exclusive {
            flags |= LOCKFILE_EXCLUSIVE_LOCK;
        }
        if non_blocking {
            flags |= LOCKFILE_FAIL_IMMEDIATELY;
        }
        let mut ov = Overlapped {
            internal: 0,
            internal_high: 0,
            offset: 0,
            offset_high: 0,
            h_event: std::ptr::null_mut(),
        };
        let ok = unsafe {
            LockFileEx(
                file.as_raw_handle(),
                flags,
                0,
                u32::MAX,
                u32::MAX,
                &mut ov,
            )
        };
        if ok != 0 {
            return Ok(true);
        }
        let err = io::Error::last_os_error();
        if non_blocking && err.raw_os_error() == Some(ERROR_LOCK_VIOLATION) {
            return Ok(false);
        }
        Err(err)
    }
}

/// Non-blocking OS-backed exclusive file lock helper (used for desktop primary-instance ownership).
pub fn try_lock_exclusive_file(lock_path: &Path) -> std::io::Result<Option<fs::File>> {
    if let Some(parent) = lock_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    if os_file_lock::lock(&file, true, true)? {
        Ok(Some(file))
    } else {
        Ok(None)
    }
}

fn is_readonly_or_permission_io_err(e: &std::io::Error) -> bool {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        return true;
    }
    #[cfg(unix)]
    if matches!(e.raw_os_error(), Some(13 | 30)) {
        // EACCES = 13, EROFS = 30
        return true;
    }
    #[cfg(windows)]
    if matches!(e.raw_os_error(), Some(5 | 19)) {
        // ERROR_ACCESS_DENIED = 5, ERROR_WRITE_PROTECT = 19
        return true;
    }
    false
}

impl ConfigStoreLock {
    fn open_and_lock(config_dir: &Path, exclusive: bool) -> Result<Self, ModelError> {
        fs::create_dir_all(config_dir).map_err(|e| ModelError::Io(e.to_string()))?;
        let lock_path = config_dir.join(".remotehub-commit.lock");
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| ModelError::Io(format!("无法打开配置锁文件：{e}")))?;
        os_file_lock::lock(&file, exclusive, false)
            .map_err(|e| ModelError::Io(format!("无法获取配置锁：{e}")))?;
        Ok(Self { _file: file })
    }

    pub fn lock_exclusive(config_dir: &Path) -> Result<Self, ModelError> {
        Self::open_and_lock(config_dir, true)
    }

    pub fn lock_shared(config_dir: &Path) -> Result<Self, ModelError> {
        Self::open_and_lock(config_dir, false)
    }

    /// Acquire a shared OS lock without requiring write permission on read-only directories (R6-23):
    /// - If `.remotehub-commit.lock` already exists, open read-only and take a shared OS lock.
    /// - If it does not exist, try creating it; if the directory is read-only / permission-denied,
    ///   return `Ok(None)` so read-only commands (`config validate`, `remotes list`) still work.
    pub fn lock_shared_or_readonly(config_dir: &Path) -> Result<Option<Self>, ModelError> {
        let lock_path = config_dir.join(".remotehub-commit.lock");
        match fs::OpenOptions::new().read(true).open(&lock_path) {
            Ok(file) => {
                os_file_lock::lock(&file, false, false)
                    .map_err(|e| ModelError::Io(format!("无法获取配置读锁：{e}")))?;
                return Ok(Some(Self { _file: file }));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) if is_readonly_or_permission_io_err(&e) => return Ok(None),
            Err(e) => return Err(ModelError::Io(format!("无法打开配置锁文件：{e}"))),
        }
        match fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
        {
            Ok(file) => {
                os_file_lock::lock(&file, false, false)
                    .map_err(|e| ModelError::Io(format!("无法获取配置读锁：{e}")))?;
                Ok(Some(Self { _file: file }))
            }
            Err(e) if is_readonly_or_permission_io_err(&e) => Ok(None),
            Err(e) => Err(ModelError::Io(format!("无法打开配置锁文件：{e}"))),
        }
    }
}

const COMMIT_JOURNAL_FILE: &str = ".remotehub-commit.journal";
const PENDING_REMOTES_FILE: &str = ".remotes.json.pending";
const PENDING_CHAT_FOCUS_FILE: &str = ".chat-focus.json.pending";

pub fn sha256_bytes_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Fingerprint of `remotes.json` bytes on disk (`"missing"` if absent). Caller MUST hold a store lock.
pub fn remotes_file_fingerprint_unlocked(config_dir: &Path) -> Result<String, ModelError> {
    let path = config_dir.join("remotes.json");
    match fs::read(&path) {
        Ok(bytes) => Ok(sha256_bytes_hex(&bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok("missing".to_string()),
        Err(e) => Err(ModelError::Io(e.to_string())),
    }
}

/// Fingerprint of `chat-focus.json` bytes on disk (`"missing"` if absent). Caller MUST hold a store lock.
pub fn chat_focus_file_fingerprint_unlocked(config_dir: &Path) -> Result<String, ModelError> {
    let path = config_dir.join("chat-focus.json");
    match fs::read(&path) {
        Ok(bytes) => Ok(sha256_bytes_hex(&bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok("missing".to_string()),
        Err(e) => Err(ModelError::Io(e.to_string())),
    }
}

fn remove_file_strict(path: &Path) -> Result<(), ModelError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(ModelError::Io(format!(
            "无法清理配置事务文件 {}：{e}",
            path.display()
        ))),
    }
}

/// Finish any interrupted dual-file commit whose journal marker was durably committed before a
/// process crash. Caller MUST already hold `ConfigStoreLock::lock_exclusive(config_dir)`.
/// Propagates cleanup/unlink failures so read-only directories never spin indefinitely (R7-03)!
pub fn recover_pending_commit_journal_unlocked(config_dir: &Path) -> Result<(), ModelError> {
    let journal = config_dir.join(COMMIT_JOURNAL_FILE);
    if !journal.exists() {
        return Ok(());
    }
    let pending_rem = config_dir.join(PENDING_REMOTES_FILE);
    let pending_cf = config_dir.join(PENDING_CHAT_FOCUS_FILE);
    if pending_rem.exists() {
        let bytes = fs::read(&pending_rem).map_err(|e| ModelError::Io(e.to_string()))?;
        atomic_write(&config_dir.join("remotes.json"), &bytes)?;
        remove_file_strict(&pending_rem)?;
    }
    if pending_cf.exists() {
        let bytes = fs::read(&pending_cf).map_err(|e| ModelError::Io(e.to_string()))?;
        atomic_write(&config_dir.join("chat-focus.json"), &bytes)?;
        remove_file_strict(&pending_cf)?;
    }
    remove_file_strict(&journal)?;
    sync_dir_best_effort(config_dir);
    Ok(())
}

/// Acquire a shared (or read-only fallback) lock while guaranteeing that NO pending crash-recovery
/// journal exists when the lock is returned (R6-02, R7-03). Bounded retries prevent infinite loops
/// if the directory is read-only or another process keeps re-creating a journal!
fn acquire_consistent_read_lock(config_dir: &Path) -> Result<Option<ConfigStoreLock>, ModelError> {
    for _ in 0..4 {
        let lock = ConfigStoreLock::lock_shared_or_readonly(config_dir)?;
        if !config_dir.join(COMMIT_JOURNAL_FILE).exists() {
            return Ok(lock);
        }
        drop(lock);
        let _ex = ConfigStoreLock::lock_exclusive(config_dir)?;
        recover_pending_commit_journal_unlocked(config_dir)?;
    }
    Err(ModelError::Io(
        "配置目录中存在未清理的事务日志，无法在当前权限下安全恢复；请检查目录写权限后重试。"
            .to_string(),
    ))
}

/// Combined load result for `remotes.json` (plus optional legacy source path) and raw `chat-focus.json`.
pub type LoadedLibraryAndChatFocus = (
    Result<(RemoteLibrary, Option<PathBuf>), ModelError>,
    Result<Option<String>, ModelError>,
);

/// Read BOTH `remotes.json` (or legacy migration) AND raw `chat-focus.json` under a single shared
/// OS lock after verifying & replaying any interrupted commit journal INSIDE the lock (R6-02).
pub fn load_library_and_chat_focus_raw(config_dir: &Path) -> LoadedLibraryAndChatFocus {
    if !config_dir.exists() {
        return (Ok((RemoteLibrary::default(), None)), Ok(None));
    }
    let _lock = match acquire_consistent_read_lock(config_dir) {
        Ok(l) => l,
        Err(e) => return (Err(e.clone()), Err(e)),
    };
    let lib_res = RemoteLibrary::load_from_dir_unlocked(config_dir);
    let cf_res = match fs::read_to_string(config_dir.join("chat-focus.json")) {
        Ok(raw) => Ok(Some(raw)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ModelError::Io(e.to_string())),
    };
    (lib_res, cf_res)
}

/// Read `remotes.json`, `chat-focus.json`, and BOTH on-disk SHA-256 fingerprints under one
/// consistent shared OS lock (used by `RuntimeEngine` for dual-file optimistic concurrency R8-03).
pub fn load_library_and_chat_focus_with_fingerprints(
    config_dir: &Path,
) -> (LoadedLibraryAndChatFocus, Option<String>, Option<String>) {
    if !config_dir.exists() {
        return (
            (Ok((RemoteLibrary::default(), None)), Ok(None)),
            Some("missing".to_string()),
            Some("missing".to_string()),
        );
    }
    let _lock = match acquire_consistent_read_lock(config_dir) {
        Ok(l) => l,
        Err(e) => return ((Err(e.clone()), Err(e)), None, None),
    };
    let lib_fp = remotes_file_fingerprint_unlocked(config_dir).ok();
    let cf_fp = chat_focus_file_fingerprint_unlocked(config_dir).ok();
    let lib_res = RemoteLibrary::load_from_dir_unlocked(config_dir);
    let cf_res = match fs::read_to_string(config_dir.join("chat-focus.json")) {
        Ok(raw) => Ok(Some(raw)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ModelError::Io(e.to_string())),
    };
    ((lib_res, cf_res), lib_fp, cf_fp)
}

/// Read `remotes.json`, its on-disk SHA-256 fingerprint, AND raw `chat-focus.json` under one
/// consistent shared OS lock (used by `RuntimeEngine` for optimistic concurrency protection R6-03).
pub fn load_library_chat_focus_and_fingerprint(
    config_dir: &Path,
) -> (LoadedLibraryAndChatFocus, Option<String>) {
    let (loaded, lib_fp, _) = load_library_and_chat_focus_with_fingerprints(config_dir);
    (loaded, lib_fp)
}

/// Read raw `chat-focus.json` and its on-disk SHA-256 fingerprint under one shared OS lock (R8-03).
pub fn load_chat_focus_raw_with_fingerprint(
    config_dir: &Path,
) -> Result<(Option<String>, String), ModelError> {
    if !config_dir.exists() {
        return Ok((None, "missing".to_string()));
    }
    let _lock = acquire_consistent_read_lock(config_dir)?;
    let fp = chat_focus_file_fingerprint_unlocked(config_dir)?;
    let raw = match fs::read_to_string(config_dir.join("chat-focus.json")) {
        Ok(raw) => Some(raw),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(ModelError::Io(e.to_string())),
    };
    Ok((raw, fp))
}

/// Read raw `chat-focus.json` under a shared OS lock after recovering any pending commit journal.
pub fn load_chat_focus_raw(config_dir: &Path) -> Result<Option<String>, ModelError> {
    Ok(load_chat_focus_raw_with_fingerprint(config_dir)?.0)
}

/// Write `chat-focus.json` alone under the shared exclusive `ConfigStoreLock` verifying BOTH
/// `chat-focus.json` AND `remotes.json` fingerprints (when provided) so an external change to
/// `remotes.json`'s `voice.auto_focus` can NEVER diverge from `chat-focus.json` (R8-03, R9-02)!
pub fn commit_chat_focus_only_checked(
    config_dir: &Path,
    chat_focus_json: &str,
    expected_cf_fp: Option<&str>,
    expected_lib_fp: Option<&str>,
) -> Result<String, ModelError> {
    let _lock = ConfigStoreLock::lock_exclusive(config_dir)?;
    recover_pending_commit_journal_unlocked(config_dir)?;
    if let Some(want_lib) = expected_lib_fp {
        let current_lib = remotes_file_fingerprint_unlocked(config_dir)?;
        if current_lib != want_lib {
            return Err(ModelError::Validation(
                "主配置文件已被其他进程（如命令行工具）修改，请刷新后再保存聊天输入框设置以避免状态不一致"
                    .to_string(),
            ));
        }
    }
    if let Some(want) = expected_cf_fp {
        let current = chat_focus_file_fingerprint_unlocked(config_dir)?;
        if current != want {
            return Err(ModelError::Validation(
                "聊天输入框配置文件已被外部修改，请刷新后再保存以避免覆盖外部更改".to_string(),
            ));
        }
    }
    atomic_write(&config_dir.join("chat-focus.json"), chat_focus_json.as_bytes())?;
    Ok(sha256_bytes_hex(chat_focus_json.as_bytes()))
}

/// Write `chat-focus.json` alone under the shared exclusive `ConfigStoreLock` with optional CAS check (R8-03).
pub fn commit_chat_focus_only_if_unchanged(
    config_dir: &Path,
    chat_focus_json: &str,
    expected_cf_fp: Option<&str>,
) -> Result<String, ModelError> {
    commit_chat_focus_only_checked(config_dir, chat_focus_json, expected_cf_fp, None)
}

/// Write `chat-focus.json` alone under the shared exclusive `ConfigStoreLock` so chat-only saves
/// never race with library commits or IPC reloads.
pub fn commit_chat_focus_only(config_dir: &Path, chat_focus_json: &str) -> Result<(), ModelError> {
    commit_chat_focus_only_if_unchanged(config_dir, chat_focus_json, None)?;
    Ok(())
}

/// Caller-locked dual-file commit (used by CLI read-modify-write transactions holding `ConfigStoreLock`).
pub fn commit_library_and_chat_focus_unlocked(
    config_dir: &Path,
    lib: &RemoteLibrary,
    platform: Option<&str>,
    chat_focus_json: Option<&str>,
) -> Result<PathBuf, ModelError> {
    let lib_text = lib.to_json_pretty(platform)?;
    recover_pending_commit_journal_unlocked(config_dir)?;
    let remotes_path = config_dir.join("remotes.json");
    let Some(cf_text) = chat_focus_json else {
        atomic_write(&remotes_path, lib_text.as_bytes())?;
        return Ok(remotes_path);
    };

    let prev_remotes: Option<Vec<u8>> = match fs::read(&remotes_path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            return Err(ModelError::Io(format!(
                "读取现有 remotes.json 备份失败：{e}"
            )));
        }
    };

    // Stage BOTH payloads durably and publish the journal marker so any mid-commit crash recovers
    // to the exact same generation on the next read or write!
    let pending_rem = config_dir.join(PENDING_REMOTES_FILE);
    let pending_cf = config_dir.join(PENDING_CHAT_FOCUS_FILE);
    let journal = config_dir.join(COMMIT_JOURNAL_FILE);
    atomic_write(&pending_rem, lib_text.as_bytes())?;
    if let Err(e) = atomic_write(&pending_cf, cf_text.as_bytes()) {
        let _ = fs::remove_file(&pending_rem);
        return Err(e);
    }
    if let Err(e) = atomic_write(&journal, br#"{"v":1}"#) {
        let _ = fs::remove_file(&pending_rem);
        let _ = fs::remove_file(&pending_cf);
        return Err(e);
    }

    if let Err(rem_err) = atomic_write(&remotes_path, lib_text.as_bytes()) {
        let _ = fs::remove_file(&journal);
        let _ = fs::remove_file(&pending_rem);
        let _ = fs::remove_file(&pending_cf);
        return Err(rem_err);
    }

    let cf_path = config_dir.join("chat-focus.json");
    if let Err(cf_err) = atomic_write(&cf_path, cf_text.as_bytes()) {
        let rb_res = match prev_remotes {
            Some(orig) => atomic_write(&remotes_path, &orig),
            None => match fs::remove_file(&remotes_path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(ModelError::Io(e.to_string())),
            },
        };
        let _ = fs::remove_file(&journal);
        let _ = fs::remove_file(&pending_rem);
        let _ = fs::remove_file(&pending_cf);
        return match rb_res {
            Ok(()) => Err(ModelError::Io(format!(
                "写入 chat-focus.json 失败（已回滚 remotes.json）：{cf_err}"
            ))),
            Err(rb_err) => Err(ModelError::Io(format!(
                "写入 chat-focus.json 失败（{cf_err}），且回滚 remotes.json 也失败（{rb_err}）"
            ))),
        };
    }

    let _ = fs::remove_file(&journal);
    let _ = fs::remove_file(&pending_rem);
    let _ = fs::remove_file(&pending_cf);
    Ok(remotes_path)
}

/// Transactionally commit `remotes.json` and (optionally) `chat-focus.json` together under an
/// OS-backed exclusive file lock with crash-recoverable journaling.
pub fn commit_library_and_chat_focus(
    config_dir: &Path,
    lib: &RemoteLibrary,
    platform: Option<&str>,
    chat_focus_json: Option<&str>,
) -> Result<PathBuf, ModelError> {
    let _ = lib.to_json_pretty(platform)?;
    let _lock = ConfigStoreLock::lock_exclusive(config_dir)?;
    commit_library_and_chat_focus_unlocked(config_dir, lib, platform, chat_focus_json)
}

/// Dual-file optimistic-concurrency transactional commit (R7-01, R8-03): acquires the exclusive OS
/// lock, replays any interrupted journal, verifies BOTH `remotes.json` and `chat-focus.json`
/// fingerprints (when provided), commits atomically, and returns `(new_lib_fp, new_cf_fp)`.
pub fn commit_library_and_chat_focus_checked(
    config_dir: &Path,
    lib: &RemoteLibrary,
    platform: Option<&str>,
    chat_focus_json: Option<&str>,
    expected_lib_fp: Option<&str>,
    expected_cf_fp: Option<&str>,
) -> Result<(String, Option<String>), ModelError> {
    let lib_text = lib.to_json_pretty(platform)?;
    let _lock = ConfigStoreLock::lock_exclusive(config_dir)?;
    recover_pending_commit_journal_unlocked(config_dir)?;
    if let Some(want) = expected_lib_fp {
        let current = remotes_file_fingerprint_unlocked(config_dir)?;
        if current != want {
            return Err(ModelError::Validation(
                "配置文件已被其他进程（如命令行工具）修改，请刷新后再保存以避免覆盖外部更改"
                    .to_string(),
            ));
        }
    }
    if let Some(want_cf) = expected_cf_fp {
        let current_cf = chat_focus_file_fingerprint_unlocked(config_dir)?;
        if current_cf != want_cf {
            return Err(ModelError::Validation(
                "聊天输入框配置文件已被外部修改，请刷新后再保存以避免覆盖外部更改".to_string(),
            ));
        }
    }
    commit_library_and_chat_focus_unlocked(config_dir, lib, platform, chat_focus_json)?;
    let new_cf_fp = chat_focus_json.map(|s| sha256_bytes_hex(s.as_bytes()));
    Ok((sha256_bytes_hex(lib_text.as_bytes()), new_cf_fp))
}

/// Optimistic-concurrency transactional dual-file commit (R7-01): acquires the exclusive OS lock,
/// replays any interrupted journal, verifies `remotes.json`'s on-disk fingerprint still matches
/// `expected_fp` (when provided), commits both files atomically, and returns the new `remotes.json`
/// SHA-256 fingerprint!
pub fn commit_library_and_chat_focus_if_unchanged(
    config_dir: &Path,
    lib: &RemoteLibrary,
    platform: Option<&str>,
    chat_focus_json: Option<&str>,
    expected_fp: Option<&str>,
) -> Result<String, ModelError> {
    Ok(commit_library_and_chat_focus_checked(
        config_dir,
        lib,
        platform,
        chat_focus_json,
        expected_fp,
        None,
    )?
    .0)
}

fn enrich_remote_for_backup(remote: &Remote) -> Remote {
    let mut cloned = remote.clone();
    let (default_vendor, default_product, default_transport) = cloned
        .connections
        .first()
        .map(|c| {
            let t = match c.transport {
                ConnectionTransport::Usb => {
                    if c.is_bundled_receiver() {
                        "usb_direct"
                    } else {
                        "os_hid"
                    }
                }
                ConnectionTransport::Bluetooth => "os_hid",
            };
            (c.vendor, c.product, t)
        })
        .unwrap_or((RECEIVER_0416_0602.0, RECEIVER_0416_0602.1, "os_hid"));

    for profile in &mut cloned.profiles {
        let v = if profile.vendor != 0 {
            profile.vendor
        } else {
            default_vendor
        };
        let p = if profile.product != 0 {
            profile.product
        } else {
            default_product
        };
        for btn in &mut profile.buttons {
            if btn.raw_packet.is_none() && !btn.trigger.is_empty() {
                btn.raw_packet =
                    RawKeyPacket::derive_from_trigger(&btn.trigger, v, p, default_transport);
            }
        }
    }
    cloned
}

fn repair_profile_from_raw_packets(profile: &mut Profile) {
    for btn in &mut profile.buttons {
        if btn.configurable() && btn.trigger.is_empty() {
            if let Some(code) = btn
                .raw_packet
                .as_ref()
                .and_then(RawKeyPacket::canonical_trigger)
            {
                btn.trigger = code;
            }
        }
    }
}

fn summarize_profile(profile: &Profile) -> ImportSummary {
    let raw_packets_present = profile
        .buttons
        .iter()
        .filter(|b| b.raw_packet.as_ref().is_some_and(|p| !p.is_empty()))
        .count();
    ImportSummary {
        imported_remotes: 0,
        imported_profiles: 1,
        imported_buttons: profile.buttons.len(),
        raw_packets_present,
        photos_present: usize::from(!profile.image.trim().is_empty()),
    }
}

fn summarize_remotes(remotes: &[Remote]) -> ImportSummary {
    let mut imported_profiles = 0usize;
    let mut imported_buttons = 0usize;
    let mut raw_packets_present = 0usize;
    let mut photos_present = 0usize;
    for r in remotes {
        for p in &r.profiles {
            imported_profiles += 1;
            imported_buttons += p.buttons.len();
            if !p.image.trim().is_empty() {
                photos_present += 1;
            }
            raw_packets_present += p
                .buttons
                .iter()
                .filter(|b| b.raw_packet.as_ref().is_some_and(|pkt| !pkt.is_empty()))
                .count();
        }
    }
    ImportSummary {
        imported_remotes: remotes.len(),
        imported_profiles,
        imported_buttons,
        raw_packets_present,
        photos_present,
    }
}

impl RemoteBackupBundle {
    /// Builds a self-contained single-remote backup including photo(s), settings, and every button's raw packet.
    pub fn from_remote(remote: &Remote, app_version: &str, exported_at: u64) -> Self {
        let enriched = enrich_remote_for_backup(remote);
        Self {
            format: BACKUP_FORMAT_V1.to_string(),
            schema_version: SCHEMA_VERSION,
            app_version: app_version.to_string(),
            exported_at,
            scope: "remote".to_string(),
            active: enriched.id.clone(),
            remotes: vec![enriched],
            settings: None,
            chat_focus: None,
        }
    }

    /// Builds a self-contained full-library backup containing all remotes, global settings, photos, and raw key packets.
    pub fn from_library(lib: &RemoteLibrary, app_version: &str, exported_at: u64) -> Self {
        Self::from_library_full(lib, None, app_version, exported_at)
    }

    /// Builds a self-contained full-library backup also preserving `chat-focus.json` preferences.
    pub fn from_library_full(
        lib: &RemoteLibrary,
        chat_focus: Option<Value>,
        app_version: &str,
        exported_at: u64,
    ) -> Self {
        let remotes: Vec<Remote> = lib.remotes.iter().map(enrich_remote_for_backup).collect();
        Self {
            format: BACKUP_FORMAT_V1.to_string(),
            schema_version: SCHEMA_VERSION,
            app_version: app_version.to_string(),
            exported_at,
            scope: "library".to_string(),
            active: lib.active.clone(),
            remotes,
            settings: (!lib.settings.is_empty()).then(|| lib.settings.clone()),
            chat_focus,
        }
    }

    pub fn validate(&self, platform: Option<&str>) -> Result<(), ModelError> {
        if self.format != BACKUP_FORMAT_V1 {
            return Err(ModelError::Validation("不支持的备份文件格式".to_string()));
        }
        // Full-library backups (`scope == "library"`) may legitimately contain 0 remotes so
        // saved preferences & chat-focus survive export/restore (R7-08).
        if self.scope != "library" && self.remotes.is_empty() {
            return Err(ModelError::Validation(format!(
                "备份文件需包含 1–{MAX_REMOTES} 只遥控器"
            )));
        }
        if self.remotes.len() > MAX_REMOTES {
            return Err(ModelError::Validation(format!(
                "备份文件最多包含 {MAX_REMOTES} 只遥控器"
            )));
        }
        if !self.active.is_empty() && !self.remotes.iter().any(|r| r.id == self.active) {
            return Err(ModelError::Validation(
                "备份文件中的 active 遥控器标识不存在".to_string(),
            ));
        }
        let mut ids = BTreeSet::new();
        for r in &self.remotes {
            r.validate(platform)?;
            if !ids.insert(r.id.as_str()) {
                return Err(ModelError::Validation("备份文件中的遥控器标识重复".to_string()));
            }
        }
        Ok(())
    }

    pub fn to_json_pretty(&self, platform: Option<&str>) -> Result<String, ModelError> {
        self.validate(platform)?;
        let text =
            serde_json::to_string_pretty(self).map_err(|e| ModelError::Json(e.to_string()))?;
        if text.len() as u64 > MAX_CONFIG_FILE_BYTES {
            return Err(ModelError::Validation(
                "备份文件超过 30 MB，请适当压缩遥控器图片大小".to_string(),
            ));
        }
        Ok(text)
    }
}

/// Transparently parses ANY supported export or config JSON:
/// 1. Full self-contained backup (`10remotehub.backup.v1`, single remote or full library)
/// 2. Full `remotes.json` (v0.3.x / v1.0) or legacy `0.2.0` `profiles.json`
/// 3. Legacy single-profile JSON (`"导出按键…"` file)
pub fn parse_import_json(
    raw_json: &str,
    platform: Option<&str>,
) -> Result<ImportedConfigPayload, ModelError> {
    if raw_json.len() as u64 > MAX_CONFIG_FILE_BYTES {
        return Err(ModelError::Validation("导入文件超过 30 MB 上限".to_string()));
    }
    let root: Value =
        serde_json::from_str(raw_json).map_err(|e| ModelError::Json(e.to_string()))?;
    let obj = root
        .as_object()
        .ok_or_else(|| ModelError::Validation("导入文件必须是 JSON 对象".to_string()))?;

    // 1. Self-contained backup bundle (`10remotehub.backup.v1`)
    if let Some(fmt) = obj.get("format").and_then(Value::as_str) {
        if fmt != BACKUP_FORMAT_V1 {
            return Err(ModelError::Validation(format!(
                "不支持的备份格式：{fmt}"
            )));
        }
        let raw_remotes = obj
            .get("remotes")
            .and_then(Value::as_array)
            .ok_or_else(|| ModelError::Validation("备份文件缺少遥控器配置".to_string()))?;
        let mut remotes = Vec::with_capacity(raw_remotes.len());
        for raw_remote in raw_remotes {
            let mut rem = parse_or_migrate_remote(raw_remote)?;
            for p in &mut rem.profiles {
                repair_profile_from_raw_packets(p);
            }
            rem.validate(platform)?;
            remotes.push(rem);
        }
        // Strictly validate `active` type and membership (R7-06): never coerce non-strings like `42`!
        let active = match obj.get("active") {
            None => String::new(),
            Some(Value::String(s)) => s.clone(),
            Some(_) => {
                return Err(ModelError::Validation(
                    "备份文件中的 active 字段格式无效（必须为字符串）".to_string(),
                ));
            }
        };
        if !active.is_empty() && !remotes.iter().any(|r| r.id == active) {
            return Err(ModelError::Validation(
                "备份文件中的 active 遥控器标识不存在".to_string(),
            ));
        }
        let scope = match obj.get("scope") {
            None => {
                if remotes.len() == 1 {
                    "remote".to_string()
                } else {
                    "library".to_string()
                }
            }
            Some(Value::String(s)) if s == "library" || s == "remote" => s.clone(),
            Some(_) => {
                return Err(ModelError::Validation(
                    "备份文件中的 scope 字段无效（仅支持 library 或 remote）".to_string(),
                ));
            }
        };
        if scope == "remote" && remotes.len() != 1 {
            return Err(ModelError::Validation(
                "单遥控器备份（scope=remote）必须且只能包含 1 只遥控器".to_string(),
            ));
        }
        let settings = match obj.get("settings") {
            None => None,
            Some(Value::Object(m)) => Some(m.clone()),
            Some(_) => {
                return Err(ModelError::Validation(
                    "备份文件中的 settings 字段格式无效（必须为 JSON 对象）".to_string(),
                ));
            }
        };
        let chat_focus = match obj.get("chat_focus") {
            None => None,
            Some(v) if v.is_object() => Some(v.clone()),
            Some(_) => {
                return Err(ModelError::Validation(
                    "备份文件中的 chat_focus 字段格式无效（必须为 JSON 对象）".to_string(),
                ));
            }
        };
        // Reject library-global fields (`chat_focus` / non-empty `settings`) inside single-remote backups (R7-07)!
        if scope == "remote" && (chat_focus.is_some() || settings.as_ref().is_some_and(|s| !s.is_empty())) {
            return Err(ModelError::Validation(
                "单遥控器备份（scope=remote）不允许携带全局 settings 或 chat_focus 字段".to_string(),
            ));
        }
        return Ok(ImportedConfigPayload::Remotes {
            remotes,
            active,
            scope,
            from_backup: true,
            settings,
            chat_focus,
        });
    }

    // 2. Full `remotes.json` (v0.3.x / v2) or v0.2.0 `profiles.json`
    if obj.get("remotes").is_some()
        || (obj.get("version").and_then(Value::as_u64) == Some(1)
            && obj.get("profiles").is_some())
    {
        let mut lib = RemoteLibrary::from_json_str(raw_json)?;
        for rem in &mut lib.remotes {
            for p in &mut rem.profiles {
                repair_profile_from_raw_packets(p);
            }
            rem.validate(platform)?;
        }
        return Ok(ImportedConfigPayload::Remotes {
            remotes: lib.remotes,
            active: lib.active,
            scope: "library".to_string(),
            from_backup: false,
            settings: (!lib.settings.is_empty()).then_some(lib.settings),
            chat_focus: None,
        });
    }

    // 3. Legacy single-profile JSON (`"buttons"` array)
    if obj.get("buttons").and_then(Value::as_array).is_some() {
        let mut clean = root.clone();
        if let Some(pm) = clean.as_object_mut() {
            pm.remove("serial");
        }
        let mut profile: Profile =
            serde_json::from_value(clean).map_err(|e| ModelError::Json(e.to_string()))?;
        repair_profile_from_raw_packets(&mut profile);
        profile.validate(platform)?;
        return Ok(ImportedConfigPayload::Profile(profile));
    }

    Err(ModelError::Validation(
        "无法识别的配置文件格式（支持完整备份、remotes.json 或单方案配置）".to_string(),
    ))
}

fn parse_or_migrate_remote(raw: &Value) -> Result<Remote, ModelError> {
    let obj = raw
        .as_object()
        .ok_or_else(|| ModelError::Validation("遥控器格式无效".to_string()))?;

    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(new_id);
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| ModelError::Validation("遥控器名称缺失".to_string()))?
        .to_string();
    let model_id = obj
        .get("model_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    let connections: Vec<Connection> = serde_json::from_value(
        obj.get("connections")
            .cloned()
            .ok_or_else(|| ModelError::Validation("缺少接收端配置".to_string()))?,
    )
    .map_err(|e| ModelError::Json(e.to_string()))?;

    let raw_profiles = obj
        .get("profiles")
        .and_then(Value::as_array)
        .ok_or_else(|| ModelError::Validation("缺少配置方案".to_string()))?;
    let mut profiles = Vec::with_capacity(raw_profiles.len());
    for rp in raw_profiles {
        // Strip legacy `serial` field cleanly if present.
        let mut clean = rp.clone();
        if let Some(pm) = clean.as_object_mut() {
            pm.remove("serial");
        }
        let p: Profile =
            serde_json::from_value(clean).map_err(|e| ModelError::Json(e.to_string()))?;
        profiles.push(p);
    }

    let explicit_vp = obj
        .get("voice_protocol")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let mut voice_protocol = match explicit_vp {
        Some(vp) => Some(
            VoiceProtocolId::parse(vp)
                .ok_or_else(|| ModelError::Validation("遥控器语音协议无效".to_string()))?,
        ),
        None => None,
    };

    // Absorb legacy `model_id == "usb-0416-0602"` and early 0.3.0 voice-marked receiver remotes.
    if voice_protocol.is_none() {
        let uses_receiver = connections.iter().any(Connection::is_bundled_receiver);
        let has_voice_role = profiles
            .iter()
            .any(|p| p.buttons.iter().any(|b| b.role == "voice"));
        if model_id == "usb-0416-0602" || (uses_receiver && has_voice_role) {
            voice_protocol = Some(VoiceProtocolId::Usb04160602);
        }
    }

    let voice = match obj.get("voice") {
        None => VoiceConfig::default(),
        Some(v) => {
            let vmap = v
                .as_object()
                .ok_or_else(|| ModelError::Validation("遥控器 voice 字段无效".to_string()))?;
            if vmap.contains_key("mic_source") || vmap.contains_key("preset") {
                serde_json::from_value(Value::Object(vmap.clone()))
                    .map_err(|e| ModelError::Json(e.to_string()))?
            } else {
                VoiceConfig::from_v03_map(vmap)
            }
        }
    };

    let active_profile_id = match obj.get("active_profile_id") {
        None => String::new(),
        Some(v) => v
            .as_str()
            .ok_or_else(|| ModelError::Validation("遥控器 active_profile_id 字段无效".to_string()))?
            .to_string(),
    };

    Ok(Remote {
        id,
        name,
        connections,
        voice_protocol,
        voice,
        active_profile_id,
        profiles,
    })
}

fn sync_dir_best_effort(dir: &Path) {
    #[cfg(unix)]
    {
        if let Ok(d) = fs::File::open(dir) {
            let _ = d.sync_all();
        }
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), ModelError> {
    atomic_write_with_mode(path, bytes, None)
}

/// Atomically write `bytes` to `path` with `sync_all()` + directory sync durability, optionally
/// creating the temporary file with explicit Unix `mode` (e.g. `0o600`) BEFORE writing sensitive
/// payloads so secrets like the IPC auth token are never briefly world-readable (R7-23).
pub fn atomic_write_with_mode(
    path: &Path,
    bytes: &[u8],
    unix_mode: Option<u32>,
) -> Result<(), ModelError> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| ModelError::Io(e.to_string()))?;
    }
    let tmp = path.with_file_name(format!(
        "{}.tmp-{}",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("config"),
        Uuid::new_v4().simple()
    ));
    let write_res: std::io::Result<()> = (|| {
        #[cfg(unix)]
        let mut f = {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let mut opts = fs::OpenOptions::new();
            opts.write(true).create_new(true);
            if let Some(mode) = unix_mode {
                opts.mode(mode);
            }
            let file = opts.open(&tmp)?;
            if let Some(mode) = unix_mode {
                file.set_permissions(fs::Permissions::from_mode(mode))?;
            }
            file
        };
        #[cfg(not(unix))]
        let mut f = {
            let _ = unix_mode;
            fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?
        };
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(ModelError::Io(e.to_string()));
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(ModelError::Io(e.to_string()));
    }
    if let Some(parent) = path.parent() {
        sync_dir_best_effort(parent);
    }
    Ok(())
}
