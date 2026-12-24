<p align="right"><strong>简体中文</strong> | <a href="ARCHITECTURE.en.md">English</a></p>

# 10RemoteHub 1.0 架构契约

## 1. Crate 与应用分层

| 路径 | 许可证 | 职责 |
|---|---|---|
| `v1/crates/codec-g7221` | LGPL-2.1-or-later | 纯 Rust G.722.1（16 kHz / 16 kbit/s）语音解码器（独立 crate 隔离 LGPL 边界） |
| `v1/crates/codec-msbc` | LGPL-2.1-or-later | 纯 Rust mSBC（16 kHz 宽带语音 SBC）解码器，FFmpeg `sbcdec.c` 移植，与 `ffmpeg -f sbc` 逐样本一致（用于 HID mSBC） |
| `v1/crates/codec-adpcm` | MIT | 纯 Rust IMA-ADPCM 解码器与 8 kHz → 16 kHz 上采样（用于 ATV Voice） |
| `v1/crates/core` | MIT | 零 OS 依赖共享核心：HID 描述符解析、`0416:0602` / `FIBER0D` / `ATV Voice` / HID mSBC 协议状态机与 BLE 语音协议按结构有序识别（`select_ble_voice_protocol`）、`InputSource` 健康度模型、手势/保持/九键/九宫格/动作链引擎、四角单应透视矫正、Schema v2 配置与 `0.3.x` 无损迁移、脱敏诊断 |
| `v1/crates/runtime` | MIT | 桌面运行时：按键分发引擎（手势、应用层、连发与按住不放、浮层、九键/九宫格/动作链）、语音会话、聊天框聚焦、`0416:0602` USB 会话、平台抽象 `Platform`，以及 CLI 与主程序之间的本地控制通道 |
| `v1/crates/cli` | MIT | 单二进制 `10remotehub-cli`：直接读写配置，写入后通知正在运行的主程序重新载入 |
| `v1/crates/ffi-mobile` | MIT | 面向 Android（Kotlin/JNI）与 iOS（Swift）的移动端桥接层：封好 `0416:0602` OTG、`FIBER0D`、`ATV Voice`、`HID mSBC`、通用 BLE HID、WAV 打包、九键词库与配置迁移 |
| `v1/crates/ble-hci-direct` | MIT | 基于 `nusb` 的外接蓝牙棒直连栈（含 `0BDA:*` 固件搬运与注册、BLE Central、SMP、GATT） |
| `v1/crates/hal-{macos,windows}` | MIT | 各桌面平台采集、原按键屏蔽、键鼠/AX/UIA 注入、音频路由、系统原生轻量浮窗（macOS AppKit `NSPanel` / Windows Win32 + `gdiplus.dll` 分层窗口，覆盖语音、轻提示、鼠标移动、九键、九宫格、应用切换器 6 类高频浮窗）与原生文件对话框（macOS `NSSavePanel`/`NSOpenPanel`、Windows COM `IFileSaveDialog`/`IFileOpenDialog`）。Windows 内置带本机令牌鉴权与受保护驱动暂存目录的 `WinUHid` / `KeyTap` 通道、带卡死检测与脱敏日志（`logs/window-toggle.log`）的 `toggle_app` 分层切窗，以及 WASAPI 虚拟麦克风写入线程（`wasapi.rs`，`vmic_state.rs` 崩溃补恢复）；macOS 提供默认麦克风切换落盘恢复与受控制台用户校验、限流的 `remotehub-mac-helper` `ReloadAudio` 虚拟麦自愈（四类遥控器见 [docs/REMOTE-TYPES.md](docs/REMOTE-TYPES.md)） |
| `v1/crates/hal-linux` | MIT | Linux 与 Android-Root 平台层：`evdev`（`EVIOCGRAB`）采集、`/dev/uinput`（X11/Wayland 通用）+ `xdotool` 注入、PipeWire/PulseAudio 零驱动虚拟麦克风（含 `virtual-mic-restore.json` 崩溃落盘恢复与启动失败回滚）、XDG 静默自启动、X11 前台/窗口控制、`udev` 规则与 `remotehub-rootd` 守护进程（Ubuntu 编译与自动化测试通过，待实体遥控器真机验收） |
| `v1/crates/phone-remote` | MIT | 微信 / 手机局域网扫码遥控电脑服务：WebSocket 协议 v2、配对鉴权与握手前限流、白名单应用/文件门控、内嵌面板配置真源同步，以及带时长/断流/关开关看门狗的语音桥接；停服 / 换配对码时只关发送方向并停止执行被踢连接的指令，监听全部地址时跳过 `127.0.0.1` 已被占的端口，运行记录写 `logs/phone-remote.log`（文字只记字数） |
| `v1/crates/win-driver-service` | MIT | Windows 轻量化安装期与按需 WinUSB 管理服务（预写 GUID → 安装 → 校验上线 → 卸载自动还原） |
| `v1/apps/desktop` | MIT | Tauri v2 桌面主程序（React + TypeScript + Vite，中英文 i18n；6 类高频浮窗走系统原生轻量窗口，仅键位速查保留按需网页浮窗并在闲置 30 秒后自动释放）与 NSIS `Setup.exe`（内置 VB-CABLE + MIT `WinUHid`）/ macOS `Setup.pkg`（Apple Developer ID 正式签名与 Apple 官方公证）/ Linux `.deb` 打包 |
| `v1/apps/android` | MIT | Kotlin + Compose 原生安卓与安卓电视通用应用（最低 Android 7.0 / API 24，支持 `arm64-v8a` 与 `armeabi-v7a`，内置 `libremotehub_ffi.so` 与 `libremotehub_rootd.so`，支持 USB OTG、BLE GATT、无障碍改键、虚拟鼠标、框选导航、毛玻璃浮层、离线九键输入法、OpenAI 兼容 ASR、可选 Root `evdev/uinput` 增强、局域网「飞鼠遥控器」小程序扫码被控、Android TV 横屏/方向键适配、DeX / 外接多屏手势浮层跟随、含照片的配置备份导入导出与手机→电视无线推送/网页配置后台/CLI 接口，以及官网 Cloudflare 优先 + GitHub / 公益线路自动回退的签名校验在线更新） |
| `v1/apps/ios` | MIT | *(阶段 3，雏形)* SwiftUI 伴侣与 BLE 私有语音 / 快捷指令工具 |

## 2. 核心不变量

1. **按键健康度与语音健康度严格解耦**：`SourceStatus` 分别记录 `keys: ChannelHealth` 与 `voice: ChannelHealth`。禁止仅凭空 Raw Input 钩子假报 `keys = Ready`，禁止因语音接口失败连坐中断按键采集。
2. **所有内部驱动与协议全黑盒**：前端界面只消费 `ChannelHealth` 的大白话提示和恢复按钮枚举，禁止将底层驱动名/接口号直接暴露为主界面主文案。
3. **配置向前兼容**：`remotes.json` Schema v2 可直接加载并无损迁移 `0.3.x` 配置（含自动移除运行时 `is_fixed_model` 特判、将旧 `app` 动作升级为 `toggle_app`）。
4. **隐私与去品牌红线**：日志只落盘白名单枚举和数值错误码；遥控器/接收器/蓝牙棒用 ID 称呼，只有谷歌遥控器（`18D1:9450`）与小米万能遥控器（`2717:32B8`）可以写名字。
5. **对系统的改动必须能恢复**：临时切换默认麦克风、静音其他程序等，先落盘记录再动手，结束时恢复；崩溃或被结束后，下次启动按记录补恢复。只处理自己这条链路上的问题；要改识别软件设置或系统权限时才提示用户。
6. **更新只信签名清单**：电脑端与 Android 的安装包哈希与版本号均须通过内置发布者公钥验证的 `SHA256SUMS.txt.sig` 或 `latest.json.sig` 绑定核验（配置备份导入禁止覆盖更新源地址，防止降级或指向恶意源）；官方发布附件下载优先走官网 Cloudflare Pages（`core::updater::OFFICIAL_SITE_DOWNLOAD_BASE`），不通或未同步时自动顺延至 GitHub 直连与代下载线路（`core::updater::GITHUB_DOWNLOAD_MIRRORS` / Android `AppUpdater.DOWNLOAD_MIRRORS`），检查更新在默认 GitHub API 不可达时自动回退官网签名 `latest.json`，线路只转发字节，不改变校验。

## 3. 移动端能力边界（Android 已通过小米 14 实机验证并提供正式版 APK；iOS 为规划）

- **Android 支持范围（聚焦第 1、2、3 类，第 4 类蓝牙棒直连遥控器在安卓端不做支持）**：
  - **非 Root**：第 1 类（`UsbManager` OTG 独占 USB 接收器，全键 + 语音完整可用）、第 2 类（`AccessibilityService` 全局改键/屏蔽原键）、第 3 类（系统可见键改键 + `BluetoothGatt` 直连 `ATV Voice` 语音）；语音经 `InputMethodService` 直接上屏（无需虚拟麦克风）。
  - **Root / Shizuku（可选增强）**：复用 Linux `evdev + uinput` 静态 Rust 守护进程（`libremotehub_rootd.so`），补齐第 2/3 类内核级全键抓取、原键屏蔽与硬件级键鼠注入。
- **iOS / iPadOS**：遵守系统沙盒边界，定位为 `CoreBluetooth` BLE 私有语音转写 + 快捷指令（`AppIntents`）触发 + 前台控制与配置伴侣，不承诺后台全局改键或 USB 私有驱动。
