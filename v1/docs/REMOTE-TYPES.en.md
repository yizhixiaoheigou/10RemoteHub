<p align="right"><a href="REMOTE-TYPES.md">简体中文</a> | <strong>English</strong></p>

# The Four Remote Categories & Setup Matrix (v1)

Updated: 2026-12-24. Remotes are grouped into four categories by how they connect to your computer, ordered from simplest to most involved. After a successful press-test in the Add Remote wizard, the app shows which category your remote belongs to (`remoteKindOf` in `apps/desktop/src/enrollment.ts`), and **Copy Help Request for AI** includes that category so AI assistants can follow [SKILL.en.md](../SKILL.en.md) Sections 4 and 5.

Naming convention: Remotes, receivers, and dongles are referred to by ID (`VID:PID` or firmware identifier). Google Remote (`18D1:9450`) and Xiaomi Universal Remote (`2717:32B8`) may be referred to by name; ISP/carrier set-top box remotes are referred to generically as "carrier set-top box remotes".

## 1. Overview of the Four Categories

| Category | Name | How to Recognize It | Verified Test Units |
|---|---|---|---|
| 1 | **2.4G Receiver Remote** | Ships with a dedicated USB 2.4G receiver plugged into the computer | `0416:0602`: Carrier set-top box 2.4G voice remote (both `XFDAG01_B` and `XFDA400_B` receiver batches); `0416:0601` (`XFDA200_A` / `XFRB303`, pending live hardware verification) |
| 2 | **Standard Bluetooth Remote** | Air mice and standard Bluetooth keyboards; the OS sees every key after pairing | `620A:0407`: Bluetooth air mouse (OS name "M5 keyboard"), no microphone |
| 3 | **Partially-Read Bluetooth Remote** | Pairs in system Bluetooth, but the OS receives only some keys (e.g., D-pad works while Back/Volume do not, or only the Voice key responds) | `18D1:9450`: Google Remote (OS name "Chromecast Remote") |
| 4 | **USB Bluetooth Dongle Direct Remote** | Built-in Bluetooth cannot pair, the OS rejects the HID service, or audio drops heavily; requires an external USB Bluetooth dongle directly controlled by the app | `0416:0300`: Carrier BLE set-top box voice remote (`FIBER0D` and `CMIOT0B_B304` firmware); `2717:32B8`: Xiaomi Universal Remote (OS name "MI RC") |

The two Category 4 remotes require a direct dongle for different reasons, yet follow the same workflow: `0416:0300` is rejected outright by the OS (Code 10 on its HID service in Windows Device Manager, and unrecognized on macOS), while `2717:32B8` pairs and sends keys over built-in Bluetooth, but the OS connection interval is too slow and drops ~3/4 of audio frames; direct dongle mode pins the interval to 7.5 ms for full audio.

**2.4G Receiver ≠ Bluetooth Dongle**: Both look like small USB plugs, but a 2.4G receiver is paired exclusively to its own remote (Category 1), whereas a Bluetooth dongle is a generic USB Bluetooth adapter used for Category 3/4 Bluetooth remotes. They are not interchangeable.

**Not currently supported**: Infrared (IR) remotes (computers lack an IR receiver), and remotes using unrecognized proprietary protocols (data arrives, but does not match standard HID or a supported protocol yet). The **Which remotes work?** guide on Page 1 of the Add Remote wizard matches this list (`REMOTE_KIND_GUIDE` in `enrollment.ts`).

Verified external USB Bluetooth dongles: `0BDA:8771` (firmware bundled in the app) and `0A12:0001`. In direct mode, the app claims exclusive use of the external dongle while leaving built-in computer Bluetooth untouched.

## 2. How to Add Each Category

All categories start at **My Remotes → Add Remote**: pick the device → press a button to test communication → import a front photo and click each key to learn it. Only the first connection step and optional helper component differ:

| Category | First Connection | Extra Step on macOS | Extra Step on Windows |
|---|---|---|---|
| 1 | Plug in the 2.4G receiver (if bought separately, pair the remote to the receiver first per its manual — usually holding two buttons for a few seconds) | None (bundled capture helper takes over automatically) | Select it and click **Let App Take Over Receiver** (switches to built-in WinUSB driver; reversible anytime) |
| 2 | Pair in system Bluetooth settings | Grant **Input Monitoring** in System Settings on first use | None |
| 3 | Pair in system Bluetooth settings | Click **Install Key Helper** when prompted during press-test (Bluetooth logging profile; removable under **Device Management**) | Same (installs the bundled Windows service), then **Restart** Windows (**Start → Power → Restart**; Shut down + boot does not reload the driver parameter due to Fast Startup) |
| 4 | Plug in an external USB Bluetooth dongle; under **External USB Bluetooth Dongle Direct**, put the remote in pairing mode and click **Scan Bluetooth Remotes** | None | First time only: click **Switch to Direct Mode** (switches dongle to built-in WinUSB with an admin prompt; reversible anytime) |

Category 4 tip: If the remote was previously paired to your computer's built-in Bluetooth, forget/remove it from system Bluetooth first so it does not reconnect to the OS instead of the dongle.

Category 3 tip (opposite): **Do NOT** remove it from system Bluetooth. Once paired, it stops advertising and the app finds it through the OS's paired device list. If removed, re-pair it (Google Remote: hold Home + Back for 3–5 seconds). After a few minutes idle it sleeps — hold any key ~3 seconds to wake it; if still unresponsive while connected, remove the batteries for 5 seconds and reinsert. On Windows, compatible Google Remote units (`0x011B`) deliver none of their normal keys through standard HID and rely entirely on Key Helper — if only the Voice key responds, Key Helper is not active yet.

## 3. Microphone & Voice Formats

Whether a remote's built-in microphone works depends only on whether the app recognizes its voice protocol — not on its category. If recognized, pick **Remote Microphone** in **Voice Settings**; otherwise use the voice key to trigger dictation with your computer's microphone.

| Voice Protocol | Remote(s) | Audio Path |
|---|---|---|
| Proprietary USB (`usb-0416-0602`) | `0416:0602`, `0416:0601` | USB receiver (macOS Capture Helper / Windows WinUSB Interface 3; `0416:0601`'s BLE mode exposes no notify/audio characteristics) |
| Standard USB Mic (`usb_audio_mic`) | `1915:1025` and other 2.4G remotes with a built-in UAC mic | Standard OS USB Audio Class microphone exposed directly by the receiver (no virtual mic driver or codec needed; temporarily switches default input while speaking and restores afterwards) |
| `FIBER0D` (G.722.1) | `0416:0300`, `0416:0301` | External USB Bluetooth dongle |
| `ATV Voice` (IMA-ADPCM) | `18D1:9450` | Built-in Bluetooth (macOS needs Bluetooth permission; Windows routes via Key Helper) |
| HID mSBC | `2717:32B8`, `2717:32BA` | External USB Bluetooth dongle |
| None | `620A:0407`, etc. | Computer microphone |

Virtual microphone delivery: macOS uses the bundled **10RemoteHub Microphone** driver; Windows uses **VB-CABLE** (set your speech input app's microphone to **System Default** or **CABLE Output**).

## 4. Hardware Verification Matrix

All entries marked ✅ have been verified end-to-end on physical hardware (key learning + remote microphone speech-to-text). `—` means not yet tested on that OS.

| Remote | Cat. | macOS | Windows | Android | Notes |
|---|---|---|---|---|---|
| `0416:0602` | 1 | ✅ | ✅ | ✅ | Verified on both `XFDAG01_B` and `XFDA400_B` batches (macOS `XFDA400_B` implicit streaming + long-hold fixed in `1.0.0-alpha.59`); Android USB OTG exclusive takeover verified across 27 keys + T9 nine-key input. External Windows reports (Issues #21, #28): on `XFDA400_B` the voice key sends no `hid:7:62`, only the receiver's own `01 82 03` report, and audio starts only after release — the app merges both signals (first one wins) and this batch needs Press to Toggle |
| `0416:0601` | 1 | Pending | Pending | Pending | Community-contributed `XFDA200_A` / `XFRB303` 2.4G voice remote: shares G.722.1 audio decoding with `0416:0602` (bit-exact MD5 match on 139 real frames), binds Windows WinUSB on `MI_01` + `MI_03` + `MI_04` like `0416:0602` (earlier 1.1.x releases omitted `MI_04` or `MI_01` — Issues #25/#27; take over again after upgrading); BLE side has no notify/audio channel so voice requires the 2.4G USB receiver; awaiting live plug-in verification |
| `1915:1025` | 1 | ✅ | Pending | — | Common 2.4G air-mouse voice remote exposing standard HID keyboard/consumer keys (`hid:12:207` voice key) plus a driver-free UAC USB microphone (`usb_audio_mic`, always-live mic, no virtual mic driver or WinUSB takeover needed). Verified end-to-end on macOS on 2026-12-16/17: learn mode and daily use suppress `hid:12:207` and media keys without triggering macOS Dictation; because its voice key auto-releases after ~120 ms even when held, Hold to Talk is locked out in favor of Press to Toggle; live speech-to-text and automatic temporary switch to the USB mic + restore to the user's external microphone verified. On Windows, full key learning and WinUSB-takeover exclusion are verified (shared-HID navigation/volume keys still fire native Windows actions); end-to-end Windows speech dictation is pending live verification |
| `620A:0407` | 2 | ✅ | — | ✅ | No microphone; D-pad duplicate-code issue fixed (`374f592`); verified on Android 16 (Xiaomi 14) on 2026-12-09 across 10 keys and 1.25 s automatic encrypted wakeup reconnect after 16-min deep sleep across BLE RPA rotation |
| `18D1:9450` | 3 | ✅ | ✅ | ✅ | On Windows, relies on automatic virtual-mic unmute guard; Android non-root Bluetooth pairing verified across 13 keys (including vendor scanCodes). For compatible `0x011B` units, **Hold to Talk** is recommended on desktop, and because its clone firmware only uses directed wakeup advertising without resolving rotated BLE RPAs, sleeping >15 min on non-root Android requires re-pairing in System Bluetooth (app keybindings remain preserved; original `0x0110` or Category 1/2 remotes are recommended for daily Android use). Original `0x0110` / firmware `26.2` verified on macOS on 2026-12-08: 14 ordinary keys learned and remote-mic speech recognized. Its ordinary keys arrive through system HID directly; alpha.60 prevents Lock and other OS actions during learning. Voice uses the existing ATV Voice v1.0 / 16 kHz ADPCM / 160-byte frames without protocol changes. This exact hardware batch has not been retested on Windows or Android |
| `0416:0300` | 4 | ✅ | ✅ | Unsupported | 27 keys + `FIBER0D` speech-to-text verified on Windows (including initial batch, firmware `XFRSD806_B304_1301_R01_11477`, wide-report `CMZDB30_B304_1601_R01_11588`, and `XFRD0N_M_R01_688_36475` 8-byte `0xF8` + release/reopen timing fix released in `v1.1.5`, awaiting reporter verification); Android does not support external BLE HCI dongles (Category 4) |
| `0416:0301` | 4 | Pending | Pending | Unsupported | Community-reported (Issue #34): sibling G.722.1 wide-report family shifted `-0x10` (`0xE8`/`0xEC` auto-streaming, `hid:7:173` voice key); 140 captured packets verified offline; awaiting live release check; Category 4 excluded on Android |
| `2717:32B8` / `2717:32BA` | 4 | ✅ | ✅ | Unsupported | `2717:32B8`: 11 keys learned on macOS, ATT MTU negotiation over `0A12:0001` fixed in `1.0.0-alpha.53`; older `2717:32BA` requires Report 4 stream enable/disable commands (PR #36, verified on Windows); Category 4 excluded on Android |
