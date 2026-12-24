/**
 * 10RemoteHub v1.0 Main Desktop Workbench
 *
 * Restores and refines every intentional 0.3.2 UX design decision:
 * - Light workbench (#F2F3F7) with centered remote photograph & non-crossing elbow leader lines
 * - 4 logical pages (⌘/Ctrl+1–4): 我的遥控器 / 按键映射 (with integrated App Layer bar) / 语音设置 / 通用设置
 * - Frozen-header 328px Inspector with 1-click categorized Action Palette + 1-step Undo feedback bar
 * - Strictly uniform horizontal ToggleSwitch + SegmentedControl + SettingRow geometry everywhere
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  type AudioOutputDeviceInfo,
  cancelUpdateDownload,
  checkAudioDeviceReady,
  checkForUpdate,
  confirmExclusiveTakeover,
  downloadUpdate,
  emergencyStopVoice,
  exportBackupWithDialog,
  exportRemoteBackupJson,
  fetchDiagnosticsBundle,
  exportProfileJson,
  fetchRemoteBatteries,
  fetchSourceStatus,
  retryConnection,
  appVersion,
  startWavTest,
  stopWavTest,
  checkVirtualMic,
  exportLogs,
  openLogsDir,
  setVoiceTakeRecording,
  voiceTakeRecording,
  openVoiceTakesDir,
  subscribeNavigate,
  getAutostart,
  getPermissionsStatus,
  getUpdateSettings,
  importBackupJson,
  installDownloadedUpdate,
  installVirtualMic,
  isTauriRuntime,
  listAudioOutputDevices,
  listBtDongles,
  listCommonActions,
  listDetectedDevices,
  listMacShortcuts,
  loadLibrarySnapshot,
  openBackupsFolder,
  openExternalUrl,
  openPermissionSettings,
  pickBackupFileForImport,
  revealFileInFolder,
  installKeyTopUp,
  keyTopUpStatus,
  uninstallKeyTopUp,
  type KeyTopUpStatus,
  installVirtualKeyboard,
  uninstallVirtualKeyboard,
  virtualKeyboardStatus,
  type VirtualKeyboardStatus,
  recoverCorruptConfig,
  releaseWebviewMemory,
  saveLibrary,
  setAutostart,
  setOnboardingCompleted,
  dismissMacRegrantPrompt,
  setReleaseWebviewOnClose,
  setUiLocale,
  setUpdateSettings,
  setVoiceHudEnabled,
  subscribeRuntimeEvents,
  subscribeTakeoverConfirm,
  subscribeUpdateProgress,
  takePendingNavigate,
  testAction,
  triggerExclusiveTakeover,
  getUsbReceiverState,
  getPhoneRemoteStatus,
  setPhoneRemoteEnabled,
  regeneratePhoneRemoteToken,
  subscribePhoneRemoteStatus,
} from "./api";
import appIconSvg from "./assets/app-icon.svg";
import { AddRemoteModal, type LearnedKeyEvent } from "./components/AddRemoteModal";
import type { KeysDroppedEvent } from "./components/DeviceProbe";
import { ChatFocusCard } from "./components/ChatFocusCard";
import { AddLayerModal } from "./components/GridMacroModals";
import { HudOverlay } from "./components/HudOverlay";
import { HoverTipLayer } from "./components/HoverTip";
import { Inspector } from "./components/Inspector";
import { aiRequest, diagnosticText, remoteKindOf } from "./enrollment";
import { MouseMoveEditor } from "./components/MouseMoveEditor";
import { NineKeyEditor } from "./components/NineKeyEditor";
import { PhoneRemoteView } from "./components/PhoneRemoteView";
import { type MouseMoveBindings, initialMouseMoveBindings } from "./mouseMove";
import { type NineKeyBindings, initialBindings, shareBindings } from "./nineKey";
import {
  evaluateOnboardingReadiness,
  evaluateStartupOnboarding,
  OnboardingModal,
  isReceiverNeeded,
  isTakeoverUsbPair,
  type VerifiedKeySignal,
} from "./components/OnboardingModal";
import {
  BatteryBadge,
  ConfirmModal,
  Disclosure,
  NavIcon,
  PromptModal,
  SegmentedControl,
  SettingCard,
  SettingRow,
  StatusPill,
  ToggleSwitch,
  type Tone,
} from "./components/Primitives";
import { RemoteCanvas, resolveProfilePhotoSrc } from "./components/RemoteCanvas";
import { formatChordReadable, ShortcutRecorder } from "./components/ShortcutRecorder";
import { SignalRecordingModal } from "./components/SignalRecordingModal";
import { UpdateModal } from "./components/UpdateModal";
import {
  COMPATIBILITY_COPY,
  NAV_TABS,
  type NavTabId,
  ONBOARDING_COPY,
  PAGE_HEADERS,
  DONGLE_MODE_COPY,
  SETTINGS_COPY,
  STATUS_COPY,
  dongleNeedsSwitch,
  VOICE_ALIGNMENT_COPY,
  VOICE_SOURCE_OPTIONS,
} from "./copy";
import {
  displayTransport,
  initLocaleFromSettings,
  type LanguagePref,
  setLanguagePref,
  tr as tStatic,
  useI18n,
} from "./i18n";
import { localizeBackendMessage, localizeDeviceName, localizeHealthHint } from "./i18n/backend";
import { initThemeFromSettings, type ThemePref, useTheme } from "./theme";
import { releaseDelayMs } from "./learnPacing";
import {
  actionText,
  buttonHasAnyAction,
  cloneAppLayerOverrides,
  isButtonConfigurable,
  isMacPlatform,
  importWarningText,
  importWarnings,
  isWinPlatform,
  keyLabel,
  pruneMouseShadowedOverrides,
  holdVoiceKeyUnsupported,
  toggleLosesVoiceStart,
} from "./presentation";
import type {
  ActionData,
  ButtonData,
  ChannelHealth,
  CommonActionEntry,
  DetectedDevice,
  DiscoveredBtDongle,
  DownloadedUpdateData,
  GestureSlot,
  HudSnapshot,
  PermissionsSnapshot,
  PhoneRemoteOverview,
  RemoteData,
  RemoteLibraryData,
  SourceStatus,
  UsbReceiverState,
  UpdateCheckResult,
  UpdateProgressEvent,
  UpdateSettingsSnapshot,
} from "./types";

function channelView(
  health: ChannelHealth,
  kind: "keys" | "voice",
  micSource?: RemoteData["voice"]["mic_source"]
): { tone: Tone; text: string; detail: string } {
  if (kind === "voice" && micSource === "disabled") {
    return { tone: "neutral", text: STATUS_COPY.voiceDisabled, detail: "" };
  }
  if (kind === "voice" && micSource === "computer") {
    return { tone: "accent", text: STATUS_COPY.voiceComputerMode, detail: "" };
  }
  if (health.state === "ready") {
    return {
      tone: "ok",
      text: kind === "keys" ? STATUS_COPY.keysReady : STATUS_COPY.voiceReady,
      detail: "",
    };
  }
  if (health.state === "degraded") {
    return {
      tone: "warn",
      text: kind === "keys" ? tStatic("按键降级模式", "Keys (Degraded)") : tStatic("语音暂不可用", "Voice Unavailable"),
      detail: localizeHealthHint(health.code, health.hint),
    };
  }
  if (health.state === "unavailable") {
    return {
      tone: kind === "keys" ? "neutral" : "warn",
      text: kind === "keys" ? STATUS_COPY.keysWaiting : STATUS_COPY.voiceUnavailable,
      detail: localizeHealthHint(health.code, health.hint),
    };
  }
  return {
    tone: "neutral",
    text:
      kind === "keys"
        ? STATUS_COPY.keysWaiting
        : micSource === "remote"
          ? STATUS_COPY.voiceUnavailable
          : STATUS_COPY.voiceComputerMode,
    detail: "",
  };
}

function getOverlayPositions(): [string, string][] {
  return [
    ["input", tStatic("输入框旁", "Near Caret")],
    ["top_left", tStatic("左上", "Top Left")],
    ["top_right", tStatic("右上", "Top Right")],
    ["bottom_left", tStatic("左下", "Bottom Left")],
    ["bottom_right", tStatic("右下", "Bottom Right")],
  ];
}

export default function App() {
  const { pref: languagePref, locale, tr, tf } = useI18n();
  const { pref: themePref, theme, setThemePref } = useTheme();
  const [tab, setTab] = useState<NavTabId>("mapping");
  const [status, setStatus] = useState<SourceStatus | null>(null);
  const [redetecting, setRedetecting] = useState(false);
  const [library, setLibrary] = useState<RemoteLibraryData | null>(null);
  const libraryRef = useRef<RemoteLibraryData | null>(null);
  libraryRef.current = library;
  const [configLoadError, setConfigLoadError] = useState<string | null>(null);
  const [permissions, setPermissions] = useState<PermissionsSnapshot | null>(null);
  const [keyTopUp, setKeyTopUp] = useState<KeyTopUpStatus | null>(null);
  const [virtualKeyboard, setVirtualKeyboard] = useState<VirtualKeyboardStatus | null>(null);
  const [virtualKeyboardBusy, setVirtualKeyboardBusy] = useState(false);
  // The receiver's own takeover state; `status` only describes the active remote's source.
  const [receiverState, setReceiverState] = useState<UsbReceiverState | null>(null);
  const [autostart, setAutostartState] = useState(false);
  const [commonActions, setCommonActions] = useState<CommonActionEntry[]>([]);
  const [macShortcuts, setMacShortcuts] = useState<string[]>([]);
  const [btDongles, setBtDongles] = useState<DiscoveredBtDongle[]>([]);
  /** Result of the last dongle switch, shown in its own row (the bottom bar is easy to miss). */
  const [dongleNote, setDongleNote] = useState<{ text: string; isError: boolean } | null>(null);
  const [selectedBtDongleKey, setSelectedBtDongleKey] = useState("");
  const [detectedDevices, setDetectedDevices] = useState<DetectedDevice[]>([]);
  const [selectedTakeoverDevId, setSelectedTakeoverDevId] = useState("");

  const [selectedBtnId, setSelectedBtnId] = useState("");
  const [selectedGesture, setSelectedGesture] = useState<GestureSlot>("single");
  const [editingLayerId, setEditingLayerId] = useState("");
  const [editMode, setEditMode] = useState(false);
  const [pressedIds, setPressedIds] = useState<Set<string>>(() => new Set());

  const [addRemoteOpen, setAddRemoteOpen] = useState(false);
  const [editingRemote, setEditingRemote] = useState<RemoteData | null>(null);
  const [addLayerOpen, setAddLayerOpen] = useState(false);
  const [addLayerCopyFromId, setAddLayerCopyFromId] = useState("");
  const [promptDialog, setPromptDialog] = useState<{
    title: string;
    description?: string;
    initialValue: string;
    placeholder?: string;
    confirmLabel?: string;
    checkboxLabel?: string;
    checkboxDefault?: boolean;
    onConfirm: (val: string, checked: boolean) => void;
  } | null>(null);
  const [confirmDialog, setConfirmDialog] = useState<{
    title: string;
    description: string;
    confirmLabel?: string;
    secondaryLabel?: string;
    danger?: boolean;
    onConfirm: () => void;
    onSecondary?: () => void;
  } | null>(null);
  const guardUnsavedText = (proceed: () => void) => {
    const pending = pendingTextRef.current;
    if (!pending) {
      proceed();
      return;
    }
    setConfirmDialog({
      title: tr("未保存的文本", "Unsaved Text"),
      description: tr("当前文本尚未保存。离开前要保存吗？", "Your text hasn't been saved yet. Save before leaving?"),
      confirmLabel: tr("保存", "Save"),
      secondaryLabel: tr("不保存", "Don't Save"),
      onConfirm: () => {
        setConfirmDialog(null);
        pendingTextRef.current = null;
        pending.save();
        proceed();
      },
      onSecondary: () => {
        setConfirmDialog(null);
        pendingTextRef.current = null;
        proceed();
      },
    });
  };
  const [lastLearnedKey, setLastLearnedKey] = useState<LearnedKeyEvent | null>(null);
  const learnedHeldRef = useRef(new Set<string>());
  const learnedDownAtRef = useRef(new Map<string, number>());
  const [keysDropped, setKeysDropped] = useState<KeysDroppedEvent | null>(null);
  /** Saved remote id → battery percent, for remotes connected right now. */
  const [batteries, setBatteries] = useState<Record<string, number>>({});
  const learnedSeqRef = useRef(0);
  const [hud, setHud] = useState<HudSnapshot>({ kind: "hidden" });
  const [voiceLive, setVoiceLive] = useState(false);
  const [voiceLevel, setVoiceLevel] = useState(0);
  const [onboardingOpen, setOnboardingOpen] = useState(false);
  const [onboardingInitialStep, setOnboardingInitialStep] = useState(0);
  const [onboardingMacPermissionOnly, setOnboardingMacPermissionOnly] = useState(false);
  const [installedVersion, setInstalledVersion] = useState<string | null>(null);
  const [lastPressedKey, setLastPressedKey] = useState<VerifiedKeySignal | null>(null);
  const pressedSeqRef = useRef(0);
  const onboardingEvaluatedRef = useRef(false);
  const [techOpen, setTechOpen] = useState(false);
  const [signalRecordingOpen, setSignalRecordingOpen] = useState(false);
  const [diagPreview, setDiagPreview] = useState("");
  const [exclusiveBusy, setExclusiveBusy] = useState(false);
  const [takeoverConfirmSecs, setTakeoverConfirmSecs] = useState<number | null>(null);
  const [virtualMicBusy, setVirtualMicBusy] = useState(false);
  const [audioOutputDevices, setAudioOutputDevices] = useState<AudioOutputDeviceInfo[]>([]);
  const [selectedRouteStatus, setSelectedRouteStatus] = useState<{ ok: boolean; error?: string } | null>(null);
  const audioReadyReqRef = useRef(0);

  const probeSelectedAudioRoute = useCallback((device?: string | null) => {
    const reqId = ++audioReadyReqRef.current;
    const trimmed = device?.trim() || "";
    if (!trimmed) {
      setSelectedRouteStatus(null);
      return;
    }
    void checkAudioDeviceReady(trimmed).then((res) => {
      if (audioReadyReqRef.current === reqId) {
        setSelectedRouteStatus(res);
      }
    });
  }, []);

  const [updateSettings, setUpdateSettingsState] = useState<UpdateSettingsSnapshot | null>(null);
  const [updateFeedDraft, setUpdateFeedDraft] = useState("");
  const [updateSourceOpen, setUpdateSourceOpen] = useState(false);
  const [updateChecking, setUpdateChecking] = useState(false);
  const [updateCheck, setUpdateCheck] = useState<UpdateCheckResult | null>(null);
  const [updateModalOpen, setUpdateModalOpen] = useState(false);
  const [navRequest, setNavRequest] = useState<{ target: string; seq: number } | null>(null);
  const [phoneOverview, setPhoneOverview] = useState<PhoneRemoteOverview | null>(null);
  // Nine-key key registration (v0.3.1 NineKeyBindingEditor): photo clicks pick keys while open.
  const [nineKeyEdit, setNineKeyEdit] = useState<{ gesture: GestureSlot; initial: NineKeyBindings } | null>(
    null
  );
  const [nineKeyPick, setNineKeyPick] = useState<{ id: string; seq: number } | null>(null);
  // Mouse Move Mode key registration: photo clicks pick control keys while open.
  const [mouseMoveEdit, setMouseMoveEdit] = useState<{
    gesture: GestureSlot;
    openerId: string;
    openerName: string;
    initial: MouseMoveBindings;
  } | null>(null);
  const [mouseMovePick, setMouseMovePick] = useState<{ id: string; seq: number } | null>(null);
  // v0.3.1 `confirm_text_saved`: never drop an unsaved text action silently when leaving a key.
  const pendingTextRef = useRef<{ save: () => void } | null>(null);
  const setPendingText = useCallback((pending: { save: () => void } | null) => {
    pendingTextRef.current = pending;
  }, []);
  const [updateDownloading, setUpdateDownloading] = useState(false);
  const [updateProgress, setUpdateProgress] = useState<UpdateProgressEvent | null>(null);
  const [downloadedUpdate, setDownloadedUpdate] = useState<DownloadedUpdateData | null>(null);
  const [updateError, setUpdateError] = useState("");
  const autoCheckedRef = useRef(false);

  const [feedback, setFeedback] = useState<{
    text: string;
    isError: boolean;
    action?: { label: string; onClick: () => void };
  }>({
    text: "",
    isError: false,
  });
  const [undoSnapshot, setUndoSnapshot] = useState<RemoteLibraryData | null>(null);
  const libraryRevisionRef = useRef<string | null>(null);
  const libraryEpochRef = useRef(0);
  const ackedLibrarySnapshotRef = useRef<{
    library: RemoteLibraryData;
    revision: string | null;
  } | null>(null);
  const photoUploadRef = useRef<HTMLInputElement | null>(null);
  const importProfileRef = useRef<HTMLInputElement | null>(null);

  // The footer status bar sits under every modal; while one is open, float the message above it.
  const [floatFeedback, setFloatFeedback] = useState<{
    text: string;
    isError: boolean;
    id: number;
    action?: { label: string; onClick: () => void };
  } | null>(null);
  const tell = useCallback(
    (
      text: string,
      isError = false,
      action?: { label: string; onClick: () => void }
    ) => {
      setFeedback({ text, isError, action });
      if (text && typeof document !== "undefined" && document.querySelector(".rh-modal-backdrop")) {
        setFloatFeedback({ text, isError, id: Date.now(), action });
      }
    },
    []
  );
  useEffect(() => {
    if (!floatFeedback) return;
    const t = window.setTimeout(() => setFloatFeedback(null), floatFeedback.isError ? 10_000 : 6_000);
    return () => window.clearTimeout(t);
  }, [floatFeedback]);

  const refresh = useCallback(async () => {
    const [
      stRes,
      snapRes,
      permsRes,
      autoRes,
      commonsRes,
      shortcutsRes,
      donglesRes,
      devicesRes,
      updCfgRes,
      audioDevsRes,
    ] = await Promise.allSettled([
      fetchSourceStatus(),
      loadLibrarySnapshot(),
      getPermissionsStatus(),
      getAutostart(),
      listCommonActions(),
      listMacShortcuts(),
      listBtDongles(),
      listDetectedDevices(),
      getUpdateSettings(),
      listAudioOutputDevices(),
    ]);

    if (stRes.status === "fulfilled") setStatus(stRes.value);
    if (permsRes.status === "fulfilled") setPermissions(permsRes.value);
    void keyTopUpStatus().then(setKeyTopUp);
    void virtualKeyboardStatus().then(setVirtualKeyboard);
    void getUsbReceiverState().then(setReceiverState, () => undefined);
    if (autoRes.status === "fulfilled") setAutostartState(autoRes.value);
    if (commonsRes.status === "fulfilled") setCommonActions(commonsRes.value);
    if (shortcutsRes.status === "fulfilled") setMacShortcuts(shortcutsRes.value);
    if (donglesRes.status === "fulfilled") setBtDongles(donglesRes.value);
    if (devicesRes.status === "fulfilled") setDetectedDevices(devicesRes.value);
    if (audioDevsRes.status === "fulfilled") setAudioOutputDevices(audioDevsRes.value);
    if (updCfgRes.status === "fulfilled") {
      setUpdateSettingsState(updCfgRes.value);
      setUpdateFeedDraft(updCfgRes.value.feed_url);
    }

    if (snapRes.status === "rejected") {
      const errMsg = localizeBackendMessage(String(snapRes.reason));
      libraryEpochRef.current += 1;
      libraryRevisionRef.current = null;
      ackedLibrarySnapshotRef.current = null;
      setConfigLoadError(errMsg);
      setLibrary({ version: 2, active: "", remotes: [], settings: {} });
      setTab("remotes");
      tell(errMsg, true);
      return;
    }

    const { library: lib, revision } = snapRes.value;
    libraryEpochRef.current += 1;
    libraryRevisionRef.current = revision;
    ackedLibrarySnapshotRef.current = { library: lib, revision };
    setConfigLoadError(null);
    setLibrary(lib);
    const resolvedLocale = initLocaleFromSettings(lib.settings);
    void setUiLocale(resolvedLocale);
    initThemeFromSettings(lib.settings);

    void getPhoneRemoteStatus().then(setPhoneOverview, () => undefined);
    if (lib.remotes.length === 0) {
      setTab((cur) => (cur === "phone" ? "phone" : "remotes"));
    }
    const activeRemote = lib.remotes.find((r) => r.id === lib.active) ?? lib.remotes[0];
    probeSelectedAudioRoute(activeRemote?.voice.output_device);
    const activeProfile =
      activeRemote?.profiles.find((p) => p.id === activeRemote.active_profile_id) ??
      activeRemote?.profiles[0];
    if (activeProfile?.buttons.length) {
      setSelectedBtnId((cur) => {
        if (cur && activeProfile.buttons.some((b) => b.id === cur)) return cur;
        const firstConfigurable = activeProfile.buttons.find((b) => isButtonConfigurable(b));
        return firstConfigurable?.id ?? activeProfile.buttons[0].id;
      });
    }
  }, [tell, probeSelectedAudioRoute]);

  useEffect(() => {
    void refresh();
    // Readings that arrived before this window subscribed.
    void fetchRemoteBatteries().then(setBatteries, () => undefined);
    let unlisten: (() => void) | undefined;
    let unlistenUpdate: (() => void) | undefined;
    let unlistenConfirm: (() => void) | undefined;
    let unlistenNavigate: (() => void) | undefined;
    let unlistenPhone: (() => void) | undefined;
    void subscribePhoneRemoteStatus(() => {
      void getPhoneRemoteStatus().then(setPhoneOverview, () => undefined);
    }).then((fn) => {
      unlistenPhone = fn;
    });
    void subscribeNavigate((target) => {
      setNavRequest((prev) => ({ target, seq: (prev?.seq ?? 0) + 1 }));
    }).then((fn) => {
      unlistenNavigate = fn;
      void takePendingNavigate().then((pending) => {
        if (pending) {
          setNavRequest((prev) => ({ target: pending, seq: (prev?.seq ?? 0) + 1 }));
        }
      });
    });
    void subscribeRuntimeEvents((note) => {
      if (note.type === "toast") {
        tell(localizeBackendMessage(note.message), note.is_error);
      } else if (note.type === "hud_changed") {
        setHud(note as unknown as HudSnapshot);
      } else if (note.type === "status_changed") {
        void fetchSourceStatus().then(setStatus);
      } else if (note.type === "learned_key") {
        // The dialog keeps one event at a time: a release of a key never pressed must not push a
        // real press out before it is read.
        const down = note.down !== false;
        const now = Date.now();
        if (down) {
          learnedHeldRef.current.add(note.trigger);
          learnedDownAtRef.current.set(note.trigger, now);
        } else if (!learnedHeldRef.current.delete(note.trigger)) return;
        const publish = () => {
          learnedSeqRef.current += 1;
          setLastLearnedKey({
            trigger: note.trigger,
            down,
            rawPacket: note.raw_packet ?? null,
            seq: learnedSeqRef.current,
          });
        };
        // A release right behind its press (keys from the 补键组件) waits until the press was
        // shown; a newer key meanwhile makes this release unnecessary.
        const wait = down ? 0 : releaseDelayMs(learnedDownAtRef.current.get(note.trigger), now);
        if (wait <= 0) {
          publish();
        } else {
          const seqAtRelease = learnedSeqRef.current;
          window.setTimeout(() => {
            if (learnedSeqRef.current === seqAtRelease) publish();
          }, wait);
        }
      } else if (note.type === "battery") {
        const { remote_id, percent } = note;
        setBatteries((prev) => {
          const next = { ...prev };
          if (percent == null) delete next[remote_id];
          else next[remote_id] = percent;
          return next;
        });
      } else if (note.type === "keys_dropped") {
        setKeysDropped({ vendor: note.vendor, product: note.product, at: Date.now() });
      } else if (note.type === "key_pressed") {
        setPressedIds((prev) => {
          const next = new Set(prev);
          if (note.down) next.add(note.button_id);
          else next.delete(note.button_id);
          return next;
        });
        if (note.down) {
          pressedSeqRef.current += 1;
          setLastPressedKey({ name: note.button_name, seq: pressedSeqRef.current });
          const layerSuffix = note.layer_name
            ? tf("（{layer} 层）", " ({layer} layer)", { layer: note.layer_name })
            : "";
          const stateSuffix = note.configured ? "" : tr("，未配置动作", " (unassigned)");
          tell(
            tf("已收到「{btn}」按键{layer}{state}", 'Pressed "{btn}"{layer}{state}', {
              btn: note.button_name,
              layer: layerSuffix,
              state: stateSuffix,
            })
          );
        }
      } else if (note.type === "library_changed") {
        void loadLibrarySnapshot()
          .then(({ library: lib, revision }) => {
            libraryEpochRef.current += 1;
            libraryRevisionRef.current = revision;
            ackedLibrarySnapshotRef.current = { library: lib, revision };
            setConfigLoadError(null);
            setLibrary(lib);
            const resolvedLocale = initLocaleFromSettings(lib.settings);
            void setUiLocale(resolvedLocale);
            initThemeFromSettings(lib.settings);
          })
          .catch(() => {
            // Keep existing state if background reload failed.
          });
      } else if (note.type === "voice_active") {
        setVoiceLive(note.active);
        if (!note.active) setVoiceLevel(0);
      } else if (note.type === "voice_level") {
        setVoiceLevel(note.level);
      }
    }).then((fn) => {
      unlisten = fn;
    });
    void subscribeUpdateProgress((ev) => {
      setUpdateProgress(ev);
    }).then((fn) => {
      unlistenUpdate = fn;
    });
    void subscribeTakeoverConfirm((ev) => {
      // Show 2 s less than the helper actually waits, so a click at "1 秒" still lands in time.
      setTakeoverConfirmSecs(ev.active ? Math.max(1, (ev.seconds || 30) - 2) : null);
    }).then((fn) => {
      unlistenConfirm = fn;
    });
    return () => {
      if (unlisten) unlisten();
      if (unlistenUpdate) unlistenUpdate();
      if (unlistenConfirm) unlistenConfirm();
      if (unlistenNavigate) unlistenNavigate();
      if (unlistenPhone) unlistenPhone();
    };
  }, [refresh, tell]);

  // 1s visual countdown while Windows interactive WinUSB takeover awaits safety confirmation
  useEffect(() => {
    if (takeoverConfirmSecs === null || takeoverConfirmSecs <= 0) return;
    const timer = window.setTimeout(() => {
      setTakeoverConfirmSecs((s) => (s !== null && s > 0 ? s - 1 : s));
    }, 1000);
    return () => window.clearTimeout(timer);
  }, [takeoverConfirmSecs]);

  // Silent delayed update check on startup when auto_check is enabled
  useEffect(() => {
    if (!isTauriRuntime() || !updateSettings?.auto_check || autoCheckedRef.current) return;
    autoCheckedRef.current = true;
    const timer = window.setTimeout(() => {
      void checkForUpdate()
        .then((res) => {
          setUpdateCheck(res);
        })
        .catch(() => {
          // Silent startup check never disturbs the user on offline machines.
        });
    }, 4000);
    return () => window.clearTimeout(timer);
  }, [updateSettings?.auto_check]);

  const platform = permissions?.platform ?? "darwin";
  const isMac = isMacPlatform(platform);
  const isWin = isWinPlatform(platform);

  // A dongle plugged in after launch, and the 补键组件's current state, show up when Settings
  // is opened.
  useEffect(() => {
    if (tab !== "settings" && tab !== "voice") return;
    if (tab === "settings") {
      void listBtDongles()
        .then(setBtDongles)
        .catch(() => undefined);
      void keyTopUpStatus()
        .then(setKeyTopUp)
        .catch(() => undefined);
    }
    void virtualKeyboardStatus()
      .then(setVirtualKeyboard)
      .catch(() => undefined);
  }, [tab]);

  // Live 2s permission polling while viewing Settings on macOS so newly granted permissions turn green immediately.
  useEffect(() => {
    if (
      tab !== "settings" ||
      !isMac ||
      !permissions ||
      (permissions.accessibility_granted && permissions.input_monitoring_granted)
    ) {
      return;
    }
    const timer = window.setInterval(() => {
      void getPermissionsStatus().then(setPermissions);
    }, 2000);
    return () => window.clearInterval(timer);
  }, [tab, isMac, permissions]);

  useEffect(() => {
    void appVersion()
      .then((v) => setInstalledVersion(v || ""))
      .catch(() => setInstalledVersion(""));
  }, []);

  // Auto-open guided onboarding on first launch, or a focused macOS permission re-grant dialog
  // when an already-onboarded Mac user loses Accessibility / Input Monitoring.
  useEffect(() => {
    if (
      !library ||
      !permissions ||
      (isWin && !status) ||
      installedVersion === null ||
      configLoadError ||
      onboardingEvaluatedRef.current
    ) {
      return;
    }
    onboardingEvaluatedRef.current = true;
    const activeRem =
      library.remotes.find((r) => r.id === library.active) ?? library.remotes[0] ?? null;
    const dismissedVer = library.settings?.mac_regrant_dismissed_version;
    const macRegrantDismissed = Boolean(
      installedVersion && typeof dismissedVer === "string" && dismissedVer === installedVersion
    );
    const decision = evaluateStartupOnboarding({
      isMac,
      isWin,
      onboardingCompleted: library.settings?.onboarding_completed === true,
      macRegrantDismissed,
      permissions,
      status,
      receiver: receiverState,
      remotes: library.remotes,
      activeRemote: activeRem,
    });
    if (decision.open) {
      setOnboardingInitialStep(decision.initialStep);
      setOnboardingMacPermissionOnly(decision.macPermissionOnly);
      setOnboardingOpen(true);
    } else if (decision.markCompleted) {
      void setOnboardingCompleted(true);
    }
  }, [library, permissions, status, receiverState, installedVersion, configLoadError, isMac, isWin]);

  const visibleNavTabs = useMemo(
    () => NAV_TABS.filter((t) => t.id !== "phone" || Boolean(phoneOverview?.enabled) || tab === "phone"),
    [phoneOverview?.enabled, tab, locale]
  );

  // Keyboard shortcuts ⌘1-5 / Ctrl+1-5 (0.3.2 window.py parity)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const mod = isMac ? e.metaKey : e.ctrlKey;
      if (!mod || e.shiftKey || e.altKey) return;
      const idx = ["1", "2", "3", "4", "5"].indexOf(e.key);
      if (idx >= 0) {
        const target = visibleNavTabs[idx];
        if (target) {
          e.preventDefault();
          if (library && library.remotes.length === 0 && (target.id === "mapping" || target.id === "voice")) {
            setTab("remotes");
          } else {
            setTab(target.id);
          }
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [isMac, library, visibleNavTabs]);

  const commonMap = useMemo(
    () => new Map(commonActions.map((c) => [c.target, c.name])),
    [commonActions]
  );

  // Receiver takeover comes from the receiver's own driver state when known (Windows); the
  // active source's `exclusive_keys` only applies while the receiver is the active remote.
  const receiverTakenOver = receiverState
    ? receiverState.taken_over
    : Boolean(status?.exclusive_keys);
  const activeRemote = useMemo(
    () => library?.remotes.find((r) => r.id === library.active) ?? library?.remotes[0] ?? null,
    [library]
  );

  const activeProfile = useMemo(() => {
    if (!activeRemote) return null;
    return (
      activeRemote.profiles.find((p) => p.id === activeRemote.active_profile_id) ??
      activeRemote.profiles[0] ??
      null
    );
  }, [activeRemote]);

  const editingLayer = useMemo(() => {
    if (!activeProfile || !editingLayerId) return null;
    return activeProfile.app_layers.find((l) => l.id === editingLayerId) ?? null;
  }, [activeProfile, editingLayerId]);

  const selectedBtn: ButtonData | null = useMemo(() => {
    if (!activeProfile) return null;
    return (
      activeProfile.buttons.find((b) => b.id === selectedBtnId) ??
      activeProfile.buttons.find((b) => isButtonConfigurable(b)) ??
      activeProfile.buttons[0] ??
      null
    );
  }, [activeProfile, selectedBtnId]);

  // Reset invalid editingLayerId and active key-registration panels when switching profiles/remotes
  useEffect(() => {
    if (editingLayerId && activeProfile && !activeProfile.app_layers.some((l) => l.id === editingLayerId)) {
      setEditingLayerId("");
    }
    setEditMode(false);
    setNineKeyEdit(null);
    setNineKeyPick(null);
    setMouseMoveEdit(null);
    setMouseMovePick(null);
  }, [activeRemote?.id, activeProfile?.id, editingLayerId, activeProfile]);

  const persistLibrary = async (
    next: RemoteLibraryData,
    message?: string,
    recordUndo = false
  ): Promise<boolean> => {
    const prev = library;
    const myEpoch = ++libraryEpochRef.current;
    const baseRevision = libraryRevisionRef.current;
    if (recordUndo && prev) {
      setUndoSnapshot(structuredClone(prev));
    }
    setLibrary(next);
    try {
      const nextRev = await saveLibrary(next, baseRevision);
      // Only update local revision & acked snapshot if no newer reload/save superseded us (R9-01).
      if (libraryEpochRef.current === myEpoch) {
        const committedRev = nextRev ?? baseRevision;
        libraryRevisionRef.current = committedRev;
        ackedLibrarySnapshotRef.current = { library: next, revision: committedRev };
      }
      if (message) tell(message);
      return true;
    } catch (err) {
      // Discard rollback from superseded saves so old content is NEVER paired with a newer
      // external revision received while this save was in flight (R9-01)!
      if (libraryEpochRef.current === myEpoch) {
        const acked = ackedLibrarySnapshotRef.current;
        if (acked) {
          setLibrary(acked.library);
          libraryRevisionRef.current = acked.revision;
        } else if (prev) {
          setLibrary(prev);
          libraryRevisionRef.current = baseRevision;
        }
      }
      tell(
        tf("保存失败：{err}", "Save failed: {err}", {
          err: localizeBackendMessage(String(err)),
        }),
        true
      );
      return false;
    }
  };

  const handleLanguageChange = async (nextPref: LanguagePref) => {
    const resolved = setLanguagePref(nextPref);
    void setUiLocale(resolved);
    const msg =
      resolved === "en"
        ? nextPref === "auto"
          ? "Language set to Follow System (English)"
          : "Language switched to English"
        : nextPref === "auto"
          ? "界面语言已设为跟随系统（简体中文）"
          : "界面语言已切换为简体中文";
    if (!library || configLoadError) {
      tell(msg);
      return;
    }
    await persistLibrary(
      {
        ...library,
        settings: { ...(library.settings ?? {}), language: nextPref },
      },
      msg
    );
  };

  const handleThemeChange = async (nextPref: ThemePref) => {
    setThemePref(nextPref);
    const msg =
      nextPref === "auto"
        ? tr("外观已设为跟随系统", "Appearance set to Follow System")
        : nextPref === "dark"
          ? tr("已切换为深色外观", "Switched to Dark appearance")
          : tr("已切换为浅色外观", "Switched to Light appearance");
    if (!library || configLoadError) {
      tell(msg);
      return;
    }
    await persistLibrary(
      {
        ...library,
        settings: { ...(library.settings ?? {}), theme: nextPref },
      },
      msg
    );
  };

  const handleUndo = async () => {
    if (!undoSnapshot) return;
    const snap = undoSnapshot;
    setUndoSnapshot(null);
    await persistLibrary(snap, tr("已撤销上一步更改", "Undid last change"), false);
  };

  const updateActiveProfile = async (
    updater: (p: NonNullable<typeof activeProfile>) => NonNullable<typeof activeProfile>,
    message?: string,
    recordUndo = false
  ) => {
    if (!library || !activeRemote || !activeProfile) return;
    // A mouse key owns the whole press: app-layer double/long overrides under it never fire, so
    // drop them instead of keeping slots that silently do nothing.
    let pruned = 0;
    const next: RemoteLibraryData = {
      ...library,
      remotes: library.remotes.map((r) =>
        r.id !== activeRemote.id
          ? r
          : {
              ...r,
              profiles: r.profiles.map((p) => {
                if (p.id !== activeProfile.id) return p;
                const cleaned = pruneMouseShadowedOverrides(updater(p));
                pruned = cleaned.pruned;
                return cleaned.profile;
              }),
            }
      ),
    };
    const note =
      pruned > 0
        ? tf(
            "；鼠标键不支持双击和长按，已移除应用层里 {n} 个不会触发的双击/长按",
            "; mouse keys do not support Double/Long Press, so {n} unreachable app-layer override(s) were removed",
            { n: pruned }
          )
        : "";
    await persistLibrary(next, message && `${message}${note}`, recordUndo);
  };

  const handleAssignAction = async (gesture: GestureSlot, action: ActionData) => {
    if (!selectedBtn) return;
    const summary = actionText(action, commonMap, platform);
    if (editingLayer) {
      await updateActiveProfile(
        (p) => ({
          ...p,
          app_layers: p.app_layers.map((l) => {
            if (l.id !== editingLayer.id) return l;
            const prevBtn = l.overrides[selectedBtn.id] ?? {};
            const nextBtn: Partial<Record<GestureSlot, ActionData>> =
              gesture === "single" && action.kind === "mouse"
                ? { single: action, double: { kind: "none" }, long: { kind: "none" } }
                : { ...prevBtn, [gesture]: action };
            return { ...l, overrides: { ...l.overrides, [selectedBtn.id]: nextBtn } };
          }),
        }),
        tf(
          "「{layer}」层「{btn}」→ {act}，已保存",
          'Saved "{btn}" → {act} in layer "{layer}"',
          { layer: editingLayer.name, btn: selectedBtn.name, act: summary }
        ),
        true
      );
      return;
    }

    const field =
      gesture === "single" ? "action" : gesture === "double" ? "double_action" : "long_action";
    await updateActiveProfile(
      (p) => ({
        ...p,
        buttons: p.buttons.map((b) =>
          b.id !== selectedBtn.id
            ? b
            : {
                ...b,
                [field]: action,
                ...(gesture === "single" && action.kind === "mouse"
                  ? { double_action: { kind: "none" }, long_action: { kind: "none" } }
                  : {}),
              }
        ),
      }),
      tf("「{btn}」→ {act}，已保存", 'Saved "{btn}" → {act}', {
        btn: selectedBtn.name,
        act: summary,
      }),
      true
    );
  };

  /** Save nine-key bindings: set the action and share the bindings with every nine_key action of
   *  this remote (all profiles and layers) in one commit. Keys' own roles are left untouched. */
  const handleSaveNineKey = async (gesture: GestureSlot, bindings: NineKeyBindings) => {
    if (!library || !activeRemote || !activeProfile || !selectedBtn) return;
    const action: ActionData = { kind: "nine_key", spec: { bindings } };
    const field =
      gesture === "single" ? "action" : gesture === "double" ? "double_action" : "long_action";
    const btnId = selectedBtn.id;
    const next: RemoteLibraryData = {
      ...library,
      remotes: library.remotes.map((r) => {
        if (r.id !== activeRemote.id) return r;
        return {
          ...r,
          profiles: r.profiles.map((p) => {
            const shareLayer = (l: (typeof p.app_layers)[number]) => ({
              ...l,
              overrides: Object.fromEntries(
                Object.entries(l.overrides).map(([id, ov]) => [
                  id,
                  Object.fromEntries(
                    Object.entries(ov ?? {}).map(([g, a]) => [
                      g,
                      a && a.kind === "nine_key" ? { ...a, spec: { ...(a.spec ?? {}), bindings } } : a,
                    ])
                  ),
                ])
              ),
            });
            const synced = {
              ...p,
              buttons: shareBindings(p.buttons, bindings),
              app_layers: p.app_layers.map(shareLayer),
            };
            if (p.id !== activeProfile.id) return synced;
            if (editingLayer) {
              return {
                ...synced,
                app_layers: synced.app_layers.map((l) =>
                  l.id !== editingLayer.id
                    ? l
                    : {
                        ...l,
                        overrides: {
                          ...l.overrides,
                          [btnId]: { ...(l.overrides[btnId] ?? {}), [gesture]: action },
                        },
                      }
                ),
              };
            }
            return {
              ...synced,
              buttons: synced.buttons.map((b) => (b.id === btnId ? { ...b, [field]: action } : b)),
            };
          }),
        };
      }),
    };
    await persistLibrary(
      next,
      tf(
        "「{btn}」→ 九键输入，键位已保存（全方案共用）",
        'Saved T9 Keypad bindings on "{btn}" (shared across all profiles)',
        { btn: selectedBtn.name }
      ),
      true
    );
  };

  /** Save Mouse Move Mode bindings directly onto the chosen button & gesture. */
  const handleSaveMouseMove = async (
    gesture: GestureSlot,
    openerId: string,
    bindings: MouseMoveBindings
  ) => {
    if (!library || !activeRemote || !activeProfile) return;
    const opener = activeProfile.buttons.find((b) => b.id === openerId);
    if (!opener) return;
    const action: ActionData = { kind: "mouse_move", spec: { bindings } };
    const field =
      gesture === "single" ? "action" : gesture === "double" ? "double_action" : "long_action";
    const gestureText =
      gesture === "single"
        ? tr("单击", "Single")
        : gesture === "double"
          ? tr("双击", "Double")
          : tr("长按", "Long Press");
    await updateActiveProfile(
      (p) => {
        if (editingLayer) {
          return {
            ...p,
            app_layers: p.app_layers.map((l) =>
              l.id !== editingLayer.id
                ? l
                : {
                    ...l,
                    overrides: {
                      ...l.overrides,
                      [openerId]: { ...(l.overrides[openerId] ?? {}), [gesture]: action },
                    },
                  }
            ),
          };
        }
        return {
          ...p,
          buttons: p.buttons.map((b) => (b.id === openerId ? { ...b, [field]: action } : b)),
        };
      },
      tf(
        "「{btn}」{gesture} → 鼠标移动模式，控制键已保存",
        'Saved Mouse Move Mode keys on "{btn}" ({gesture})',
        { btn: opener.name, gesture: gestureText }
      )
    );
  };

  const handleClearAction = async (gesture: GestureSlot) => {
    if (!selectedBtn) return;
    if (editingLayer) {
      await updateActiveProfile(
        (p) => ({
          ...p,
          app_layers: p.app_layers.map((l) => {
            if (l.id !== editingLayer.id) return l;
            const prevBtn = { ...(l.overrides[selectedBtn.id] ?? {}) };
            delete prevBtn[gesture];
            const nextOverrides = { ...l.overrides };
            if (Object.keys(prevBtn).length === 0) {
              delete nextOverrides[selectedBtn.id];
            } else {
              nextOverrides[selectedBtn.id] = prevBtn;
            }
            return { ...l, overrides: nextOverrides };
          }),
        }),
        tf(
          "已恢复「{btn}」继承全局默认",
          'Restored "{btn}" to inherit Global Default',
          { btn: selectedBtn.name }
        ),
        true
      );
      return;
    }
    await handleAssignAction(gesture, { kind: "none" });
  };

  const handleMuteInLayer = async (gesture: GestureSlot) => {
    if (!selectedBtn || !editingLayer) return;
    await handleAssignAction(gesture, { kind: "none" });
  };

  const handleUpdateVoice = async (patch: Partial<RemoteData["voice"]>) => {
    if (!library || !activeRemote) return;
    const mergedVoice = { ...activeRemote.voice, ...patch };
    // Never leave hidden stale "manual" trigger_mode when switching to Computer Mic!
    if (mergedVoice.mic_source === "computer" && mergedVoice.trigger_mode === "manual") {
      mergedVoice.trigger_mode = "hold";
    }
    const next: RemoteLibraryData = {
      ...library,
      remotes: library.remotes.map((r) =>
        r.id === activeRemote.id ? { ...r, voice: mergedVoice } : r
      ),
    };
    await persistLibrary(next, tr("语音设置已保存", "Voice settings saved"));
  };

  const handleReplacePhoto = (file: File) => {
    const reader = new FileReader();
    reader.onload = () => {
      const result = typeof reader.result === "string" ? reader.result : "";
      const base64 = result.includes(",") ? result.split(",")[1] : result;
      if (base64) {
        void updateActiveProfile(
          (p) => ({ ...p, image: base64 }),
          tr("已更新遥控器照片", "Remote photo updated")
        );
      }
    };
    reader.readAsDataURL(file);
  };

  const handleCreateProfile = () => {
    if (!library || !activeRemote || !activeProfile) return;
    const suggested = tf("方案 {n}", "Profile {n}", { n: activeRemote.profiles.length + 1 });
    setPromptDialog({
      title: tr("新建配置方案", "New Profile"),
      description: tr(
        "新方案沿用当前遥控器照片与按键位置。",
        "The new profile keeps the current remote photo and button layout."
      ),
      initialValue: suggested,
      placeholder: tr("输入方案名称", "Enter profile name"),
      confirmLabel: tr("新建方案", "Create Profile"),
      checkboxLabel: tr("复制当前方案的按键映射与应用层", "Copy current key mappings and app layers"),
      checkboxDefault: false,
      onConfirm: (name, copyCurrent) => {
        setPromptDialog(null);
        const newId = `prof-${Date.now()}`;
        const clonedButtons = copyCurrent
          ? structuredClone(activeProfile.buttons)
          : activeProfile.buttons.map((b) => ({
              ...b,
              action: { kind: "none" },
              double_action: { kind: "none" },
              long_action: { kind: "none" },
            }));
        const clonedLayers = copyCurrent ? structuredClone(activeProfile.app_layers) : [];
        const next: RemoteLibraryData = {
          ...library,
          remotes: library.remotes.map((r) =>
            r.id !== activeRemote.id
              ? r
              : {
                  ...r,
                  active_profile_id: newId,
                  profiles: [
                    ...r.profiles,
                    {
                      ...activeProfile,
                      id: newId,
                      name,
                      buttons: clonedButtons,
                      app_layers: clonedLayers,
                    },
                  ],
                }
          ),
        };
        void persistLibrary(
          next,
          tf("已新建配置方案「{name}」", 'Created profile "{name}"', { name })
        );
      },
    });
  };

  const handleRenameProfile = () => {
    if (!activeProfile) return;
    setPromptDialog({
      title: tr("重命名配置方案", "Rename Profile"),
      initialValue: activeProfile.name,
      placeholder: tr("输入新的方案名称", "Enter new profile name"),
      confirmLabel: tr("保存名称", "Save Name"),
      onConfirm: (name) => {
        setPromptDialog(null);
        if (name !== activeProfile.name) {
          void updateActiveProfile((p) => ({ ...p, name }), tr("已重命名配置方案", "Profile renamed"));
        }
      },
    });
  };

  const handleDeleteProfile = () => {
    if (!library || !activeRemote || !activeProfile || activeRemote.profiles.length <= 1) return;
    setConfirmDialog({
      title: tr("删除配置方案", "Delete Profile"),
      description: tf(
        "确定删除配置方案「{name}」吗？此操作无法撤销。",
        'Delete profile "{name}"? This cannot be undone.',
        { name: activeProfile.name }
      ),
      confirmLabel: tr("删除方案", "Delete Profile"),
      danger: true,
      onConfirm: () => {
        setConfirmDialog(null);
        const remaining = activeRemote.profiles.filter((p) => p.id !== activeProfile.id);
        const next: RemoteLibraryData = {
          ...library,
          remotes: library.remotes.map((r) =>
            r.id !== activeRemote.id
              ? r
              : { ...r, active_profile_id: remaining[0].id, profiles: remaining }
          ),
        };
        void persistLibrary(
          next,
          tf("已删除配置方案「{name}」", 'Deleted profile "{name}"', { name: activeProfile.name })
        );
      },
    });
  };

  const formatBackupDate = () => {
    const d = new Date();
    const pad = (n: number) => String(n).padStart(2, "0");
    return `${d.getFullYear()}${pad(d.getMonth() + 1)}${pad(d.getDate())}`;
  };

  const handleExportBackup = async (targetRemote?: RemoteData | "all") => {
    try {
      const isAll = targetRemote === "all";
      const remote = isAll ? null : (targetRemote ?? activeRemote);
      if (!isAll && !remote) return;
      const dateTag = formatBackupDate();
      const safeName = isAll
        ? tr(`10RemoteHub-全部配置备份-${dateTag}`, `10RemoteHub-full-backup-${dateTag}`)
        : tr(
            `${remote!.name.replace(/[\\/:*?"<>|]/g, "-")}-完整备份-${dateTag}`,
            `${remote!.name.replace(/[\\/:*?"<>|]/g, "-")}-backup-${dateTag}`
          );
      const defaultFilename = `${safeName}.json`;

      if (isTauriRuntime()) {
        const saved = await exportBackupWithDialog({
          kind: isAll ? "library" : "remote",
          remoteId: isAll ? undefined : remote!.id,
          defaultFilename,
          dialogTitle: isAll
            ? tr("导出全部配置备份", "Save Full Backup")
            : tf("导出「{name}」完整备份", 'Save Backup for "{name}"', { name: remote!.name }),
        });
        if (!saved) return;
        tell(
          isAll
            ? tf("已保存全部配置备份至：{path}", "Saved full backup to: {path}", {
                path: saved.path,
              })
            : tf("已保存「{name}」备份至：{path}", 'Saved "{name}" backup to: {path}', {
                name: remote!.name,
                path: saved.path,
              }),
          false,
          {
            label: tr("打开所在文件夹", "Show in Folder"),
            onClick: () => {
              void revealFileInFolder(saved.path).catch((err) =>
                tell(localizeBackendMessage(String(err)), true)
              );
            },
          }
        );
        return;
      }

      const json = await exportRemoteBackupJson(isAll ? undefined : remote!.id);
      const blob = new Blob([json], { type: "application/json" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = defaultFilename;
      a.click();
      URL.revokeObjectURL(url);
      tell(
        isAll
          ? tr(
              "已导出全部遥控器完整备份（含照片、配置与按键初始报文）",
              "Exported full backup of all remotes (photos, mappings, and raw packets)"
            )
          : tf(
              "已导出「{name}」完整备份（含照片、配置与按键初始报文）",
              'Exported full backup of "{name}" (photo, mappings, and raw packets)',
              { name: remote!.name }
            )
      );
    } catch (err) {
      tell(
        tf("导出失败：{err}", "Export failed: {err}", {
          err: localizeBackendMessage(String(err)),
        }),
        true
      );
    }
  };

  const handleExportProfile = async () => {
    if (!activeProfile) return;
    try {
      const defaultFilename = tr(
        `${activeProfile.name.replace(/[\\/:*?"<>|]/g, "-")}-按键配置.json`,
        `${activeProfile.name.replace(/[\\/:*?"<>|]/g, "-")}-profile.json`
      );
      if (isTauriRuntime()) {
        const saved = await exportBackupWithDialog({
          kind: "profile",
          profileId: activeProfile.id,
          defaultFilename,
          dialogTitle: tf("导出配置方案「{name}」", 'Save Profile "{name}"', {
            name: activeProfile.name,
          }),
        });
        if (!saved) return;
        tell(
          tf("已保存配置方案「{name}」至：{path}", 'Saved profile "{name}" to: {path}', {
            name: activeProfile.name,
            path: saved.path,
          }),
          false,
          {
            label: tr("打开所在文件夹", "Show in Folder"),
            onClick: () => {
              void revealFileInFolder(saved.path).catch((err) =>
                tell(localizeBackendMessage(String(err)), true)
              );
            },
          }
        );
        return;
      }

      const json = await exportProfileJson(activeProfile.id);
      const blob = new Blob([json], { type: "application/json" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = defaultFilename;
      a.click();
      URL.revokeObjectURL(url);
      tell(
        tf("已导出配置方案「{name}」", 'Exported profile "{name}"', { name: activeProfile.name })
      );
    } catch (err) {
      tell(
        tf("导出失败：{err}", "Export failed: {err}", {
          err: localizeBackendMessage(String(err)),
        }),
        true
      );
    }
  };

  const executeBackupImport = (rawJson: string, replace: boolean) => {
    void importBackupJson(rawJson, replace)
      .then(({ library: updated, summary, revision }) => {
        libraryEpochRef.current += 1;
        const nextRev = revision ?? libraryRevisionRef.current;
        libraryRevisionRef.current = nextRev;
        ackedLibrarySnapshotRef.current = { library: updated, revision: nextRev };
        setLibrary(updated);
        const resolvedLocale = initLocaleFromSettings(updated.settings);
        void setUiLocale(resolvedLocale);
        initThemeFromSettings(updated.settings);
        if (updated.remotes.length > 0 && tab === "remotes") {
          setTab("mapping");
        }
        const parts: string[] = [];
        if (summary.imported_remotes > 0)
          parts.push(tf("{n} 只遥控器", "{n} remote(s)", { n: summary.imported_remotes }));
        if (summary.imported_profiles > 0)
          parts.push(tf("{n} 套方案", "{n} profile(s)", { n: summary.imported_profiles }));
        if (summary.photos_present > 0)
          parts.push(tf("{n} 张照片", "{n} photo(s)", { n: summary.photos_present }));
        if (summary.raw_packets_present > 0)
          parts.push(tf("{n} 条按键初始报文", "{n} raw key packet(s)", { n: summary.raw_packets_present }));
        const detail =
          parts.length > 0
            ? tr(`（含 ${parts.join("、")}）`, ` (${parts.join(", ")})`)
            : "";
        const warn = importWarningText(importWarnings(updated, platform));
        tell(
          tr(
            `已导入配置备份${detail}${warn ? `。${warn}` : ""}`,
            `Imported backup${detail}${warn ? `. ${warn}` : ""}`
          )
        );
      })
      .catch((err) =>
        tell(
          tf("导入失败：{err}", "Import failed: {err}", {
            err: localizeBackendMessage(String(err)),
          }),
          true
        )
      );
  };

  const processImportedBackupText = (
    text: string,
    sourceFileName?: string,
    latestLibrary?: RemoteLibraryData | null
  ) => {
    const currentLib = latestLibrary !== undefined ? latestLibrary : libraryRef.current;
    if (!currentLib || currentLib.remotes.length === 0) {
      // Restore a full-library backup into a fresh/empty library with replace=true so saved
      // settings, chat_focus, and 0-remote library backups survive intact (R8-05)!
      let isLibraryBackup = false;
      try {
        const parsed = JSON.parse(text) as { format?: string; scope?: string; remotes?: unknown };
        isLibraryBackup =
          parsed?.scope === "library" ||
          (parsed?.format !== "10remotehub.backup.v1" && Array.isArray(parsed?.remotes));
      } catch {
        // Let backend parser report the exact validation error.
      }
      executeBackupImport(text, isLibraryBackup);
      return;
    }
    const filePrefix = sourceFileName
      ? tf("已选择「{name}」。", 'Selected "{name}". ', { name: sourceFileName })
      : "";
    setConfirmDialog({
      title: tr("导入配置备份", "Import Backup"),
      description:
        filePrefix +
        tr(
          "支持完整备份、旧版配置文件或单方案文件（自动恢复照片、按键动作与初始报文）。选择覆盖当前配置，还是作为新增保留？",
          "Supports full backups, legacy configs, and single profiles (photos, mappings, and raw packets included). Replace existing config or add alongside it?"
        ),
      confirmLabel: tr("覆盖当前", "Replace Current"),
      secondaryLabel: tr("保留为新增", "Add as New"),
      onConfirm: () => {
        setConfirmDialog(null);
        executeBackupImport(text, true);
      },
      onSecondary: () => {
        setConfirmDialog(null);
        executeBackupImport(text, false);
      },
    });
  };

  const resolveFreshLibraryForImport = async (): Promise<RemoteLibraryData | null> => {
    const cur = libraryRef.current;
    if (cur && cur.remotes.length > 0) {
      return cur;
    }
    if (!isTauriRuntime()) {
      return cur;
    }
    try {
      const snap = await loadLibrarySnapshot();
      setLibrary(snap.library);
      libraryRef.current = snap.library;
      libraryRevisionRef.current = snap.revision ?? libraryRevisionRef.current;
      return snap.library;
    } catch {
      // If snapshot check fails while remotes may exist on disk, avoid blind auto-replace.
      return cur;
    }
  };

  const handleOpenImportBackup = async () => {
    if (!isTauriRuntime()) {
      importProfileRef.current?.click();
      return;
    }
    try {
      const picked = await pickBackupFileForImport(
        tr("选择配置备份文件", "Choose Backup File")
      );
      if (!picked) return;
      const freshLib = await resolveFreshLibraryForImport();
      processImportedBackupText(picked.content, picked.file_name, freshLib);
    } catch (err) {
      tell(
        tf("导入失败：{err}", "Import failed: {err}", {
          err: localizeBackendMessage(String(err)),
        }),
        true
      );
    }
  };

  const handleImportProfile = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    try {
      const text = await file.text();
      const freshLib = await resolveFreshLibraryForImport();
      processImportedBackupText(text, file.name, freshLib);
    } catch (err) {
      tell(
        tf("导入失败：{err}", "Import failed: {err}", {
          err: localizeBackendMessage(String(err)),
        }),
        true
      );
    }
  };

  const handleCreateLayer = async (appId: string, name: string, copyFromLayerId?: string) => {
    const id = `layer-${Date.now()}`;
    const sourceLayer = copyFromLayerId
      ? activeProfile?.app_layers.find((l) => l.id === copyFromLayerId)
      : undefined;
    setAddLayerOpen(false);
    setAddLayerCopyFromId("");
    let copiedCount = 0;
    await updateActiveProfile(
      (p) => {
        const overrides = cloneAppLayerOverrides(p, copyFromLayerId);
        copiedCount = Object.keys(overrides).length;
        return {
          ...p,
          app_layers: [
            ...p.app_layers,
            {
              id,
              app_id: appId,
              name,
              enabled: true,
              passthrough: Boolean(sourceLayer?.passthrough),
              overrides,
            },
          ],
        };
      },
      sourceLayer
        ? tf(
            "已创建「{name}」应用层（已复制「{src}」的 {n} 个按键设置）",
            'Created app layer "{name}" (copied {n} override(s) from "{src}")',
            { name, src: sourceLayer.name, n: copiedCount }
          )
        : tf("已创建「{name}」应用覆盖层", 'Created app layer "{name}"', { name })
    );
    setEditingLayerId(id);
  };

  const handleDeleteCurrentLayer = () => {
    if (!editingLayer) return;
    const removedId = editingLayer.id;
    const removedName = editingLayer.name;
    setConfirmDialog({
      title: tr("删除应用层", "Delete App Layer"),
      description: tf(
        "确定删除「{name}」应用覆盖层吗？此操作无法撤销。",
        'Delete app layer "{name}"? This cannot be undone.',
        { name: removedName }
      ),
      confirmLabel: tr("删除应用层", "Delete Layer"),
      danger: true,
      onConfirm: () => {
        setConfirmDialog(null);
        setEditingLayerId("");
        void updateActiveProfile(
          (p) => ({ ...p, app_layers: p.app_layers.filter((l) => l.id !== removedId) }),
          tf("已删除「{name}」应用层", 'Deleted app layer "{name}"', { name: removedName })
        );
      },
    });
  };

  const handleCopyDiagnostics = async () => {
    const bundle = await fetchDiagnosticsBundle();
    const text = JSON.stringify(bundle, null, 2);
    setDiagPreview(text);
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
    }
    tell(
      tr(
        "已复制脱敏诊断信息到剪贴板，可直接发给 AI 分析",
        "Sanitized diagnostics copied to clipboard — ready to paste into an AI assistant"
      )
    );
  };

  // Nine-key / voice overlay preferences (v0.3.1 input_overlay_preferences, same settings key).
  const overlayPref = (key: string, fallback: string | number | boolean) => {
    const prefs = (library?.settings?.input_overlays ?? {}) as Record<string, unknown>;
    const v = prefs[key];
    return v === undefined || v === null ? fallback : (v as string | number | boolean);
  };
  const updateOverlayPref = async (key: string, value: string | number | boolean) => {
    if (!library) return;
    const prev = (library.settings?.input_overlays ?? {}) as Record<string, unknown>;
    await persistLibrary(
      {
        ...library,
        settings: { ...(library.settings ?? {}), input_overlays: { ...prev, [key]: value } },
      },
      tr("已保存浮层设置", "Overlay preferences saved")
    );
  };

  const [takeRecording, setTakeRecording] = useState(false);
  useEffect(() => {
    void voiceTakeRecording().then(setTakeRecording).catch(() => undefined);
  }, []);
  const [vmicChecking, setVmicChecking] = useState(false);
  const handleCheckVirtualMic = async () => {
    setVmicChecking(true);
    tell(
      tr(
        "正在检查虚拟声卡：往 CABLE Input 播一段测试音，看 CABLE Output 能否收到…",
        "Checking virtual audio cable: playing a test tone to CABLE Input to verify CABLE Output receives it…"
      )
    );
    try {
      const r = await checkVirtualMic();
      if (r.detected) {
        tell(
          tf(
            "虚拟声卡正常：测试音从 CABLE Input 到 CABLE Output 约 {ms} ms。若输入法仍收不到声音，请把输入法的麦克风设为「CABLE Output」。",
            'Virtual audio cable is working ({ms} ms loopback). If dictation still hears nothing, select "CABLE Output" as its microphone.',
            { ms: r.latency_ms ?? 0 }
          )
        );
      } else {
        tell(
          tr(
            "虚拟声卡不通：往 CABLE Input 播放的测试音没在 CABLE Output 收到。请在 Windows 声音设置里确认两个设备都已启用，必要时重新安装 VB-CABLE 并重启电脑。",
            "Virtual cable loopback failed: test tone sent to CABLE Input was not received on CABLE Output. Make sure both devices are enabled in Windows Sound Settings, or reinstall VB-CABLE and reboot."
          ),
          true
        );
      }
    } catch (err) {
      tell(localizeBackendMessage(String(err)), true);
    } finally {
      setVmicChecking(false);
    }
  };

  const [wavTesting, setWavTesting] = useState(false);
  const wavTimerRef = useRef<number | undefined>(undefined);
  const handleWavTest = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    if (file.size > 24 * 1024 * 1024) {
      tell(tr("录音文件太大，请用 60 秒以内的 WAV", "WAV file is too large — please use a recording under 60 seconds."), true);
      return;
    }
    try {
      const bytes = new Uint8Array(await file.arrayBuffer());
      const seconds = await startWavTest(bytes);
      setWavTesting(true);
      tell(
        tf(
          "正在播放 {sec} 秒录音到虚拟麦克风，请看识别软件是否出字",
          "Playing {sec}s recording into the virtual microphone — watch if your dictation app outputs text",
          { sec: seconds.toFixed(1) }
        )
      );
      window.clearTimeout(wavTimerRef.current);
      wavTimerRef.current = window.setTimeout(() => setWavTesting(false), seconds * 1000 + 800);
    } catch (err) {
      setWavTesting(false);
      tell(localizeBackendMessage(String(err)), true);
    }
  };

  const handleCopyVoiceHelp = async () => {
    const remoteMic = activeRemote?.voice.mic_source === "remote";
    const conn = activeRemote?.connections[0];
    const text = aiRequest({
      version: await appVersion().catch(() => "v1"),
      step: remoteMic ? "native_audio_not_available" : "shortcut_sent",
      kase: remoteMic || !activeRemote?.voice_protocol ? "voice_private" : "",
      // A remote saved with dongle units is connected through the dongle (kind 4).
      kind: conn
        ? remoteKindOf({
            ...conn,
            id: conn.units?.length ? "ble:" : "",
            voice_protocol: activeRemote?.voice_protocol,
          })
        : null,
      device: conn ? { transport: conn.transport, vendor: conn.vendor, product: conn.product } : null,
      diagnostics: diagnosticText({
        step: remoteMic ? "remote_mic" : "shortcut_sent",
        platform,
        device: conn ? { transport: conn.transport, vendor: conn.vendor, product: conn.product } : null,
        details: {
          mic_source: activeRemote?.voice.mic_source ?? "",
          voice_protocol: activeRemote?.voice_protocol ?? "",
          virtual_mic_ready: Boolean(permissions?.virtual_mic_installed),
        },
      }),
    });
    try {
      await navigator.clipboard.writeText(text);
      tell(tr("已复制语音求助，可粘贴给任意 AI 助手", "Voice help prompt copied — paste it into any AI assistant"));
    } catch {
      tell(tr("复制失败，请重试", "Copy failed — please try again"), true);
    }
  };

  const handleCheckForUpdate = async (openModalIfFound = true) => {
    setUpdateChecking(true);
    setUpdateError("");
    try {
      const res = await checkForUpdate();
      setUpdateCheck(res);
      if (res.available && res.release) {
        if (openModalIfFound) {
          setUpdateModalOpen(true);
        }
        tell(
          tf(
            "发现新版本 v{ver}，可一键备份并升级",
            "New version v{ver} available — back up and update in one click",
            { ver: res.release.version }
          )
        );
      } else {
        tell(
          tf("当前已是最新版本（v{ver}）", "You're up to date (v{ver})", {
            ver: res.current_version,
          })
        );
      }
    } catch (err) {
      const msg = localizeBackendMessage(String(err));
      setUpdateError(msg);
      tell(tf("检查更新失败：{err}", "Update check failed: {err}", { err: msg }), true);
    } finally {
      setUpdateChecking(false);
    }
  };

  // Tray / menu-bar entries (v0.3.1 parity): 通用设置 · 重新运行新手引导 · 检查更新.
  const handleCheckForUpdateRef = useRef(handleCheckForUpdate);
  handleCheckForUpdateRef.current = handleCheckForUpdate;
  useEffect(() => {
    if (!navRequest) return;
    if (navRequest.target === "settings") {
      setTab("settings");
    } else if (navRequest.target === "phone") {
      setTab("phone");
    } else if (navRequest.target === "onboarding") {
      setOnboardingInitialStep(0);
      setOnboardingMacPermissionOnly(false);
      setOnboardingOpen(true);
    } else if (navRequest.target === "update") {
      setTab("settings");
      void handleCheckForUpdateRef.current(true);
    }
  }, [navRequest]);

  const handleStartUpdateDownload = async () => {
    const rel = updateCheck?.release;
    if (!rel) return;
    setUpdateDownloading(true);
    setUpdateError("");
    setDownloadedUpdate(null);
    setUpdateProgress({
      stage: "backing_up",
      downloaded_bytes: 0,
      total_bytes: rel.size_bytes ?? null,
      percent: 0,
      message: tr("正在准备自动备份与下载…", "Preparing automatic backup and download…"),
    });
    try {
      const result = await downloadUpdate(rel);
      setDownloadedUpdate(result);
      tell(
        result.sha256_verified
          ? tf(
              "新版本 v{ver} 已下载并通过完整性校验",
              "v{ver} downloaded and SHA-256 verified",
              { ver: result.version }
            )
          : tf(
              "新版本 v{ver} 已下载完成，请确认后安装",
              "v{ver} downloaded — confirm to install",
              { ver: result.version }
            )
      );
    } catch (err) {
      const raw = String(err);
      const msg = localizeBackendMessage(raw);
      if (!raw.includes("已取消") && !raw.toLowerCase().includes("cancel")) {
        setUpdateError(msg);
        tell(tf("下载更新失败：{err}", "Update download failed: {err}", { err: msg }), true);
      } else {
        tell(tr("已取消下载更新", "Update download canceled"));
      }
    } finally {
      setUpdateDownloading(false);
    }
  };

  const handleInstallDownloadedUpdate = async () => {
    setUpdateError("");
    try {
      await installDownloadedUpdate();
      tell(tr("正在启动官方安装向导并退出当前程序…", "Launching installer and closing app…"));
    } catch (err) {
      const msg = localizeBackendMessage(String(err));
      setUpdateError(msg);
      tell(tf("启动安装程序失败：{err}", "Failed to launch installer: {err}", { err: msg }), true);
    }
  };

  const handleSkipUpdateVersion = async () => {
    const ver = updateCheck?.release?.version;
    if (!ver) return;
    try {
      const updated = await setUpdateSettings({ skippedVersion: ver });
      setUpdateSettingsState(updated);
      setUpdateCheck((prev) => (prev ? { ...prev, skipped: true } : prev));
      setUpdateModalOpen(false);
      tell(
        tf(
          "已忽略 v{ver} 提醒，后续发布更新版本时仍会通知你",
          "Skipped v{ver} reminder — you'll still be notified for newer releases",
          { ver }
        )
      );
    } catch (err) {
      tell(
        tf("保存更新偏好失败：{err}", "Failed to save update preference: {err}", {
          err: localizeBackendMessage(String(err)),
        }),
        true
      );
    }
  };

  const hasVisibleUpdate = Boolean(
    updateCheck?.available && updateCheck.release && !updateCheck.skipped
  );

  const pendingSetup = useMemo(() => {
    // Unknown permissions or unloaded library MUST remain incomplete/pending so neither the
    // sidebar badge nor manual Finish ever falsely marks setup completed (R6-19)!
    if (!library) return { count: 1, firstStep: 0, complete: false };
    const r = evaluateOnboardingReadiness({
      isMac,
      isWin,
      permissions,
      status,
      receiver: receiverState,
      remotes: library.remotes,
      activeRemote,
    });
    return {
      count: r.pendingCount,
      firstStep: r.firstPendingStep ?? 0,
      complete: r.complete,
    };
  }, [library, permissions, status, receiverState, isMac, isWin, activeRemote]);

  const pollOnboardingStatus = useCallback(async () => {
    const [st, perms, devs] = await Promise.all([
      fetchSourceStatus(),
      getPermissionsStatus(),
      listDetectedDevices(),
    ]);
    setStatus(st);
    setPermissions(perms);
    setDetectedDevices(devs);
    void getUsbReceiverState().then(setReceiverState, () => undefined);
  }, []);

  const handleInstallVirtualMic = useCallback(async () => {
    setVirtualMicBusy(true);
    tell(
      isMac
        ? tStatic(
            "正在重新加载系统虚拟麦克风（音频服务将重启 1–2 秒）…",
            "Reloading system virtual microphone (audio service will restart for 1–2 seconds)…"
          )
        : tStatic(
            "正在安装内置虚拟麦克风（VB-CABLE，来自 www.vb-cable.com 捐赠软件），请确认系统授权弹窗…",
            "Installing bundled virtual microphone (VB-CABLE, donationware from www.vb-cable.com) — please approve the system prompt…"
          )
    );
    try {
      const msg = await installVirtualMic();
      tell(localizeBackendMessage(msg));
      await refresh();
    } catch (err) {
      tell(localizeBackendMessage(String(err)), true);
    } finally {
      setVirtualMicBusy(false);
    }
  }, [isMac, refresh, tell]);

  const handleOpenPermission = useCallback(
    async (kind: string) => {
      try {
        await openPermissionSettings(kind);
        if (kind === "vbcable") {
          tell(
            tStatic(
              "已在浏览器打开 VB-CABLE 官网（www.vb-cable.com，捐赠软件）",
              "Opened VB-CABLE website in your browser (www.vb-cable.com, donationware)"
            )
          );
        } else if (kind === "reset_accessibility") {
          tell(
            tStatic(
              "已清除旧版辅助功能记录并打开系统设置，请重新勾选 10RemoteHub 开关即可生效",
              "Cleared stale Accessibility entry and opened System Settings — re-enable 10RemoteHub to activate"
            )
          );
        } else if (kind === "reset_input_monitoring") {
          tell(
            tStatic(
              "已清除旧版输入监控记录并打开系统设置，请重新勾选 10RemoteHub 开关（若系统提示重启请允许）",
              "Cleared stale Input Monitoring entry and opened System Settings — re-enable 10RemoteHub (allow restart if prompted)"
            )
          );
        } else if (kind === "reveal_app") {
          tell(
            tStatic(
              "已在访达中定位当前运行的 10RemoteHub，可直接拖入系统设置权限列表",
              "Revealed 10RemoteHub in Finder — you can drag it directly into System Settings"
            )
          );
        }
      } catch (err) {
        tell(localizeBackendMessage(String(err)), true);
      }
    },
    [tell]
  );

  const closeOnboarding = useCallback(
    (targetTab?: NavTabId, markCompleted = true) => {
      const dismissingMacRegrant =
        !markCompleted &&
        onboardingMacPermissionOnly &&
        isMac &&
        Boolean(permissions) &&
        (!permissions?.accessibility_granted || !permissions?.input_monitoring_granted);
      setOnboardingOpen(false);
      setOnboardingMacPermissionOnly(false);
      if (dismissingMacRegrant) {
        void dismissMacRegrantPrompt();
      }
      // Only persist completion when EVERY platform prerequisite is genuinely satisfied (R5-22).
      if (markCompleted && pendingSetup.complete && !configLoadError) {
        void setOnboardingCompleted(true);
      }
      if (targetTab) {
        setTab(targetTab);
      }
    },
    [configLoadError, isMac, onboardingMacPermissionOnly, pendingSetup.complete, permissions]
  );

  // Only dedicated 0416 2.4G receivers use Windows WinUSB takeover; NEVER list standard USB HID /
  // USB-audio-mic remotes (e.g. 1915:1025) as takeover targets.
  const usbDetectedDevices = useMemo(
    () =>
      detectedDevices.filter(
        (d) =>
          d.transport === "USB" &&
          (d.needs_takeover || isTakeoverUsbPair(d.vendor, d.product))
      ),
    [detectedDevices]
  );

  // The receiver takeover row only applies to dedicated 0416 2.4G receivers; standard USB HID /
  // USB-audio-mic remotes and Bluetooth-only setups hide it.
  const showReceiverTakeover =
    isWin &&
    (isReceiverNeeded(receiverState, library?.remotes ?? [], activeRemote) ||
      usbDetectedDevices.length > 0);

  // Single source of truth for the selected Windows USB takeover device so the dropdown display,
  // Settings switch, and Onboarding button ALWAYS target the exact same concrete device instance!
  const effectiveTakeoverDevice = useMemo<DetectedDevice | null>(() => {
    if (selectedTakeoverDevId) {
      const explicit = usbDetectedDevices.find((d) => d.id === selectedTakeoverDevId);
      if (explicit) return explicit;
    }
    const activeUsbConn = activeRemote?.connections.find(
      (c) => c.transport === "USB" && isTakeoverUsbPair(c.vendor, c.product)
    );
    if (activeUsbConn) {
      const matched = usbDetectedDevices.find(
        (d) => d.vendor === activeUsbConn.vendor && d.product === activeUsbConn.product
      );
      if (matched) return matched;
    }
    return (
      usbDetectedDevices.find(
        (d) =>
          d.needs_takeover ||
          (d.vendor === 0x0416 && (d.product === 0x0602 || d.product === 0x0601))
      ) ??
      usbDetectedDevices[0] ??
      null
    );
  }, [selectedTakeoverDevId, usbDetectedDevices, activeRemote]);

  const btDongleKey = (d: DiscoveredBtDongle, idx: number) =>
    d.instance_id || `${d.vendor.toString(16)}:${d.product.toString(16)}:${idx}`;

  const effectiveBtDongle = useMemo<DiscoveredBtDongle | null>(() => {
    if (btDongles.length === 0) return null;
    if (selectedBtDongleKey) {
      const idxMatch = btDongles.find((d, idx) => btDongleKey(d, idx) === selectedBtDongleKey);
      if (idxMatch) return idxMatch;
    }
    return btDongles[0];
  }, [btDongles, selectedBtDongleKey]);

  const resolveActiveTakeoverTarget = useCallback((): {
    vendor: number;
    product: number;
    instanceId?: string | null;
    label: string;
  } | null => {
    if (effectiveTakeoverDevice) {
      return {
        vendor: effectiveTakeoverDevice.vendor,
        product: effectiveTakeoverDevice.product,
        instanceId: effectiveTakeoverDevice.instance_id ?? null,
        label: effectiveTakeoverDevice.name,
      };
    }
    const activeUsbConn = activeRemote?.connections.find(
      (c) => c.transport === "USB" && isTakeoverUsbPair(c.vendor, c.product)
    );
    if (activeUsbConn) {
      return {
        vendor: activeUsbConn.vendor,
        product: activeUsbConn.product,
        instanceId: null,
        label: activeRemote?.name ?? tr("当前遥控器", "Current Remote"),
      };
    }
    return null;
  }, [effectiveTakeoverDevice, activeRemote]);

  const keyView = status
    ? channelView(status.keys, "keys")
    : { tone: "neutral" as Tone, text: STATUS_COPY.keysWaiting, detail: "" };
  const voiceView = status
    ? channelView(status.voice, "voice", activeRemote?.voice.mic_source)
    : { tone: "neutral" as Tone, text: STATUS_COPY.voiceComputerMode, detail: "" };

  const hasRemote = Boolean(library && library.remotes.length > 0);
  const configurableList = useMemo(
    () => (activeProfile ? activeProfile.buttons.filter((b) => isButtonConfigurable(b)) : []),
    [activeProfile]
  );
  const assignedCount = useMemo(() => {
    if (!activeProfile) return 0;
    if (editingLayer) {
      return configurableList.filter(
        (b) => editingLayer.overrides[b.id] && Object.keys(editingLayer.overrides[b.id]).length > 0
      ).length;
    }
    return configurableList.filter((b) => buttonHasAnyAction(b)).length;
  }, [activeProfile, configurableList, editingLayer]);

  const headerInfo = PAGE_HEADERS[tab];
  const modSymbol = isMac ? "⌘" : "Ctrl+";

  const voiceFlowSummary = useMemo(() => {
    if (!activeRemote) return "";
    const v = activeRemote.voice;
    const start =
      v.record_mode === "hold"
        ? tr("按住遥控器语音键", "Hold remote Voice key")
        : tr("按一次遥控器语音键开始", "Press remote Voice key once to start");
    const chord = keyLabel(v.trigger_keys, platform);
    const trigger =
      v.trigger_mode === "manual"
        ? tr("不发送快捷键（手动控制识别软件）", "No hotkey sent (control dictation manually)")
        : v.trigger_mode === "hold"
          ? tf("电脑按住 {chord}", "PC holds {chord}", { chord })
          : tf("电脑发送一次 {chord}", "PC taps {chord}", { chord });
    const end =
      v.record_mode === "hold"
        ? tr("松开后结束", "release to stop")
        : tr("再按一次结束", "press again to stop");
    return tf(
      "操作顺序：{start} → {trigger}；{end}。单次最长 60 秒，到点自动结束。",
      "Flow: {start} → {trigger}; {end}. Max 60s per session (auto-stops at limit).",
      { start, trigger, end }
    );
  }, [activeRemote, platform, locale, tr, tf]);

  return (
    <div className="rh-shell">
      {!isTauriRuntime() && <HudOverlay hud={hud} />}
      <HoverTipLayer />

      {(addRemoteOpen || editingRemote) && (
        <AddRemoteModal
          lastLearnedKey={lastLearnedKey}
          keysDropped={keysDropped}
          editingRemote={editingRemote}
          phoneEnabled={Boolean(phoneOverview?.enabled)}
          onSelectPhoneRemote={async () => {
            try {
              const next = await setPhoneRemoteEnabled(true);
              setPhoneOverview(next);
              setAddRemoteOpen(false);
              setEditingRemote(null);
              setTab("phone");
              tell(
                tr(
                  "已开启「微信扫码遥控」，请用手机扫码连接",
                  "Enabled Phone QR Remote — scan the QR code to connect"
                )
              );
            } catch (err) {
              tell(localizeBackendMessage(String(err)), true);
            }
          }}
          onClose={() => {
            setAddRemoteOpen(false);
            setEditingRemote(null);
          }}
          onCreated={async (remote) => {
            if (!library) return false;
            const next: RemoteLibraryData = {
              ...library,
              active: remote.id,
              remotes: [...library.remotes, remote],
            };
            const ok = await persistLibrary(
              next,
              tf("已添加遥控器「{name}」", 'Added remote "{name}"', { name: remote.name })
            );
            if (ok) {
              setAddRemoteOpen(false);
              setTab("mapping");
            }
            return ok;
          }}
          onUpdated={async (updatedRemote) => {
            if (!library) return false;
            const next: RemoteLibraryData = {
              ...library,
              remotes: library.remotes.map((r) =>
                r.id === updatedRemote.id ? updatedRemote : r
              ),
            };
            const ok = await persistLibrary(
              next,
              tf(
                "已更新遥控器「{name}」按键与布局",
                'Updated keys and layout for "{name}"',
                { name: updatedRemote.name }
              )
            );
            if (ok) {
              setEditingRemote(null);
            }
            return ok;
          }}
        />
      )}

      {addLayerOpen && (
        <AddLayerModal
          platform={platform}
          existingLayers={activeProfile?.app_layers ?? []}
          initialCopyFromLayerId={addLayerCopyFromId}
          onClose={() => {
            setAddLayerOpen(false);
            setAddLayerCopyFromId("");
          }}
          onCreate={(appId, name, copyFromLayerId) =>
            void handleCreateLayer(appId, name, copyFromLayerId)
          }
        />
      )}

      {promptDialog && (
        <PromptModal
          title={promptDialog.title}
          description={promptDialog.description}
          initialValue={promptDialog.initialValue}
          placeholder={promptDialog.placeholder}
          confirmLabel={promptDialog.confirmLabel}
          checkboxLabel={promptDialog.checkboxLabel}
          checkboxDefault={promptDialog.checkboxDefault}
          onCancel={() => setPromptDialog(null)}
          onConfirm={promptDialog.onConfirm}
        />
      )}

      {confirmDialog && (
        <ConfirmModal
          title={confirmDialog.title}
          description={confirmDialog.description}
          confirmLabel={confirmDialog.confirmLabel}
          secondaryLabel={confirmDialog.secondaryLabel}
          danger={confirmDialog.danger}
          onCancel={() => setConfirmDialog(null)}
          onConfirm={confirmDialog.onConfirm}
          onSecondary={confirmDialog.onSecondary}
        />
      )}

      {signalRecordingOpen && (
        <SignalRecordingModal
          onClose={() => setSignalRecordingOpen(false)}
          onSaved={(path) =>
            tell(
              tf(
                "已保存到桌面：{path}，把这个文件发给开发者即可。",
                "Saved to Desktop: {path} — send this file to the developer.",
                { path }
              )
            )
          }
          onError={(message) => tell(message, true)}
        />
      )}

      {updateModalOpen && updateCheck?.release && (
        <UpdateModal
          currentVersion={updateCheck.current_version}
          release={updateCheck.release}
          busy={updateDownloading}
          progress={updateProgress}
          downloaded={downloadedUpdate}
          errorText={updateError}
          onStartDownload={() => void handleStartUpdateDownload()}
          onCancelDownload={() => void cancelUpdateDownload()}
          onInstallNow={() => handleInstallDownloadedUpdate()}
          onSkipVersion={() => void handleSkipUpdateVersion()}
          onOpenReleasePage={(url) => void openExternalUrl(url)}
          onClose={() => {
            if (!updateDownloading) setUpdateModalOpen(false);
          }}
        />
      )}

      {takeoverConfirmSecs !== null && (
        <ConfirmModal
          title={
            takeoverConfirmSecs > 0
              ? tr("请确认电脑键盘与鼠标是否正常", "Confirm Your Keyboard & Mouse Still Work")
              : tr("没有及时确认，正在还原", "Timed Out — Reverting Driver")
          }
          actionsDisabled={takeoverConfirmSecs <= 0}
          description={
            takeoverConfirmSecs > 0
              ? tf(
                  "已接管这个 USB 接收器。\n请确认电脑键盘和鼠标还能正常用，然后点「保持接管」；不点的话 {sec} 秒后自动还原。",
                  'USB receiver takeover is active.\nConfirm your PC keyboard and mouse still work normally, then click "Keep Takeover". Otherwise it reverts automatically in {sec}s.',
                  { sec: takeoverConfirmSecs }
                )
              : tr(
                  "时间到了，正在把接收器还原成系统驱动，请稍候几秒；完成后可以再点一次「开启接管」。",
                  'Time expired — restoring the system driver. Wait a few seconds, then you can try "Take Over" again.'
                )
          }
          confirmLabel={tr("保持接管", "Keep Takeover")}
          secondaryLabel={tr("立即还原", "Revert Now")}
          onConfirm={() => {
            setTakeoverConfirmSecs(null);
            void confirmExclusiveTakeover(true);
          }}
          onSecondary={() => {
            setTakeoverConfirmSecs(null);
            void confirmExclusiveTakeover(false);
          }}
          onCancel={() => {
            setTakeoverConfirmSecs(null);
            void confirmExclusiveTakeover(false);
          }}
        />
      )}

      {onboardingOpen && (
        <OnboardingModal
          isMac={isMac}
          isWin={isWin}
          initialStep={onboardingInitialStep}
          macPermissionOnly={onboardingMacPermissionOnly}
          permissions={permissions}
          status={status}
          receiver={receiverState}
          remotes={library?.remotes ?? []}
          activeRemote={activeRemote}
          lastPressedKey={lastPressedKey}
          exclusiveBusy={exclusiveBusy}
          virtualMicBusy={virtualMicBusy}
          usbDevices={usbDetectedDevices}
          selectedUsbDeviceId={effectiveTakeoverDevice?.id ?? ""}
          onSelectUsbDevice={setSelectedTakeoverDevId}
          onPollStatus={pollOnboardingStatus}
          onOpenPermission={(kind) => void handleOpenPermission(kind)}
          onInstallVirtualMic={handleInstallVirtualMic}
          onEnableExclusive={async () => {
            const target = resolveActiveTakeoverTarget();
            if (!target) {
              tell(
                tr(
                  "未检测到可切换的 USB 接收器，请先插入遥控器接收器再试。",
                  "No switchable USB receiver detected — plug in your receiver and try again."
                ),
                true
              );
              return;
            }
            setExclusiveBusy(true);
            try {
              const msg = await triggerExclusiveTakeover(
                true,
                target.vendor,
                target.product,
                target.instanceId
              );
              tell(localizeBackendMessage(msg));
              await pollOnboardingStatus();
            } catch (err) {
              tell(localizeBackendMessage(String(err)), true);
            } finally {
              setExclusiveBusy(false);
            }
          }}
          onOpenAddRemote={() => {
            setOnboardingOpen(false);
            setOnboardingMacPermissionOnly(false);
            setAddRemoteOpen(true);
          }}
          onOpenImportBackup={() => {
            setOnboardingOpen(false);
            setOnboardingMacPermissionOnly(false);
            void handleOpenImportBackup();
          }}
          onFinishToMapping={() =>
            closeOnboarding(library && library.remotes.length > 0 ? "mapping" : "remotes", true)
          }
          onFinishToVoice={() =>
            closeOnboarding(library && library.remotes.length > 0 ? "voice" : "remotes", true)
          }
          onClose={() => closeOnboarding(undefined, false)}
        />
      )}

      <input
        ref={photoUploadRef}
        type="file"
        accept="image/png,image/jpeg,image/webp"
        style={{ display: "none" }}
        onChange={(e) => {
          const f = e.target.files?.[0];
          if (f) handleReplacePhoto(f);
          e.target.value = "";
        }}
      />
      <input
        ref={importProfileRef}
        type="file"
        accept="application/json"
        style={{ display: "none" }}
        onChange={(e) => void handleImportProfile(e)}
      />

      {/* =================================================================
       * Left Rail (224px Sidebar)
       * ================================================================= */}
      <aside className="rh-sidebar">
        <div className="rh-brand">
          <img src={appIconSvg} alt="10RemoteHub" className="rh-brand-icon" />
          <div>
            <div className="rh-brand-name">10RemoteHub</div>
            <div className="rh-brand-sub">
              {voiceLive
                ? tr("正在语音输入…", "Listening…")
                : tr("遥控器 · 按键 · 语音", "Remotes · Keys · Voice")}
            </div>
          </div>
        </div>

        <nav className="rh-nav" aria-label={tr("主导航", "Main Navigation")}>
          {visibleNavTabs.map((item, idx) => {
            const disabled = !hasRemote && (item.id === "mapping" || item.id === "voice");
            const livePhones =
              item.id === "phone"
                ? (phoneOverview?.clients.filter((c) => c.authed).length ?? 0)
                : 0;
            return (
              <button
                key={item.id}
                type="button"
                disabled={disabled}
                className={`rh-nav-btn ${tab === item.id ? "is-active" : ""}`}
                onClick={() => guardUnsavedText(() => setTab(item.id))}
              >
                <NavIcon kind={item.id} />
                <span>{item.label}</span>
                {livePhones > 0 && (
                  <span
                    className="rh-nav-dot"
                    style={{ background: "var(--good)" }}
                    aria-label={tf("已连接 {n} 台手机", "{n} phone(s) connected", { n: livePhones })}
                  />
                )}
                {item.id === "settings" && hasVisibleUpdate && (
                  <span className="rh-nav-dot" aria-label={tr("有可用更新", "Update available")} />
                )}
                <span className="rh-nav-shortcut">{`${modSymbol}${idx + 1}`}</span>
              </button>
            );
          })}
        </nav>

        {/* Active Remote Status Card */}
        <div className="rh-side-section">
          <div className="rh-side-label-row">
            <span className="rh-side-caption">{tr("当前遥控器", "Active Remote")}</span>
          </div>
          <div className="rh-side-card">
            {library && library.remotes.length > 1 ? (
              <select
                className="rh-select is-sm"
                aria-label={tr("切换当前遥控器", "Switch active remote")}
                value={activeRemote?.id ?? ""}
                onChange={(e) => {
                  const next = e.target.value;
                  guardUnsavedText(
                    () => void persistLibrary({ ...library, active: next }, tr("已切换遥控器", "Switched remote"))
                  );
                }}
              >
                {library.remotes.map((r) => (
                  <option key={r.id} value={r.id}>
                    {r.name}
                  </option>
                ))}
              </select>
            ) : (
              <div className="rh-side-remote-name" title={activeRemote?.name ?? ""}>
                {activeRemote?.name ?? tr("未添加遥控器", "No remote added")}
              </div>
            )}

            <div className="rh-side-status-stack">
              {activeRemote && batteries[activeRemote.id] != null && (
                <BatteryBadge percent={batteries[activeRemote.id]} />
              )}
              <StatusPill tone={keyView.tone} title={keyView.detail || keyView.text}>
                {keyView.text}
              </StatusPill>
              <StatusPill tone={voiceView.tone} title={voiceView.detail || voiceView.text}>
                {voiceView.text}
              </StatusPill>
            </div>

            {keyView.detail && <div className="rh-card-caption">{keyView.detail}</div>}

            <div className="rh-side-links">
              {tab !== "remotes" ? (
                <button
                  type="button"
                  className="rh-link-btn"
                  onClick={() => setAddRemoteOpen(true)}
                >
                  {tr("添加设备", "Add Device")}
                </button>
              ) : (
                <button type="button" className="rh-link-btn" onClick={() => setTab("settings")}>
                  {tr("通用设置", "Settings")}
                </button>
              )}
              <button
                type="button"
                className="rh-link-btn"
                disabled={redetecting}
                onClick={() => {
                  setRedetecting(true);
                  tell(tr("正在重新检测遥控器与组件状态…", "Re-detecting remotes and components…"));
                  void retryConnection()
                    .then(
                      () =>
                        tell(
                          tr(
                            "已重新检测；接收器重新接管需要几秒，状态会自动更新",
                            "Re-detection triggered — receiver reconnect takes a few seconds and updates automatically"
                          )
                        ),
                      (e) =>
                        tell(
                          tf("重新检测失败：{err}", "Re-detect failed: {err}", {
                            err: localizeBackendMessage(String(e)),
                          }),
                          true
                        )
                    )
                    .then(() => refresh())
                    .finally(() => setRedetecting(false));
                }}
              >
                {redetecting ? tr("检测中…", "Checking…") : tr("重新检测", "Re-detect")}
              </button>
            </div>
          </div>
        </div>

        {pendingSetup.count > 0 && (
          <div className="rh-side-section">
            <button
              type="button"
              className="rh-setup-banner-btn"
              onClick={() => {
                setOnboardingInitialStep(pendingSetup.firstStep);
                setOnboardingMacPermissionOnly(false);
                setOnboardingOpen(true);
              }}
            >
              <span>
                {tf("还差 {n} 步设置", "{n} setup step(s) left", { n: pendingSetup.count })}
              </span>
              <span>{tr("去完成 →", "Finish →")}</span>
            </button>
          </div>
        )}

        {hasVisibleUpdate && updateCheck?.release && (
          <div className="rh-side-section">
            <button
              type="button"
              className="rh-update-banner-btn"
              onClick={() => setUpdateModalOpen(true)}
            >
              <span>
                {tf("发现新版本 v{ver}", "Update v{ver} ready", { ver: updateCheck.release.version })}
              </span>
              <span>{tr("查看 →", "View →")}</span>
            </button>
          </div>
        )}

        {/* Profile Scheme Card (shown on Mapping page when a remote exists, matching 0.3.2) */}
        {tab === "mapping" && activeRemote && activeProfile && (
          <div className="rh-side-section is-bottom">
            <div className="rh-side-label-row">
              <span className="rh-side-caption">{tr("配置方案", "Profiles")}</span>
              <div style={{ display: "inline-flex", gap: 4 }}>
                <button type="button" className="rh-link-btn" onClick={() => void handleCreateProfile()}>
                  {tr("新建…", "New…")}
                </button>
                <button type="button" className="rh-link-btn" onClick={() => void handleRenameProfile()}>
                  {tr("重命名", "Rename")}
                </button>
              </div>
            </div>

            <div className="rh-side-card">
              {activeRemote.profiles.length > 1 ? (
                <div style={{ display: "flex", gap: 6, alignItems: "center" }}>
                  <select
                    className="rh-select is-sm"
                    aria-label={tr("切换配置方案", "Switch profile")}
                    value={activeProfile.id}
                    onChange={(e) => {
                      if (!library) return;
                      const nextProfile = e.target.value;
                      guardUnsavedText(
                        () =>
                          void persistLibrary(
                            {
                              ...library,
                              remotes: library.remotes.map((r) =>
                                r.id === activeRemote.id
                                  ? { ...r, active_profile_id: nextProfile }
                                  : r
                              ),
                            },
                            tr("已切换配置方案", "Switched profile")
                          )
                      );
                    }}
                  >
                    {activeRemote.profiles.map((p) => (
                      <option key={p.id} value={p.id}>
                        {p.name}
                      </option>
                    ))}
                  </select>
                  <button
                    type="button"
                    className="rh-link-btn is-danger"
                    title={tr("删除当前方案", "Delete current profile")}
                    onClick={() => void handleDeleteProfile()}
                  >
                    {tr("删", "Del")}
                  </button>
                </div>
              ) : (
                <div className="rh-side-remote-name" title={activeProfile.name}>
                  {activeProfile.name}
                </div>
              )}

              <div className="rh-side-io-row">
                <button
                  type="button"
                  className="rh-btn is-sm is-quiet"
                  title={tr(
                    "支持导入完整备份、旧版配置文件或单方案配置",
                    "Import full backups, legacy configs, or single profiles"
                  )}
                  onClick={() => void handleOpenImportBackup()}
                >
                  {tr("导入备份…", "Import…")}
                </button>
                <button
                  type="button"
                  className="rh-btn is-sm is-quiet"
                  title={tr(
                    "导出遥控器照片、全部方案、语音设置与每颗按键初始报文",
                    "Export remote photo, all profiles, voice settings, and raw key packets"
                  )}
                  onClick={() => void handleExportBackup(activeRemote)}
                >
                  {tr("导出备份…", "Backup…")}
                </button>
                <button
                  type="button"
                  className="rh-btn is-sm is-quiet"
                  title={tr(
                    "只导出当前方案的按键映射与应用层（.json），可在其他遥控器或电脑上导入",
                    "Export only this profile's key mappings and app layers (.json)"
                  )}
                  onClick={() => void handleExportProfile()}
                >
                  {tr("导出方案…", "Profile…")}
                </button>
              </div>
            </div>
          </div>
        )}
      </aside>

      {/* =================================================================
       * Right Workspace (Header + Active Page + Bottom Feedback Bar)
       * ================================================================= */}
      <main className="rh-workspace">
        {configLoadError && (
          <div className="rh-corrupt-banner" role="alert">
            <div style={{ flex: "1 1 320px" }}>
              <strong>
                {tr(
                  "现有配置文件读取失败（已阻止自动覆盖，原文件仍保留）",
                  "Failed to load existing config (auto-overwrite blocked; original file preserved)"
                )}
              </strong>
              <div className="rh-card-caption">{configLoadError}</div>
            </div>
            <div style={{ display: "inline-flex", gap: 8 }}>
              <button
                type="button"
                className="rh-btn is-sm"
                onClick={async () => {
                  try {
                    const backupPath = await recoverCorruptConfig();
                    setConfigLoadError(null);
                    await refresh();
                    tell(
                      backupPath
                        ? tf(
                            "已将损坏的原配置备份至 {path}，现在可重新配置或导入备份",
                            "Corrupt config backed up to {path}. You can now reconfigure or import a backup.",
                            { path: backupPath }
                          )
                        : tr(
                            "已解除只读保护，可重新配置或导入备份",
                            "Read-only lock cleared — you can now reconfigure or import a backup."
                          )
                    );
                  } catch (err) {
                    tell(
                      tf("备份恢复失败：{err}", "Backup & reset failed: {err}", {
                        err: localizeBackendMessage(String(err)),
                      }),
                      true
                    );
                  }
                }}
              >
                {tr("备份原文件并重置", "Back Up & Reset")}
              </button>
            </div>
          </div>
        )}
        <header className="rh-page-header">
          <div>
            <h1 className="rh-page-title">{headerInfo.title}</h1>
            <p className="rh-page-subtitle">{headerInfo.subtitle}</p>
          </div>
          {tab === "remotes" && (
            <div style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
              <button
                type="button"
                className="rh-btn"
                onClick={() => void handleOpenImportBackup()}
              >
                {tr("导入备份…", "Import Backup…")}
              </button>
              <button
                type="button"
                className="rh-btn is-primary"
                onClick={() => setAddRemoteOpen(true)}
              >
                {tr("+ 添加设备", "+ Add Device")}
              </button>
            </div>
          )}
        </header>

        {/* PAGE 1: 我的遥控器 */}
        {tab === "remotes" && (
          <div className="rh-page-scroll">
            {(!library || library.remotes.length === 0) && !phoneOverview?.enabled && (
              <div className="rh-empty-box">
                <div>
                  {tr(
                    "还没有添加任何控制设备。点击「添加设备」可选择物理遥控器（USB / 蓝牙）或开启微信扫码遥控，也可直接导入备份文件恢复配置。",
                    'No devices added yet. Click "Add Device" to set up a physical remote (USB / Bluetooth) or enable WeChat QR Remote, or import a saved backup.'
                  )}
                </div>
                <div style={{ display: "inline-flex", gap: 8, flexWrap: "wrap" }}>
                  <button
                    type="button"
                    className="rh-btn is-primary"
                    onClick={() => setAddRemoteOpen(true)}
                  >
                    {tr("+ 添加设备", "+ Add Device")}
                  </button>
                  <button
                    type="button"
                    className="rh-btn"
                    onClick={() => void handleOpenImportBackup()}
                  >
                    {tr("从备份导入…", "Import from Backup…")}
                  </button>
                </div>
              </div>
            )}

            {phoneOverview?.enabled && (
              <article className="rh-remote-card is-active">
                <div
                  className="rh-remote-thumb"
                  style={{
                    display: "grid",
                    placeItems: "center",
                    padding: 10,
                    background: "#ffffff",
                  }}
                >
                  {phoneOverview.qr_svg ? (
                    <div
                      style={{ width: 64, height: 64 }}
                      aria-hidden="true"
                      dangerouslySetInnerHTML={{ __html: phoneOverview.qr_svg }}
                    />
                  ) : (
                    <span className="rh-card-caption">QR</span>
                  )}
                </div>
                <div className="rh-remote-info">
                  <div className="rh-remote-title-row">
                    <span className="rh-remote-name">{tr("微信扫码遥控", "Phone QR Remote")}</span>
                    <StatusPill
                      tone={
                        !phoneOverview.running
                          ? "bad"
                          : phoneOverview.clients.some((c) => c.authed)
                            ? "ok"
                            : "accent"
                      }
                    >
                      {!phoneOverview.running
                        ? tr("未运行", "Stopped")
                        : phoneOverview.clients.some((c) => c.authed)
                          ? tf("已连接 {n} 台手机", "{n} phone(s) live", {
                              n: phoneOverview.clients.filter((c) => c.authed).length,
                            })
                          : tr("等待手机扫码", "Ready to Scan")}
                    </StatusPill>
                  </div>
                  <div className="rh-remote-meta">
                    {tf(
                      "局域网 Wi-Fi · {addr} · 微信小程序触控板、体感飞鼠与快捷面板",
                      "LAN Wi-Fi · {addr} · WeChat Mini-Program Touchpad, Air Mouse & Panels",
                      { addr: `${phoneOverview.host_ip}:${phoneOverview.port}` }
                    )}
                  </div>
                  <div className="rh-remote-actions">
                    <button
                      type="button"
                      className="rh-btn is-sm is-primary"
                      onClick={() => setTab("phone")}
                    >
                      {tr("打开配对码与面板配置", "Open QR & Panel Config")}
                    </button>
                    <button
                      type="button"
                      className="rh-link-btn"
                      onClick={() => {
                        setConfirmDialog({
                          title: tr("更换新的配对码？", "Generate a New Pairing Code?"),
                          description: tr(
                            "更换后旧二维码立即失效，所有以前配对过的手机都需要重新扫码一次。",
                            "Existing QR codes will stop working immediately, and previously paired phones must scan again."
                          ),
                          confirmLabel: tr("换新配对码", "Regenerate Code"),
                          danger: true,
                          onConfirm: async () => {
                            setConfirmDialog(null);
                            const next = await regeneratePhoneRemoteToken();
                            setPhoneOverview(next);
                            tell(tr("已生成新配对码", "Generated a new pairing code"));
                          },
                        });
                      }}
                    >
                      {tr("换新配对码", "New Pairing Code")}
                    </button>
                    <button
                      type="button"
                      className="rh-link-btn is-danger"
                      onClick={() => {
                        setConfirmDialog({
                          title: tr("关闭微信扫码遥控？", "Disable Phone QR Remote?"),
                          description: tr(
                            "关闭后将断开已连手机并停止局域网监听端口；保存过的面板配置仍保留在电脑上，随时可在「添加设备」中重新开启。",
                            "This disconnects phones and closes the LAN port. Saved panel profiles remain on disk and can be re-enabled anytime."
                          ),
                          confirmLabel: tr("关闭移除", "Disable"),
                          danger: true,
                          onConfirm: async () => {
                            setConfirmDialog(null);
                            try {
                              const next = await setPhoneRemoteEnabled(false);
                              setPhoneOverview(next);
                              tell(tr("已关闭微信扫码遥控", "Disabled Phone QR Remote"));
                            } catch (err) {
                              tell(localizeBackendMessage(String(err)), true);
                            }
                          },
                        });
                      }}
                    >
                      {tr("关闭移除", "Disable")}
                    </button>
                  </div>
                </div>
              </article>
            )}

            {library?.remotes.map((remote) => {
              const profile =
                remote.profiles.find((p) => p.id === remote.active_profile_id) ??
                remote.profiles[0];
              const thumb = profile ? resolveProfilePhotoSrc(profile) : null;
              const isCurrent = remote.id === activeRemote?.id;
              const transports =
                remote.connections.map((c) => displayTransport(c.transport)).join(" / ") || "USB";
              const keyCount = profile
                ? profile.buttons.filter((b) => isButtonConfigurable(b)).length
                : 0;
              const schemeText =
                remote.profiles.length > 1
                  ? tf(" · {n} 套配置方案", " · {n} profiles", { n: remote.profiles.length })
                  : "";

              return (
                <article
                  key={remote.id}
                  className={`rh-remote-card ${isCurrent ? "is-active" : ""}`}
                >
                  <div className="rh-remote-thumb">
                    {thumb ? (
                      <img src={thumb} alt={remote.name} />
                    ) : (
                      <span className="rh-card-caption">{tr("无照片", "No Photo")}</span>
                    )}
                  </div>
                  <div className="rh-remote-info">
                    <div className="rh-remote-title-row">
                      <span className="rh-remote-name">{remote.name}</span>
                      {isCurrent && <StatusPill tone="accent">{tr("正在使用", "Active")}</StatusPill>}
                    </div>
                    <div className="rh-remote-meta">
                      {tf("{tr} · {n} 颗可配置按键{schemes}", "{tr} · {n} configurable keys{schemes}", {
                        tr: transports,
                        n: keyCount,
                        schemes: schemeText,
                      })}
                    </div>
                    <div className="rh-remote-actions">
                      <button
                        type="button"
                        className={`rh-btn is-sm ${isCurrent ? "is-primary" : ""}`}
                        onClick={async () => {
                          if (!isCurrent) {
                            await persistLibrary({ ...library, active: remote.id });
                          }
                          setTab("mapping");
                        }}
                      >
                        {tr("打开按键映射", "Open Key Mapping")}
                      </button>
                      <button
                        type="button"
                        className="rh-link-btn"
                        title={tr(
                          "补录更多按键、标出语音键或重新裁切照片",
                          "Learn extra buttons, mark the Voice key, or re-crop the photo"
                        )}
                        onClick={() => setEditingRemote(remote)}
                      >
                        {tr("补录按键 / 照片", "Learn Keys / Photo")}
                      </button>
                      <button
                        type="button"
                        className="rh-link-btn"
                        title={tr(
                          "导出此遥控器的完整配置、照片与按键初始报文",
                          "Export this remote's full config, photo, and raw key packets"
                        )}
                        onClick={() => void handleExportBackup(remote)}
                      >
                        {tr("导出备份", "Export Backup")}
                      </button>
                      <button
                        type="button"
                        className="rh-link-btn"
                        onClick={() => {
                          setPromptDialog({
                            title: tr("重命名遥控器", "Rename Remote"),
                            initialValue: remote.name,
                            placeholder: tr("输入新的遥控器名称", "Enter new remote name"),
                            confirmLabel: tr("保存名称", "Save Name"),
                            onConfirm: (renamed) => {
                              setPromptDialog(null);
                              if (renamed === remote.name) return;
                              void persistLibrary(
                                {
                                  ...library,
                                  remotes: library.remotes.map((r) =>
                                    r.id === remote.id ? { ...r, name: renamed } : r
                                  ),
                                },
                                tf("已重命名为「{name}」", 'Renamed to "{name}"', { name: renamed })
                              );
                            },
                          });
                        }}
                      >
                        {tr("重命名", "Rename")}
                      </button>
                      <button
                        type="button"
                        className="rh-link-btn is-danger"
                        onClick={() => {
                          setConfirmDialog({
                            title: tr("删除遥控器", "Delete Remote"),
                            description: tf(
                              "确定删除「{name}」及它的 {n} 套配置方案吗？此操作无法撤销。",
                              'Delete "{name}" and its {n} profile(s)? This cannot be undone.',
                              { name: remote.name, n: remote.profiles.length }
                            ),
                            confirmLabel: tr("删除遥控器", "Delete Remote"),
                            danger: true,
                            onConfirm: () => {
                              setConfirmDialog(null);
                              const remaining = library.remotes.filter((r) => r.id !== remote.id);
                              void persistLibrary(
                                {
                                  ...library,
                                  active: remaining[0]?.id ?? "",
                                  remotes: remaining,
                                },
                                tf("已删除遥控器「{name}」", 'Deleted remote "{name}"', {
                                  name: remote.name,
                                })
                              );
                            },
                          });
                        }}
                      >
                        {tr("删除", "Delete")}
                      </button>
                    </div>
                  </div>
                </article>
              );
            })}

            <SettingCard title={COMPATIBILITY_COPY.heading} caption={COMPATIBILITY_COPY.intro}>
              <div className="rh-compat-list">
                {COMPATIBILITY_COPY.levels.map((lvl) => (
                  <div key={lvl.title} className="rh-compat-item">
                    <span className="rh-compat-tag">{lvl.title}</span>
                    <span>{lvl.detail}</span>
                  </div>
                ))}
              </div>
              <div className="rh-flow-box">{COMPATIBILITY_COPY.micNote}</div>
            </SettingCard>
          </div>
        )}

        {/* PAGE 2b: 微信扫码遥控 (QR Pairing + Embedded H5 Panel Editor) */}
        {tab === "phone" && phoneOverview && (
          <PhoneRemoteView
            overview={phoneOverview}
            onUpdated={setPhoneOverview}
            onToast={tell}
            onDisable={async () => {
              try {
                const next = await setPhoneRemoteEnabled(false);
                setPhoneOverview(next);
                setTab("remotes");
                tell(tr("已关闭微信扫码遥控", "Disabled Phone QR Remote"));
              } catch (err) {
                tell(localizeBackendMessage(String(err)), true);
              }
            }}
          />
        )}

        {/* PAGE 2: 按键映射 (Visual RemoteCanvas + Integrated App Layer Bar + Right Inspector) */}
        {tab === "mapping" && activeRemote && activeProfile && (
          <div className="rh-page-fixed">
            <div className="rh-canvas-column">
              {/* Integrated App Layer Bar (0.3.2 signature design!) */}
              <div className="rh-layer-toolbar">
                <span className="rh-layer-label">{tr("编辑层", "Layer")}</span>
                <select
                  className="rh-select is-sm rh-layer-select"
                  aria-label={tr("选择当前编辑的按键层", "Choose editing layer")}
                  title={tr(
                    "「全局默认」对所有应用生效；应用层只在指定应用处于前台时生效，没改的键继续用全局默认。",
                    '"Global Default" applies everywhere; an App Layer applies only while that app is focused, inheriting unassigned keys.'
                  )}
                  value={editingLayerId}
                  onChange={(e) => {
                    const next = e.target.value;
                    guardUnsavedText(() => setEditingLayerId(next));
                  }}
                >
                  <option value="">{tr("全局默认", "Global Default")}</option>
                  {activeProfile.app_layers.map((l) => {
                    const count = Object.keys(l.overrides).length;
                    const suffix = !l.enabled
                      ? tr("（已停用）", " (Disabled)")
                      : l.passthrough
                        ? tr("（暂停改键）", " (Ignored)")
                        : count > 0
                          ? tf("（{n} 键）", " ({n} keys)", { n: count })
                          : "";
                    return (
                      <option key={l.id} value={l.id}>
                        {l.name}
                        {suffix}
                      </option>
                    );
                  })}
                </select>

                <button
                  type="button"
                  className="rh-btn is-sm is-quiet"
                  title={tr(
                    "为指定应用创建专属按键覆盖层；未设置的按键继续继承全局默认",
                    "Create an app-specific override layer; unassigned keys inherit Global Default"
                  )}
                  onClick={() => {
                    setAddLayerCopyFromId("");
                    setAddLayerOpen(true);
                  }}
                >
                  {tr("+ 应用层…", "+ App Layer…")}
                </button>

                {editingLayer && (
                  <>
                    <button
                      type="button"
                      className="rh-btn is-sm is-quiet"
                      title={tr(
                        "把当前应用层的全部按键覆盖完整复制到另一个应用，复制后各自独立修改",
                        "Copy all overrides from this layer to another app; both layers stay independent"
                      )}
                      onClick={() => {
                        setAddLayerCopyFromId(editingLayer.id);
                        setAddLayerOpen(true);
                      }}
                    >
                      {tr("复制此层…", "Duplicate…")}
                    </button>
                    <button
                      type="button"
                      className={`rh-btn is-sm ${editingLayer.passthrough ? "is-primary" : "is-quiet"}`}
                      title={
                        editingLayer.passthrough
                          ? tr(
                              "当前已设为在此应用暂停改键：切到该应用时不触发任何映射（共享蓝牙/USB 遥控器原键直通）。点击恢复改键。",
                              "Currently ignoring all remote keys while this app is focused. Click to resume remapping."
                            )
                          : tr(
                              "适合自带遥控器操控的应用：开启后，切到该应用时 10RemoteHub 暂停处理按键，切回其他应用自动恢复。",
                              "Pause all key remapping while this app is focused (useful for apps with built-in remote navigation); resumes automatically when switching away."
                            )
                      }
                      onClick={() =>
                        void updateActiveProfile(
                          (p) => ({
                            ...p,
                            app_layers: p.app_layers.map((l) =>
                              l.id === editingLayer.id
                                ? { ...l, passthrough: !l.passthrough, enabled: !l.passthrough ? true : l.enabled }
                                : l
                            ),
                          }),
                          editingLayer.passthrough
                            ? tf("已恢复在「{name}」启用改键", 'Resumed remapping in "{name}"', {
                                name: editingLayer.name,
                              })
                            : tf(
                                "已设为在「{name}」暂停改键（原键直通）",
                                'Paused remapping in "{name}" (passthrough)',
                                { name: editingLayer.name }
                              )
                        )
                      }
                    >
                      {editingLayer.passthrough
                        ? tr("恢复改键", "Resume Remap")
                        : tr("暂停改键", "Ignore App")}
                    </button>
                    <button
                      type="button"
                      className="rh-btn is-sm is-quiet"
                      title={
                        editingLayer.enabled
                          ? tr(
                              "暂时不用这一层：那个应用在前台时也按全局默认执行，层里的设置保留。",
                              "Temporarily bypass this layer while keeping its overrides saved."
                            )
                          : tr(
                              "重新启用这一层：那个应用在前台时按这一层的设置执行。",
                              "Re-enable this layer when the target app is in the foreground."
                            )
                      }
                      onClick={() =>
                        void updateActiveProfile(
                          (p) => ({
                            ...p,
                            app_layers: p.app_layers.map((l) =>
                              l.id === editingLayer.id ? { ...l, enabled: !l.enabled } : l
                            ),
                          }),
                          editingLayer.enabled
                            ? tf("已停用「{name}」层", 'Disabled layer "{name}"', {
                                name: editingLayer.name,
                              })
                            : tf("已启用「{name}」层", 'Enabled layer "{name}"', {
                                name: editingLayer.name,
                              })
                        )
                      }
                    >
                      {editingLayer.enabled ? tr("停用此层", "Disable Layer") : tr("启用此层", "Enable Layer")}
                    </button>
                    <button
                      type="button"
                      className="rh-link-btn is-danger"
                      title={tr(
                        "删除这一层和它的全部按键设置；全局默认不受影响。",
                        "Delete this layer and all its overrides (Global Default stays intact)."
                      )}
                      onClick={() => void handleDeleteCurrentLayer()}
                    >
                      {tr("删除层", "Delete Layer")}
                    </button>
                  </>
                )}

                {activeProfile.app_layers.length > 0 && (
                  <div
                    className="rh-layer-auto"
                    title={tr(
                      "根据当前前台应用自动切换按键层；关闭后固定使用全局默认层",
                      "Automatically switch layers based on the focused app; turn off to stay on Global Default"
                    )}
                  >
                    <span>{tr("自动切层", "Auto-switch")}</span>
                    <ToggleSwitch
                      checked={activeRemote.voice.app_layers_enabled}
                      ariaLabel={tr("按前台应用自动切换按键层", "Auto-switch layers by active app")}
                      onChange={(enabled) => void handleUpdateVoice({ app_layers_enabled: enabled })}
                    />
                  </div>
                )}

                <span
                  className="rh-layer-count"
                  title={
                    editingLayer
                      ? tr(
                          "其余未覆盖的按键与手势自动继承全局默认层",
                          "Unassigned keys and gestures inherit from Global Default"
                        )
                      : tr("全局默认层已配置动作的按键数量", "Buttons with actions assigned in Global Default")
                  }
                >
                  {editingLayer
                    ? tf("已覆盖 {a} / {b}", "{a} / {b} overridden", {
                        a: assignedCount,
                        b: configurableList.length,
                      })
                    : tf("已分配 {a} / {b}", "{a} / {b} assigned", {
                        a: assignedCount,
                        b: configurableList.length,
                      })}
                </span>
              </div>

              {editMode && (
                <div className="rh-edit-banner">
                  <span>
                    {tr(
                      "框选模式：在遥控器照片上拖出该按键的新位置，松手即保存。",
                      "Region edit mode: drag on the remote photo to place this button — saves on release."
                    )}
                  </span>
                  <button
                    type="button"
                    className="rh-btn is-sm"
                    title={tr("结束框选，回到正常的按键设置。", "Exit region editing and return to normal mapping.")}
                    onClick={() => setEditMode(false)}
                  >
                    {tr("完成框选", "Done")}
                  </button>
                </div>
              )}

              <RemoteCanvas
                profile={activeProfile}
                layer={editingLayer}
                selectedId={selectedBtn?.id ?? ""}
                pressedIds={pressedIds}
                editMode={editMode}
                commonMap={commonMap}
                platform={platform}
                onSelect={(id) =>
                  nineKeyEdit
                    ? setNineKeyPick((prev) => ({ id, seq: (prev?.seq ?? 0) + 1 }))
                    : mouseMoveEdit
                      ? setMouseMovePick((prev) => ({ id, seq: (prev?.seq ?? 0) + 1 }))
                      : guardUnsavedText(() => setSelectedBtnId(id))
                }
                onActivate={(id) =>
                  nineKeyEdit
                    ? setNineKeyPick((prev) => ({ id, seq: (prev?.seq ?? 0) + 1 }))
                    : mouseMoveEdit
                      ? setMouseMovePick((prev) => ({ id, seq: (prev?.seq ?? 0) + 1 }))
                      : guardUnsavedText(() => setSelectedBtnId(id))
                }
                onRegionDragged={(rect) => {
                  if (!selectedBtn) return;
                  void updateActiveProfile(
                    (p) => ({
                      ...p,
                      buttons: p.buttons.map((b) => (b.id === selectedBtn.id ? { ...b, rect } : b)),
                    }),
                    tf("已更新「{btn}」位置", 'Updated position of "{btn}"', { btn: selectedBtn.name })
                  );
                }}
                onRequestPhotoUpload={() => photoUploadRef.current?.click()}
              />
            </div>

            {nineKeyEdit ? (
              <NineKeyEditor
                buttons={activeProfile.buttons}
                initial={nineKeyEdit.initial}
                pick={nineKeyPick}
                onCancel={() => setNineKeyEdit(null)}
                onSave={(bindings) => {
                  const gesture = nineKeyEdit.gesture;
                  setNineKeyEdit(null);
                  void handleSaveNineKey(gesture, bindings);
                }}
              />
            ) : mouseMoveEdit ? (
              <MouseMoveEditor
                buttons={activeProfile.buttons}
                openerId={mouseMoveEdit.openerId}
                openerName={mouseMoveEdit.openerName}
                initial={mouseMoveEdit.initial}
                pick={mouseMovePick}
                onCancel={() => setMouseMoveEdit(null)}
                onSave={(bindings) => {
                  const { gesture, openerId } = mouseMoveEdit;
                  setMouseMoveEdit(null);
                  void handleSaveMouseMove(gesture, openerId, bindings);
                }}
              />
            ) : (
            <Inspector
              remote={activeRemote}
              button={selectedBtn}
              layer={editingLayer}
              gesture={selectedGesture}
              editMode={editMode}
              commonActions={commonActions}
              commonMap={commonMap}
              macShortcuts={macShortcuts}
              platform={platform}
              onGestureChange={(g) => guardUnsavedText(() => setSelectedGesture(g))}
              onPendingTextChange={setPendingText}
              onOpenNineKey={() => {
                const current =
                  selectedBtn &&
                  (editingLayer
                    ? editingLayer.overrides[selectedBtn.id]?.[selectedGesture]
                    : selectedGesture === "single"
                      ? selectedBtn.action
                      : selectedGesture === "double"
                        ? selectedBtn.double_action
                        : selectedBtn.long_action);
                const saved =
                  current?.kind === "nine_key"
                    ? current.spec
                    : // Reuse bindings registered on any other key of this profile.
                      activeProfile.buttons
                        .flatMap((b) => [b.action, b.double_action, b.long_action])
                        .find((a) => a.kind === "nine_key" && a.spec)?.spec;
                setNineKeyPick(null);
                setNineKeyEdit({
                  gesture: selectedGesture,
                  initial: initialBindings(activeProfile.buttons, saved),
                });
              }}
              onOpenMouseMove={() => {
                if (!selectedBtn) return;
                const current = editingLayer
                  ? editingLayer.overrides[selectedBtn.id]?.[selectedGesture]
                  : selectedGesture === "single"
                    ? selectedBtn.action
                    : selectedGesture === "double"
                      ? selectedBtn.double_action
                      : selectedBtn.long_action;
                const saved =
                  current?.kind === "mouse_move"
                    ? current.spec
                    : activeProfile.buttons
                        .flatMap((b) => [b.action, b.double_action, b.long_action])
                        .find((a) => a.kind === "mouse_move" && a.spec)?.spec;
                setMouseMovePick(null);
                setMouseMoveEdit({
                  gesture: selectedGesture,
                  openerId: selectedBtn.id,
                  openerName: selectedBtn.name,
                  initial: initialMouseMoveBindings(activeProfile.buttons, saved, selectedBtn.id),
                });
              }}
              onAssignAction={(g, act) => void handleAssignAction(g, act)}
              onClearAction={(g) => void handleClearAction(g)}
              onMuteInLayer={(g) => void handleMuteInLayer(g)}
              onTestAction={(act) =>
                void testAction(act)
                  .then(() => tell(tr("已执行一次测试动作", "Test action executed")))
                  .catch((e) => tell(localizeBackendMessage(String(e)), true))
              }
              onUpdateVoice={(patch) => void handleUpdateVoice(patch)}
              onGoVoiceSettings={() => setTab("voice")}
              onRenameButton={(name) => {
                if (!selectedBtn) return;
                void updateActiveProfile(
                  (p) => ({
                    ...p,
                    buttons: p.buttons.map((b) => (b.id === selectedBtn.id ? { ...b, name } : b)),
                  }),
                  tf("已将按键重命名为「{name}」", 'Renamed button to "{name}"', { name })
                );
              }}
              onUpdateRect={(rect) => {
                if (!selectedBtn) return;
                void updateActiveProfile((p) => ({
                  ...p,
                  buttons: p.buttons.map((b) => (b.id === selectedBtn.id ? { ...b, rect } : b)),
                }));
              }}
              onToggleEditMode={setEditMode}
              onReplacePhoto={handleReplacePhoto}
              onRemoveButton={() => {
                if (!selectedBtn) return;
                const targetId = selectedBtn.id;
                const targetName = selectedBtn.name;
                setConfirmDialog({
                  title: tr("移除按键", "Remove Button"),
                  description: tf(
                    "确定移除按键「{name}」吗？移除后可点击底部「撤销上一步」恢复。",
                    'Remove button "{name}"? You can click "Undo" at the bottom to restore it.',
                    { name: targetName }
                  ),
                  confirmLabel: tr("移除按键", "Remove Button"),
                  danger: true,
                  onConfirm: () => {
                    setConfirmDialog(null);
                    void updateActiveProfile(
                      (p) => ({
                        ...p,
                        buttons: p.buttons.filter((b) => b.id !== targetId),
                        app_layers: p.app_layers.map((layer) => {
                          if (!(targetId in layer.overrides)) return layer;
                          const nextOv = { ...layer.overrides };
                          delete nextOv[targetId];
                          return { ...layer, overrides: nextOv };
                        }),
                      }),
                      tf("已移除按键「{name}」", 'Removed button "{name}"', { name: targetName }),
                      true
                    );
                  },
                });
              }}
            />
            )}
          </div>
        )}

        {/* PAGE 3: 语音设置 (5 Logical Step Cards + 1-Click Presets + Live Meter) */}
        {tab === "voice" && activeRemote && (
          <div className="rh-page-scroll">
            <SettingCard
              step={1}
              title={tr("语音来源", "Voice Source")}
              caption={tr("选择说话时由哪个麦克风收音", "Choose which microphone captures your voice")}
            >
              <div className="rh-choice-grid">
                <button
                  type="button"
                  className={`rh-choice-card ${activeRemote.voice.mic_source === "disabled" ? "is-selected" : ""}`}
                  onClick={() => void handleUpdateVoice({ mic_source: "disabled" })}
                >
                  <span className="rh-choice-title">{tr("未启用", "Off")}</span>
                  <span className="rh-choice-sub">
                    {tr("暂不使用遥控器语音输入", "Disable remote voice dictation for now")}
                  </span>
                </button>
                {VOICE_SOURCE_OPTIONS.map((opt) => {
                  const selected = activeRemote.voice.mic_source === opt.id;
                  const disabled = opt.id === "remote" && !activeRemote.voice_protocol;
                  return (
                    <button
                      key={opt.id}
                      type="button"
                      disabled={disabled}
                      className={`rh-choice-card ${selected ? "is-selected" : ""}`}
                      onClick={() =>
                        void handleUpdateVoice({ mic_source: opt.id as "computer" | "remote" })
                      }
                    >
                      <span className="rh-choice-title">{opt.title}</span>
                      <span className="rh-choice-sub">
                        {disabled
                          ? tr(
                              "当前遥控器不支持自带麦克风，请用电脑麦克风",
                              "This remote does not expose a built-in mic — use Computer Microphone instead"
                            )
                          : opt.subtitle}
                      </span>
                    </button>
                  );
                })}
              </div>
              <div className="rh-voice-help-row">
                <span className="rh-card-caption">
                  {tr(
                    "听写不出字、找不到麦克风，或想让这只遥控器的麦克风也能用？",
                    "Dictation not typing, mic missing, or want to add support for this remote's mic?"
                  )}
                </span>
                <button type="button" className="rh-btn is-sm is-quiet" onClick={() => void handleCopyVoiceHelp()}>
                  {tr("复制给 AI 的求助", "Copy Help for AI")}
                </button>
              </div>
            </SettingCard>

            {activeRemote.voice.mic_source !== "disabled" && (
              <>
                <SettingCard
                  step={2}
                  title={tr("遥控器操作", "Remote Voice Key")}
                  caption={tr("设置怎么按遥控器上的语音键", "Choose how you press the Voice button on your remote")}
                >
                  {(() => {
                    const holdUnsupported = holdVoiceKeyUnsupported(activeRemote);
                    return (
                      <>
                        <SettingRow
                          bordered={false}
                          title={tr("语音键操作方式", "Recording Trigger")}
                          description={tr(
                            "单次录音最长 60 秒，到点自动结束并释放快捷键。",
                            "Each session lasts up to 60 seconds and auto-stops to release the shortcut."
                          )}
                          control={
                            <SegmentedControl
                              ariaLabel={tr("遥控器语音键操作方式", "Remote Voice key behavior")}
                              value={activeRemote.voice.record_mode}
                              options={[
                                {
                                  value: "hold",
                                  label: tr("按住说话，松开结束", "Hold to Talk"),
                                  disabled: holdUnsupported,
                                  tip: holdUnsupported
                                    ? tr(
                                        "这只遥控器的语音键按下约 0.12 秒后会自动松开，硬件不支持按住说话",
                                        "This remote's voice key auto-releases ~0.12 s after pressing; Hold to Talk is unsupported"
                                      )
                                    : undefined,
                                },
                                { value: "toggle", label: tr("按一下开始，再按结束", "Press to Toggle") },
                              ]}
                              onChange={(record_mode) => {
                                if (holdUnsupported && record_mode === "hold") return;
                                void handleUpdateVoice({ record_mode });
                              }}
                            />
                          }
                        />
                        {toggleLosesVoiceStart(activeRemote) && (
                          <p className="rh-card-caption rh-voice-mode-warn" role="note">
                            {SETTINGS_COPY.toggleLosesStart}
                          </p>
                        )}
                        {holdUnsupported && (
                          <p className="rh-card-caption" role="note">
                            {tr(
                              "这只遥控器的语音键按下约 0.12 秒后会自动松开，硬件不支持「按住说话，松开结束」，已锁定为「按一下开始，再按结束」。",
                              "This remote's voice key auto-releases ~0.12 s after pressing; Hold to Talk is locked out and Press to Toggle is enforced."
                            )}
                          </p>
                        )}
                        {!holdUnsupported &&
                          activeRemote.voice_protocol === "usb_audio_mic" &&
                          activeRemote.voice.record_mode === "hold" && (
                            <p className="rh-card-caption rh-voice-mode-warn" role="note">
                              {tr(
                                "提示：部分标准 USB 麦克风遥控器（如 1915:1025）的语音键固件会在按下约 0.12 秒后自动上报松开，按住说话会立刻中断；推荐改用「按一下开始，再按结束」。",
                                "Tip: Some standard USB-mic remotes (such as 1915:1025) auto-release their voice key ~0.12 s after pressing; Press to Toggle is recommended."
                              )}
                            </p>
                          )}
                      </>
                    );
                  })()}
                  <SettingRow
                    title={SETTINGS_COPY.autoFocusTitle}
                    description={SETTINGS_COPY.autoFocusDesc}
                    control={
                      <ToggleSwitch
                        checked={activeRemote.voice.auto_focus}
                        ariaLabel={SETTINGS_COPY.autoFocusTitle}
                        onChange={(auto_focus) => void handleUpdateVoice({ auto_focus })}
                      />
                    }
                  />
                </SettingCard>

                <SettingCard
                  step={3}
                  title={VOICE_ALIGNMENT_COPY.step3Title}
                  caption={VOICE_ALIGNMENT_COPY.step3Caption}
                >
                  <SettingRow
                    bordered={false}
                    title={VOICE_ALIGNMENT_COPY.shortcutLabel}
                    description={VOICE_ALIGNMENT_COPY.shortcutDesc}
                    control={
                      <ShortcutRecorder
                        ariaLabel={tr("录制语音软件的唤起键", "Record voice app trigger shortcut")}
                        keys={activeRemote.voice.trigger_keys}
                        platform={platform}
                        allowModifierOnly={true}
                        disabled={activeRemote.voice.trigger_mode === "manual"}
                        onRecorded={(chord, detailMessage) => {
                          void handleUpdateVoice({ trigger_keys: chord, preset: "custom" });
                          tell(detailMessage);
                        }}
                      />
                    }
                  />

                  <SettingRow
                    title={VOICE_ALIGNMENT_COPY.modeLabel}
                    description={VOICE_ALIGNMENT_COPY.modeDesc}
                    control={
                      <SegmentedControl
                        compact
                        ariaLabel={tr("语音软件触发方式", "Dictation trigger mode")}
                        value={activeRemote.voice.trigger_mode}
                        options={[
                          { value: "hold", label: tr("按住快捷键", "Hold Hotkey") },
                          { value: "toggle", label: tr("按一次切换", "Tap to Toggle") },
                          ...(activeRemote.voice.mic_source === "remote"
                            ? [{ value: "manual" as const, label: tr("手动控制", "Manual") }]
                            : []),
                        ]}
                        onChange={(trigger_mode) => void handleUpdateVoice({ trigger_mode })}
                      />
                    }
                  />

                  <div className="rh-voice-check-box">
                    <div className="rh-voice-check-title">{VOICE_ALIGNMENT_COPY.checkHeading}</div>
                    <div className="rh-voice-check-item">
                      1. <strong>{tr("快捷键一致", "Matching Hotkey")}</strong>
                      {tr("：", ": ")}
                      {activeRemote.voice.trigger_mode === "manual"
                        ? tr(
                            "当前为手动控制模式，不会发送快捷键，你可自行在语音软件里点击开始与结束。",
                            "Manual mode is selected — no hotkey is sent; start and stop dictation inside your voice app."
                          )
                        : tf(
                            "打开你的语音输入法设置，确认它的语音快捷键也是「{chord}」，触发方式为「{mode}」（想用别的键也可以，两边设成一样的就行）。",
                            'Open your dictation app settings and make sure its voice shortcut is also "{chord}" with mode "{mode}" (any shortcut works as long as both sides match).',
                            {
                              chord: formatChordReadable(activeRemote.voice.trigger_keys, platform),
                              mode:
                                activeRemote.voice.trigger_mode === "hold"
                                  ? tr("按住快捷键说话", "Hold hotkey to talk")
                                  : tr("按一下开始、再按结束", "Tap to start / stop"),
                            }
                          )}
                    </div>
                    <div className="rh-voice-check-item">
                      2. <strong>{tr("麦克风设备", "Microphone Device")}</strong>
                      {tr("：", ": ")}
                      {activeRemote.voice.mic_source === "remote"
                        ? activeRemote.voice_protocol === "usb_audio_mic"
                          ? activeRemote.voice.input_routing === "fixed"
                            ? tr(
                                "已在下方选择固定路由：请在语音输入法里直接选择该遥控器的 USB 麦克风（如 Mic Device），10RemoteHub 不会改动系统默认麦克风。",
                                "Fixed routing is selected below: choose this remote's USB microphone (e.g. Mic Device) directly in your speech app; 10RemoteHub will not touch the system default mic."
                              )
                            : tr(
                                "把语音输入法的麦克风保持为「系统默认」（说话时会自动临时切换到遥控器自带的 USB 麦克风，说完自动切回你原来的电脑/外接麦克风），不需要虚拟麦克风。",
                                'Keep your dictation app microphone on "System Default" (it automatically switches to the remote\'s own USB microphone while speaking and restores your original mic afterward — no virtual mic needed).'
                              )
                          : tf(
                              "把语音输入法的麦克风保持为「系统默认」（说话时会自动切换到 {dev}，松手后自动恢复原麦克风），不要在语音软件里锁死其他麦克风。",
                              'Keep your dictation app microphone on "System Default" (it automatically switches to {dev} while speaking and restores afterward) — do not hard-lock another mic.',
                              {
                                dev: isMac
                                  ? "10RemoteHub Microphone"
                                  : isWin
                                    ? "CABLE Output"
                                    : tr("本应用虚拟麦克风", "the app's virtual microphone"),
                              }
                            )
                        : tr(
                            "保持语音输入法使用你当前的电脑麦克风即可，不需要安装虚拟麦克风。",
                            "Keep using your computer's regular microphone in your dictation app — no virtual mic needed."
                          )}
                    </div>
                  </div>

                  {isWin && virtualKeyboard?.supported && !virtualKeyboard.ready && (
                    <div
                      className="rh-voice-warn-note"
                      style={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 12,
                        flexWrap: "wrap",
                      }}
                    >
                      <span style={{ flex: 1, minWidth: 220 }}>{VOICE_ALIGNMENT_COPY.winDoubaoNote}</span>
                      {virtualKeyboard.package_present && (
                        <button
                          type="button"
                          className="rh-btn is-sm"
                          disabled={virtualKeyboardBusy}
                          onClick={() => {
                            setVirtualKeyboardBusy(true);
                            void installVirtualKeyboard()
                              .then((msg) => {
                                tell(localizeBackendMessage(msg));
                                return virtualKeyboardStatus().then(setVirtualKeyboard);
                              })
                              .catch((e) => tell(localizeBackendMessage(String(e)), true))
                              .finally(() => setVirtualKeyboardBusy(false));
                          }}
                        >
                          {virtualKeyboardBusy
                            ? tr("补装中…", "Installing…")
                            : tr("一键补装", "Install")}
                        </button>
                      )}
                    </div>
                  )}

                  <div className="rh-flow-box">{voiceFlowSummary}</div>
                </SettingCard>

                {activeRemote.voice.mic_source === "remote" && activeRemote.voice_protocol === "usb_audio_mic" && (
                  <SettingCard
                    step={4}
                    title={tr("遥控器自带标准 USB 麦克风", "Built-in Standard USB Microphone")}
                    caption={tr(
                      "这只遥控器已作为系统标准 USB 麦克风接入，无需虚拟麦克风驱动，也无需解码。",
                      "This remote exposes a standard OS USB microphone directly — no virtual microphone driver or audio codec needed."
                    )}
                    badge={<StatusPill tone="ok">{tr("免驱可用", "Plug & Play")}</StatusPill>}
                  >
                    <SettingRow
                      bordered={false}
                      title={tr("默认麦克风切换方式", "Microphone Routing Mode")}
                      description={
                        activeRemote.voice.input_routing === "fixed"
                          ? tr(
                              "不改动系统默认麦克风；请在你的语音输入法里直接选好这只遥控器的 USB 麦克风。",
                              "Leaves the system default microphone untouched; pick this remote's USB mic directly in your speech app."
                            )
                          : tr(
                              "平时保持你原来的电脑/外接麦克风不变；按下遥控器语音键说话时自动临时切到遥控器 USB 麦克风，说完自动切回（兼容微信、讯飞、豆包和系统听写）。",
                              "Keeps your normal computer/external mic untouched; temporarily switches to the remote's USB mic while speaking and restores afterwards."
                            )
                      }
                      control={
                        <SegmentedControl
                          compact
                          ariaLabel={tr("麦克风切换方式", "Microphone routing mode")}
                          value={activeRemote.voice.input_routing ?? "auto"}
                          options={[
                            { value: "auto", label: tr("自动临时切换", "Auto Switch") },
                            { value: "fixed", label: tr("已在输入法固定", "Fixed in App") },
                          ]}
                          onChange={(input_routing) => void handleUpdateVoice({ input_routing })}
                        />
                      }
                    />
                  </SettingCard>
                )}

                {activeRemote.voice.mic_source === "remote" && activeRemote.voice_protocol !== "usb_audio_mic" && (() => {
                  const explicitOutput = activeRemote.voice.output_device?.trim() || "";
                  const routeReady = explicitOutput
                    ? (selectedRouteStatus?.ok ??
                      audioOutputDevices.some(
                        (d) =>
                          d.id.toLowerCase() === explicitOutput.toLowerCase() ||
                          d.name.toLowerCase() === explicitOutput.toLowerCase()
                      ))
                    : Boolean(permissions?.virtual_mic_installed);
                  const knownValue = audioOutputDevices.some(
                    (d) => d.id === explicitOutput || d.name === explicitOutput
                  );
                  return (
                  <>
                    <SettingCard
                      step={4}
                      title={tr("遥控器麦克风与增益", "Remote Mic & Gain")}
                      caption={tr(
                        "将遥控器收到的声音自动送入虚拟麦克风或指定的播放端路由",
                        "Route audio from the remote into the virtual microphone or a selected playback device"
                      )}
                      badge={
                        <StatusPill tone={routeReady ? "ok" : "warn"}>
                          {explicitOutput
                            ? routeReady
                              ? tr("所选输出设备已就绪", "Output Device Ready")
                              : tr("所选输出设备未找到", "Output Device Missing")
                            : permissions?.virtual_mic_installed
                              ? tr("虚拟麦克风已就绪", "Virtual Mic Ready")
                              : tr("虚拟麦克风待就绪", "Virtual Mic Pending")}
                        </StatusPill>
                      }
                    >
                      <SettingRow
                        bordered={false}
                        title={tr("语音输出设备（播放端）", "Voice Output Device (Playback)")}
                        description={
                          explicitOutput
                            ? routeReady
                              ? tr(
                                  "当前已指定自定义音频路由，遥控器语音将直接写入该设备。",
                                  "Custom audio route selected — remote voice audio writes directly to this device."
                                )
                              : selectedRouteStatus?.error
                                ? localizeBackendMessage(selectedRouteStatus.error)
                                : tf(
                                    "未找到指定设备「{dev}」，请重新选择或切回默认内置虚拟麦克风。",
                                    'Selected device "{dev}" not found — pick another device or switch back to Auto.',
                                    { dev: explicitOutput }
                                  )
                            : isWin
                              ? permissions?.virtual_mic_installed
                                ? tr(
                                    "自动使用内置 VB-CABLE（www.vb-cable.com 捐赠软件）；也可在右侧改选其他虚拟声卡播放端。",
                                    "Automatically uses bundled VB-CABLE (donationware from www.vb-cable.com), or select another virtual playback device."
                                  )
                                : tr(
                                    "安装包已内置官方原版 VB-CABLE（来自 www.vb-cable.com 捐赠软件），点击下方可一键补装；也可直接改选已安装的虚拟声卡播放端。",
                                    "Official VB-CABLE (donationware from www.vb-cable.com) is bundled — install it below in one click, or pick an existing virtual audio device."
                                  )
                              : tr(
                                  "自动使用本应用内置虚拟麦克风，也可在右侧改选其他 CoreAudio 输出设备。",
                                  "Automatically uses the built-in virtual microphone, or choose another CoreAudio output device."
                                )
                        }
                        control={
                          <select
                            className="rh-select"
                            aria-label={tr("语音输出播放设备", "Voice output playback device")}
                            value={explicitOutput}
                            onChange={(e) => {
                              const nextDev = e.target.value;
                              probeSelectedAudioRoute(nextDev);
                              void handleUpdateVoice({ output_device: nextDev });
                            }}
                          >
                            <option value="">{tr("自动（内置虚拟麦克风）", "Auto (Built-in Virtual Mic)")}</option>
                            {explicitOutput && !knownValue && (
                              <option value={explicitOutput}>
                                {tf("当前配置：{dev}（未检测到）", "Saved: {dev} (not detected)", {
                                  dev: explicitOutput,
                                })}
                              </option>
                            )}
                            {audioOutputDevices.map((dev) => (
                              <option key={dev.id} value={dev.id}>
                                {dev.name}
                                {dev.is_virtual_mic ? tr("（虚拟麦克风）", " (Virtual Mic)") : ""}
                              </option>
                            ))}
                          </select>
                        }
                      />
                      <SettingRow
                        title={tr("虚拟麦克风状态", "Virtual Microphone Status")}
                        description={
                          isWin
                            ? permissions?.virtual_mic_installed
                              ? tr(
                                  "已就绪（由内置 VB-CABLE，www.vb-cable.com 捐赠软件提供）；请在语音输入法中选择「系统默认」或 CABLE Output。",
                                  'Ready (via bundled VB-CABLE, donationware from www.vb-cable.com). Select "System Default" or CABLE Output in your dictation app.'
                                )
                              : tr(
                                  "安装包已内置官方原版 VB-CABLE（来自 www.vb-cable.com 捐赠软件），点击右侧可一键补装并自动保留你原有的默认扬声器与麦克风；如刚安装过请重启一次电脑。",
                                  "Official VB-CABLE (donationware from www.vb-cable.com) is bundled — click to install while preserving your default speaker/mic. Reboot if you just installed it."
                                )
                            : isMac && !permissions?.virtual_mic_installed
                              ? tr(
                                  "系统暂未识别到 10RemoteHub Microphone（macOS 15 冷开机后偶发未注册）。点右侧一键修复将重启音频服务（声音中断 1–2 秒）即可恢复；若仍未出现，请重新运行安装包。",
                                  "10RemoteHub Microphone is not currently registered (can happen after a cold boot on macOS 15). Click Reload to restart the audio service (1–2 s audio pause) and recover."
                                )
                              : tr(
                                  "请在语音输入法中选择「系统默认」或本应用的虚拟麦克风。",
                                  'Select "System Default" or this app\'s virtual microphone in your dictation app.'
                                )
                        }
                        control={
                          <>
                            <StatusPill tone={permissions?.virtual_mic_installed ? "ok" : "neutral"}>
                              {permissions?.virtual_mic_installed
                                ? tr("已就绪", "Ready")
                                : isMac
                                  ? tr("未就绪", "Not Ready")
                                  : tr("待安装", "Not Installed")}
                            </StatusPill>
                            {isMac && !permissions?.virtual_mic_installed && (
                              <button
                                type="button"
                                className="rh-btn is-sm is-primary"
                                disabled={virtualMicBusy}
                                onClick={() => void handleInstallVirtualMic()}
                              >
                                {virtualMicBusy
                                  ? tr("正在修复…", "Reloading…")
                                  : tr("修复虚拟麦克风", "Reload Virtual Mic")}
                              </button>
                            )}
                            {isWin && !permissions?.virtual_mic_installed && (
                              <button
                                type="button"
                                className="rh-btn is-sm is-primary"
                                disabled={virtualMicBusy}
                                onClick={() => void handleInstallVirtualMic()}
                              >
                                {virtualMicBusy
                                  ? tr("正在安装…", "Installing…")
                                  : tr("一键安装内置虚拟麦克风", "Install Bundled Virtual Mic")}
                              </button>
                            )}
                            {isWin && permissions?.virtual_mic_installed && (
                              <button
                                type="button"
                                className="rh-btn is-sm"
                                disabled={vmicChecking}
                                title={tr(
                                  "往 CABLE Input 播一段测试音，看 CABLE Output 能否收到",
                                  "Play a test tone into CABLE Input and verify CABLE Output receives it"
                                )}
                                onClick={() => void handleCheckVirtualMic()}
                              >
                                {vmicChecking ? tr("正在检查…", "Checking…") : tr("检查虚拟声卡", "Test Loopback")}
                              </button>
                            )}
                            {isWin && (
                              <button
                                type="button"
                                className="rh-link-btn"
                                onClick={() => {
                                  void openPermissionSettings("vbcable");
                                  tell(
                                    tr(
                                      "已在浏览器打开 VB-CABLE 官网（www.vb-cable.com，捐赠软件）",
                                      "Opened VB-CABLE website in your browser (www.vb-cable.com, donationware)"
                                    )
                                  );
                                }}
                              >
                                {tr("VB-CABLE 官网", "VB-CABLE Site")}
                              </button>
                            )}
                            <button
                              type="button"
                              className="rh-btn is-sm"
                              onClick={() => {
                                void refresh();
                                tell(tr("已重新检测虚拟麦克风状态", "Re-checked virtual microphone status"));
                              }}
                            >
                              {tr("重新检测", "Re-detect")}
                            </button>
                          </>
                        }
                      />
                      {isWin && (
                        <SettingRow
                          title={tr("录下遥控器的声音（排查用）", "Record Remote Audio Takes (Diagnostics)")}
                          description={tr(
                            "开启后每次用遥控器麦克风说话，会存两份录音：送进虚拟麦克风的声音，和从 CABLE Output 实际录到的声音（也就是输入法能听到的）。只保留最近 5 次、只存在本机，重启 App 后自动关闭。",
                            "When enabled, each dictation saves two local WAV clips: audio sent into CABLE Input and audio captured from CABLE Output. Keeps the latest 5 takes locally and resets on restart."
                          )}
                          control={
                            <>
                              <ToggleSwitch
                                ariaLabel={tr("录下遥控器的声音", "Record remote audio takes")}
                                checked={takeRecording}
                                onChange={(on) =>
                                  void setVoiceTakeRecording(on)
                                    .then((now) => {
                                      setTakeRecording(now);
                                      tell(
                                        now
                                          ? tr(
                                              "已开启：接下来每次说话都会存一份录音",
                                              "Enabled — upcoming voice takes will be saved locally"
                                            )
                                          : tr("已关闭录音", "Take recording disabled")
                                      );
                                    })
                                    .catch((e) => tell(localizeBackendMessage(String(e)), true))
                                }
                              />
                              <button type="button" className="rh-btn is-sm is-quiet" onClick={() => void openVoiceTakesDir()}>
                                {tr("打开录音文件夹", "Open Takes Folder")}
                              </button>
                            </>
                          }
                        />
                      )}
                      <SettingRow
                        title={tr("导出日志（排查用）", "Export Logs (Diagnostics)")}
                        description={tr(
                          "语音有问题时导出一份日志发给开发者，和「通用设置 → 诊断与技术详情」里的是同一份：诊断状态和各日志的末尾，不含录音、输入或识别出的文字。",
                          "Export a sanitized diagnostic log bundle (status and recent log tails — never includes audio, keystrokes, or dictated text)."
                        )}
                        control={
                          <button
                            type="button"
                            className="rh-btn is-sm"
                            onClick={() =>
                              void exportLogs()
                                .then((path) =>
                                  tell(tf("日志已保存到桌面：{path}", "Logs saved to Desktop: {path}", { path }))
                                )
                                .catch((e) => tell(localizeBackendMessage(String(e)), true))
                            }
                          >
                            {tr("导出日志", "Export Logs")}
                          </button>
                        }
                      />
                      <SettingRow
                        title={tr("录一段给开发者", "Record Signals for the Developer")}
                        description={tr(
                          "语音键或某个键没反应时用：照提示按几下遥控器，软件把收到的原始信号连同日志存成一个文件，开发者一次就能看清。",
                          "When the voice key or another key does nothing: press a few keys as prompted and the raw signals are saved with the logs in one file."
                        )}
                        control={
                          <button type="button" className="rh-btn is-sm" onClick={() => setSignalRecordingOpen(true)}>
                            {tr("开始", "Start")}
                          </button>
                        }
                      />
                      <SettingRow
                        title={tr("麦克风切换方式", "Microphone Routing")}
                        description={tr(
                          "自动切换会在说话时临时切到虚拟麦克风并在结束后恢复原设备；若你已在语音软件里固定选择了虚拟麦克风，可选「固定不切换」。",
                          'Auto switches to the virtual mic while speaking and restores afterward; pick "Fixed" if your dictation app already targets the virtual mic directly.'
                        )}
                        control={
                          <SegmentedControl<"auto" | "fixed">
                            compact
                            ariaLabel={tr("虚拟麦克风路由方式", "Virtual mic routing mode")}
                            value={activeRemote.voice.input_routing === "fixed" ? "fixed" : "auto"}
                            options={[
                              { value: "auto", label: tr("自动切换并恢复", "Auto Switch & Restore") },
                              { value: "fixed", label: tr("固定不切换", "Fixed (No Switch)") },
                            ]}
                            onChange={(input_routing) => void handleUpdateVoice({ input_routing })}
                          />
                        }
                      />
                      <SettingRow
                        title={tr("语音增益", "Voice Gain")}
                        description={tr(
                          "若说话音量偏小，可适度调高软件增益（0–24 dB）。",
                          "Boost remote microphone volume in software if input sounds quiet (0–24 dB)."
                        )}
                        control={
                          <div className="rh-gain-control">
                            <input
                              type="range"
                              min={0}
                              max={24}
                              step={1}
                              aria-label={tr("语音增益", "Voice gain")}
                              value={activeRemote.voice.gain_db}
                              onChange={(e) =>
                                void handleUpdateVoice({ gain_db: Number(e.target.value) })
                              }
                            />
                            <span className="rh-gain-val">{activeRemote.voice.gain_db} dB</span>
                          </div>
                        }
                      />
                    </SettingCard>

                    <SettingCard
                      step={5}
                      title={tr("实时音频检测", "Live Audio Monitor")}
                      caption={tr(
                        "按住遥控器语音键说话，观察下方实时电平变化",
                        "Hold the Voice button and speak to watch the live input level below"
                      )}
                      badge={
                        <div style={{ display: "inline-flex", gap: 8, alignItems: "center" }}>
                          {voiceLive && (
                            <button
                              type="button"
                              className="rh-btn is-sm is-danger"
                              onClick={() => {
                                void emergencyStopVoice();
                                tell(
                                  tr(
                                    "已紧急停止当前语音并释放快捷键",
                                    "Emergency-stopped voice session and released hotkey"
                                  )
                                );
                              }}
                            >
                              {tr("紧急结束语音", "Emergency Stop")}
                            </button>
                          )}
                          <StatusPill tone={voiceLive ? "ok" : "neutral"}>
                            {voiceLive ? tr("正在收音", "Recording") : tr("等待语音键", "Idle")}
                          </StatusPill>
                        </div>
                      }
                    >
                      <div className="rh-meter-row">
                        <div
                          className="rh-meter-track"
                          role="progressbar"
                          aria-label={tr("遥控器音频输入电平", "Remote microphone input level")}
                          aria-valuenow={voiceLevel}
                          aria-valuemin={0}
                          aria-valuemax={100}
                        >
                          <div
                            className={`rh-meter-fill ${voiceLive ? "is-live" : ""}`}
                            style={{ width: `${voiceLevel}%` }}
                          />
                        </div>
                        <span className="rh-meter-val">{voiceLevel}%</span>
                      </div>
                      <div className="rh-card-caption">
                        {tr(
                          "电平有变化不代表识别软件已经收到声音；请在识别软件里再确认一次。",
                          "Meter movement confirms the remote is sending audio, but verify your dictation app receives it too."
                        )}
                      </div>
                      <div className="rh-voice-help-row">
                        <label className={`rh-btn is-sm ${wavTesting || voiceLive ? "is-disabled" : ""}`}>
                          {tr("选择 WAV 录音测试…", "Test with WAV Clip…")}
                          <input
                            type="file"
                            accept=".wav,audio/wav,audio/x-wav"
                            style={{ display: "none" }}
                            disabled={wavTesting || voiceLive}
                            onChange={(e) => void handleWavTest(e)}
                          />
                        </label>
                        {wavTesting && (
                          <button
                            type="button"
                            className="rh-btn is-sm is-danger"
                            onClick={() => void stopWavTest().then(() => setWavTesting(false))}
                          >
                            {tr("停止测试", "Stop Test")}
                          </button>
                        )}
                        <span className="rh-card-caption">
                          {wavTesting
                            ? tr("正在把录音送进虚拟麦克风…", "Playing WAV clip into the virtual microphone…")
                            : tr(
                                "不方便说话时，用一段录音验证「虚拟麦克风 → 识别软件」这条通路。",
                                'Test the "Virtual Mic → Dictation App" pipeline with a pre-recorded WAV clip.'
                              )}
                        </span>
                      </div>
                    </SettingCard>
                  </>
                  );
                })()}
              </>
            )}
          </div>
        )}

        {/* PAGE 4: 通用设置 (100% Uniform Horizontal Controls & SettingRows) */}
        {tab === "settings" && (
          <div className="rh-page-scroll">
            <SettingCard
              title={tr("语言与外观", "Language & Appearance")}
              caption={tr(
                "切换主界面、浮窗与系统托盘菜单的显示语言，以及浅色 / 深色外观，修改后立即生效。",
                "Switch the display language for the app, floating HUD, and system tray menu, and the light / dark appearance, immediately."
              )}
            >
              <SettingRow
                title={tr("显示语言", "Display Language")}
                description={
                  languagePref === "auto"
                    ? tf("当前跟随系统语言（{lang}）。", "Following your system language ({lang}).", {
                        lang: locale === "en" ? "English" : "简体中文",
                      })
                    : tr(
                        "已手动固定显示语言，随时可切回跟随系统。",
                        "Language is pinned manually — switch back to Follow System anytime."
                      )
                }
                control={
                  <SegmentedControl<LanguagePref>
                    compact
                    ariaLabel={tr("界面语言", "Display language")}
                    value={languagePref}
                    options={[
                      { value: "auto", label: tr("跟随系统", "System") },
                      { value: "zh-CN", label: "简体中文" },
                      { value: "en", label: "English" },
                    ]}
                    onChange={(v) => void handleLanguageChange(v)}
                  />
                }
              />
              <SettingRow
                title={tr("外观", "Appearance")}
                description={
                  themePref === "auto"
                    ? tf("当前跟随系统（{mode}）。", "Following your system ({mode}).", {
                        mode: theme === "dark" ? tr("深色", "Dark") : tr("浅色", "Light"),
                      })
                    : tr(
                        "已手动固定深浅色，随时可切回跟随系统。",
                        "Appearance is pinned manually — switch back to Follow System anytime."
                      )
                }
                control={
                  <SegmentedControl<ThemePref>
                    compact
                    ariaLabel={tr("外观", "Appearance")}
                    value={themePref}
                    options={[
                      { value: "auto", label: tr("跟随系统", "System") },
                      { value: "light", label: tr("浅色", "Light") },
                      { value: "dark", label: tr("深色", "Dark") },
                    ]}
                    onChange={(v) => void handleThemeChange(v)}
                  />
                }
              />
            </SettingCard>

            {(showReceiverTakeover || btDongles.length > 0 || keyTopUp?.supported || virtualKeyboard?.supported) && (
              <SettingCard
                title={showReceiverTakeover ? tr("接收器与连接模式", "Receiver & Connection") : tr("遥控器连接", "Remote Connections")}
                caption={
                  showReceiverTakeover
                    ? tr(
                        "USB 接收器需要由 App 接管才能读到全部按键和麦克风。安装时插着会自动接管；后插入的在这里开启，卸载时自动还原。",
                        "USB receivers need app takeover to expose every button and the mic. Receivers plugged in during install are taken over automatically; toggle newly plugged ones here (auto-reverts on uninstall)."
                      )
                    : tr(
                        "蓝牙遥控器的补键组件和外接蓝牙棒在这里；按键防冲突自动生效。",
                        "Manage the Bluetooth Key Top-Up helper and external Bluetooth dongles here; key conflict prevention is automatic."
                      )
                }
                badge={
                  showReceiverTakeover ? (
                    <StatusPill tone={receiverTakenOver ? "ok" : "accent"}>
                      {receiverTakenOver ? tr("已接管", "Taken Over") : tr("未接管", "Shared")}
                    </StatusPill>
                  ) : undefined
                }
              >
                {showReceiverTakeover && (
                  <SettingRow
                    bordered={false}
                    title={SETTINGS_COPY.exclusiveTitle}
                    description={SETTINGS_COPY.exclusiveDesc}
                    control={
                      <div style={{ display: "inline-flex", gap: 8, alignItems: "center", flexWrap: "wrap" }}>
                        {usbDetectedDevices.length > 1 && (
                          <select
                            className="rh-select is-sm"
                            aria-label={tr("选择目标 USB 接收器实例", "Choose target USB receiver")}
                            value={effectiveTakeoverDevice?.id ?? ""}
                            onChange={(e) => setSelectedTakeoverDevId(e.target.value)}
                          >
                            {usbDetectedDevices.map((d) => (
                              <option key={d.id} value={d.id}>
                                {localizeDeviceName(d.name)}
                              </option>
                            ))}
                          </select>
                        )}
                        <SegmentedControl
                          compact
                          disabled={exclusiveBusy}
                          ariaLabel={tr("接收器读取模式", "Receiver access mode")}
                          value={receiverTakenOver ? "exclusive" : "shared"}
                          options={[
                            { value: "shared", label: tr("不接管", "System") },
                            { value: "exclusive", label: tr("接管", "Take Over") },
                          ]}
                          onChange={async (mode) => {
                            const target = resolveActiveTakeoverTarget();
                            if (!target) {
                              tell(
                                tr(
                                  "未检测到可切换的 USB 接收器，请先插入遥控器接收器或先添加对应遥控器。",
                                  "No switchable USB receiver detected — plug in your receiver or add the remote first."
                                ),
                                true
                              );
                              return;
                            }
                            setExclusiveBusy(true);
                            try {
                              const msg = await triggerExclusiveTakeover(
                                mode === "exclusive",
                                target.vendor,
                                target.product,
                                target.instanceId
                              );
                              tell(localizeBackendMessage(msg));
                              await refresh();
                            } catch (err) {
                              tell(localizeBackendMessage(String(err)), true);
                            } finally {
                              setExclusiveBusy(false);
                            }
                          }}
                        />
                      </div>
                    }
                  />
                )}

                {btDongles.length > 0 && effectiveBtDongle && (
                  <SettingRow
                    bordered={showReceiverTakeover}
                    title={tr("外接蓝牙接收棒", "External USB Bluetooth Dongle")}
                    description={
                      (isWin
                        ? tf(
                            "已检测到 {n} 个外接蓝牙棒（{label}）：{status}。直连后可在「添加遥控器」里直接连蓝牙遥控器（包括带麦克风的），随时可以恢复原蓝牙驱动。",
                            'Detected {n} external Bluetooth dongle(s) ({label}): {status}. In Direct mode you can pair Bluetooth remotes (including mics) in "Add Remote", and restore the stock driver anytime.',
                            {
                              n: btDongles.length,
                              label: localizeDeviceName(effectiveBtDongle.label),
                              status: effectiveBtDongle.mode
                                ? DONGLE_MODE_COPY[effectiveBtDongle.mode].text
                                : tr("可以直接扫描", "ready to scan"),
                            }
                          )
                        : tf(
                            "已检测到 {n} 个外接蓝牙棒，可在「添加遥控器」中直接扫描配对蓝牙遥控器。",
                            'Detected {n} external Bluetooth dongle(s) — scan and pair remotes in "Add Remote".',
                            { n: btDongles.length }
                          )) +
                      (dongleNote
                        ? ` [${dongleNote.isError ? tr("切换失败：", "Switch failed: ") : ""}${dongleNote.text}]`
                        : "")
                    }
                    control={
                      <div style={{ display: "inline-flex", gap: 6, alignItems: "center", flexWrap: "wrap" }}>
                        {isWin && btDongles.length > 1 && (
                          <select
                            className="rh-select is-sm"
                            aria-label={tr("选择目标外接蓝牙棒", "Choose external Bluetooth dongle")}
                            value={
                              selectedBtDongleKey ||
                              btDongleKey(effectiveBtDongle, Math.max(0, btDongles.indexOf(effectiveBtDongle)))
                            }
                            onChange={(e) => setSelectedBtDongleKey(e.target.value)}
                          >
                            {btDongles.map((d, idx) => (
                              <option key={btDongleKey(d, idx)} value={btDongleKey(d, idx)}>
                                {localizeDeviceName(d.label)}
                              </option>
                            ))}
                          </select>
                        )}
                        {isWin && (
                          <>
                            {effectiveBtDongle.mode !== "direct" && (
                              <button
                                type="button"
                                className="rh-btn is-sm is-primary"
                                disabled={exclusiveBusy}
                                onClick={async () => {
                                  const d = effectiveBtDongle;
                                  setExclusiveBusy(true);
                                  setDongleNote(null);
                                  try {
                                    const msg = localizeBackendMessage(
                                      await triggerExclusiveTakeover(
                                        true,
                                        d.vendor,
                                        d.product,
                                        d.instance_id ?? null
                                      )
                                    );
                                    tell(msg);
                                    setDongleNote({
                                      text: msg || tr("已切换为直连", "Switched to Direct mode"),
                                      isError: false,
                                    });
                                    await refresh();
                                  } catch (err) {
                                    const msg = localizeBackendMessage(String(err));
                                    tell(msg, true);
                                    setDongleNote({ text: msg, isError: true });
                                  } finally {
                                    setExclusiveBusy(false);
                                  }
                                }}
                              >
                                {tr("切换蓝牙棒为直连", "Switch Dongle to Direct")}
                              </button>
                            )}
                            {!dongleNeedsSwitch(effectiveBtDongle.mode) && (
                              <button
                                type="button"
                                className="rh-btn is-sm"
                                disabled={exclusiveBusy}
                                onClick={async () => {
                                  const d = effectiveBtDongle;
                                  setExclusiveBusy(true);
                                  try {
                                    setDongleNote(null);
                                    const msg = localizeBackendMessage(
                                      await triggerExclusiveTakeover(
                                        false,
                                        d.vendor,
                                        d.product,
                                        d.instance_id ?? null
                                      )
                                    );
                                    tell(msg);
                                    setDongleNote({
                                      text: msg || tr("已恢复原蓝牙驱动", "Restored stock Bluetooth driver"),
                                      isError: false,
                                    });
                                    await refresh();
                                  } catch (err) {
                                    const msg = localizeBackendMessage(String(err));
                                    tell(msg, true);
                                    setDongleNote({ text: msg, isError: true });
                                  } finally {
                                    setExclusiveBusy(false);
                                  }
                                }}
                              >
                                {tr("恢复原蓝牙驱动", "Restore Stock Driver")}
                              </button>
                            )}
                          </>
                        )}
                        <StatusPill
                          tone={
                            effectiveBtDongle.mode === "direct" || !effectiveBtDongle.mode
                              ? "ok"
                              : dongleNeedsSwitch(effectiveBtDongle.mode)
                                ? "accent"
                                : "neutral"
                          }
                        >
                          {effectiveBtDongle.mode
                            ? DONGLE_MODE_COPY[effectiveBtDongle.mode].pill
                            : tr("已发现", "Detected")}
                        </StatusPill>
                      </div>
                    }
                  />
                )}

                {keyTopUp?.supported && (
                  <SettingRow
                    title={tr("补键组件", "Bluetooth Key Top-Up")}
                    description={
                      isMac
                        ? tr(
                            "谷歌遥控器（含各种兼容款）等部分蓝牙遥控器，按键会被 macOS 丢掉，只有个别键有反应。装一次补键组件（系统描述文件，只打开蓝牙日志）就能补回，这台 Mac 上的遥控器共用；用不到可以不装，也可随时移除。",
                            "Some Bluetooth remotes (such as Google TV remotes and clones) have keys dropped by macOS. Installing this helper profile once recovers the dropped keys for all remotes on this Mac; optional and removable anytime."
                          )
                        : tr(
                            "谷歌遥控器（含各种兼容款）等部分蓝牙遥控器，返回、音量等键会被 Windows 丢掉，有的连方向键也收不到、只剩语音键有反应。装一次补键组件（需要管理员授权的后台服务，只读取正在使用的遥控器）就能补回，这台电脑上的遥控器共用；用不到可以不装，也可随时移除。",
                            "Some Bluetooth remotes (such as Google TV remotes and clones) lose Back, Volume, or D-pad keys on Windows. Installing this background service once recovers them for all remotes on this PC; optional and removable anytime."
                          ) +
                          (keyTopUp.installed && keyTopUp.restart_needed
                            ? tr(
                                " 已装好，还差重启一次电脑才生效：请点「开始 → 电源 → 重启」（关机再开机不算）。",
                                ' Installed — reboot once to take effect via "Start → Power → Restart" (Shut Down does not reset the driver stack).'
                              )
                            : "")
                    }
                    control={
                      <>
                        <StatusPill
                          tone={!keyTopUp.installed ? "neutral" : keyTopUp.restart_needed ? "accent" : "ok"}
                        >
                          {!keyTopUp.installed
                            ? tr("未安装", "Not Installed")
                            : keyTopUp.restart_needed
                              ? tr("待重启", "Restart Needed")
                              : tr("已生效", "Active")}
                        </StatusPill>
                        {!keyTopUp.installed && (
                          <button
                            type="button"
                            className="rh-btn is-sm"
                            onClick={() =>
                              void installKeyTopUp()
                                .then((h) => {
                                  tell(localizeBackendMessage(h));
                                  void keyTopUpStatus().then(setKeyTopUp);
                                })
                                .catch((e) => tell(localizeBackendMessage(String(e)), true))
                            }
                          >
                            {tr("一键安装", "Install")}
                          </button>
                        )}
                        {keyTopUp.installed && (
                          <button
                            type="button"
                            className="rh-btn is-sm is-quiet"
                            onClick={() =>
                              void uninstallKeyTopUp()
                                .then((h) => {
                                  tell(localizeBackendMessage(h));
                                  void keyTopUpStatus().then(setKeyTopUp);
                                })
                                .catch((e) => tell(localizeBackendMessage(String(e)), true))
                            }
                          >
                            {tr("移除", "Remove")}
                          </button>
                        )}
                        <button
                          type="button"
                          className="rh-btn is-sm is-quiet"
                          onClick={() => void keyTopUpStatus().then(setKeyTopUp)}
                        >
                          {tr("重新检测", "Re-detect")}
                        </button>
                      </>
                    }
                  />
                )}

                {virtualKeyboard?.supported && (
                  <SettingRow
                    title={tr("虚拟键盘驱动", "Virtual Keyboard Driver")}
                    description={tr(
                      "安装时自动配好（基于开源 WinUHid 用户态驱动，免重启、支持安全启动），统一以真实硬件键盘方式发送全部语音快捷键与遥控器按键，直接兼容微信、讯飞、豆包语音输入法（长按右 Alt）及管理员权限窗口；随时可移除，移除后自动退回系统普通按键模式。",
                      "Installed automatically with setup via open-source WinUHid UMDF driver (no reboot, Secure Boot compatible). Sends all voice hotkeys and remote shortcuts as real hardware keyboard input so WeType, iFlytek, Doubao (Right Alt), and elevated admin windows all work uniformly; removable anytime."
                    )}
                    control={
                      <>
                        <StatusPill
                          tone={
                            virtualKeyboard.ready
                              ? "ok"
                              : virtualKeyboard.driver_installed
                                ? "accent"
                                : "neutral"
                          }
                        >
                          {virtualKeyboard.ready
                            ? tr("已生效", "Active")
                            : virtualKeyboard.driver_installed
                              ? tr("未启动", "Stopped")
                              : virtualKeyboard.package_present
                                ? tr("未安装", "Not Installed")
                                : tr("未内置驱动", "Driver Missing")}
                        </StatusPill>
                        {!virtualKeyboard.ready && virtualKeyboard.package_present && (
                          <button
                            type="button"
                            className="rh-btn is-sm"
                            disabled={virtualKeyboardBusy}
                            onClick={() => {
                              setVirtualKeyboardBusy(true);
                              void installVirtualKeyboard()
                                .then((msg) => {
                                  tell(localizeBackendMessage(msg));
                                  return virtualKeyboardStatus().then(setVirtualKeyboard);
                                })
                                .catch((e) => tell(localizeBackendMessage(String(e)), true))
                                .finally(() => setVirtualKeyboardBusy(false));
                            }}
                          >
                            {virtualKeyboardBusy
                              ? tr("安装中…", "Installing…")
                              : tr("一键安装", "Install")}
                          </button>
                        )}
                        {(virtualKeyboard.ready || virtualKeyboard.driver_installed) && (
                          <button
                            type="button"
                            className="rh-btn is-sm is-quiet"
                            disabled={virtualKeyboardBusy}
                            onClick={() => {
                              setVirtualKeyboardBusy(true);
                              void uninstallVirtualKeyboard()
                                .then((msg) => {
                                  tell(localizeBackendMessage(msg));
                                  return virtualKeyboardStatus().then(setVirtualKeyboard);
                                })
                                .catch((e) => tell(localizeBackendMessage(String(e)), true))
                                .finally(() => setVirtualKeyboardBusy(false));
                            }}
                          >
                            {tr("移除", "Remove")}
                          </button>
                        )}
                        <button
                          type="button"
                          className="rh-btn is-sm is-quiet"
                          disabled={virtualKeyboardBusy}
                          onClick={() => void virtualKeyboardStatus().then(setVirtualKeyboard)}
                        >
                          {tr("重新检测", "Re-detect")}
                        </button>
                      </>
                    }
                  />
                )}
              </SettingCard>
            )}

            {permissions && isMac && (
              <SettingCard title={SETTINGS_COPY.installHealthTitle} caption={ONBOARDING_COPY.macPermTip}>
                {isMac && (
                  <>
                    <SettingRow
                      bordered={false}
                      title={tr("辅助功能权限", "Accessibility Permission")}
                      description={tr(
                        "用于替你执行快捷键、切换应用与输入文本。",
                        "Required to trigger shortcuts, switch apps, and type text."
                      )}
                      control={
                        <>
                          <StatusPill tone={permissions.accessibility_granted ? "ok" : "bad"}>
                            {permissions.accessibility_granted
                              ? tr("已授权", "Granted")
                              : tr("未授权", "Not Granted")}
                          </StatusPill>
                          {!permissions.accessibility_granted && (
                            <button
                              type="button"
                              className="rh-btn is-sm"
                              title={tr(
                                "清除旧版本失效的辅助功能记录并重新添加当前版本",
                                "Reset stale Accessibility entry from an older build and re-add this version"
                              )}
                              onClick={() => void handleOpenPermission("reset_accessibility")}
                            >
                              {tr("已勾选仍未生效？", "Enabled but not working?")}
                            </button>
                          )}
                          <button
                            type="button"
                            className="rh-btn is-sm"
                            onClick={() => void handleOpenPermission("accessibility")}
                          >
                            {tr("前往授权", "Grant")}
                          </button>
                        </>
                      }
                    />

                    <SettingRow
                      title={tr("输入监控权限", "Input Monitoring Permission")}
                      description={tr(
                        "用于读取通用 USB 与蓝牙遥控器的按键信号（授权后若系统提示重启请允许）。",
                        "Required to read button presses from standard USB and Bluetooth remotes (allow restart if prompted)."
                      )}
                      control={
                        <>
                          <StatusPill tone={permissions.input_monitoring_granted ? "ok" : "bad"}>
                            {permissions.input_monitoring_granted
                              ? tr("已授权", "Granted")
                              : tr("未授权", "Not Granted")}
                          </StatusPill>
                          {!permissions.input_monitoring_granted && (
                            <button
                              type="button"
                              className="rh-btn is-sm"
                              title={tr(
                                "清除旧版本失效的输入监控记录并重新添加当前版本",
                                "Reset stale Input Monitoring entry from an older build and re-add this version"
                              )}
                              onClick={() => void handleOpenPermission("reset_input_monitoring")}
                            >
                              {tr("已勾选仍未生效？", "Enabled but not working?")}
                            </button>
                          )}
                          <button
                            type="button"
                            className="rh-btn is-sm"
                            onClick={() => void handleOpenPermission("input_monitoring")}
                          >
                            {tr("前往授权", "Grant")}
                          </button>
                          <button
                            type="button"
                            className="rh-btn is-sm is-quiet"
                            title={tr(
                              "在访达中定位当前运行的 10RemoteHub，便于手动拖入系统设置",
                              "Reveal the running 10RemoteHub app in Finder so you can drag it into System Settings"
                            )}
                            onClick={() => void handleOpenPermission("reveal_app")}
                          >
                            {tr("在访达中显示", "Reveal in Finder")}
                          </button>
                        </>
                      }
                    />
                  </>
                )}
              </SettingCard>
            )}

            <SettingCard
              title={tr("启动与默认行为", "Startup & Behavior")}
              caption={tr(
                "控制登录自启、语音状态浮窗、前台自动切层与上手引导，修改后立即生效。",
                "Control launch at login, floating overlays, automatic app layers, and setup guide — applies immediately."
              )}
            >
              <SettingRow
                bordered={false}
                title={tr("快速上手引导与按键实测", "Quick Setup Guide & Key Test")}
                description={tr(
                  "随时重新打开分步上手向导，检查本机准备状态并实测遥控器按键通路。",
                  "Reopen the step-by-step setup guide anytime to check prerequisites and verify remote key input."
                )}
                control={
                  <button
                    type="button"
                    className="rh-btn is-sm"
                    onClick={() => {
                      setOnboardingInitialStep(0);
                      setOnboardingMacPermissionOnly(false);
                      setOnboardingOpen(true);
                    }}
                  >
                    {tr("打开上手引导", "Open Setup Guide")}
                  </button>
                }
              />

              <SettingRow
                title={SETTINGS_COPY.autostartTitle}
                description={SETTINGS_COPY.autostartDesc}
                control={
                  <ToggleSwitch
                    checked={autostart}
                    ariaLabel={SETTINGS_COPY.autostartTitle}
                    onChange={async (checked) => {
                      setAutostartState(checked);
                      try {
                        await setAutostart(checked);
                        tell(
                          checked
                            ? tr("已开启登录后自动启动", "Launch at login enabled")
                            : tr("已关闭登录后自动启动", "Launch at login disabled")
                        );
                      } catch (err) {
                        setAutostartState(!checked);
                        tell(localizeBackendMessage(String(err)), true);
                      }
                    }}
                  />
                }
              />

              <SettingRow
                title={SETTINGS_COPY.lowMemTitle}
                description={
                  configLoadError
                    ? tr(
                        "当前配置文件处于损坏只读保护状态，请先备份恢复原配置后再修改界面设置。",
                        "Config is in read-only recovery mode — back up and reset before changing UI settings."
                      )
                    : SETTINGS_COPY.lowMemDesc
                }
                control={
                  <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
                    <button
                      type="button"
                      className="rh-btn is-sm"
                      onClick={async () => {
                        try {
                          const ok = await releaseWebviewMemory();
                          if (!ok) {
                            tell(
                              tr(
                                "正在下载更新包，下载完成后即可释放界面内存。",
                                "Update download in progress; UI memory can be released once it finishes."
                              )
                            );
                          }
                        } catch (err) {
                          tell(localizeBackendMessage(String(err)), true);
                        }
                      }}
                    >
                      {tr("立即释放界面", "Release UI Now")}
                    </button>
                    <ToggleSwitch
                      checked={library?.settings?.release_webview_on_close !== false}
                      disabled={Boolean(configLoadError)}
                      ariaLabel={SETTINGS_COPY.lowMemTitle}
                      onChange={async (checked) => {
                        try {
                          await setReleaseWebviewOnClose(checked);
                          setLibrary((prev) =>
                            prev
                              ? {
                                  ...prev,
                                  settings: {
                                    ...(prev.settings ?? {}),
                                    release_webview_on_close: checked,
                                  },
                                }
                              : prev
                          );
                          tell(
                            checked
                              ? tr(
                                  "已开启省内存模式：关闭窗口时自动释放界面内存",
                                  "Low-memory mode enabled: UI memory will be released when window closes"
                                )
                              : tr(
                                  "已关闭省内存模式：关闭窗口仅隐藏以便秒开",
                                  "Low-memory mode disabled: closing window hides it for instant reopen"
                                )
                          );
                        } catch (err) {
                          tell(
                            tf("保存失败：{err}", "Save failed: {err}", {
                              err: localizeBackendMessage(String(err)),
                            }),
                            true
                          );
                        }
                      }}
                    />
                  </div>
                }
              />

              <SettingRow
                title={SETTINGS_COPY.voiceHudTitle}
                description={
                  configLoadError
                    ? tr(
                        "当前配置文件处于损坏只读保护状态，请先备份恢复原配置后再修改界面设置。",
                        "Config is in read-only recovery mode — back up and reset before changing UI settings."
                      )
                    : SETTINGS_COPY.voiceHudDesc
                }
                control={
                  <ToggleSwitch
                    checked={library?.settings?.show_voice_hud !== false}
                    disabled={Boolean(configLoadError)}
                    ariaLabel={SETTINGS_COPY.voiceHudTitle}
                    onChange={async (checked) => {
                      try {
                        await setVoiceHudEnabled(checked);
                        setLibrary((prev) =>
                          prev
                            ? {
                                ...prev,
                                settings: { ...(prev.settings ?? {}), show_voice_hud: checked },
                              }
                            : prev
                        );
                        tell(
                          checked
                            ? tr("已开启语音输入状态浮窗", "Voice status floating HUD enabled")
                            : tr("已关闭语音输入状态浮窗", "Voice status floating HUD disabled")
                        );
                      } catch (err) {
                        tell(
                          tf("保存失败：{err}", "Save failed: {err}", {
                            err: localizeBackendMessage(String(err)),
                          }),
                          true
                        );
                      }
                    }}
                  />
                }
              />

              <SettingRow
                title={tr("九键浮层位置", "T9 Overlay Position")}
                description={tr(
                  "默认显示在正在输入的光标下方；读不到输入框时放到所选角落。",
                  "Appears below the active text caret by default; falls back to the selected corner when caret position is unavailable."
                )}
                control={
                  <div style={{ display: "inline-flex", gap: 6 }}>
                    <select
                      className="rh-select is-sm"
                      aria-label={tr("九键浮层位置", "T9 overlay position")}
                      value={String(overlayPref("nine_position", "input"))}
                      onChange={(e) => void updateOverlayPref("nine_position", e.target.value)}
                    >
                      {getOverlayPositions().map(([v, label]) => (
                        <option key={v} value={v}>
                          {label}
                        </option>
                      ))}
                    </select>
                    <select
                      className="rh-select is-sm"
                      aria-label={tr("九键浮层备用角落", "T9 fallback corner")}
                      value={String(overlayPref("nine_fallback", "bottom_right"))}
                      onChange={(e) => void updateOverlayPref("nine_fallback", e.target.value)}
                    >
                      {getOverlayPositions().slice(1).map(([v, label]) => (
                        <option key={v} value={v}>
                          {tf("备用：{label}", "Fallback: {label}", { label })}
                        </option>
                      ))}
                    </select>
                  </div>
                }
              />

              <SettingRow
                title={tr("精简候选条", "Compact Candidate Bar")}
                description={tr(
                  "九键浮层只显示一行候选字，占用更少屏幕。",
                  "Show a single compact row of candidates in the T9 overlay."
                )}
                control={
                  <ToggleSwitch
                    checked={overlayPref("nine_compact", false) === true}
                    ariaLabel={tr("精简候选条", "Compact candidate bar")}
                    onChange={(checked) => void updateOverlayPref("nine_compact", checked)}
                  />
                }
              />

              <SettingRow
                title={tr("语音浮层位置", "Voice HUD Position")}
                description={tr(
                  "录音状态默认固定在屏幕右上角。",
                  "Recording status pill is pinned to the top-right corner by default."
                )}
                control={
                  <select
                    className="rh-select is-sm"
                    aria-label={tr("语音浮层位置", "Voice HUD position")}
                    value={String(overlayPref("voice_position", "top_right"))}
                    onChange={(e) => void updateOverlayPref("voice_position", e.target.value)}
                  >
                    {getOverlayPositions().map(([v, label]) => (
                      <option key={v} value={v}>
                        {label}
                      </option>
                    ))}
                  </select>
                }
              />

              <SettingRow
                title={tr("浮层底板不透明度", "Overlay Opacity")}
                description={tr(
                  "九键、语音等浮层的底板透明程度（65%–100%）。",
                  "Background opacity for T9, voice, and grid floating overlays (65%–100%)."
                )}
                control={
                  <div style={{ display: "inline-flex", gap: 8, alignItems: "center" }}>
                    <input
                      type="range"
                      min={65}
                      max={100}
                      step={1}
                      aria-label={tr("浮层底板不透明度", "Overlay opacity")}
                      defaultValue={Number(overlayPref("opacity", 88))}
                      key={String(overlayPref("opacity", 88))}
                      onPointerUp={(e) => void updateOverlayPref("opacity", Number(e.currentTarget.value))}
                      onKeyUp={(e) => void updateOverlayPref("opacity", Number(e.currentTarget.value))}
                    />
                    <span className="rh-card-caption">{String(overlayPref("opacity", 88))}%</span>
                  </div>
                }
              />

              {activeRemote && (
                <SettingRow
                  title={SETTINGS_COPY.appLayersTitle}
                  description={SETTINGS_COPY.appLayersDesc}
                  control={
                    <ToggleSwitch
                      checked={activeRemote.voice.app_layers_enabled}
                      ariaLabel={SETTINGS_COPY.appLayersTitle}
                      onChange={(enabled) =>
                        void handleUpdateVoice({ app_layers_enabled: enabled })
                      }
                    />
                  }
                />
              )}
            </SettingCard>

            <ChatFocusCard
              onTell={tell}
              onSyncVoiceAutoFocus={(auto_focus) => {
                if (activeRemote) {
                  void handleUpdateVoice({ auto_focus });
                }
              }}
            />

            <SettingCard
              title={SETTINGS_COPY.updateTitle}
              caption={SETTINGS_COPY.updateCaption}
              badge={
                // The version stays visible; the check result goes into the row below.
                <StatusPill tone={updateCheck?.available ? "accent" : "neutral"}>
                  v{updateSettings?.current_version ?? "1.0.0"}
                </StatusPill>
              }
            >
              <SettingRow
                bordered={false}
                title={tf("当前版本：10RemoteHub {ver}", "Current Version: 10RemoteHub {ver}", {
                  ver: updateSettings?.current_version ?? "1.0.0",
                })}
                description={
                  updateCheck?.available && updateCheck.release
                    ? tf(
                        "发现新版本 v{ver}，点击右侧即可自动备份原配置并下载升级。",
                        "New version v{ver} is available — click to back up your config and upgrade.",
                        { ver: updateCheck.release.version }
                      )
                    : updateCheck
                      ? tr("已是最新版本。", "You're already on the latest version.")
                      : tr(
                          "检查官方发布页或自定义更新源是否有新版本。",
                          "Check GitHub Releases or your custom update feed for new versions."
                        )
                }
                control={
                  <>
                    {updateCheck?.available && updateCheck.release && (
                      <button
                        type="button"
                        className="rh-btn is-sm is-primary"
                        onClick={() => setUpdateModalOpen(true)}
                      >
                        {tr("下载并升级", "Download & Upgrade")}
                      </button>
                    )}
                    <button
                      type="button"
                      className="rh-btn is-sm"
                      disabled={updateChecking}
                      onClick={() => void handleCheckForUpdate(true)}
                    >
                      {updateChecking ? tr("正在检查…", "Checking…") : SETTINGS_COPY.updateCheckButton}
                    </button>
                  </>
                }
              />

              <SettingRow
                title={SETTINGS_COPY.updateAutoCheckTitle}
                description={
                  configLoadError
                    ? tr(
                        "当前配置文件处于损坏只读保护状态，请先备份恢复原配置后再修改更新设置。",
                        "Config is in read-only recovery mode — back up and reset before changing update settings."
                      )
                    : SETTINGS_COPY.updateAutoCheckDesc
                }
                control={
                  <ToggleSwitch
                    checked={updateSettings?.auto_check ?? true}
                    disabled={Boolean(configLoadError)}
                    ariaLabel={SETTINGS_COPY.updateAutoCheckTitle}
                    onChange={async (checked) => {
                      try {
                        const updated = await setUpdateSettings({ autoCheck: checked });
                        setUpdateSettingsState(updated);
                        tell(
                          checked
                            ? tr("已开启启动时自动检查更新", "Automatic update checks enabled")
                            : tr("已关闭启动时自动检查更新", "Automatic update checks disabled")
                        );
                      } catch (err) {
                        tell(
                          tf("保存失败：{err}", "Save failed: {err}", {
                            err: localizeBackendMessage(String(err)),
                          }),
                          true
                        );
                      }
                    }}
                  />
                }
              />

              <Disclosure
                label={tr("更新源与升级前自动备份", "Update Source & Pre-Upgrade Backups")}
                open={updateSourceOpen}
                onToggle={() => setUpdateSourceOpen((v) => !v)}
              >
                <div className="rh-field-stack">
                  <label className="rh-field-label" htmlFor="rh-update-feed">
                    {tr(
                      "自定义更新源地址（HTTPS，留空使用官方发布页）",
                      "Custom Update Feed URL (HTTPS; leave blank for official GitHub Releases)"
                    )}
                  </label>
                  <div style={{ display: "flex", gap: 8 }}>
                    <input
                      id="rh-update-feed"
                      className="rh-input is-sm"
                      type="url"
                      disabled={Boolean(configLoadError)}
                      placeholder={updateSettings?.default_feed_url ?? "https://..."}
                      value={updateFeedDraft}
                      onChange={(e) => setUpdateFeedDraft(e.target.value)}
                    />
                    <button
                      type="button"
                      className="rh-btn is-sm"
                      disabled={Boolean(configLoadError)}
                      onClick={async () => {
                        try {
                          const updated = await setUpdateSettings({
                            feedUrl: updateFeedDraft.trim(),
                            skippedVersion: "",
                          });
                          setUpdateSettingsState(updated);
                          setUpdateFeedDraft(updated.feed_url);
                          tell(
                            updated.feed_url
                              ? tr("已保存自定义更新源地址", "Saved custom update feed URL")
                              : tr("已恢复默认官方更新源", "Restored official update source")
                          );
                        } catch (err) {
                          tell(
                            tf("保存失败：{err}", "Save failed: {err}", {
                              err: localizeBackendMessage(String(err)),
                            }),
                            true
                          );
                        }
                      }}
                    >
                      {tr("保存地址", "Save URL")}
                    </button>
                    {updateSettings?.feed_url && (
                      <button
                        type="button"
                        className="rh-btn is-sm is-quiet"
                        disabled={Boolean(configLoadError)}
                        onClick={async () => {
                          try {
                            const updated = await setUpdateSettings({
                              feedUrl: "",
                              skippedVersion: "",
                            });
                            setUpdateSettingsState(updated);
                            setUpdateFeedDraft("");
                            tell(tr("已恢复默认官方更新源", "Restored official update source"));
                          } catch (err) {
                            tell(
                              tf("恢复失败：{err}", "Restore failed: {err}", {
                                err: localizeBackendMessage(String(err)),
                              }),
                              true
                            );
                          }
                        }}
                      >
                        {tr("恢复默认", "Reset")}
                      </button>
                    )}
                  </div>
                </div>

                <div className="rh-field-inline">
                  <span className="rh-card-caption">
                    {tr(
                      "升级前自动备份保存位置（保留最近 10 份）",
                      "Pre-upgrade automatic backups folder (keeps the latest 10)"
                    )}
                  </span>
                  <button
                    type="button"
                    className="rh-link-btn"
                    onClick={() => void openBackupsFolder()}
                  >
                    {tr("打开备份目录", "Open Backups Folder")}
                  </button>
                </div>
              </Disclosure>
            </SettingCard>

            <SettingCard title={SETTINGS_COPY.backupTitle} caption={SETTINGS_COPY.backupCaption}>
              <SettingRow
                bordered={false}
                title={tr("导出完整配置备份", "Export Full Backup")}
                description={tr(
                  "保存全部遥控器的设置、照片、语音配置以及每颗按键的原始报文，升级前建议留一份。",
                  "Save all remotes, photos, voice settings, and raw key packets into a single JSON file."
                )}
                control={
                  <button
                    type="button"
                    className="rh-btn"
                    disabled={!library || Boolean(configLoadError)}
                    onClick={() => void handleExportBackup("all")}
                  >
                    {SETTINGS_COPY.backupExportAllButton}
                  </button>
                }
              />
              <SettingRow
                title={tr("导入备份恢复配置", "Import & Restore Backup")}
                description={tr(
                  "支持完整备份文件、旧版配置文件或单方案导出文件；重装或清空后也可直接恢复。",
                  "Supports full backups, legacy configs, and single profiles — restore cleanly after reinstalling."
                )}
                control={
                  <button
                    type="button"
                    className="rh-btn"
                    onClick={() => void handleOpenImportBackup()}
                  >
                    {SETTINGS_COPY.backupImportButton}
                  </button>
                }
              />
            </SettingCard>

            <SettingCard title={SETTINGS_COPY.diagnosticsTitle} caption={SETTINGS_COPY.diagnosticsHint}>
              <SettingRow
                bordered={false}
                title={tr("一键复制脱敏诊断", "Copy Sanitized Diagnostics")}
                description={tr(
                  "遇到设备识别或语音异常时，复制诊断信息发给 AI 即可快速定位。",
                  "Copy a sanitized hardware/runtime report to paste into an AI assistant for quick troubleshooting."
                )}
                control={
                  <button
                    type="button"
                    className="rh-btn"
                    onClick={() => void handleCopyDiagnostics()}
                  >
                    {SETTINGS_COPY.diagnosticsButton}
                  </button>
                }
              />

              <SettingRow
                title={tr("诊断日志", "Diagnostic Logs")}
                description={tr(
                  "出问题时导出一份日志发给开发者：诊断状态和各日志的末尾，不含录音、输入或识别出的文字。",
                  "Export a diagnostic log file for developers (status + recent log tails; never contains audio or typed text)."
                )}
                control={
                  <>
                    <button
                      type="button"
                      className="rh-btn is-sm"
                      onClick={() =>
                        void exportLogs()
                          .then((path) =>
                            tell(tf("日志已保存到桌面：{path}", "Logs saved to Desktop: {path}", { path }))
                          )
                          .catch((e) => tell(localizeBackendMessage(String(e)), true))
                      }
                    >
                      {tr("导出日志", "Export Logs")}
                    </button>
                    <button type="button" className="rh-btn is-sm" onClick={() => setSignalRecordingOpen(true)}>
                      {tr("录一段给开发者", "Record Signals")}
                    </button>
                    <button type="button" className="rh-btn is-sm is-quiet" onClick={() => void openLogsDir()}>
                      {tr("打开日志位置", "Open Logs Folder")}
                    </button>
                  </>
                }
              />

              <Disclosure
                label={tr("查看底层连接详情", "Inspect Low-Level Connection Details")}
                open={techOpen}
                onToggle={() => setTechOpen((v) => !v)}
              >
                {status && (
                  <div className="rh-field-inline">
                    <span className="rh-card-caption">{tr("当前信号来源", "Active Signal Source")}</span>
                    <code className="rh-mono">{status.source_id}</code>
                  </div>
                )}
                {diagPreview && <pre className="rh-diag-pre">{diagPreview}</pre>}
              </Disclosure>
            </SettingCard>
          </div>
        )}

        {floatFeedback && (
          <div
            key={floatFeedback.id}
            className={`rh-feedback-float ${floatFeedback.isError ? "is-error" : ""}`}
            role="status"
            onClick={() => setFloatFeedback(null)}
          >
            <span>{floatFeedback.text}</span>
            {floatFeedback.action && (
              <button
                type="button"
                className="rh-link-btn"
                onClick={(e) => {
                  e.stopPropagation();
                  floatFeedback.action?.onClick();
                }}
              >
                {floatFeedback.action.label}
              </button>
            )}
          </div>
        )}

        {/* Bottom Truthful Feedback Bar + 1-Step Undo (0.3.2 signature polish) */}
        <footer
          className={`rh-feedback-bar ${feedback.isError ? "is-error" : ""}`}
          role="status"
          aria-live="polite"
        >
          <span
            className="rh-feedback-msg"
            title={feedback.text || undefined}
          >
            {feedback.text || (tab === "mapping" ? STATUS_COPY.mappingIdleHint : "")}
          </span>
          {(feedback.action || undoSnapshot) && (
            <span className="rh-feedback-actions">
              {feedback.action && (
                <button
                  type="button"
                  className="rh-link-btn"
                  onClick={feedback.action.onClick}
                >
                  {feedback.action.label}
                </button>
              )}
              {undoSnapshot && (
                <button type="button" className="rh-link-btn" onClick={() => void handleUndo()}>
                  {tr("撤销上一步", "Undo")}
                </button>
              )}
            </span>
          )}
        </footer>
      </main>
    </div>
  );
}
