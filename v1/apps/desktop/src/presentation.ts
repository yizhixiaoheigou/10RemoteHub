/**
 * Pure presentation, OS-native shortcut formatting, and 1-click Action Palette.
 * Ported faithfully from 0.3.2 `presentation.py` with zero low-level jargon.
 */

import { tf, tr } from "./i18n";
import { localizeCommonActionName } from "./i18n/backend";
import type {
  ActionData,
  AppLayerData,
  ButtonData,
  CommonActionEntry,
  ProfileData,
  RemoteData,
  RemoteLibraryData,
} from "./types";

function macGlyph(mod: string): string {
  switch (mod) {
    case "ctrl": return "⌃";
    case "alt": return "⌥";
    case "shift": return "⇧";
    case "cmd": return "⌘";
    case "rctrl": return tr("右⌃", "R⌃");
    case "ralt": return tr("右⌥", "R⌥");
    case "rshift": return tr("右⇧", "R⇧");
    case "rcmd": return tr("右⌘", "R⌘");
    default: return mod;
  }
}

const MAC_ORDER = ["ctrl", "alt", "shift", "cmd", "rctrl", "ralt", "rshift", "rcmd"] as const;

const SPECIAL_LABELS: Record<string, string> = {
  enter: "↩",
  esc: "Esc",
  tab: "Tab",
  space: "Space",
  backspace: "⌫",
  caps_lock: "Caps",
  delete: "Del",
  insert: "Ins",
  home: "Home",
  end: "End",
  pageup: "PgUp",
  pagedown: "PgDn",
  up: "↑",
  down: "↓",
  left: "←",
  right: "→",
  print_screen: "PrtSc",
  scroll_lock: "ScrLk",
  pause: "Pause",
  menu: "Menu",
  num_lock: "NumLk",
  num_div: "Num/",
  num_mul: "Num*",
  num_sub: "Num-",
  num_add: "Num+",
  num_enter: "Num↩",
  num_dec: "Num.",
  num_0: "Num0",
  num_1: "Num1",
  num_2: "Num2",
  num_3: "Num3",
  num_4: "Num4",
  num_5: "Num5",
  num_6: "Num6",
  num_7: "Num7",
  num_8: "Num8",
  num_9: "Num9",
};

export const MOUSE_TITLES: Record<string, string> = {
  get left() { return tr("鼠标左键", "Left Click"); },
  get right() { return tr("鼠标右键", "Right Click"); },
  get middle() { return tr("鼠标中键", "Middle Click"); },
  get left_double() { return tr("鼠标左键双击", "Double Left Click"); },
};

export const KIND_TITLES: Record<string, string> = {
  get shortcut() { return tr("按键 / 组合键", "Key / Shortcut"); },
  get text() { return tr("输入文本", "Type Text"); },
  get macro() { return tr("多步动作链", "Multi-Step Macro"); },
  get toggle_app() { return tr("打开 / 收起 App", "Open / Hide App"); },
  get file() { return tr("打开文件", "Open File"); },
  get mac_shortcut() { return tr("运行快捷指令", "Run Apple Shortcut"); },
  get voice() { return tr("语音输入", "Voice Input"); },
  get grid() { return tr("九宫格面板", "9-Grid Panel"); },
  get nine_key() { return tr("九键输入", "9-Key Input"); },
  get cheat_sheet() { return tr("键位速查浮层", "Key Cheat Sheet"); },
  get cycle_profile() { return tr("循环切换方案", "Cycle Profile"); },
  get ui_element() { return tr("界面控件动作", "UI Element Action"); },
  get app_menu() { return tr("应用菜单命令", "App Menu Command"); },
  get hold() { return tr("按住修饰键", "Hold Modifier"); },
  get latch() { return tr("保持修饰键", "Latch Modifier"); },
  get minimize_window() { return tr("收起当前窗口", "Minimize Window"); },
  get close_window() { return tr("关闭当前窗口", "Close Window"); },
  get quit_app() { return tr("退出当前应用", "Quit Current App"); },
  get mouse() { return tr("鼠标按键", "Mouse Button"); },
  get mouse_move() { return tr("鼠标移动模式", "Mouse Move Mode"); },
  get repeat_single() { return tr("连发单击动作", "Repeat Tap Action"); },
};

/** Common operations safe to fire over and over; mirrors `REPEATABLE_COMMON` in runtime/engine.rs. */
export const REPEATABLE_COMMON = new Set([
  "scroll_up",
  "scroll_down",
  "page_up",
  "page_down",
  "volume_up",
  "volume_down",
  "previous_track",
  "next_track",
  "next_tab",
  "previous_tab",
  "next_window",
  "previous_window",
  "space_left",
  "space_right",
  "win_desktop_left",
  "win_desktop_right",
  "undo",
]);

export function canRepeatSingleAction(action: ActionData | undefined): boolean {
  if (!action || action.kind === "none") return false;
  if (action.kind === "common") return REPEATABLE_COMMON.has(action.target ?? "");
  return ["shortcut", "text", "ui_element", "app_menu", "mac_shortcut"].includes(action.kind);
}

export interface PaletteGroup {
  group: string;
  items: { id: string; title: string }[];
}

const RAW_PALETTE: readonly [[string, string], readonly string[]][] = [
  [["按键与应用", "Keys & Apps"], ["shortcut", "text", "macro", "toggle_app", "file", "mac_shortcut", "hold", "latch"]],
  [["鼠标", "Mouse"], ["mouse:left", "mouse:right", "mouse:middle", "mouse_move"]],
  [["界面与菜单", "UI & Menus"], ["ui_element", "app_menu"]],
  [["浮层与方案", "Overlays & Profiles"], ["grid", "cheat_sheet", "cycle_profile", "nine_key"]],
  [
    ["窗口", "Windows"],
    [
      "minimize_window",
      "common:maximize_window",
      "common:snap_left",
      "common:snap_right",
      "close_window",
      "quit_app",
    ],
  ],
  [["滚动与翻页", "Scroll & Page"], ["common:scroll_up", "common:scroll_down", "common:page_up", "common:page_down"]],
  [
    ["媒体", "Media"],
    [
      "common:volume_up",
      "common:volume_down",
      "common:mute",
      "common:play_pause",
      "common:previous_track",
      "common:next_track",
    ],
  ],
  [
    ["编辑", "Editing"],
    [
      "common:copy",
      "common:paste",
      "common:cut",
      "common:undo",
      "common:select_all",
      "common:find",
      "common:save",
    ],
  ],
  [
    ["切换与浏览", "Switching & Tabs"],
    [
      "common:app_switcher",
      "common:switch_app",
      "common:previous_app",
      "common:next_window",
      "common:previous_window",
      "common:next_tab",
      "common:previous_tab",
    ],
  ],
  [
    ["桌面与窗口总览", "Desktops & Overview"],
    [
      "common:overview",
      "common:app_overview",
      "common:show_desktop",
      "common:space_left",
      "common:space_right",
      "common:win_desktop_left",
      "common:win_desktop_right",
    ],
  ],
  [
    ["导航与搜索", "Navigation & Search"],
    [
      "common:file_explorer",
      "common:clipboard_history",
      "common:dock",
      "common:toggle_dock",
      "common:menu_bar",
      "common:status_menu",
      "common:system_search",
      "common:finder_search",
    ],
  ],
  [["输入法", "Input Method"], ["common:previous_input", "common:next_input", "common:win_input_switch"]],
  [
    ["截图与录屏", "Screenshots"],
    [
      "common:screenshot_region",
      "common:screenshot",
      "common:screenshot_full",
      "common:screenshot_region_clipboard",
      "common:screenshot_full_clipboard",
    ],
  ],
  [["高级导航", "Advanced Navigation"], ["common:focus_next_window", "common:focus_toolbar", "common:focus_floating"]],
  [
    ["系统", "System"],
    [
      "common:system_settings",
      "common:task_manager",
      "common:lock_screen",
      "common:fullscreen",
      "common:hide_current_app",
    ],
  ],
];

const MAC_ONLY_COMMON = new Set([
  "next_window",
  "previous_window",
  "focus_next_window",
  "focus_toolbar",
  "focus_floating",
  "app_overview",
  "space_left",
  "space_right",
  "menu_bar",
  "status_menu",
  "toggle_dock",
  "dock",
  "previous_input",
  "next_input",
  "finder_search",
  "screenshot_region",
  "screenshot_full",
  "screenshot_region_clipboard",
  "screenshot_full_clipboard",
]);

const WIN_ONLY_COMMON = new Set([
  "file_explorer",
  "clipboard_history",
  "win_input_switch",
  "win_desktop_left",
  "win_desktop_right",
  "snap_left",
  "snap_right",
  "maximize_window",
  "task_manager",
]);

/**
 * Tap-to-Toggle on a remote whose own microphone speaks ATV Voice (Google's remote):
 * the compatible batch sends no audio for a tap and resumes ~1.7 s after the release, so the
 * first ~3 s are lost (measured 2026-11-30). Hold-to-talk streams within 0.35 s.
 */
export function toggleLosesVoiceStart(remote: Pick<RemoteData, "voice_protocol" | "voice">): boolean {
  return (
    remote.voice_protocol === "atv_voice" &&
    remote.voice.mic_source === "remote" &&
    remote.voice.record_mode === "toggle"
  );
}

export function isMacPlatform(platform: string): boolean {
  return platform === "darwin" || platform === "macos";
}

export function isWinPlatform(platform: string): boolean {
  return platform === "windows" || platform === "win32";
}

export function filterCommonActionsForPlatform(
  commonActions: CommonActionEntry[],
  platform: string
): CommonActionEntry[] {
  const isMac = isMacPlatform(platform);
  const isWin = isWinPlatform(platform);
  return commonActions.filter((c) => {
    if (MAC_ONLY_COMMON.has(c.target) && !isMac) return false;
    if (WIN_ONLY_COMMON.has(c.target) && !isWin) return false;
    return true;
  });
}

export function kindTitle(ident: string, platform: string): string {
  if (ident === "hold") {
    return isMacPlatform(platform)
      ? tr("按住 ⌘ / ⇧ 等键", "Hold ⌘ / ⇧ / Modifier")
      : tr("按住 Ctrl / Shift 等键", "Hold Ctrl / Shift / Modifier");
  }
  if (ident === "latch") {
    return isMacPlatform(platform)
      ? tr("保持 ⌘ / ⇧ 等键", "Latch ⌘ / ⇧ / Modifier")
      : tr("保持 Ctrl / Shift 等键", "Latch Ctrl / Shift / Modifier");
  }
  return KIND_TITLES[ident] ?? ident;
}

export function buildPalette(
  commonActions: CommonActionEntry[],
  platform: string,
  gesture: "single" | "double" | "long"
): PaletteGroup[] {
  const commonMap = new Map(commonActions.map((c) => [c.target, c.name]));
  const isMac = isMacPlatform(platform);
  const isWin = isWinPlatform(platform);
  const groups: PaletteGroup[] = [];

  if (gesture === "long") {
    groups.push({
      group: tr("长按连发", "Hold Repeat"),
      items: [{ id: "repeat_single", title: tr("连发单击动作", "Repeat Tap Action") }],
    });
  }

  for (const [[groupZh, groupEn], ids] of RAW_PALETTE) {
    const items: { id: string; title: string }[] = [];
    for (const id of ids) {
      if (id === "mac_shortcut" && !isMac) continue;
      if (gesture !== "single" && (id.startsWith("mouse:") || id === "voice")) continue;
      if (id.startsWith("common:")) {
        const key = id.slice("common:".length);
        if (MAC_ONLY_COMMON.has(key) && !isMac) continue;
        if (WIN_ONLY_COMMON.has(key) && !isWin) continue;
        const name = commonMap.get(key);
        if (name) {
          items.push({ id, title: localizeCommonActionName(key, name) });
        }
      } else if (id.startsWith("mouse:")) {
        const key = id.slice("mouse:".length);
        items.push({ id, title: MOUSE_TITLES[key] ?? tr("鼠标按键", "Mouse Button") });
      } else {
        items.push({ id, title: kindTitle(id, platform) });
      }
    }
    if (items.length > 0) {
      groups.push({ group: tr(groupZh, groupEn), items });
    }
  }
  return groups;
}

export function chipId(action: ActionData): string {
  if (!action || action.kind === "none") return "none";
  if (action.kind === "hold") return action.target === "latch" ? "latch" : "hold";
  if (action.kind === "mouse") return `mouse:${action.target ?? "left"}`;
  if (action.kind === "common") return `common:${action.target ?? ""}`;
  return action.kind;
}

export function needsInlineEditor(chip: string): boolean {
  return [
    "shortcut",
    "text",
    "toggle_app",
    "file",
    "hold",
    "latch",
    "grid",
    "macro",
    "ui_element",
    "app_menu",
    "nine_key",
    "mouse_move",
    "mac_shortcut",
  ].includes(chip);
}

export function defaultActionForChip(id: string): ActionData {
  if (id.startsWith("common:")) {
    return { kind: "common", target: id.slice("common:".length) };
  }
  if (id.startsWith("mouse:")) {
    return { kind: "mouse", target: id.slice("mouse:".length) };
  }
  switch (id) {
    case "shortcut":
      return { kind: "shortcut", keys: [] };
    case "hold":
      return { kind: "hold", keys: ["shift"], target: "hold" };
    case "latch":
      return { kind: "hold", keys: ["cmd"], target: "latch" };
    case "toggle_app":
      return { kind: "toggle_app", target: "" };
    case "file":
      return { kind: "file", target: "", application: "" };
    case "text":
      return { kind: "text", text: "", enter: false };
    case "grid":
      return {
        kind: "grid",
        target: "",
        cells: Array.from({ length: 9 }, () => ({ title: "", action: { kind: "none" } })),
      };
    case "macro":
      return {
        kind: "macro",
        target: "",
        steps: [{ action: { kind: "common", target: "copy" }, delay_ms: 120 }],
      };
    case "nine_key":
      return { kind: "nine_key", spec: {} };
    case "mouse_move":
      return { kind: "mouse_move", spec: {} };
    case "ui_element":
      return {
        kind: "ui_element",
        application: "",
        target: "press",
        spec: { role: "AXButton", label: "", signature: "0".repeat(64) },
      };
    case "app_menu":
      return { kind: "app_menu", application: "", spec: { path: [] } };
    case "mac_shortcut":
      return { kind: "mac_shortcut", target: "" };
    default:
      return { kind: id };
  }
}

export function keyLabel(keys: string[] | undefined, platform: string): string {
  if (!keys || keys.length === 0) return tr("未录制", "Not recorded");
  const isMac = isMacPlatform(platform);
  const isWin = isWinPlatform(platform);
  const mods = MAC_ORDER.filter((m) => keys.includes(m));
  const rest = keys.filter((k) => !(MAC_ORDER as readonly string[]).includes(k));
  const main = rest.map((k) => SPECIAL_LABELS[k] ?? k.toUpperCase());

  if (keys.length > 6) {
    const head = keys.slice(0, 4);
    const headText = keyLabel(head, platform);
    return tf("{head} 等 {n} 键", "{head} +{more} ({n} keys)", {
      head: headText,
      more: keys.length - head.length,
      n: keys.length,
    });
  }

  if (isMac) {
    if (mods.length === 1 && main.length === 0) {
      const singleMod: Record<string, string> = {
        alt: "⌥ Option",
        ctrl: "⌃ Control",
        cmd: "⌘ Command",
        shift: "⇧ Shift",
        ralt: tr("右 ⌥ Option", "Right ⌥ Option"),
        rctrl: tr("右 ⌃ Control", "Right ⌃ Control"),
        rcmd: tr("右 ⌘ Command", "Right ⌘ Command"),
        rshift: tr("右 ⇧ Shift", "Right ⇧ Shift"),
      };
      return singleMod[mods[0]] ?? macGlyph(mods[0]);
    }
    return mods.map((m) => macGlyph(m)).join("") + main.join(main.length > 1 ? "+" : "");
  }

  const pcNames: Record<string, string> = {
    ctrl: "Ctrl",
    alt: "Alt",
    shift: "Shift",
    cmd: isWin ? "Win" : "Super",
    rctrl: tr("右 Ctrl", "Right Ctrl"),
    ralt: tr("右 Alt", "Right Alt"),
    rshift: tr("右 Shift", "Right Shift"),
    rcmd: isWin ? tr("右 Win", "Right Win") : tr("右 Super", "Right Super"),
  };
  return [...mods.map((m) => pcNames[m] ?? m), ...main].join(" + ");
}

function cleanFileName(raw: string, stripAppExt: boolean): string {
  const normalized = raw.replace(/\\/g, "/");
  const base = normalized.split("/").filter(Boolean).pop() ?? raw;
  if (!stripAppExt) return base;
  return base.replace(/\.(app|exe|lnk|desktop)$/i, "");
}

export function actionText(
  action: ActionData | undefined,
  commonMap: ReadonlyMap<string, string>,
  platform: string
): string {
  if (!action || action.kind === "none") return tr("未设置", "Unbound");
  switch (action.kind) {
    case "common": {
      const key = action.target ?? "";
      const fallback = commonMap.get(key) ?? tr("常见操作", "Common Action");
      return key ? localizeCommonActionName(key, fallback) : fallback;
    }
    case "shortcut":
      return keyLabel(action.keys, platform);
    case "hold":
      return action.target === "latch"
        ? tf("保持 {keys}（再按取消）", "Latch {keys} (press again to release)", { keys: keyLabel(action.keys, platform) })
        : tf("按住 {keys} 不放", "Hold {keys}", { keys: keyLabel(action.keys, platform) });
    case "mouse":
      return MOUSE_TITLES[action.target ?? "left"] ?? tr("鼠标按键", "Mouse Button");
    case "text": {
      const preview = (action.text ?? "").replace(/\s+/g, " ").trim();
      const short = preview.length > 18 ? `${preview.slice(0, 18)}…` : preview || tr("空白字符", "Whitespace");
      const prefix = action.enter ? tr("文本并回车", "Text + Enter") : tr("输入文本", "Text");
      return `${prefix} · ${short}`;
    }
    case "toggle_app":
    case "app":
      return action.target ? `App · ${cleanFileName(action.target, true)}` : tr("打开 / 收起 App", "Open / Hide App");
    case "file":
      return action.target
        ? `${tr("文件", "File")} · ${cleanFileName(action.target, false)}`
        : tr("打开文件", "Open File");
    case "mac_shortcut":
      return action.target
        ? `${tr("快捷指令", "Shortcut")} · ${action.target}`
        : tr("运行快捷指令", "Run Apple Shortcut");
    case "grid": {
      const count = (action.cells ?? []).filter((c) => c.action?.kind !== "none").length;
      return action.target?.trim()
        ? `${tr("九宫格", "9-Grid")} · ${action.target.trim()}`
        : tf("九宫格（{count} 格）", "9-Grid ({count} cells)", { count });
    }
    case "macro": {
      const count = (action.steps ?? []).length;
      return action.target?.trim()
        ? `${tr("动作链", "Macro")} · ${action.target.trim()}`
        : count > 0
          ? tf("动作链（{count} 步）", "Macro ({count} steps)", { count })
          : tr("多步动作链", "Multi-Step Macro");
    }
    case "ui_element": {
      const label = String((action.spec as Record<string, unknown> | undefined)?.label ?? "").trim();
      const op = action.target === "focus" ? tr("聚焦", "Focus") : tr("点击", "Click");
      return label ? `${op} · ${label}` : tr("界面控件动作", "UI Element Action");
    }
    case "app_menu": {
      const path = ((action.spec as Record<string, unknown> | undefined)?.path as string[] | undefined) ?? [];
      return path.length
        ? `${tr("菜单", "Menu")} · ${path.join(" → ")}`
        : tr("应用菜单命令", "App Menu Command");
    }
    case "repeat_single":
      return tr("连发单击动作", "Repeat Tap Action");
    default:
      return kindTitle(action.kind, platform);
  }
}

/** Plain-language explanation of what an action does once mapped (v0.3.1 `chip_hint`), shown
 * when hovering an action, gesture or control for about a second. */
const KIND_HINTS: Record<string, [string, string]> = {
  none: [
    "这个键还没有动作。从下面选一个，点一下即保存。",
    "No action bound yet. Pick one below — clicking saves immediately.",
  ],
  shortcut: [
    "点「点击录制」，再按一个键或组合键；Esc 也可以录制，识别到后自动保存。系统保留的快捷键可能先由系统执行。",
    "Click Record, then press any key or shortcut (including Esc). Saves automatically. OS-reserved shortcuts may still be handled by the system.",
  ],
  text: [
    "保存后，按遥控器键粘贴到当前光标位置；勾选「输入后自动按回车」可在粘贴后自动发送。",
    "Pastes the text at the active cursor when pressed; enable auto-Enter to submit right after pasting.",
  ],
  macro: [
    "按顺序依次执行多步操作（如：聚焦区域 → 翻页，或 粘贴提示词 → 等待 120 ms → 按回车发送）；执行等待期间按返回键可随时中止。",
    "Runs multiple steps in sequence (e.g., focus area → page down, or paste prompt → wait 120 ms → press Enter). Press Back while waiting to abort.",
  ],
  grid: [
    "弹出 3×3 可视化动作面板；按遥控器数字键 1–9 直接执行，或用方向键选择、确定执行、返回收起。",
    "Opens a 3×3 floating action panel; press 1–9 to run directly, or use D-pad + OK and Back to close.",
  ],
  ui_element: [
    "通过系统辅助功能直接点击没有快捷键的按钮，或先聚焦到指定滚动/输入区域（推荐放进应用层或动作链）。",
    "Uses system Accessibility to click buttons without hotkeys or focus a scroll/input region (great inside App Layers or Macros).",
  ],
  app_menu: [
    "直接调用目标应用顶部菜单栏中的命令（如 显示 → 隐藏侧边栏），不依赖且不占用快捷键。",
    "Invokes a command directly from the target app's menu bar (e.g. View → Hide Sidebar) without needing a shortcut.",
  ],
  mouse: [
    "模拟对应鼠标按键（在物理键上会独占整颗按键：短按单击 · 连按双击 · 按住不放即为鼠标长按）。",
    "Simulates the mouse button (owns the entire physical key: tap to click · double-tap to double-click · hold to press and drag).",
  ],
  "mouse:left": [
    "当前光标处模拟鼠标左键（独占整颗按键：短按左击 · 连按双击 · 按住不放即鼠标长按，松手释放）。",
    "Left-clicks at the cursor (owns the key: tap to click · double-tap to double-click · hold to drag).",
  ],
  "mouse:right": [
    "当前光标处模拟鼠标右键（独占整颗按键：短按右击 · 按住不放即保持按下，松手释放）。",
    "Right-clicks at the cursor (tap to right-click · hold to keep pressed until released).",
  ],
  "mouse:middle": [
    "当前光标处模拟鼠标中键（独占整颗按键：短按中键点击 · 按住不放即保持按下，松手释放）。",
    "Middle-clicks at the cursor (tap to click · hold to keep pressed until released).",
  ],
  mouse_move: [
    "进入鼠标移动模式（支持单击/双击/长按触发）：用方向键移动光标（按住加速、支持斜向），确定键左击/长按拖拽/连按双击，且点击后保持在模式内；再按触发键或返回键退出。",
    "Enters Mouse Move Mode (tap/double/hold): D-pad moves the pointer (hold accelerates, supports diagonals); OK clicks, holds to drag, or double-clicks while staying in mode. Press opener or Back to exit.",
  ],
  app: [
    "旧配置：每次按下都打开这个应用。改用「打开 / 收起 App」可在前台时收起。",
    "Legacy action: always launches the app. Switch to Open / Hide App to also minimize/hide when focused.",
  ],
  toggle_app: [
    "未运行时启动；在后台时显示；已在前台时收起。",
    "Launches if closed, brings to front if in background, or hides/minimizes if already active.",
  ],
  file: [
    "用系统默认应用打开，也可以指定打开方式。",
    "Opens with the default system app, or with a specific application you choose.",
  ],
  mac_shortcut: [
    "直接运行 macOS「快捷指令」App 中已有的快捷指令（支持下拉选择或输入名称）。",
    "Runs an existing shortcut from the macOS Shortcuts app (pick from the list or enter its name).",
  ],
  minimize_window: [
    "只收起按下时的当前窗口，不关闭它，也不收起应用的其他窗口。",
    "Minimizes only the active window without closing it or hiding other windows.",
  ],
  close_window: [
    "关闭按下时的前台窗口，保留应用自己的保存提示。",
    "Closes the foreground window while preserving any unsaved-changes prompts.",
  ],
  quit_app: [
    "请求退出按下时的前台应用，不强制结束进程。",
    "Gracefully quits the foreground app without force-killing it.",
  ],
  voice: [
    "录音方式与识别快捷键在「语音设置」页设置。",
    "Configure microphone source, recording mode, and dictation hotkey in Voice Settings.",
  ],
  nine_key: [
    "打开九键浮层。在「设置九键键位」按提示点遥控器图上的对应键。",
    "Opens the 9-Key Pinyin/text overlay. Use Configure 9-Key Slots to assign keys on the remote photo.",
  ],
  common: [
    "使用本机系统默认快捷键；若已自行更改，请改用「按键 / 组合键」。",
    "Uses the OS default shortcut; if you customized system hotkeys, use Key / Shortcut instead.",
  ],
  cheat_sheet: [
    "在屏幕中央显示当前生效的遥控器键位图；按住不放松手即收起，轻点可固定查看。",
    "Shows the current active key map at screen center; hold to peek or tap to pin open.",
  ],
  cycle_profile: [
    "按一下切换到同遥控器的下一套配置方案（A → B → C → A），并在屏幕上方弹出当前方案提示。",
    "Cycles to the next profile on this remote (A → B → C → A) with a brief toast.",
  ],
  "common:switch_app": [
    "按系统最近使用顺序切换应用；不按图标栏顺序逐个启动。",
    "Switches between recently used apps via the OS switcher.",
  ],
  "common:app_switcher": [
    "按一次显示所有应用；继续按切换下一个，停顿 1 秒打开。左右键选择，确定打开，返回取消。",
    "Opens the app switcher; press again to cycle, pause 1 s to confirm, or use Left/Right/OK/Back.",
  ],
  hold: [
    "例如按住 Shift 再按方向键选择文字；松开遥控器按键就放开它。",
    "Holds the modifier while the remote key is pressed (e.g., Shift + arrows to select text) and releases on key-up.",
  ],
  latch: [
    "例如保持 Command 后按 Tab 选择应用；再按一次取消保持。断连或退出也会取消。",
    "Toggles the modifier held down until pressed again (also releases on disconnect or exit).",
  ],
  "common:previous_app": [
    "按系统应用切换器的反向顺序切换。",
    "Switches apps in reverse order in the OS app switcher.",
  ],
  "common:dock": [
    "把键盘焦点移到 Dock / 任务栏，再用方向键选择、回车打开。",
    "Moves keyboard focus to the Dock / Taskbar so arrow keys and Enter can pick an app.",
  ],
  "common:system_settings": [
    "打开本机的系统设置。",
    "Opens System Settings.",
  ],
  "common:screenshot": [
    "使用本机截图工具；按键可能因系统或应用版本不同。",
    "Opens the OS screenshot tool.",
  ],
  repeat_single: [
    "按住不放时每隔 80ms 连续触发当前「单击」动作（如连续删除、快速翻页），松手即停；可与「双击」同时开启。",
    "Repeats the Tap action every 80 ms while held (great for scrolling or deleting), stopping on release. Compatible with Double-Tap.",
  ],
};

const WIN_HINTS: Record<string, [string, string]> = {
  shortcut: [
    "点「点击录制」，再按一个键或组合键；Esc 也可以录制。Win+L 不用学习，直接选「系统 → 锁屏」。",
    "Click Record, then press a key or combo (Esc works too). For Win+L, pick System → Lock Screen instead.",
  ],
  ui_element: [
    "通过 Windows UI 自动化直接点击界面按钮，或先聚焦到指定滚动/输入区域（推荐放进应用层或动作链）。",
    "Uses Windows UI Automation to click buttons or focus scroll/input regions (recommended inside App Layers or Macros).",
  ],
  app_menu: [
    "直接调用目标窗口顶部菜单栏中的命令（兼容传统菜单栏与现代应用菜单），不占用快捷键。",
    "Invokes a menu bar command directly (supports classic and modern app menus) without consuming shortcuts.",
  ],
  hold: [
    "例如按住 Shift 再按方向键选择文字，或按住 Ctrl 配合滚轮缩放；松开遥控器按键即放开。",
    "Hold Shift + arrows to select text or Ctrl + scroll to zoom; releases when you let go.",
  ],
  latch: [
    "例如保持 Ctrl 或 Alt 后继续按其他键；再按一次取消保持。断连或退出也会取消。",
    "Keeps Ctrl or Alt latched until pressed again (also clears on disconnect or exit).",
  ],
  "common:hide_current_app": [
    "发送 Win+↓；最大化窗口先还原，再按可最小化。不是 macOS 的隐藏整个应用。",
    "Sends Win+Down (restores a maximized window first, then minimizes).",
  ],
  "common:overview": ["发送 Win+Tab 打开任务视图。", "Sends Win+Tab to open Task View."],
  "common:screenshot": [
    "发送 Win+Shift+S 打开截图选区；框选后自动复制或进入截图工具。",
    "Sends Win+Shift+S to open Snipping Tool selection.",
  ],
  "common:fullscreen": ["发送 F11；是否支持全屏由当前应用决定。", "Sends F11 (full-screen support depends on the active app)."],
  "common:file_explorer": ["发送 Win+E 打开文件资源管理器。", "Sends Win+E to open File Explorer."],
  "common:clipboard_history": [
    "发送 Win+V 打开剪贴板历史（需在系统设置 → 剪贴板中开启剪贴板历史记录）。",
    "Sends Win+V to open Clipboard History (enable in Windows Settings → Clipboard).",
  ],
  "common:win_input_switch": ["发送 Win+Space 切换输入法或键盘布局。", "Sends Win+Space to switch keyboard layout / IME."],
  "common:win_desktop_left": ["发送 Ctrl+Win+← 切换到左侧虚拟桌面。", "Sends Ctrl+Win+Left to switch to the previous virtual desktop."],
  "common:win_desktop_right": ["发送 Ctrl+Win+→ 切换到右侧虚拟桌面。", "Sends Ctrl+Win+Right to switch to the next virtual desktop."],
  "common:snap_left": ["发送 Win+← 将当前窗口贴靠到屏幕左半侧。", "Sends Win+Left to snap the active window to the left half."],
  "common:snap_right": ["发送 Win+→ 将当前窗口贴靠到屏幕右半侧。", "Sends Win+Right to snap the active window to the right half."],
  "common:maximize_window": ["发送 Win+↑ 最大化当前窗口。", "Sends Win+Up to maximize the active window."],
  "common:task_manager": ["发送 Ctrl+Shift+Esc 直接打开任务管理器。", "Sends Ctrl+Shift+Esc to open Task Manager."],
  "common:lock_screen": [
    "直接调用 Windows LockWorkStation 安全锁屏，不受输入法或修饰键状态影响。",
    "Calls Windows LockWorkStation directly, unaffected by IME or modifier state.",
  ],
  quit_app: [
    "请求关闭前台应用同一进程的窗口，保留保存提示；有些应用仍会驻留系统托盘。",
    "Requests closing windows of the foreground app process while keeping save prompts (tray apps may stay in the tray).",
  ],
};

const LINUX_HINTS: Record<string, [string, string]> = {
  text: [
    "保存后按遥控器键粘贴到光标处；X11 下识别到终端窗口时会自动改用 Ctrl+Shift+V 粘贴。",
    "Pastes at the cursor; automatically uses Ctrl+Shift+V for X11 terminal windows.",
  ],
  hold: [
    "例如按住 Shift 再按方向键选择文字，或按住 Ctrl 配合滚轮缩放；松开遥控器按键即放开。",
    "Holds the modifier while pressed and releases on key-up.",
  ],
  latch: [
    "例如保持 Super 或 Alt 后继续按其他键；再按一次取消保持。断连或退出也会取消。",
    "Latches Super or Alt until pressed again (clears on disconnect/exit).",
  ],
  toggle_app: [
    "X11 下支持启动、切换至前台与收起；Wayland 会话下受协议安全限制仅执行启动。",
    "Supports launch, focus, and minimize on X11; launch-only on Wayland.",
  ],
  "common:screenshot": ["发送 PrintScreen 键调用当前桌面环境的截图工具。", "Sends PrintScreen to launch the desktop screenshot tool."],
  "common:lock_screen": ["调用 loginctl / xdg-screensaver 锁定当前桌面会话。", "Locks the desktop session via loginctl / xdg-screensaver."],
};

/** macOS operations run through the system's own keyboard shortcuts (read when executed). */
const MAC_SYSTEM_HOTKEY_DETAILS: Record<string, [string, string]> = {
  dock: ["将焦点移到 Dock，方向键选择、回车打开、Esc 退出。", "Moves focus to the Dock (arrows to select, Enter to open, Esc to exit). "],
  overview: ["", ""],
  show_desktop: ["", ""],
  system_search: ["", ""],
  next_window: ["", ""],
  previous_window: ["在下一窗口的快捷键上加 Shift 切到上一个窗口。", "Adds Shift to the Next Window shortcut to cycle backward. "],
  app_overview: ["只展开前台应用的窗口，不是所有应用的窗口总览。", "Exposes only windows of the foreground app. "],
  space_left: ["切换到左侧桌面空间或全屏应用；没有相邻空间时不切换。", "Switches to the space/full-screen app on the left if one exists. "],
  space_right: ["切换到右侧桌面空间或全屏应用；没有相邻空间时不切换。", "Switches to the space/full-screen app on the right if one exists. "],
  menu_bar: ["", ""],
  status_menu: ["", ""],
  toggle_dock: ["切换 Dock 的自动隐藏状态，不是将操作焦点移到 Dock。", "Toggles Dock auto-hiding (does not move focus to Dock). "],
  previous_input: ["切换输入法；需先在 macOS 添加多个输入法。", "Switches input source (requires multiple sources in macOS Settings). "],
  next_input: ["切换输入法；需先在 macOS 添加多个输入法。", "Switches input source (requires multiple sources in macOS Settings). "],
  finder_search: ["", ""],
  focus_next_window: ["", ""],
  focus_toolbar: ["", ""],
  focus_floating: ["", ""],
  screenshot: ["打开截图与录屏工具栏，由你选择截图或录屏，不自动开始录制。", "Opens the screenshot & recording toolbar without starting capture automatically. "],
  screenshot_region: ["进入区域选择，需要鼠标框选；按 Esc 取消。截图保存到系统配置的位置。", "Starts region selection (Esc cancels); saves to your macOS screenshot folder. "],
  screenshot_full: ["立即截取屏幕，保存到系统配置的位置。", "Captures the full screen immediately to your macOS screenshot folder. "],
  screenshot_region_clipboard: ["进入区域选择，需要鼠标框选；按 Esc 取消。结果复制到剪贴板。", "Starts region selection (Esc cancels) and copies to clipboard. "],
  screenshot_full_clipboard: ["立即截取屏幕并复制到剪贴板。", "Captures the full screen immediately and copies to clipboard. "],
};

export function chipHint(ident: string, platform: string): string {
  if (isWinPlatform(platform) && WIN_HINTS[ident]) {
    const [zh, en] = WIN_HINTS[ident];
    return tr(zh, en);
  }
  if (platform.startsWith("linux") && LINUX_HINTS[ident]) {
    const [zh, en] = LINUX_HINTS[ident];
    return tr(zh, en);
  }
  const operation = ident.startsWith("common:") ? ident.slice("common:".length) : "";
  if (isMacPlatform(platform) && operation in MAC_SYSTEM_HOTKEY_DETAILS) {
    const [detailZh, detailEn] = MAC_SYSTEM_HOTKEY_DETAILS[operation];
    return tr(
      `${detailZh}每次执行时读取当前系统设置里的快捷键，改过也会自动跟上。`,
      `${detailEn}Reads your current macOS Keyboard Shortcuts at runtime so custom changes are followed automatically.`
    );
  }
  const pair = KIND_HINTS[ident] ?? (ident.startsWith("common:") ? KIND_HINTS.common : undefined);
  return pair ? tr(pair[0], pair[1]) : "";
}

export function isButtonConfigurable(btn: ButtonData): boolean {
  return btn.id !== "tv-power" && btn.id !== "tv-tv";
}

export function isVoiceButton(btn: ButtonData | null): boolean {
  if (!btn) return false;
  return btn.role === "voice" || btn.id === "tv-voice";
}

export function effectiveButton(btn: ButtonData, layer: AppLayerData | null): ButtonData {
  if (!layer || !isButtonConfigurable(btn)) return btn;
  const ov = layer.overrides[btn.id];
  if (!ov) return btn;
  const single = ov.single ?? btn.action;
  if (single.kind === "mouse") {
    return {
      ...btn,
      action: single,
      double_action: { kind: "none" },
      long_action: { kind: "none" },
    };
  }
  return {
    ...btn,
    action: single,
    double_action: ov.double ?? btn.double_action,
    long_action: ov.long ?? btn.long_action,
  };
}

/** App-layer double/long overrides that can never fire: the key's single action there is a mouse
 *  button (inherited or overridden), and a mouse key owns the whole press. Returns the profile
 *  without them and how many slots were dropped. */
export function pruneMouseShadowedOverrides(profile: ProfileData): { profile: ProfileData; pruned: number } {
  let pruned = 0;
  const byId = new Map(profile.buttons.map((b) => [b.id, b]));
  const layers = profile.app_layers.map((layer) => {
    let changed = false;
    const overrides: AppLayerData["overrides"] = {};
    for (const [btnId, ov] of Object.entries(layer.overrides)) {
      const btn = byId.get(btnId);
      const single = ov.single ?? btn?.action;
      if (btn && isButtonConfigurable(btn) && single?.kind === "mouse" && (ov.double || ov.long)) {
        pruned += (ov.double ? 1 : 0) + (ov.long ? 1 : 0);
        changed = true;
        if (ov.single) overrides[btnId] = { single: ov.single };
        continue;
      }
      overrides[btnId] = ov;
    }
    return changed ? { ...layer, overrides } : layer;
  });
  return pruned > 0 ? { profile: { ...profile, app_layers: layers }, pruned } : { profile, pruned };
}

/** Why `action` cannot run on `platform` (an imported config from the other system), or null. */
export function platformUnsupported(action: ActionData | undefined, platform: string): string | null {
  if (!action) return null;
  const mac = isMacPlatform(platform);
  const win = isWinPlatform(platform);
  if (action.kind === "mac_shortcut" && !mac) return tr("快捷指令只能在 macOS 上运行", "Apple Shortcuts only run on macOS");
  if (action.kind === "common" && action.target) {
    const t = action.target;
    if (!mac && MAC_ONLY_COMMON.has(t) && !(win && t === "dock")) {
      return tr("这个常见操作只在 macOS 上可用", "This common action is only available on macOS");
    }
    if (!win && WIN_ONLY_COMMON.has(t)) {
      return tr("这个常见操作只在 Windows 上可用", "This common action is only available on Windows");
    }
  }
  for (const step of action.steps ?? []) {
    const why = platformUnsupported(step.action, platform);
    if (why) return tf("动作链里有步骤无法执行（{why}）", "Macro contains an unsupported step ({why})", { why });
  }
  for (const cell of action.cells ?? []) {
    const why = platformUnsupported(cell.action, platform);
    if (why) return tf("九宫格里有格位无法执行（{why}）", "9-Grid contains an unsupported cell ({why})", { why });
  }
  return null;
}

export interface ImportWarnings {
  /** Button slots whose action cannot run on this system. */
  unsupported: number;
  /** App-layer double/long overrides a mouse key would swallow. */
  mouseShadowed: number;
  /** Nine-key actions whose registered layout misses required keys. */
  nineKeyIncomplete: number;
}

/** Problems in a library that the editor would not let you create, for the import message. */
export function importWarnings(library: RemoteLibraryData, platform: string): ImportWarnings {
  const out: ImportWarnings = { unsupported: 0, mouseShadowed: 0, nineKeyIncomplete: 0 };
  const visit = (a: ActionData | undefined) => {
    if (!a) return;
    if (platformUnsupported(a, platform)) out.unsupported += 1;
    const bindings = (a.spec as { bindings?: Record<string, string> } | undefined)?.bindings;
    if (a.kind === "nine_key" && bindings && Object.keys(bindings).length > 0) {
      if (NINE_KEY_REQUIRED.some((slot) => !bindings[slot])) out.nineKeyIncomplete += 1;
    }
  };
  for (const remote of library.remotes) {
    for (const profile of remote.profiles) {
      for (const b of profile.buttons) [b.action, b.double_action, b.long_action].forEach(visit);
      for (const layer of profile.app_layers) {
        for (const ov of Object.values(layer.overrides)) [ov.single, ov.double, ov.long].forEach(visit);
      }
      out.mouseShadowed += pruneMouseShadowedOverrides(profile).pruned;
    }
  }
  return out;
}

/** Slots the runtime needs before it opens nine-key input (`REQUIRED_BINDING_ROLES` in core). */
const NINE_KEY_REQUIRED = [
  ..."0123456789".split(""),
  "symbols",
  "mode",
  "left",
  "confirm",
  "right",
];

export function importWarningText(w: ImportWarnings): string {
  const parts: string[] = [];
  if (w.unsupported > 0) {
    parts.push(
      tf(
        "{n} 个按键动作在当前系统无法执行（已保留，按键详情里有标注）",
        "{n} action(s) cannot run on this OS (kept and flagged in Key Inspector)",
        { n: w.unsupported }
      )
    );
  }
  if (w.mouseShadowed > 0) {
    parts.push(
      tf(
        "{n} 个应用层双击/长按被鼠标键屏蔽，不会触发",
        "{n} app-layer double/hold override(s) are shadowed by a mouse key",
        { n: w.mouseShadowed }
      )
    );
  }
  if (w.nineKeyIncomplete > 0) {
    parts.push(
      tf(
        "{n} 个九键输入的键位不完整，需重新「设置九键键位」",
        "{n} 9-Key Input action(s) have incomplete slots — reconfigure 9-Key Slots",
        { n: w.nineKeyIncomplete }
      )
    );
  }
  return parts.length > 0
    ? tf("注意：{list}。", "Note: {list}.", { list: parts.join(tr("；", "; ")) })
    : "";
}

export function buttonHasAnyAction(btn: ButtonData): boolean {
  return (
    btn.action.kind !== "none" ||
    btn.double_action.kind !== "none" ||
    btn.long_action.kind !== "none"
  );
}

export function calloutMeta(
  btn: ButtonData,
  layer: AppLayerData | null,
  commonMap: ReadonlyMap<string, string>,
  platform: string
): { text: string; state: "empty" | "assigned" | "blocked"; overridden: boolean } {
  if (!isButtonConfigurable(btn)) {
    return {
      text: `${btn.name} · ${tr("不能设置", "Reserved")}`,
      state: "blocked",
      overridden: false,
    };
  }
  if (layer) {
    const overridden = Boolean(layer.overrides[btn.id] && Object.keys(layer.overrides[btn.id]).length > 0);
    const eff = effectiveButton(btn, layer);
    if (overridden) {
      if (!buttonHasAnyAction(eff)) {
        return { text: `★ ${btn.name}  ${tr("无操作", "No Action")}`, state: "assigned", overridden: true };
      }
      const base = calloutMeta(eff, null, commonMap, platform);
      return { text: `★ ${base.text}`, state: "assigned", overridden: true };
    }
    const inherited = calloutMeta(eff, null, commonMap, platform);
    return { text: inherited.text, state: "empty", overridden: false };
  }
  if (!buttonHasAnyAction(btn)) {
    return { text: btn.name, state: "empty", overridden: false };
  }
  if (btn.double_action.kind === "none" && btn.long_action.kind === "none") {
    return {
      text: `${btn.name}  ${actionText(btn.action, commonMap, platform)}`,
      state: "assigned",
      overridden: false,
    };
  }
  if (btn.double_action.kind === "none" && btn.long_action.kind === "repeat_single" && btn.action.kind !== "none") {
    return {
      text: `${btn.name}  ${actionText(btn.action, commonMap, platform)} · ${tr("长按连发", "Hold Repeat")}`,
      state: "assigned",
      overridden: false,
    };
  }
  const parts: string[] = [];
  if (btn.action.kind !== "none") parts.push(actionText(btn.action, commonMap, platform));
  if (btn.double_action.kind !== "none") {
    parts.push(`${tr("双击", "2×")} ${actionText(btn.double_action, commonMap, platform)}`);
  }
  if (btn.long_action.kind === "repeat_single") {
    parts.push(tr("长按连发", "Hold Repeat"));
  } else if (btn.long_action.kind !== "none") {
    parts.push(`${tr("长按", "Hold")} ${actionText(btn.long_action, commonMap, platform)}`);
  }
  return { text: `${btn.name}  ${parts.join(" / ")}`, state: "assigned", overridden: false };
}

export interface CalloutGestureRow {
  gesture: "single" | "double" | "long";
  badge: string;
  text: string;
}

export interface CalloutDetails {
  keyLabel: string;
  rows: CalloutGestureRow[];
  /** Shown when `rows` is empty (e.g. blocked or overridden to none). */
  emptyNote?: string;
  state: "empty" | "assigned" | "blocked";
  overridden: boolean;
  /** Plain summary used for native tooltips. */
  tooltipText: string;
}

/**
 * Structured callout metadata for RemoteCanvas: separates the button name from
 * explicit single / double / long rows so multi-gesture buttons stay readable without truncation.
 */
export function calloutDetails(
  btn: ButtonData,
  layer: AppLayerData | null,
  commonMap: ReadonlyMap<string, string>,
  platform: string
): CalloutDetails {
  const legacy = calloutMeta(btn, layer, commonMap, platform);
  if (!isButtonConfigurable(btn)) {
    return {
      keyLabel: btn.name,
      rows: [],
      emptyNote: tr("不能设置", "Reserved"),
      state: "blocked",
      overridden: false,
      tooltipText: legacy.text,
    };
  }
  const overridden = Boolean(
    layer && layer.overrides[btn.id] && Object.keys(layer.overrides[btn.id]).length > 0
  );
  const eff = layer ? effectiveButton(btn, layer) : btn;
  const keyLabel = overridden ? `★ ${btn.name}` : btn.name;
  const rows: CalloutGestureRow[] = [];

  if (eff.action.kind !== "none") {
    rows.push({
      gesture: "single",
      badge: tr("单击", "Tap"),
      text: actionText(eff.action, commonMap, platform),
    });
  }
  if (eff.double_action.kind !== "none") {
    rows.push({
      gesture: "double",
      badge: tr("双击", "2×"),
      text: actionText(eff.double_action, commonMap, platform),
    });
  }
  if (eff.long_action.kind === "repeat_single") {
    rows.push({
      gesture: "long",
      badge: tr("长按", "Hold"),
      text: tr("连发", "Repeat"),
    });
  } else if (eff.long_action.kind !== "none") {
    rows.push({
      gesture: "long",
      badge: tr("长按", "Hold"),
      text: actionText(eff.long_action, commonMap, platform),
    });
  }

  return {
    keyLabel,
    rows,
    emptyNote: overridden && rows.length === 0 ? tr("无操作", "No Action") : undefined,
    state: legacy.state,
    overridden,
    tooltipText: legacy.text,
  };
}
