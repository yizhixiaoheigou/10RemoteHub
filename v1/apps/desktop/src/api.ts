import { serialized } from "./learnPacing";
import { tr } from "./i18n";
import type {
  ActionData,
  AppMenuEntry,
  ChatFocusConfigData,
  CommonActionEntry,
  DetectedDevice,
  DiagnosticsBundle,
  DiscoveredBtDongle,
  DownloadedUpdateData,
  ImportBackupResponse,
  LaunchableAppInfo,
  PermissionsSnapshot,
  PhoneModesImportResult,
  PhoneRemoteLaunchableApp,
  PhoneRemoteOverview,
  PhoneRemoteSettingsPatch,
  ReleaseInfoData,
  RemoteLibraryData,
  RunningAppInfo,
  SourceStatus,
  UnlistedDevice,
  UiNotification,
  UpdateCheckResult,
  UpdateProgressEvent,
  UpdateSettingsSnapshot, UsbReceiverState } from "./types";

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
  }
}

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && Boolean(window.__TAURI_INTERNALS__);
}

async function tauriInvoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (isTauriRuntime()) {
    const { invoke } = await import("@tauri-apps/api/core");
    return invoke<T>(cmd, args);
  }
  throw new Error("preview-mode");
}

const PREVIEW_STATUS: SourceStatus = {
  source_id: "usb:0416:0602",
  transport: "usb_direct",
  keys: { state: "ready" },
  voice: { state: "ready" },
  exclusive_keys: true,
};

const PREVIEW_LIBRARY: RemoteLibraryData = {
  version: 2,
  active: "demo-remote",
  remotes: [
    {
      id: "demo-remote",
      name: "客厅遥控器",
      connections: [{ transport: "USB", vendor: 0x0416, product: 0x0602 }],
      voice_protocol: "usb-0416-0602",
      active_profile_id: "default",
      voice: {
        mic_source: "remote",
        preset: "wechat",
        trigger_keys: ["alt"],
        trigger_mode: "hold",
        record_mode: "hold",
        gain_db: 12,
        auto_focus: true,
        app_layers_enabled: true,
      },
      profiles: [
        {
          id: "default",
          name: "日常桌面",
          vendor: 0x0416,
          product: 0x0602,
          version: 1,
          buttons: [
            { id: "tv-power", name: "电源", trigger: "", rect: [194/793, 186/1983, 108/793, 104/1983], action: { kind: "none" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-tv", name: "TV", trigger: "", rect: [493/793, 186/1983, 108/793, 104/1983], action: { kind: "none" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-settings", name: "设置", trigger: "hid:12:235", rect: [191/793, 315/1983, 114/793, 77/1983], action: { kind: "common", target: "system_settings" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-mute", name: "静音", trigger: "hid:12:226", rect: [489/793, 315/1983, 114/793, 77/1983], action: { kind: "common", target: "mute" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-up", name: "上", trigger: "hid:7:82", role: "up", rect: [350/793, 386/1983, 93/793, 77/1983], action: { kind: "common", target: "scroll_up" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-left", name: "左", trigger: "hid:7:80", role: "left", rect: [211/793, 509/1983, 91/793, 93/1983], action: { kind: "common", target: "previous_tab" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-ok", name: "确定", trigger: "hid:12:65", role: "ok", rect: [307/793, 469/1983, 178/793, 180/1983], action: { kind: "common", target: "play_pause" }, double_action: { kind: "shortcut", keys: ["cmd", "s"] }, long_action: { kind: "cheat_sheet" } },
            { id: "tv-right", name: "右", trigger: "hid:7:79", role: "right", rect: [491/793, 509/1983, 91/793, 93/1983], action: { kind: "common", target: "next_tab" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-down", name: "下", trigger: "hid:7:81", role: "down", rect: [350/793, 650/1983, 93/793, 85/1983], action: { kind: "common", target: "scroll_down" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-menu", name: "菜单", trigger: "hid:7:101", rect: [193/793, 745/1983, 112/793, 77/1983], action: { kind: "grid", target: "快捷面板", cells: [{ title: "复制", action: { kind: "common", target: "copy" } }] }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-back", name: "返回", trigger: "hid:12:548", role: "back", rect: [490/793, 745/1983, 112/793, 77/1983], action: { kind: "shortcut", keys: ["esc"] }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-voice", name: "语音", trigger: "hid:7:62", role: "voice", rect: [328/793, 763/1983, 138/793, 136/1983], action: { kind: "voice" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-volume-up", name: "音量 +", trigger: "hid:12:233", rect: [198/793, 903/1983, 101/793, 99/1983], action: { kind: "common", target: "volume_up" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-home", name: "主页", trigger: "hid:12:547", rect: [348/793, 912/1983, 99/793, 100/1983], action: { kind: "common", target: "app_switcher" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-channel-up", name: "频道 +", trigger: "hid:7:75", rect: [499/793, 903/1983, 101/793, 99/1983], action: { kind: "common", target: "page_up" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-volume-down", name: "音量 −", trigger: "hid:12:234", rect: [198/793, 1041/1983, 101/793, 95/1983], action: { kind: "common", target: "volume_down" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-m", name: "M", trigger: "hid:12:240", rect: [348/793, 1029/1983, 99/793, 99/1983], action: { kind: "cycle_profile" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-channel-down", name: "频道 −", trigger: "hid:7:78", rect: [499/793, 1041/1983, 101/793, 95/1983], action: { kind: "common", target: "page_down" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-number-1", name: "1", trigger: "hid:7:30", role: "1", rect: [198/793, 1160/1983, 102/793, 102/1983], action: { kind: "common", target: "copy" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-number-2", name: "2", trigger: "hid:7:31", role: "2", rect: [348/793, 1160/1983, 102/793, 102/1983], action: { kind: "common", target: "paste" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-number-3", name: "3", trigger: "hid:7:32", role: "3", rect: [498/793, 1160/1983, 102/793, 102/1983], action: { kind: "common", target: "undo" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-number-4", name: "4", trigger: "hid:7:33", role: "4", rect: [198/793, 1276/1983, 102/793, 102/1983], action: { kind: "none" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-number-5", name: "5", trigger: "hid:7:34", role: "5", rect: [348/793, 1276/1983, 102/793, 102/1983], action: { kind: "none" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-number-6", name: "6", trigger: "hid:7:35", role: "6", rect: [498/793, 1276/1983, 102/793, 102/1983], action: { kind: "none" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-number-7", name: "7", trigger: "hid:7:36", role: "7", rect: [198/793, 1392/1983, 102/793, 102/1983], action: { kind: "none" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-number-8", name: "8", trigger: "hid:7:37", role: "8", rect: [348/793, 1392/1983, 102/793, 102/1983], action: { kind: "none" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-number-9", name: "9", trigger: "hid:7:38", role: "9", rect: [498/793, 1392/1983, 102/793, 102/1983], action: { kind: "none" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-number-#", name: "#", trigger: "hid:7:204", role: "hash", rect: [198/793, 1508/1983, 102/793, 102/1983], action: { kind: "nine_key" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-number-0", name: "0", trigger: "hid:7:39", role: "0", rect: [348/793, 1508/1983, 102/793, 102/1983], action: { kind: "none" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
            { id: "tv-number-*", name: "*", trigger: "hid:7:85", role: "star", rect: [498/793, 1508/1983, 102/793, 102/1983], action: { kind: "common", target: "screenshot" }, double_action: { kind: "none" }, long_action: { kind: "none" } },
          ],
          app_layers: [
            {
              id: "layer-code",
              app_id: "com.microsoft.VSCode",
              name: "VS Code",
              enabled: true,
              overrides: {
                "tv-ok": {
                  single: { kind: "shortcut", keys: ["cmd", "s"] },
                },
              },
            },
          ],
        },
      ],
    },
  ],
};

export async function subscribeRuntimeEvents(
  handler: (note: UiNotification) => void
): Promise<() => void> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  const { listen } = await import("@tauri-apps/api/event");
  const unlisten = await listen<UiNotification>("remotehub://event", (ev) => {
    handler(ev.payload);
  });
  return unlisten;
}

/** 「重新检测」: re-arm one receiver connection attempt (collectors never loop by themselves). */
export async function retryConnection(): Promise<void> {
  if (isTauriRuntime()) {
    await tauriInvoke<void>("retry_connection");
  }
}

export async function fetchSourceStatus(): Promise<SourceStatus> {
  if (isTauriRuntime()) {
    return tauriInvoke<SourceStatus>("get_source_status");
  }
  return PREVIEW_STATUS;
}

export interface LibrarySnapshotData {
  library: RemoteLibraryData;
  revision: string | null;
}

export interface ChatFocusSnapshotData {
  config: ChatFocusConfigData;
  revision: string | null;
}

export async function loadLibrary(): Promise<RemoteLibraryData> {
  if (isTauriRuntime()) {
    return tauriInvoke<RemoteLibraryData>("load_library");
  }
  return structuredClone(PREVIEW_LIBRARY);
}

export async function loadLibrarySnapshot(): Promise<LibrarySnapshotData> {
  if (isTauriRuntime()) {
    return tauriInvoke<LibrarySnapshotData>("load_library_snapshot");
  }
  return { library: structuredClone(PREVIEW_LIBRARY), revision: null };
}

export async function getLibraryRevision(): Promise<string | null> {
  if (isTauriRuntime()) {
    return tauriInvoke<string | null>("get_library_revision");
  }
  return null;
}

export async function recoverCorruptConfig(): Promise<string | null> {
  if (isTauriRuntime()) {
    return tauriInvoke<string | null>("recover_corrupt_config");
  }
  return null;
}

export async function saveLibrary(
  library: RemoteLibraryData,
  expectedRevision?: string | null
): Promise<string | null> {
  if (isTauriRuntime()) {
    return tauriInvoke<string | null>("save_library", {
      library,
      expectedRevision: expectedRevision ?? null,
    });
  }
  // Preview mode keeps state in memory.
  return expectedRevision ?? null;
}

export async function fetchDiagnosticsBundle(): Promise<DiagnosticsBundle> {
  if (isTauriRuntime()) {
    return tauriInvoke<DiagnosticsBundle>("get_diagnostics_bundle");
  }
  return {
    version: "1.0.0",
    platform: "preview",
    source_status: PREVIEW_STATUS,
    recent_events: [],
  };
}

export async function listUnlistedDevices(): Promise<UnlistedDevice[]> {
  if (isTauriRuntime()) {
    return tauriInvoke<UnlistedDevice[]>("list_unlisted_devices");
  }
  return [];
}

export async function appVersion(): Promise<string> {
  if (isTauriRuntime()) {
    const { getVersion } = await import("@tauri-apps/api/app");
    return getVersion();
  }
  return "preview";
}

export async function listDetectedDevices(): Promise<DetectedDevice[]> {
  if (isTauriRuntime()) {
    return tauriInvoke<DetectedDevice[]>("list_detected_devices");
  }
  return [
    {
      id: "usb:0416:0602",
      name: "专用 USB 接收器",
      transport: "USB",
      vendor: 0x0416,
      product: 0x0602,
      voice_protocol: "usb-0416-0602",
      exclusive_ready: true,
      needs_takeover: false,
    },
  ];
}

export async function getUsbReceiverState(): Promise<UsbReceiverState | null> {
  if (isTauriRuntime()) {
    return tauriInvoke<UsbReceiverState>("usb_receiver_state");
  }
  return null;
}

export async function listBtDongles(): Promise<DiscoveredBtDongle[]> {
  if (isTauriRuntime()) {
    return tauriInvoke<DiscoveredBtDongle[]>("list_bt_dongles");
  }
  return [];
}

export async function getPermissionsStatus(): Promise<PermissionsSnapshot> {
  if (isTauriRuntime()) {
    return tauriInvoke<PermissionsSnapshot>("get_permissions_status");
  }
  return {
    accessibility_granted: true,
    input_monitoring_granted: true,
    virtual_mic_installed: true,
    driver_service_installed: false,
    platform: "darwin",
  };
}

export async function openPermissionSettings(kind: string): Promise<void> {
  if (isTauriRuntime()) {
    await tauriInvoke<void>("open_permission_settings", { kind });
  }
}

export async function installVirtualMic(): Promise<string> {
  if (isTauriRuntime()) {
    return tauriInvoke<string>("install_virtual_mic");
  }
  return "虚拟麦克风（VB-CABLE，来自 www.vb-cable.com 捐赠软件）已安装就绪。";
}

export async function getAutostart(): Promise<boolean> {
  if (isTauriRuntime()) {
    return tauriInvoke<boolean>("get_autostart");
  }
  return false;
}

export async function setAutostart(enabled: boolean): Promise<void> {
  if (isTauriRuntime()) {
    await tauriInvoke<void>("set_autostart", { enabled });
  }
}

export async function triggerExclusiveTakeover(
  enable: boolean,
  vendor?: number,
  product?: number,
  instanceId?: string | null
): Promise<string> {
  if (isTauriRuntime()) {
    return tauriInvoke<string>("trigger_exclusive_takeover", {
      enable,
      vendor: vendor ?? null,
      product: product ?? null,
      instanceId: instanceId ?? null,
    });
  }
  return enable ? "已接管接收器" : "已还原系统驱动，接收器不再由 App 接管";
}

export async function confirmExclusiveTakeover(keep: boolean): Promise<void> {
  if (isTauriRuntime()) {
    await tauriInvoke<void>("confirm_exclusive_takeover", { keep });
  }
}

export async function subscribeTakeoverConfirm(
  handler: (ev: { active: boolean; seconds: number }) => void
): Promise<() => void> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  const { listen } = await import("@tauri-apps/api/event");
  return listen<{ active: boolean; seconds: number }>("remotehub://takeover-confirm", (ev) => {
    handler(ev.payload);
  });
}

/** Tray / menu-bar navigation requests: "settings" | "onboarding" | "update". */
export async function subscribeNavigate(handler: (target: string) => void): Promise<() => void> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  const { listen } = await import("@tauri-apps/api/event");
  return listen<{ target: string }>("remotehub://navigate", (ev) => {
    handler(ev.payload.target);
  });
}

/** Voice page path test: play a WAV file into the virtual mic; resolves with its length (s). */
export async function startWavTest(bytes: Uint8Array): Promise<number> {
  if (!isTauriRuntime()) throw new Error(tr("预览模式不支持录音测试", "Recording test is unavailable in browser preview"));
  return tauriInvoke<number>("start_wav_test", { wav: Array.from(bytes) });
}

export async function stopWavTest(): Promise<void> {
  if (isTauriRuntime()) await tauriInvoke<void>("stop_wav_test");
}

export interface VirtualMicCheck {
  detected: boolean;
  latency_ms: number | null;
  tone_over_baseline_db: number;
}

/** 「检查虚拟声卡」 (Windows): a test tone into CABLE Input, listened for on CABLE Output. */
export async function checkVirtualMic(): Promise<VirtualMicCheck> {
  if (!isTauriRuntime()) throw new Error(tr("预览模式不支持检查虚拟声卡", "Virtual mic check is unavailable in browser preview"));
  return tauriInvoke<VirtualMicCheck>("check_virtual_mic");
}

/** 「导出日志」: one text file on the desktop (no audio or text); resolves with its path. */
export async function exportLogs(): Promise<string> {
  if (!isTauriRuntime()) throw new Error(tr("预览模式不支持导出日志", "Log export is unavailable in browser preview"));
  return tauriInvoke<string>("export_logs");
}

export interface SignalRecordingProgress {
  elapsed_ms: number;
  lines: number;
}

/** 「录一段给开发者」: start recording what the remotes send. */
export async function startSignalRecording(): Promise<void> {
  if (!isTauriRuntime()) throw new Error(tr("预览模式不支持录制按键", "Key recording is unavailable in browser preview"));
  await tauriInvoke<void>("start_signal_recording");
}

export async function signalRecordingProgress(): Promise<SignalRecordingProgress | null> {
  if (!isTauriRuntime()) return null;
  return tauriInvoke<SignalRecordingProgress | null>("signal_recording_progress");
}

/** Stop recording; with `save` resolves with the saved file's path, otherwise discards it. */
export async function finishSignalRecording(save: boolean): Promise<string | null> {
  if (!isTauriRuntime()) return null;
  return tauriInvoke<string | null>("finish_signal_recording", { save });
}

export async function openLogsDir(): Promise<void> {
  if (isTauriRuntime()) await tauriInvoke<void>("open_logs_dir");
}

/** 「录下遥控器的声音」(troubleshooting): resolves with whether it is on now. */
export async function setVoiceTakeRecording(enabled: boolean): Promise<boolean> {
  if (!isTauriRuntime()) return false;
  return tauriInvoke<boolean>("set_voice_take_recording", { enabled });
}

/** Battery level of each connected remote that reports one (saved remote id → percent). */
export async function fetchRemoteBatteries(): Promise<Record<string, number>> {
  if (!isTauriRuntime()) return {};
  return tauriInvoke<Record<string, number>>("remote_batteries");
}

export async function voiceTakeRecording(): Promise<boolean> {
  if (!isTauriRuntime()) return false;
  return tauriInvoke<boolean>("voice_take_recording");
}

export async function openVoiceTakesDir(): Promise<void> {
  if (isTauriRuntime()) await tauriInvoke<void>("open_voice_takes_dir");
}

/** HUD page → backend: measured content size so the HUD window never clips or floats oddly. */
export async function hudReportSize(kind: string, width: number, height: number): Promise<void> {
  if (isTauriRuntime()) {
    await tauriInvoke<void>("hud_report_size", { kind, width, height });
  }
}

export async function hudClickGridCell(index: number): Promise<void> {
  if (isTauriRuntime()) {
    await tauriInvoke<void>("hud_click_grid_cell", { index });
  }
}

export async function emergencyStopVoice(): Promise<void> {
  if (isTauriRuntime()) {
    await tauriInvoke<void>("emergency_stop_voice");
  }
}

export async function listMacShortcuts(): Promise<string[]> {
  try {
    return await tauriInvoke<string[]>("list_mac_shortcuts");
  } catch {
    return ["专注模式", "晚安模式"];
  }
}

export async function listCommonActions(): Promise<CommonActionEntry[]> {
  try {
    return await tauriInvoke<CommonActionEntry[]>("list_common_actions");
  } catch {
    return [
      { target: "play_pause", name: "播放 / 暂停" },
      { target: "volume_up", name: "音量 +" },
      { target: "volume_down", name: "音量 −" },
      { target: "mute", name: "静音" },
      { target: "scroll_up", name: "向上滚动" },
      { target: "scroll_down", name: "向下滚动" },
      { target: "page_up", name: "向上翻页" },
      { target: "page_down", name: "向下翻页" },
      { target: "previous_tab", name: "上个标签页" },
      { target: "next_tab", name: "下个标签页" },
      { target: "copy", name: "复制" },
      { target: "paste", name: "粘贴" },
      { target: "undo", name: "撤销" },
      { target: "screenshot", name: "截图" },
      { target: "system_settings", name: "打开系统设置" },
      { target: "switch_app", name: "切换应用" },
      { target: "app_switcher", name: "显示所有应用并选择" },
    ];
  }
}

export interface AudioOutputDeviceInfo {
  id: string;
  name: string;
  is_virtual_mic: boolean;
}

export async function listAudioOutputDevices(): Promise<AudioOutputDeviceInfo[]> {
  try {
    return await tauriInvoke<AudioOutputDeviceInfo[]>("list_audio_output_devices");
  } catch {
    return [];
  }
}

export async function checkAudioDeviceReady(
  outputDevice?: string | null
): Promise<{ ok: boolean; error?: string }> {
  try {
    await tauriInvoke<void>("check_audio_device_ready", {
      outputDevice: outputDevice?.trim() || null,
    });
    return { ok: true };
  } catch (err) {
    return { ok: false, error: String(err) };
  }
}

/** 补键组件: lets the app recover keys the system drops (macOS: Bluetooth logging profile; Windows: BthPort ETW service). */
export interface KeyTopUpStatus {
  supported: boolean;
  installed: boolean;
  /** Installed, but Windows must restart once before the dropped keys can be read. */
  restart_needed?: boolean;
}

export async function keyTopUpStatus(): Promise<KeyTopUpStatus> {
  try {
    return await tauriInvoke<KeyTopUpStatus>("key_topup_status");
  } catch {
    return { supported: false, installed: false };
  }
}

/** Install the 补键组件; resolves with a hint for the user (macOS: finish in System Settings). */
export async function installKeyTopUp(): Promise<string> {
  return await tauriInvoke<string>("install_key_topup");
}

export async function uninstallKeyTopUp(): Promise<string> {
  return await tauriInvoke<string>("uninstall_key_topup");
}

/** Optional Windows driver-level virtual USB keyboard (WinUHid, MIT): bypasses LLKHF_INJECTED filtering
 *  so Windows speech apps such as Doubao (Right Alt) and elevated windows respond like a real keyboard. */
export interface VirtualKeyboardStatus {
  supported: boolean;
  package_present: boolean;
  driver_installed: boolean;
  service_running: boolean;
  ready: boolean;
}

export async function virtualKeyboardStatus(): Promise<VirtualKeyboardStatus> {
  try {
    return await tauriInvoke<VirtualKeyboardStatus>("virtual_keyboard_status");
  } catch {
    return {
      supported: false,
      package_present: false,
      driver_installed: false,
      service_running: false,
      ready: false,
    };
  }
}

export async function installVirtualKeyboard(): Promise<string> {
  return await tauriInvoke<string>("install_virtual_keyboard");
}

export async function uninstallVirtualKeyboard(): Promise<string> {
  return await tauriInvoke<string>("uninstall_virtual_keyboard");
}

export async function openProfilesSettings(): Promise<void> {
  await tauriInvoke<void>("open_profiles_settings");
}

type LearnTargetArg = {
  vendor?: number;
  product?: number;
  bleAddress?: string;
  transport?: "usb" | "ble" | "hid" | string;
  sourceId?: string;
} | null;

/** In call order: an effect's cleanup (off) must never land after the next effect (on). */
export const setLearnMode: (enabled: boolean, target?: LearnTargetArg) => Promise<void> = serialized(
  async (enabled: boolean, target?: LearnTargetArg) => {
    try {
      await tauriInvoke<void>("set_learn_mode", {
        enabled,
        targetVendor: target?.vendor ?? null,
        targetProduct: target?.product ?? null,
        targetBleAddress: target?.bleAddress ?? null,
        targetTransport: target?.transport ?? null,
        targetSourceId: target?.sourceId ?? null,
      });
    } catch {
      // ignore in preview
    }
  }
);

export async function getHudSnapshot(): Promise<import("./types").HudSnapshot> {
  try {
    return await tauriInvoke<import("./types").HudSnapshot>("get_hud_snapshot");
  } catch {
    return { kind: "hidden" };
  }
}

export async function rectifyRemotePhoto(
  rgba: number[],
  width: number,
  height: number,
  corners: [number, number][]
): Promise<{ width: number; height: number; rgba: number[] }> {
  return tauriInvoke("rectify_remote_photo", {
    rgba,
    width,
    height,
    corners,
  });
}

export interface PickedUiElementData {
  application: string;
  spec: {
    app_name?: string;
    role: string;
    label: string;
    signature: string;
  };
}

export async function pickUiElement(delayMs = 3000): Promise<PickedUiElementData> {
  return tauriInvoke<PickedUiElementData>("pick_ui_element", { delayMs });
}

export async function probeUiElement(
  targetApp?: string | null,
  op: "press" | "focus" | "composer" | "history" = "press"
): Promise<PickedUiElementData | null> {
  if (!isTauriRuntime()) {
    return {
      application: targetApp || "com.apple.Safari",
      spec: {
        app_name: targetApp ? "目标应用" : "Safari",
        role: op === "focus" ? "AXTextArea" : op === "history" ? "AXScrollArea" : "AXButton",
        label: op === "focus" ? "聊天输入框" : op === "history" ? "聊天记录区域" : "示例按钮",
        signature: "preview-sig-001",
      },
    };
  }
  return tauriInvoke<PickedUiElementData | null>("probe_ui_element", {
    targetApp: targetApp || null,
    op,
  });
}

export async function listRunningApps(): Promise<RunningAppInfo[]> {
  if (!isTauriRuntime()) {
    return [
      { app_id: "com.tencent.xinWeChat", name: "微信", pid: 1001 },
      { app_id: "com.apple.Safari", name: "Safari 浏览器", pid: 1002 },
      { app_id: "com.microsoft.VSCode", name: "VS Code", pid: 1003 },
    ];
  }
  return tauriInvoke<RunningAppInfo[]>("list_running_apps");
}

export async function listLaunchableApps(): Promise<LaunchableAppInfo[]> {
  if (!isTauriRuntime()) {
    return [
      { name: "微信", path: "C:\\Program Files\\Tencent\\Weixin\\Weixin.exe", source: "running" },
      { name: "WorkBuddy", path: "C:\\Program Files\\WorkBuddy\\WorkBuddy.exe", source: "desktop" },
      { name: "QQ", path: "D:\\Program Files\\Tencent\\QQNT\\QQ.exe", source: "desktop" },
      { name: "Visual Studio Code", path: "C:\\Program Files\\Microsoft VS Code\\Code.exe", source: "start_menu" },
    ];
  }
  return tauriInvoke<LaunchableAppInfo[]>("list_launchable_apps");
}

export type FileDropEvent =
  | { type: "hover" }
  | { type: "leave" }
  | { type: "drop"; paths: string[] };

export async function subscribeFileDrop(
  handler: (ev: FileDropEvent) => void
): Promise<() => void> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  const { getCurrentWebview } = await import("@tauri-apps/api/webview");
  const unlisten = await getCurrentWebview().onDragDropEvent((event) => {
    const p = event.payload;
    if (p.type === "enter" || p.type === "over") {
      handler({ type: "hover" });
    } else if (p.type === "drop") {
      handler({ type: "drop", paths: p.paths ?? [] });
    } else {
      handler({ type: "leave" });
    }
  });
  return unlisten;
}

export async function listAppMenus(application: string): Promise<AppMenuEntry[]> {
  if (!isTauriRuntime()) {
    return [
      { path: ["文件", "新建标签页"], display: "文件 → 新建标签页", shortcut: "⌘T" },
      { path: ["显示", "隐藏侧边栏"], display: "显示 → 隐藏侧边栏", shortcut: "⌥⌘S" },
      { path: ["窗口", "最小化"], display: "窗口 → 最小化", shortcut: "⌘M" },
    ];
  }
  return tauriInvoke<AppMenuEntry[]>("list_app_menus", { application });
}

export async function pickPathDialog(kind: "app" | "file" | "folder"): Promise<string | null> {
  if (!isTauriRuntime()) {
    return kind === "app"
      ? "/Applications/Notes.app"
      : kind === "folder"
        ? "~/Documents"
        : "~/notes.md";
  }
  return tauriInvoke<string | null>("pick_path_dialog", { kind });
}

export async function getChatFocusConfig(): Promise<ChatFocusConfigData> {
  if (!isTauriRuntime()) {
    return { enabled: false, voice_auto_focus: true, apps: {} };
  }
  return tauriInvoke<ChatFocusConfigData>("get_chat_focus_config");
}

export async function getChatFocusSnapshot(): Promise<ChatFocusSnapshotData> {
  if (!isTauriRuntime()) {
    return { config: { enabled: false, voice_auto_focus: true, apps: {} }, revision: null };
  }
  return tauriInvoke<ChatFocusSnapshotData>("get_chat_focus_snapshot");
}

/** What chat focus last did in each app (for the settings page). */
export async function getChatFocusStatus(): Promise<import("./types").ChatFocusStatusEntry[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  try {
    return await tauriInvoke<import("./types").ChatFocusStatusEntry[]>("get_chat_focus_status");
  } catch {
    return [];
  }
}

export async function reloadChatFocusConfig(): Promise<ChatFocusConfigData> {
  if (!isTauriRuntime()) {
    return { enabled: false, voice_auto_focus: true, apps: {} };
  }
  return tauriInvoke<ChatFocusConfigData>("reload_chat_focus_config");
}

export async function reloadChatFocusSnapshot(): Promise<ChatFocusSnapshotData> {
  if (!isTauriRuntime()) {
    return { config: { enabled: false, voice_auto_focus: true, apps: {} }, revision: null };
  }
  return tauriInvoke<ChatFocusSnapshotData>("reload_chat_focus_snapshot");
}

export async function saveChatFocusConfig(
  config: ChatFocusConfigData,
  expectedRevision?: string | null
): Promise<string | null> {
  if (isTauriRuntime()) {
    return tauriInvoke<string | null>("save_chat_focus_config", {
      config,
      expectedRevision: expectedRevision ?? null,
    });
  }
  return expectedRevision ?? null;
}

export interface BleDiscoveredPeerData {
  address: string;
  address_type: string;
  name: string;
  rssi: number;
  has_hid_uuid: boolean;
  appearance?: number | null;
  score: number;
}

export interface BleBondRecordData {
  address: string;
  address_type: string;
  name: string;
  vendor: number;
  product: number;
  voice_protocol?: string | null;
}

export async function scanBleRemotes(durationMs = 5000): Promise<BleDiscoveredPeerData[]> {
  return tauriInvoke<BleDiscoveredPeerData[]>("scan_ble_remotes", { durationMs });
}

export async function connectBleRemote(
  address: string,
  addressType: string,
  name: string
): Promise<BleBondRecordData> {
  return tauriInvoke<BleBondRecordData>("connect_ble_remote", {
    address,
    addressType,
    name,
  });
}

export async function disconnectBleRemote(): Promise<void> {
  try {
    await tauriInvoke<void>("disconnect_ble_remote");
  } catch {
    // ignore in preview
  }
}

export async function getForegroundApp(): Promise<string | null> {
  try {
    return await tauriInvoke<string | null>("get_foreground_app");
  } catch {
    return "com.apple.Safari";
  }
}

export async function testAction(action: ActionData): Promise<void> {
  if (isTauriRuntime()) {
    await tauriInvoke<void>("test_action", { action });
  }
}

export interface ExportedBackupResult {
  path: string;
  directory: string;
  file_name: string;
}

export interface PickedBackupFile {
  path: string;
  file_name: string;
  content: string;
}

export async function exportBackupWithDialog(params: {
  kind: "library" | "remote" | "profile";
  remoteId?: string;
  profileId?: string;
  defaultFilename: string;
  dialogTitle: string;
}): Promise<ExportedBackupResult | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  return tauriInvoke<ExportedBackupResult | null>("export_backup_with_dialog", {
    kind: params.kind,
    remoteId: params.remoteId ?? null,
    profileId: params.profileId ?? null,
    defaultFilename: params.defaultFilename,
    dialogTitle: params.dialogTitle,
  });
}

export async function pickBackupFileForImport(
  dialogTitle: string
): Promise<PickedBackupFile | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  return tauriInvoke<PickedBackupFile | null>("pick_backup_file_for_import", {
    dialogTitle,
  });
}

export async function revealFileInFolder(path: string): Promise<void> {
  if (isTauriRuntime()) {
    await tauriInvoke<void>("reveal_file_in_folder", { path });
  }
}

export async function exportRemoteBackupJson(remoteId?: string): Promise<string> {
  const isSingle = remoteId !== undefined;
  if (isTauriRuntime()) {
    return tauriInvoke<string>("export_remote_backup_json", {
      scope: isSingle ? "remote" : "library",
      remoteId: isSingle ? remoteId : null,
    });
  }
  const remotes = isSingle
    ? PREVIEW_LIBRARY.remotes.filter((r) => r.id === remoteId)
    : PREVIEW_LIBRARY.remotes;
  return JSON.stringify(
    {
      format: "10remotehub.backup.v1",
      schema_version: 2,
      app_version: "1.0.0",
      exported_at: Math.floor(Date.now() / 1000),
      scope: isSingle ? "remote" : "library",
      active: remotes[0]?.id ?? "",
      remotes,
    },
    null,
    2
  );
}

export async function exportProfileJson(profileId: string): Promise<string> {
  if (isTauriRuntime()) {
    return tauriInvoke<string>("export_profile_json", { profileId });
  }
  return exportRemoteBackupJson(PREVIEW_LIBRARY.remotes[0]?.id);
}

export async function importBackupJson(
  rawJson: string,
  replace: boolean
): Promise<ImportBackupResponse> {
  return tauriInvoke<ImportBackupResponse>("import_backup_json", { rawJson, replace });
}

export async function importProfileJson(
  rawJson: string,
  replace: boolean
): Promise<RemoteLibraryData> {
  return tauriInvoke<RemoteLibraryData>("import_profile_json", { rawJson, replace });
}

export async function subscribeUpdateProgress(
  handler: (ev: UpdateProgressEvent) => void
): Promise<() => void> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  const { listen } = await import("@tauri-apps/api/event");
  return listen<UpdateProgressEvent>("remotehub://update-progress", (ev) => {
    handler(ev.payload);
  });
}

export async function getUpdateSettings(): Promise<UpdateSettingsSnapshot> {
  try {
    return await tauriInvoke<UpdateSettingsSnapshot>("get_update_settings");
  } catch {
    return {
      current_version: "1.0.0",
      platform_target: "macos-arm64",
      auto_check: true,
      feed_url: "",
      default_feed_url: "https://api.github.com/repos/yizhixiaoheigou/10RemoteHub/releases/latest",
      skipped_version: "",
      backups_dir: "~/Library/Application Support/RemoteHub/backups",
    };
  }
}

export async function setUpdateSettings(patch: {
  autoCheck?: boolean;
  feedUrl?: string;
  skippedVersion?: string;
}): Promise<UpdateSettingsSnapshot> {
  if (isTauriRuntime()) {
    return tauriInvoke<UpdateSettingsSnapshot>("set_update_settings", {
      autoCheck: patch.autoCheck,
      feedUrl: patch.feedUrl,
      skippedVersion: patch.skippedVersion,
    });
  }
  const cur = await getUpdateSettings();
  return {
    ...cur,
    auto_check: patch.autoCheck ?? cur.auto_check,
    feed_url: patch.feedUrl ?? cur.feed_url,
    skipped_version: patch.skippedVersion ?? cur.skipped_version,
  };
}

export async function checkForUpdate(customFeedUrl?: string): Promise<UpdateCheckResult> {
  try {
    return await tauriInvoke<UpdateCheckResult>("check_for_update", {
      customFeedUrl: customFeedUrl ?? null,
    });
  } catch (err) {
    if (isTauriRuntime()) throw err;
    return {
      current_version: "1.0.0",
      platform_target: "macos-arm64",
      available: false,
      skipped: false,
      feed_url: "https://api.github.com/repos/yizhixiaoheigou/10RemoteHub/releases/latest",
      release: null,
    };
  }
}

export async function downloadUpdate(release: ReleaseInfoData): Promise<DownloadedUpdateData> {
  return tauriInvoke<DownloadedUpdateData>("download_update", { release });
}

export async function cancelUpdateDownload(): Promise<void> {
  try {
    await tauriInvoke<void>("cancel_update_download");
  } catch {
    // ignore in preview
  }
}

export async function installDownloadedUpdate(): Promise<void> {
  return tauriInvoke<void>("install_downloaded_update");
}

export async function openExternalUrl(url: string): Promise<void> {
  try {
    await tauriInvoke<void>("open_external_url", { url });
  } catch {
    if (typeof window !== "undefined") {
      window.open(url, "_blank", "noopener,noreferrer");
    }
  }
}

export async function openBackupsFolder(): Promise<void> {
  try {
    await tauriInvoke<void>("open_backups_folder");
  } catch {
    // ignore in preview
  }
}

export async function setVoiceHudEnabled(enabled: boolean): Promise<void> {
  if (isTauriRuntime()) {
    await tauriInvoke<void>("set_voice_hud_enabled", { enabled });
  }
}

export async function setReleaseWebviewOnClose(enabled: boolean): Promise<void> {
  if (isTauriRuntime()) {
    await tauriInvoke<void>("set_release_webview_on_close", { enabled });
  }
}

export async function releaseWebviewMemory(): Promise<boolean> {
  if (!isTauriRuntime()) return false;
  return await tauriInvoke<boolean>("release_webview_memory");
}

export async function takePendingNavigate(): Promise<string | null> {
  if (!isTauriRuntime()) return null;
  try {
    return await tauriInvoke<string | null>("take_pending_navigate");
  } catch {
    return null;
  }
}

export async function setOnboardingCompleted(completed: boolean): Promise<void> {
  try {
    await tauriInvoke<void>("set_onboarding_completed", { completed });
  } catch {
    // ignore in preview
  }
}

export async function dismissMacRegrantPrompt(): Promise<void> {
  if (!isTauriRuntime()) return;
  try {
    await tauriInvoke<void>("dismiss_mac_regrant_prompt");
  } catch {
    // ignore in preview
  }
}

export async function setUiLocale(locale: string): Promise<void> {
  if (!isTauriRuntime()) return;
  try {
    await tauriInvoke<void>("set_ui_locale", { locale });
  } catch {
    // ignore in preview
  }
}

export async function subscribeLocaleChanged(
  cb: (locale: string) => void
): Promise<() => void> {
  if (!isTauriRuntime()) return () => {};
  try {
    const mod = await import("@tauri-apps/api/event");
    const unlisten = await mod.listen<{ locale?: string }>("remotehub://locale-changed", (ev) => {
      if (ev.payload?.locale) cb(ev.payload.locale);
    });
    return unlisten;
  } catch {
    return () => {};
  }
}

const PREVIEW_QR_SVG = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 29 29" shape-rendering="crispEdges"><rect width="29" height="29" fill="#fff"/><path fill="#111" d="M2 2h7v7H2zM3 3v5h5V3H3zm1 1h3v3H4zM20 2h7v7h-7zm1 1v5h5V3h-5zm1 1h3v3h-3zM2 20h7v7H2zm1 1v5h5v-5H3zm1 1h3v3H4zM11 2h2v2h-2zm4 0h3v1h-3zm-4 4h1v3h-1zm3 1h4v2h-4zm-12 4h3v2H2zm5 0h6v1H7zm8 0h4v2h-4zm6 0h6v1h-6zM4 14h4v2H4zm6 0h5v3h-5zm7 1h4v2h-4zm6-1h4v3h-4zM11 19h3v3h-3zm5 1h5v5h-5zm1 1v3h3v-3h-3zm6-1h4v2h-4zm-12 4h3v3h-3zm7 2h4v1h-4zm6-1h3v2h-3z"/></svg>`;

let previewPhoneState: PhoneRemoteOverview = {
  enabled: false,
  running: false,
  version: "1.0.0",
  os: "macos",
  hostname: "MacBook",
  host_ip: "192.0.2.10",
  all_ips: ["192.0.2.10", "192.0.2.11"],
  port: 8765,
  preferred_port: 8765,
  preferred_ip: null,
  token: "8f4a2c91e30b7d56",
  pair_uri: "squirrelremote://192.0.2.10:8765?token=8f4a2c91e30b7d56",
  qr_svg: PREVIEW_QR_SVG,
  clients: [],
  apps: [
    { id: "safari", name: "Safari", path: "/Applications/Safari.app" },
  ],
  voice_enabled: true,
  voice_ready: true,
  phone_modes: null,
  pending_import: 0,
  last_error: null,
  permission_granted: true,
  virtual_mic_installed: true,
};

export async function getPhoneRemoteStatus(): Promise<PhoneRemoteOverview> {
  if (isTauriRuntime()) {
    return tauriInvoke<PhoneRemoteOverview>("phone_remote_status");
  }
  return structuredClone(previewPhoneState);
}

export async function setPhoneRemoteEnabled(enabled: boolean): Promise<PhoneRemoteOverview> {
  if (isTauriRuntime()) {
    return tauriInvoke<PhoneRemoteOverview>("phone_remote_set_enabled", { enabled });
  }
  previewPhoneState = { ...previewPhoneState, enabled, running: enabled };
  return structuredClone(previewPhoneState);
}

export async function updatePhoneRemoteSettings(
  patch: PhoneRemoteSettingsPatch
): Promise<PhoneRemoteOverview> {
  if (isTauriRuntime()) {
    return tauriInvoke<PhoneRemoteOverview>("phone_remote_update_settings", { patch });
  }
  const nextPort = patch.preferred_port ?? previewPhoneState.preferred_port;
  const nextIp =
    patch.preferred_ip !== undefined
      ? patch.preferred_ip || null
      : previewPhoneState.preferred_ip;
  const hostIp = nextIp || previewPhoneState.all_ips[0] || "127.0.0.1";
  previewPhoneState = {
    ...previewPhoneState,
    preferred_ip: nextIp,
    host_ip: hostIp,
    preferred_port: nextPort,
    port: nextPort,
    voice_enabled: patch.voice_enabled ?? previewPhoneState.voice_enabled,
    pair_uri: `squirrelremote://${hostIp}:${nextPort}?token=${previewPhoneState.token}`,
  };
  return structuredClone(previewPhoneState);
}

export async function regeneratePhoneRemoteToken(): Promise<PhoneRemoteOverview> {
  if (isTauriRuntime()) {
    return tauriInvoke<PhoneRemoteOverview>("phone_remote_regenerate_token");
  }
  const token = Array.from({ length: 16 }, () => Math.floor(Math.random() * 16).toString(16)).join("");
  previewPhoneState = {
    ...previewPhoneState,
    token,
    clients: [],
    pair_uri: `squirrelremote://${previewPhoneState.host_ip}:${previewPhoneState.port}?token=${token}`,
  };
  return structuredClone(previewPhoneState);
}

export async function restartPhoneRemoteServer(): Promise<PhoneRemoteOverview> {
  if (isTauriRuntime()) {
    return tauriInvoke<PhoneRemoteOverview>("phone_remote_restart");
  }
  previewPhoneState = { ...previewPhoneState, running: true, last_error: null };
  return structuredClone(previewPhoneState);
}

export async function disconnectAllPhones(): Promise<PhoneRemoteOverview> {
  if (isTauriRuntime()) {
    return tauriInvoke<PhoneRemoteOverview>("phone_remote_disconnect_all");
  }
  previewPhoneState = { ...previewPhoneState, clients: [] };
  return structuredClone(previewPhoneState);
}

export async function addPhoneRemoteApp(
  name: string,
  path: string
): Promise<PhoneRemoteLaunchableApp> {
  if (isTauriRuntime()) {
    return tauriInvoke<PhoneRemoteLaunchableApp>("phone_remote_add_app", { name, path });
  }
  const cleanName = name.trim() || path.split(/[\\/]/).pop()?.replace(/\.(app|exe|lnk)$/i, "") || "App";
  const id = cleanName.toLowerCase().replace(/[^a-z0-9]+/g, "_") || `app_${Date.now()}`;
  const item = { id, name: cleanName, path };
  previewPhoneState = {
    ...previewPhoneState,
    apps: [...previewPhoneState.apps.filter((a) => a.path !== path), item],
  };
  return item;
}

export async function removePhoneRemoteApp(id: string): Promise<void> {
  if (isTauriRuntime()) {
    await tauriInvoke<void>("phone_remote_remove_app", { id });
    return;
  }
  previewPhoneState = {
    ...previewPhoneState,
    apps: previewPhoneState.apps.filter((a) => a.id !== id),
  };
}

export async function exportPhoneRemoteModesJson(): Promise<string> {
  if (isTauriRuntime()) {
    return tauriInvoke<string>("phone_remote_export_modes_json");
  }
  return JSON.stringify({ v: 1, app: "feishu-remote", custom_modes: [], mode_overlays: {} }, null, 2);
}

export async function importPhoneRemoteModesJson(
  jsonText: string
): Promise<PhoneModesImportResult> {
  if (isTauriRuntime()) {
    return tauriInvoke<PhoneModesImportResult>("phone_remote_import_modes_json", { jsonText });
  }
  const parsed = JSON.parse(jsonText) as { custom_modes?: unknown[] };
  const count = Array.isArray(parsed.custom_modes) ? parsed.custom_modes.length : 0;
  previewPhoneState = { ...previewPhoneState, pending_import: count };
  return { count, delivered: 0 };
}

export async function clearPhoneRemoteModes(): Promise<PhoneRemoteOverview> {
  if (isTauriRuntime()) {
    return tauriInvoke<PhoneRemoteOverview>("phone_remote_clear_modes");
  }
  previewPhoneState = { ...previewPhoneState, phone_modes: null, pending_import: 0 };
  return structuredClone(previewPhoneState);
}

export async function subscribePhoneRemoteStatus(cb: () => void): Promise<() => void> {
  if (!isTauriRuntime()) return () => {};
  try {
    const mod = await import("@tauri-apps/api/event");
    return await mod.listen("remotehub://phone-status", () => cb());
  } catch {
    return () => {};
  }
}
