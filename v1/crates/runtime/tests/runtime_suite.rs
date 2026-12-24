use remotehub_core::model::{
    Action, AppLayer, Button, Connection, ConnectionTransport, GestureSlot, GridCell, HoldMode,
    MacroStep, MicSource, MouseAction, NineKeySpec, Profile, RawKeyPacket, RecordMode, Remote,
    RemoteLibrary, TriggerMode, VoiceConfig,
};
use remotehub_core::nine_key::PinyinDictionary;
use remotehub_core::protocols::VoiceProtocolId;
use remotehub_core::source::{ChannelHealth, SourceEvent, SourceStatus, TransportKind};
use remotehub_runtime::{
    CliIpcResponse, CliIpcServer, DetectedDevice, HudSnapshot, MAX_RECORD_MS, PermissionsSnapshot,
    PickedUiElement, PlatformBackend, RuntimeEngine, UiNotification, WindowOp, apply_gain_db,
    send_live_request,
};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct MockPlatform {
    events: Mutex<Vec<String>>,
    virtual_mic_ready: Mutex<bool>,
    explicit_ready_devices: Mutex<std::collections::BTreeSet<String>>,
    drop_output_pcm: Mutex<bool>,
    fail_ui_element: Mutex<bool>,
    fail_audio_stop: Mutex<bool>,
    live_foreground_app: Mutex<Option<String>>,
    /// What `audio_recognizer_listening` reports (`None`: the platform cannot tell).
    recognizer_listening: Mutex<Option<bool>>,
    /// Simulated post-switch settle delay (ms) before firing recognition trigger key.
    post_switch_delay_ms: Mutex<u64>,
    /// Simulated native OS app-switcher probe (`None` = unprobed, `Some(bool)` = Windows probe).
    app_switcher_open: Mutex<Option<bool>>,
    suppressed: Mutex<Vec<(u16, u16, Vec<String>)>>,
}

impl MockPlatform {
    fn log(&self, s: impl Into<String>) {
        self.events.lock().unwrap().push(s.into());
    }
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.events.lock().unwrap())
    }
}

impl PlatformBackend for MockPlatform {
    fn platform_name(&self) -> &'static str {
        "darwin"
    }
    fn send_keys(&self, keys: &[String], down: bool) -> Result<(), String> {
        self.log(format!("keys:{}:{}", keys.join("+"), if down { "down" } else { "up" }));
        Ok(())
    }
    fn tap_keys(&self, keys: &[String]) -> Result<(), String> {
        self.log(format!("tap:{}", keys.join("+")));
        Ok(())
    }
    fn send_media(&self, op: &str) -> Result<(), String> {
        self.log(format!("media:{op}"));
        Ok(())
    }
    fn scroll(&self, up: bool) -> Result<(), String> {
        self.log(format!("scroll:{}", if up { "up" } else { "down" }));
        Ok(())
    }
    fn mouse_button(&self, button: MouseAction, down: bool) -> Result<(), String> {
        self.log(format!("mouse:{button:?}:{}", if down { "down" } else { "up" }));
        Ok(())
    }
    fn mouse_double_click(&self) -> Result<(), String> {
        self.log("mouse:double");
        Ok(())
    }
    fn move_mouse_delta(&self, dx: i32, dy: i32) -> Result<(), String> {
        self.log(format!("move:{dx},{dy}"));
        Ok(())
    }
    fn type_text(&self, text: &str, enter: bool) -> Result<(), String> {
        self.log(format!("text:{text}:{enter}"));
        Ok(())
    }
    fn run_common(&self, target: &str) -> Result<(), String> {
        self.log(format!("common:{target}"));
        Ok(())
    }
    fn toggle_app(&self, path: &str) -> Result<(), String> {
        self.log(format!("toggle_app:{path}"));
        Ok(())
    }
    fn open_file(&self, path: &str, app: Option<&str>) -> Result<(), String> {
        self.log(format!("file:{path}:{app:?}"));
        Ok(())
    }
    fn window_op(&self, op: WindowOp) -> Result<(), String> {
        self.log(format!("window:{op:?}"));
        Ok(())
    }
    fn run_mac_shortcut(&self, name: &str) -> Result<(), String> {
        self.log(format!("mac_shortcut:{name}"));
        Ok(())
    }
    fn list_mac_shortcuts(&self) -> Vec<String> {
        vec!["晚安模式".into()]
    }
    fn run_ui_element(
        &self,
        application: &str,
        op: remotehub_core::model::UiElementOp,
        spec: &remotehub_core::model::UiElementSpec,
    ) -> Result<(), String> {
        self.log(format!("ui:{application}:{op:?}:{}", spec.role));
        if *self.fail_ui_element.lock().unwrap() {
            return Err("manual control missing".into());
        }
        Ok(())
    }
    fn pick_ui_element(&self) -> Result<PickedUiElement, String> {
        Err("mock".into())
    }
    fn run_app_menu(&self, application: &str, path: &[String]) -> Result<(), String> {
        self.log(format!("menu:{application}:{}", path.join("/")));
        Ok(())
    }
    fn foreground_app_id(&self) -> Option<String> {
        self.live_foreground_app.lock().unwrap().clone()
    }
    fn is_app_switcher_open(&self) -> Option<bool> {
        *self.app_switcher_open.lock().unwrap()
    }
    fn focus_chat_input(&self) -> Result<bool, String> {
        self.log("focus_chat");
        Ok(true)
    }
    fn scroll_chat_history(
        &self,
        app: &str,
        history: Option<&remotehub_core::model::UiElementSpec>,
        _composer: Option<&remotehub_core::model::UiElementSpec>,
        up: bool,
    ) -> Result<bool, String> {
        self.log(format!(
            "chat_scroll:{app}:{}:{}",
            if up { "up" } else { "down" },
            history.map_or("auto", |h| h.role.as_str())
        ));
        Ok(true)
    }
    fn audio_start(&self, gain_db: f32, _switch: bool) -> Result<(), String> {
        self.log(format!("audio_start:{gain_db}"));
        Ok(())
    }
    fn audio_start_with_device(
        &self,
        gain_db: f32,
        switch: bool,
        output_device: Option<&str>,
    ) -> Result<(), String> {
        if let Some(dev) = output_device {
            self.log(format!("audio_start_dev:{gain_db}:{dev}"));
            Ok(())
        } else {
            self.audio_start(gain_db, switch)
        }
    }
    fn audio_feed_pcm16k(&self, pcm_le16: &[u8]) -> Result<(), String> {
        self.log(format!("audio_pcm:{}", pcm_le16.len()));
        Ok(())
    }
    fn audio_feed_pcm16k_tracked(&self, pcm_le16: &[u8]) -> Result<bool, String> {
        if *self.drop_output_pcm.lock().unwrap() {
            self.log(format!("audio_pcm_dropped:{}", pcm_le16.len()));
            return Ok(false);
        }
        self.audio_feed_pcm16k(pcm_le16)?;
        Ok(true)
    }
    fn audio_stop(&self) {
        self.log("audio_stop");
    }
    fn audio_recognizer_listening(&self) -> Option<bool> {
        *self.recognizer_listening.lock().unwrap()
    }
    fn audio_post_switch_trigger_delay_ms(&self) -> u64 {
        *self.post_switch_delay_ms.lock().unwrap()
    }
    fn audio_stop_checked(&self) -> Result<(), String> {
        self.audio_stop();
        if *self.fail_audio_stop.lock().unwrap() {
            return Err("恢复默认麦克风失败".into());
        }
        Ok(())
    }
    fn is_virtual_mic_ready(&self) -> bool {
        *self.virtual_mic_ready.lock().unwrap()
    }
    fn is_audio_device_ready(&self, output_device: Option<&str>) -> Result<(), String> {
        if let Some(dev) = output_device.map(str::trim).filter(|s| !s.is_empty()) {
            if self.explicit_ready_devices.lock().unwrap().contains(dev) {
                return Ok(());
            }
        }
        if self.is_virtual_mic_ready() {
            Ok(())
        } else {
            Err("虚拟麦克风未就绪".into())
        }
    }
    fn autostart_enabled(&self) -> bool {
        false
    }
    fn set_autostart(&self, _enabled: bool) -> Result<(), String> {
        Ok(())
    }
    fn permissions_status(&self) -> PermissionsSnapshot {
        PermissionsSnapshot {
            accessibility_granted: true,
            input_monitoring_granted: true,
            virtual_mic_installed: true,
            driver_service_installed: false,
            platform: "darwin".into(),
        }
    }
    fn open_permission_settings(&self, _kind: &str) -> Result<(), String> {
        Ok(())
    }
    fn list_detected_devices(&self) -> Vec<DetectedDevice> {
        Vec::new()
    }
    fn sync_suppressed_keys(&self, v: u16, p: u16, triggers: &[String]) -> Result<(), String> {
        self.log(format!("suppress:{}", triggers.len()));
        self.suppressed
            .lock()
            .unwrap()
            .push((v, p, triggers.to_vec()));
        Ok(())
    }
    fn trigger_exclusive_takeover(&self, _enable: bool) -> Result<String, String> {
        Ok("ok".into())
    }
}

fn sample_library() -> RemoteLibrary {
    let mut cells = vec![
        GridCell {
            title: "保存".into(),
            action: Action::Shortcut {
                keys: vec!["cmd".into(), "s".into()],
            },
        },
    ];
    while cells.len() < 9 {
        cells.push(GridCell {
            title: String::new(),
            action: Action::None,
        });
    }

    let mut overrides = BTreeMap::new();
    let mut btn_ov = BTreeMap::new();
    btn_ov.insert(
        GestureSlot::Single,
        Action::MacShortcut {
            target: "编译工程".into(),
        },
    );
    overrides.insert("b-ok".to_string(), btn_ov);

    let p1 = Profile {
        id: "p1".into(),
        name: "默认".into(),
        vendor: 0x0416,
        product: 0x0602,
        image: String::new(),
        version: 1,
        buttons: vec![
            Button {
                id: "b-ok".into(),
                name: "确定".into(),
                trigger: "hid:7:40".into(),
                extra_triggers: vec![],
                action: Action::Common {
                    target: "play_pause".into(),
                },
                double_action: Action::None,
                long_action: Action::None,
                rect: [0.4, 0.4, 0.1, 0.1],
                role: "ok".into(),
                raw_packet: None,
            },
            Button {
                id: "b-grid".into(),
                name: "菜单".into(),
                trigger: "hid:7:101".into(),
                extra_triggers: vec![],
                action: Action::Grid {
                    target: "快捷面板".into(),
                    cells,
                },
                double_action: Action::None,
                long_action: Action::None,
                rect: [0.2, 0.2, 0.1, 0.1],
                role: String::new(),
                raw_packet: None,
            },
            Button {
                id: "b-nk".into(),
                name: "#".into(),
                trigger: "hid:7:204".into(),
                extra_triggers: vec![],
                action: Action::NineKey {
                    spec: NineKeySpec::default(),
                },
                double_action: Action::None,
                long_action: Action::None,
                rect: [0.6, 0.7, 0.1, 0.1],
                role: "hash".into(),
                raw_packet: None,
            },
            Button {
                id: "b-2".into(),
                name: "2".into(),
                trigger: "hid:7:31".into(),
                extra_triggers: vec![],
                action: Action::Macro {
                    target: "连招".into(),
                    steps: vec![
                        MacroStep {
                            action: Action::Common {
                                target: "copy".into(),
                            },
                            delay_ms: 0,
                        },
                        MacroStep {
                            action: Action::Text {
                                text: "hi".into(),
                                enter: true,
                            },
                            delay_ms: 0,
                        },
                    ],
                },
                double_action: Action::None,
                long_action: Action::None,
                rect: [0.3, 0.6, 0.1, 0.1],
                role: "2".into(),
                raw_packet: None,
            },
            Button {
                id: "b-voice".into(),
                name: "语音".into(),
                trigger: "hid:7:234".into(),
                extra_triggers: vec![],
                action: Action::Voice,
                double_action: Action::None,
                long_action: Action::None,
                rect: [0.4, 0.2, 0.1, 0.1],
                role: "voice".into(),
                raw_packet: None,
            },
            Button {
                id: "b-hold".into(),
                name: "Shift".into(),
                trigger: "hid:7:225".into(),
                extra_triggers: vec![],
                action: Action::Hold {
                    keys: vec!["shift".into()],
                    target: HoldMode::Hold,
                },
                double_action: Action::None,
                long_action: Action::None,
                rect: [0.1, 0.5, 0.1, 0.1],
                role: String::new(),
                raw_packet: None,
            },
            Button {
                id: "b-cycle".into(),
                name: "切换".into(),
                trigger: "hid:12:547".into(),
                extra_triggers: vec![],
                action: Action::CycleProfile,
                double_action: Action::None,
                long_action: Action::None,
                rect: [0.1, 0.1, 0.1, 0.1],
                role: String::new(),
                raw_packet: None,
            },
        ],
        app_layers: vec![AppLayer {
            id: "l1".into(),
            app_id: "com.microsoft.VSCode".into(),
            name: "VS Code".into(),
            enabled: true,
            passthrough: false,
            overrides,
        }],
    };

    let p2 = Profile {
        id: "p2".into(),
        name: "演示".into(),
        vendor: 0x0416,
        product: 0x0602,
        image: String::new(),
        version: 1,
        buttons: vec![],
        app_layers: vec![],
    };

    RemoteLibrary {
        version: 2,
        active: "r1".into(),
        settings: Default::default(),
        remotes: vec![Remote {
            id: "r1".into(),
            name: "主遥控器".into(),
            connections: vec![Connection {
                transport: ConnectionTransport::Usb,
                vendor: 0x0416,
                product: 0x0602,
                units: vec![],
                vendor_id_source: None,
            }],
            voice_protocol: Some(VoiceProtocolId::Usb04160602),
            voice: VoiceConfig {
                mic_source: MicSource::Remote,
                trigger_keys: vec!["alt".into()],
                trigger_mode: TriggerMode::Hold,
                gain_db: 6.0,
                auto_focus: true,
                app_layers_enabled: true,
                ..Default::default()
            },
            active_profile_id: "p1".into(),
            profiles: vec![p1, p2],
        }],
    }
}

#[test]
fn runtime_covers_app_layers_grid_nine_key_macro_voice_and_shutdown() {
    let dir = std::env::temp_dir().join(format!("remotehub-rt-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let dict = Arc::new(
        PinyinDictionary::parse("你好\tni hao\t5000\n吧\tba\t4000\n").unwrap(),
    );
    let platform = MockPlatform::default();
    let mut engine = RuntimeEngine::new(dir.clone(), Some(dict));
    engine.set_library(sample_library(), &platform).unwrap();
    let _ = platform.take();

    // 1. Default profile button executes play_pause
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:40".into(),
            down: true,
            raw_packet: None,
        },
        100,
        &platform,
    );
    assert_eq!(platform.take(), vec!["common:play_pause"]);

    // 2. Foreground app layer switches OK button to mac_shortcut
    engine.update_foreground_app(Some("com.microsoft.VSCode".into()));
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:40".into(),
            down: true,
            raw_packet: None,
        },
        200,
        &platform,
    );
    assert_eq!(platform.take(), vec!["mac_shortcut:编译工程"]);
    engine.update_foreground_app(None);

    // 3. Macro executes step 0 immediately and schedules remaining steps cleanly on ticks
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:31".into(),
            down: true,
            raw_packet: None,
        },
        300,
        &platform,
    );
    assert_eq!(platform.take(), vec!["common:copy"]);
    engine.tick(301, &platform);
    assert_eq!(platform.take(), vec!["text:hi:true"]);

    // 4. 9-Grid opens HUD and OK executes cell 0 (`cmd+s`)
    let (_, notes) = engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:101".into(),
            down: true,
            raw_packet: None,
        },
        400,
        &platform,
    );
    assert!(notes.iter().any(|n| matches!(n, UiNotification::KeyPressed { down: true, .. })));
    assert!(notes.iter().any(|n| matches!(n, UiNotification::HudChanged(HudSnapshot::Grid { .. }))));
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:40".into(),
            down: true,
            raw_packet: None,
        },
        450,
        &platform,
    );
    assert_eq!(platform.take(), vec!["tap:cmd+s"]);
    assert_eq!(engine.hud_snapshot(), HudSnapshot::Hidden);

    // 5. Nine-key opens, types "22" ("ba" -> "吧"), confirms and commits text
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:204".into(),
            down: true,
            raw_packet: None,
        },
        500,
        &platform,
    );
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:31".into(),
            down: true,
            raw_packet: None,
        },
        520,
        &platform,
    );
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:31".into(),
            down: true,
            raw_packet: None,
        },
        540,
        &platform,
    );
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:40".into(),
            down: true,
            raw_packet: None,
        },
        560,
        &platform,
    );
    assert_eq!(platform.take(), vec!["text:吧:false"]);

    // Close nine-key cleanly via disconnect/shutdown test later; first test voice error toast when virtual mic missing
    engine.handle_source_event(SourceEvent::Disconnected, 580, &platform);
    let _ = platform.take();
    let (cmd, notes) = engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:234".into(),
            down: true,
            raw_packet: None,
        },
        600,
        &platform,
    );
    assert_eq!(cmd, None);
    assert!(notes.iter().any(|n| matches!(n, UiNotification::Toast { is_error: true, .. })));

    // Now mark both voice channel & virtual mic ready -> voice key requests remote stream,
    // VoiceStart activates focus + audio (0dB at bridge since session applies gain once!) + alt down, 60s tick expires!
    engine.handle_source_event(
        SourceEvent::StatusChanged(remotehub_core::source::SourceStatus {
            source_id: "usb:0416:0602".into(),
            transport: remotehub_core::source::TransportKind::UsbDirect,
            keys: remotehub_core::source::ChannelHealth::Ready,
            voice: remotehub_core::source::ChannelHealth::Ready,
            exclusive_keys: true,
        }),
        650,
        &platform,
    );
    *platform.virtual_mic_ready.lock().unwrap() = true;
    *platform.live_foreground_app.lock().unwrap() = Some("com.tencent.xinWeChat".into());
    let (cmd, _) = engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:234".into(),
            down: true,
            raw_packet: None,
        },
        700,
        &platform,
    );
    assert_eq!(cmd, Some(true));
    engine.handle_source_event(SourceEvent::VoiceStart, 710, &platform);
    engine.handle_source_event(SourceEvent::VoicePcm16k(vec![0u8; 640]), 730, &platform);
    // Remote audio is held for the lead-in (REMOTE_LEAD_MS) while the input method opens.
    engine.tick(970, &platform);
    let evs = platform.take();
    assert_eq!(
        evs,
        vec!["focus_chat", "audio_start:0", "keys:alt:down", "audio_pcm:640"]
    );

    let (stop_cmd, tick_notes) = engine.tick(710 + MAX_RECORD_MS, &platform);
    assert_eq!(stop_cmd, Some(false));
    assert!(tick_notes.iter().any(|n| matches!(n, UiNotification::Toast { is_error: false, .. })));
    assert_eq!(platform.take(), vec!["audio_stop", "keys:alt:up"]);

    // 6. Hold modifier + Shutdown guarantees release + suppression clear
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:225".into(),
            down: true,
            raw_packet: None,
        },
        800,
        &platform,
    );
    assert_eq!(platform.take(), vec!["keys:shift:down"]);
    engine.shutdown(&platform);
    assert_eq!(platform.take(), vec!["keys:shift:up", "suppress:0"]);

    // 7. CycleProfile advances p1 -> p2
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:12:547".into(),
            down: true,
            raw_packet: None,
        },
        900,
        &platform,
    );
    assert_eq!(
        engine.library.active_remote().unwrap().active_profile_id,
        "p2"
    );

    // 8. Software PCM gain boosts and saturates cleanly
    let boosted = apply_gain_db(&1000i16.to_le_bytes(), 6.0);
    let sample = i16::from_le_bytes([boosted[0], boosted[1]]);
    assert!(sample > 1900 && sample < 2100);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_ipc_server_and_client_exchange_authenticated_requests() {
    let dir = std::env::temp_dir().join(format!("remotehub-ipc-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let server = CliIpcServer::bind(&dir).unwrap();
    let dir_bg = dir.clone();

    let handle = std::thread::spawn(move || {
        send_live_request(&dir_bg, "status", serde_json::json!({}))
    });

    server
        .accept_one(|cmd, _| CliIpcResponse {
            ok: true,
            payload: serde_json::json!({"cmd": cmd, "mode": "online"}),
        })
        .unwrap();

    let resp = handle.join().unwrap().unwrap();
    assert!(resp.ok);
    assert_eq!(resp.payload["mode"], "online");

    drop(server);
    // Once server drops, info file is removed and client returns None (offline fallback).
    assert!(send_live_request(&dir, "status", serde_json::json!({})).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn runtime_captures_initial_raw_packet_in_learn_mode_and_live_presses() {
    let dir = std::env::temp_dir().join(format!("remotehub-rawpkt-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let platform = MockPlatform::default();
    let mut engine = RuntimeEngine::new(dir.clone(), None);
    engine.set_library(sample_library(), &platform).unwrap();

    let down_pkt = RawKeyPacket {
        source: "captured".into(),
        transport: "usb_direct".into(),
        vendor: 0x0416,
        product: 0x0602,
        interface: Some(0),
        report_id: None,
        usage_page: Some(7),
        usage: Some(40),
        press_hex: "0000280000000000".into(),
        release_hex: String::new(),
    };
    let up_pkt = RawKeyPacket {
        source: "captured".into(),
        transport: "usb_direct".into(),
        vendor: 0x0416,
        product: 0x0602,
        interface: Some(0),
        report_id: None,
        usage_page: Some(7),
        usage: Some(40),
        press_hex: String::new(),
        release_hex: "0000000000000000".into(),
    };

    // 1. Learn mode forwards original raw_packet alongside trigger
    engine.learn_mode = true;
    let (_, learn_notes) = engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:40".into(),
            down: true,
            raw_packet: Some(down_pkt.clone()),
        },
        10,
        &platform,
    );
    assert_eq!(
        learn_notes,
        vec![UiNotification::LearnedKey {
            trigger: "hid:7:40".into(),
            down: true,
            raw_packet: Some(down_pkt.clone()),
        }]
    );
    // Releases are reported too, so 「试按一次」can confirm a full press/release pair.
    let (_, learn_up_notes) = engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:40".into(),
            down: false,
            raw_packet: Some(up_pkt.clone()),
        },
        20,
        &platform,
    );
    assert_eq!(
        learn_up_notes,
        vec![UiNotification::LearnedKey {
            trigger: "hid:7:40".into(),
            down: false,
            raw_packet: Some(up_pkt.clone()),
        }]
    );

    // 2. Normal press + release backfills press_hex & release_hex and persists to disk
    engine.learn_mode = false;
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:40".into(),
            down: true,
            raw_packet: Some(down_pkt),
        },
        100,
        &platform,
    );
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:40".into(),
            down: false,
            raw_packet: Some(up_pkt),
        },
        160,
        &platform,
    );

    let (reloaded, _) = RemoteLibrary::load_from_dir(&dir).unwrap();
    let ok_btn = &reloaded.remotes[0].profiles[0].buttons[0];
    let saved_pkt = ok_btn.raw_packet.as_ref().expect("raw_packet persisted");
    assert_eq!(saved_pkt.source, "captured");
    assert_eq!(saved_pkt.press_hex, "0000280000000000");
    assert_eq!(saved_pkt.release_hex, "0000000000000000");
    assert_eq!(saved_pkt.interface, Some(0));

    // 3. Subsequent UI save without raw_packet preserves live-captured packet on matching trigger
    engine.set_library(sample_library(), &platform).unwrap();
    let (reloaded2, _) = RemoteLibrary::load_from_dir(&dir).unwrap();
    let preserved = reloaded2.remotes[0].profiles[0].buttons[0]
        .raw_packet
        .as_ref()
        .expect("captured raw_packet preserved across UI save");
    assert_eq!(preserved.press_hex, "0000280000000000");
    assert_eq!(preserved.release_hex, "0000000000000000");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn corrupt_config_is_protected_from_silent_overwrite() {
    let dir = std::env::temp_dir().join(format!("remotehub-corrupt-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cfg_path = dir.join("remotes.json");
    std::fs::write(&cfg_path, "{broken json").unwrap();

    let platform = MockPlatform::default();
    let mut engine = RuntimeEngine::new(dir.clone(), None);
    assert!(engine.load_error.is_some());
    // Saving while load_error is active MUST be rejected by EVERY save entrypoint so real user data is never wiped
    assert!(engine.set_library(sample_library(), &platform).is_err());
    assert!(engine.save_library_guarded("darwin").is_err());
    assert_eq!(std::fs::read_to_string(&cfg_path).unwrap(), "{broken json");

    // Conscious recovery backs up corrupt file and clears lock
    let backup = engine.backup_and_clear_load_error().unwrap();
    assert!(backup.as_ref().is_some_and(|p| p.is_file()));
    assert!(engine.load_error.is_none());
    assert!(engine.set_library(sample_library(), &platform).is_ok());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn voice_start_blocked_when_disabled_or_computer_mic_and_single_gain_only() {
    let dir = std::env::temp_dir().join(format!("remotehub-vgating-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let platform = MockPlatform::default();
    *platform.virtual_mic_ready.lock().unwrap() = true;

    let mut lib = sample_library();
    lib.remotes[0].voice.mic_source = MicSource::Disabled;
    let mut engine = RuntimeEngine::new(dir.clone(), None);
    engine.set_library(lib.clone(), &platform).unwrap();
    let _ = platform.take();

    // Unsolicited hardware VoiceStart while Disabled MUST do nothing!
    engine.handle_source_event(SourceEvent::VoiceStart, 100, &platform);
    assert!(platform.take().is_empty());

    // Switch to Computer mic -> unsolicited hardware VoiceStart MUST NOT open remote audio bridge!
    lib.remotes[0].voice.mic_source = MicSource::Computer;
    engine.set_library(lib.clone(), &platform).unwrap();
    let _ = platform.take();
    engine.handle_source_event(SourceEvent::VoiceStart, 200, &platform);
    assert!(platform.take().is_empty());

    // Switch to Remote mic -> unsolicited hardware VoiceStart WITHOUT prior voice-key press MUST ALSO be blocked for 0416:0602!
    lib.remotes[0].voice.mic_source = MicSource::Remote;
    engine.set_library(lib.clone(), &platform).unwrap();
    let _ = platform.take();
    engine.handle_source_event(SourceEvent::VoiceStart, 300, &platform);
    assert!(platform.take().is_empty());

    // FIBER0D BLE remote sends vendor VoiceStart directly when its physical voice button is pressed
    // (its HID voice key is filtered in protocol layer) -> MUST start recording when Remote + voice_ready!
    let mut fiber_lib = lib;
    fiber_lib.remotes[0].voice_protocol = Some(remotehub_core::protocols::VoiceProtocolId::Fiber0d);
    engine.set_library(fiber_lib.clone(), &platform).unwrap();
    let _ = platform.take();
    engine.handle_source_event(
        SourceEvent::StatusChanged(remotehub_core::source::SourceStatus {
            source_id: "ble:dongle".into(),
            transport: remotehub_core::source::TransportKind::BleDirect,
            keys: remotehub_core::source::ChannelHealth::Ready,
            voice: remotehub_core::source::ChannelHealth::Ready,
            exclusive_keys: true,
        }),
        320,
        &platform,
    );
    let (_, start_notes) = engine.handle_source_event(SourceEvent::VoiceStart, 330, &platform);
    let evs = platform.take();
    assert!(evs.iter().any(|e| e == "audio_start:0"));
    assert!(evs.iter().any(|e| e == "keys:alt:down"));
    // Voice Status HUD should be visible by default (`show_voice_hud` defaults to true)
    assert!(start_notes.iter().any(|n| matches!(
        n,
        UiNotification::HudChanged(HudSnapshot::VoiceStatus { remote_mic: true, .. })
    )));
    engine.handle_source_event(SourceEvent::VoiceEnd, 340, &platform);
    // The take ends once its queued audio has played out.
    let (_, end_notes) = engine.tick(600, &platform);
    assert!(end_notes.iter().any(|n| matches!(
        n,
        UiNotification::HudChanged(HudSnapshot::Hidden)
    )));
    let _ = platform.take();

    // Disabling `show_voice_hud` suppresses VoiceStatus HUD while keeping voice functional!
    engine.set_voice_hud_enabled(false, "darwin").unwrap();
    let (_, silent_notes) = engine.handle_source_event(SourceEvent::VoiceStart, 345, &platform);
    assert!(!silent_notes.iter().any(|n| matches!(
        n,
        UiNotification::HudChanged(HudSnapshot::VoiceStatus { .. })
    )));
    engine.handle_source_event(SourceEvent::VoiceEnd, 348, &platform);
    let _ = platform.take();

    // FIBER0D still respects Disabled / Computer mic_source restrictions!
    fiber_lib.remotes[0].voice.mic_source = MicSource::Computer;
    engine.set_library(fiber_lib, &platform).unwrap();
    let _ = platform.take();
    engine.handle_source_event(SourceEvent::VoiceStart, 349, &platform);
    assert!(platform.take().is_empty());

    // BLE connect -> disconnect on unified `ble:dongle` source_id MUST clear Ready status cleanly!
    engine.handle_source_event(
        SourceEvent::StatusChanged(remotehub_core::source::SourceStatus {
            source_id: "ble:dongle".into(),
            transport: remotehub_core::source::TransportKind::BleDirect,
            keys: remotehub_core::source::ChannelHealth::Ready,
            voice: remotehub_core::source::ChannelHealth::Ready,
            exclusive_keys: true,
        }),
        350,
        &platform,
    );
    assert!(engine.status.keys_ready());
    assert!(engine.status.voice_ready());
    engine.handle_source_event(
        SourceEvent::StatusChanged(remotehub_core::source::SourceStatus {
            source_id: "ble:dongle".into(),
            transport: remotehub_core::source::TransportKind::BleDirect,
            keys: remotehub_core::source::ChannelHealth::Unavailable {
                code: remotehub_core::source::HealthCode::WaitingForDevice,
                hint: "已断开".into(),
            },
            voice: remotehub_core::source::ChannelHealth::Unavailable {
                code: remotehub_core::source::HealthCode::WaitingForDevice,
                hint: "已断开".into(),
            },
            exclusive_keys: false,
        }),
        400,
        &platform,
    );
    assert!(!engine.status.keys_ready());
    assert!(!engine.status.voice_ready());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn profile_switch_and_pause_release_held_modifiers_and_abort_async_macro() {
    let dir = std::env::temp_dir().join(format!("remotehub-release-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let platform = MockPlatform::default();
    let mut lib = sample_library();
    // Give macro a 300ms delay between step 0 and step 1 so we prove async scheduling + abort
    lib.remotes[0].profiles[0].buttons[3].action = Action::Macro {
        target: "延迟连招".into(),
        steps: vec![
            MacroStep {
                action: Action::Common {
                    target: "copy".into(),
                },
                delay_ms: 300,
            },
            MacroStep {
                action: Action::Text {
                    text: "second".into(),
                    enter: false,
                },
                delay_ms: 0,
            },
        ],
    };
    let mut engine = RuntimeEngine::new(dir.clone(), None);
    engine.set_library(lib, &platform).unwrap();
    let _ = platform.take();

    // Hold Shift, then switch profile -> Shift MUST be released immediately!
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:225".into(),
            down: true,
            raw_packet: None,
        },
        100,
        &platform,
    );
    assert_eq!(platform.take(), vec!["keys:shift:down"]);
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:12:547".into(),
            down: true,
            raw_packet: None,
        },
        150,
        &platform,
    );
    let evs = platform.take();
    assert!(evs.iter().any(|e| e == "keys:shift:up"));

    // Switch back to p1 and trigger delayed macro
    engine.cycle_profile_now(200, &platform);
    let _ = platform.take();
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:31".into(),
            down: true,
            raw_packet: None,
        },
        300,
        &platform,
    );
    assert_eq!(platform.take(), vec!["common:copy"]);
    // At 500ms (< 600ms) second step has NOT fired yet
    engine.tick(500, &platform);
    assert!(platform.take().is_empty());
    // Pause at 550ms -> aborts pending macro step!
    engine.set_paused(true, &platform);
    engine.tick(700, &platform);
    assert!(platform.take().is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cheat_sheet_uses_readable_labels_layer_overrides_and_auto_closes_on_timeout() {
    let dir = std::env::temp_dir().join(format!("remotehub-cs-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let platform = MockPlatform::default();
    let mut engine = RuntimeEngine::new(dir.clone(), None);
    engine.set_library(sample_library(), &platform).unwrap();
    engine.update_foreground_app(Some("com.microsoft.VSCode".into()));

    let mut notes = Vec::new();
    engine.execute_action("cs", &Action::CheatSheet, 1000, &platform, &mut notes);
    match engine.hud_snapshot() {
        HudSnapshot::CheatSheet {
            profile_name,
            entries,
            ..
        } => {
            assert!(profile_name.contains("VS Code"));
            let ok_entry = entries.iter().find(|e| e.name == "确定").unwrap();
            assert!(ok_entry.tap.contains("编译工程"), "got: {}", ok_entry.tap);
        }
        other => panic!("expected CheatSheet, got {other:?}"),
    }

    // After 6 seconds CheatSheet auto-closes!
    engine.tick(7_100, &platform);
    assert_eq!(engine.hud_snapshot(), HudSnapshot::Hidden);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn repeat_single_works_with_and_without_double_click_and_stops_on_release() {
    let dir = std::env::temp_dir().join(format!("remotehub-repeat-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let platform = MockPlatform::default();
    let mut lib = sample_library();

    // Case 1: single = Shortcut(["a"]), double = None, long = RepeatSingle
    // -> 0ms immediate tap + repeats every 80ms after 360ms hold!
    lib.remotes[0].profiles[0].buttons[0].action = Action::Shortcut {
        keys: vec!["a".into()],
    };
    lib.remotes[0].profiles[0].buttons[0].double_action = Action::None;
    lib.remotes[0].profiles[0].buttons[0].long_action = Action::RepeatSingle;

    // Case 2: single = Shortcut(["backspace"]), double = Common("select_all"), long = RepeatSingle
    // -> tap works, double works, AND hold repeats backspace every 80ms after 360ms!
    lib.remotes[0].profiles[0].buttons[1].action = Action::Shortcut {
        keys: vec!["backspace".into()],
    };
    lib.remotes[0].profiles[0].buttons[1].double_action = Action::Common {
        target: "select_all".into(),
    };
    lib.remotes[0].profiles[0].buttons[1].long_action = Action::RepeatSingle;

    let mut engine = RuntimeEngine::new(dir.clone(), None);
    engine.set_library(lib, &platform).unwrap();
    let _ = platform.take();

    // --- Test Case 1 (no double-click) ---
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:40".into(),
            down: true,
            raw_packet: None,
        },
        100,
        &platform,
    );
    assert_eq!(platform.take(), vec!["tap:a"]); // 0ms instant fire
    engine.tick(400, &platform);
    assert!(platform.take().is_empty()); // < 460ms
    engine.tick(460, &platform);
    assert_eq!(platform.take(), vec!["tap:a"]); // 1st repeat at +360ms
    engine.tick(540, &platform);
    assert_eq!(platform.take(), vec!["tap:a"]); // 2nd repeat at +80ms
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:40".into(),
            down: false,
            raw_packet: None,
        },
        560,
        &platform,
    );
    engine.tick(700, &platform);
    assert!(platform.take().is_empty()); // stopped cleanly on release

    // --- Test Case 2 (coexisting with double-click!) ---
    // 2a. Quick tap -> single after 280ms
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:101".into(),
            down: true,
            raw_packet: None,
        },
        1000,
        &platform,
    );
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:101".into(),
            down: false,
            raw_packet: None,
        },
        1080,
        &platform,
    );
    assert!(platform.take().is_empty());
    engine.tick(1360, &platform);
    assert_eq!(platform.take(), vec!["tap:backspace"]);

    // 2b. Double tap -> select_all
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:101".into(),
            down: true,
            raw_packet: None,
        },
        2000,
        &platform,
    );
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:101".into(),
            down: false,
            raw_packet: None,
        },
        2060,
        &platform,
    );
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:101".into(),
            down: true,
            raw_packet: None,
        },
        2180,
        &platform,
    );
    assert_eq!(platform.take(), vec!["common:select_all"]);
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:101".into(),
            down: false,
            raw_packet: None,
        },
        2240,
        &platform,
    );

    // 2c. Hold >= 360ms -> repeats backspace continuously, stops on release!
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:101".into(),
            down: true,
            raw_packet: None,
        },
        3000,
        &platform,
    );
    engine.tick(3360, &platform);
    assert_eq!(platform.take(), vec!["tap:backspace"]);
    engine.tick(3440, &platform);
    assert_eq!(platform.take(), vec!["tap:backspace"]);
    engine.tick(3520, &platform);
    assert_eq!(platform.take(), vec!["tap:backspace"]);
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:101".into(),
            down: false,
            raw_packet: None,
        },
        3550,
        &platform,
    );
    engine.tick(4000, &platform);
    assert!(platform.take().is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn app_switch_during_repeat_or_hold_and_learn_mode_and_0416_voice_autobind() {
    let dir = std::env::temp_dir().join(format!("remotehub-alpha7-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let platform = MockPlatform::default();
    *platform.virtual_mic_ready.lock().unwrap() = true;
    let mut lib = sample_library();

    // Button 1 ("hid:7:101"): single=backspace, double=select_all, long=RepeatSingle
    lib.remotes[0].profiles[0].buttons[1].action = Action::Shortcut {
        keys: vec!["backspace".into()],
    };
    lib.remotes[0].profiles[0].buttons[1].double_action = Action::Common {
        target: "select_all".into(),
    };
    lib.remotes[0].profiles[0].buttons[1].long_action = Action::RepeatSingle;

    // Button 0 ("hid:7:40"): long = Hold(Shift)
    lib.remotes[0].profiles[0].buttons[0].long_action = Action::Hold {
        keys: vec!["shift".into()],
        target: HoldMode::Hold,
    };

    // Simulate newly created 0416:0602 remote whose photo-marked voice key (`b-voice`) had empty trigger!
    lib.remotes[0].profiles[0].buttons[4].trigger = String::new();

    let mut engine = RuntimeEngine::new(dir.clone(), None);
    engine.set_library(lib, &platform).unwrap();
    let _ = platform.take();

    // --- Blocker #1a: Switch foreground app during double + RepeatSingle -> release MUST stop immediately! ---
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:101".into(),
            down: true,
            raw_packet: None,
        },
        1000,
        &platform,
    );
    engine.tick(1360, &platform);
    assert_eq!(platform.take(), vec!["tap:backspace"]);
    engine.tick(1440, &platform);
    assert_eq!(platform.take(), vec!["tap:backspace"]);

    // Foreground switches to VS Code (which has an active app layer!) while key is STILL held
    engine.update_foreground_app_with_platform(Some("com.microsoft.VSCode".into()), &platform);

    // Release key in the new foreground app -> MUST immediately stop repeating!
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:101".into(),
            down: false,
            raw_packet: None,
        },
        1500,
        &platform,
    );
    let _ = platform.take();
    // Advance clock all the way past 60s -> ZERO output allowed!
    for t in [1580, 1660, 2000, 10_000, 65_000] {
        engine.tick(t, &platform);
        assert!(
            platform.take().is_empty(),
            "stale repeat leaked at t={t} after foreground switch + release"
        );
    }

    // --- Blocker #1b: Switch foreground app during long = Hold(Shift) -> release MUST lift Shift! ---
    engine.update_foreground_app_with_platform(Some("com.apple.Safari".into()), &platform);
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:40".into(),
            down: true,
            raw_packet: None,
        },
        70_000,
        &platform,
    );
    engine.tick(70_600, &platform);
    assert_eq!(platform.take(), vec!["keys:shift:down"]);
    engine.update_foreground_app_with_platform(Some("com.microsoft.VSCode".into()), &platform);
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:40".into(),
            down: false,
            raw_packet: None,
        },
        70_700,
        &platform,
    );
    assert!(platform.take().contains(&"keys:shift:up".to_string()));

    // --- P1 #4: Entering learn mode while a button is mid-gesture MUST cancel pending actions! ---
    engine.update_foreground_app_with_platform(Some("com.apple.Safari".into()), &platform);
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:101".into(),
            down: true,
            raw_packet: None,
        },
        80_000,
        &platform,
    );
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:101".into(),
            down: false,
            raw_packet: None,
        },
        80_050,
        &platform,
    );
    engine.set_learn_mode(true, &platform);
    let _ = platform.take();
    engine.tick(80_500, &platform);
    engine.tick(81_000, &platform);
    assert!(
        platform.take().is_empty(),
        "entering learn mode must suppress pending gesture fire"
    );
    engine.set_learn_mode(false, &platform);

    // --- Blocker #2: New 0416:0602 remote auto-bound `hid:7:62` starts voice recording & mid-recording HUD toggle! ---
    assert_eq!(
        engine.library.remotes[0].profiles[0].buttons[4].trigger,
        "hid:7:62"
    );
    engine.handle_source_event(
        SourceEvent::StatusChanged(remotehub_core::source::SourceStatus {
            source_id: "usb:0416:0602".into(),
            transport: remotehub_core::source::TransportKind::UsbDirect,
            keys: remotehub_core::source::ChannelHealth::Ready,
            voice: remotehub_core::source::ChannelHealth::Ready,
            exclusive_keys: true,
        }),
        89_900,
        &platform,
    );
    engine.set_voice_hud_enabled(false, "darwin").unwrap();
    let (vcmd, notes) = engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:62".into(),
            down: true,
            raw_packet: None,
        },
        90_000,
        &platform,
    );
    assert_eq!(vcmd, Some(true));
    let (_, start_notes) = engine.handle_source_event(SourceEvent::VoiceStart, 90_020, &platform);
    assert!(
        platform.take().iter().any(|e| e.starts_with("audio_start:")),
        "0416:0602 auto-bound hid:7:62 + VoiceStart must start audio recording"
    );
    assert!(!notes.iter().chain(start_notes.iter()).any(|n| matches!(
        n,
        UiNotification::HudChanged(HudSnapshot::VoiceStatus { .. })
    )));
    // Re-enabling Voice HUD mid-recording immediately restores VoiceStatus HUD!
    let hud_notes = engine.set_voice_hud_enabled(true, "darwin").unwrap();
    assert!(hud_notes.iter().any(|n| matches!(
        n,
        UiNotification::HudChanged(HudSnapshot::VoiceStatus { remote_mic: true, .. })
    )));
    let (vcmd_end, _) = engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:62".into(),
            down: false,
            raw_packet: None,
        },
        90_600,
        &platform,
    );
    assert_eq!(vcmd_end, Some(false));
    engine.handle_source_event(SourceEvent::VoiceEnd, 90_620, &platform);

    let _ = std::fs::remove_dir_all(&dir);
}

fn alpha8_audit_case(
    suffix: &str,
    single: Action,
    multi_new: bool,
) -> (std::path::PathBuf, RuntimeEngine, MockPlatform) {
    let dir = std::env::temp_dir().join(format!("rh8-{suffix}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let p = MockPlatform::default();
    let mut l = sample_library();
    let profile = &mut l.remotes[0].profiles[0];
    let b = &mut profile.buttons[0];
    b.action = Action::Shortcut {
        keys: vec!["x".into()],
    };
    b.double_action = Action::Common {
        target: "copy".into(),
    };
    b.long_action = Action::RepeatSingle;
    let o = profile.app_layers[0].overrides.get_mut("b-ok").unwrap();
    o.insert(GestureSlot::Single, single);
    if !multi_new {
        o.insert(GestureSlot::Double, Action::None);
        o.insert(GestureSlot::Long, Action::None);
    }
    let mut e = RuntimeEngine::new(dir.clone(), None);
    e.set_library(l, &p).unwrap();
    p.take();
    (dir, e, p)
}

fn send_audit_key(e: &mut RuntimeEngine, p: &MockPlatform, down: bool, ms: u64) {
    e.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:40".into(),
            down,
            raw_packet: None,
        },
        ms,
        p,
    );
}

#[test]
fn alpha8_p0_mouse_layer_release_stops_repeat_immediately() {
    let (dir, mut e, p) = alpha8_audit_case(
        "mouse",
        Action::Mouse {
            target: MouseAction::Left,
        },
        false,
    );
    send_audit_key(&mut e, &p, true, 100);
    e.tick(460, &p);
    assert_eq!(p.take(), vec!["tap:x"]);
    e.update_foreground_app_with_platform(Some("com.microsoft.VSCode".into()), &p);
    send_audit_key(&mut e, &p, false, 490);
    e.tick(540, &p);
    e.tick(620, &p);
    e.tick(59_000, &p);
    assert!(
        p.take().is_empty(),
        "releasing repeat key inside a mouse-override layer must stop repeat immediately"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn alpha8_p0_next_click_after_cross_app_release_uses_new_layer_mapping() {
    let (dir, mut e, p) = alpha8_audit_case(
        "new-binding",
        Action::Shortcut {
            keys: vec!["y".into()],
        },
        true,
    );
    send_audit_key(&mut e, &p, true, 100);
    e.tick(460, &p);
    assert_eq!(p.take(), vec!["tap:x"]);
    e.update_foreground_app_with_platform(Some("com.microsoft.VSCode".into()), &p);
    send_audit_key(&mut e, &p, false, 490);
    e.tick(620, &p);
    assert!(p.take().is_empty());

    // Next click in VS Code MUST immediately invoke VS Code's Y mapping, never stale App A's X!
    send_audit_key(&mut e, &p, true, 700);
    send_audit_key(&mut e, &p, false, 730);
    e.tick(1010, &p);
    assert_eq!(p.take(), vec!["tap:y"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn alpha8_p0_existing_0416_layer_collision_loads_saves_and_reloads_cleanly() {
    let dir = std::env::temp_dir().join(format!("rh8-0416-migrate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut l = sample_library();
    let profile = &mut l.remotes[0].profiles[0];
    profile
        .buttons
        .iter_mut()
        .find(|b| b.role == "voice")
        .unwrap()
        .trigger
        .clear();
    // Legacy state: a normal button with an app-layer override learned `hid:7:62`.
    profile.buttons[0].trigger = "hid:7:62".into();
    l.validate(Some("darwin")).unwrap();
    let raw = serde_json::to_string(&l).unwrap();

    // Must load cleanly without rejecting the entire library!
    let loaded = RemoteLibrary::from_json_str(&raw).expect("migrated library must load cleanly");
    loaded.validate(Some("darwin")).unwrap();
    let prof = &loaded.remotes[0].profiles[0];
    let voice_btn = prof.buttons.iter().find(|b| b.role == "voice").unwrap();
    assert_eq!(voice_btn.trigger, "hid:7:62");
    assert!(!prof.app_layers[0].overrides.contains_key(&voice_btn.id));

    // Save and reload via RuntimeEngine to prove round-trip persistence
    let p = MockPlatform::default();
    let mut eng = RuntimeEngine::new(dir.clone(), None);
    eng.set_library(loaded, &p).unwrap();
    let (reloaded, _) = RemoteLibrary::load_from_dir(&dir).unwrap();
    reloaded.validate(Some("darwin")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn alpha8_p1_fiber0d_toggle_mode_learn_mode_status_filter_gaps_and_chat_focus() {
    use remotehub_core::diagnostics::DiagnosticEvent;
    use remotehub_core::model::RecordMode;
    use remotehub_core::source::{ChannelHealth, HealthCode, SourceStatus, TransportKind};
    use remotehub_runtime::{ChatFocusAppEntry, ChatFocusConfig};

    let dir = std::env::temp_dir().join(format!("rh8-p1-all-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let platform = MockPlatform::default();
    *platform.virtual_mic_ready.lock().unwrap() = true;
    let mut engine = RuntimeEngine::new(dir.clone(), None);
    let mut library = sample_library();
    let remote = &mut library.remotes[0];
    remote.connections = vec![Connection {
        transport: ConnectionTransport::Bluetooth,
        vendor: 0x1915,
        product: 0x0001,
        units: Vec::new(),
        vendor_id_source: None,
    }];
    remote.voice_protocol = Some(VoiceProtocolId::Fiber0d);
    remote.voice.record_mode = RecordMode::Toggle;
    remote.voice.output_device = "Custom Virtual Cable".into();
    engine.set_library(library, &platform).unwrap();

    // 1. An errored USB 0416 receiver MUST NOT hijack status when active remote is Bluetooth!
    engine.handle_source_event_from(
        Some("ble:dongle"),
        SourceEvent::StatusChanged(SourceStatus {
            source_id: "ble:dongle".into(),
            transport: TransportKind::BleDirect,
            keys: ChannelHealth::Ready,
            voice: ChannelHealth::Ready,
            exclusive_keys: true,
        }),
        100,
        &platform,
    );
    engine.handle_source_event_from(
        Some("usb:0416:0602"),
        SourceEvent::StatusChanged(SourceStatus {
            source_id: "usb:0416:0602".into(),
            transport: TransportKind::UsbDirect,
            keys: ChannelHealth::Unavailable {
                code: HealthCode::IoError,
                hint: "USB 接收器连接需要重新唤醒".into(),
            },
            voice: ChannelHealth::NotApplicable,
            exclusive_keys: false,
        }),
        110,
        &platform,
    );
    assert_eq!(engine.status.source_id, "ble:dongle");
    assert!(engine.status.keys_ready());
    platform.take();

    // 2. FIBER0D Toggle mode: VoiceStart opens stream with configured output_device;
    //    release VoiceEnd does NOT abort Toggle session; 2nd VoiceStart stops cleanly!
    engine.handle_source_event_from(Some("ble:dongle"), SourceEvent::VoiceStart, 200, &platform);
    let started_calls = platform.take();
    assert!(
        started_calls
            .iter()
            .any(|e| e == "audio_start_dev:0:Custom Virtual Cable"),
        "expected output_device passed to platform, got {started_calls:?}"
    );
    // VoiceStart from inactive USB source is ignored (source identity isolation)
    engine.handle_source_event_from(Some("usb:0416:0602"), SourceEvent::VoiceEnd, 202, &platform);
    assert!(platform.take().is_empty());

    // Normal PCM frame + delayed PCM frame (> 80ms gap -> diagnostic gap counter increments!)
    // (after the 250 ms lead-in that starts at 200)
    engine.handle_source_event_from(
        Some("ble:dongle"),
        SourceEvent::VoicePcm16k(vec![0; 640]),
        460,
        &platform,
    );
    engine.handle_source_event_from(
        Some("ble:dongle"),
        SourceEvent::VoicePcm16k(vec![0; 640]),
        560,
        &platform,
    );
    assert!(platform.take().iter().any(|e| e == "audio_pcm:640"));

    // Protocol-level VoiceEnd stops recording cleanly (after playing out the queue) and logs
    // exact voice diagnostics!
    engine.handle_source_event_from(Some("ble:dongle"), SourceEvent::VoiceEnd, 570, &platform);
    assert!(platform.take().iter().all(|e| e != "audio_stop"), "queued audio plays out first");
    engine.tick(800, &platform);
    assert!(platform.take().iter().any(|e| e == "audio_stop"));
    assert!(engine.diagnostics.snapshot().iter().any(|ev| matches!(
        ev,
        DiagnosticEvent::VoiceSession {
            active: false,
            frames: 2,
            gaps: 1,
            decode_drops: 0,
            output_drops: 0
        }
    )));

    // 3. Entering learn mode during active remote voice MUST return (Some(false), stop notes)!
    engine.handle_source_event_from(Some("ble:dongle"), SourceEvent::VoiceStart, 900, &platform);
    platform.take();
    let (learn_vcmd, learn_notes) = engine.set_learn_mode(true, &platform);
    assert_eq!(learn_vcmd, Some(false));
    assert!(platform.take().iter().any(|e| e == "audio_stop"));
    assert!(
        learn_notes
            .iter()
            .any(|n| matches!(n, UiNotification::VoiceActive { active: false }))
    );
    assert!(
        learn_notes
            .iter()
            .any(|n| matches!(n, UiNotification::HudChanged(HudSnapshot::Hidden)))
    );
    engine.set_learn_mode(false, &platform);

    // 4. Dedicated ChatFocus whitelist persists to chat-focus.json and focuses only enabled apps!
    let mut apps = BTreeMap::new();
    apps.insert(
        "com.tencent.xinWeChat".to_string(),
        ChatFocusAppEntry {
            name: "微信".into(),
            mode: "auto".into(),
            enabled: true,
            spec: None,
            locator: None,
            history_spec: None,
            page_scroll: false,
        },
    );
    engine
        .save_chat_focus_config(
            ChatFocusConfig {
                enabled: true,
                voice_auto_focus: true,
                apps,
            },
            "darwin",
        )
        .unwrap();
    assert!(dir.join("chat-focus.json").is_file());
    *platform.live_foreground_app.lock().unwrap() = Some("com.apple.Safari".into());
    engine.update_foreground_app_with_platform(Some("com.apple.Safari".into()), &platform);
    assert!(platform.take().is_empty());
    *platform.live_foreground_app.lock().unwrap() = Some("com.tencent.xinWeChat".into());
    engine.update_foreground_app_with_platform(Some("com.tencent.xinWeChat".into()), &platform);
    assert_eq!(platform.take(), vec!["focus_chat"]);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn round1_audit_regressions_all_pass() {
    use remotehub_core::diagnostics::{CollectorStage, DiagnosticEvent};
    use remotehub_core::model::{AppMenuSpec, ImportedConfigPayload, RemoteBackupBundle};
    use remotehub_core::source::{ChannelHealth, HealthCode, SourceStatus, TransportKind};
    use remotehub_runtime::{ChatFocusAppEntry, ChatFocusConfig};

    let make_runtime = |tag: &str, lib: RemoteLibrary| -> (RuntimeEngine, MockPlatform, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("r1-reg-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = MockPlatform::default();
        *p.virtual_mic_ready.lock().unwrap() = true;
        let mut e = RuntimeEngine::new(dir.clone(), None);
        e.set_library(lib, &p).unwrap();
        p.take();
        (e, p, dir)
    };

    // R1-01a: Grid HUD opening while a key is repeating must STILL process key-up and stop repeat!
    {
        let (dir, mut e, p) = alpha8_audit_case("r1-hud-fix", Action::None, false);
        send_audit_key(&mut e, &p, true, 100);
        e.tick(460, &p);
        assert_eq!(p.take(), vec!["tap:x"]);
        let grid = e.library.remotes[0].profiles[0].buttons[1].action.clone();
        e.execute_action_checked("test", &grid, 475, &p, &mut Vec::new()).unwrap();
        assert!(matches!(e.hud_snapshot(), HudSnapshot::Grid { .. }));
        send_audit_key(&mut e, &p, false, 490);
        e.tick(540, &p);
        e.tick(620, &p);
        assert!(p.take().is_empty(), "releasing key while HUD is open must cancel active repeat");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R1-01b: Hold modifier released after switching to an app layer binding Mouse action releases immediately!
    {
        let mut lib = sample_library();
        lib.remotes[0].profiles[0].app_layers[0].overrides.insert(
            "b-hold".into(),
            BTreeMap::from([(GestureSlot::Single, Action::Mouse { target: MouseAction::Left })]),
        );
        let (mut e, p, dir) = make_runtime("hold-mouse", lib);
        e.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::Key { trigger: "hid:7:225".into(), down: true, raw_packet: None },
            100,
            &p,
        );
        assert!(p.take().contains(&"keys:shift:down".into()));
        e.update_foreground_app_with_platform(Some("com.microsoft.VSCode".into()), &p);
        e.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::Key { trigger: "hid:7:225".into(), down: false, raw_packet: None },
            490,
            &p,
        );
        let up_out = p.take();
        assert!(
            up_out.contains(&"keys:shift:up".into()),
            "modifier hold must release immediately on key-up even across Mouse layer, got {up_out:?}"
        );
        e.tick(61_000, &p);
        assert!(p.take().is_empty(), "must not emit duplicate shift:up at 60s timeout");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R1-07: MI_04 DriverInterfaceInactive + windows:rawinput Ready must NOT report keys_ready() == true!
    {
        let (mut e, p, dir) = make_runtime("mi04", sample_library());
        e.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::StatusChanged(SourceStatus {
                source_id: "usb:0416:0602".into(),
                transport: TransportKind::UsbDirect,
                keys: ChannelHealth::Unavailable {
                    code: HealthCode::DriverInterfaceInactive,
                    hint: "MI_04 未绑定 WinUSB".into(),
                },
                voice: ChannelHealth::Ready,
                exclusive_keys: false,
            }),
            1,
            &p,
        );
        e.handle_source_event_from(
            Some("windows:rawinput"),
            SourceEvent::StatusChanged(SourceStatus {
                source_id: "windows:rawinput".into(),
                transport: TransportKind::OsHid,
                keys: ChannelHealth::Ready,
                voice: ChannelHealth::NotApplicable,
                exclusive_keys: false,
            }),
            2,
            &p,
        );
        assert!(!e.status.keys_ready(), "MI_04 unclaimed must not be masked as keys_ready by OsHid");
        assert!(e.status.voice_ready());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R1-09, R1-10, R1-11: Source isolation + learn mode cancelling pending remote start!
    {
        let mut lib = sample_library();
        lib.remotes[0].profiles[0]
            .buttons
            .iter_mut()
            .find(|b| b.role == "voice")
            .unwrap()
            .trigger = "hid:7:62".into();
        let (mut e, p, dir) = make_runtime("isolation", lib);
        e.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::StatusChanged(SourceStatus {
                source_id: "usb:0416:0602".into(),
                transport: TransportKind::UsbDirect,
                keys: ChannelHealth::Ready,
                voice: ChannelHealth::Ready,
                exclusive_keys: true,
            }),
            1,
            &p,
        );
        let (start_cmd, _) = e.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::Key { trigger: "hid:7:62".into(), down: true, raw_packet: None },
            10,
            &p,
        );
        assert_eq!(start_cmd, Some(true));
        // Entering learn mode while remote voice start is STILL PENDING must return Some(false)!
        let (learn_stop, _) = e.set_learn_mode(true, &p);
        assert_eq!(learn_stop, Some(false));
        // Late VoiceStart after learn mode cancelled pending admission must NOT open audio!
        e.handle_source_event_from(Some("usb:0416:0602"), SourceEvent::VoiceStart, 20, &p);
        assert!(p.take().is_empty());
        // Foreign BLE key in learn mode must be ignored when active remote is 0416 USB!
        let (_, learn_notes) = e.handle_source_event_from(
            Some("ble:AA:BB:CC:DD:EE:FF"),
            SourceEvent::Key { trigger: "hid:7:62".into(), down: true, raw_packet: None },
            30,
            &p,
        );
        assert!(learn_notes.is_empty());
        e.set_learn_mode(false, &p);
        // Foreign BLE key in normal mode must also be ignored when active remote is 0416 USB!
        let (foreign_cmd, _) = e.handle_source_event_from(
            Some("ble:AA:BB:CC:DD:EE:FF"),
            SourceEvent::Key { trigger: "hid:7:62".into(), down: true, raw_packet: None },
            50,
            &p,
        );
        assert_eq!(foreign_cmd, None);

        // Peer-scoped BLE isolation: switching to disconnected ble:BB must NOT inherit usb:0416:0602 Ready,
        // and active ble:BB ignores events from stale ble:AA!
        let mut ble_lib = sample_library();
        ble_lib.remotes[0].connections = vec![Connection {
            transport: ConnectionTransport::Bluetooth,
            vendor: 0x1915,
            product: 0x0001,
            units: vec!["BB:BB:BB:BB:BB:BB".into()],
            vendor_id_source: None,
        }];
        ble_lib.remotes[0].voice_protocol = Some(VoiceProtocolId::Fiber0d);
        e.set_library(ble_lib, &p).unwrap();
        assert!(!e.status.voice_ready(), "disconnected BLE remote must not inherit 0416 voice status");
        e.handle_source_event_from(
            Some("ble:BB:BB:BB:BB:BB:BB"),
            SourceEvent::StatusChanged(SourceStatus {
                source_id: "ble:BB:BB:BB:BB:BB:BB".into(),
                transport: TransportKind::BleDirect,
                keys: ChannelHealth::Ready,
                voice: ChannelHealth::Ready,
                exclusive_keys: true,
            }),
            55,
            &p,
        );
        p.take();
        e.handle_source_event_from(Some("ble:AA:AA:AA:AA:AA:AA"), SourceEvent::VoiceStart, 60, &p);
        assert!(p.take().is_empty(), "stale BLE peer A must be ignored when remote targets B");
        e.handle_source_event_from(Some("ble:BB:BB:BB:BB:BB:BB"), SourceEvent::VoiceStart, 70, &p);
        assert!(p.take().iter().any(|ev| ev.starts_with("audio_start")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R1-12: Explicit output_device succeeds even when standard virtual_mic_ready == false
    // (on BOTH BLE Fiber0d and USB 0416:0602 reporting VirtualMicMissing)!
    {
        let mut lib = sample_library();
        lib.remotes[0].profiles[0]
            .buttons
            .iter_mut()
            .find(|b| b.role == "voice")
            .unwrap()
            .trigger = "hid:7:62".into();
        lib.remotes[0].voice.output_device = "My Studio Loopback".into();
        let (mut e, p, dir) = make_runtime("explicit-dev-0416", lib);
        *p.virtual_mic_ready.lock().unwrap() = false;
        p.explicit_ready_devices
            .lock()
            .unwrap()
            .insert("My Studio Loopback".into());
        e.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::StatusChanged(SourceStatus {
                source_id: "usb:0416:0602".into(),
                transport: TransportKind::UsbDirect,
                keys: ChannelHealth::Ready,
                voice: ChannelHealth::Unavailable {
                    code: HealthCode::VirtualMicMissing,
                    hint: "no default virtual mic".into(),
                },
                exclusive_keys: true,
            }),
            90,
            &p,
        );
        let (cmd, _) = e.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::Key { trigger: "hid:7:62".into(), down: true, raw_packet: None },
            100,
            &p,
        );
        assert_eq!(cmd, Some(true), "0416 explicit output_device must arm remote voice even when default virtual mic is absent");
        e.handle_source_event_from(Some("usb:0416:0602"), SourceEvent::VoiceStart, 105, &p);
        let calls = p.take();
        assert!(
            calls.iter().any(|c| c == "audio_start_dev:0:My Studio Loopback"),
            "explicit output_device must start without standard virtual mic, got {calls:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R1-15 & R1-18: 7-level AppMenu allowed; full backup includes settings + chat_focus and restores both!
    {
        let deep_menu = Action::AppMenu {
            application: "com.example.App".into(),
            spec: AppMenuSpec {
                app_name: "App".into(),
                path: (0..7).map(|i| format!("Level {i}")).collect(),
            },
        };
        assert!(deep_menu.validate(None).is_ok());

        let mut lib = sample_library();
        lib.settings
            .insert("onboarding_completed".into(), serde_json::json!(true));
        let mut cf_apps = BTreeMap::new();
        cf_apps.insert(
            "com.example.chat".into(),
            ChatFocusAppEntry {
                name: "Chat".into(),
                mode: "manual".into(),
                enabled: true,
                spec: None,
                locator: Some(serde_json::json!({"version": 1, "signature": "a".repeat(64)})),
                history_spec: None,
                page_scroll: false,
            },
        );
        let cf = ChatFocusConfig {
            enabled: true,
            voice_auto_focus: true,
            apps: cf_apps,
        };
        let bundle = RemoteBackupBundle::from_library_full(
            &lib,
            Some(serde_json::to_value(&cf).unwrap()),
            "1.0.0-alpha.8",
            1,
        );
        let raw = serde_json::to_string(&bundle).unwrap();
        let parsed = remotehub_core::model::parse_import_json(&raw, Some("darwin")).unwrap();
        match parsed {
            ImportedConfigPayload::Remotes {
                settings,
                chat_focus,
                ..
            } => {
                assert_eq!(
                    settings.as_ref().and_then(|s| s.get("onboarding_completed")),
                    Some(&serde_json::json!(true))
                );
                assert!(chat_focus.is_some());
            }
            other => panic!("expected Remotes bundle, got {other:?}"),
        }
    }

    // R1-16: Voice auto-focus respects chat-focus.json whitelist & preserves legacy V0.3.2 locator!
    {
        let mut lib = sample_library();
        lib.remotes[0].voice.mic_source = MicSource::Computer;
        let (mut e, p, dir) = make_runtime("chat-whitelist", lib);
        let old = serde_json::json!({
            "enabled": true,
            "voice_auto_focus": true,
            "apps": {
                "com.example.chat": {
                    "name": "Chat",
                    "enabled": true,
                    "mode": "manual",
                    "locator": { "version": 1, "build": "b".repeat(64), "signature": "a".repeat(64) }
                },
                "com.example.autochat": {
                    "name": "AutoChat",
                    "enabled": true,
                    "mode": "auto"
                }
            }
        });
        let cfg: ChatFocusConfig = serde_json::from_value(old).unwrap();
        assert!(cfg.apps["com.example.chat"].locator.is_some(), "legacy locator must be preserved");
        e.save_chat_focus_config(cfg, "darwin").unwrap();
        // Reloaded config still preserves legacy locator
        assert!(e.chat_focus.apps["com.example.chat"].locator.is_some());
        // Unlisted app MUST NOT trigger focus_chat on voice start!
        e.update_foreground_app_with_platform(Some("com.example.unlisted".into()), &p);
        p.take();
        e.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::Key { trigger: "hid:7:234".into(), down: true, raw_packet: None },
            50,
            &p,
        );
        let out = p.take();
        assert!(
            !out.contains(&"focus_chat".into()),
            "unlisted app must not be focused on voice start, got {out:?}"
        );
        // Whitelisted auto app DOES trigger focus_chat on voice start!
        e.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::Key { trigger: "hid:7:234".into(), down: false, raw_packet: None },
            60,
            &p,
        );
        *p.live_foreground_app.lock().unwrap() = Some("com.example.autochat".into());
        e.update_foreground_app_with_platform(Some("com.example.autochat".into()), &p);
        p.take();
        e.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::Key { trigger: "hid:7:234".into(), down: true, raw_packet: None },
            100,
            &p,
        );
        assert!(p.take().contains(&"focus_chat".into()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R1-20: 8-step zero-delay macro executes step 0, then aborts cleanly on Back!
    {
        let mut lib = sample_library();
        lib.remotes[0].profiles[0].buttons.push(Button {
            id: "b-back".into(),
            name: "返回".into(),
            trigger: "hid:12:548".into(),
            extra_triggers: Vec::new(),
            role: "back".into(),
            rect: [0.2, 0.1, 0.1, 0.1],
            action: Action::None,
            double_action: Action::None,
            long_action: Action::None,
            raw_packet: None,
        });
        lib.remotes[0].profiles[0].buttons.push(Button {
            id: "b-long-macro".into(),
            name: "LongMacro".into(),
            trigger: "hid:7:99".into(),
            extra_triggers: Vec::new(),
            role: String::new(),
            rect: [0.1, 0.1, 0.1, 0.1],
            action: Action::Macro {
                target: "LongMacro".into(),
                steps: (0..8)
                    .map(|i| MacroStep {
                        action: Action::Text { text: format!("s{i}"), enter: false },
                        delay_ms: 0,
                    })
                    .collect(),
            },
            double_action: Action::None,
            long_action: Action::None,
            raw_packet: None,
        });
        let (mut e, p, dir) = make_runtime("zero-delay-macro", lib);
        e.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::Key { trigger: "hid:7:99".into(), down: true, raw_packet: None },
            100,
            &p,
        );
        assert_eq!(p.take(), vec!["text:s0:false"]);
        // Press Back (b-back -> hid:12:548) to abort remaining 7 zero-delay steps!
        e.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::Key { trigger: "hid:12:548".into(), down: true, raw_packet: None },
            101,
            &p,
        );
        for t in 102..120 {
            e.tick(t, &p);
        }
        assert!(p.take().is_empty(), "Back key must abort pending zero-delay macro steps");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R1-23 & R1-26: 40ms gap + decode_drops + output_drops (not inflating frames) + CollectorDiagnostic errno!
    {
        let mut lib = sample_library();
        lib.remotes[0].connections = vec![Connection {
            transport: ConnectionTransport::Bluetooth,
            vendor: 0x1915,
            product: 0x0001,
            units: Vec::new(),
            vendor_id_source: None,
        }];
        lib.remotes[0].voice_protocol = Some(VoiceProtocolId::Fiber0d);
        let (mut e, p, dir) = make_runtime("diag-voice", lib);
        e.handle_source_event_from(
            Some("ble:dongle"),
            SourceEvent::CollectorDiagnostic {
                stage: CollectorStage::KeyClaimFailed,
                interface: Some(4),
                errno: Some(-3),
            },
            10,
            &p,
        );
        assert!(e.diagnostics.snapshot().iter().any(|ev| matches!(
            ev,
            DiagnosticEvent::Collector {
                stage: CollectorStage::KeyClaimFailed,
                interface: Some(4),
                errno: Some(-3),
            }
        )));

        e.handle_source_event_from(
            Some("ble:dongle"),
            SourceEvent::StatusChanged(SourceStatus {
                source_id: "ble:dongle".into(),
                transport: TransportKind::BleDirect,
                keys: ChannelHealth::Ready,
                voice: ChannelHealth::Ready,
                exclusive_keys: true,
            }),
            50,
            &p,
        );
        e.handle_source_event_from(Some("ble:dongle"), SourceEvent::VoiceStart, 100, &p);
        // (frames after the 250 ms lead-in)
        e.handle_source_event_from(Some("ble:dongle"), SourceEvent::VoicePcm16k(vec![0; 640]), 360, &p);
        // 40ms gap (> 35ms threshold catches a single dropped 20ms frame!)
        e.handle_source_event_from(Some("ble:dongle"), SourceEvent::VoicePcm16k(vec![0; 640]), 400, &p);
        // Simulate decode drop
        e.handle_source_event_from(Some("ble:dongle"), SourceEvent::VoiceDropped(2), 410, &p);
        // Simulate output queue overflow drop -> must increment output_drops, NOT frames_sent!
        *p.drop_output_pcm.lock().unwrap() = true;
        e.handle_source_event_from(Some("ble:dongle"), SourceEvent::VoicePcm16k(vec![0; 640]), 420, &p);
        e.handle_source_event_from(Some("ble:dongle"), SourceEvent::VoiceEnd, 440, &p);
        e.tick(700, &p);
        assert!(e.diagnostics.snapshot().iter().any(|ev| matches!(
            ev,
            DiagnosticEvent::VoiceSession {
                active: false,
                frames: 2,
                gaps: 1,
                decode_drops: 2,
                output_drops: 1
            }
        )));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn round2_audit_regressions_all_pass() {
    use remotehub_core::model::UiElementSpec;
    use remotehub_core::source::{ChannelHealth, SourceStatus, TransportKind};
    use remotehub_runtime::{ChatFocusAppEntry, ChatFocusConfig, LearnTarget};

    let make_rt = |tag: &str, lib: RemoteLibrary| -> (RuntimeEngine, MockPlatform, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("r2-reg-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = MockPlatform::default();
        *p.virtual_mic_ready.lock().unwrap() = true;
        let mut e = RuntimeEngine::new(dir.clone(), None);
        e.set_library(lib, &p).unwrap();
        p.take();
        (e, p, dir)
    };

    // R2-10: Force-stopping a pending BLE voice start MUST reject a late VoiceStart confirmation!
    {
        let mut lib = sample_library();
        lib.remotes[0].connections = vec![Connection {
            transport: ConnectionTransport::Bluetooth,
            vendor: 0x1915,
            product: 0x0001,
            units: vec!["AA:BB:CC:DD:EE:FF".into()],
            vendor_id_source: None,
        }];
        lib.remotes[0].voice_protocol = Some(VoiceProtocolId::Fiber0d);
        let (mut e, p, dir) = make_rt("ble-late-start", lib);
        e.handle_source_event_from(
            Some("ble:AA:BB:CC:DD:EE:FF"),
            SourceEvent::StatusChanged(SourceStatus {
                source_id: "ble:AA:BB:CC:DD:EE:FF".into(),
                transport: TransportKind::BleDirect,
                keys: ChannelHealth::Ready,
                voice: ChannelHealth::Ready,
                exclusive_keys: true,
            }),
            1,
            &p,
        );
        let (start_cmd, _) = e.handle_source_event_from(
            Some("ble:AA:BB:CC:DD:EE:FF"),
            SourceEvent::Key { trigger: "hid:7:234".into(), down: true, raw_packet: None },
            10,
            &p,
        );
        assert_eq!(start_cmd, Some(true));
        let (stop_cmd, _) = e.force_stop_voice(&p);
        assert_eq!(stop_cmd, Some(false));
        p.take();
        // Late hardware confirmation for the cancelled start must NOT reopen audio and must return Some(false)!
        let (late_cmd, _) = e.handle_source_event_from(
            Some("ble:AA:BB:CC:DD:EE:FF"),
            SourceEvent::VoiceStart,
            25,
            &p,
        );
        assert_eq!(late_cmd, Some(false));
        assert!(p.take().is_empty(), "late BLE confirmation after force_stop must not reopen audio");
        // Next fresh VoiceStart after stale confirmation was consumed succeeds cleanly!
        e.handle_source_event_from(
            Some("ble:AA:BB:CC:DD:EE:FF"),
            SourceEvent::VoiceStart,
            100,
            &p,
        );
        assert!(p.take().iter().any(|ev| ev.starts_with("audio_start")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R2-11: Disconnected evicts stale Ready status for that peer!
    {
        let mut lib = sample_library();
        lib.remotes[0].connections = vec![Connection {
            transport: ConnectionTransport::Bluetooth,
            vendor: 0x1915,
            product: 0x0001,
            units: vec!["AA:BB:CC:DD:EE:FF".into()],
            vendor_id_source: None,
        }];
        let (mut e, p, dir) = make_rt("ble-disc-evict", lib);
        e.handle_source_event_from(
            Some("ble:AA:BB:CC:DD:EE:FF"),
            SourceEvent::StatusChanged(SourceStatus {
                source_id: "ble:AA:BB:CC:DD:EE:FF".into(),
                transport: TransportKind::BleDirect,
                keys: ChannelHealth::Ready,
                voice: ChannelHealth::Ready,
                exclusive_keys: true,
            }),
            1,
            &p,
        );
        assert!(e.status.keys_ready() && e.status.voice_ready());
        e.handle_source_event_from(Some("ble:AA:BB:CC:DD:EE:FF"), SourceEvent::Disconnected, 10, &p);
        assert!(!e.status.keys_ready() && !e.status.voice_ready(), "Disconnected must evict stale Ready state");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R2-12: Add Remote wizard enrolling 2nd BLE remote while USB 0416 is active captures BLE keys!
    {
        let (mut e, p, dir) = make_rt("enroll-2nd-ble", sample_library());
        e.set_learn_mode_for(
            true,
            Some(LearnTarget {
                vendor: Some(0x1915),
                product: Some(0x0001),
                ble_address: Some("CC:DD:EE:FF:00:11".into()),
                ..Default::default()
            }),
            &p,
        );
        let (_, notes_ble) = e.handle_source_event_from(
            Some("ble:CC:DD:EE:FF:00:11"),
            SourceEvent::Key { trigger: "hid:7:40".into(), down: true, raw_packet: None },
            20,
            &p,
        );
        assert!(notes_ble.iter().any(|n| matches!(n, UiNotification::LearnedKey { trigger, .. } if trigger == "hid:7:40")));
        // Meanwhile active USB remote presses are filtered out while enrolling BLE target!
        let (_, notes_usb) = e.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::Key { trigger: "hid:7:40".into(), down: true, raw_packet: None },
            25,
            &p,
        );
        assert!(notes_usb.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R2-15: Corrupt chat-focus.json sets chat_focus_load_error and blocks silent overwrite!
    {
        let dir = std::env::temp_dir().join(format!("r2-corrupt-cf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("chat-focus.json"), "{unfinished").unwrap();
        let mut e = RuntimeEngine::new(dir.clone(), None);
        assert!(e.chat_focus_load_error.is_some());
        assert!(e.save_chat_focus_config(ChatFocusConfig::default(), "darwin").is_err());
        assert_eq!(std::fs::read_to_string(dir.join("chat-focus.json")).unwrap(), "{unfinished");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R2-18: Failed manual focus target MUST NOT fall back to generic focus_chat, and live app mismatch aborts focus!
    {
        let (mut e, p, dir) = make_rt("manual-no-fallback", sample_library());
        *p.fail_ui_element.lock().unwrap() = true;
        let mut apps = BTreeMap::new();
        apps.insert(
            "com.example.chat".into(),
            ChatFocusAppEntry {
                name: "Chat".into(),
                mode: "manual".into(),
                enabled: true,
                spec: Some(UiElementSpec {
                    app_name: "Chat".into(),
                    role: "AXTextArea".into(),
                    label: "输入".into(),
                    signature: "sig".into(),
                }),
                locator: None,
                history_spec: None,
                page_scroll: false,
            },
        );
        e.save_chat_focus_config(
            ChatFocusConfig {
                enabled: true,
                voice_auto_focus: true,
                apps,
            },
            "darwin",
        )
        .unwrap();
        *p.live_foreground_app.lock().unwrap() = Some("com.example.chat".into());
        e.update_foreground_app_with_platform(Some("com.example.chat".into()), &p);
        let out = p.take();
        assert!(
            !out.contains(&"focus_chat".into()),
            "failed manual target must NEVER silently fall back to generic focus_chat, got {out:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R2-21: HoldMode::Latch Shift MUST stay latched when physical key-up happens in a muted app layer!
    {
        let mut lib = sample_library();
        lib.remotes[0].profiles[0]
            .buttons
            .iter_mut()
            .find(|b| b.id == "b-hold")
            .unwrap()
            .action = Action::Hold {
            keys: vec!["shift".into()],
            target: HoldMode::Latch,
        };
        lib.remotes[0].profiles[0].app_layers[0].overrides.insert(
            "b-hold".into(),
            BTreeMap::from([(GestureSlot::Single, Action::None)]),
        );
        let (mut e, p, dir) = make_rt("latch-muted-layer", lib);
        e.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::Key { trigger: "hid:7:225".into(), down: true, raw_packet: None },
            100,
            &p,
        );
        assert!(p.take().contains(&"keys:shift:down".into()));
        e.update_foreground_app_with_platform(Some("com.microsoft.VSCode".into()), &p);
        e.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::Key { trigger: "hid:7:225".into(), down: false, raw_packet: None },
            150,
            &p,
        );
        assert!(
            !p.take().contains(&"keys:shift:up".into()),
            "latched Shift must NOT release on physical key-up in muted app layer"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R2-24: Default-mic restore failure on normal audio teardown surfaces visible error toast!
    {
        let mut lib = sample_library();
        lib.remotes[0].connections = vec![Connection {
            transport: ConnectionTransport::Bluetooth,
            vendor: 0x1915,
            product: 0x0001,
            units: Vec::new(),
            vendor_id_source: None,
        }];
        lib.remotes[0].voice_protocol = Some(VoiceProtocolId::Fiber0d);
        let (mut e, p, dir) = make_rt("audio-stop-err", lib);
        *p.fail_audio_stop.lock().unwrap() = true;
        e.handle_source_event_from(
            Some("ble:dongle"),
            SourceEvent::StatusChanged(SourceStatus {
                source_id: "ble:dongle".into(),
                transport: TransportKind::BleDirect,
                keys: ChannelHealth::Ready,
                voice: ChannelHealth::Ready,
                exclusive_keys: true,
            }),
            1,
            &p,
        );
        e.handle_source_event_from(Some("ble:dongle"), SourceEvent::VoiceStart, 10, &p);
        e.handle_source_event_from(Some("ble:dongle"), SourceEvent::VoiceEnd, 20, &p);
        let (_, end_notes) = e.tick(400, &p);
        assert!(
            end_notes
                .iter()
                .any(|n| matches!(n, UiNotification::Toast { is_error: true, message } if message.contains("恢复默认麦克风失败"))),
            "audio_stop_checked failure must surface error toast, got {end_notes:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn round3_audit_regressions_all_pass() {
    use remotehub_core::source::{ChannelHealth, SourceStatus, TransportKind};
    use remotehub_runtime::{ChatFocusAppEntry, ChatFocusConfig, LearnTarget};

    let make_rt = |tag: &str, lib: RemoteLibrary| -> (RuntimeEngine, MockPlatform, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("rt-r3-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        lib.save_to_dir(&dir, Some("darwin")).unwrap();
        let p = MockPlatform::default();
        *p.virtual_mic_ready.lock().unwrap() = true;
        let e = RuntimeEngine::new(dir.clone(), None);
        (e, p, dir)
    };

    // R3-04: Hot-reload (`set_library`) while awaiting BLE confirmation MUST keep stale-start
    // suppression active so a delayed VoiceStart cannot restart recording!
    {
        let mut lib = sample_library();
        lib.remotes[0].connections = vec![Connection {
            transport: ConnectionTransport::Bluetooth,
            vendor: 0x1915,
            product: 0x0001,
            units: Vec::new(),
            vendor_id_source: None,
        }];
        lib.remotes[0].voice_protocol = Some(VoiceProtocolId::Fiber0d);
        lib.remotes[0].voice.mic_source = MicSource::Remote;
        lib.remotes[0].voice.trigger_keys = vec!["alt".into()];
        let (mut e, p, dir) = make_rt("r3-reload-stale-voice", lib.clone());
        e.handle_source_event_from(
            Some("ble:AA:BB:CC:DD:EE:FF"),
            SourceEvent::StatusChanged(SourceStatus {
                source_id: "ble:AA:BB:CC:DD:EE:FF".into(),
                transport: TransportKind::BleDirect,
                keys: ChannelHealth::Ready,
                voice: ChannelHealth::Ready,
                exclusive_keys: true,
            }),
            1,
            &p,
        );
        // Physical voice key down puts voice session into pending_remote_start
        e.handle_source_event_from(
            Some("ble:AA:BB:CC:DD:EE:FF"),
            SourceEvent::Key {
                trigger: "hid:7:234".into(),
                down: true,
                raw_packet: None,
            },
            10,
            &p,
        );
        // Hot-reload same library cancels the pending request
        e.set_library(lib, &p).unwrap();
        let _ = p.take();
        // Delayed BLE VoiceStart arrives -> MUST be suppressed!
        e.handle_source_event_from(
            Some("ble:AA:BB:CC:DD:EE:FF"),
            SourceEvent::VoiceStart,
            25,
            &p,
        );
        let evs = p.take();
        assert!(
            !evs.iter().any(|s| s.starts_with("audio_start") || s.contains("keys:alt:down")),
            "delayed BLE VoiceStart after hot-reload must NOT start recording, got {evs:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R3-11: Disconnecting while holding a button with single+long mappings MUST NOT fire single-click!
    {
        let mut lib = sample_library();
        let b = lib.remotes[0].profiles[0]
            .buttons
            .iter_mut()
            .find(|b| b.id == "b-ok")
            .unwrap();
        b.action = Action::Common {
            target: "play_pause".into(),
        };
        b.long_action = Action::Common {
            target: "copy".into(),
        };
        let (mut e, p, dir) = make_rt("r3-disconnect-no-click", lib);
        e.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::Key {
                trigger: "hid:7:40".into(),
                down: true,
                raw_packet: None,
            },
            100,
            &p,
        );
        let _ = p.take();
        e.handle_source_event_from(Some("usb:0416:0602"), SourceEvent::Disconnected, 150, &p);
        let evs = p.take();
        assert!(
            !evs.iter().any(|s| s.contains("play_pause")),
            "disconnect while key held must NOT fire mapped single-click action, got {evs:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R3-12: USB learn target with transport="usb" MUST reject BLE packet sharing the same VID/PID!
    {
        let (mut e, p, dir) = make_rt("r3-learn-transport", sample_library());
        e.set_learn_mode_for(
            true,
            Some(LearnTarget {
                vendor: Some(0x1915),
                product: Some(0x0001),
                ble_address: None,
                transport: Some("usb".into()),
                source_id: None,
            }),
            &p,
        );
        let (_, notes) = e.handle_source_event_from(
            Some("ble:AA:BB:CC:DD:EE:FF"),
            SourceEvent::Key {
                trigger: "hid:7:40".into(),
                down: true,
                raw_packet: Some(RawKeyPacket {
                    source: "captured".into(),
                    transport: "ble_direct".into(),
                    vendor: 0x1915,
                    product: 0x0001,
                    interface: None,
                    report_id: Some(1),
                    usage_page: Some(7),
                    usage: Some(40),
                    press_hex: "00002800".into(),
                    release_hex: String::new(),
                }),
            },
            100,
            &p,
        );
        assert!(
            !notes.iter().any(|n| matches!(n, UiNotification::LearnedKey { .. })),
            "BLE packet with same VID/PID must NOT leak into USB learn target"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R3-13: Explicit chat-focus target MUST skip when live `foreground_app_id()` returns `None`!
    {
        let mut lib = sample_library();
        lib.remotes[0].voice.auto_focus = true;
        let (mut e, p, dir) = make_rt("r3-focus-live-none", lib);
        let mut apps = BTreeMap::new();
        apps.insert(
            "com.tencent.xinWeChat".into(),
            ChatFocusAppEntry {
                enabled: true,
                name: "微信".into(),
                mode: "auto".into(),
                spec: None,
                locator: None,
                history_spec: None,
                page_scroll: false,
            },
        );
        e.save_chat_focus_config(
            ChatFocusConfig {
                enabled: true,
                voice_auto_focus: true,
                apps,
            },
            "darwin",
        )
        .unwrap();
        // Direct trait default check when live foreground_app_id() == None
        *p.live_foreground_app.lock().unwrap() = None;
        let focused = p
            .focus_chat_input_for_app(Some("com.tencent.xinWeChat"), None)
            .unwrap();
        assert!(!focused, "focus_chat_input_for_app must skip when live foreground_app_id is None");
        assert!(p.take().is_empty());
        // Engine app-switch check when live foreground_app_id() == None
        e.update_foreground_app_with_platform(Some("com.tencent.xinWeChat".into()), &p);
        assert!(
            p.take().is_empty(),
            "whitelist auto-focus must NOT run when live foreground app cannot be confirmed"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R3-17: `reload_chat_focus_from_disk()` MUST return Err when chat-focus.json is corrupt!
    {
        let (mut e, _p, dir) = make_rt("r3-reload-cf-err", sample_library());
        std::fs::write(dir.join("chat-focus.json"), "{ invalid json").unwrap();
        assert!(e.reload_chat_focus_from_disk().is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn round4_audit_regressions_runtime() {
    use remotehub_core::model::{UiElementOp, UiElementSpec};
    use remotehub_runtime::cli_ipc::{send_live_request_checked, CliIpcServer};
    use remotehub_runtime::platform::{ChatFocusAppEntry, ChatFocusConfig, LearnTarget};

    let make_rt = |tag: &str, lib: RemoteLibrary| {
        let dir = std::env::temp_dir().join(format!("rh-r4-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        lib.save_to_dir(&dir, Some("darwin")).unwrap();
        let e = RuntimeEngine::new(dir.clone(), None);
        (e, MockPlatform::default(), dir)
    };

    // R4-01: Default PlatformBackend::is_audio_device_ready(Some(missing)) MUST return Err!
    {
        struct MinimalPlatform;
        impl PlatformBackend for MinimalPlatform {
            fn platform_name(&self) -> &'static str { "linux" }
            fn send_keys(&self, _: &[String], _: bool) -> Result<(), String> { Ok(()) }
            fn tap_keys(&self, _: &[String]) -> Result<(), String> { Ok(()) }
            fn send_media(&self, _: &str) -> Result<(), String> { Ok(()) }
            fn scroll(&self, _: bool) -> Result<(), String> { Ok(()) }
            fn mouse_button(&self, _: MouseAction, _: bool) -> Result<(), String> { Ok(()) }
            fn mouse_double_click(&self) -> Result<(), String> { Ok(()) }
            fn type_text(&self, _: &str, _: bool) -> Result<(), String> { Ok(()) }
            fn run_common(&self, _: &str) -> Result<(), String> { Ok(()) }
            fn toggle_app(&self, _: &str) -> Result<(), String> { Ok(()) }
            fn open_file(&self, _: &str, _: Option<&str>) -> Result<(), String> { Ok(()) }
            fn window_op(&self, _: WindowOp) -> Result<(), String> { Ok(()) }
            fn run_mac_shortcut(&self, _: &str) -> Result<(), String> { Ok(()) }
            fn list_mac_shortcuts(&self) -> Vec<String> { Vec::new() }
            fn run_ui_element(&self, _: &str, _: UiElementOp, _: &UiElementSpec) -> Result<(), String> { Ok(()) }
            fn pick_ui_element(&self) -> Result<PickedUiElement, String> { Err("unsupported".into()) }
            fn run_app_menu(&self, _: &str, _: &[String]) -> Result<(), String> { Ok(()) }
            fn focus_chat_input(&self) -> Result<bool, String> { Ok(false) }
            fn foreground_app_id(&self) -> Option<String> { None }
            fn is_virtual_mic_ready(&self) -> bool { false }
            fn audio_start(&self, _: f32, _: bool) -> Result<(), String> { Ok(()) }
            fn audio_feed_pcm16k(&self, _: &[u8]) -> Result<(), String> { Ok(()) }
            fn audio_stop(&self) {}
            fn autostart_enabled(&self) -> bool { false }
            fn set_autostart(&self, _: bool) -> Result<(), String> { Ok(()) }
            fn permissions_status(&self) -> PermissionsSnapshot { MockPlatform::default().permissions_status() }
            fn open_permission_settings(&self, _: &str) -> Result<(), String> { Ok(()) }
            fn list_detected_devices(&self) -> Vec<DetectedDevice> { Vec::new() }
            fn sync_suppressed_keys(&self, _: u16, _: u16, _: &[String]) -> Result<(), String> { Ok(()) }
            fn trigger_exclusive_takeover(&self, _: bool) -> Result<String, String> { Ok(String::new()) }
        }
        let mp = MinimalPlatform;
        assert!(
            mp.is_audio_device_ready(Some("NonExistent Output")).is_err(),
            "default is_audio_device_ready must reject unknown output_device"
        );
    }

    // R4-12: Startup corrupt chat-focus.json uses safe disabled default; reload failure keeps previous valid whitelist!
    {
        let dir = std::env::temp_dir().join(format!("rh-r4-cf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        sample_library().save_to_dir(&dir, Some("darwin")).unwrap();
        std::fs::write(dir.join("chat-focus.json"), "{ broken").unwrap();
        let mut e = RuntimeEngine::new(dir.clone(), None);
        assert!(e.chat_focus_load_error.is_some());
        assert!(!e.chat_focus.enabled && !e.chat_focus.voice_auto_focus && e.chat_focus.apps.is_empty());

        // Now write a valid custom whitelist, reload it, then corrupt disk and verify reload preserves it!
        let mut apps = BTreeMap::new();
        apps.insert(
            "com.example.chat".into(),
            ChatFocusAppEntry {
                enabled: true,
                name: "Chat".into(),
                mode: "auto".into(),
                spec: None,
                locator: None,
                history_spec: None,
                page_scroll: false,
            },
        );
        let valid_cf = ChatFocusConfig {
            enabled: true,
            voice_auto_focus: true,
            apps,
        };
        std::fs::write(
            dir.join("chat-focus.json"),
            serde_json::to_string_pretty(&valid_cf).unwrap(),
        )
        .unwrap();
        e.reload_chat_focus_from_disk().unwrap();
        assert!(e.chat_focus.apps.contains_key("com.example.chat"));

        std::fs::write(dir.join("chat-focus.json"), "{ corrupted again").unwrap();
        assert!(e.reload_chat_focus_from_disk().is_err());
        assert!(
            e.chat_focus.apps.contains_key("com.example.chat"),
            "failed reload must preserve previous valid chat_focus whitelist"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R4-11: OS-paired Bluetooth HID packet (`os_hid_ble`) matches bluetooth learn target and rejects usb learn target!
    {
        let (mut e, p, dir) = make_rt("os-hid-ble", sample_library());
        let pkt = RawKeyPacket {
            source: "captured".into(),
            transport: "os_hid_ble".into(),
            vendor: 0x1915,
            product: 0x0001,
            interface: None,
            report_id: Some(1),
            usage_page: Some(7),
            usage: Some(40),
            press_hex: "28".into(),
            release_hex: String::new(),
        };
        e.set_learn_mode_for(
            true,
            Some(LearnTarget {
                vendor: Some(0x1915),
                product: Some(0x0001),
                ble_address: None,
                transport: Some("usb".into()),
                source_id: None,
            }),
            &p,
        );
        let (_, notes_usb) = e.handle_source_event_from(
            Some("macos:iohid"),
            SourceEvent::Key {
                trigger: "hid:7:40".into(),
                down: true,
                raw_packet: Some(pkt.clone()),
            },
            10,
            &p,
        );
        assert!(
            !notes_usb.iter().any(|n| matches!(n, UiNotification::LearnedKey { .. })),
            "os_hid_ble must not match USB learn target"
        );

        e.set_learn_mode_for(
            true,
            Some(LearnTarget {
                vendor: Some(0x1915),
                product: Some(0x0001),
                ble_address: None,
                transport: Some("bluetooth".into()),
                source_id: None,
            }),
            &p,
        );
        let (_, notes_ble) = e.handle_source_event_from(
            Some("macos:iohid"),
            SourceEvent::Key {
                trigger: "hid:7:40".into(),
                down: true,
                raw_packet: Some(pkt),
            },
            20,
            &p,
        );
        assert!(
            notes_ble.iter().any(|n| matches!(n, UiNotification::LearnedKey { .. })),
            "os_hid_ble must match Bluetooth learn target"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R4-16: send_live_request_checked distinguishes offline (Ok(None)) vs post-connect error (Err)!
    {
        let dir = std::env::temp_dir().join(format!("rh-r4-ipc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(matches!(
            send_live_request_checked(&dir, "reload", serde_json::json!({})),
            Ok(None)
        ));
        let server = CliIpcServer::bind(&dir).unwrap();
        let srv_handle = std::thread::spawn(move || {
            let _ = server.accept_one(|_, _| remotehub_runtime::cli_ipc::CliIpcResponse {
                ok: true,
                payload: serde_json::json!({"ok": true}),
            });
        });
        let res = send_live_request_checked(&dir, "reload", serde_json::json!({})).unwrap();
        assert!(res.is_some_and(|r| r.ok));
        let _ = srv_handle.join();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn round5_audit_regressions_runtime() {
    use remotehub_runtime::cli_ipc::{CliIpcServer, MAX_IPC_FRAME_BYTES};
    use remotehub_runtime::parse_persisted_chat_focus_json;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpStream;

    // R5-06: Structurally invalid `{}` in chat-focus.json MUST be rejected and preserve prior whitelist!
    {
        assert!(parse_persisted_chat_focus_json("{}").is_err());
        let dir = std::env::temp_dir().join(format!("rh-r5-cf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        sample_library().save_to_dir(&dir, Some("darwin")).unwrap();
        std::fs::write(dir.join("chat-focus.json"), "{}").unwrap();
        let e = RuntimeEngine::new(dir.clone(), None);
        assert!(e.chat_focus_load_error.is_some());
        assert!(!e.chat_focus.voice_auto_focus);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R5-09: Replacing library during pending remote voice start flags pending collector stop!
    {
        let mut lib = sample_library();
        lib.remotes[0].profiles[0]
            .buttons
            .iter_mut()
            .find(|b| b.role == "voice")
            .unwrap()
            .trigger = "hid:7:62".into();
        let dir = std::env::temp_dir().join(format!("rh-r5-vstop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        lib.save_to_dir(&dir, Some("darwin")).unwrap();
        let mut e = RuntimeEngine::new(dir.clone(), None);
        let p = MockPlatform::default();
        *p.virtual_mic_ready.lock().unwrap() = true;
        e.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::StatusChanged(SourceStatus {
                source_id: "usb:0416:0602".into(),
                transport: TransportKind::UsbDirect,
                keys: ChannelHealth::Ready,
                voice: ChannelHealth::Ready,
                exclusive_keys: true,
            }),
            1,
            &p,
        );
        let (cmd, _) = e.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::Key {
                trigger: "hid:7:62".into(),
                down: true,
                raw_packet: None,
            },
            10,
            &p,
        );
        assert_eq!(cmd, Some(true));
        let gen_before = e.voice_generation();
        e.set_library(sample_library(), &p).unwrap();
        assert!(
            e.take_pending_collector_voice_stop(),
            "switching/saving library during pending hardware voice start must command collectors to stop"
        );
        assert!(e.voice_generation() > gen_before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R5-16 & R5-25: Primary-instance IPC lock blocks second owner & rejects >1 MiB frame!
    {
        let dir = std::env::temp_dir().join(format!("rh-r5-ipc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let srv1 = CliIpcServer::bind(&dir).unwrap();
        let err2 = CliIpcServer::bind(&dir).err().expect("second bind must fail");
        assert_eq!(err2.kind(), std::io::ErrorKind::AlreadyExists);

        let port = srv1.port();
        let h = std::thread::spawn(move || {
            srv1.accept_one(|_, _| remotehub_runtime::cli_ipc::CliIpcResponse {
                ok: true,
                payload: serde_json::json!({}),
            })
        });
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let huge = "x".repeat(MAX_IPC_FRAME_BYTES + 64) + "\n";
        let _ = stream.write_all(huge.as_bytes());
        let _ = stream.flush();
        let mut line = String::new();
        let _ = BufReader::new(stream).read_line(&mut line);
        assert!(line.contains("request_too_large"), "expected request_too_large, got {line:?}");
        let _ = h.join();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R5-18: CancelKeys on HID unplug cancels held gesture WITHOUT firing mapped single click!
    {
        let mut lib = sample_library();
        let b = lib.remotes[0].profiles[0]
            .buttons
            .iter_mut()
            .find(|b| b.trigger == "hid:7:40")
            .unwrap();
        b.action = Action::Common { target: "play_pause".into() };
        b.long_action = Action::Common { target: "copy".into() };
        let dir = std::env::temp_dir().join(format!("rh-r5-unplug-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        lib.save_to_dir(&dir, Some("darwin")).unwrap();
        let mut e = RuntimeEngine::new(dir.clone(), None);
        let p = MockPlatform::default();
        *p.virtual_mic_ready.lock().unwrap() = true;
        e.handle_source_event_from(
            Some("windows:rawinput"),
            SourceEvent::Key {
                trigger: "hid:7:40".into(),
                down: true,
                raw_packet: None,
            },
            100,
            &p,
        );
        p.take();
        e.handle_source_event_from(
            Some("windows:rawinput"),
            SourceEvent::CancelKeys(vec!["hid:7:40".into()]),
            150,
            &p,
        );
        e.tick(800, &p);
        assert!(
            p.take().is_empty(),
            "CancelKeys on HID unplug must NOT fire single-click or long-press action"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn round6_audit_regressions_runtime() {
    use remotehub_runtime::parse_persisted_chat_focus_json;

    // R6-06: Partial chat-focus app entry missing `enabled` or `mode` MUST be rejected!
    {
        let bad = r#"{"enabled": true, "apps": {"com.tencent.xinWeChat": {"name": "WeChat"}}}"#;
        assert!(
            parse_persisted_chat_focus_json(bad).is_err(),
            "entry missing enabled/mode must be rejected"
        );
        let bad_mode = r#"{"enabled": true, "apps": {"com.tencent.xinWeChat": {"name": "WeChat", "mode": "bogus", "enabled": true}}}"#;
        assert!(parse_persisted_chat_focus_json(bad_mode).is_err());
    }

    // R6-03: External CLI edit on disk MUST prevent stale GUI `set_library` from silently overwriting!
    {
        let dir = std::env::temp_dir().join(format!("rh-r6-cas-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let initial = sample_library();
        initial.save_to_dir(&dir, Some("darwin")).unwrap();
        let mut eng = RuntimeEngine::new(dir.clone(), None);
        let p = MockPlatform::default();

        // Simulate concurrent CLI editing profile name directly on disk
        let mut cli_lib = initial.clone();
        cli_lib.remotes[0].profiles[0].name = "CLI修改方案".into();
        cli_lib.save_to_dir(&dir, Some("darwin")).unwrap();

        // Stale GUI snapshot tries to rename remote
        let mut stale_gui_lib = initial;
        stale_gui_lib.remotes[0].name = "GUI旧快照名称".into();
        let err = eng.set_library(stale_gui_lib, &p);
        assert!(
            err.is_err(),
            "stale GUI save must reject overwriting newer concurrent CLI edit"
        );
        let (reloaded, _) = RemoteLibrary::load_from_dir(&dir).unwrap();
        assert_eq!(reloaded.remotes[0].profiles[0].name, "CLI修改方案");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R6-13: Shared HID unplug (`CancelKeys`) while holding voice key MUST end voice & release Alt!
    {
        let mut lib = sample_library();
        lib.remotes[0].voice.mic_source = MicSource::Computer;
        lib.remotes[0].voice.trigger_keys = vec!["alt".into()];
        lib.remotes[0].profiles[0]
            .buttons
            .iter_mut()
            .find(|b| b.role == "voice")
            .unwrap()
            .trigger = "hid:7:62".into();
        let dir = std::env::temp_dir().join(format!("rh-r6-vunplug-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        lib.save_to_dir(&dir, Some("darwin")).unwrap();
        let mut eng = RuntimeEngine::new(dir.clone(), None);
        let p = MockPlatform::default();
        let (_, notes_down) = eng.handle_source_event_from(
            Some("macos:hid"),
            SourceEvent::Key {
                trigger: "hid:7:62".into(),
                down: true,
                raw_packet: None,
            },
            100,
            &p,
        );
        assert!(
            notes_down
                .iter()
                .any(|n| matches!(n, UiNotification::VoiceActive { active: true }))
        );
        let evs_down = p.take();
        assert!(evs_down.iter().any(|e| e == "keys:alt:down"));

        let (_, notes_cancel) = eng.handle_source_event_from(
            Some("macos:hid"),
            SourceEvent::CancelKeys(vec!["hid:7:62".into()]),
            150,
            &p,
        );
        assert!(
            notes_cancel
                .iter()
                .any(|n| matches!(n, UiNotification::VoiceActive { active: false })),
            "CancelKeys on held voice key must emit VoiceActive(false)"
        );
        let evs_up = p.take();
        assert!(
            evs_up.iter().any(|e| e == "keys:alt:up"),
            "CancelKeys on held voice key must release Alt, got {evs_up:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn round7_runtime_regression_suite() {
    use remotehub_runtime::{ChatFocusAppEntry, ChatFocusConfig, parse_persisted_chat_focus_json};
    use std::collections::BTreeMap;

    // R7-01:
    // (a) Toggling chat auto-focus MUST reject overwriting a newer concurrent CLI edit on remotes.json!
    // (b) After IPC reload advances disk_fingerprint, an older frontend revision MUST be rejected by set_library_checked!
    {
        let dir = std::env::temp_dir().join(format!("rh-r7-cas-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let initial = sample_library();
        initial.save_to_dir(&dir, Some("darwin")).unwrap();
        let mut eng = RuntimeEngine::new(dir.clone(), None);
        let p = MockPlatform::default();
        let old_frontend_rev = eng.disk_fingerprint().map(str::to_string);
        assert!(old_frontend_rev.is_some());

        // Simulate concurrent CLI rename on disk
        let mut cli_lib = initial.clone();
        cli_lib.remotes[0].name = "CLI新名称".into();
        cli_lib.save_to_dir(&dir, Some("darwin")).unwrap();

        // (a) save_chat_focus_config toggling voice_auto_focus MUST detect conflict on remotes.json!
        let mut cf = eng.chat_focus.clone();
        cf.voice_auto_focus = !cf.voice_auto_focus;
        assert!(
            eng.save_chat_focus_config(cf, "darwin").is_err(),
            "chat-focus save touching remotes.json must reject concurrent external edit"
        );
        let (disk_after_cf, _) = RemoteLibrary::load_from_dir(&dir).unwrap();
        assert_eq!(disk_after_cf.remotes[0].name, "CLI新名称");

        // (b) Reload advances engine fingerprint; stale frontend revision MUST still be rejected!
        let ((lib_res, _), new_fp) =
            remotehub_core::model::load_library_chat_focus_and_fingerprint(&dir);
        let (reloaded, _) = lib_res.unwrap();
        eng.apply_committed_state_with_fingerprint(reloaded, None, new_fp, &p);
        let mut stale_frontend_lib = initial;
        stale_frontend_lib.remotes[0].name = "前端旧快照".into();
        assert!(
            eng.set_library_checked(stale_frontend_lib, old_frontend_rev.as_deref(), &p)
                .is_err(),
            "stale frontend revision after reload must be rejected"
        );
        let (disk_final, _) = RemoteLibrary::load_from_dir(&dir).unwrap();
        assert_eq!(disk_final.remotes[0].name, "CLI新名称");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R7-02: Cycling profile when disk was externally edited MUST NOT change in-memory profile or emit success toast!
    {
        let dir = std::env::temp_dir().join(format!("rh-r7-cycle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = sample_library();
        let mut p2 = lib.remotes[0].profiles[0].clone();
        p2.id = "second".into();
        p2.name = "演示模式".into();
        lib.remotes[0].profiles.push(p2);
        lib.save_to_dir(&dir, Some("darwin")).unwrap();

        let mut eng = RuntimeEngine::new(dir.clone(), None);
        let p = MockPlatform::default();
        let orig_active_profile = eng.library.remotes[0].active_profile_id.clone();

        // External CLI edit on disk
        let mut ext = lib.clone();
        ext.remotes[0].name = "外部已修改".into();
        ext.save_to_dir(&dir, Some("darwin")).unwrap();

        let notes = eng.cycle_profile_now(100, &p);
        assert_eq!(
            eng.library.remotes[0].active_profile_id, orig_active_profile,
            "conflict during cycle_profile must leave in-memory active profile unchanged"
        );
        assert!(
            notes
                .iter()
                .any(|n| matches!(n, UiNotification::Toast { is_error: true, .. })),
            "conflict during cycle_profile must emit an error toast, got {notes:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R7-09: Blocked browsers (`com.google.Chrome`) and self app (`org.remotehub.desktop`) MUST be
    // rejected on chat-focus parse, save, AND runtime whitelist lookup!
    {
        let blocked_browser_json = r#"{"enabled": true, "apps": {"com.google.Chrome": {"name": "Chrome", "mode": "auto", "enabled": true}}}"#;
        assert!(parse_persisted_chat_focus_json(blocked_browser_json).is_err());

        let self_app_json = r#"{"enabled": true, "apps": {"org.remotehub.desktop": {"name": "Self", "mode": "auto", "enabled": true}}}"#;
        assert!(parse_persisted_chat_focus_json(self_app_json).is_err());

        let dir = std::env::temp_dir().join(format!("rh-r7-chat-blocked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = sample_library();
        lib.remotes[0].voice.mic_source = MicSource::Computer;
        lib.save_to_dir(&dir, Some("darwin")).unwrap();
        let mut eng = RuntimeEngine::new(dir.clone(), None);
        let p = MockPlatform::default();
        let mut bad_cfg = ChatFocusConfig {
            enabled: true,
            voice_auto_focus: true,
            apps: BTreeMap::new(),
        };
        bad_cfg.apps.insert(
            "com.google.Chrome".into(),
            ChatFocusAppEntry {
                name: "Chrome".into(),
                mode: "auto".into(),
                enabled: true,
                spec: None,
                locator: None,
                history_spec: None,
                page_scroll: false,
            },
        );
        assert!(eng.save_chat_focus_config(bad_cfg.clone(), "darwin").is_err());

        // Even if forced in-memory, runtime lookup MUST refuse blocked browsers!
        eng.chat_focus = bad_cfg;
        eng.update_foreground_app(Some("com.google.Chrome".into()));
        let (_, _) = eng.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::Key {
                trigger: "hid:7:62".into(),
                down: true,
                raw_packet: None,
            },
            100,
            &p,
        );
        let calls = p.take();
        assert!(
            !calls.iter().any(|c| c.starts_with("focus_chat:")),
            "runtime lookup must refuse blocked browser com.google.Chrome, got {calls:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn round8_runtime_regression_suite() {
    use remotehub_core::model::RawKeyPacket;
    use remotehub_runtime::ChatFocusConfig;

    // R8-03: Concurrent external edit to `chat-focus.json` MUST be rejected on BOTH chat-only save
    // AND dual-file auto-focus toggle!
    {
        let dir = std::env::temp_dir().join(format!("rh-r8-cf-cas-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        sample_library().save_to_dir(&dir, Some("darwin")).unwrap();
        let mut eng = RuntimeEngine::new(dir.clone(), None);
        let orig_cf_rev = eng.chat_focus_disk_fingerprint().map(str::to_string);

        // External writer modifies `chat-focus.json` on disk
        let ext_cf = r#"{"enabled": true, "voice_auto_focus": true, "apps": {}}"#;
        remotehub_core::model::commit_chat_focus_only(&dir, ext_cf).unwrap();

        // Stale dual-file toggle (`voice_auto_focus: false`) MUST fail!
        let stale_toggle = ChatFocusConfig {
            enabled: false,
            voice_auto_focus: false,
            apps: Default::default(),
        };
        assert!(
            eng.save_chat_focus_config_checked(stale_toggle, orig_cf_rev.as_deref(), "darwin")
                .is_err(),
            "stale dual-file chat-focus save must detect external chat-focus.json modification"
        );

        // Stale chat-only save (`enabled: false`, same `voice_auto_focus`) MUST also fail!
        let stale_chat_only = ChatFocusConfig {
            enabled: false,
            voice_auto_focus: true,
            apps: Default::default(),
        };
        assert!(
            eng.save_chat_focus_config_checked(stale_chat_only, orig_cf_rev.as_deref(), "darwin")
                .is_err(),
            "stale chat-only save must detect external chat-focus.json modification"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R8-04: Capturing a previously unseen hardware packet MUST emit `LibraryChanged`!
    {
        let dir = std::env::temp_dir().join(format!("rh-r8-pkt-notify-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let lib = sample_library();
        lib.save_to_dir(&dir, Some("darwin")).unwrap();
        let mut eng = RuntimeEngine::new(dir.clone(), None);
        let p = MockPlatform::default();
        let pkt = RawKeyPacket {
            source: "captured".into(),
            transport: "os_hid_usb".into(),
            vendor: 0x0416,
            product: 0x0602,
            interface: None,
            report_id: None,
            usage_page: Some(7),
            usage: Some(40),
            press_hex: "0000280000000000".into(),
            release_hex: String::new(),
        };
        let (_, notes) = eng.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::Key {
                trigger: "hid:7:40".into(),
                down: true,
                raw_packet: Some(pkt),
            },
            100,
            &p,
        );
        assert!(
            notes
                .iter()
                .any(|n| matches!(n, UiNotification::LibraryChanged)),
            "persisting captured raw_packet must emit LibraryChanged so GUI revision stays in sync"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R8-06 & R9-04: Empty chat-focus allowlist MUST block `com.google.Chrome`,
    // `org.remotehub.desktop`, AND unknown (`None`) foreground while focusing positive control WeChat!
    {
        let dir = std::env::temp_dir().join(format!("rh-r8-empty-cf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = sample_library();
        lib.remotes[0].voice.mic_source = MicSource::Computer;
        lib.remotes[0].voice.auto_focus = true;
        lib.save_to_dir(&dir, Some("darwin")).unwrap();
        let mut eng = RuntimeEngine::new(dir.clone(), None);
        let p = MockPlatform::default();
        assert!(eng.chat_focus.apps.is_empty());

        for blocked in [
            Some("com.google.Chrome".to_string()),
            Some("org.remotehub.desktop".to_string()),
            None,
        ] {
            eng.update_foreground_app(blocked.clone());
            *p.live_foreground_app.lock().unwrap() = blocked.clone();
            let _ = eng.handle_source_event_from(
                Some("usb:0416:0602"),
                SourceEvent::Key {
                    trigger: "hid:7:234".into(),
                    down: true,
                    raw_packet: None,
                },
                100,
                &p,
            );
            let _ = eng.handle_source_event_from(
                Some("usb:0416:0602"),
                SourceEvent::Key {
                    trigger: "hid:7:234".into(),
                    down: false,
                    raw_packet: None,
                },
                150,
                &p,
            );
            let calls = p.take();
            assert!(
                !calls.iter().any(|c| c.starts_with("focus_chat")),
                "empty allowlist must refuse blocked/unknown app {blocked:?}, got {calls:?}"
            );
        }

        // Positive control: identified desktop chat app MUST trigger focus_chat!
        eng.update_foreground_app(Some("com.tencent.xinWeChat".into()));
        *p.live_foreground_app.lock().unwrap() = Some("com.tencent.xinWeChat".into());
        let _ = eng.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::Key {
                trigger: "hid:7:234".into(),
                down: true,
                raw_packet: None,
            },
            200,
            &p,
        );
        let _ = eng.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::Key {
                trigger: "hid:7:234".into(),
                down: false,
                raw_packet: None,
            },
            250,
            &p,
        );
        let ok_calls = p.take();
        assert!(
            ok_calls.iter().any(|c| c.starts_with("focus_chat")),
            "positive control WeChat must invoke focus_chat, got {ok_calls:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R9-02: Chat-only save MUST detect external `remotes.json` change to `voice.auto_focus`!
    {
        let dir = std::env::temp_dir().join(format!("rh-r9-chat-lib-cas-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let initial = sample_library();
        initial.save_to_dir(&dir, Some("darwin")).unwrap();
        let mut eng = RuntimeEngine::new(dir.clone(), None);
        let orig_cf_rev = eng.chat_focus_disk_fingerprint().map(str::to_string);

        // External CLI flips `voice.auto_focus` on disk in `remotes.json`
        let mut ext = initial;
        ext.remotes[0].voice.auto_focus = !ext.remotes[0].voice.auto_focus;
        ext.save_to_dir(&dir, Some("darwin")).unwrap();

        // Chat-only save (same `voice_auto_focus` as stale engine memory, toggling `enabled`) MUST fail!
        let mut chat_only = eng.chat_focus.clone();
        chat_only.enabled = !chat_only.enabled;
        assert!(
            eng.save_chat_focus_config_checked(chat_only, orig_cf_rev.as_deref(), "darwin")
                .is_err(),
            "chat-only save must check remotes.json fingerprint to prevent auto_focus divergence"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R9-03: Packet capture conflict MUST leave memory clean so replaying after disk restore persists!
    {
        let dir = std::env::temp_dir().join(format!("rh-r9-pkt-conflict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let initial = sample_library();
        initial.save_to_dir(&dir, Some("darwin")).unwrap();
        let orig_bytes = std::fs::read(dir.join("remotes.json")).unwrap();
        let mut eng = RuntimeEngine::new(dir.clone(), None);
        let p = MockPlatform::default();

        // External write causes conflict during packet capture
        let mut ext = initial;
        ext.remotes[0].name = "临时冲突".into();
        ext.save_to_dir(&dir, Some("darwin")).unwrap();

        let pkt = RawKeyPacket {
            source: "captured".into(),
            transport: "os_hid_usb".into(),
            vendor: 0x0416,
            product: 0x0602,
            interface: None,
            report_id: None,
            usage_page: Some(7),
            usage: Some(40),
            press_hex: "0000280000000000".into(),
            release_hex: String::new(),
        };
        let (_, notes1) = eng.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::Key {
                trigger: "hid:7:40".into(),
                down: true,
                raw_packet: Some(pkt.clone()),
            },
            100,
            &p,
        );
        assert!(
            !notes1.iter().any(|n| matches!(n, UiNotification::LibraryChanged)),
            "failed packet capture must NOT emit LibraryChanged"
        );
        assert!(
            eng.library.remotes[0].profiles[0].buttons[0].raw_packet.is_none(),
            "failed packet capture must NOT poison in-memory library"
        );

        // Restore original disk bytes and replay identical packet -> MUST persist now!
        std::fs::write(dir.join("remotes.json"), &orig_bytes).unwrap();
        let (_, notes2) = eng.handle_source_event_from(
            Some("usb:0416:0602"),
            SourceEvent::Key {
                trigger: "hid:7:40".into(),
                down: true,
                raw_packet: Some(pkt),
            },
            200,
            &p,
        );
        assert!(
            notes2.iter().any(|n| matches!(n, UiNotification::LibraryChanged)),
            "replaying identical packet after conflict resolves must persist and notify"
        );
        assert!(eng.library.remotes[0].profiles[0].buttons[0].raw_packet.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // R8-19: `cycle_profile_now` with active `load_error` MUST NOT switch profile or emit success toast!
    {
        let dir = std::env::temp_dir().join(format!("rh-r8-cycle-err-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = sample_library();
        let mut p2 = lib.remotes[0].profiles[0].clone();
        p2.id = "second".into();
        p2.name = "演示模式".into();
        lib.remotes[0].profiles.push(p2);
        lib.save_to_dir(&dir, Some("darwin")).unwrap();
        let mut eng = RuntimeEngine::new(dir.clone(), None);
        let p = MockPlatform::default();
        let orig = eng.library.remotes[0].active_profile_id.clone();

        // Simulate malformed IPC reload setting `load_error` while preserving previous in-memory library
        eng.load_error = Some("corrupt remotes.json".into());
        let notes = eng.cycle_profile_now(200, &p);
        assert_eq!(eng.library.remotes[0].active_profile_id, orig);
        assert!(
            notes
                .iter()
                .any(|n| matches!(n, UiNotification::Toast { is_error: true, .. })),
            "cycle_profile with active load_error must emit error toast, got {notes:?}"
        );
        assert!(
            !notes
                .iter()
                .any(|n| matches!(n, UiNotification::Toast { is_error: false, .. })),
            "cycle_profile with active load_error must NOT emit success toast"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Real `0416:0602` receivers answer the voice key themselves: the stream opens (VoiceStart)
/// before the key's HID press reaches the engine. The press must still start the take, and the
/// release must stop it; a stream no press claims is closed again.
#[test]
fn usb_receiver_stream_opened_before_voice_key_press_starts_the_take() {
    let dir = std::env::temp_dir().join(format!("remotehub-usb-order-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let platform = MockPlatform::default();
    *platform.virtual_mic_ready.lock().unwrap() = true;
    let mut engine = RuntimeEngine::new(dir.clone(), None);
    engine.set_library(sample_library(), &platform).unwrap();
    engine.handle_source_event(
        SourceEvent::StatusChanged(remotehub_core::source::SourceStatus {
            source_id: "usb:0416:0602".into(),
            transport: remotehub_core::source::TransportKind::UsbDirect,
            keys: remotehub_core::source::ChannelHealth::Ready,
            voice: remotehub_core::source::ChannelHealth::Ready,
            exclusive_keys: true,
        }),
        10,
        &platform,
    );
    let _ = platform.take();
    let key = |down| SourceEvent::Key {
        trigger: "hid:7:234".into(),
        down,
        raw_packet: None,
    };

    // Stream first, then the press: the take starts on the press without a second start command.
    let (cmd, _) = engine.handle_source_event_from(Some("usb:0416:0602"), SourceEvent::VoiceStart, 100, &platform);
    assert_eq!(cmd, None);
    assert!(platform.take().is_empty(), "no microphone before the key press");
    let (cmd, _) = engine.handle_source_event_from(Some("usb:0416:0602"), key(true), 140, &platform);
    assert_eq!(cmd, None);
    let evs = platform.take();
    assert!(evs.iter().any(|e| e.starts_with("audio_start")), "{evs:?}");
    assert!(evs.iter().any(|e| e == "keys:alt:down"), "{evs:?}");
    // Release stops the receiver; the trigger key goes up once the queued audio played out.
    let (cmd, _) = engine.handle_source_event_from(Some("usb:0416:0602"), key(false), 900, &platform);
    assert_eq!(cmd, Some(false));
    engine.handle_source_event_from(Some("usb:0416:0602"), SourceEvent::VoiceEnd, 950, &platform);
    assert!(platform.take().iter().all(|e| e != "keys:alt:up"));
    engine.tick(1_100, &platform);
    assert!(platform.take().iter().any(|e| e == "keys:alt:up"));

    // A stream nobody claims is closed by the tick after the window.
    engine.handle_source_event_from(Some("usb:0416:0602"), SourceEvent::VoiceStart, 2_000, &platform);
    assert_eq!(engine.tick(3_000, &platform).0, None);
    assert_eq!(engine.tick(3_600, &platform).0, Some(false));
    assert!(platform.take().iter().all(|e| !e.starts_with("audio_start")));

    // Computer microphone: the receiver's own stream is closed right away.
    let mut lib = sample_library();
    lib.remotes[0].voice.mic_source = MicSource::Computer;
    engine.set_library(lib, &platform).unwrap();
    let (cmd, _) = engine.handle_source_event_from(Some("usb:0416:0602"), SourceEvent::VoiceStart, 5_000, &platform);
    assert_eq!(cmd, Some(false));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Remote-mic takes hold the first REMOTE_LEAD_MS of audio until the input method records, and
/// release the trigger key only after everything queued for the virtual microphone has played.
#[test]
fn remote_mic_take_has_a_lead_in_and_plays_out_before_releasing_the_trigger() {
    let dir = std::env::temp_dir().join(format!("remotehub-lead-drain-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let platform = MockPlatform::default();
    *platform.virtual_mic_ready.lock().unwrap() = true;
    let mut lib = sample_library();
    lib.remotes[0].voice_protocol = Some(VoiceProtocolId::Fiber0d);
    let mut engine = RuntimeEngine::new(dir.clone(), None);
    engine.set_library(lib, &platform).unwrap();
    engine.handle_source_event(
        SourceEvent::StatusChanged(remotehub_core::source::SourceStatus {
            source_id: "ble:dongle".into(),
            transport: remotehub_core::source::TransportKind::BleDirect,
            keys: remotehub_core::source::ChannelHealth::Ready,
            voice: remotehub_core::source::ChannelHealth::Ready,
            exclusive_keys: true,
        }),
        0,
        &platform,
    );
    engine.handle_source_event_from(Some("ble:dongle"), SourceEvent::VoiceStart, 1_000, &platform);
    assert!(platform.take().iter().any(|e| e == "keys:alt:down"));

    // 10 frames (200 ms of audio) during the lead-in: nothing reaches the virtual mic yet.
    for i in 0..10u64 {
        engine.handle_source_event_from(
            Some("ble:dongle"),
            SourceEvent::VoicePcm16k(vec![0; 640]),
            1_010 + i * 10,
            &platform,
        );
    }
    assert!(platform.take().iter().all(|e| !e.starts_with("audio_pcm")));
    // Lead-in over: the held audio goes out in one piece.
    engine.tick(1_250, &platform);
    assert_eq!(platform.take(), vec!["audio_pcm:6400"]);

    // Release 10 ms later: ~190 ms still queued + 150 ms margin before the key goes up.
    engine.handle_source_event_from(Some("ble:dongle"), SourceEvent::VoiceEnd, 1_260, &platform);
    engine.tick(1_590, &platform);
    assert!(platform.take().iter().all(|e| e != "keys:alt:up"));
    engine.tick(1_610, &platform);
    let evs = platform.take();
    assert!(evs.iter().any(|e| e == "keys:alt:up"), "{evs:?}");
    assert!(evs.iter().any(|e| e == "audio_stop"), "{evs:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Where the platform sees who records from the virtual mic, a take's first audio waits for the
/// input method to record (not a fixed lead-in), and plays anyway with a notice after the wait.
#[test]
fn remote_mic_audio_waits_for_the_recognizer_to_record() {
    let dir = std::env::temp_dir().join(format!("remotehub-listen-wait-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let platform = MockPlatform::default();
    *platform.virtual_mic_ready.lock().unwrap() = true;
    *platform.recognizer_listening.lock().unwrap() = Some(false);
    let mut lib = sample_library();
    lib.remotes[0].voice_protocol = Some(VoiceProtocolId::Fiber0d);
    let mut engine = RuntimeEngine::new(dir.clone(), None);
    engine.set_library(lib, &platform).unwrap();
    engine.handle_source_event(
        SourceEvent::StatusChanged(remotehub_core::source::SourceStatus {
            source_id: "ble:dongle".into(),
            transport: remotehub_core::source::TransportKind::BleDirect,
            keys: remotehub_core::source::ChannelHealth::Ready,
            voice: remotehub_core::source::ChannelHealth::Ready,
            exclusive_keys: true,
        }),
        0,
        &platform,
    );
    let pcm = |engine: &mut RuntimeEngine, at: u64| {
        engine.handle_source_event_from(Some("ble:dongle"), SourceEvent::VoicePcm16k(vec![0; 640]), at, &platform).1
    };

    // The input method opens its microphone 700 ms in: everything up to then is held, then
    // goes out in one piece, and later audio follows straight away.
    engine.handle_source_event_from(Some("ble:dongle"), SourceEvent::VoiceStart, 1_000, &platform);
    platform.take();
    for i in 0..30u64 {
        pcm(&mut engine, 1_020 + i * 20);
    }
    engine.tick(1_600, &platform);
    assert!(platform.take().iter().all(|e| !e.starts_with("audio_pcm")));
    *platform.recognizer_listening.lock().unwrap() = Some(true);
    engine.tick(1_700, &platform);
    assert_eq!(platform.take(), vec!["audio_pcm:19200"]);
    pcm(&mut engine, 1_720);
    assert_eq!(platform.take(), vec!["audio_pcm:640"]);
    engine.handle_source_event_from(Some("ble:dongle"), SourceEvent::VoiceEnd, 1_740, &platform);
    engine.tick(5_000, &platform);
    platform.take();

    // Nobody ever records: after the wait the audio plays anyway and the user is told.
    *platform.recognizer_listening.lock().unwrap() = Some(false);
    engine.handle_source_event_from(Some("ble:dongle"), SourceEvent::VoiceStart, 10_000, &platform);
    platform.take();
    let mut notes = Vec::new();
    for i in 0..130u64 {
        notes.extend(pcm(&mut engine, 10_020 + i * 20));
    }
    let played: Vec<String> = platform.take().into_iter().filter(|e| e.starts_with("audio_pcm")).collect();
    assert_eq!(played.first().map(String::as_str), Some("audio_pcm:79360"), "{played:?}");
    assert!(notes.iter().any(|n| matches!(n, remotehub_runtime::UiNotification::Toast { message, is_error: false } if message.contains("CABLE Output"))));
    let _ = std::fs::remove_dir_all(&dir);
}

/// 「翻页键滚动聊天记录」: the page actions scroll the message history of a chat app set up for
/// it (front, enabled, page scrolling on); everywhere else they stay plain page keys.
#[test]
fn page_keys_scroll_chat_history_only_where_enabled() {
    use remotehub_core::model::UiElementSpec;
    use remotehub_runtime::{ChatFocusAppEntry, ChatFocusConfig};
    let dir = std::env::temp_dir().join(format!("remotehub-page-scroll-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let platform = MockPlatform::default();
    let mut engine = RuntimeEngine::new(dir.clone(), None);
    let entry = |page_scroll: bool, history: Option<UiElementSpec>| ChatFocusAppEntry {
        name: "ChatGPT".into(),
        mode: "auto".into(),
        enabled: true,
        spec: None,
        locator: None,
        history_spec: history,
        page_scroll,
    };
    let save = |engine: &mut RuntimeEngine, e: ChatFocusAppEntry| {
        let mut apps = BTreeMap::new();
        apps.insert("com.openai.codex".to_string(), e);
        engine
            .save_chat_focus_config(ChatFocusConfig { enabled: false, voice_auto_focus: true, apps }, "darwin")
            .unwrap();
    };
    let press = |engine: &mut RuntimeEngine, target: &str| {
        let mut notes = Vec::new();
        engine.execute_action("btn", &Action::Common { target: target.into() }, 1_000, &platform, &mut notes);
    };

    *platform.live_foreground_app.lock().unwrap() = Some("com.openai.codex".into());
    save(&mut engine, entry(false, None));
    press(&mut engine, "page_up");
    assert_eq!(platform.take(), vec!["common:page_up"], "off: plain page key");

    save(&mut engine, entry(true, None));
    press(&mut engine, "page_up");
    press(&mut engine, "page_down");
    assert_eq!(
        platform.take(),
        vec!["chat_scroll:com.openai.codex:up:auto", "chat_scroll:com.openai.codex:down:auto"]
    );
    // Other actions are untouched.
    press(&mut engine, "scroll_up");
    assert_eq!(platform.take(), vec!["common:scroll_up"]);

    // A learned history area is passed along.
    let learned = UiElementSpec { role: "AXScrollArea".into(), signature: "s".repeat(64), ..UiElementSpec::default() };
    save(&mut engine, entry(true, Some(learned)));
    press(&mut engine, "page_up");
    assert_eq!(platform.take(), vec!["chat_scroll:com.openai.codex:up:AXScrollArea"]);

    // Another app in front: plain page key.
    *platform.live_foreground_app.lock().unwrap() = Some("com.apple.Safari".into());
    press(&mut engine, "page_up");
    assert_eq!(platform.take(), vec!["common:page_up"]);

    let _ = std::fs::remove_dir_all(&dir);
}

fn key_event(engine: &mut RuntimeEngine, platform: &MockPlatform, trigger: &str, down: bool, at: u64) {
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: trigger.into(),
            down,
            raw_packet: None,
        },
        at,
        platform,
    );
}

#[test]
fn long_press_repeat_only_fires_operations_safe_to_repeat() {
    let dir = std::env::temp_dir().join(format!("remotehub-safe-repeat-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let platform = MockPlatform::default();
    for (target, repeats) in [("lock_screen", false), ("screenshot", false), ("volume_up", true)] {
        let mut lib = sample_library();
        let b = &mut lib.remotes[0].profiles[0].buttons[0];
        b.action = Action::Common { target: target.into() };
        b.double_action = Action::None;
        b.long_action = Action::RepeatSingle;
        let mut engine = RuntimeEngine::new(dir.clone(), None);
        engine.set_library(lib, &platform).unwrap();
        let _ = platform.take();
        key_event(&mut engine, &platform, "hid:7:40", true, 100);
        for t in (140..=1000).step_by(40) {
            engine.tick(t, &platform);
        }
        key_event(&mut engine, &platform, "hid:7:40", false, 1000);
        let fired = platform
            .take()
            .iter()
            .filter(|l| **l == format!("common:{target}"))
            .count();
        if repeats {
            assert!(fired > 3, "{target} should repeat while held, fired {fired}");
        } else {
            assert_eq!(fired, 1, "{target} must fire once, not every 80 ms");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hold_single_keeps_the_tap_key_pressed_like_a_real_keyboard() {
    let dir = std::env::temp_dir().join(format!("remotehub-hold-single-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let platform = MockPlatform::default();
    let engine_with = |keys: &[&str], double: Action| {
        let mut lib = sample_library();
        let b = &mut lib.remotes[0].profiles[0].buttons[0];
        b.action = Action::Shortcut {
            keys: keys.iter().map(|k| k.to_string()).collect(),
        };
        b.double_action = double;
        b.long_action = Action::HoldSingle;
        let mut engine = RuntimeEngine::new(dir.clone(), None);
        engine.set_library(lib, &platform).unwrap();
        let _ = platform.take();
        engine
    };

    // Short press: down at once, up on release, never a separate tap.
    let mut engine = engine_with(&["right"], Action::None);
    key_event(&mut engine, &platform, "hid:7:40", true, 100);
    engine.tick(140, &platform);
    key_event(&mut engine, &platform, "hid:7:40", false, 180);
    assert_eq!(platform.take(), vec!["keys:right:down", "keys:right:up"]);

    // Long hold: key auto-repeats after ~500 ms like a keyboard, stops on release.
    key_event(&mut engine, &platform, "hid:7:40", true, 1000);
    key_event(&mut engine, &platform, "hid:7:40", true, 1050); // remote's own repeat: ignored
    for t in (1040..=2000).step_by(40) {
        engine.tick(t, &platform);
    }
    key_event(&mut engine, &platform, "hid:7:40", false, 2000);
    for t in (2040..=2400).step_by(40) {
        engine.tick(t, &platform);
    }
    let ev = platform.take();
    assert_eq!(ev.first().map(String::as_str), Some("keys:right:down"));
    assert_eq!(ev.last().map(String::as_str), Some("keys:right:up"));
    let repeats = ev.iter().filter(|e| *e == "keys:right:down").count() - 1;
    assert!((8..=14).contains(&repeats), "expected keyboard-like repeats, got {repeats}: {ev:?}");
    assert!(!ev.iter().any(|e| e.starts_with("tap:")), "{ev:?}");

    // A combination keeps the modifier down; only the main key repeats.
    let mut engine = engine_with(&["shift", "right"], Action::None);
    key_event(&mut engine, &platform, "hid:7:40", true, 100);
    for t in (140..=800).step_by(40) {
        engine.tick(t, &platform);
    }
    key_event(&mut engine, &platform, "hid:7:40", false, 800);
    let ev = platform.take();
    assert_eq!(ev.first().map(String::as_str), Some("keys:shift+right:down"));
    assert!(ev.contains(&"keys:right:down".to_string()), "{ev:?}");
    assert_eq!(ev.last().map(String::as_str), Some("keys:shift+right:up"));

    // Held past the 60 s safety cap: released automatically and repeats stop.
    key_event(&mut engine, &platform, "hid:7:40", true, 10_000);
    engine.tick(70_100, &platform);
    let _ = platform.take();
    engine.tick(70_200, &platform);
    assert!(platform.take().is_empty());
    key_event(&mut engine, &platform, "hid:7:40", false, 70_300);

    // With a double-tap set the press must wait, so 「按住不放」 does not apply.
    let mut engine = engine_with(&["right"], Action::Common { target: "select_all".into() });
    key_event(&mut engine, &platform, "hid:7:40", true, 100);
    for t in (140..=1500).step_by(40) {
        engine.tick(t, &platform);
    }
    key_event(&mut engine, &platform, "hid:7:40", false, 1500);
    assert!(!platform.take().iter().any(|e| e == "keys:right:down"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn nine_key_with_an_incomplete_layout_does_not_open() {
    let dir = std::env::temp_dir().join(format!("remotehub-nk-incomplete-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let platform = MockPlatform::default();
    let mut lib = sample_library();
    let mut bindings = std::collections::BTreeMap::new();
    bindings.insert("2".to_string(), "b-2".to_string());
    lib.remotes[0].profiles[0].buttons[2].action = Action::NineKey {
        spec: NineKeySpec { bindings },
    };
    let mut engine = RuntimeEngine::new(dir.clone(), None);
    engine.set_library(lib, &platform).unwrap();
    key_event(&mut engine, &platform, "hid:7:204", true, 100);
    assert!(
        !matches!(engine.hud_snapshot(), HudSnapshot::NineKey { .. }),
        "an imported layout missing keys would swallow every key with no way out"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn key_right_after_an_app_switch_uses_that_apps_layer() {
    let dir = std::env::temp_dir().join(format!("remotehub-rt-live-fg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let platform = MockPlatform::default();
    let mut engine = RuntimeEngine::new(dir.clone(), None);
    engine.set_library(sample_library(), &platform).unwrap();
    let _ = platform.take();
    // The periodic poll has not seen the switch to VS Code yet.
    *platform.live_foreground_app.lock().unwrap() = Some("com.microsoft.VSCode".into());
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:40".into(),
            down: true,
            raw_packet: None,
        },
        100,
        &platform,
    );
    assert_eq!(platform.take(), vec!["mac_shortcut:编译工程"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn battery_belongs_to_the_paired_remote_and_warns_once_per_connection() {
    let dir = std::env::temp_dir().join(format!("remotehub-rt-battery-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let platform = MockPlatform::default();
    let mut engine = RuntimeEngine::new(dir.clone(), None);
    let mut lib = sample_library();
    let remote_id = lib.remotes[0].id.clone();
    lib.remotes[0].connections = vec![Connection {
        transport: ConnectionTransport::Bluetooth,
        vendor: 0x2717,
        product: 0x32B8,
        units: vec!["A2:00:00:00:00:07".into()],
        vendor_id_source: None,
    }];
    engine.set_library(lib, &platform).unwrap();
    let sid = Some("ble:a2:00:00:00:00:07");
    let battery = |notes: &[UiNotification]| {
        notes.iter().find_map(|n| match n {
            UiNotification::Battery { remote_id, percent } => Some((remote_id.clone(), *percent)),
            _ => None,
        })
    };
    let toasts = |notes: &[UiNotification]| {
        notes
            .iter()
            .filter(|n| matches!(n, UiNotification::Toast { message, .. } if message.contains("电量低")))
            .count()
    };

    // 0 means "not measured yet": nothing is shown.
    let (_, notes) = engine.handle_source_event_from(sid, SourceEvent::Battery(0), 5, &platform);
    assert!(battery(&notes).is_none() && toasts(&notes) == 0);
    let (_, notes) = engine.handle_source_event_from(sid, SourceEvent::Battery(80), 10, &platform);
    assert_eq!(battery(&notes), Some((remote_id.clone(), Some(80))));
    assert_eq!(toasts(&notes), 0);
    let (_, notes) = engine.handle_source_event_from(sid, SourceEvent::Battery(20), 20, &platform);
    assert_eq!(toasts(&notes), 1);
    let (_, notes) = engine.handle_source_event_from(sid, SourceEvent::Battery(10), 30, &platform);
    assert_eq!(toasts(&notes), 0, "one reminder per connection");
    assert_eq!(engine.battery_levels().get(&remote_id), Some(&10));

    // Unknown peers are ignored.
    let (_, notes) =
        engine.handle_source_event_from(Some("ble:11:22:33:44:55:66"), SourceEvent::Battery(5), 40, &platform);
    assert!(battery(&notes).is_none());

    // Link gone: reading cleared; the next connection reminds again.
    let (_, notes) = engine.handle_source_event_from(sid, SourceEvent::Disconnected, 50, &platform);
    assert_eq!(battery(&notes), Some((remote_id.clone(), None)));
    assert!(engine.battery_levels().is_empty());
    let (_, notes) = engine.handle_source_event_from(sid, SourceEvent::Battery(10), 60, &platform);
    assert_eq!(toasts(&notes), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn post_switch_trigger_delay_waits_before_hotkey_and_cancels_cleanly_on_early_release() {
    let dir = std::env::temp_dir().join(format!("remotehub-rt-post-switch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let platform = MockPlatform::default();
    *platform.virtual_mic_ready.lock().unwrap() = true;
    *platform.post_switch_delay_ms.lock().unwrap() = 340;
    let mut engine = RuntimeEngine::new(dir.clone(), None);
    let mut lib = sample_library();
    lib.remotes[0].voice.mic_source = MicSource::Remote;
    lib.remotes[0].voice.trigger_mode = TriggerMode::Hold;
    lib.remotes[0].voice.trigger_keys = vec!["alt".into()];
    lib.remotes[0].voice_protocol = Some(VoiceProtocolId::AtvVoice);
    engine.set_library(lib, &platform).unwrap();
    let _ = engine.handle_source_event_from(
        Some("ble:dongle"),
        SourceEvent::StatusChanged(SourceStatus {
            source_id: "ble:dongle".into(),
            transport: TransportKind::BleDirect,
            keys: ChannelHealth::Ready,
            voice: ChannelHealth::Ready,
            exclusive_keys: true,
        }),
        0,
        &platform,
    );
    let _ = platform.take();

    // 1. Normal take: audio starts immediately, hotkey waits 340 ms, early PCM is held until lead ends.
    let _ = engine.handle_source_event_from(Some("ble:dongle"), SourceEvent::VoiceStart, 1_000, &platform);
    assert_eq!(platform.take(), vec!["audio_start:0"]);

    // Early PCM at +200 ms must NOT fire hotkey or flush to virtual mic yet.
    let pcm = vec![0x10u8; 512];
    let _ = engine.handle_source_event_from(Some("ble:dongle"), SourceEvent::VoicePcm16k(pcm.clone()), 1_200, &platform);
    assert!(platform.take().is_empty());

    // At +340 ms, hotkey fires (PCM still held for lead-in).
    let _ = engine.tick(1_340, &platform);
    assert_eq!(platform.take(), vec!["keys:alt:down"]);

    // After 340 + 250 = 590 ms, held PCM flushes cleanly.
    let _ = engine.tick(1_590, &platform);
    assert_eq!(platform.take(), vec!["audio_pcm:512"]);

    // End and finish drain -> audio stops, hotkey releases, read-only stats recorded.
    let _ = engine.handle_source_event_from(Some("ble:dongle"), SourceEvent::VoiceEnd, 1_700, &platform);
    let _ = engine.tick(2_100, &platform);
    let evs = platform.take();
    assert!(evs.contains(&"audio_stop".to_string()));
    assert!(evs.contains(&"keys:alt:up".to_string()));
    assert!(engine.last_voice_take_stats().is_some_and(|s| s.samples == 256));

    // 2. Early release before 340 ms: stops audio without ever waking the IME hotkey.
    let _ = engine.handle_source_event_from(Some("ble:dongle"), SourceEvent::VoiceStart, 3_000, &platform);
    let _ = platform.take();
    let _ = engine.handle_source_event_from(Some("ble:dongle"), SourceEvent::VoiceEnd, 3_150, &platform);
    let evs = platform.take();
    assert_eq!(evs, vec!["audio_stop"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mouse_move_mode_tap_acceleration_drag_passthrough_and_safe_exit() {
    use remotehub_core::gestures::LONG_PRESS_MS;
    use remotehub_core::model::{Button, MouseMoveSpec, Profile};
    use std::collections::BTreeMap;

    let dir = std::env::temp_dir().join(format!("remotehub-mousemove-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let platform = MockPlatform::default();

    let mut bindings = BTreeMap::new();
    bindings.insert("up".into(), "b-up".into());
    bindings.insert("down".into(), "b-down".into());
    bindings.insert("left".into(), "b-left".into());
    bindings.insert("right".into(), "b-right".into());
    bindings.insert("ok".into(), "b-ok".into());
    bindings.insert("back".into(), "b-back".into());

    let mk = |id: &str, name: &str, trigger: &str, role: &str| Button {
        id: id.into(),
        name: name.into(),
        trigger: trigger.into(),
        extra_triggers: Vec::new(),
        role: role.into(),
        rect: [0.0, 0.0, 0.1, 0.1],
        action: Action::None,
        double_action: Action::None,
        long_action: Action::None,
        raw_packet: None,
    };

    let mut opener = mk("b-home", "首页", "hid:12:547", "");
    opener.long_action = Action::MouseMove {
        spec: MouseMoveSpec { bindings },
    };
    let mut vol = mk("b-vol", "音量+", "hid:12:233", "");
    vol.action = Action::Common {
        target: "volume_up".into(),
    };

    let mut lib = sample_library();
    lib.remotes[0].profiles[0] = Profile {
        id: "p1".into(),
        name: "默认".into(),
        vendor: 0x18D1,
        product: 0x9450,
        image: String::new(),
        version: 1,
        buttons: vec![
            opener,
            mk("b-up", "上", "hid:7:82", "up"),
            mk("b-down", "下", "hid:7:81", "down"),
            mk("b-left", "左", "hid:7:80", "left"),
            mk("b-right", "右", "hid:7:79", "right"),
            mk("b-ok", "确定", "hid:7:40", "ok"),
            mk("b-back", "返回", "hid:12:548", "back"),
            vol,
        ],
        app_layers: Vec::new(),
    };

    let mut engine = RuntimeEngine::new(dir.clone(), None);
    engine.set_library(lib, &platform).unwrap();
    let _ = platform.take();

    let key = |eng: &mut RuntimeEngine, trig: &str, down: bool, ms: u64| {
        eng.handle_source_event(
            SourceEvent::Key {
                trigger: trig.into(),
                down,
                raw_packet: None,
            },
            ms,
            &platform,
        )
    };

    // 1. Long-press opener enters Mouse Move Mode; releasing opener keeps it active.
    key(&mut engine, "hid:12:547", true, 100);
    engine.tick(100 + LONG_PRESS_MS, &platform);
    assert!(matches!(
        engine.hud_snapshot(),
        HudSnapshot::MouseMove {
            left_held: false,
            ..
        }
    ));
    key(&mut engine, "hid:12:547", false, 100 + LONG_PRESS_MS + 40);
    assert!(matches!(engine.hud_snapshot(), HudSnapshot::MouseMove { .. }));
    assert!(!engine.needs_fast_tick());

    // 2. Quick tap left -> immediate 8 px step, no continuous move before 120 ms delay.
    key(&mut engine, "hid:7:80", true, 1000);
    assert_eq!(platform.take(), vec!["move:-8,0"]);
    assert!(engine.needs_fast_tick());
    engine.tick(1080, &platform);
    assert!(platform.take().is_empty());
    key(&mut engine, "hid:7:80", false, 1090);
    assert!(!engine.needs_fast_tick());

    // 3. Hold right -> accelerates smoothly over time (late 20 ms step > early 20 ms step).
    key(&mut engine, "hid:7:79", true, 2000);
    assert_eq!(platform.take(), vec!["move:8,0"]);
    engine.tick(2110, &platform); // inside 120 ms grace window
    assert!(platform.take().is_empty());
    engine.tick(2140, &platform); // early ramp (~30 ms after grace -> min speed)
    let early_step: i32 = platform
        .take()
        .iter()
        .filter_map(|s| s.strip_prefix("move:"))
        .map(|xy| xy.split(',').next().unwrap().parse::<i32>().unwrap())
        .sum();
    assert!(early_step > 0, "expected initial continuous movement, got {early_step}");

    // Advance to peak acceleration (> 1220 ms held)
    for t in (2160..=3300).step_by(20) {
        engine.tick(t, &platform);
    }
    let _ = platform.take();
    engine.tick(3330, &platform); // 30 ms at peak speed
    let peak_step: i32 = platform
        .take()
        .iter()
        .filter_map(|s| s.strip_prefix("move:"))
        .map(|xy| xy.split(',').next().unwrap().parse::<i32>().unwrap())
        .sum();
    assert!(
        peak_step > early_step * 3,
        "expected strong acceleration: early={early_step}, peak={peak_step}"
    );

    // 4. Diagonal movement while right is already held + press down
    key(&mut engine, "hid:7:81", true, 3350);
    let _ = platform.take();
    engine.tick(3380, &platform);
    let diag = platform.take();
    assert!(
        diag.iter().any(|s| {
            if let Some(xy) = s.strip_prefix("move:") {
                let mut it = xy.split(',');
                let dx: i32 = it.next().unwrap().parse().unwrap();
                let dy: i32 = it.next().unwrap().parse().unwrap();
                dx > 0 && dy > 0
            } else {
                false
            }
        }),
        "expected diagonal dx>0 && dy>0, got {diag:?}"
    );
    key(&mut engine, "hid:7:79", false, 3400);
    key(&mut engine, "hid:7:81", false, 3400);

    // 5. OK tap = left click and stays in Mouse Move Mode!
    let _ = platform.take();
    key(&mut engine, "hid:7:40", true, 4000);
    key(&mut engine, "hid:7:40", false, 4050);
    assert_eq!(platform.take(), vec!["mouse:Left:down", "mouse:Left:up"]);
    assert!(matches!(engine.hud_snapshot(), HudSnapshot::MouseMove { .. }));

    // 6. Non-conflicting button passes through normally while in Mouse Move Mode!
    key(&mut engine, "hid:12:233", true, 4200);
    key(&mut engine, "hid:12:233", false, 4240);
    assert_eq!(platform.take(), vec!["common:volume_up"]);
    assert!(matches!(engine.hud_snapshot(), HudSnapshot::MouseMove { .. }));

    // 7. Hold OK (drag) + press Back -> exits AND guarantees Left mouse release!
    key(&mut engine, "hid:7:40", true, 5000);
    assert!(matches!(
        engine.hud_snapshot(),
        HudSnapshot::MouseMove {
            left_held: true,
            ..
        }
    ));
    let _ = platform.take();
    key(&mut engine, "hid:12:548", true, 5100);
    assert_eq!(platform.take(), vec!["mouse:Left:up"]);
    assert_eq!(engine.hud_snapshot(), HudSnapshot::Hidden);

    // 8. Re-enter and exit by pressing dedicated opener again!
    key(&mut engine, "hid:12:547", true, 6000);
    engine.tick(6000 + LONG_PRESS_MS, &platform);
    key(&mut engine, "hid:12:547", false, 6000 + LONG_PRESS_MS + 30);
    assert!(matches!(engine.hud_snapshot(), HudSnapshot::MouseMove { .. }));
    key(&mut engine, "hid:12:547", true, 7000);
    assert_eq!(engine.hud_snapshot(), HudSnapshot::Hidden);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn app_switcher_probes_os_state_releases_on_uipi_block_and_external_close() {
    let dir = std::env::temp_dir().join(format!("remotehub-appswitch-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let platform = MockPlatform::default();
    let mut lib = sample_library();
    lib.remotes[0].profiles[0].buttons[0].action = Action::Common {
        target: "app_switcher".into(),
    };
    let mut engine = RuntimeEngine::new(dir.clone(), None);
    engine.set_library(lib, &platform).unwrap();
    let _ = platform.take();

    // 1. OS switcher probe says false (e.g. Windows UIPI blocked Alt+Tab): must retry Tab once,
    //    release modifier cleanly, NOT keep AppSwitcher HUD open, and show an error toast!
    *platform.app_switcher_open.lock().unwrap() = Some(false);
    let (_, notes) = engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:40".into(),
            down: true,
            raw_packet: None,
        },
        100,
        &platform,
    );
    assert!(notes
        .iter()
        .any(|n| matches!(n, UiNotification::Toast { is_error: true, .. })));
    assert!(!matches!(engine.hud_snapshot(), HudSnapshot::AppSwitcher));
    let evs = platform.take();
    assert_eq!(
        evs,
        vec!["keys:cmd:down", "tap:tab", "tap:tab", "keys:cmd:up"]
    );

    // 2. OS switcher opens (`Some(true)`), then closes externally (`Some(false)` on tick):
    //    must release modifier and close AppSwitcher HUD automatically!
    *platform.app_switcher_open.lock().unwrap() = Some(true);
    engine.handle_source_event(
        SourceEvent::Key {
            trigger: "hid:7:40".into(),
            down: true,
            raw_packet: None,
        },
        500,
        &platform,
    );
    assert_eq!(engine.hud_snapshot(), HudSnapshot::AppSwitcher);
    assert_eq!(platform.take(), vec!["keys:cmd:down", "tap:tab"]);

    *platform.app_switcher_open.lock().unwrap() = Some(false);
    engine.tick(600, &platform);
    assert_eq!(engine.hud_snapshot(), HudSnapshot::Hidden);
    assert_eq!(platform.take(), vec!["keys:cmd:up"]);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn google_system_hid_keys_are_suppressed_before_learning_and_restored_after() {
    use remotehub_runtime::LearnTarget;

    let dir = std::env::temp_dir().join(format!("google-learn-suppress-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let platform = MockPlatform::default();
    let mut engine = RuntimeEngine::new(dir.clone(), None);
    engine.set_learn_mode_for(
        true,
        Some(LearnTarget {
            vendor: Some(0x18D1),
            product: Some(0x9450),
            transport: Some("ble".into()),
            ..Default::default()
        }),
        &platform,
    );

    let calls = platform.suppressed.lock().unwrap();
    let &(vendor, product, ref triggers) = calls.last().unwrap();
    assert_eq!((vendor, product), (0x18D1, 0x9450));
    assert!(triggers.len() >= 17);
    for required in ["hid:12:65", "hid:12:137", "hid:12:207", "hid:12:226", "hid:12:233"] {
        assert!(triggers.iter().any(|trigger| trigger == required));
    }
    drop(calls);

    engine.set_learn_mode_for(false, None, &platform);
    let calls = platform.suppressed.lock().unwrap();
    assert!(calls.last().unwrap().2.is_empty());
    drop(calls);

    // Any targeted non-0416 remote (e.g. 620A:0407 or 1915:1025) also gets learn-time suppression
    // of system HID keys (volume, mute, media, dictation) so pressing keys to enroll never fires OS actions.
    engine.set_learn_mode_for(
        true,
        Some(LearnTarget {
            vendor: Some(0x620A),
            product: Some(0x0407),
            transport: Some("ble".into()),
            ..Default::default()
        }),
        &platform,
    );
    {
        let calls = platform.suppressed.lock().unwrap();
        let last = calls.last().unwrap();
        assert_eq!((last.0, last.1), (0x620A, 0x0407));
        assert!(last.2.iter().any(|t| t == "hid:12:207"));
    }
    engine.set_learn_mode_for(false, None, &platform);

    // Regression 1: while an existing remote (620A:0407) is active, learning another non-Google
    // remote + triggering sync_suppression must NEVER wipe out 620A:0407's suppression.
    let make_remote = |id: &str, name: &str, v: u16, p: u16, trig: &str| Remote {
        id: id.into(),
        name: name.into(),
        connections: vec![Connection {
            transport: ConnectionTransport::Bluetooth,
            vendor: v,
            product: p,
            vendor_id_source: None,
            units: Vec::new(),
        }],
        voice_protocol: None,
        voice: VoiceConfig::default(),
        active_profile_id: format!("p_{id}"),
        profiles: vec![Profile {
            id: format!("p_{id}"),
            name: "默认".into(),
            vendor: v,
            product: p,
            image: String::new(),
            version: 1,
            buttons: vec![Button {
                id: format!("b_{id}"),
                name: "键".into(),
                trigger: trig.into(),
                extra_triggers: vec![],
                action: Action::Shortcut {
                    keys: vec!["enter".into()],
                },
                double_action: Action::None,
                long_action: Action::None,
                rect: [0.5, 0.5, 0.1, 0.1],
                role: String::new(),
                raw_packet: None,
            }],
            app_layers: vec![],
        }],
    };
    let mut lib = RemoteLibrary {
        version: 2,
        active: "m5".into(),
        settings: Default::default(),
        remotes: vec![
            make_remote("m5", "M5", 0x620A, 0x0407, "hid:7:82"),
            make_remote("goog", "Google", 0x18D1, 0x9450, "hid:12:65"),
        ],
    };
    engine.set_library(lib.clone(), &platform).unwrap();
    engine.set_learn_mode_for(
        true,
        Some(LearnTarget {
            vendor: Some(0x1234),
            product: Some(0x5678),
            transport: Some("ble".into()),
            ..Default::default()
        }),
        &platform,
    );
    engine.sync_suppression(&platform);
    {
        let calls = platform.suppressed.lock().unwrap();
        let m5_call = calls
            .iter()
            .rev()
            .find(|(v, p, _)| (*v, *p) == (0x620A, 0x0407))
            .expect("existing active remote 620A:0407 suppression must remain intact");
        assert_eq!(m5_call.2, vec!["hid:7:82"]);
        let learn_call = calls
            .iter()
            .rev()
            .find(|(v, p, _)| (*v, *p) == (0x1234, 0x5678))
            .expect("newly targeted learning remote 1234:5678 must also be suppressed during learn");
        assert!(learn_call.2.iter().any(|t| t == "hid:12:207"));
    }
    engine.set_learn_mode_for(false, None, &platform);

    // Regression 2: when active remote is 18D1:9450 with only 1 learned button, entering untargeted
    // learn mode (learn_target = None) still pre-suppresses all 17 system keys (including lock
    // hid:12:414) and restores the 1 learned button on exit.
    lib.active = "goog".into();
    engine.set_library(lib, &platform).unwrap();
    engine.set_learn_mode_for(true, None, &platform);
    {
        let calls = platform.suppressed.lock().unwrap();
        let last = calls.last().unwrap();
        assert_eq!((last.0, last.1), (0x18D1, 0x9450));
        assert!(last.2.len() >= 17);
        assert!(last.2.iter().any(|t| t == "hid:12:414"));
    }
    engine.set_learn_mode_for(false, None, &platform);
    {
        let calls = platform.suppressed.lock().unwrap();
        let last = calls.last().unwrap();
        assert_eq!((last.0, last.1), (0x18D1, 0x9450));
        assert_eq!(last.2, vec!["hid:12:65"]);
    }

    let _ = std::fs::remove_dir_all(&dir);
}

/// A `0416:0602` receiver engine with its USB source Ready and the remote microphone selected.
fn receiver_engine(tag: &str, record_mode: RecordMode) -> (RuntimeEngine, MockPlatform, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("remotehub-rvk-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let platform = MockPlatform::default();
    *platform.virtual_mic_ready.lock().unwrap() = true;
    let mut engine = RuntimeEngine::new(dir.clone(), None);
    let mut lib = sample_library();
    lib.remotes[0].voice.record_mode = record_mode;
    engine.set_library(lib, &platform).unwrap();
    engine.handle_source_event(
        SourceEvent::StatusChanged(SourceStatus {
            source_id: "usb:0416:0602".into(),
            transport: TransportKind::UsbDirect,
            keys: ChannelHealth::Ready,
            voice: ChannelHealth::Ready,
            exclusive_keys: true,
        }),
        10,
        &platform,
    );
    let _ = platform.take();
    (engine, platform, dir)
}

const RECEIVER: Option<&str> = Some("usb:0416:0602");

fn receiver_key(down: bool) -> SourceEvent {
    SourceEvent::ReceiverVoiceKey { down }
}

fn hid_voice_key(down: bool) -> SourceEvent {
    SourceEvent::Key {
        trigger: "hid:7:234".into(),
        down,
        raw_packet: None,
    }
}

/// Batch `XFDAG01_B` reports the voice key twice: its own `01 82 03` press/release and the HID
/// code. Whichever arrives first is the press (or release); the other changes nothing.
#[test]
fn receiver_and_hid_voice_key_reports_merge_into_one_press() {
    let (mut engine, platform, dir) = receiver_engine("merge", RecordMode::Hold);
    // The receiver's report comes first and asks for the stream.
    let (cmd, _) = engine.handle_source_event_from(RECEIVER, receiver_key(true), 100, &platform);
    assert_eq!(cmd, Some(true));
    engine.handle_source_event_from(RECEIVER, SourceEvent::VoiceStart, 130, &platform);
    assert!(platform.take().iter().any(|e| e.starts_with("audio_start")));
    // The HID code of the same press neither restarts nor ends the take.
    let (cmd, _) = engine.handle_source_event_from(RECEIVER, hid_voice_key(true), 140, &platform);
    assert_eq!(cmd, None);
    assert!(platform.take().iter().all(|e| !e.starts_with("audio_st")));
    // Release: the receiver's report stops the take, the later HID release is a no-op.
    let (cmd, notes) = engine.handle_source_event_from(RECEIVER, receiver_key(false), 3_100, &platform);
    assert_eq!(cmd, Some(false));
    assert!(!notes.iter().any(|n| matches!(n, UiNotification::Toast { .. })), "{notes:?}");
    let (cmd, _) = engine.handle_source_event_from(RECEIVER, hid_voice_key(false), 3_190, &platform);
    assert_eq!(cmd, None);
    engine.handle_source_event_from(RECEIVER, SourceEvent::VoiceEnd, 3_250, &platform);
    let _ = platform.take();

    // The HID code may also come first; the receiver's report then changes nothing.
    let (cmd, _) = engine.handle_source_event_from(RECEIVER, hid_voice_key(true), 5_000, &platform);
    assert_eq!(cmd, Some(true));
    let (cmd, _) = engine.handle_source_event_from(RECEIVER, receiver_key(true), 5_010, &platform);
    assert_eq!(cmd, None);
    engine.handle_source_event_from(RECEIVER, SourceEvent::VoiceStart, 5_040, &platform);
    assert!(platform.take().iter().any(|e| e.starts_with("audio_start")));
    let (cmd, _) = engine.handle_source_event_from(RECEIVER, hid_voice_key(false), 6_000, &platform);
    assert_eq!(cmd, Some(false));
    let (cmd, _) = engine.handle_source_event_from(RECEIVER, receiver_key(false), 6_020, &platform);
    assert_eq!(cmd, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Batch `XFDA400_B` (Issue #28) sends no HID code for the voice key and its audio only after the
/// key is let go: with 「按一下」 its own report starts the take and the next press ends it.
#[test]
fn receiver_voice_key_report_alone_drives_toggle_mode() {
    let (mut engine, platform, dir) = receiver_engine("toggle", RecordMode::Toggle);
    let (cmd, _) = engine.handle_source_event_from(RECEIVER, receiver_key(true), 100, &platform);
    assert_eq!(cmd, Some(true));
    let (cmd, _) = engine.handle_source_event_from(RECEIVER, receiver_key(false), 250, &platform);
    assert_eq!(cmd, None);
    // Audio starts after the release; the take still belongs to that press.
    engine.handle_source_event_from(RECEIVER, SourceEvent::VoiceStart, 252, &platform);
    assert!(platform.take().iter().any(|e| e.starts_with("audio_start")));
    // Repeated release reports and a press bouncing right after the release change nothing.
    for (t, down) in [(450, false), (500, true), (650, false)] {
        let (cmd, _) = engine.handle_source_event_from(RECEIVER, receiver_key(down), t, &platform);
        assert_eq!(cmd, None, "report at {t} ms");
    }
    assert_eq!(engine.tick(2_000, &platform).0, None, "the claimed stream stays open");
    // A real second press ends the take.
    let (cmd, _) = engine.handle_source_event_from(RECEIVER, receiver_key(true), 4_000, &platform);
    assert_eq!(cmd, Some(false));
    let (cmd, _) = engine.handle_source_event_from(RECEIVER, receiver_key(false), 4_150, &platform);
    assert_eq!(cmd, None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn receiver_voice_key_hold_allows_rapid_repress_while_toggle_keeps_600ms_bounce_guard() {
    // 1. Hold mode: 40 ms microswitch bounce is ignored; 150 ms re-press starts a new take.
    let (mut hold_eng, hold_plat, hold_dir) = receiver_engine("hold-repress", RecordMode::Hold);
    let (cmd, _) = hold_eng.handle_source_event_from(RECEIVER, receiver_key(true), 1_000, &hold_plat);
    assert_eq!(cmd, Some(true));
    hold_eng.handle_source_event_from(RECEIVER, SourceEvent::VoiceStart, 1_030, &hold_plat);
    let (cmd, _) = hold_eng.handle_source_event_from(RECEIVER, receiver_key(false), 1_500, &hold_plat);
    assert_eq!(cmd, Some(false));
    hold_eng.handle_source_event_from(RECEIVER, SourceEvent::VoiceEnd, 1_510, &hold_plat);

    let (cmd, _) = hold_eng.handle_source_event_from(RECEIVER, receiver_key(true), 1_540, &hold_plat);
    assert_eq!(cmd, None);

    let (cmd, _) = hold_eng.handle_source_event_from(RECEIVER, receiver_key(true), 1_650, &hold_plat);
    assert_eq!(cmd, Some(true));
    let _ = std::fs::remove_dir_all(&hold_dir);

    // 2. Toggle mode: 300 ms bounce after release is still suppressed by the 600 ms guard.
    let (mut tog_eng, tog_plat, tog_dir) = receiver_engine("toggle-bounce", RecordMode::Toggle);
    let (cmd, _) = tog_eng.handle_source_event_from(RECEIVER, receiver_key(true), 1_000, &tog_plat);
    assert_eq!(cmd, Some(true));
    let (cmd, _) = tog_eng.handle_source_event_from(RECEIVER, receiver_key(false), 1_150, &tog_plat);
    assert_eq!(cmd, None);
    tog_eng.handle_source_event_from(RECEIVER, SourceEvent::VoiceStart, 1_170, &tog_plat);
    let (cmd, _) = tog_eng.handle_source_event_from(RECEIVER, receiver_key(true), 1_450, &tog_plat);
    assert_eq!(cmd, None);
    let _ = std::fs::remove_dir_all(&tog_dir);
}

/// With 「按住说话」 that batch gives no audio while the key is held: say once what to change.
#[test]
fn hold_press_without_receiver_audio_hints_toggle_mode_once() {
    let (mut engine, platform, dir) = receiver_engine("hold-hint", RecordMode::Hold);
    let hints = |notes: &[UiNotification]| {
        notes
            .iter()
            .filter(|n| matches!(n, UiNotification::Toast { message, .. } if message.contains("按一下开始")))
            .count()
    };
    let (cmd, _) = engine.handle_source_event_from(RECEIVER, receiver_key(true), 100, &platform);
    assert_eq!(cmd, Some(true));
    let (cmd, notes) = engine.handle_source_event_from(RECEIVER, receiver_key(false), 3_100, &platform);
    assert_eq!(cmd, Some(false));
    assert_eq!(hints(&notes), 1, "{notes:?}");
    // It is said once, not on every press.
    engine.handle_source_event_from(RECEIVER, receiver_key(true), 5_000, &platform);
    let (_, notes) = engine.handle_source_event_from(RECEIVER, receiver_key(false), 8_000, &platform);
    assert_eq!(hints(&notes), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 「录一段给开发者」 lists each hardware event with its raw bytes and what the engine did with it;
/// audio is only counted, and nothing is kept once the recording is finished.
#[test]
fn signal_recording_lists_events_and_outcomes() {
    let (mut engine, platform, dir) = receiver_engine("recording", RecordMode::Hold);
    assert!(engine.finish_signal_recording(0).is_none());
    engine.start_signal_recording(1_000);
    engine.handle_source_event_from(RECEIVER, receiver_key(true), 1_100, &platform);
    engine.handle_source_event_from(RECEIVER, SourceEvent::VoiceStart, 1_130, &platform);
    for t in [1_150, 1_170, 1_190] {
        engine.handle_source_event_from(RECEIVER, SourceEvent::VoicePcm16k(vec![0; 640]), t, &platform);
    }
    engine.handle_source_event_from(
        RECEIVER,
        SourceEvent::Key {
            trigger: "hid:7:234".into(),
            down: true,
            raw_packet: Some(RawKeyPacket {
                source: "captured".into(),
                transport: "usb_direct".into(),
                vendor: 0x0416,
                product: 0x0602,
                interface: Some(4),
                report_id: None,
                usage_page: Some(7),
                usage: Some(234),
                press_hex: "0000ea0000000000".into(),
                release_hex: String::new(),
            }),
        },
        1_200,
        &platform,
    );
    assert_eq!(engine.signal_recording_progress(1_250).map(|(ms, _)| ms), Some(250));
    let lines = engine.finish_signal_recording(1_300).expect("recording");
    let text = lines.join("\n");
    assert!(text.contains("receiver voice key down"), "{text}");
    assert!(text.contains("-> open voice stream"), "{text}");
    assert!(text.contains("audio frames=3 bytes=1920"), "{text}");
    assert!(text.contains("key hid:7:234 down via=usb_direct 0416:0602 if=4 hex=0000ea0000000000"), "{text}");
    assert!(lines.last().unwrap().ends_with("stop"));
    assert!(engine.signal_recording_progress(1_400).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn opening_overlay_during_active_voice_does_not_swallow_voice_key_release() {
    let dir = std::env::temp_dir().join(format!("remotehub-voice-overlay-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let platform = MockPlatform::default();
    *platform.virtual_mic_ready.lock().unwrap() = true;
    let mut engine = RuntimeEngine::new(dir.clone(), None);
    let mut lib = sample_library();
    let buttons = &mut lib.remotes[0].profiles[0].buttons;
    buttons.iter_mut().find(|b| b.role == "voice").unwrap().trigger = "hid:7:62".into();
    buttons.push(Button {
        id: "b-cheat".into(),
        name: "速查页".into(),
        trigger: "hid:12:66".into(),
        extra_triggers: Vec::new(),
        role: String::new(),
        rect: [0.1, 0.1, 0.1, 0.1],
        action: Action::CheatSheet,
        double_action: Action::None,
        long_action: Action::None,
        raw_packet: None,
    });
    engine.set_library(lib, &platform).unwrap();
    engine.handle_source_event_from(
        Some("usb:0416:0602"),
        SourceEvent::StatusChanged(SourceStatus {
            source_id: "usb:0416:0602".into(),
            transport: TransportKind::UsbDirect,
            keys: ChannelHealth::Ready,
            voice: ChannelHealth::Ready,
            exclusive_keys: true,
        }),
        1,
        &platform,
    );

    // 1. Hold voice key down -> voice starts.
    let (cmd, _) = engine.handle_source_event_from(
        Some("usb:0416:0602"),
        SourceEvent::Key {
            trigger: "hid:7:62".into(),
            down: true,
            raw_packet: None,
        },
        100,
        &platform,
    );
    assert_eq!(cmd, Some(true));
    engine.handle_source_event_from(Some("usb:0416:0602"), SourceEvent::VoiceStart, 120, &platform);
    assert!(engine.voice_busy());

    // 2. While speaking, open CheatSheet overlay via another remote key.
    let (_, notes) = engine.handle_source_event_from(
        Some("usb:0416:0602"),
        SourceEvent::Key {
            trigger: "hid:12:66".into(),
            down: true,
            raw_packet: None,
        },
        200,
        &platform,
    );
    let _ = engine.handle_source_event_from(
        Some("usb:0416:0602"),
        SourceEvent::Key {
            trigger: "hid:12:66".into(),
            down: false,
            raw_packet: None,
        },
        240,
        &platform,
    );
    assert!(
        notes.iter().any(|n| matches!(n, UiNotification::HudChanged(HudSnapshot::CheatSheet { .. }))),
        "overlay should open while holding voice key: {notes:?}"
    );

    // 3. Releasing the voice key MUST still reach voice stop rather than being swallowed by overlay!
    let (stop_cmd, _) = engine.handle_source_event_from(
        Some("usb:0416:0602"),
        SourceEvent::Key {
            trigger: "hid:7:62".into(),
            down: false,
            raw_packet: None,
        },
        500,
        &platform,
    );
    assert_eq!(stop_cmd, Some(false), "voice key release must not be swallowed by active overlay");
    let _ = std::fs::remove_dir_all(&dir);
}
