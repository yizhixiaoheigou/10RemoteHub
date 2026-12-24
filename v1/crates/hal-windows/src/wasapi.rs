//! Virtual-microphone output over WASAPI, the recognizer check, and the loopback self-test.
//!
//! Remote-mic audio used to go through `waveOut` one 16 ms buffer at a time from the Bluetooth
//! thread, and on the test PC only the first ~0.5 s of each take reached CABLE Input. Now the
//! caller only queues samples; a writer thread owns a shared-mode WASAPI stream on the chosen
//! render endpoint (16 kHz mono, converted by Windows) and keeps it fed every 10 ms.
//!
//! The same thread watches the virtual mic's capture side (CABLE Output): a take's first audio
//! is held until another process records from it, so an input method that opens its microphone
//! a moment after the shortcut still hears the first syllables.
//!
//! Some input methods mute every other app's audio session while they record (WeType logs
//! `Intervene ok: pid=…, was_muted=…`), which on the test PC cut CABLE Output to digital silence
//! about 0.4 s after the input method started listening. The writer's own session feeds the
//! virtual mic and nothing else, so during a take it is unmuted (and its volume put back) whenever
//! that happens. Other apps playing into the virtual mic's input (a remote-desktop tool forwarding
//! a microphone, say) are held muted for the take and released after it; what was muted is kept
//! in [`crate::vmic_state`] so a crash mid-take is undone on the next start.

/// Sample rate of the remote-mic PCM the writer is fed.
pub const PCM_RATE: u32 = 16_000;

/// After a take, keep releasing the apps it held muted for this long: an input method that
/// muted them too restores them to "muted" when it stops (it saw them muted by us).
pub const RELEASE_WATCH_MS: u64 = 3_000;

/// What the writer did during one take to keep the virtual mic clean and audible.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TakeReport {
    /// Times another program muted this take's own session and it was unmuted.
    pub self_unmuted: u32,
    /// Times this take's session volume was found lowered and put back to full.
    pub volume_restored: u32,
    /// Programs whose audio on the virtual mic's input was held muted for the take.
    pub held: Vec<String>,
}

impl TakeReport {
    /// One line for `voice.log`.
    pub fn summary(&self) -> String {
        let held = if self.held.is_empty() { "-".to_string() } else { self.held.join(",") };
        format!("self_unmuted={} volume_restored={} held_others={held}", self.self_unmuted, self.volume_restored)
    }
}

/// The program name in an audio session identifier
/// (`{endpoint}|\Device\…\app.exe%b{guid}`, or `…|#%b{guid}` for system sounds).
pub fn exe_of_session_id(id: &str) -> String {
    let path = id.split('|').nth(1).unwrap_or(id);
    let path = path.split("%b").next().unwrap_or(path);
    path.rsplit('\\').next().unwrap_or(path).to_string()
}

/// What the loopback self-test measured.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct LoopbackReport {
    /// The test tone came back on the capture side.
    pub detected: bool,
    /// From the start of the tone to its first block on the capture side.
    pub latency_ms: Option<u32>,
    /// Tone power over the quiet lead-in, in dB.
    pub tone_over_baseline_db: f32,
}

/// A 16 kHz mono PCM16 WAV file.
pub fn wav_bytes(samples: &[i16]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&PCM_RATE.to_le_bytes());
    out.extend_from_slice(&(PCM_RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Takes kept by 「录下遥控器的声音」 (two files each).
pub const KEPT_TAKES: usize = 5;

/// Save one take — what the app sent to the virtual mic, and what its recording side delivered —
/// into `dir`, keeping the newest [`KEPT_TAKES`] takes.
pub fn save_take(dir: &std::path::Path, sent: &[i16], heard: Option<&[i16]>) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    std::fs::write(dir.join(format!("{stamp}-1-送进虚拟麦克风.wav")), wav_bytes(sent))?;
    if let Some(h) = heard {
        std::fs::write(dir.join(format!("{stamp}-2-CABLE Output 收到.wav")), wav_bytes(h))?;
    }
    let stamp_of = |p: &std::path::Path| -> Option<u64> {
        p.file_name()?.to_str()?.split('-').next()?.parse().ok()
    };
    let files: Vec<_> = std::fs::read_dir(dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "wav"))
        .collect();
    let stamps: std::collections::BTreeSet<u64> = files.iter().filter_map(|p| stamp_of(p)).collect();
    let keep: std::collections::BTreeSet<u64> = stamps.iter().rev().take(KEPT_TAKES).copied().collect();
    for f in files {
        if stamp_of(&f).is_some_and(|s| !keep.contains(&s)) {
            let _ = std::fs::remove_file(f);
        }
    }
    Ok(())
}

/// Test tone of the loopback self-test.
pub const LOOPBACK_TONE_HZ: f32 = 1_000.0;
pub const LOOPBACK_LEAD_MS: u32 = 300;
pub const LOOPBACK_TONE_MS: u32 = 400;
pub const LOOPBACK_TAIL_MS: u32 = 600;
const BLOCK_MS: u32 = 20;

/// Power of `freq` in one block (Goertzel), normalised by the block length.
fn tone_power(block: &[i16], rate: u32, freq: f32) -> f32 {
    let w = 2.0 * std::f32::consts::PI * freq / rate as f32;
    let coeff = 2.0 * w.cos();
    let (mut s1, mut s2) = (0.0f32, 0.0f32);
    for &x in block {
        let s0 = f32::from(x) / 32768.0 + coeff * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    (s1 * s1 + s2 * s2 - coeff * s1 * s2) / (block.len().max(1) as f32).powi(2)
}

/// The test tone, as played: lead-in silence, the tone at -10 dBFS, then silence.
pub fn loopback_signal(rate: u32) -> Vec<i16> {
    let ms = |m: u32| (rate * m / 1000) as usize;
    let mut out = vec![0i16; ms(LOOPBACK_LEAD_MS)];
    let amp = 0.316 * 32767.0;
    out.extend((0..ms(LOOPBACK_TONE_MS)).map(|n| {
        let t = n as f32 / rate as f32;
        (amp * (2.0 * std::f32::consts::PI * LOOPBACK_TONE_HZ * t).sin()) as i16
    }));
    out.extend(std::iter::repeat_n(0i16, ms(LOOPBACK_TAIL_MS)));
    out
}

/// Look for the test tone in what the capture side recorded (started together with playback).
/// The tone counts once a block carries it 20 dB over the quietest block and above -50 dBFS.
pub fn analyze_loopback(captured: &[i16], rate: u32) -> LoopbackReport {
    let block = (rate * BLOCK_MS / 1000) as usize;
    let powers: Vec<f32> = captured.chunks_exact(block).map(|b| tone_power(b, rate, LOOPBACK_TONE_HZ)).collect();
    let floor = powers.iter().copied().fold(f32::INFINITY, f32::min).max(1e-12);
    let peak = powers.iter().copied().fold(0.0f32, f32::max);
    let absolute_min = 10f32.powf(-50.0 / 10.0) / 4.0;
    let first = powers.iter().position(|&p| p > floor * 100.0 && p > absolute_min);
    LoopbackReport {
        detected: first.is_some(),
        latency_ms: first.map(|i| (i as u32 * BLOCK_MS).saturating_sub(LOOPBACK_LEAD_MS)),
        tone_over_baseline_db: 10.0 * (peak.max(1e-12) / floor).log10(),
    }
}

#[cfg(target_os = "windows")]
pub use native::{TakeGuard, WasapiWriter, capture_listener_pids, release_sessions, run_loopback};

#[cfg(target_os = "windows")]
mod native {
    use super::{LoopbackReport, PCM_RATE, analyze_loopback, loopback_signal};
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use super::{RELEASE_WATCH_MS, TakeReport, exe_of_session_id};
    use crate::vmic_state::StateStore;
    use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
    use std::sync::mpsc::{Sender, channel};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};
    use windows::Win32::Media::Audio::{
        AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
        AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AudioSessionStateActive, IAudioCaptureClient,
        IAudioClient, IAudioRenderClient, IAudioSessionControl2, IAudioSessionManager2, IMMDevice,
        IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::core::{HSTRING, Interface};

    /// 100 ns units.
    const BUFFER_HNS: i64 = 2_000_000;
    /// About ten seconds of queued audio before new samples are refused.
    const MAX_QUEUED: usize = PCM_RATE as usize * 10;
    const LISTEN_UNKNOWN: u8 = 0;
    const LISTEN_NO: u8 = 1;
    const LISTEN_YES: u8 = 2;

    struct Com;
    impl Com {
        fn enter() -> Self {
            // SAFETY: plain MTA initialisation of the calling thread; balanced in Drop.
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            Com
        }
    }
    impl Drop for Com {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    fn pcm_format() -> WAVEFORMATEX {
        WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: PCM_RATE,
            nAvgBytesPerSec: PCM_RATE * 2,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        }
    }

    fn device(id: &str) -> windows::core::Result<IMMDevice> {
        // SAFETY: COM is initialised on this thread by the caller.
        unsafe {
            let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            enumerator.GetDevice(&HSTRING::from(id))
        }
    }

    /// A started shared-mode client on `id` taking 16 kHz mono PCM16 (Windows converts it).
    fn open_client(id: &str) -> windows::core::Result<IAudioClient> {
        let format = pcm_format();
        // SAFETY: COM calls on an initialised thread with a valid format.
        unsafe {
            let client: IAudioClient = device(id)?.Activate(CLSCTX_ALL, None)?;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                BUFFER_HNS,
                0,
                &format,
                None,
            )?;
            Ok(client)
        }
    }

    /// Processes (other than this one) recording from capture endpoint `id` right now.
    pub fn capture_listener_pids(id: &str) -> windows::core::Result<Vec<u32>> {
        let own = std::process::id();
        let mut pids = Vec::new();
        // SAFETY: COM calls on an initialised thread.
        unsafe {
            let manager: IAudioSessionManager2 = device(id)?.Activate(CLSCTX_ALL, None)?;
            let sessions = manager.GetSessionEnumerator()?;
            for i in 0..sessions.GetCount()? {
                let control = sessions.GetSession(i)?;
                if control.GetState()? != AudioSessionStateActive {
                    continue;
                }
                let control: IAudioSessionControl2 = control.cast()?;
                let pid = control.GetProcessId().unwrap_or(0);
                if pid != 0 && pid != own {
                    pids.push(pid);
                }
            }
        }
        Ok(pids)
    }

    struct Shared {
        queue: Mutex<VecDeque<i16>>,
        stop: AtomicBool,
        failed: Mutex<Option<String>>,
        listening: AtomicU8,
        /// 「录下遥控器的声音」: everything pushed in this take.
        sent: Option<Mutex<Vec<i16>>>,
        report: Mutex<TakeReport>,
    }

    /// A real take (not the self-test): where to record what it changes, and whether other apps
    /// on the output may be held muted (only on the standard virtual mic, never a device the
    /// user picked, which may carry other audio on purpose).
    pub struct TakeGuard {
        pub store: Arc<StateStore>,
        pub hold_others: bool,
    }

    /// Bumped by every guarded take so the previous take's release watcher stands down.
    static TAKE_GEN: AtomicU64 = AtomicU64::new(0);

    /// The writer thread of one take: owns the WASAPI render stream and watches the capture side.
    pub struct WasapiWriter {
        shared: Arc<Shared>,
        worker: Option<JoinHandle<()>>,
    }

    impl WasapiWriter {
        /// Open `render_id` and start writing; `capture_id` is the virtual mic's recording side.
        /// With `record`, the take is saved there when it ends (what was sent, and what the
        /// recording side delivered).
        /// With `guard` (a real take), this take's session is kept audible and other apps are
        /// held off the output (see [`TakeGuard`]).
        pub fn start(
            render_id: &str,
            capture_id: Option<String>,
            record: Option<PathBuf>,
            guard: Option<TakeGuard>,
        ) -> Result<Self, String> {
            // With a capture side to watch, nobody is known to listen until the first look.
            let initial = if capture_id.is_some() { LISTEN_NO } else { LISTEN_UNKNOWN };
            let shared = Arc::new(Shared {
                queue: Mutex::new(VecDeque::with_capacity(PCM_RATE as usize)),
                stop: AtomicBool::new(false),
                failed: Mutex::new(None),
                listening: AtomicU8::new(initial),
                sent: record.is_some().then(|| Mutex::new(Vec::new())),
                report: Mutex::new(TakeReport::default()),
            });
            let (ready_tx, ready_rx) = channel();
            let worker_shared = Arc::clone(&shared);
            let render_id = render_id.to_string();
            let worker = thread::Builder::new()
                .name("vmic-writer".into())
                .spawn(move || run(&render_id, capture_id, record, guard, &worker_shared, ready_tx))
                .map_err(|e| format!("无法启动虚拟麦克风写入线程：{e}"))?;
            match ready_rx.recv_timeout(Duration::from_secs(3)) {
                Ok(Ok(())) => Ok(Self { shared, worker: Some(worker) }),
                Ok(Err(e)) => {
                    let _ = worker.join();
                    Err(e)
                }
                Err(_) => {
                    shared.stop.store(true, Ordering::SeqCst);
                    Err("打开虚拟麦克风输出超时".into())
                }
            }
        }

        /// Queue samples; `Ok(false)` when about ten seconds are already waiting.
        pub fn push(&self, samples: &[i16]) -> Result<bool, String> {
            if let Some(e) = self.shared.failed.lock().unwrap().clone() {
                return Err(e);
            }
            let mut q = self.shared.queue.lock().unwrap();
            if q.len() + samples.len() > MAX_QUEUED {
                return Ok(false);
            }
            q.extend(samples.iter().copied());
            if let Some(sent) = &self.shared.sent {
                sent.lock().unwrap().extend_from_slice(samples);
            }
            Ok(true)
        }

        /// Another process records from the virtual mic (`None`: not known, e.g. no capture side).
        pub fn listening(&self) -> Option<bool> {
            match self.shared.listening.load(Ordering::SeqCst) {
                LISTEN_YES => Some(true),
                LISTEN_NO => Some(false),
                _ => None,
            }
        }

        /// What the take did to stay audible (complete once [`Self::stop`] returned).
        pub fn report(&self) -> TakeReport {
            self.shared.report.lock().unwrap().clone()
        }

        /// Play out what is queued (at most `drain`), then close the stream.
        pub fn stop(&mut self, drain: Duration) {
            let deadline = Instant::now() + drain;
            while Instant::now() < deadline && !self.shared.queue.lock().unwrap().is_empty() {
                thread::sleep(Duration::from_millis(10));
            }
            self.shared.stop.store(true, Ordering::SeqCst);
            if let Some(w) = self.worker.take() {
                let _ = w.join();
            }
        }
    }

    impl Drop for WasapiWriter {
        fn drop(&mut self) {
            self.stop(Duration::ZERO);
        }
    }

    /// The recording side of 「录下遥控器的声音」: a capture stream on the virtual mic's output.
    struct TakeRecorder {
        client: IAudioClient,
        reader: IAudioCaptureClient,
        heard: Vec<i16>,
    }

    impl TakeRecorder {
        fn open(capture_id: &str) -> Option<Self> {
            let client = open_client(capture_id).ok()?;
            // SAFETY: the client was initialised above.
            unsafe {
                let reader: IAudioCaptureClient = client.GetService().ok()?;
                client.Start().ok()?;
                Some(Self { client, reader, heard: Vec::new() })
            }
        }

        fn drain(&mut self) {
            // SAFETY: packets are copied out within their GetBuffer bounds.
            unsafe {
                while self.reader.GetNextPacketSize().unwrap_or(0) > 0 {
                    let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
                    if self.reader.GetBuffer(&mut data, &mut frames, &mut flags, None, None).is_err() {
                        break;
                    }
                    if flags & 2 != 0 || data.is_null() {
                        self.heard.extend(std::iter::repeat_n(0i16, frames as usize));
                    } else {
                        self.heard.extend_from_slice(std::slice::from_raw_parts(data as *const i16, frames as usize));
                    }
                    let _ = self.reader.ReleaseBuffer(frames);
                }
            }
        }
    }

    /// One session on an endpoint, as the guard sees it.
    struct SessionView {
        pid: u32,
        active: bool,
        id: String,
        volume: ISimpleAudioVolume,
    }

    fn sessions_on(endpoint_id: &str) -> Vec<SessionView> {
        let mut out = Vec::new();
        // SAFETY: COM calls on an initialised thread; the identifier string is freed after copying.
        unsafe {
            let Ok(manager) = device(endpoint_id).and_then(|d| d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)) else {
                return out;
            };
            let Ok(list) = manager.GetSessionEnumerator() else { return out };
            for i in 0..list.GetCount().unwrap_or(0) {
                let Ok(control) = list.GetSession(i) else { continue };
                let (Ok(c2), Ok(volume)) = (control.cast::<IAudioSessionControl2>(), control.cast::<ISimpleAudioVolume>()) else {
                    continue;
                };
                let Ok(raw) = c2.GetSessionIdentifier() else { continue };
                let id = raw.to_string().unwrap_or_default();
                CoTaskMemFree(Some(raw.0 as _));
                out.push(SessionView {
                    pid: c2.GetProcessId().unwrap_or(0),
                    active: control.GetState().is_ok_and(|s| s == AudioSessionStateActive),
                    id,
                    volume,
                });
            }
        }
        out
    }

    /// Unmute the sessions in `ids` on `endpoint_id` that are muted; returns the ids found.
    pub fn release_sessions(endpoint_id: &str, ids: &[String]) -> Vec<String> {
        let _com = Com::enter();
        let mut found = Vec::new();
        for s in sessions_on(endpoint_id) {
            if ids.contains(&s.id) {
                // SAFETY: session volume call on a live session.
                unsafe {
                    if s.volume.GetMute().is_ok_and(|m| m.as_bool()) {
                        let _ = s.volume.SetMute(false, std::ptr::null());
                    }
                }
                found.push(s.id);
            }
        }
        found
    }

    /// Mute other programs' active, audible sessions on the output; returns the newly held ones.
    /// Audit P2-12: persists each session id to `store` BEFORE muting it so a crash mid-mute still
    /// leaves an unmute record on disk.
    fn hold_others(endpoint_id: &str, held: &[String], store: &StateStore) -> Vec<String> {
        let own = std::process::id();
        let mut newly = Vec::new();
        for s in sessions_on(endpoint_id) {
            if s.pid == 0 || s.pid == own || !s.active || held.contains(&s.id) {
                continue;
            }
            // SAFETY: session volume calls on a live session.
            unsafe {
                // Already muted (by its owner or an input method): not ours to restore.
                if s.volume.GetMute().map_or(true, |m| m.as_bool()) {
                    continue;
                }
                let entry = (endpoint_id.to_string(), s.id.clone());
                store.update(|st| {
                    if !st.muted_sessions.contains(&entry) {
                        st.muted_sessions.push(entry.clone());
                    }
                });
                if s.volume.SetMute(true, std::ptr::null()).is_ok() {
                    newly.push(s.id);
                } else {
                    store.update(|st| st.muted_sessions.retain(|e| e != &entry));
                }
            }
        }
        newly
    }

    /// After a take: release what it held, and keep doing so for [`RELEASE_WATCH_MS`] unless
    /// another take starts; then drop them from the record.
    fn release_after_take(endpoint_id: String, held: Vec<String>, store: Arc<StateStore>, generation: u64) {
        release_sessions(&endpoint_id, &held);
        let _ = thread::Builder::new().name("vmic-release".into()).spawn(move || {
            let _com = Com::enter();
            let until = Instant::now() + Duration::from_millis(RELEASE_WATCH_MS);
            while Instant::now() < until {
                if TAKE_GEN.load(Ordering::SeqCst) != generation {
                    return;
                }
                release_sessions(&endpoint_id, &held);
                thread::sleep(Duration::from_millis(100));
            }
            if TAKE_GEN.load(Ordering::SeqCst) == generation {
                store.update(|s| s.muted_sessions.retain(|(ep, id)| !(ep == &endpoint_id && held.contains(id))));
            }
        });
    }

    fn run(
        render_id: &str,
        capture_id: Option<String>,
        record: Option<PathBuf>,
        guard: Option<TakeGuard>,
        shared: &Shared,
        ready: Sender<Result<(), String>>,
    ) {
        let _com = Com::enter();
        let mut recorder = record.as_ref().and(capture_id.as_deref()).and_then(TakeRecorder::open);
        let opened = open_client(render_id).and_then(|client| {
            // SAFETY: the client was initialised above.
            unsafe {
                let render: IAudioRenderClient = client.GetService()?;
                let size = client.GetBufferSize()?;
                client.Start()?;
                Ok((client, render, size))
            }
        });
        let (client, render, size) = match opened {
            Ok(v) => {
                let _ = ready.send(Ok(()));
                v
            }
            Err(e) => {
                let _ = ready.send(Err(format!("无法打开虚拟麦克风输出（WASAPI 0x{:08X}）", e.code().0 as u32)));
                return;
            }
        };
        // SAFETY: the client was initialised above.
        let volume: Option<ISimpleAudioVolume> = guard.as_ref().and_then(|_| unsafe { client.GetService() }.ok());
        let generation = guard.as_ref().map(|_| TAKE_GEN.fetch_add(1, Ordering::SeqCst) + 1);
        let mut held: Vec<String> = Vec::new();
        let mut next_probe = Instant::now();
        let mut next_hold = Instant::now();
        while !shared.stop.load(Ordering::SeqCst) {
            // An input method that mutes other apps while it records must not mute the virtual mic.
            if let Some(v) = &volume {
                // SAFETY: session volume calls on the started client's own session.
                unsafe {
                    if v.GetMute().is_ok_and(|m| m.as_bool()) && v.SetMute(false, std::ptr::null()).is_ok() {
                        shared.report.lock().unwrap().self_unmuted += 1;
                    }
                    if v.GetMasterVolume().is_ok_and(|l| l < 0.999) && v.SetMasterVolume(1.0, std::ptr::null()).is_ok() {
                        shared.report.lock().unwrap().volume_restored += 1;
                    }
                }
            }
            // Only this take's voice goes into the virtual mic: hold other apps on it off.
            if let Some(g) = guard.as_ref().filter(|g| g.hold_others) {
                if Instant::now() >= next_hold {
                    next_hold = Instant::now() + Duration::from_millis(50);
                    let newly = hold_others(render_id, &held, &g.store);
                    if !newly.is_empty() {
                        let mut report = shared.report.lock().unwrap();
                        for id in &newly {
                            let exe = exe_of_session_id(id);
                            if !report.held.contains(&exe) {
                                report.held.push(exe);
                            }
                        }
                        held.extend(newly);
                    }
                }
            }
            // Until a recognizer is heard, look every 50 ms.
            if let Some(id) = capture_id.as_deref() {
                if shared.listening.load(Ordering::SeqCst) != LISTEN_YES && Instant::now() >= next_probe {
                    next_probe = Instant::now() + Duration::from_millis(50);
                    let state = match capture_listener_pids(id) {
                        Ok(p) if !p.is_empty() => LISTEN_YES,
                        Ok(_) => LISTEN_NO,
                        Err(_) => LISTEN_UNKNOWN,
                    };
                    shared.listening.store(state, Ordering::SeqCst);
                }
            }
            // SAFETY: render calls on the started client; at most the free frames are written.
            let wrote = unsafe {
                client.GetCurrentPadding().and_then(|padding| {
                    let free = size.saturating_sub(padding) as usize;
                    let mut q = shared.queue.lock().unwrap();
                    let n = free.min(q.len());
                    if n == 0 {
                        return Ok(());
                    }
                    let buf = render.GetBuffer(n as u32)? as *mut i16;
                    for (i, s) in q.drain(..n).enumerate() {
                        *buf.add(i) = s;
                    }
                    render.ReleaseBuffer(n as u32, 0)
                })
            };
            if let Err(e) = wrote {
                *shared.failed.lock().unwrap() = Some(format!("虚拟麦克风写入失败（WASAPI 0x{:08X}）", e.code().0 as u32));
                break;
            }
            if let Some(r) = recorder.as_mut() {
                r.drain();
            }
            thread::sleep(Duration::from_millis(10));
        }
        // Let what was handed to the device play before stopping it.
        let deadline = Instant::now() + Duration::from_millis(250);
        while Instant::now() < deadline && unsafe { client.GetCurrentPadding() }.is_ok_and(|p| p > 0) {
            if let Some(r) = recorder.as_mut() {
                r.drain();
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = unsafe { client.Stop() };
        if let (Some(g), Some(generation)) = (guard, generation) {
            if !held.is_empty() {
                release_after_take(render_id.to_string(), held, g.store, generation);
            }
        }
        if let (Some(dir), Some(sent)) = (record, &shared.sent) {
            let heard = recorder.map(|mut r| {
                r.drain();
                let _ = unsafe { r.client.Stop() };
                r.heard
            });
            let _ = super::save_take(&dir, &sent.lock().unwrap(), heard.as_deref());
        }
    }

    /// Play the test tone into `render_id` while recording `capture_id`, and look for it.
    pub fn run_loopback(render_id: &str, capture_id: &str) -> Result<LoopbackReport, String> {
        let _com = Com::enter();
        let err = |what: &str, e: windows::core::Error| format!("{what}（0x{:08X}）", e.code().0 as u32);
        let capture = open_client(capture_id).map_err(|e| err("无法从虚拟麦克风录音端录音", e))?;
        // SAFETY: COM calls on initialised clients; buffers are used within their GetBuffer bounds.
        unsafe {
            let capture_reader: IAudioCaptureClient = capture.GetService().map_err(|e| err("无法读取录音数据", e))?;
            let signal = loopback_signal(PCM_RATE);
            let total = signal.len();
            capture.Start().map_err(|e| err("无法开始录音", e))?;
            let mut writer = WasapiWriter::start(render_id, None, None, None)?;
            writer.push(&signal)?;
            let mut captured: Vec<i16> = Vec::with_capacity(total + PCM_RATE as usize);
            let deadline = Instant::now() + Duration::from_millis(u64::from(super::LOOPBACK_LEAD_MS + super::LOOPBACK_TONE_MS + super::LOOPBACK_TAIL_MS) + 400);
            while Instant::now() < deadline {
                while capture_reader.GetNextPacketSize().unwrap_or(0) > 0 {
                    let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
                    if capture_reader.GetBuffer(&mut data, &mut frames, &mut flags, None, None).is_err() {
                        break;
                    }
                    // AUDCLNT_BUFFERFLAGS_SILENT = 2
                    if flags & 2 != 0 || data.is_null() {
                        captured.extend(std::iter::repeat_n(0i16, frames as usize));
                    } else {
                        captured.extend_from_slice(std::slice::from_raw_parts(data as *const i16, frames as usize));
                    }
                    let _ = capture_reader.ReleaseBuffer(frames);
                }
                thread::sleep(Duration::from_millis(10));
            }
            writer.stop(Duration::ZERO);
            let _ = capture.Stop();
            Ok(analyze_loopback(&captured, PCM_RATE))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_played_tone_is_found_after_its_lead_in_with_the_capture_delay() {
        let played = loopback_signal(PCM_RATE);
        // 60 ms of capture delay and a little noise.
        let mut captured = vec![0i16; (PCM_RATE * 60 / 1000) as usize];
        captured.extend(played.iter().map(|s| s / 2));
        for (i, s) in captured.iter_mut().enumerate() {
            *s = s.saturating_add(((i * 7919) % 41) as i16 - 20);
        }
        let r = analyze_loopback(&captured, PCM_RATE);
        assert!(r.detected);
        assert_eq!(r.latency_ms, Some(60));
        assert!(r.tone_over_baseline_db > 40.0);
    }

    #[test]
    fn takes_are_saved_as_wav_pairs_and_only_the_newest_kept() {
        let dir = std::env::temp_dir().join(format!("rh-takes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Older takes from earlier seconds.
        for stamp in 1..=7u64 {
            std::fs::write(dir.join(format!("{stamp}-1-送进虚拟麦克风.wav")), b"x").unwrap();
            std::fs::write(dir.join(format!("{stamp}-2-CABLE Output 收到.wav")), b"x").unwrap();
        }
        save_take(&dir, &[1, -2, 3], Some(&[0, 0])).unwrap();
        let names: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        let stamp = |n: &String| n.split('-').next().and_then(|s| s.parse::<u64>().ok()).unwrap();
        assert_eq!(names.len(), KEPT_TAKES * 2);
        // Takes 1-3 went; 4-7 and the new one stay.
        assert!(names.iter().all(|n| stamp(n) >= 4), "{names:?}");
        let newest = names.iter().filter(|n| n.ends_with("送进虚拟麦克风.wav")).max_by_key(|n| stamp(n)).unwrap();
        let bytes = std::fs::read(dir.join(newest)).unwrap();
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(bytes.len(), 44 + 6);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_ids_name_their_program() {
        let id = r"{0.0.0.00000000}.{e128fd78-9380-4d53-b51c-c0ed39fcb2d0}|\Device\HarddiskVolume3\Program Files\Netease\UU Remote\GameViewerServer.exe%b{00000000-0000-0000-0000-000000000000}";
        assert_eq!(exe_of_session_id(id), "GameViewerServer.exe");
        assert_eq!(exe_of_session_id(r"{0.0.0.00000000}.{x}|#%b{A9EF3FD9-4240-455E-A4D5-F2B3301887B2}"), "#");
    }

    #[test]
    fn a_take_report_is_one_log_line() {
        assert_eq!(TakeReport::default().summary(), "self_unmuted=0 volume_restored=0 held_others=-");
        let r = TakeReport { self_unmuted: 1, volume_restored: 0, held: vec!["GameViewerServer.exe".into()] };
        assert_eq!(r.summary(), "self_unmuted=1 volume_restored=0 held_others=GameViewerServer.exe");
    }

    #[test]
    fn silence_or_noise_alone_is_not_a_tone() {
        let silent = vec![0i16; PCM_RATE as usize];
        assert!(!analyze_loopback(&silent, PCM_RATE).detected);
        let noise: Vec<i16> = (0..PCM_RATE as usize).map(|i| ((i * 7919) % 2001) as i16 - 1000).collect();
        assert!(!analyze_loopback(&noise, PCM_RATE).detected);
    }
}
