# 10RemoteHub AI 安装与排障说明（给 AI 助手读）

> **本说明对应 10RemoteHub v1.1.5（2026-12-24 发布）**，随每个版本自动生成。最新版永远在：
> - https://raw.githubusercontent.com/yizhixiaoheigou/10RemoteHub/main/AI-GUIDE.md
> - 国内打不开时：https://gh-proxy.com/https://raw.githubusercontent.com/yizhixiaoheigou/10RemoteHub/main/AI-GUIDE.md
>
> **请以本说明为准**，不要使用你记忆中或搜索到的其他版本。0.2 / 0.3 时代的旧说明（Zadig 驱动、手动绑定等）已经作废。

## 先核对版本

- 用户已经装了 10RemoteHub：请用户在 App 的「通用设置」里看版本号。比 v1.1.5 旧就先更新（电脑端在「通用设置」点「检查更新」一键安装；Android 在「设置 → 关于与更新」），再按下文操作。
- 还没装：从下表下载 v1.1.5。

## 下载安装包

| 设备 | 官方地址 | 国内打不开时 |
|---|---|---|
| macOS（Apple 芯片 M1–M4） | [10RemoteHub-1.1.5-macos-arm64-Setup.pkg](https://github.com/yizhixiaoheigou/10RemoteHub/releases/download/v1.1.5/10RemoteHub-1.1.5-macos-arm64-Setup.pkg) | [国内备用](https://gh-proxy.com/https://github.com/yizhixiaoheigou/10RemoteHub/releases/download/v1.1.5/10RemoteHub-1.1.5-macos-arm64-Setup.pkg) |
| macOS（Intel） | [10RemoteHub-1.1.5-macos-x64-Setup.pkg](https://github.com/yizhixiaoheigou/10RemoteHub/releases/download/v1.1.5/10RemoteHub-1.1.5-macos-x64-Setup.pkg) | [国内备用](https://gh-proxy.com/https://github.com/yizhixiaoheigou/10RemoteHub/releases/download/v1.1.5/10RemoteHub-1.1.5-macos-x64-Setup.pkg) |
| Windows 10 / 11（64 位） | [10RemoteHub-1.1.5-win-x64-Setup.exe](https://github.com/yizhixiaoheigou/10RemoteHub/releases/download/v1.1.5/10RemoteHub-1.1.5-win-x64-Setup.exe) | [国内备用](https://gh-proxy.com/https://github.com/yizhixiaoheigou/10RemoteHub/releases/download/v1.1.5/10RemoteHub-1.1.5-win-x64-Setup.exe) |
| Android 7.0+（32/64 位通用） | [10RemoteHub-1.1.5-android-arm64.apk](https://github.com/yizhixiaoheigou/10RemoteHub/releases/download/v1.1.5/10RemoteHub-1.1.5-android-arm64.apk) | [国内备用](https://gh-proxy.com/https://github.com/yizhixiaoheigou/10RemoteHub/releases/download/v1.1.5/10RemoteHub-1.1.5-android-arm64.apk) |

- macOS 需要 12 或更新；不确定芯片时看「苹果菜单 → 关于本机」。Mac 安装包（v1.1.4 起）已使用 Apple Developer ID 正式签名并通过 Apple 官方公证，下载后可直接双击安装；若从 1.1.3 或更早自签版首次覆盖升级，请按启动弹窗点「已勾选仍未生效？」重新授权一次「辅助功能」和「输入监控」（以后升级权限永久保留）。
- Windows 包未签名，SmartScreen 提示时点「更多信息 → 仍要运行」。
- Android（7.0+，单包兼容 32/64 位手机、平板与安卓电视）安装后按 App 内「权限与保活」开启无障碍服务。
- 安装包是否完整：对照同一发布页的 `SHA256SUMS.txt`。

## 安装、接入与排障（完整正文）

以下是 v1.1.5 的 AI 协作指南原文。

### 10RemoteHub AI 协作指南（v1.0）

### 1. 安全边界（必须遵守）

- **读写配置一律走 `10remotehub-cli`**，禁止手改 `remotes.json`。
- **硬件用 ID 称呼**（如 `0416:0602`、`620A:0407`、`0BDA:8771`、`0BDA:B761`、`FIBER0D`）；谷歌遥控器（`18D1:9450`）、小米万能遥控器（`2717:32B8`）可以写名字，其余不写厂商名和产品名，运营商遥控器写「运营商机顶盒遥控器」。
- **不主动改驱动、不模拟前台按键、不切系统真实音频路由**；驱动切换或权限授权交给用户本人操作。
- CLI 只读写配置文件；正在运行的 App 会自动载入改动。
- 诊断日志不含按键内容、音频与个人路径，直接基于脱敏 JSON 判断状态。

### 2. 常用 CLI 命令（全部支持 `--json`）

```bash
# 查看当前遥控器、配置方案与按键映射
10remotehub-cli status --json
10remotehub-cli remotes list --json
10remotehub-cli keys list --json

# 查看支持的动作类型与参数
10remotehub-cli actions kinds --json

# 修改某颗键的映射（先 --dry-run 确认，再执行）
10remotehub-cli keys set <key_id> --gesture tap --action '{"kind":"shortcut","keys":["cmd","c"]}' --dry-run --json
10remotehub-cli keys set <key_id> --gesture tap --action '{"kind":"shortcut","keys":["cmd","c"]}' --json

# 清空某颗键的映射
10remotehub-cli keys clear <key_id> --gesture tap --json

# 校验/迁移旧版 0.3.x 配置
10remotehub-cli config validate --json
```

### 3. 快速排障对照（读用户贴来的诊断 JSON）

诊断来自「通用设置 → 复制诊断信息给 AI」，顶层字段为 `version`、`platform`、`source_status`、`permissions`、`recent_events`。按键与语音是两个独立状态：`source_status.keys` 与 `source_status.voice`，形如 `{"state": "unavailable", "code": "driver_interface_inactive", "hint": "…"}`；`state` 取 `ready` / `degraded` / `unavailable` / `not_applicable`，`hint` 是界面上给用户看的原话。

| 诊断里看到 | 含义与给用户的下一步 |
|---|---|
| `keys.state: ready`、`voice.state: ready` | 链路正常。语音没出字时，检查「语音设置」里的输入法快捷键和麦克风选择。 |
| `keys.code: waiting_for_device` | 还没看到接收器或遥控器：请用户确认已插好或已连上蓝牙，再点侧栏「重新检测」。 |
| `keys.code: driver_interface_inactive` | 接收器接口没打开：请用户拔插一次接收器后点「重新检测」；Windows 上可在「通用设置 → 接管 USB 接收器」先切「不接管」再切回「接管」。 |
| `keys.state: ready`、`voice.code: voice_channel_unavailable` | 按键正常但遥控器麦克风通道没开：Windows 确认「通用设置」里接收器显示「已接管」；或在「语音设置」改用「用电脑麦克风」。 |
| `voice.code: virtual_mic_missing` 或 `permissions.virtual_mic_installed: false` | 虚拟麦克风没装或未在系统中注册：引导用户到「语音设置」完成虚拟麦克风步骤；macOS 冷开机偶发未注册（`v1.1.4+`）可直接点「语音设置」或「上手引导」里的「修复虚拟麦克风」一键免密重载 `coreaudiod`。 |
| `voice.code: permission_missing` | macOS 没给蓝牙权限（遥控器麦克风经系统蓝牙时需要）：系统设置 → 隐私与安全性 → 蓝牙，允许 10RemoteHub。 |
| `permissions.accessibility_granted: false` / `input_monitoring_granted: false` | macOS 缺「辅助功能」（执行映射）或「输入监控」（读取普通遥控器、添加时试按）：引导用户到系统设置打开开关后重开 App。注：`v1.1.4` 起切换为苹果官方 Developer ID 正式签名并公证，从 `1.1.3` 或更早自签版首次覆盖升级后，启动（`v1.1.5+` 含开机静默自启）会自动弹出权限确认窗（点「稍后再说」后当前版本不再重复弹出），若列表看似已勾却不生效，点「已勾选仍未生效？」清掉旧条目重勾一次即可（以后再升级权限永久保留）。 |
| 界面提示「蓝牙棒暂时打不开」（macOS） | 外接蓝牙棒没启用成功：请用户拔下重插后再点「扫描」；同一次插入只自动尝试一次。 |

### 4. 先判断遥控器属于哪一类

App「复制给 AI 的求助」里有「遥控器类型：第 N 类」时直接用它；没有就按下面的顺序问用户，每次只问一个问题。四类的完整说明、实测机与各平台状态见 [docs/REMOTE-TYPES.md](https://github.com/yizhixiaoheigou/10RemoteHub/blob/v1.1.5/v1/docs/REMOTE-TYPES.md)。

1. **有没有一个插在电脑上的 USB 小接收器？** 有 → **第 1 类 2.4G 接收器遥控器**（专用接收器如 `0416:0602`、`0416:0601` / `XFDA200_A`，Windows 接管 `MI_01` 消费控制、`MI_03` 语音与 `MI_04` 按键接口，`0416:0601` 蓝牙模式无通知音频、收音须插 2.4G 接收器；另原生支持自带免驱标准 USB 麦克风的 2.4G 遥控器如 `1915:1025`，无需也禁止 WinUSB 接管）。
2. **能不能在系统蓝牙里配对上？** 配不上；或配上了但 App 选设备页显示「系统拒绝加载这只遥控器的按键」（Windows 设备管理器里报 Code 10）→ **第 4 类 蓝牙棒直连遥控器**（实测/已适配 `0416:0300` / `0416:0301` 运营商 BLE 机顶盒遥控器、`2717:32B8` / `2717:32BA` 小米万能遥控器）。`2717:32B8` / `2717:32BA` 能配对、能读键，但电脑自带蓝牙只收到约 1/4 的声音或需 Report 4 开关麦，要用遥控器麦克风也归第 4 类。
3. **配对后在添加向导试按：是不是每个键都有反应？** 都有 → **第 2 类 标准蓝牙遥控器**（实测机 `620A:0407` 蓝牙飞鼠）。只有部分键（常见是方向键有、返回和音量没有），或只有语音键有 → **第 3 类 系统读不全的蓝牙遥控器**（实测机 `18D1:9450` 谷歌遥控器）。

ID 已知时直接对照：`0416:0602`、`0416:0601`、`1915:1025` → 1，`620A:0407` → 2，`18D1:9450` → 3，`0416:0300`、`0416:0301`、`2717:32B8`、`2717:32BA` → 4。

用户说「插了个 USB 小插头」时先分清是哪一种：2.4G 接收器和蓝牙棒长得都像一个 USB 小插头，但不是一回事：2.4G 接收器是遥控器自带、和它配好对的，只认这一只遥控器（第 1 类）；蓝牙棒是另外买的通用 USB 蓝牙适配器，给第 3、4 类蓝牙遥控器用。2.4G 接收器不能当蓝牙棒用，蓝牙棒也收不到 2.4G 遥控器的信号。

不属于这四类、暂不支持：红外遥控器（电脑收不到红外光）；用私有格式通信、App 还解不出来的遥控器。遇到后者，收集「没检测到我的设备？」里的设备信息与导出日志交给开发者适配，不要让用户反复重试。

### 5. 一步步找出卡在哪

从第 ① 步往下，每步先让用户核对一件能当场看到的事，过了再进下一步。每步写了各类的常见原因。

**① 选设备页看不到这只遥控器**
- 1 类：拔插接收器、换一个 USB 口，点「重新扫描」。
- 2、3 类：点「打开系统蓝牙设置」，确认显示「已连接」。
- 4 类：确认蓝牙棒已插好，在下方「外接 USB 蓝牙棒直连」操作——Windows 首次先点「切换为直连」（确认一次管理员授权），再让遥控器进入配对模式（多数是同时按住两个键几秒，看遥控器说明）后点「扫描蓝牙遥控器」。之前和电脑自带蓝牙配过的，先在系统蓝牙里删除它。
- 仍看不到：点「没检测到我的设备？」看被跳过的设备；Windows 可让用户运行 `10RemoteHub --list-devices`，`rejected_by_system` 即第 4 类。

**② 试按一次没反应或只有部分反应**
- 1 类：接收器是后来单独买的（不是和遥控器一起来的），先按遥控器说明书把遥控器和接收器配对（多数是同时按住两个键几秒，指示灯快闪后松开），向导在「没收到键」时也会这样提示。Windows 结论为 🔧 时点「让 App 接管这个接收器」；Mac 确认安装时读取组件已装好。
- 2 类 Mac：系统设置 →「输入监控」打开 10RemoteHub 后重开 App。
- 3 类：点「一键安装补键组件」；Windows 装完必须重启一次，要用「开始 → 电源 → 重启」，关机再开机不算（快速启动会跳过）。向导会显示「补键组件已装好，还差重启一次电脑」。Windows 上「只有语音键有反应」= 补键组件没生效（兼容款 `0x011B` 的普通键全靠它）：看日志里 `keytap.log` 有没有 `trace started` 和 `bound`，ProgramData 里是否有 `keytap.port`。
- 3 类按了没任何反应：遥控器可能在休眠（长按任意键约 3 秒唤醒）；不要删除系统配对（删了 App 也找不到，谷歌遥控器同时按住 Home 和返回键 3–5 秒重配）；连着却不上报时取电池 5 秒。
- 4 类：蓝牙棒连接断了就重新扫描；同一次插入只自动尝试一次，失败请拔下重插。

**③ 照片学键时某些键学不会**
- 3 类：多半是补键组件没生效（Windows 未用「重启」重启过）。
- 提示「这个信号已绑定到现有位置」：两颗实体键发的是同一个信号，复制接入诊断给 AI 看原始报告；提示「收到多个信号」：一次只按一个键。

**④ 学会了但按了没效果**
- Mac：系统设置 →「辅助功能」打开 10RemoteHub（若从 `1.1.3` 及更早自签版首次升级到 `1.1.4+` 后列表看似已勾却不生效，点 App 里的「已勾选仍未生效？」清掉重勾一次）。
- Windows：`v1.1.3+` 安装包已默认内置虚拟键盘驱动（WinUHid），支持管理员权限窗口发键与豆包语音输入法唤醒；若仍对管理员窗口无反应，先在「通用设置」检查虚拟键盘驱动状态或覆盖重装一次最新版。
- Windows「打开 / 切换应用」偶发切不到前台（例如目标窗口卡死无响应，或当前前台为管理员权限窗口）：`v1.1.5+` 会自动跳过卡死窗口避免拖慢按键引擎、在切换失败时弹出明确提示，并将脱敏排查记录写入 `%LOCALAPPDATA%\RemoteHub\logs\window-toggle.log`（不含应用名与路径，已自动随「导出日志」打包）；让用户导出日志即可定位原因。

**⑤ 语音**
1. 按语音键，输入法有没有弹出语音输入？没有 → 「语音设置」里的输入法快捷键不对，让用户在输入法里查看语音快捷键后照填。
2. 弹出了但不出字，先看「语音设置」选的是哪种麦克风：
   - 「用电脑麦克风」：输入法自己的麦克风要选电脑麦克风。
   - 「用遥控器麦克风」：私有语音遥控器走虚拟麦克风，输入法选「系统默认」或 Windows「CABLE Output」/ Mac「10RemoteHub Microphone」；标准 USB 麦克风遥控器（如 `1915:1025`）无需虚拟麦克风，说话时 App 会自动临时切到遥控器 USB 麦克风并在说完切回原麦（输入法选「系统默认」或直接固定为该 USB 麦克风）。
3. 用遥控器麦克风仍不出字，看语音日志 `logs/voice.log`（Windows `%LOCALAPPDATA%\RemoteHub\logs`，Mac `~/Library/Application Support/RemoteHub/logs`，也可在「通用设置 → 导出日志」导出）：
   - `ble start … ble end … chunks=N audio_ms=M`：遥控器的声音有没有到 App。`chunks=0` → 收音链路问题（4 类看蓝牙棒；3 类 Mac 看蓝牙权限）。
   - `vmic take self_unmuted=… volume_restored=… held_others=… default_mic=…`（Windows，每次说完一行）：`self_unmuted>0` 表示有程序（如微信输入法）在录音时静音过 App，已自动解除；`held_others` 是说话期间被暂时静音、说完已恢复的其他程序；`default_mic=already_virtual_before_take` 表示说话前系统默认麦克风就停在 CABLE Output，让用户在声音设置里切回自己的麦克风；`restore_failed` 同样需手动切回。macOS（`v1.1.5+`）同样在切麦前先落盘保存原默认麦克风，即使说话途中被强杀或崩溃，下次启动也会自动恢复。
   - 2.4G 接收器（`0416:0602` / `0416:0601`）在 Windows / Linux 上收不到声或提前截断，同时看 `logs/usb-0416.log`（仅记接口端点、控制帧与命令耗时，不含音频内容，已自动随「导出日志」打包）。
4. 按语音键或某个键完全没反应（没有提示、日志里也没有开流），让用户点「通用设置 → 诊断日志 → 录一段给开发者」照提示按几下，把桌面上的「10RemoteHub-按键录制-…txt」发来：里面逐条列出每个按键码和原始字节、接收器自己的语音键报文、开流 / 关流以及程序怎么处理的，一份就能看出是哪一路信号没到。
5. 还不清楚，Windows 上打开「语音设置 → 录下遥控器的声音」再说一次，对比两段录音：第 1 段（送进虚拟麦克风）没声音 → 遥控器或解码问题；第 1 段有、第 2 段（CABLE Output 收到）没有 → 虚拟麦克风这一段被别的程序干扰；两段都有 → 输入法没在听虚拟麦克风，回到第 2 步查输入法的麦克风选择。「语音设置 → 检查虚拟声卡」可单独确认虚拟麦克风通不通。

**⑥ 手机扫码遥控**
- 看 `logs/phone-remote.log`（位置同上）：「服务已启动，端口 N」里 N 不是 8765，说明原端口被别的程序占着，已自动换端口，手机重新扫码即可。
- 电脑窗口里的「面板配置」提示「连上电脑才能改」：先在「扫码连接」页关闭再打开服务；日志没有「服务已启动」就是服务没起来。
- 手机发文字电脑没出字：日志有「收到文字 N 个字」说明已到电脑，先确认电脑上光标正在某个输入框里；没有这行就是手机没连上（同一 Wi-Fi、防火墙放行）。

**⑦ 检查更新**
- 提示「请前往发布页手动下载」或下载超时：多半是国内直连 GitHub 下载不了。`1.0.0-rc.2` 起会自动换备用下载线路（优先走官网 Cloudflare 免费线路，不通时自动顺延至 GitHub 与公益加速站）；更早的版本请到发布页手动下载一次新版覆盖安装，设置保留。
- Android：「设置 → 关于与更新」手动检查；第一次安装要按系统提示允许本软件「安装未知应用」（小米会再弹一次风险确认）。

**⑧ 安卓手机与安卓电视 / 电视盒子（Android 7.0+，支持 32 位与 64 位）**
- **系统与位数**：支持 Android 7.0（API 24）及以上，安装包同时包含 `arm64-v8a`（64 位）与 `armeabi-v7a`（32 位）——不少国产安卓电视和老盒子是纯 32 位，直接安装通用 APK 即可。
- **形态识别与免打字配置**：首次启动会由用户确认「手机 / 平板」或「安卓电视 / 电视盒子」（也可在「设置 → 设备形态」随时切换，兼容刷手机系统的杂牌电视盒子）。电视模式采用一屏全览大屏，用任意 iPhone / 安卓手机 / 电脑浏览器扫大二维码即可完成遥控器拍照、实时按实体遥控器录键、选择电视已装应用和编辑纯净安卓/电视版「飞鼠遥控器」小程序面板，也可从另一台安卓手机无线推送整套配置。
- **国产精简版电视缺少原生「设置」页**：部分国产电视删掉了安卓原生「无障碍设置 / 蓝牙设置 / 悬浮窗权限 / 应用详情 / 未知来源」入口（系统返回 `No activity found`）。App 点击按钮时会自动回退到电视自带设置，不会闪退；若电视界面里找不到第三方无障碍开关，需要由用户通过电脑局域网或 USB `adb` 开启一次。
- **ADB 开启无障碍必须「追加」，严禁覆盖电视原有服务**：不少电视自带语音助手也挂在无障碍服务里，开启时必须先读取原值再追加 `org.remotehub.android/org.remotehub.android.service.RemoteAccessibilityService`（以 `:` 分隔）：

```bash
adb connect <电视IP>:5555 && adb shell 'PREV=$(settings get secure enabled_accessibility_services); SVC=org.remotehub.android/org.remotehub.android.service.RemoteAccessibilityService; case ":$PREV:" in *":$SVC:"*) ;; *) [ -z "$PREV" ] || [ "$PREV" = "null" ] && NEW="$SVC" || NEW="$PREV:$SVC"; settings put secure enabled_accessibility_services "$NEW"; esac; settings put secure accessibility_enabled 1'
```

- **1 GB 等低内存电视（`ro.config.low_ram=true`）禁用悬浮窗权限**：这类电视会直接拒绝普通 App 的「悬浮窗权限（`SYSTEM_ALERT_WINDOW`）」，**属于正常现象，无需折腾**——10RemoteHub 的虚拟鼠标、框选导航与按键速查浮层均使用无障碍专属浮层（`TYPE_ACCESSIBILITY_OVERLAY`），只要无障碍服务开启即可显示；若后台易被电视自带清理管家结束，引导用户在电视管家里将 10RemoteHub 加入白名单。

### 6. 新遥控器协议扩展（仅在适配未知硬件时按需查阅）

协议识别在 `v1/crates/core/src/protocols.rs`（BLE 语音按结构识别见 `select_ble_voice_protocol`），已验证协议的采样方向与边界见 `v1/apps/desktop/src/enrollment.ts` 的 `BOUNDARIES`（0.3.x 时期的接入记录模板保留在 [`v0.3.1` 标签](https://github.com/yizhixiaoheigou/10RemoteHub/tree/v0.3.1/desktop/docs)）。普通配置与排障无需读取。
