//! 局域网 WebSocket 服务：握手、配对鉴权、消息路由、单线程有序输入执行、断连兜底。
//!
//! 线程模型：
//! - 一个监听线程接受连接；
//! - 每个连接一个读线程（阻塞读 + 短超时轮询停止信号），写操作经由该连接的写句柄加锁完成；
//! - 一个输入线程独占 [`InputController`]，所有键鼠/语音/启动指令按到达顺序串行执行，
//!   保证 `mouse_down → mouse_move → mouse_up` 不乱序。

use crate::config::{DesktopConfig, PairedPhone, PhoneModesBundle, PublicApp, DEFAULT_PORT, PORT_SCAN_END};
use crate::input::{InputController, MouseButton, Platform};
use crate::net::{detect_hostname, detect_local_ipv4s};
use crate::protocol::{self as proto, err, msg};
use crate::qr::encode_qr_svg;
use crate::voice::{self, VoiceSession, VoiceSink};
use crate::ws::{self, WsFrame};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const MAX_CLIENTS: usize = 4;
/// 握手前并发线程上限（含正在握手与已连接），防止局域网未鉴权连接洪峰耗尽线程。
pub const MAX_CONCURRENT_HANDLERS: usize = MAX_CLIENTS * 2;
/// 单个来源 IP 允许同时持有的未鉴权/握手中连接上限（Audit P1-7）。
pub const MAX_UNAUTHED_PER_IP: usize = 2;
const PRE_AUTH_MAX_WS_BYTES: usize = 64 * 1024;
/// 输入工作线程有界队列上限，避免平台慢调用时无限积压内存。
pub const WORKER_QUEUE_CAPACITY: usize = 512;
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
pub const MAX_TEXT_BYTES: usize = 32 * 1024;
const READ_POLL: Duration = Duration::from_millis(250);
/// 被踢后最多再等手机关闭这么久（期间只读空、不执行指令）。
const KICK_DRAIN: Duration = Duration::from_secs(1);
const VOICE_WATCHDOG_POLL: Duration = Duration::from_millis(50);
const HEARTBEAT_IDLE: Duration = Duration::from_secs(25);
const HEARTBEAT_PONG_TIMEOUT: Duration = Duration::from_secs(10);
const AUTH_FAIL_DELAY: Duration = Duration::from_millis(350);
const REPLY_TIMEOUT: Duration = Duration::from_secs(8);
const IP_CACHE_TTL: Duration = Duration::from_secs(5);
/// 键鼠权限查一次管多久（鼠标移动消息很密，不每条都问系统）。
const INPUT_CHECK_TTL: Duration = Duration::from_secs(1);
/// 没有键鼠权限时，同一台手机多久提醒一次。
const INPUT_BLOCKED_NOTIFY_GAP: Duration = Duration::from_secs(3);

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClientInfo {
    pub conn_id: u64,
    /// 握手前为 `connecting`；之后为客户端自报的 `weixin` / `ios` / `android` / …
    pub client_kind: String,
    pub peer: String,
    pub connected_at_ms: u64,
    pub authed: bool,
    /// 手机在 client_hello 里声明认识的新消息（老版本手机没有这一项）。
    #[serde(skip)]
    pub features: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModesSummary {
    pub custom_count: usize,
    pub overlay_count: usize,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Status {
    pub enabled: bool,
    pub running: bool,
    pub version: String,
    pub os: String,
    pub hostname: String,
    pub host_ip: String,
    pub all_ips: Vec<String>,
    pub port: u16,
    pub preferred_port: u16,
    pub token: String,
    pub pair_uri: String,
    pub qr_svg: String,
    pub clients: Vec<ClientInfo>,
    pub paired: Vec<PairedPhone>,
    pub apps: Vec<crate::config::LaunchableApp>,
    pub voice_enabled: bool,
    pub voice_ready: bool,
    pub phone_modes: Option<ModesSummary>,
    /// 已导入、等手机连上再加进去的配置数。
    pub pending_import: usize,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone)]
pub enum ServerEvent {
    StatusChanged,
    ClientPaired { client_kind: String },
    ClientLeft { client_kind: String },
    AuthFailed { peer: String },
}

pub type EventCallback = Arc<dyn Fn(ServerEvent) + Send + Sync>;

enum Task {
    Exec {
        conn_id: u64,
        msg: Value,
        reply: Option<mpsc::Sender<Option<Value>>>,
    },
    ConnClosed {
        conn_id: u64,
    },
    CancelVoice,
    Shutdown,
}

#[derive(Debug, Clone, Copy)]
struct VoiceLimits {
    max_duration: Duration,
    idle_timeout: Duration,
    max_session_bytes: usize,
}

impl Default for VoiceLimits {
    fn default() -> Self {
        Self {
            max_duration: voice::MAX_SESSION_DURATION,
            idle_timeout: voice::VOICE_IDLE_TIMEOUT,
            max_session_bytes: voice::MAX_SESSION_BYTES,
        }
    }
}

struct Shared {
    config_path: Option<PathBuf>,
    config: Mutex<DesktopConfig>,
    version: String,
    hostname: String,
    bind_host: String,
    platform: Arc<dyn Platform>,
    voice: Arc<dyn VoiceSink>,
    voice_limits: Mutex<VoiceLimits>,
    running: AtomicBool,
    stopping: AtomicBool,
    bound_port: AtomicU16,
    last_error: Mutex<Option<String>>,
    next_conn_id: AtomicU64,
    /// 每次踢掉所有连接（停服务、换配对码、断开全部）加一；连接线程据此停止执行指令。
    kick_epoch: AtomicU64,
    active_handlers: AtomicUsize,
    unauthed_per_ip: Mutex<HashMap<IpAddr, usize>>,
    clients: Mutex<HashMap<u64, ClientInfo>>,
    writers: Mutex<HashMap<u64, Arc<Mutex<TcpStream>>>>,
    ip_cache: Mutex<Option<(Instant, Vec<String>)>>,
    /// 路径 → base64 PNG（None 表示取过但没有）。图标不随时间变化，进程内缓存即可。
    icon_cache: Mutex<HashMap<String, Option<String>>>,
    on_event: Mutex<Option<EventCallback>>,
}

impl Shared {
    fn emit(&self, ev: ServerEvent) {
        let cb = lock(&self.on_event).clone();
        if let Some(cb) = cb {
            cb(ev);
        }
    }

    fn ips(&self) -> Vec<String> {
        let mut cache = lock(&self.ip_cache);
        if let Some((at, ips)) = cache.as_ref() {
            if at.elapsed() < IP_CACHE_TTL {
                return ips.clone();
            }
        }
        let ips = detect_local_ipv4s();
        *cache = Some((Instant::now(), ips.clone()));
        ips
    }

    fn voice_ready(&self) -> bool {
        self.voice.is_ready()
    }

    /// 动态检查当前是否允许手机语音（电脑端实时关闭语音开关后立即生效，不等重连）。
    fn voice_allowed_now(&self) -> bool {
        lock(&self.config).voice_enabled && self.voice_ready()
    }

    fn voice_limits(&self) -> VoiceLimits {
        *lock(&self.voice_limits)
    }

    fn caps(&self) -> Vec<&'static str> {
        let mut caps = vec![
            "keyboard",
            "mouse",
            "text",
            "shortcut",
            "media",
            "actions",
            "launch_app",
            "clipboard",
            "mode_sync",
        ];
        if self.platform.supports_app_icons() {
            caps.push("app_icons");
        }
        caps.push("common_actions");
        if self.platform.supports_actions() {
            caps.push("act");
        }
        if self.platform.supports_window_ops() {
            caps.push("window_ops");
        }
        if self.platform.supports_shortcuts() {
            caps.push("mac_shortcuts");
        }
        if lock(&self.config).voice_enabled && self.voice_ready() {
            caps.push("voice");
        }
        caps
    }

    fn persist(&self, cfg: &mut DesktopConfig) {
        match &self.config_path {
            Some(path) => {
                if let Err(e) = cfg.save(path) {
                    log::error!("{e}");
                    *lock(&self.last_error) = Some(e);
                }
            }
            None => cfg.ensure_valid(),
        }
    }

    fn status(&self) -> Status {
        let cfg = lock(&self.config).clone();
        let all_ips = self.ips();
        let host_ip = cfg
            .preferred_ip
            .as_ref()
            .filter(|ip| all_ips.contains(ip))
            .cloned()
            .or_else(|| all_ips.first().cloned())
            .unwrap_or_else(|| "127.0.0.1".to_string());
        let running = self.running.load(Ordering::SeqCst);
        let bound = self.bound_port.load(Ordering::SeqCst);
        let port = if bound > 0 { bound } else { cfg.preferred_port };
        let pair_uri = proto::pair_uri(&host_ip, port, &cfg.token);
        let qr_svg = encode_qr_svg(&pair_uri).unwrap_or_default();
        // 电脑端自己的配置编辑器不是手机，界面和菜单栏里不列它
        let mut clients: Vec<ClientInfo> = lock(&self.clients)
            .values()
            .filter(|c| c.client_kind != EDITOR_CLIENT)
            .cloned()
            .collect();
        clients.sort_by_key(|c| c.connected_at_ms);
        Status {
            enabled: cfg.enabled,
            running,
            version: self.version.clone(),
            os: self.platform.os().to_string(),
            hostname: self.hostname.clone(),
            host_ip,
            all_ips,
            port,
            preferred_port: cfg.preferred_port,
            token: cfg.token.clone(),
            pair_uri,
            qr_svg,
            clients,
            paired: cfg.paired.clone(),
            apps: cfg.apps.clone(),
            voice_enabled: cfg.voice_enabled,
            voice_ready: self.voice_ready(),
            phone_modes: cfg.phone_modes.as_ref().map(|m| ModesSummary {
                custom_count: m.custom_modes.len(),
                overlay_count: m.mode_overlays.len(),
                updated_at_ms: m.updated_at_ms,
            }),
            pending_import: cfg.pending_import.as_ref().map_or(0, |b| b.custom_modes.len()),
            last_error: lock(&self.last_error).clone(),
        }
    }

    fn hello(&self) -> Value {
        let apps: Vec<PublicApp> = lock(&self.config).public_apps();
        proto::envelope(
            msg::HELLO,
            json!({
                "protocol": proto::PROTOCOL_VERSION,
                "os": self.platform.os(),
                "version": self.version,
                "hostname": self.hostname,
                "caps": self.caps(),
                "apps": apps,
                "auth_required": true,
                // 电脑没给键鼠权限时为 false，手机提示去授权（老手机忽略此项）。
                "input_allowed": self.platform.input_allowed(),
                "server_app": "10remotehub",
                // 本系统能做的「常用动作」名，手机端只显示这些。
                "common_actions": crate::keys::common_action_names_for_os(self.platform.os()),
            }),
            None,
        )
    }

    fn broadcast(&self, value: &Value) {
        let text = value.to_string();
        let writers: Vec<Arc<Mutex<TcpStream>>> = lock(&self.writers).values().cloned().collect();
        for w in writers {
            let _ = ws::send_ws_text(&mut *lock(&w), &text);
        }
    }

    /// 发给除 `except` 以外所有已配对的连接。
    fn broadcast_authed_except(&self, except: u64, value: &Value) {
        let text = value.to_string();
        let targets: Vec<u64> = lock(&self.clients)
            .iter()
            .filter(|(id, c)| **id != except && c.authed)
            .map(|(id, _)| *id)
            .collect();
        let writers: Vec<Arc<Mutex<TcpStream>>> = {
            let w = lock(&self.writers);
            targets.iter().filter_map(|id| w.get(id).cloned()).collect()
        };
        for w in writers {
            let _ = ws::send_ws_text(&mut *lock(&w), &text);
        }
    }

    fn supports_import(&self, conn_id: u64) -> bool {
        lock(&self.clients)
            .get(&conn_id)
            .is_some_and(|c| c.authed && c.features.iter().any(|f| f == MODES_IMPORT))
    }

    /// 这台手机认识「导入配置」且电脑上有待送的配置：取出（清空）并生成要发的事件。
    fn take_import_for(&self, conn_id: u64) -> Option<Value> {
        if !self.supports_import(conn_id) {
            return None;
        }
        let bundle = {
            let mut cfg = lock(&self.config);
            let b = cfg.pending_import.take()?;
            self.persist(&mut cfg);
            b
        };
        log::info!("已把导入的 {} 个配置送到手机", bundle.custom_modes.len());
        self.emit(ServerEvent::StatusChanged);
        Some(import_event(&bundle))
    }

    /// 只关发送方向：先发出的 `server_closing` / 关闭帧随 FIN 一起送达手机。直接 `Shutdown::Both`
    /// 在 Windows 上会在手机读到通知前把连接重置掉。读方向由各连接线程排空后再关（见 `connection_loop`）。
    fn kick_all(&self) {
        self.kick_epoch.fetch_add(1, Ordering::SeqCst);
        let writers: Vec<Arc<Mutex<TcpStream>>> = lock(&self.writers).values().cloned().collect();
        for w in writers {
            let mut s = lock(&w);
            let _ = ws::send_ws_close(&mut *s);
            let _ = s.shutdown(Shutdown::Write);
        }
    }
}

struct Running {
    accept: Option<JoinHandle<()>>,
    worker: Option<JoinHandle<()>>,
    worker_tx: mpsc::SyncSender<Task>,
}

pub struct Server {
    shared: Arc<Shared>,
    running: Mutex<Option<Running>>,
}

impl Server {
    pub fn new(
        config: DesktopConfig,
        config_path: Option<PathBuf>,
        version: impl Into<String>,
        platform: Arc<dyn Platform>,
        voice: Arc<dyn VoiceSink>,
    ) -> Self {
        Self::with_bind_host(config, config_path, version, "0.0.0.0", platform, voice)
    }

    pub fn with_bind_host(
        mut config: DesktopConfig,
        config_path: Option<PathBuf>,
        version: impl Into<String>,
        bind_host: impl Into<String>,
        platform: Arc<dyn Platform>,
        voice: Arc<dyn VoiceSink>,
    ) -> Self {
        config.ensure_valid();
        Self {
            shared: Arc::new(Shared {
                config_path,
                config: Mutex::new(config),
                version: version.into(),
                hostname: detect_hostname(),
                bind_host: bind_host.into(),
                platform,
                voice,
                voice_limits: Mutex::new(VoiceLimits::default()),
                running: AtomicBool::new(false),
                stopping: AtomicBool::new(false),
                bound_port: AtomicU16::new(0),
                last_error: Mutex::new(None),
                next_conn_id: AtomicU64::new(1),
                kick_epoch: AtomicU64::new(0),
                active_handlers: AtomicUsize::new(0),
                unauthed_per_ip: Mutex::new(HashMap::new()),
                clients: Mutex::new(HashMap::new()),
                writers: Mutex::new(HashMap::new()),
                ip_cache: Mutex::new(None),
                icon_cache: Mutex::new(HashMap::new()),
                on_event: Mutex::new(None),
            }),
            running: Mutex::new(None),
        }
    }

    pub fn set_event_callback(&self, cb: EventCallback) {
        *lock(&self.shared.on_event) = Some(cb);
    }

    pub fn status(&self) -> Status {
        self.shared.status()
    }

    pub fn config(&self) -> DesktopConfig {
        lock(&self.shared.config).clone()
    }

    /// 修改配置并落盘，然后通知界面刷新。
    /// 若关闭了 `voice_enabled`，立即向工作线程发取消指令，终止任何进行中的手机语音会话。
    pub fn update_config<R>(&self, f: impl FnOnce(&mut DesktopConfig) -> R) -> R {
        let (out, voice_disabled) = {
            let mut cfg = lock(&self.shared.config);
            let was_voice = cfg.voice_enabled;
            let out = f(&mut cfg);
            let now_voice = cfg.voice_enabled;
            self.shared.persist(&mut cfg);
            (out, was_voice && !now_voice)
        };
        if voice_disabled {
            self.stop_active_voice();
        }
        self.shared.emit(ServerEvent::StatusChanged);
        out
    }

    /// 立即结束当前正在进行的手机语音会话（释放虚拟麦克风并恢复原默认输入）。
    pub fn stop_active_voice(&self) {
        if let Some(running) = lock(&self.running).as_ref() {
            let _ = running.worker_tx.send(Task::CancelVoice);
        }
    }

    /// 覆盖语音会话看门狗上限（仅供集成测试快速验证超时与字节超限，避免等待 60 秒）。
    #[doc(hidden)]
    pub fn set_voice_limits_for_test(
        &self,
        max_duration: Duration,
        idle_timeout: Duration,
        max_session_bytes: usize,
    ) {
        *lock(&self.shared.voice_limits) = VoiceLimits {
            max_duration,
            idle_timeout,
            max_session_bytes,
        };
    }

    /// 可打开项变化后通知已连接的手机重新拉取列表。
    pub fn notify_apps_changed(&self) {
        let apps = lock(&self.shared.config).public_apps();
        self.shared
            .broadcast(&proto::event("apps_changed", json!({ "apps": apps })));
    }

    /// 导入配置文件：先存进「待送」，有认识这种消息的手机连着就立刻送过去（送达即清空），
    /// 否则等下一台手机连上时再送。返回这次已经送到的手机数。
    pub fn import_layouts(&self, bundle: PhoneModesBundle) -> usize {
        self.update_config(|cfg| match cfg.pending_import.as_mut() {
            Some(existing) => existing.custom_modes.extend(bundle.custom_modes),
            None => cfg.pending_import = Some(bundle),
        });
        let targets: Vec<(u64, Arc<Mutex<TcpStream>>)> = {
            let clients = lock(&self.shared.clients);
            let writers = lock(&self.shared.writers);
            clients
                .values()
                .filter(|c| c.authed && c.features.iter().any(|f| f == MODES_IMPORT))
                .filter_map(|c| writers.get(&c.conn_id).map(|w| (c.conn_id, Arc::clone(w))))
                .collect()
        };
        if targets.is_empty() {
            return 0;
        }
        let Some(bundle) = self.update_config(|cfg| cfg.pending_import.take()) else {
            return 0;
        };
        let ev = import_event(&bundle);
        targets.iter().filter(|(_, w)| send(w, &ev).is_ok()).count()
    }

    /// 换新配对码：所有已连接手机立即断开，需要重新扫码。
    pub fn regenerate_token(&self) {
        self.update_config(|cfg| cfg.token = crate::config::generate_token());
        self.shared.kick_all();
    }

    pub fn disconnect_all(&self) {
        self.shared.kick_all();
    }

    pub fn is_running(&self) -> bool {
        self.shared.running.load(Ordering::SeqCst)
    }

    pub fn start(&self) -> Result<Status, String> {
        let mut guard = lock(&self.running);
        if guard.is_some() {
            return Ok(self.shared.status());
        }
        let preferred = lock(&self.shared.config).preferred_port;
        let listener = match bind_with_fallback(&self.shared.bind_host, preferred) {
            Ok(l) => l,
            Err(e) => {
                *lock(&self.shared.last_error) = Some(e.clone());
                self.shared.emit(ServerEvent::StatusChanged);
                return Err(e);
            }
        };
        let port = listener
            .local_addr()
            .map_err(|e| format!("无法获取监听端口：{e}"))?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("设置监听失败：{e}"))?;
        if port != preferred && preferred != 0 {
            log::warn!("端口 {preferred} 已被占用，改用 {port}");
        }
        self.shared.stopping.store(false, Ordering::SeqCst);
        self.shared.bound_port.store(port, Ordering::SeqCst);
        self.shared.running.store(true, Ordering::SeqCst);
        *lock(&self.shared.last_error) = None;

        let (worker_tx, worker_rx) = mpsc::sync_channel::<Task>(WORKER_QUEUE_CAPACITY);
        let worker_shared = Arc::clone(&self.shared);
        let worker = thread::Builder::new()
            .name("squirrel-input".into())
            .spawn(move || run_worker(worker_shared, worker_rx))
            .map_err(|e| format!("启动输入线程失败：{e}"))?;
        let accept_shared = Arc::clone(&self.shared);
        let accept_tx = worker_tx.clone();
        let accept = thread::Builder::new()
            .name("squirrel-accept".into())
            .spawn(move || run_accept(accept_shared, listener, accept_tx))
            .map_err(|e| format!("启动监听线程失败：{e}"))?;
        *guard = Some(Running {
            accept: Some(accept),
            worker: Some(worker),
            worker_tx,
        });
        drop(guard);
        log::info!("服务已启动，端口 {port}");
        self.shared.emit(ServerEvent::StatusChanged);
        Ok(self.shared.status())
    }

    pub fn stop(&self) {
        let Some(mut running) = lock(&self.running).take() else {
            return;
        };
        self.shared.stopping.store(true, Ordering::SeqCst);
        self.shared
            .broadcast(&proto::event("server_closing", json!({})));
        self.shared.kick_all();
        if let Some(h) = running.accept.take() {
            let _ = h.join();
        }
        let _ = running.worker_tx.send(Task::Shutdown);
        if let Some(h) = running.worker.take() {
            let _ = h.join();
        }
        self.shared.running.store(false, Ordering::SeqCst);
        self.shared.bound_port.store(0, Ordering::SeqCst);
        log::info!("服务已停止");
        self.shared.emit(ServerEvent::StatusChanged);
    }

    pub fn restart(&self) -> Result<Status, String> {
        self.stop();
        self.start()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 客户端声明支持「把电脑上导入的配置加进手机」的特性名。
pub const MODES_IMPORT: &str = "modes_import";
/// 电脑端「配置」页里嵌的编辑器（就是手机端编辑页）连本机时报的客户端类型。
pub const EDITOR_CLIENT: &str = "desktop";

fn import_event(bundle: &PhoneModesBundle) -> Value {
    proto::event(
        MODES_IMPORT,
        json!({ "modes": bundle, "count": bundle.custom_modes.len() }),
    )
}

fn bind_with_fallback(host: &str, preferred: u16) -> Result<TcpListener, String> {
    if preferred == 0 {
        return TcpListener::bind((host, 0)).map_err(|e| format!("绑定端口失败：{e}"));
    }
    let mut candidates = vec![preferred];
    candidates.extend((DEFAULT_PORT..=PORT_SCAN_END).filter(|p| *p != preferred));
    let mut last = String::new();
    for port in candidates {
        if loopback_taken(host, port) {
            last = format!("{port}: 本机地址 127.0.0.1 已被其他程序占用");
            continue;
        }
        match TcpListener::bind((host, port)) {
            Ok(l) => return Ok(l),
            Err(e) => last = format!("{port}: {e}"),
        }
    }
    Err(format!(
        "端口 {preferred} 和 {DEFAULT_PORT}–{PORT_SCAN_END} 都被占用（{last}）"
    ))
}

/// 绑在全部地址（`0.0.0.0`）上时，别的程序只占了 `127.0.0.1` 的同一端口，绑定照样成功，
/// 但电脑端窗口里的配置面板连 `127.0.0.1` 会连到那个程序，误报「连上电脑才能改」（12-09 实际遇到）。
/// 所以先确认本机地址的这个端口空着，否则换下一个端口。
fn loopback_taken(host: &str, port: u16) -> bool {
    let wildcard = host.parse::<IpAddr>().is_ok_and(|ip| ip.is_unspecified());
    wildcard && TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_err()
}

struct HandlerSlot(Arc<Shared>);

impl HandlerSlot {
    fn try_acquire(shared: &Arc<Shared>) -> Option<Self> {
        let mut cur = shared.active_handlers.load(Ordering::SeqCst);
        loop {
            if cur >= MAX_CONCURRENT_HANDLERS {
                return None;
            }
            match shared.active_handlers.compare_exchange(
                cur,
                cur + 1,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return Some(Self(Arc::clone(shared))),
                Err(next) => cur = next,
            }
        }
    }
}

impl Drop for HandlerSlot {
    fn drop(&mut self) {
        self.0.active_handlers.fetch_sub(1, Ordering::SeqCst);
    }
}

struct PreAuthSlot {
    shared: Arc<Shared>,
    ip: IpAddr,
}

impl PreAuthSlot {
    fn try_acquire(shared: &Arc<Shared>, ip: IpAddr) -> Option<Self> {
        let mut map = lock(&shared.unauthed_per_ip);
        let entry = map.entry(ip).or_insert(0);
        if *entry >= MAX_UNAUTHED_PER_IP {
            return None;
        }
        *entry += 1;
        Some(Self {
            shared: Arc::clone(shared),
            ip,
        })
    }
}

impl Drop for PreAuthSlot {
    fn drop(&mut self) {
        let mut map = lock(&self.shared.unauthed_per_ip);
        if let Some(cnt) = map.get_mut(&self.ip) {
            *cnt = cnt.saturating_sub(1);
            if *cnt == 0 {
                map.remove(&self.ip);
            }
        }
    }
}

fn run_accept(shared: Arc<Shared>, listener: TcpListener, worker_tx: mpsc::SyncSender<Task>) {
    while !shared.stopping.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, peer)) => {
                let Some(slot) = HandlerSlot::try_acquire(&shared) else {
                    log::warn!("握手前并发连接数已满（{}），拒绝 {}", MAX_CONCURRENT_HANDLERS, peer.ip());
                    let _ = stream.shutdown(Shutdown::Both);
                    continue;
                };
                let Some(pre_auth) = PreAuthSlot::try_acquire(&shared, peer.ip()) else {
                    log::warn!(
                        "来源 {} 未鉴权并发连接数已达上限（{}），拒绝连接",
                        peer.ip(),
                        MAX_UNAUTHED_PER_IP
                    );
                    let _ = stream.shutdown(Shutdown::Both);
                    continue;
                };
                let s = Arc::clone(&shared);
                let tx = worker_tx.clone();
                if let Err(e) = thread::Builder::new()
                    .name(format!("squirrel-conn-{}", peer.port()))
                    .spawn(move || {
                        let _slot = slot;
                        handle_connection(s, stream, peer, tx, Some(pre_auth));
                    })
                {
                    log::warn!("创建连接线程失败：{e}");
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(30));
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::Interrupted
                        | io::ErrorKind::TimedOut
                ) =>
            {
                log::warn!("单个连接握手前断开，继续监听: {e}");
                thread::sleep(Duration::from_millis(30));
            }
            Err(e) => {
                log::error!("监听中断: {e}");
                *lock(&shared.last_error) = Some(format!("监听中断：{e}"));
                shared.running.store(false, Ordering::SeqCst);
                shared.emit(ServerEvent::StatusChanged);
                break;
            }
        }
    }
}

fn send(writer: &Arc<Mutex<TcpStream>>, value: &Value) -> io::Result<()> {
    ws::send_ws_text(&mut *lock(writer), &value.to_string())
}

fn handle_connection(
    shared: Arc<Shared>,
    stream: TcpStream,
    peer: SocketAddr,
    worker_tx: mpsc::SyncSender<Task>,
    mut pre_auth: Option<PreAuthSlot>,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let mut reader = stream;
    if ws::accept_websocket(&mut reader).is_err() {
        return;
    }
    let writer = match reader.try_clone() {
        Ok(w) => Arc::new(Mutex::new(w)),
        Err(_) => return,
    };

    let conn_id = shared.next_conn_id.fetch_add(1, Ordering::SeqCst);
    {
        let mut clients = lock(&shared.clients);
        if clients.len() >= MAX_CLIENTS {
            drop(clients);
            let _ = send(&writer, &proto::error(err::SERVER_BUSY, "连接数已满", None));
            let _ = ws::send_ws_close(&mut *lock(&writer));
            return;
        }
        clients.insert(
            conn_id,
            ClientInfo {
                conn_id,
                client_kind: "connecting".into(),
                peer: peer.ip().to_string(),
                connected_at_ms: now_ms(),
                authed: false,
                features: Vec::new(),
            },
        );
    }
    lock(&shared.writers).insert(conn_id, Arc::clone(&writer));
    shared.emit(ServerEvent::StatusChanged);

    let hello = shared.hello();
    let mut kind: Option<String> = None;
    if send(&writer, &hello).is_ok() {
        let _ = reader.set_read_timeout(Some(READ_POLL));
        kind = connection_loop(
            &shared,
            &mut reader,
            &writer,
            peer,
            conn_id,
            &worker_tx,
            &mut pre_auth,
        );
    }

    lock(&shared.clients).remove(&conn_id);
    lock(&shared.writers).remove(&conn_id);
    let _ = worker_tx.send(Task::ConnClosed { conn_id });
    let _ = reader.shutdown(Shutdown::Both);
    if let Some(k) = kind {
        log::info!("{k} 断开（{}）", peer.ip());
        shared.emit(ServerEvent::ClientLeft { client_kind: k });
    }
    shared.emit(ServerEvent::StatusChanged);
}

/// 返回已鉴权客户端的类型（未鉴权返回 None）。
fn connection_loop(
    shared: &Arc<Shared>,
    reader: &mut TcpStream,
    writer: &Arc<Mutex<TcpStream>>,
    peer: SocketAddr,
    conn_id: u64,
    worker_tx: &mpsc::SyncSender<Task>,
    pre_auth: &mut Option<PreAuthSlot>,
) -> Option<String> {
    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    let mut authed: Option<String> = None;
    let mut input_gate = InputGate::default();
    let mut ws_state = ws::WsFragmentState::default();
    let mut last_activity = Instant::now();
    let mut ping_sent_at: Option<Instant> = None;
    let my_epoch = shared.kick_epoch.load(Ordering::SeqCst);
    let mut kicked_at: Option<Instant> = None;
    let mut pre_auth_pings: u8 = 0;

    loop {
        // 被踢（停服务 / 换配对码 / 断开全部）后不再执行任何指令，只把手机发来的数据读空，
        // 等手机关闭或 KICK_DRAIN 到时再断，避免 Windows 上未读数据触发重置、冲掉已发出的通知。
        if kicked_at.is_none()
            && (shared.stopping.load(Ordering::SeqCst) || shared.kick_epoch.load(Ordering::SeqCst) != my_epoch)
        {
            kicked_at = Some(Instant::now());
        }
        if kicked_at.is_some_and(|t| t.elapsed() >= KICK_DRAIN) {
            return authed;
        }
        if authed.is_none() && Instant::now() >= deadline {
            let _ = send(writer, &proto::error(err::AUTH_FAILED, "配对超时", None));
            let _ = ws::send_ws_close(&mut *lock(writer));
            return None;
        }
        let read_res = if authed.is_some() {
            ws::read_ws_frame_with_state(reader, &mut ws_state)
        } else {
            ws::read_ws_frame_with_limit(reader, &mut ws_state, PRE_AUTH_MAX_WS_BYTES)
        };
        let frame = match read_res {
            Ok(f) => {
                last_activity = Instant::now();
                ping_sent_at = None;
                f
            }
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                if kicked_at.is_some() {
                    continue;
                }
                if authed.is_some() {
                    if let Some(sent_at) = ping_sent_at {
                        if sent_at.elapsed() >= HEARTBEAT_PONG_TIMEOUT {
                            log::warn!("连接 {} 心跳超时，判定半断线并断开", peer.ip());
                            return authed;
                        }
                    } else if last_activity.elapsed() >= HEARTBEAT_IDLE {
                        if ws::send_ws_ping(&mut *lock(writer), b"hb").is_err() {
                            return authed;
                        }
                        ping_sent_at = Some(Instant::now());
                    }
                }
                continue;
            }
            Err(_) => return authed,
        };
        // 读帧时可能正好被踢：执行前再查一次，不能让踢人之后到达的指令漏过去。
        if kicked_at.is_none()
            && (shared.stopping.load(Ordering::SeqCst) || shared.kick_epoch.load(Ordering::SeqCst) != my_epoch)
        {
            kicked_at = Some(Instant::now());
        }
        if kicked_at.is_some() {
            if matches!(frame, WsFrame::Close) {
                return authed;
            }
            continue;
        }
        let text = match frame {
            WsFrame::Text(t) => t,
            WsFrame::Binary(_) | WsFrame::Pong(_) => continue,
            WsFrame::Ping(p) => {
                if authed.is_none() {
                    if pre_auth_pings >= 3 {
                        continue;
                    }
                    pre_auth_pings += 1;
                }
                if ws::send_ws_pong(&mut *lock(writer), &p).is_err() {
                    return authed;
                }
                continue;
            }
            WsFrame::Close => {
                let _ = ws::send_ws_close(&mut *lock(writer));
                return authed;
            }
        };
        let parsed: Value = match serde_json::from_str::<Value>(&text) {
            Ok(v) if v.is_object() => v,
            _ => {
                if send(writer, &proto::error(err::BAD_REQUEST, "消息必须是 JSON 对象", None)).is_err() {
                    return authed;
                }
                continue;
            }
        };
        let id_owned = parsed.get("id").and_then(Value::as_str).map(str::to_string);
        let mid = id_owned.as_deref();
        let Some(mtype) = parsed.get("type").and_then(Value::as_str).map(str::to_string) else {
            if send(writer, &proto::error(err::BAD_REQUEST, "缺少消息 type", mid)).is_err() {
                return authed;
            }
            continue;
        };

        if mtype == msg::CLIENT_HELLO {
            let Some(data) = parsed.get("data").and_then(Value::as_object) else {
                let _ = send(writer, &proto::error(err::BAD_REQUEST, "client_hello.data 格式错误", mid));
                continue;
            };
            let expected = lock(&shared.config).token.clone();
            let supplied = data.get("token").and_then(Value::as_str).unwrap_or("");
            if supplied != expected {
                thread::sleep(AUTH_FAIL_DELAY);
                let _ = send(writer, &proto::error(err::AUTH_FAILED, "配对码错误", mid));
                let _ = ws::send_ws_close(&mut *lock(writer));
                log::warn!("配对码错误，断开 {}", peer.ip());
                shared.emit(ServerEvent::AuthFailed { peer: peer.ip().to_string() });
                return None;
            }
            let kind = data
                .get("client")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string();
            let features: Vec<String> = data
                .get("features")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            if let Some(c) = lock(&shared.clients).get_mut(&conn_id) {
                c.client_kind = kind.clone();
                c.authed = true;
                c.features = features;
            }
            // 电脑端窗口里的配置编辑器也走这条连接，它不是手机，不记进「配对过的手机」。
            if kind != EDITOR_CLIENT {
                let mut cfg = lock(&shared.config);
                cfg.record_paired(&kind, now_ms());
                shared.persist(&mut cfg);
            }
            if send(writer, &proto::ack(mid)).is_err() {
                return None;
            }
            log::info!("{kind} 已连接（{}）", peer.ip());
            authed = Some(kind.clone());
            let _ = pre_auth.take();
            shared.emit(ServerEvent::ClientPaired { client_kind: kind });
            shared.emit(ServerEvent::StatusChanged);
            continue;
        }

        if mtype == msg::PING {
            if authed.is_none() {
                if pre_auth_pings >= 3 {
                    continue;
                }
                pre_auth_pings += 1;
            }
            let t = parsed.get("data").and_then(|d| d.get("t"));
            if send(writer, &proto::pong(t)).is_err() {
                return authed;
            }
            continue;
        }

        if authed.is_none() {
            if send(writer, &proto::error(err::AUTH_FAILED, "请先配对", mid)).is_err() {
                return None;
            }
            continue;
        }

        match mtype.as_str() {
            msg::LIST_APPS => {
                let apps = lock(&shared.config).public_apps();
                if send(writer, &proto::envelope(msg::LIST_APPS, json!({ "apps": apps }), mid)).is_err() {
                    return authed;
                }
                continue;
            }
            msg::APP_ICON => {
                if send(writer, &app_icon_reply(shared, &parsed, mid)).is_err() {
                    return authed;
                }
                continue;
            }
            msg::MODES_SYNC => {
                for reply in handle_modes_sync(shared, conn_id, &parsed, mid) {
                    if send(writer, &reply).is_err() {
                        return authed;
                    }
                }
                // 手机刚连上会先同步一次布局：趁这时把电脑上导入的配置送过去。
                if let Some(ev) = shared.take_import_for(conn_id) {
                    if send(writer, &ev).is_err() {
                        return authed;
                    }
                }
                continue;
            }
            msg::LIST_SHORTCUTS => {
                let names = if shared.platform.supports_shortcuts() { shared.platform.list_shortcuts() } else { Vec::new() };
                if send(writer, &proto::envelope(msg::LIST_SHORTCUTS, json!({ "names": names }), mid)).is_err() {
                    return authed;
                }
                continue;
            }
            msg::FILE_BEGIN | msg::FILE_CHUNK | msg::FILE_END => {
                if send(writer, &proto::error(err::UNSUPPORTED, "文件互传暂未开放", mid)).is_err() {
                    return authed;
                }
                continue;
            }
            _ => {}
        }

        if let Some(ev) = input_gate.check(shared, &mtype) {
            if send(writer, &ev).is_err() {
                return authed;
            }
        }

        let needs_reply = mid.is_some() || matches!(mtype.as_str(), msg::LAUNCH_APP | msg::CLIPBOARD_PULL);
        if needs_reply {
            let (tx, rx) = mpsc::channel();
            if worker_tx
                .send(Task::Exec { conn_id, msg: parsed, reply: Some(tx) })
                .is_err()
            {
                return authed;
            }
            if let Ok(Some(resp)) = rx.recv_timeout(REPLY_TIMEOUT) {
                if send(writer, &resp).is_err() {
                    return authed;
                }
            }
        } else if matches!(mtype.as_str(), msg::MOUSE_MOVE | msg::MOUSE_WHEEL) {
            // 高频相对位移/滚轮在队列满时直接丢弃多余帧做背压，绝不拖死键鼠释放与语音收尾。
            match worker_tx.try_send(Task::Exec { conn_id, msg: parsed, reply: None }) {
                Ok(()) | Err(mpsc::TrySendError::Full(_)) => {}
                Err(mpsc::TrySendError::Disconnected(_)) => return authed,
            }
        } else if worker_tx
            .send(Task::Exec { conn_id, msg: parsed, reply: None })
            .is_err()
        {
            return authed;
        }
    }
}

/// 手机能发来的动作种类。其余（输入文本、动作链…）一律不收。
/// 「打开 App」「打开文件」里手机给的只是编号：路径由电脑端按自己记下的（在「配置」里选过的）换出来，手机发来的路径不认。
const PHONE_ACTION_KINDS: [&str; 9] = [
    "shortcut",
    "common",
    "minimize_window",
    "close_window",
    "quit_app",
    "toggle_app",
    "file",
    "mac_shortcut",
    "mouse",
];

/// `act`：data 就是 10RemoteHub 的 Action JSON，交给它的后端执行（`Platform::run_action`）。
/// `toggle_app` / `file` 的 target 是编号：换成路径后，程序照 10RemoteHub 的「打开 / 收起 App」，文件和文件夹照「打开文件」。
fn run_act(
    shared: &Arc<Shared>,
    input: &mut InputController<dyn Platform>,
    data: &serde_json::Map<String, Value>,
) -> Result<Option<Value>, (&'static str, String)> {
    let kind = data.get("kind").and_then(Value::as_str).unwrap_or("");
    if !PHONE_ACTION_KINDS.contains(&kind) {
        return Err((err::UNSUPPORTED, format!("不支持的动作：{kind}")));
    }
    let target = data.get("target").and_then(Value::as_str).unwrap_or("");
    let action = match kind {
        "toggle_app" | "file" => {
            let Some(app) = lock(&shared.config).resolve_app(target).cloned() else {
                return Err((err::APP_NOT_ALLOWED, format!("未授权的 app: {target}")));
            };
            let lower = app.path.to_ascii_lowercase();
            let is_program = [".app", ".exe", ".lnk"].iter().any(|ext| lower.ends_with(ext));
            json!({ "kind": if is_program { "toggle_app" } else { "file" }, "target": app.path })
        }
        "mac_shortcut" if target.trim().is_empty() || target.chars().count() > 255 || target.chars().any(|c| (c as u32) < 32) => {
            return Err((err::BAD_REQUEST, "快捷指令名称无效".to_string()));
        }
        _ => Value::Object(data.clone()),
    };
    let failed = match kind {
        "common" => err::UNSUPPORTED,
        "toggle_app" | "file" | "mac_shortcut" => err::LAUNCH_FAILED,
        _ => err::INTERNAL,
    };
    input.platform().run_action(&action).map(|_| None).map_err(|e| (failed, e))
}

/// 每条连接的键鼠权限提醒：没权限时系统会把键鼠事件悄悄丢掉，手机上看起来就是「按了没反应」。
/// 收到键鼠类消息时查一下（带缓存），没权限就隔一阵发 `input_blocked`；权限恢复后发一次 `input_allowed`。
#[derive(Default)]
struct InputGate {
    checked_at: Option<Instant>,
    allowed: bool,
    notified_at: Option<Instant>,
    blocked: bool,
}

impl InputGate {
    fn check(&mut self, shared: &Shared, mtype: &str) -> Option<Value> {
        let is_input = matches!(
            mtype,
            msg::KEYBOARD
                | msg::MOUSE_MOVE
                | msg::MOUSE_CLICK
                | msg::MOUSE_DOWN
                | msg::MOUSE_UP
                | msg::MOUSE_WHEEL
                | msg::MOUSE_LEGACY
                | msg::TEXT
                | msg::SHORTCUT
                | msg::MEDIA
                | msg::ACTION
                | msg::ACT
                | msg::COMMON
                | msg::WINDOW
        );
        if !is_input {
            return None;
        }
        let now = Instant::now();
        if self.checked_at.is_none_or(|t| now.duration_since(t) >= INPUT_CHECK_TTL) {
            self.allowed = shared.platform.input_allowed();
            self.checked_at = Some(now);
        }
        if self.allowed {
            if self.blocked {
                self.blocked = false;
                self.notified_at = None;
                return Some(proto::event("input_allowed", json!({})));
            }
            return None;
        }
        self.blocked = true;
        if self.notified_at.is_some_and(|t| now.duration_since(t) < INPUT_BLOCKED_NOTIFY_GAP) {
            return None;
        }
        self.notified_at = Some(now);
        Some(proto::event("input_blocked", json!({ "os": shared.platform.os() })))
    }
}

/// 可打开项图标：只按白名单 id 取，路径不出电脑。在连接线程里做，不占用输入线程。
fn app_icon_reply(shared: &Arc<Shared>, parsed: &Value, mid: Option<&str>) -> Value {
    let app_id = parsed
        .get("data")
        .and_then(|d| d.get("app_id"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let Some(app) = lock(&shared.config).resolve_app(&app_id).cloned() else {
        return proto::error(err::APP_NOT_ALLOWED, &format!("未授权的 app: {app_id}"), mid);
    };
    let cached = lock(&shared.icon_cache).get(&app.path).cloned();
    let icon = match cached {
        Some(v) => v,
        None => {
            let v = shared
                .platform
                .app_icon_png(&app.path, proto::APP_ICON_SIZE)
                .map(|png| ws::base64_encode(&png));
            lock(&shared.icon_cache).insert(app.path.clone(), v.clone());
            v
        }
    };
    match icon {
        Some(png) => proto::envelope(msg::APP_ICON, json!({ "app_id": app_id, "png": png }), mid),
        None => proto::error(err::UNSUPPORTED, "没有可用的图标", mid),
    }
}

/// 配置同步（手机和电脑端编辑器都走这里）。**配置存在电脑上，以电脑为准**（2026-12-07 用户定）：
/// - 刚连上来报到（`force:false`）：电脑上有配置 → 把电脑这份发给它，它照着显示（不管它带来的是什么、什么时候改的）；
///   电脑上还没有配置（第一次用）→ 收下它带来的当起点。
/// - 保存了改动（`force:true`，改配置时必须连着这台电脑）→ 收下，并推给其他连着的设备。
fn handle_modes_sync(shared: &Arc<Shared>, conn_id: u64, parsed: &Value, mid: Option<&str>) -> Vec<Value> {
    let Some(raw) = parsed.get("data") else {
        return mid
            .map(|_| proto::error(err::BAD_REQUEST, "modes_sync.data 格式错误", mid))
            .into_iter()
            .collect();
    };
    let Ok(mut bundle) = serde_json::from_value::<PhoneModesBundle>(raw.clone()) else {
        return mid
            .map(|_| proto::error(err::BAD_REQUEST, "modes_sync.data 格式错误", mid))
            .into_iter()
            .collect();
    };
    let force = raw.get("force").and_then(Value::as_bool).unwrap_or(false);
    bundle.v = 1;
    if bundle.app.trim().is_empty() {
        bundle.app = "feishu-remote".into();
    }
    let mut out = Vec::new();
    let mut send_back: Option<PhoneModesBundle> = None;
    let mut adopted: Option<PhoneModesBundle> = None;
    {
        let mut cfg = lock(&shared.config);
        let desk = cfg.phone_modes.as_ref().filter(|m| !m.is_empty());
        match desk {
            Some(desk) if !force => {
                if !desk.same_content(&bundle) {
                    log::info!("连上来的设备配置和电脑上的不一样，把电脑这份发给它");
                    send_back = Some(desk.clone());
                }
            }
            Some(desk) if desk.same_content(&bundle) => {}
            _ => {
                if force || !bundle.is_empty() {
                    if bundle.updated_at_ms == 0 {
                        bundle.updated_at_ms = now_ms();
                    }
                    cfg.phone_modes = Some(bundle.clone());
                    shared.persist(&mut cfg);
                    adopted = Some(bundle);
                }
            }
        }
    }
    if mid.is_some() {
        out.push(proto::ack(mid));
    }
    if let Some(desk) = send_back {
        if let Ok(v) = serde_json::to_value(&desk) {
            out.push(proto::event("modes_updated", json!({ "modes": v })));
        }
    }
    if let Some(b) = adopted {
        shared.emit(ServerEvent::StatusChanged);
        if let Ok(v) = serde_json::to_value(&b) {
            shared.broadcast_authed_except(conn_id, &proto::event("modes_updated", json!({ "modes": v })));
        }
    }
    out
}

fn end_voice_if_expired_or_disabled(shared: &Arc<Shared>, voice: &mut Option<VoiceSession>) {
    let Some(st) = voice.as_ref() else { return };
    let limits = shared.voice_limits();
    let reason = if !shared.voice_allowed_now() {
        Some("手机语音开关已关闭")
    } else if st.started_at.elapsed() >= limits.max_duration {
        Some("单次语音达到最长时长上限")
    } else if st.last_audio_at.elapsed() >= limits.idle_timeout {
        Some("长时间未收到手机音频块（疑似切网半断线）")
    } else {
        None
    };
    if let Some(reason) = reason {
        log::warn!("自动结束手机语音会话：{reason}");
        *voice = None;
        shared.voice.end();
    }
}

fn run_worker(shared: Arc<Shared>, rx: mpsc::Receiver<Task>) {
    let mut input = InputController::new(Arc::clone(&shared.platform));
    let mut voice: Option<VoiceSession> = None;
    loop {
        let next = if voice.is_some() {
            match rx.recv_timeout(VOICE_WATCHDOG_POLL) {
                Ok(task) => Some(task),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    end_voice_if_expired_or_disabled(&shared, &mut voice);
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match rx.recv() {
                Ok(task) => Some(task),
                Err(_) => break,
            }
        };
        let Some(task) = next else { continue };
        match task {
            Task::Exec { conn_id, msg, reply } => {
                let resp = execute(&shared, &mut input, &mut voice, conn_id, &msg);
                if let Some(tx) = reply {
                    let _ = tx.send(resp);
                }
            }
            Task::ConnClosed { conn_id } => {
                input.release_conn(conn_id);
                if voice.as_ref().is_some_and(|v| v.owner == conn_id) {
                    voice = None;
                    shared.voice.end();
                }
            }
            Task::CancelVoice => {
                if voice.take().is_some() {
                    shared.voice.end();
                }
            }
            Task::Shutdown => {
                input.release_all();
                if voice.take().is_some() {
                    shared.voice.end();
                }
                break;
            }
        }
        end_voice_if_expired_or_disabled(&shared, &mut voice);
    }
}

fn bounded(v: Option<&Value>, default: i32, low: i32, high: i32) -> i32 {
    v.and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f.round() as i64)))
        .unwrap_or(i64::from(default))
        .clamp(i64::from(low), i64::from(high)) as i32
}

fn truncate_utf8(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    log::warn!("文本超长被截断: {} → {} 字节", s.len(), end);
    &s[..end]
}

fn execute(
    shared: &Arc<Shared>,
    input: &mut InputController<dyn Platform>,
    voice_state: &mut Option<VoiceSession>,
    conn_id: u64,
    message: &Value,
) -> Option<Value> {
    let mtype = message.get("type").and_then(Value::as_str)?;
    let mid = message.get("id").and_then(Value::as_str);
    let empty = serde_json::Map::new();
    let data = message.get("data").and_then(Value::as_object).unwrap_or(&empty);
    let s = |k: &str, d: &'static str| -> String {
        data.get(k).and_then(Value::as_str).unwrap_or(d).to_string()
    };
    let n = |k: &str| bounded(data.get(k), 0, -10_000, 10_000);

    let result: Result<Option<Value>, (&str, String)> = match mtype {
        msg::KEYBOARD => input
            .keyboard(conn_id, &s("key", ""), &s("action", "press"))
            .map(|_| None)
            .map_err(|e| (err::INTERNAL, e)),
        msg::MOUSE_MOVE => input.mouse_move(n("dx"), n("dy")).map(|_| None).map_err(|e| (err::INTERNAL, e)),
        msg::MOUSE_CLICK => input
            .mouse_click(MouseButton::parse(&s("button", "left")), bounded(data.get("clicks"), 1, 1, 20))
            .map(|_| None)
            .map_err(|e| (err::INTERNAL, e)),
        msg::MOUSE_DOWN => input
            .mouse_down(conn_id, MouseButton::parse(&s("button", "left")))
            .map(|_| None)
            .map_err(|e| (err::INTERNAL, e)),
        msg::MOUSE_UP => input
            .mouse_up(conn_id, MouseButton::parse(&s("button", "left")))
            .map(|_| None)
            .map_err(|e| (err::INTERNAL, e)),
        msg::MOUSE_WHEEL => input.wheel(n("dx"), n("dy")).map(|_| None).map_err(|e| (err::INTERNAL, e)),
        msg::MOUSE_LEGACY => {
            let r = if s("action", "") == "click" {
                input.mouse_click(MouseButton::parse(&s("button", "left")), bounded(data.get("clicks"), 1, 1, 20))
            } else {
                input.mouse_move(n("dx"), n("dy"))
            };
            r.map(|_| None).map_err(|e| (err::INTERNAL, e))
        }
        msg::TEXT => {
            let text = s("text", "");
            // 只记字数，不记内容。
            log::info!("收到文字 {} 个字", text.chars().count());
            input
                .text(truncate_utf8(&text, MAX_TEXT_BYTES))
                .map(|_| None)
                .map_err(|e| (err::INTERNAL, e))
        }
        msg::SHORTCUT => {
            let keys: Vec<String> = data
                .get("keys")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            input.combo(&keys).map(|_| None).map_err(|e| (err::INTERNAL, e))
        }
        msg::MEDIA => input
            .media(&s("action", ""))
            .map(|_| None)
            .map_err(|e| (err::INTERNAL, e)),
        msg::ACTION => input.semantic(&s("name", "")).map(|_| None).map_err(|e| (err::INTERNAL, e)),
        msg::ACT => run_act(shared, input, data),
        msg::COMMON => input.common(&s("name", "")).map(|_| None).map_err(|e| (err::UNSUPPORTED, e)),
        msg::WINDOW => match crate::keys::WindowOp::parse(&s("op", "")) {
            Some(op) => input.window(op).map(|_| None).map_err(|e| (err::INTERNAL, e)),
            None => Err((err::BAD_REQUEST, "未知的窗口操作".to_string())),
        },
        msg::RUN_SHORTCUT => {
            let name = s("name", "");
            if name.trim().is_empty() || name.chars().count() > 255 || name.chars().any(|c| (c as u32) < 32) {
                Err((err::BAD_REQUEST, "快捷指令名称无效".to_string()))
            } else {
                input.platform().run_shortcut(&name).map(|_| Some(proto::ack(mid))).map_err(|e| (err::LAUNCH_FAILED, e))
            }
        }
        msg::LAUNCH_APP => {
            let app_id = s("app_id", "");
            let resolved = lock(&shared.config).resolve_app(&app_id).cloned();
            match resolved {
                None => Err((err::APP_NOT_ALLOWED, format!("未授权的 app: {app_id}"))),
                Some(app) => match input.platform().open(&app.path) {
                    Ok(()) => Ok(Some(proto::ack(mid))),
                    Err(e) => {
                        log::warn!("打开「{}」失败: {e}", app.name);
                        Err((err::LAUNCH_FAILED, e))
                    }
                },
            }
        }
        msg::CLIPBOARD_PUSH => {
            let text = s("text", "");
            input
                .platform()
                .clipboard_set(truncate_utf8(&text, MAX_TEXT_BYTES))
                .map(|_| None)
                .map_err(|e| (err::INTERNAL, e))
        }
        msg::CLIPBOARD_PULL => match input.platform().clipboard_get() {
            Ok(text) => Ok(Some(proto::envelope(
                msg::CLIPBOARD_DATA,
                json!({ "text": truncate_utf8(&text, MAX_TEXT_BYTES) }),
                mid,
            ))),
            Err(e) => Err((err::INTERNAL, e)),
        },
        msg::VOICE_DOWN | msg::AUDIO_CHUNK | msg::VOICE_UP => {
            if mtype == msg::VOICE_UP {
                // 即便用户刚关闭开关，也允许已开始的会话正常收尾。
                handle_voice(shared, voice_state, conn_id, mtype, data);
            } else if shared.voice_allowed_now() {
                handle_voice(shared, voice_state, conn_id, mtype, data);
            } else if voice_state.take().is_some() {
                shared.voice.end();
            }
            Ok(None)
        }
        other => {
            log::warn!("未知消息类型: {other}");
            if mid.is_some() {
                Err((err::UNSUPPORTED, format!("不支持: {other}")))
            } else {
                Ok(None)
            }
        }
    };

    match result {
        Ok(resp) => resp.or_else(|| mid.map(|id| proto::ack(Some(id)))),
        Err((code, message)) => {
            if code == err::INTERNAL {
                log::warn!("处理 {mtype} 失败: {message}");
            }
            mid.map(|id| proto::error(code, &message, Some(id)))
        }
    }
}

fn handle_voice(
    shared: &Arc<Shared>,
    state: &mut Option<VoiceSession>,
    conn_id: u64,
    mtype: &str,
    data: &serde_json::Map<String, Value>,
) {
    let session = data
        .get("session")
        .and_then(Value::as_str)
        .unwrap_or("default")
        .to_string();
    match mtype {
        msg::VOICE_DOWN => {
            let fmt = data.get("format").and_then(Value::as_object);
            let sample_rate = fmt
                .and_then(|f| f.get("sample_rate"))
                .and_then(Value::as_u64)
                .unwrap_or(16_000) as u32;
            let channels = fmt
                .and_then(|f| f.get("channels"))
                .and_then(Value::as_u64)
                .unwrap_or(1) as u16;
            if state.take().is_some() {
                shared.voice.end();
            }
            match shared.voice.start() {
                Ok(()) => {
                    let now = Instant::now();
                    *state = Some(VoiceSession {
                        owner: conn_id,
                        session,
                        total_bytes: 0,
                        sample_rate,
                        channels,
                        started_at: now,
                        last_audio_at: now,
                    })
                }
                Err(e) => log::warn!("语音会话无法开始: {e}"),
            }
        }
        msg::AUDIO_CHUNK => {
            let limits = shared.voice_limits();
            let Some(st) = state.as_mut() else { return };
            if st.owner != conn_id || st.session != session {
                return;
            }
            let b64 = data.get("bytes").and_then(Value::as_str).unwrap_or("");
            let Ok(raw) = ws::base64_decode(b64) else { return };
            if raw.is_empty() || raw.len() > voice::MAX_CHUNK_BYTES {
                return;
            }
            if st.total_bytes.saturating_add(raw.len()) > limits.max_session_bytes {
                log::warn!("手机语音会话超过字节上限（{} 字节），自动结束并恢复麦克风", limits.max_session_bytes);
                *state = None;
                shared.voice.end();
                return;
            }
            st.total_bytes += raw.len();
            st.last_audio_at = Instant::now();
            let pcm = voice::normalize_pcm_to_16k_mono(&raw, st.sample_rate, st.channels);
            if !pcm.is_empty() {
                shared.voice.push_pcm16k(&pcm);
            }
        }
        _ => {
            if state
                .as_ref()
                .is_some_and(|v| v.owner == conn_id && v.session == session)
            {
                *state = None;
                shared.voice.end();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcard_bind_skips_port_held_on_loopback_by_another_program() {
        let squatter = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = squatter.local_addr().unwrap().port();
        assert!(loopback_taken("0.0.0.0", port), "127.0.0.1 被占时应判定为占用");
        assert!(!loopback_taken("127.0.0.1", port), "只监听本机地址时不需要额外探测");
        drop(squatter);
        assert!(!loopback_taken("0.0.0.0", port), "端口空着时不应判定占用");
    }
}

