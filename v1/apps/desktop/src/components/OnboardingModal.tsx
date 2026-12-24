/**
 * Platform-tailored first-run & setup checklist wizard:
 * - macOS: Permissions (Accessibility + Input Monitoring, live 1.5s polling & upgrade re-toggle tip)
 *          -> Add/Import Remote -> Live Physical Key Verification (animated pulse orb) -> Voice tip & Finish.
 * - Windows: Add/Import Remote -> Receiver Mode & Optional VB-CABLE (explicitly noting computer mic skips it)
 *            -> Live Physical Key Verification -> Voice tip & Finish.
 */

import { useEffect, useState } from "react";
import { ONBOARDING_COPY } from "../copy";
import { useI18n } from "../i18n";
import { localizeDeviceName, localizeHealthHint } from "../i18n/backend";
import type {
  DetectedDevice,
  PermissionsSnapshot,
  RemoteData,
  SourceStatus,
  UsbReceiverState,
} from "../types";
import { StatusPill } from "./Primitives";

export interface VerifiedKeySignal {
  name: string;
  seq: number;
}

export interface OnboardingReadiness {
  /** 0-based index of the first incomplete step, or `null` when every required setup step is satisfied. */
  firstPendingStep: number | null;
  /** Number of unmet setup prerequisites (used by the sidebar reminder badge). */
  pendingCount: number;
  /** True ONLY when every platform prerequisite (including remote mic / voice channel when selected) is ready. */
  complete: boolean;
}

/** Only dedicated `0416:0602` / `0416:0601` 2.4G receivers use Windows WinUSB takeover (`MI_01`/`MI_03`/`MI_04`). */
export function isTakeoverUsbPair(vendor: number, product: number): boolean {
  return vendor === 0x0416 && (product === 0x0602 || product === 0x0601);
}

function remoteUsesTakeoverReceiver(remote: RemoteData | null | undefined): boolean {
  return Boolean(
    remote?.connections?.some(
      (c) => c.transport === "USB" && isTakeoverUsbPair(c.vendor, c.product)
    )
  );
}

/**
 * The Windows receiver takeover step only applies to dedicated `0416:0602` / `0416:0601` 2.4G
 * receivers (type 1): when one is plugged in / already taken over, or when the active remote
 * (or library when activeRemote is unspecified) uses a `0416` USB receiver.
 * Standard USB HID / USB-audio-mic remotes (such as `1915:1025`) and Bluetooth-only setups
 * never need WinUSB takeover (switching `MI_00` to WinUSB on a USB-audio remote would disable its mic).
 */
export function isReceiverNeeded(
  receiver: UsbReceiverState | null | undefined,
  remotes: RemoteData[],
  activeRemote?: RemoteData | null
): boolean {
  if (receiver?.present || receiver?.taken_over) return true;
  if (activeRemote) {
    const resolved = remotes.find((r) => r.id === activeRemote.id) ?? activeRemote;
    if (resolved.connections && resolved.connections.length > 0) {
      return remoteUsesTakeoverReceiver(resolved);
    }
  }
  return remotes.some(remoteUsesTakeoverReceiver);
}

/**
 * Single source of truth for onboarding & setup readiness shared by startup auto-check,
 * OnboardingModal step completion/persistence, and the persistent sidebar reminder (R5-22).
 */
export function evaluateOnboardingReadiness(params: {
  isMac: boolean;
  isWin: boolean;
  permissions: PermissionsSnapshot | null;
  status: SourceStatus | null;
  /** The receiver's own state; when absent, the active source's `exclusive_keys` is used. */
  receiver?: UsbReceiverState | null;
  remotes: RemoteData[];
  activeRemote: RemoteData | null;
}): OnboardingReadiness {
  const { isMac, isWin, permissions, status, receiver, remotes, activeRemote } = params;
  // Treat missing/unknown permissions (`permissions === null`) as unverified/incomplete — NEVER as ready (R6-19)!
  if (!permissions) {
    const hasRemotes = remotes.length > 0;
    const pendingCount = hasRemotes ? 1 : 2;
    return { firstPendingStep: 0, pendingCount, complete: false };
  }
  const accessOk = Boolean(permissions.accessibility_granted);
  const inputOk = Boolean(permissions.input_monitoring_granted);
  const micOk = Boolean(permissions.virtual_mic_installed);
  const hasRemotes = remotes.length > 0;
  const exclusiveOk = receiver ? receiver.taken_over : Boolean(status?.exclusive_keys);
  // No 0416 USB receiver plugged in / active (e.g. standard USB-audio-mic or Bluetooth remotes): takeover does not apply.
  const receiverNeeded = isReceiverNeeded(receiver, remotes, activeRemote);
  const isUsbAudioMic = activeRemote?.voice_protocol === "usb_audio_mic";
  const needsRemoteMic = activeRemote?.voice.mic_source === "remote" && !isUsbAudioMic;
  const remoteHasVoiceProto = Boolean(activeRemote?.voice_protocol) && !isUsbAudioMic;
  const voiceChannelReady = !remoteHasVoiceProto || status?.voice.state === "ready";

  if (isMac) {
    let pendingCount = 0;
    if (!accessOk) pendingCount += 1;
    if (!inputOk) pendingCount += 1;
    if (needsRemoteMic && !micOk) pendingCount += 1;
    if (!hasRemotes) pendingCount += 1;
    const macCorePermsOk = accessOk && inputOk;
    const macAllPermsOk = macCorePermsOk && (!needsRemoteMic || micOk);
    const firstPendingStep = !macAllPermsOk ? 0 : !hasRemotes ? 1 : null;
    return { firstPendingStep, pendingCount, complete: firstPendingStep === null };
  }
  if (isWin) {
    let pendingCount = 0;
    if (!hasRemotes) pendingCount += 1;
    if (receiverNeeded && !exclusiveOk) pendingCount += 1;
    if (needsRemoteMic && !micOk) pendingCount += 1;
    if (needsRemoteMic && !voiceChannelReady) pendingCount += 1;
    const winSetupDone =
      (!receiverNeeded || exclusiveOk) && (!needsRemoteMic || (micOk && voiceChannelReady));
    const firstPendingStep = !hasRemotes ? 0 : !winSetupDone ? 1 : null;
    return { firstPendingStep, pendingCount, complete: firstPendingStep === null };
  }
  const pendingCount = hasRemotes ? 0 : 1;
  const firstPendingStep = hasRemotes ? null : 0;
  return { firstPendingStep, pendingCount, complete: firstPendingStep === null };
}

/**
 * Shared first-launch / onboarding completion evaluator used by BOTH App startup auto-check
 * and OnboardingModal step indicators. Returns the 0-based index of the first incomplete step,
 * or `null` only when EVERY required setup step for the current platform is satisfied.
 */
export function evaluateOnboardingInitialStep(params: {
  isMac: boolean;
  isWin: boolean;
  permissions: PermissionsSnapshot | null;
  status: SourceStatus | null;
  receiver?: UsbReceiverState | null;
  remotes: RemoteData[];
  activeRemote: RemoteData | null;
}): number | null {
  return evaluateOnboardingReadiness(params).firstPendingStep;
}

export interface StartupOnboardingDecision {
  open: boolean;
  initialStep: number;
  /** True when an already-onboarded macOS user is missing Accessibility or Input Monitoring (e.g. first upgrade to Developer ID signing). */
  macPermissionOnly: boolean;
  markCompleted: boolean;
}

/**
 * Decides whether to auto-open the setup / permission modal on startup.
 * Fresh installs open the full wizard when prerequisites are pending; existing macOS users who
 * completed onboarding previously still get a focused permission re-grant dialog whenever
 * Accessibility or Input Monitoring stops taking effect (such as switching from ad-hoc to
 * Apple Developer ID signing in v1.1.4).
 */
export function evaluateStartupOnboarding(params: {
  isMac: boolean;
  isWin: boolean;
  onboardingCompleted: boolean;
  macRegrantDismissed?: boolean;
  permissions: PermissionsSnapshot | null;
  status: SourceStatus | null;
  receiver?: UsbReceiverState | null;
  remotes: RemoteData[];
  activeRemote: RemoteData | null;
}): StartupOnboardingDecision {
  const { isMac, onboardingCompleted, macRegrantDismissed = false, permissions } = params;
  if (onboardingCompleted) {
    if (
      isMac &&
      !macRegrantDismissed &&
      permissions &&
      (!permissions.accessibility_granted || !permissions.input_monitoring_granted)
    ) {
      return { open: true, initialStep: 0, macPermissionOnly: true, markCompleted: false };
    }
    return { open: false, initialStep: 0, macPermissionOnly: false, markCompleted: false };
  }
  const firstPending = evaluateOnboardingInitialStep(params);
  if (firstPending !== null) {
    return { open: true, initialStep: firstPending, macPermissionOnly: false, markCompleted: false };
  }
  return { open: false, initialStep: 0, macPermissionOnly: false, markCompleted: true };
}

interface OnboardingModalProps {
  isMac: boolean;
  isWin?: boolean;
  initialStep?: number;
  macPermissionOnly?: boolean;
  permissions: PermissionsSnapshot | null;
  status: SourceStatus | null;
  receiver?: UsbReceiverState | null;
  remotes: RemoteData[];
  activeRemote: RemoteData | null;
  lastPressedKey: VerifiedKeySignal | null;
  exclusiveBusy: boolean;
  virtualMicBusy?: boolean;
  usbDevices?: DetectedDevice[];
  selectedUsbDeviceId?: string;
  onSelectUsbDevice?: (id: string) => void;
  onPollStatus: () => Promise<void>;
  onOpenPermission: (kind: string) => void;
  onInstallVirtualMic?: () => Promise<void>;
  onEnableExclusive: () => Promise<void>;
  onOpenAddRemote: () => void;
  onOpenImportBackup: () => void;
  onFinishToMapping: () => void;
  onFinishToVoice: () => void;
  onClose: () => void;
}

type StepKind = "mac_perms" | "remote" | "win_setup" | "verify" | "done";

export function OnboardingModal({
  isMac,
  isWin = !isMac,
  initialStep = 0,
  macPermissionOnly = false,
  permissions,
  status,
  receiver = null,
  remotes,
  activeRemote,
  lastPressedKey,
  exclusiveBusy,
  virtualMicBusy = false,
  usbDevices = [],
  selectedUsbDeviceId = "",
  onSelectUsbDevice,
  onPollStatus,
  onOpenPermission,
  onInstallVirtualMic,
  onEnableExclusive,
  onOpenAddRemote,
  onOpenImportBackup,
  onFinishToMapping,
  onFinishToVoice,
  onClose,
}: OnboardingModalProps) {
  const { tr, tf } = useI18n();
  const isMacRegrantMode = isMac && macPermissionOnly;
  const steps: { id: StepKind; label: string }[] = isMacRegrantMode
    ? [{ id: "mac_perms", label: tr("系统授权", "Permissions") }]
    : isMac
      ? [
          { id: "mac_perms", label: tr("系统授权", "Permissions") },
          { id: "remote", label: tr("添加遥控器", "Add Remote") },
          { id: "verify", label: tr("按一下测试", "Key Test") },
          { id: "done", label: tr("开始使用", "Ready") },
        ]
      : isWin
        ? [
            { id: "remote", label: tr("添加遥控器", "Add Remote") },
            { id: "win_setup", label: tr("组件确认", "Components") },
            { id: "verify", label: tr("按一下测试", "Key Test") },
            { id: "done", label: tr("开始使用", "Ready") },
          ]
        : [
            { id: "remote", label: tr("添加遥控器", "Add Remote") },
            { id: "verify", label: tr("按一下测试", "Key Test") },
            { id: "done", label: tr("开始使用", "Ready") },
          ];

  const [stepIdx, setStepIdx] = useState(
    Math.max(0, Math.min(steps.length - 1, initialStep))
  );
  const [baselineKeySeq, setBaselineKeySeq] = useState(lastPressedKey?.seq ?? 0);
  const [verifiedKeyName, setVerifiedKeyName] = useState("");

  const current = steps[stepIdx] ?? steps[0];

  // Live 1.5s polling while viewing permissions / Windows component steps so green checkmarks pop automatically.
  useEffect(() => {
    if (current.id !== "mac_perms" && current.id !== "win_setup") return;
    void onPollStatus();
    const timer = window.setInterval(() => {
      void onPollStatus();
    }, 1500);
    return () => window.clearInterval(timer);
  }, [current.id, onPollStatus]);

  // Reset key baseline when entering verify step
  useEffect(() => {
    if (current.id === "verify") {
      setBaselineKeySeq(lastPressedKey?.seq ?? 0);
      setVerifiedKeyName("");
    }
    // Only reset on step entry, not when lastPressedKey ticks.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [current.id]);

  // Detect live physical key press on verify step
  useEffect(() => {
    if (
      current.id === "verify" &&
      lastPressedKey &&
      lastPressedKey.seq > baselineKeySeq
    ) {
      setVerifiedKeyName(lastPressedKey.name);
    }
  }, [current.id, lastPressedKey, baselineKeySeq]);

  const accessOk = Boolean(permissions?.accessibility_granted);
  const inputOk = Boolean(permissions?.input_monitoring_granted);
  const micOk = Boolean(permissions?.virtual_mic_installed);
  const hasRemotes = remotes.length > 0;
  const exclusiveOk = receiver ? receiver.taken_over : Boolean(status?.exclusive_keys);
  const receiverNeeded = isReceiverNeeded(receiver, remotes, activeRemote);
  const isUsbAudioMic = activeRemote?.voice_protocol === "usb_audio_mic";
  const needsRemoteMic = activeRemote?.voice.mic_source === "remote" && !isUsbAudioMic;
  const remoteHasVoiceProto = Boolean(activeRemote?.voice_protocol) && !isUsbAudioMic;
  const voiceChannelReady = !remoteHasVoiceProto || status?.voice.state === "ready";
  const macCorePermsOk = accessOk && inputOk;
  const macAllPermsOk = macCorePermsOk && (!needsRemoteMic || micOk);
  const winSetupDone =
    (!receiverNeeded || exclusiveOk) && (!needsRemoteMic || (micOk && voiceChannelReady));

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  return (
    <div
      className="rh-modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-label={tr("快速上手引导", "Quick Setup Guide")}
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="rh-modal-card rh-guide-modal">
        <div className="rh-modal-head">
          <div>
            <h3 className="rh-modal-title">
              {isMacRegrantMode
                ? tr("10RemoteHub · 重新确认 macOS 系统授权", "10RemoteHub · Re-confirm macOS Permissions")
                : tr("10RemoteHub · 快速上手", "10RemoteHub · Quick Setup")}
            </h3>
            <div className="rh-card-caption">
              {isMacRegrantMode
                ? tr(
                    "你的遥控器和按键配置已完整保留。当前缺少必需的 macOS 辅助功能或输入监控授权（例如首次切换到苹果官方正式签名或系统重置了权限），请重新确认一次；完成后后续正式签名升级会自动保留。",
                    "Your remotes and mappings are intact. Required macOS Accessibility or Input Monitoring permission is currently inactive (for example after switching to Apple Developer ID signing or a system reset) — re-enable it once and future signed upgrades will keep it."
                  )
                : isMac
                  ? tr("macOS 安装包已内置全部组件，只需按下面几步确认即可使用", "All macOS components are bundled — confirm these steps to get started")
                  : tr("按下面几步完成遥控器接入与验证，随时可跳过或重新打开", "Follow these steps to connect and verify your remote (skip or reopen anytime)")}
            </div>
          </div>
          <button type="button" className="rh-btn is-sm is-quiet" onClick={onClose}>
            {isMacRegrantMode && macCorePermsOk ? tr("完成", "Done") : tr("稍后再说", "Later")}
          </button>
        </div>

        {/* Stepper progress bar */}
        {!isMacRegrantMode && (
          <ol
            className="rh-stepper"
            style={{ gridTemplateColumns: `repeat(${steps.length}, minmax(0, 1fr))` }}
            aria-label={tr("上手步骤", "Setup steps")}
          >
            {steps.map((s, idx) => {
              const done =
                (s.id === "mac_perms" && macAllPermsOk) ||
                (s.id === "remote" && hasRemotes) ||
                (s.id === "win_setup" && winSetupDone) ||
                (s.id === "verify" && Boolean(verifiedKeyName));
              const active = idx === stepIdx;
              return (
                <li key={s.id} className="rh-stepper-item">
                  <button
                    type="button"
                    className={`rh-stepper-btn ${active ? "is-active" : ""} ${done ? "is-done" : ""}`}
                    onClick={() => setStepIdx(idx)}
                  >
                    <span className="rh-stepper-num">{done ? "✓" : idx + 1}</span>
                    <span>{s.label}</span>
                  </button>
                </li>
              );
            })}
          </ol>
        )}

        {/* Animated step content */}
        <div key={current.id} className="rh-guide-stage">
          {current.id === "mac_perms" && (
            <div className="rh-card-body">
              <div className="rh-guide-heading">
                {isMacRegrantMode
                  ? macCorePermsOk
                    ? tr("系统授权已恢复生效，以后升级不会再掉", "Permissions Restored — Preserved on Future Upgrades")
                    : tr("请重新勾选下面 2 项权限（若看似已勾，点「已勾选仍未生效？」）", "Re-enable the 2 permissions below (if already checked, click \"Still not working?\")")
                  : macAllPermsOk
                    ? tr("系统授权已全部就绪", "All System Permissions Granted")
                    : tr("第 1 步：开启 macOS 系统授权", "Step 1: Enable macOS Permissions")}
              </div>
              {!isMacRegrantMode && <p className="rh-card-caption">{ONBOARDING_COPY.macPermIntro}</p>}

              <div className="rh-guide-list">
                <div className={`rh-guide-item ${accessOk ? "is-ok" : ""}`}>
                  <div className="rh-guide-item-head">
                    <div className="rh-guide-item-title">
                      <span className={`rh-check-badge ${accessOk ? "is-ok" : ""}`}>
                        {accessOk ? "✓" : "1"}
                      </span>
                      <span>{tr("辅助功能权限", "Accessibility")}</span>
                      <span className="rh-tag-required">{tr("必做", "Required")}</span>
                    </div>
                    <div className="rh-guide-item-actions">
                      <StatusPill tone={accessOk ? "ok" : "bad"}>
                        {accessOk ? tr("已授权", "Granted") : tr("未授权", "Not Granted")}
                      </StatusPill>
                      {!accessOk && (
                        <>
                          <button
                            type="button"
                            className="rh-btn is-sm"
                            title={tr("清除旧版本失效的辅助功能记录并重新添加当前版本", "Reset stale Accessibility entry from an older version")}
                            onClick={() => onOpenPermission("reset_accessibility")}
                          >
                            {tr("已勾选仍未生效？", "Still not working?")}
                          </button>
                          <button
                            type="button"
                            className="rh-btn is-sm is-primary"
                            onClick={() => onOpenPermission("accessibility")}
                          >
                            {tr("前往授权", "Grant")}
                          </button>
                        </>
                      )}
                    </div>
                  </div>
                  <div className="rh-card-caption">
                    {tr("用于替你执行快捷键、切换应用、点击控件与输入文字。", "Needed to send shortcuts, switch apps, click UI elements, and type text.")}
                  </div>
                </div>

                <div className={`rh-guide-item ${inputOk ? "is-ok" : ""}`}>
                  <div className="rh-guide-item-head">
                    <div className="rh-guide-item-title">
                      <span className={`rh-check-badge ${inputOk ? "is-ok" : ""}`}>
                        {inputOk ? "✓" : "2"}
                      </span>
                      <span>{tr("输入监控权限", "Input Monitoring")}</span>
                      <span className="rh-tag-required">{tr("必做", "Required")}</span>
                    </div>
                    <div className="rh-guide-item-actions">
                      <StatusPill tone={inputOk ? "ok" : "bad"}>
                        {inputOk ? tr("已授权", "Granted") : tr("未授权", "Not Granted")}
                      </StatusPill>
                      {!inputOk && (
                        <>
                          <button
                            type="button"
                            className="rh-btn is-sm"
                            title={tr("清除旧版本失效的输入监控记录并重新添加当前版本", "Reset stale Input Monitoring entry from an older version")}
                            onClick={() => onOpenPermission("reset_input_monitoring")}
                          >
                            {tr("已勾选仍未生效？", "Still not working?")}
                          </button>
                          <button
                            type="button"
                            className="rh-btn is-sm is-primary"
                            onClick={() => onOpenPermission("input_monitoring")}
                          >
                            {tr("前往授权", "Grant")}
                          </button>
                        </>
                      )}
                    </div>
                  </div>
                  <div className="rh-card-caption">
                    {tr(
                      "用于读取通用 USB 与蓝牙遥控器的实体按键信号（部分系统版本授权后需重启一次应用生效）。",
                      "Needed to read key events from standard USB and Bluetooth remotes (some macOS versions require restarting the app)."
                    )}
                  </div>
                </div>
              </div>

              <div className="rh-flow-box" style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 10 }}>
                <span>{ONBOARDING_COPY.macPermTip}</span>
                <button
                  type="button"
                  className="rh-btn is-sm"
                  style={{ flexShrink: 0 }}
                  onClick={() => onOpenPermission("reveal_app")}
                >
                  {tr("在访达中显示应用", "Reveal in Finder")}
                </button>
              </div>

              {micOk ? (
                <div className="rh-card-caption">
                  {tr("✓ 虚拟麦克风组件已随安装包自动就绪，无需额外安装。", "✓ Virtual microphone driver is already installed and ready.")}
                </div>
              ) : (
                onInstallVirtualMic && (
                  <div className="rh-guide-tip" style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
                    <span>
                      {tr(
                        "虚拟麦克风暂未在系统中注册（冷开机偶发）。点右侧可一键重载音频服务（声音中断 1–2 秒）。",
                        "Virtual microphone is not currently registered (can happen after cold boot). Click Reload to restart the audio service (1–2 s pause)."
                      )}
                    </span>
                    <button
                      type="button"
                      className="rh-btn is-sm is-primary"
                      style={{ flexShrink: 0 }}
                      disabled={virtualMicBusy}
                      onClick={() => void onInstallVirtualMic()}
                    >
                      {virtualMicBusy ? tr("正在修复…", "Reloading…") : tr("修复虚拟麦克风", "Reload Virtual Mic")}
                    </button>
                  </div>
                )
              )}
            </div>
          )}

          {current.id === "remote" && (
            <div className="rh-card-body">
              <div className="rh-guide-heading">
                {hasRemotes
                  ? tf("已就绪：{name}", "Ready: {name}", { name: activeRemote?.name ?? remotes[0].name })
                  : isMac
                    ? tr("第 2 步：添加或恢复你的遥控器", "Step 2: Add or Restore Your Remote")
                    : tr("第 1 步：添加或恢复你的遥控器", "Step 1: Add or Restore Your Remote")}
              </div>
              <p className="rh-card-caption">
                {tr(
                  "插入 USB 接收器或连接蓝牙遥控器后，点下方「添加遥控器」导入照片并学习按键；如果之前保存过配置备份，可直接一键恢复。",
                  "Plug in your USB receiver or connect a Bluetooth remote, then click Add Remote to import a photo and learn keys — or restore a previous backup."
                )}
              </p>

              <div className={`rh-guide-item ${hasRemotes ? "is-ok" : ""}`}>
                <div className="rh-guide-item-head">
                  <div className="rh-guide-item-title">
                    <span className={`rh-check-badge ${hasRemotes ? "is-ok" : ""}`}>
                      {hasRemotes ? "✓" : "+"}
                    </span>
                    <span>
                      {hasRemotes
                        ? tf("当前已保存 {n} 只遥控器", "{n} remote(s) saved", { n: remotes.length })
                        : tr("还没有添加遥控器", "No remote added yet")}
                    </span>
                  </div>
                  <div className="rh-guide-item-actions">
                    <button
                      type="button"
                      className="rh-btn is-sm"
                      onClick={onOpenImportBackup}
                    >
                      {tr("从备份导入…", "Import Backup…")}
                    </button>
                    <button
                      type="button"
                      className="rh-btn is-sm is-primary"
                      onClick={onOpenAddRemote}
                    >
                      {hasRemotes ? tr("再添加一只", "Add Another") : tr("+ 添加遥控器", "+ Add Remote")}
                    </button>
                  </div>
                </div>
                <div className="rh-card-caption">
                  {hasRemotes
                    ? tf("正在使用「{name}」，直接点下一步验证按键即可。", "Using \"{name}\" — click Next to test a button press.", { name: activeRemote?.name ?? remotes[0].name })
                    : tr("支持导入完整备份（含照片与按键原始报文）或旧版配置文件。", "Supports full backups (including photos and raw key packets) or legacy 0.3.x configs.")}
                </div>
              </div>
            </div>
          )}

          {current.id === "win_setup" && (
            <div className="rh-card-body">
              <div className="rh-guide-heading">
                {receiverNeeded
                  ? tr("第 2 步：接管接收器，确认虚拟麦克风", "Step 2: Receiver Takeover & Virtual Mic")
                  : tr("第 2 步：确认虚拟麦克风", "Step 2: Virtual Mic")}
              </div>
              <p className="rh-card-caption">{ONBOARDING_COPY.winSetupIntro}</p>

              <div className="rh-guide-list">
                {receiverNeeded && (
                  <div className={`rh-guide-item ${exclusiveOk ? "is-ok" : ""}`}>
                    <div className="rh-guide-item-head">
                      <div className="rh-guide-item-title">
                        <span className={`rh-check-badge ${exclusiveOk ? "is-ok" : ""}`}>
                          {exclusiveOk ? "✓" : "1"}
                        </span>
                        <span>{tr("接管接收器", "USB Receiver Takeover")}</span>
                        <span className="rh-tag-required">{tr("必需", "Required")}</span>
                      </div>
                      <div className="rh-guide-item-actions">
                        {usbDevices.length > 1 && onSelectUsbDevice && (
                          <select
                            className="rh-select is-sm"
                            aria-label={tr("选择要接管的接收器", "Select USB receiver to take over")}
                            value={selectedUsbDeviceId}
                            onChange={(e) => onSelectUsbDevice(e.target.value)}
                          >
                            {usbDevices.map((d) => (
                              <option key={d.id} value={d.id}>
                                {localizeDeviceName(d.name)}
                              </option>
                            ))}
                          </select>
                        )}
                        <StatusPill tone={exclusiveOk ? "ok" : "accent"}>
                          {exclusiveOk ? tr("已接管", "Taken Over") : tr("未接管", "Not Taken Over")}
                        </StatusPill>
                        {!exclusiveOk && (
                          <button
                            type="button"
                            className="rh-btn is-sm is-primary"
                            disabled={exclusiveBusy}
                            onClick={() => void onEnableExclusive()}
                          >
                            {exclusiveBusy ? tr("正在接管…", "Taking Over…") : tr("开启接管", "Take Over")}
                          </button>
                        )}
                      </div>
                    </div>
                    <div className="rh-card-caption">
                      {tr(
                        "App 接管接收器后才能读到全部按键和遥控器麦克风，按键也不会再同时触发原来的系统功能（比如调音量）。安装时插着接收器会自动接管；没插的话点右侧，确认一次管理员授权即可。卸载时自动还原。",
                        "Takeover lets the app read all keys and remote mic audio without triggering default OS actions (like volume). Click Take Over and approve the admin prompt once; automatically restored on uninstall."
                      )}
                    </div>
                  </div>
                )}

                <div className={`rh-guide-item ${micOk ? "is-ok" : ""}`}>
                  <div className="rh-guide-item-head">
                    <div className="rh-guide-item-title">
                      <span className={`rh-check-badge ${micOk ? "is-ok" : ""}`}>
                        {micOk ? "✓" : receiverNeeded ? "2" : "1"}
                      </span>
                      <span>{tr("虚拟麦克风（VB-CABLE）", "Virtual Microphone (VB-CABLE)")}</span>
                      <span className="rh-tag-optional">{tr("已内置 · 捐赠软件", "Bundled · Donationware")}</span>
                    </div>
                    <div className="rh-guide-item-actions">
                      <StatusPill tone={micOk ? "ok" : "neutral"}>
                        {micOk ? tr("已就绪", "Ready") : tr("待安装", "Not Installed")}
                      </StatusPill>
                      {!micOk && onInstallVirtualMic && (
                        <button
                          type="button"
                          className="rh-btn is-sm is-primary"
                          disabled={virtualMicBusy}
                          onClick={() => void onInstallVirtualMic()}
                        >
                          {virtualMicBusy ? tr("正在安装…", "Installing…") : tr("一键安装内置虚拟麦克风", "Install Bundled VB-CABLE")}
                        </button>
                      )}
                      <button
                        type="button"
                        className="rh-link-btn"
                        onClick={() => onOpenPermission("vbcable")}
                      >
                        {tr("VB-CABLE 官网（捐赠支持）", "VB-CABLE Website (Donationware)")}
                      </button>
                    </div>
                  </div>
                  <div className="rh-card-caption">
                    {micOk
                      ? tr(
                          "已随安装包自动就绪（由 VB-Audio 捐赠软件 www.vb-cable.com 原样提供，安装时已自动保留你原有的默认扬声器与麦克风）。",
                          "Installed and ready (official VB-Audio donationware from www.vb-cable.com; your existing default speaker and mic were preserved)."
                        )
                      : tr(
                          "安装包已内置官方原版 VB-CABLE（来自 www.vb-cable.com 捐赠软件），点上方按钮即可一键补装并自动保护原默认扬声器与麦克风；如刚安装完未生效，重启一次电脑即可。",
                          "Official VB-CABLE is bundled — click above to install while preserving your default audio devices (restart Windows if newly installed)."
                        )}
                  </div>
                </div>

                {needsRemoteMic && remoteHasVoiceProto && (
                  <div className={`rh-guide-item ${voiceChannelReady ? "is-ok" : ""}`}>
                    <div className="rh-guide-item-head">
                      <div className="rh-guide-item-title">
                        <span className={`rh-check-badge ${voiceChannelReady ? "is-ok" : ""}`}>
                          {voiceChannelReady ? "✓" : receiverNeeded ? "3" : "2"}
                        </span>
                        <span>{tr("遥控器麦克风通道", "Remote Microphone Channel")}</span>
                      </div>
                      <div className="rh-guide-item-actions">
                        <StatusPill tone={voiceChannelReady ? "ok" : "warn"}>
                          {voiceChannelReady ? tr("已接通", "Connected") : tr("未接通", "Unavailable")}
                        </StatusPill>
                        {!voiceChannelReady && (
                          <button type="button" className="rh-btn is-sm" onClick={() => void onPollStatus()}>
                            {tr("重新检测", "Re-detect")}
                          </button>
                        )}
                      </div>
                    </div>
                    <div className="rh-card-caption">
                      {voiceChannelReady
                        ? tr("已接通，按住遥控器的语音键就能说话。", "Connected — hold the voice key to speak.")
                        : `${
                            status && "hint" in status.voice
                              ? localizeHealthHint(status.voice.code, status.voice.hint)
                              : tr("遥控器麦克风通道还没打开。", "Remote mic channel is not open yet.")
                          } ${tr(
                            "拔插接收器后点「重新检测」；仍不行时到「通用设置」点「复制诊断信息给 AI」并「导出日志」，发给开发者。按键不受影响。",
                            "Unplug/replug the receiver and click Re-detect; if still unavailable, copy diagnostics and export logs in Settings. Keys are unaffected."
                          )}`}
                    </div>
                  </div>
                )}
              </div>
            </div>
          )}

          {current.id === "verify" && (
            <div className="rh-card-body">
              <div className="rh-guide-heading">{tr("第 3 步：按一下遥控器实测", "Step 3: Live Button Test")}</div>
              <p className="rh-card-caption">{ONBOARDING_COPY.verifyIntro}</p>

              <div className={`rh-verify-stage ${verifiedKeyName ? "is-verified" : ""}`}>
                <div className={`rh-verify-orb ${verifiedKeyName ? "is-verified" : ""}`}>
                  <span>{verifiedKeyName ? "✓" : "●"}</span>
                </div>
                <div className="rh-verify-text">
                  <div className="rh-setting-title">
                    {verifiedKeyName
                      ? tf("已收到「{key}」按键信号", "Received \"{key}\" button press!", { key: verifiedKeyName })
                      : tr("等待按下遥控器任意按键…", "Waiting for any button press…")}
                  </div>
                  <div className="rh-card-caption">
                    {verifiedKeyName
                      ? tf(
                          "已确认收到「{key}」实体按键信号。按键通道：{keysState}；虚拟麦克风：{micState}。",
                          "Verified signal from \"{key}\". Keys: {keysState}; Virtual mic: {micState}.",
                          {
                            key: verifiedKeyName,
                            keysState: status?.keys.state === "ready" ? tr("已就绪", "Ready") : tr("请确认接收器模式", "Check receiver mode"),
                            micState: micOk ? tr("已就绪", "Ready") : tr("未就绪（仅遥控器麦需要）", "Not ready (remote mic only)"),
                          }
                        )
                      : hasRemotes
                        ? tr("拿起遥控器随便按一下已录入的键，这里会立刻变成绿色。", "Press any learned key on your remote — this indicator will turn green immediately.")
                        : tr("请先回到上一步添加遥控器，或点「下一步」稍后再测。", "Go back to add a remote first, or click Next to test later.")}
                  </div>
                </div>
              </div>
            </div>
          )}

          {current.id === "done" && (
            <div className="rh-card-body">
              <div className="rh-guide-heading">{tr("准备完成，现在就可以用了", "All Set — Ready to Use")}</div>
              <div className="rh-guide-list">
                <div className="rh-guide-item is-ok">
                  <div className="rh-guide-item-head">
                    <div className="rh-guide-item-title">
                      <span className="rh-check-badge is-ok">1</span>
                      <span>{tr("配置每个按键的功能", "Customize Every Key")}</span>
                    </div>
                  </div>
                  <div className="rh-card-caption">
                    {tr(
                      "进入「按键映射」，点击遥控器照片上的任意按键或引线，即可一键设置单击、双击、长按以及不同软件的专属按键层。",
                      "Open Key Mapping and click any button or callout on the photo to assign Tap, Double-Tap, Hold, and per-app overrides."
                    )}
                  </div>
                </div>

                <div className="rh-guide-item">
                  <div className="rh-guide-item-head">
                    <div className="rh-guide-item-title">
                      <span className="rh-check-badge">2</span>
                      <span>{tr("可选：配置语音输入", "Optional: Set Up Voice Input")}</span>
                    </div>
                  </div>
                  <div className="rh-card-caption">{ONBOARDING_COPY.voiceOutro}</div>
                </div>
              </div>
            </div>
          )}
        </div>

        {/* Footer navigation */}
        <div className="rh-modal-footer">
          <span className="rh-card-caption">
            {isMacRegrantMode
              ? macCorePermsOk
                ? tr("全部系统授权已就绪，可以直接使用遥控器了", "All permissions ready — your remote is active")
                : tr("勾选后状态会自动变绿（部分系统勾选输入监控后需重启一次应用）", "Status turns green automatically (Input Monitoring may require one app restart)")
              : tf("步骤 {cur} / {total}", "Step {cur} of {total}", { cur: stepIdx + 1, total: steps.length })}
          </span>
          <div className="rh-modal-footer-right">
            {isMacRegrantMode ? (
              <button
                type="button"
                className={macCorePermsOk ? "rh-btn is-primary" : "rh-btn"}
                onClick={onClose}
              >
                {macCorePermsOk ? tr("完成，回到主界面", "Done") : tr("稍后再说", "Later")}
              </button>
            ) : (
              <>
                {stepIdx > 0 && (
                  <button
                    type="button"
                    className="rh-btn"
                    onClick={() => setStepIdx((i) => Math.max(0, i - 1))}
                  >
                    {tr("上一步", "Back")}
                  </button>
                )}
                {current.id === "done" ? (
                  <>
                    <button type="button" className="rh-btn" onClick={onFinishToVoice}>
                      {tr("前往语音设置", "Voice Settings")}
                    </button>
                    <button
                      type="button"
                      className="rh-btn is-primary"
                      onClick={onFinishToMapping}
                    >
                      {tr("进入按键映射", "Open Key Mapping")}
                    </button>
                  </>
                ) : (
                  <button
                    type="button"
                    className="rh-btn is-primary"
                    onClick={() => setStepIdx((i) => Math.min(steps.length - 1, i + 1))}
                  >
                    {tr("下一步", "Next")}
                  </button>
                )}
              </>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
