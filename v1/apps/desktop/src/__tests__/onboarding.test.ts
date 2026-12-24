import { describe, expect, it } from "vitest";
import {
  evaluateOnboardingInitialStep,
  evaluateOnboardingReadiness,
  evaluateStartupOnboarding,
  isReceiverNeeded,
} from "../components/OnboardingModal";
import type { PermissionsSnapshot, RemoteData, SourceStatus } from "../types";

const SAMPLE_REMOTE: RemoteData = {
  id: "r1",
  name: "测试遥控器",
  active_profile_id: "p1",
  connections: [{ transport: "USB", vendor: 0x0416, product: 0x0602 }],
  voice: {
    mic_source: "remote",
    preset: "system_dictation",
    trigger_keys: [],
    trigger_mode: "hold",
    record_mode: "hold",
    gain_db: 12,
    auto_focus: true,
    output_device: "",
    app_layers_enabled: true,
  },
  profiles: [],
};

describe("evaluateOnboardingInitialStep (R3-21)", () => {
  it("opens Windows win_setup step for existing-remote user when exclusive driver or virtual mic is missing", () => {
    const perms: PermissionsSnapshot = {
      accessibility_granted: true,
      input_monitoring_granted: true,
      virtual_mic_installed: false,
      driver_service_installed: false,
      platform: "win32",
    };
    const status: SourceStatus = {
      source_id: "usb:0416:0602",
      transport: "usb_direct",
      keys: { state: "unavailable", code: "driver_takeover_required", hint: "需要驱动接管" },
      voice: { state: "not_applicable" },
      exclusive_keys: false,
    };
    const step = evaluateOnboardingInitialStep({
      isMac: false,
      isWin: true,
      permissions: perms,
      status,
      remotes: [SAMPLE_REMOTE],
      activeRemote: SAMPLE_REMOTE,
    });
    expect(step).toBe(1);
  });

  it("completes onboarding on Windows only when remote, exclusive driver, and required mic are ready", () => {
    const perms: PermissionsSnapshot = {
      accessibility_granted: true,
      input_monitoring_granted: true,
      virtual_mic_installed: true,
      driver_service_installed: true,
      platform: "win32",
    };
    const status: SourceStatus = {
      source_id: "usb:0416:0602",
      transport: "usb_direct",
      keys: { state: "ready" },
      voice: { state: "ready" },
      exclusive_keys: true,
    };
    const step = evaluateOnboardingInitialStep({
      isMac: false,
      isWin: true,
      permissions: perms,
      status,
      remotes: [SAMPLE_REMOTE],
      activeRemote: SAMPLE_REMOTE,
    });
    expect(step).toBeNull();
  });

  it("keeps Windows win_setup incomplete when remote voice protocol channel is not ready (R4-19)", () => {
    const perms: PermissionsSnapshot = {
      accessibility_granted: true,
      input_monitoring_granted: true,
      virtual_mic_installed: true,
      driver_service_installed: true,
      platform: "win32",
    };
    const status: SourceStatus = {
      source_id: "usb:0416:0602",
      transport: "usb_direct",
      keys: { state: "ready" },
      voice: { state: "unavailable", code: "driver_interface_inactive", hint: "MI_03 未就绪" },
      exclusive_keys: true,
    };
    const voiceRemote: RemoteData = {
      ...SAMPLE_REMOTE,
      voice_protocol: "usb_0416_0602",
    };
    const step = evaluateOnboardingInitialStep({
      isMac: false,
      isWin: true,
      permissions: perms,
      status,
      remotes: [voiceRemote],
      activeRemote: voiceRemote,
    });
    expect(step).toBe(1);
  });

  it("keeps macOS step 0 open when remote mic is selected but virtual mic is missing (R4-19)", () => {
    const perms: PermissionsSnapshot = {
      accessibility_granted: true,
      input_monitoring_granted: true,
      virtual_mic_installed: false,
      driver_service_installed: false,
      platform: "darwin",
    };
    const step = evaluateOnboardingInitialStep({
      isMac: true,
      isWin: false,
      permissions: perms,
      status: null,
      remotes: [SAMPLE_REMOTE],
      activeRemote: SAMPLE_REMOTE,
    });
    expect(step).toBe(0);
    const readiness = evaluateOnboardingReadiness({
      isMac: true,
      isWin: false,
      permissions: perms,
      status: null,
      remotes: [SAMPLE_REMOTE],
      activeRemote: SAMPLE_REMOTE,
    });
    expect(readiness.complete).toBe(false);
    expect(readiness.pendingCount).toBe(1);
  });

  it("treats unknown/null permissions as incomplete so setup cannot falsely persist completed (R6-19)", () => {
    const readiness = evaluateOnboardingReadiness({
      isMac: true,
      isWin: false,
      permissions: null,
      status: null,
      remotes: [SAMPLE_REMOTE],
      activeRemote: SAMPLE_REMOTE,
    });
    expect(readiness.complete).toBe(false);
    expect(readiness.pendingCount).toBeGreaterThan(0);
    expect(readiness.firstPendingStep).toBe(0);
  });
});

describe("Windows receiver step uses the receiver's own state", () => {
  const base = {
    isMac: false,
    isWin: true,
    permissions: {
      accessibility_granted: true,
      input_monitoring_granted: true,
      virtual_mic_installed: true,
      driver_service_installed: true,
      platform: "win32",
    },
    // The active remote is a Bluetooth one that is not connected right now.
    status: {
      source_id: "windows:rawinput",
      transport: "os_hid",
      keys: { state: "unavailable", code: "waiting_for_device", hint: "" },
      voice: { state: "not_applicable" },
      exclusive_keys: false,
    },
    remotes: [{ id: "r1" }],
    activeRemote: { id: "r1", voice: { mic_source: "computer" } },
  } as unknown as Parameters<typeof evaluateOnboardingReadiness>[0];

  it("counts a taken-over receiver as done even when another remote is active", () => {
    const r = evaluateOnboardingReadiness({ ...base, receiver: { present: true, taken_over: true } });
    expect(r.complete).toBe(true);
  });

  it("asks for takeover only when a receiver is plugged in", () => {
    expect(
      evaluateOnboardingReadiness({ ...base, receiver: { present: true, taken_over: false } }).complete,
    ).toBe(false);
    expect(
      evaluateOnboardingReadiness({ ...base, receiver: { present: false, taken_over: false } }).complete,
    ).toBe(true);
  });
  it("skips the takeover step for Bluetooth-only setups even before the receiver state loads", () => {
    const bt = {
      ...base,
      remotes: [{ id: "r1", connections: [{ transport: "蓝牙", vendor: 0x18d1, product: 0x9450 }] }],
    } as typeof base;
    for (const receiver of [null, undefined, { present: false, taken_over: false }]) {
      const r = evaluateOnboardingReadiness({ ...bt, receiver });
      expect(r.complete).toBe(true);
      expect(r.pendingCount).toBe(0);
    }
    expect(isReceiverNeeded(null, bt.remotes)).toBe(false);
  });

  it("keeps the takeover step for an added 2.4G receiver remote that is not plugged in", () => {
    const usb = { ...base, remotes: [SAMPLE_REMOTE] } as typeof base;
    const r = evaluateOnboardingReadiness({ ...usb, receiver: { present: false, taken_over: false } });
    expect(r.complete).toBe(false);
    expect(r.pendingCount).toBe(1);
    expect(isReceiverNeeded(null, [SAMPLE_REMOTE])).toBe(true);
  });

  it("skips the takeover step for standard USB-audio-mic remotes (1915:1025) even when an unplugged 0416 remote is also saved", () => {
    const usbMicRemote: RemoteData = {
      ...SAMPLE_REMOTE,
      id: "r-usb-mic",
      name: "USB Mic Remote",
      voice_protocol: "usb_audio_mic",
      connections: [{ transport: "USB", vendor: 0x1915, product: 0x1025 }],
    };
    const onlyUsbMic = {
      ...base,
      remotes: [usbMicRemote],
      activeRemote: usbMicRemote,
    } as typeof base;
    expect(isReceiverNeeded({ present: false, taken_over: false }, [usbMicRemote], usbMicRemote)).toBe(false);
    const r1 = evaluateOnboardingReadiness({ ...onlyUsbMic, receiver: { present: false, taken_over: false } });
    expect(r1.complete).toBe(true);
    expect(r1.pendingCount).toBe(0);

    // Also when 0416:0602 is saved in the library but unplugged while 1915:1025 is the active remote:
    const both = {
      ...base,
      remotes: [SAMPLE_REMOTE, usbMicRemote],
      activeRemote: usbMicRemote,
    } as typeof base;
    expect(
      isReceiverNeeded({ present: false, taken_over: false }, [SAMPLE_REMOTE, usbMicRemote], usbMicRemote),
    ).toBe(false);
    const r2 = evaluateOnboardingReadiness({ ...both, receiver: { present: false, taken_over: false } });
    expect(r2.complete).toBe(true);
    expect(r2.pendingCount).toBe(0);
  });
});

describe("evaluateStartupOnboarding (macOS v1.1.4 Developer ID re-grant)", () => {
  it("opens focused macOS permission re-grant dialog for existing users missing Accessibility or Input Monitoring", () => {
    const missingAccess = evaluateStartupOnboarding({
      isMac: true,
      isWin: false,
      onboardingCompleted: true,
      permissions: {
        accessibility_granted: false,
        input_monitoring_granted: true,
        virtual_mic_installed: true,
        driver_service_installed: false,
        platform: "darwin",
      },
      status: null,
      remotes: [SAMPLE_REMOTE],
      activeRemote: SAMPLE_REMOTE,
    });
    expect(missingAccess).toEqual({
      open: true,
      initialStep: 0,
      macPermissionOnly: true,
      markCompleted: false,
    });

    const missingInput = evaluateStartupOnboarding({
      isMac: true,
      isWin: false,
      onboardingCompleted: true,
      permissions: {
        accessibility_granted: true,
        input_monitoring_granted: false,
        virtual_mic_installed: true,
        driver_service_installed: false,
        platform: "darwin",
      },
      status: null,
      remotes: [SAMPLE_REMOTE],
      activeRemote: SAMPLE_REMOTE,
    });
    expect(missingInput.open).toBe(true);
    expect(missingInput.macPermissionOnly).toBe(true);
  });

  it("stays quiet for existing macOS users once both permissions are active", () => {
    const ok = evaluateStartupOnboarding({
      isMac: true,
      isWin: false,
      onboardingCompleted: true,
      permissions: {
        accessibility_granted: true,
        input_monitoring_granted: true,
        virtual_mic_installed: true,
        driver_service_installed: false,
        platform: "darwin",
      },
      status: null,
      remotes: [SAMPLE_REMOTE],
      activeRemote: SAMPLE_REMOTE,
    });
    expect(ok).toEqual({
      open: false,
      initialStep: 0,
      macPermissionOnly: false,
      markCompleted: false,
    });
  });

  it("preserves full wizard flow for fresh macOS users", () => {
    const fresh = evaluateStartupOnboarding({
      isMac: true,
      isWin: false,
      onboardingCompleted: false,
      permissions: {
        accessibility_granted: false,
        input_monitoring_granted: false,
        virtual_mic_installed: true,
        driver_service_installed: false,
        platform: "darwin",
      },
      status: null,
      remotes: [],
      activeRemote: null,
    });
    expect(fresh).toEqual({
      open: true,
      initialStep: 0,
      macPermissionOnly: false,
      markCompleted: false,
    });
  });

  it("respects per-version macOS re-grant dismissal so low-memory window rebuilds do not re-nag", () => {
    const dismissed = evaluateStartupOnboarding({
      isMac: true,
      isWin: false,
      onboardingCompleted: true,
      macRegrantDismissed: true,
      permissions: {
        accessibility_granted: false,
        input_monitoring_granted: false,
        virtual_mic_installed: true,
        driver_service_installed: false,
        platform: "darwin",
      },
      status: null,
      remotes: [SAMPLE_REMOTE],
      activeRemote: SAMPLE_REMOTE,
    });
    expect(dismissed.open).toBe(false);
  });
});
