use cpal::traits::{DeviceTrait, HostTrait};
use rodio::{DeviceSinkBuilder, MixerDeviceSink, Player};
use serde::Serialize;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc,
};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
#[cfg(target_os = "windows")]
use windows::Win32::Foundation::HWND;

use super::mix_clock::{MixClock, MixPlanInput};
use super::mixer::{
    DeckAudioState, DeckHandle, DecoderControl, DualDeckMixerSource, MIXER_COMMAND_CAPACITY,
    MixerCommand, MixerCommandKind, MixerCommandSender, MixerSharedState, mixer_command_channel,
    spawn_deck_decoder,
};
use super::smtc;
use crate::modules::library::SongMetadata;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackStatus {
    Idle,
    Playing,
    Paused,
    Ended,
}

#[derive(Clone, Serialize)]
pub struct PlaybackSnapshot {
    pub session_id: u64,
    pub status: PlaybackStatus,
    pub path: Option<String>,
    pub position: f32,
    pub duration: Option<f32>,
    pub volume: f32,
    pub output_unavailable: bool,
    pub playback_rate: f64,
    pub mixing: bool,
}

#[derive(Clone, Serialize)]
pub struct AudioAdvancedEvent {
    pub session_id: u64,
    pub previous_session: u64,
    pub token: String,
    pub status: PlaybackStatus,
    pub path: Option<String>,
    pub position: f32,
    pub duration: Option<f32>,
    pub volume: f32,
    pub playback_rate: f64,
    pub mixing: bool,
    pub metadata: Option<SongMetadata>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputPreference {
    SystemDefault,
    Pinned(String),
}

#[derive(Default)]
struct OutputRecovery {
    topology: Option<(Option<String>, Vec<String>)>,
    attempts: usize,
    next_attempt: Option<Instant>,
}

impl OutputRecovery {
    fn ready(&mut self, topology: (Option<String>, Vec<String>), now: Instant) -> bool {
        if self.topology.as_ref() != Some(&topology) {
            self.topology = Some(topology);
            self.attempts = 0;
            self.next_attempt = None;
        }
        self.attempts < 4 && self.next_attempt.is_none_or(|next| now >= next)
    }

    fn failed(&mut self, now: Instant) -> bool {
        const DELAYS: [u64; 3] = [250, 750, 2000];
        self.attempts += 1;
        self.next_attempt = DELAYS
            .get(self.attempts - 1)
            .map(|delay| now + Duration::from_millis(*delay));
        self.attempts == 4
    }
}

#[derive(Serialize, Clone)]
pub struct AudioOutputInfo {
    pub id: String,
    pub name: String,
    pub is_system_default: bool,
    pub is_active: bool,
}

#[derive(Serialize, Clone)]
pub struct AudioOutputState {
    pub preference: Option<String>, // None = follow system default
    pub active_device: Option<String>,
}

#[derive(Clone, Serialize)]
struct AudioOutputError {
    session_id: u64,
    message: String,
    unavailable: bool,
}

struct PlaybackHandle {
    _stream: MixerDeviceSink,
    output_device_id: Option<String>,
    player: Arc<Player>,
    monitor_stop: Arc<AtomicBool>,
    stream_error: Arc<AtomicBool>,
    path: String,
    metadata: Option<SongMetadata>,
    session_id: u64,
    token: Option<String>,
    shared: Arc<MixerSharedState>,
    cmd_tx: MixerCommandSender,
    current_deck: DeckHandle,
    next_deck: Option<DeckHandle>,
    retiring_deck: Option<DeckHandle>,
}

impl PlaybackHandle {
    fn cancel_outgoing_plan(&mut self) -> Option<Arc<MixClock>> {
        if !self.current_deck.clock.as_ref().is_some_and(|c| c.outgoing) {
            return None;
        }
        let (tx, rx) = mpsc::channel();
        let cont = if self
            .current_deck
            .control_tx
            .send(DecoderControl::CancelMixPlan { reply: tx })
            .is_ok()
        {
            rx.recv_timeout(Duration::from_millis(500)).ok().flatten()
        } else {
            None
        };
        self.current_deck.clock = cont.clone();
        cont
    }

    fn drop_incoming_clock(&mut self) {
        let Some(next) = self.next_deck.as_mut() else {
            return;
        };
        if next.clock.is_none() {
            return;
        }
        if !self.cmd_tx.can_accept(MixerCommandKind::ResetNext) {
            eprintln!("[automix] Mixer command queue full; deferring next deck reset");
            return;
        }
        let (tx, rx) = mpsc::channel();
        if next
            .control_tx
            .send(DecoderControl::Seek {
                position: 0.0,
                clock: None,
                reply: tx,
            })
            .is_ok()
            && let Ok(Ok((consumer, output_start))) = rx.recv_timeout(Duration::from_secs(1))
        {
            if self
                .cmd_tx
                .push(MixerCommand::ResetNext {
                    status: next.status.clone(),
                    consumer,
                    output_start,
                })
                .is_ok()
            {
                next.clock = None;
            } else {
                eprintln!("[automix] Mixer command queue full; failed to reset next deck");
            }
        }
    }

    fn try_install_mix_plan(
        &mut self,
        clock_a: Arc<MixClock>,
        incoming_gain: f32,
        next_consumer: rtrb::Consumer<f32>,
        next_status: Arc<super::mixer::DeckStatus>,
        next_clock: Arc<MixClock>,
        next_output_start: f64,
    ) -> Result<(), String> {
        if self
            .cmd_tx
            .push(MixerCommand::InstallMixPlan {
                clock_a: clock_a.clone(),
                incoming_gain,
                next_consumer,
                next_status,
                next_clock: next_clock.clone(),
                next_output_start,
            })
            .is_err()
        {
            return Err("混音命令队列已满，无法安装混音计划".to_string());
        }
        if self
            .current_deck
            .control_tx
            .send(DecoderControl::SetClock(clock_a.clone()))
            .is_err()
        {
            let _ = self.cmd_tx.push(MixerCommand::CancelUnstartedPlan(None));
            return Err("音频解码器已停止".to_string());
        }
        self.current_deck.clock = Some(clock_a);
        if let Some(next_handle) = self.next_deck.as_mut() {
            next_handle.clock = Some(next_clock);
        }
        Ok(())
    }
}

fn snapshot_from_parts(
    player: &Arc<Mutex<Option<PlaybackHandle>>>,
    volume: &Arc<Mutex<f32>>,
) -> PlaybackSnapshot {
    let volume = *volume.lock().unwrap();
    let player_lock = player.lock().unwrap();
    let Some(handle) = player_lock.as_ref() else {
        return PlaybackSnapshot {
            session_id: 0,
            status: PlaybackStatus::Idle,
            path: None,
            position: 0.0,
            duration: None,
            volume,
            output_unavailable: false,
            playback_rate: 1.0,
            mixing: false,
        };
    };

    let position = handle.shared.position();
    let ended = handle.shared.ended.load(Ordering::Acquire) || handle.player.empty();
    let status = if ended {
        PlaybackStatus::Ended
    } else if handle.player.is_paused() {
        PlaybackStatus::Paused
    } else {
        PlaybackStatus::Playing
    };

    PlaybackSnapshot {
        session_id: handle.session_id,
        status,
        path: Some(handle.path.clone()),
        position,
        duration: handle.metadata.as_ref().map(|meta| meta.duration as f32),
        volume,
        output_unavailable: handle.stream_error.load(Ordering::SeqCst),
        playback_rate: handle.shared.playback_rate(),
        mixing: handle.shared.mixing.load(Ordering::Relaxed),
    }
}

pub struct AudioState {
    player: Arc<Mutex<Option<PlaybackHandle>>>,
    next_session_id: AtomicU64,
    load_request: AtomicU64,
    volume: Arc<Mutex<f32>>,
    output_preference: Arc<Mutex<OutputPreference>>,
    active_device_name: Arc<Mutex<Option<String>>>,
    reactive_background_enabled: Arc<AtomicBool>,
    auto_mix_enabled: Arc<AtomicBool>,
    low_frequency_level: Arc<super::reactive::ReactiveState>,
    #[allow(dead_code)]
    app_handle: Arc<Mutex<Option<AppHandle>>>,
}

unsafe impl Send for AudioState {}
unsafe impl Sync for AudioState {}

impl AudioState {
    pub fn new() -> Self {
        let low_frequency_level = Arc::new(super::reactive::ReactiveState::new());
        Self {
            player: Arc::new(Mutex::new(None)),
            next_session_id: AtomicU64::new(1),
            load_request: AtomicU64::new(0),
            volume: Arc::new(Mutex::new(1.0)),
            output_preference: Arc::new(Mutex::new(OutputPreference::SystemDefault)),
            active_device_name: Arc::new(Mutex::new(None)),
            reactive_background_enabled: low_frequency_level.enabled.clone(),
            auto_mix_enabled: Arc::new(AtomicBool::new(false)),
            low_frequency_level,
            app_handle: Arc::new(Mutex::new(None)),
        }
    }

    /// 在应用启动后调用，注入 AppHandle 并设置事件监听
    pub fn init_with_app_handle(
        &self,
        app_handle: AppHandle,
        #[cfg(target_os = "windows")] hwnd: Option<HWND>,
        #[cfg(not(target_os = "windows"))] _hwnd: Option<()>,
    ) {
        {
            let mut handle_lock = self.app_handle.lock().unwrap();
            *handle_lock = Some(app_handle.clone());
        }

        #[cfg(target_os = "windows")]
        smtc::init(app_handle, hwnd);
    }

    fn open_file(
        &self,
        path: String,
        metadata: Option<SongMetadata>,
        autoplay: bool,
    ) -> Result<PlaybackSnapshot, String> {
        self.open_file_request(path, metadata, autoplay, None)
    }

    fn open_file_request(
        &self,
        path: String,
        metadata: Option<SongMetadata>,
        autoplay: bool,
        request_id: Option<u64>,
    ) -> Result<PlaybackSnapshot, String> {
        self.check_load_request(request_id)?;
        let session_id = self.next_session_id.fetch_add(1, Ordering::Relaxed);
        let handle = Self::build_playback_handle(
            &self.volume,
            &self.output_preference,
            &self.active_device_name,
            &self.low_frequency_level,
            &self.auto_mix_enabled,
            path.clone(),
            metadata.clone(),
            autoplay,
            0.0,
            session_id,
        )?;
        let monitor_stop = handle.monitor_stop.clone();
        let previous = {
            let mut player_lock = self.player.lock().unwrap();
            if let Err(error) = self.check_load_request(request_id) {
                Self::dispose_playback(Some(handle));
                return Err(error);
            }
            let previous = player_lock.take();
            *player_lock = Some(handle);
            previous
        };
        Self::dispose_playback(previous);

        if let Some(meta) = metadata.as_ref() {
            let app_handle = self.app_handle.lock().ok().and_then(|h| h.clone());
            let _ = smtc::apply_metadata(meta, app_handle.as_ref());
        }
        smtc::set_playing(autoplay);

        if let Some(app_handle) = self.app_handle.lock().ok().and_then(|h| h.clone()) {
            Self::emit_output_changed(&app_handle, &self.active_device_name);
            self.emit_state_changed(&app_handle);
            Self::start_monitor(
                self.player.clone(),
                self.volume.clone(),
                self.output_preference.clone(),
                self.active_device_name.clone(),
                self.reactive_background_enabled.clone(),
                self.low_frequency_level.clone(),
                self.auto_mix_enabled.clone(),
                app_handle.clone(),
                monitor_stop.clone(),
            );
            Self::start_reactive_monitor(
                app_handle,
                self.reactive_background_enabled.clone(),
                self.low_frequency_level.clone(),
                monitor_stop,
            );
        }

        Ok(self.snapshot())
    }

    // Playback construction needs these synchronized state handles as one atomic setup step.
    #[allow(clippy::too_many_arguments)]
    fn build_playback_handle(
        volume: &Arc<Mutex<f32>>,
        preference: &Arc<Mutex<OutputPreference>>,
        active_device_name: &Arc<Mutex<Option<String>>>,
        low_frequency_level: &Arc<super::reactive::ReactiveState>,
        auto_mix_enabled: &Arc<AtomicBool>,
        path: String,
        metadata: Option<SongMetadata>,
        autoplay: bool,
        start_position: f32,
        session_id: u64,
    ) -> Result<PlaybackHandle, String> {
        std::fs::File::open(&path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "AUDIO_FILE_NOT_FOUND".to_string()
            } else {
                format!("Failed to open audio file: {e}")
            }
        })?;
        let stream_error = Arc::new(AtomicBool::new(false));
        let pref_snapshot = preference.lock().unwrap().clone();
        let (mut stream, picked_name, fell_back_to_default, output_device_id) =
            Self::open_output_sink(pref_snapshot.clone(), stream_error.clone())?;
        if fell_back_to_default {
            let mut current = preference.lock().unwrap();
            if matches!((&*current, &pref_snapshot),
                (OutputPreference::Pinned(current_id), OutputPreference::Pinned(opened_id))
                    if current_id == opened_id)
            {
                *current = OutputPreference::SystemDefault;
            }
        }
        stream.log_on_drop(false);
        *active_device_name.lock().unwrap() = picked_name;

        let sample_rate = stream.config().sample_rate().get();
        let start_pos = start_position.max(0.0) as f64;
        let (consumer, status, control_tx, join_handle) = spawn_deck_decoder(
            path.clone(),
            sample_rate,
            start_pos,
            auto_mix_enabled.clone(),
            None,
        )?;

        let shared = Arc::new(MixerSharedState::new(
            sample_rate,
            session_id,
            path.clone(),
            metadata.clone(),
            start_position,
            auto_mix_enabled.load(Ordering::Relaxed),
        ));
        let (cmd_tx, cmd_rx) = mixer_command_channel(MIXER_COMMAND_CAPACITY);
        let initial_deck = DeckAudioState::new(
            consumer,
            status.clone(),
            sample_rate,
            start_pos,
            session_id,
            None,
            path.clone(),
            metadata.clone(),
        );
        let analysis =
            super::reactive::AnalysisInput::new(sample_rate, low_frequency_level.clone());
        let mixer_source =
            DualDeckMixerSource::new(sample_rate, cmd_rx, shared.clone(), analysis, initial_deck);

        let player = Arc::new(Player::connect_new(stream.mixer()));
        if !autoplay {
            player.pause();
        }
        player.set_volume(*volume.lock().unwrap());
        player.append(mixer_source);

        if autoplay {
            player.play();
        } else {
            player.pause();
        }

        let current_deck = DeckHandle {
            session_id,
            token: None,
            path: path.clone(),
            metadata: metadata.clone(),
            clock: None,
            status,
            control_tx,
            join_handle: Some(join_handle),
        };

        Ok(PlaybackHandle {
            _stream: stream,
            output_device_id,
            player,
            monitor_stop: Arc::new(AtomicBool::new(false)),
            stream_error,
            path,
            metadata,
            session_id,
            token: None,
            shared,
            cmd_tx,
            current_deck,
            next_deck: None,
            retiring_deck: None,
        })
    }

    fn open_output_sink(
        preference: OutputPreference,
        stream_error: Arc<AtomicBool>,
    ) -> Result<(MixerDeviceSink, Option<String>, bool, Option<String>), String> {
        let error_flag = stream_error;
        let (device, fell_back_to_default) = match preference {
            OutputPreference::Pinned(target_id) => match Self::find_output_device(&target_id) {
                Some(device) => (device, false),
                None => (Self::system_output_device()?, true),
            },
            OutputPreference::SystemDefault => (Self::system_output_device()?, false),
        };
        let picked_name = Self::device_display_name(&device);
        let output_device_id = Self::device_id(&device);
        let builder = DeviceSinkBuilder::from_device(device)
            .map_err(|e| format!("Failed to open audio output: {e:?}"))?;

        let sink = builder
            .with_error_callback(move |err| {
                eprintln!("audio stream error: {err}");
                error_flag.store(true, Ordering::SeqCst);
            })
            .open_sink_or_fallback()
            .map_err(|e| format!("Failed to open audio output: {e:?}"))?;

        Ok((sink, picked_name, fell_back_to_default, output_device_id))
    }

    fn system_output_device() -> Result<cpal::Device, String> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or_else(|| "No default audio output device available".to_string())?;
        #[cfg(target_os = "windows")]
        {
            // Open the concrete endpoint to avoid async virtual-device activation's COM conflict.
            let id = Self::device_id(&device)
                .ok_or_else(|| "Failed to resolve default audio output endpoint".to_string())?;
            Self::find_output_device(&id)
                .ok_or_else(|| "Default audio output endpoint is unavailable".to_string())
        }
        #[cfg(not(target_os = "windows"))]
        Ok(device)
    }

    fn device_id(device: &cpal::Device) -> Option<String> {
        device.id().ok().map(|id| id.id().to_string())
    }

    fn device_display_name(device: &cpal::Device) -> Option<String> {
        let description = device.description().ok()?;
        description
            .extended()
            .find(|line| !line.trim().is_empty())
            .map(str::to_string)
            .or_else(|| Some(description.name().to_string()))
    }

    fn find_output_device(target_id: &str) -> Option<cpal::Device> {
        cpal::default_host()
            .output_devices()
            .ok()?
            .find(|device| Self::device_id(device).as_deref() == Some(target_id))
    }

    fn resolve_output_device_id(value: &str) -> Option<String> {
        let devices: Vec<_> = cpal::default_host().output_devices().ok()?.collect();

        // Current preferences use endpoint IDs. Name matching is only a one-time
        // migration path for preferences persisted by older app versions.
        if let Some(id) = devices
            .iter()
            .filter_map(Self::device_id)
            .find(|id| id == value)
        {
            return Some(id);
        }

        devices.into_iter().find_map(|device| {
            let matches_old_name = Self::device_display_name(&device).as_deref() == Some(value)
                || device
                    .description()
                    .ok()
                    .map(|description| description.name() == value)
                    .unwrap_or(false);
            matches_old_name.then(|| Self::device_id(&device)).flatten()
        })
    }

    fn emit_output_changed(
        app_handle: &AppHandle,
        active_device_name: &Arc<Mutex<Option<String>>>,
    ) {
        let active = active_device_name.lock().ok().and_then(|g| g.clone());
        let _ = app_handle.emit("audio:output-changed", active);
    }

    fn snapshot(&self) -> PlaybackSnapshot {
        snapshot_from_parts(&self.player, &self.volume)
    }

    fn emit_state_changed(&self, app_handle: &AppHandle) {
        let _ = app_handle.emit("audio:state-changed", self.snapshot());
    }

    fn dispose_playback(previous: Option<PlaybackHandle>) {
        if let Some(previous) = previous {
            previous.monitor_stop.store(true, Ordering::SeqCst);
            previous.player.stop();

            // Dropping a WASAPI stream joins CPAL's audio thread. If the output
            // device was removed, that join can stall, so keep it off the command path.
            let _ = thread::Builder::new()
                .name("audio_stream_drop".to_string())
                .spawn(move || drop(previous));
        }
    }

    // The monitor owns clones of each playback state handle for its worker lifetime.
    #[allow(clippy::too_many_arguments)]
    fn start_monitor(
        player_arc: Arc<Mutex<Option<PlaybackHandle>>>,
        volume_arc: Arc<Mutex<f32>>,
        preference: Arc<Mutex<OutputPreference>>,
        active_device_name: Arc<Mutex<Option<String>>>,
        reactive_background_enabled: Arc<AtomicBool>,
        low_frequency_level: Arc<super::reactive::ReactiveState>,
        auto_mix_enabled: Arc<AtomicBool>,
        app_handle: AppHandle,
        monitor_stop: Arc<AtomicBool>,
    ) {
        thread::spawn(move || {
            let mut retry = OutputRecovery::default();
            loop {
                thread::sleep(Duration::from_millis(25));
                if monitor_stop.load(Ordering::SeqCst) {
                    break;
                }

                let mut recovery: Option<(String, Option<SongMetadata>, f32, u64)> = None;
                let mut advanced_event: Option<AudioAdvancedEvent> = None;
                let mut state_changed = false;
                let (ended, position, session_id) = {
                    let mut player_lock = player_arc.lock().unwrap();
                    let Some(handle) = player_lock.as_mut() else {
                        break;
                    };

                    if !Arc::ptr_eq(&handle.monitor_stop, &monitor_stop) {
                        break;
                    }

                    if handle
                        .shared
                        .advance_triggered
                        .swap(false, Ordering::AcqRel)
                        && let Some(payload) = handle.shared.pending_advance.lock().unwrap().take()
                    {
                        handle.session_id = payload.session_id;
                        handle.path = payload.path.clone();
                        handle.metadata = payload.metadata.clone();
                        handle.token = Some(payload.token.clone());
                        if let Some(next_deck) = handle.next_deck.take() {
                            let prev = std::mem::replace(&mut handle.current_deck, next_deck);
                            handle.retiring_deck = Some(prev);
                        }
                        if let Some(meta) = payload.metadata.as_ref() {
                            let _ = smtc::apply_metadata(meta, Some(&app_handle));
                        }
                        let vol = *volume_arc.lock().unwrap();
                        let pos = handle.shared.position();
                        let paused = handle.player.is_paused();
                        let playback_rate = handle.shared.playback_rate();
                        let mixing = handle.shared.mixing.load(Ordering::Relaxed);
                        advanced_event = Some(AudioAdvancedEvent {
                            session_id: payload.session_id,
                            previous_session: payload.previous_session,
                            token: payload.token,
                            status: if paused {
                                PlaybackStatus::Paused
                            } else {
                                PlaybackStatus::Playing
                            },
                            path: Some(payload.path),
                            position: pos,
                            duration: payload.metadata.as_ref().map(|m| m.duration as f32),
                            volume: vol,
                            playback_rate,
                            mixing,
                            metadata: payload.metadata,
                        });
                    }

                    if !handle.shared.mixing.load(Ordering::Relaxed)
                        && handle.retiring_deck.is_some()
                    {
                        handle.retiring_deck = None;
                    }

                    if handle.shared.mix_missed.swap(false, Ordering::AcqRel)
                        && !handle.shared.mixing.load(Ordering::Relaxed)
                    {
                        if handle
                            .cmd_tx
                            .can_accept(MixerCommandKind::CancelUnstartedPlan {
                                has_continuation: true,
                            })
                        {
                            let cont = handle.cancel_outgoing_plan();
                            if handle
                                .cmd_tx
                                .push(MixerCommand::CancelUnstartedPlan(cont))
                                .is_ok()
                            {
                                handle.drop_incoming_clock();
                                eprintln!(
                                    "[automix] Mix missed cue; falling back to sequential playback"
                                );
                            } else {
                                handle.shared.mix_missed.store(true, Ordering::Release);
                            }
                        } else {
                            handle.shared.mix_missed.store(true, Ordering::Release);
                        }
                    }

                    if handle
                        .shared
                        .state_changed_pending
                        .swap(false, Ordering::AcqRel)
                    {
                        state_changed = true;
                    }

                    let position = handle.shared.position();
                    let stream_failed = handle.stream_error.load(Ordering::SeqCst);
                    let follow_drift = !stream_failed
                        && matches!(*preference.lock().unwrap(), OutputPreference::SystemDefault)
                        && Self::system_default_drifted(handle.output_device_id.as_deref());

                    let ended =
                        handle.shared.ended.load(Ordering::Acquire) || handle.player.empty();
                    if !ended && (stream_failed || follow_drift) {
                        recovery = Some((
                            handle.path.clone(),
                            handle.metadata.clone(),
                            position,
                            handle.session_id,
                        ));
                    }
                    (ended, position, handle.session_id)
                };

                if let Some(event) = advanced_event {
                    let _ = app_handle.emit("audio:advanced", event);
                }
                if state_changed {
                    let _ = app_handle.emit(
                        "audio:state-changed",
                        snapshot_from_parts(&player_arc, &volume_arc),
                    );
                }

                if let Some((path, metadata, position, session_id)) = recovery {
                    let host = cpal::default_host();
                    let default = host
                        .default_output_device()
                        .as_ref()
                        .and_then(Self::device_id);
                    let devices = host.output_devices().map(|devices| {
                        let mut ids: Vec<_> = devices
                            .filter_map(|device| Self::device_id(&device))
                            .collect();
                        ids.sort();
                        ids
                    });
                    // Enumeration failure is not evidence of a topology change.
                    let Ok(devices) = devices else { continue };
                    if retry.ready((default, devices), Instant::now()) {
                        match Self::recover_output_device(
                            player_arc.clone(),
                            volume_arc.clone(),
                            preference.clone(),
                            active_device_name.clone(),
                            reactive_background_enabled.clone(),
                            low_frequency_level.clone(),
                            auto_mix_enabled.clone(),
                            app_handle.clone(),
                            monitor_stop.clone(),
                            path,
                            metadata,
                            position,
                            session_id,
                        ) {
                            Ok(()) => {
                                if monitor_stop.load(Ordering::SeqCst) {
                                    break;
                                }
                                // A concurrent seek or preference change can discard preparation.
                                // It still consumes the budget so slow setup cannot spin forever.
                                retry.failed(Instant::now());
                            }
                            Err(err) => {
                                eprintln!("Failed to recover audio output: {err}");
                                if retry.failed(Instant::now()) {
                                    let player = player_arc.lock().unwrap();
                                    let Some(current) = player.as_ref().filter(|current| {
                                        Arc::ptr_eq(&current.monitor_stop, &monitor_stop)
                                    }) else {
                                        break;
                                    };
                                    let unavailable = current.stream_error.load(Ordering::SeqCst);
                                    if unavailable {
                                        current.player.pause();
                                        smtc::set_playing(false);
                                    }
                                    let _ = app_handle.emit(
                                        "audio:output-error",
                                        AudioOutputError {
                                            session_id,
                                            message: err,
                                            unavailable,
                                        },
                                    );
                                }
                            }
                        }
                    }
                    continue;
                }

                retry = OutputRecovery::default();

                smtc::set_position(position);

                if ended {
                    if !monitor_stop.swap(true, Ordering::SeqCst) {
                        // The queue controller decides whether to continue or stop playback.
                        let _ = app_handle.emit(
                            "audio:state-changed",
                            snapshot_from_parts(&player_arc, &volume_arc),
                        );
                        let _ = app_handle.emit("audio:ended", session_id);
                    }
                    break;
                }
            }
        });
    }

    fn start_reactive_monitor(
        app_handle: AppHandle,
        enabled: Arc<AtomicBool>,
        level: Arc<super::reactive::ReactiveState>,
        monitor_stop: Arc<AtomicBool>,
    ) {
        thread::spawn(move || {
            while !monitor_stop.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(33));
                if enabled.load(Ordering::Relaxed) {
                    let frame = level.frame();
                    let _ = app_handle.emit("audio:low-frequency", frame);
                }
            }
        });
    }

    fn system_default_drifted(active_id: Option<&str>) -> bool {
        let default_id = cpal::default_host()
            .default_output_device()
            .as_ref()
            .and_then(Self::device_id);
        default_id.is_some_and(|id| active_id != Some(id.as_str()))
    }

    // Recovery must transfer both shared playback state and the current track snapshot.
    #[allow(clippy::too_many_arguments)]
    fn recover_output_device(
        player_arc: Arc<Mutex<Option<PlaybackHandle>>>,
        volume_arc: Arc<Mutex<f32>>,
        preference: Arc<Mutex<OutputPreference>>,
        active_device_name: Arc<Mutex<Option<String>>>,
        reactive_background_enabled: Arc<AtomicBool>,
        low_frequency_level: Arc<super::reactive::ReactiveState>,
        auto_mix_enabled: Arc<AtomicBool>,
        app_handle: AppHandle,
        expected_monitor: Arc<AtomicBool>,
        path: String,
        metadata: Option<SongMetadata>,
        position: f32,
        session_id: u64,
    ) -> Result<(), String> {
        let expected_preference = preference.lock().unwrap().clone();
        let prepared_preference = Arc::new(Mutex::new(expected_preference.clone()));
        let prepared_name = Arc::new(Mutex::new(None));
        let new_handle = Self::build_playback_handle(
            &volume_arc,
            &prepared_preference,
            &prepared_name,
            &low_frequency_level,
            &auto_mix_enabled,
            path,
            metadata.clone(),
            false,
            position,
            session_id,
        )?;
        let new_monitor_stop = new_handle.monitor_stop.clone();

        let current_volume = *volume_arc.lock().unwrap();
        let (previous, playing) = {
            let mut player_lock = player_arc.lock().unwrap();
            let Some(current) = player_lock.as_ref() else {
                Self::dispose_playback(Some(new_handle));
                return Ok(());
            };

            let mut current_preference = preference.lock().unwrap();
            let cur_pos = current.shared.position();
            if !Arc::ptr_eq(&current.monitor_stop, &expected_monitor)
                || *current_preference != expected_preference
                || cur_pos < position - 0.5
                || cur_pos > position + 2.0
            {
                Self::dispose_playback(Some(new_handle));
                return Ok(());
            }

            // Preparation may take time; preserve the latest pause and volume state.
            let playing = !current.player.is_paused();
            new_handle.player.set_volume(current_volume);
            if playing {
                new_handle.player.play();
            }
            *current_preference = prepared_preference.lock().unwrap().clone();
            *active_device_name.lock().unwrap() = prepared_name.lock().unwrap().clone();
            let previous = player_lock.take();
            *player_lock = Some(new_handle);
            (previous, playing)
        };
        Self::dispose_playback(previous);

        if let Some(meta) = metadata.as_ref() {
            let _ = smtc::apply_metadata(meta, Some(&app_handle));
        }
        smtc::set_playing(playing);
        smtc::set_position(position);
        Self::emit_output_changed(&app_handle, &active_device_name);
        let state_snapshot = snapshot_from_parts(&player_arc, &volume_arc);
        let _ = app_handle.emit("audio:state-changed", state_snapshot);

        Self::start_monitor(
            player_arc,
            volume_arc,
            preference,
            active_device_name,
            reactive_background_enabled.clone(),
            low_frequency_level.clone(),
            auto_mix_enabled,
            app_handle.clone(),
            new_monitor_stop.clone(),
        );
        Self::start_reactive_monitor(
            app_handle,
            reactive_background_enabled,
            low_frequency_level,
            new_monitor_stop,
        );
        Ok(())
    }

    pub fn play_file(
        &self,
        path: String,
        metadata: Option<SongMetadata>,
    ) -> Result<PlaybackSnapshot, String> {
        self.open_file(path, metadata, true)
    }

    pub fn begin_load_request(&self) -> u64 {
        let _player = self.player.lock().unwrap();
        self.load_request.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn check_load_request(&self, request_id: Option<u64>) -> Result<(), String> {
        if request_id.is_some_and(|id| id != self.load_request.load(Ordering::SeqCst)) {
            return Err("音频加载请求已被替代".into());
        }
        Ok(())
    }

    pub fn load_file(
        &self,
        path: String,
        metadata: Option<SongMetadata>,
        request_id: Option<u64>,
    ) -> Result<PlaybackSnapshot, String> {
        self.open_file_request(path, metadata, false, request_id)
    }

    pub fn pause(&self) -> Result<PlaybackSnapshot, String> {
        if let Some(handle) = self.player.lock().unwrap().as_ref() {
            handle.player.pause();
            smtc::set_playing(false);
        }
        self.low_frequency_level.reset();
        let snapshot = self.snapshot();
        if let Some(app_handle) = self.app_handle.lock().ok().and_then(|h| h.clone()) {
            let _ = app_handle.emit("audio:state-changed", snapshot.clone());
        }
        Ok(snapshot)
    }

    pub fn resume(&self) -> Result<PlaybackSnapshot, String> {
        self.low_frequency_level.reset();
        if let Some(handle) = self.player.lock().unwrap().as_ref() {
            handle.player.play();
            smtc::set_playing(true);
        }
        let snapshot = self.snapshot();
        if let Some(app_handle) = self.app_handle.lock().ok().and_then(|h| h.clone()) {
            let _ = app_handle.emit("audio:state-changed", snapshot.clone());
        }
        Ok(snapshot)
    }

    pub fn set_reactive_background_enabled(&self, enabled: bool) {
        if self
            .reactive_background_enabled
            .swap(enabled, Ordering::AcqRel)
            != enabled
        {
            self.low_frequency_level.reset();
        }
        if !enabled && let Some(app_handle) = self.app_handle.lock().ok().and_then(|h| h.clone()) {
            let _ = app_handle.emit("audio:low-frequency", self.low_frequency_level.frame());
        }
    }

    pub fn seek(&self, seconds: f32) -> Result<PlaybackSnapshot, String> {
        let target = seconds.max(0.0);
        let seek_req = {
            let mut player_lock = self.player.lock().unwrap();
            player_lock.as_mut().map(|handle| {
                let was_mixing = handle.shared.mixing.load(Ordering::Relaxed);
                handle.retiring_deck = None;
                if was_mixing {
                    handle.next_deck = None;
                }
                handle.current_deck.clock = None;
                let prev_seek_gen = handle.shared.seek_generation.fetch_add(1, Ordering::AcqRel);
                let seek_gen = prev_seek_gen + 1;
                let prev_pos_bits = handle
                    .shared
                    .position_bits
                    .swap((target as f64).to_bits(), Ordering::AcqRel);
                handle.shared.mixing.store(false, Ordering::Relaxed);
                handle.shared.ended.store(false, Ordering::Release);
                let (reply_tx, reply_rx) = mpsc::channel();
                let sent = handle
                    .current_deck
                    .control_tx
                    .send(DecoderControl::Seek {
                        position: target as f64,
                        clock: None,
                        reply: reply_tx,
                    })
                    .is_ok();
                (
                    handle.session_id,
                    prev_seek_gen,
                    seek_gen,
                    prev_pos_bits,
                    sent,
                    reply_rx,
                )
            })
        };

        if let Some((session_id, prev_seek_gen, seek_gen, prev_pos_bits, sent, reply_rx)) = seek_req
        {
            let cancel_seek_gen = || {
                if let Ok(mut player_lock) = self.player.lock()
                    && let Some(handle) =
                        player_lock.as_mut().filter(|h| h.session_id == session_id)
                    && handle
                        .cmd_tx
                        .push(MixerCommand::CancelSeek {
                            generation: seek_gen,
                        })
                        .is_err()
                {
                    let _ = handle.shared.seek_generation.compare_exchange(
                        seek_gen,
                        prev_seek_gen,
                        Ordering::AcqRel,
                        Ordering::Relaxed,
                    );
                    handle
                        .shared
                        .position_bits
                        .store(prev_pos_bits, Ordering::Release);
                }
            };

            if !sent {
                cancel_seek_gen();
                return Err("音频解码器已停止".to_string());
            }
            let seek_res = match reply_rx.recv_timeout(Duration::from_secs(3)) {
                Ok(res) => res,
                Err(_) => {
                    cancel_seek_gen();
                    return Err("音频跳转超时".to_string());
                }
            };
            let (consumer, output_start) = match seek_res {
                Ok(ok) => ok,
                Err(err) => {
                    cancel_seek_gen();
                    return Err(err);
                }
            };

            let mut player_lock = self.player.lock().unwrap();
            let Some(handle) = player_lock
                .as_mut()
                .filter(|handle| handle.session_id == session_id)
            else {
                return Ok(self.snapshot());
            };

            if handle.shared.seek_generation.load(Ordering::Acquire) == seek_gen {
                if handle
                    .cmd_tx
                    .push(MixerCommand::ReplaceCurrent {
                        consumer,
                        output_start,
                        clock: None,
                        generation: seek_gen,
                    })
                    .is_err()
                {
                    let _ = handle.shared.seek_generation.compare_exchange(
                        seek_gen,
                        prev_seek_gen,
                        Ordering::AcqRel,
                        Ordering::Relaxed,
                    );
                    handle
                        .shared
                        .position_bits
                        .store(prev_pos_bits, Ordering::Release);
                    return Err("混音命令队列已满，无法完成跳转".to_string());
                }
                handle
                    .shared
                    .position_bits
                    .store(output_start.to_bits(), Ordering::Release);
                handle.drop_incoming_clock();
                smtc::set_position(output_start as f32);
            }
        }

        let snapshot = self.snapshot();
        if let Some(app_handle) = self.app_handle.lock().ok().and_then(|h| h.clone()) {
            let _ = app_handle.emit("audio:state-changed", snapshot.clone());
        }
        Ok(snapshot)
    }

    pub fn set_automix_enabled(&self, enabled: bool) {
        let enabled = enabled && cfg!(all(target_os = "windows", target_arch = "x86_64"));
        let was_enabled = self.auto_mix_enabled.swap(enabled, Ordering::AcqRel);
        if let Ok(mut player_lock) = self.player.lock()
            && let Some(handle) = player_lock.as_mut()
        {
            handle.shared.auto_mix.store(enabled, Ordering::Relaxed);
            if was_enabled && !enabled && !handle.shared.mixing.load(Ordering::Relaxed) {
                if handle
                    .cmd_tx
                    .can_accept(MixerCommandKind::CancelUnstartedPlan {
                        has_continuation: true,
                    })
                {
                    let cont = handle.cancel_outgoing_plan();
                    if handle
                        .cmd_tx
                        .push(MixerCommand::CancelUnstartedPlan(cont))
                        .is_ok()
                    {
                        handle.drop_incoming_clock();
                    } else {
                        handle.shared.mix_missed.store(true, Ordering::Release);
                    }
                } else {
                    handle.shared.mix_missed.store(true, Ordering::Release);
                }
            }
        }
    }

    pub fn queue_next(
        &self,
        session_id: u64,
        token: String,
        path: Option<String>,
        metadata: Option<SongMetadata>,
    ) -> Result<bool, String> {
        let mut player_lock = self.player.lock().unwrap();
        let Some(handle) = player_lock.as_mut() else {
            return Ok(false);
        };
        if handle.session_id != session_id
            || handle.shared.ended.load(Ordering::Acquire)
            || handle.shared.mixing.load(Ordering::Relaxed)
        {
            return Ok(false);
        }

        let Some(next_path) = path.filter(|p| !p.is_empty()) else {
            if !handle.cmd_tx.can_accept(MixerCommandKind::CancelNext {
                has_continuation: true,
            }) {
                return Err("混音命令队列已满，无法取消下一曲".to_string());
            }
            let cont = handle.cancel_outgoing_plan();
            if handle.cmd_tx.push(MixerCommand::CancelNext(cont)).is_err() {
                return Err("混音命令队列已满，无法取消下一曲".to_string());
            }
            handle.next_deck = None;
            return Ok(true);
        };

        if handle
            .next_deck
            .as_ref()
            .is_some_and(|n| n.token.as_deref() == Some(token.as_str()) && n.path == next_path)
        {
            return Ok(true);
        }

        if !handle.cmd_tx.can_accept(MixerCommandKind::CancelNext {
            has_continuation: true,
        }) {
            return Err("混音命令队列已满，无法更新下一曲".to_string());
        }
        let cont = handle.cancel_outgoing_plan();
        if handle.cmd_tx.push(MixerCommand::CancelNext(cont)).is_err() {
            return Err("混音命令队列已满，无法更新下一曲".to_string());
        }
        handle.next_deck = None;

        let next_session = self.next_session_id.fetch_add(1, Ordering::Relaxed);
        let sample_rate = handle.shared.sample_rate;
        let (consumer, status, control_tx, join_handle) = spawn_deck_decoder(
            next_path.clone(),
            sample_rate,
            0.0,
            self.auto_mix_enabled.clone(),
            None,
        )?;

        let deck_audio = DeckAudioState::new(
            consumer,
            status.clone(),
            sample_rate,
            0.0,
            next_session,
            Some(token.clone()),
            next_path.clone(),
            metadata.clone(),
        );
        if handle
            .cmd_tx
            .push(MixerCommand::QueueNext(Box::new(deck_audio)))
            .is_err()
        {
            return Err("无法将下一曲加入混音队列".to_string());
        }

        handle.next_deck = Some(DeckHandle {
            session_id: next_session,
            token: Some(token),
            path: next_path,
            metadata,
            clock: None,
            status,
            control_tx,
            join_handle: Some(join_handle),
        });
        Ok(true)
    }

    pub fn set_automix_plan(
        &self,
        session_id: u64,
        token: String,
        plan: MixPlanInput,
    ) -> Result<bool, String> {
        if !self.auto_mix_enabled.load(Ordering::Acquire) {
            return Ok(false);
        }
        if !plan.duration.is_finite()
            || !plan.handover.is_finite()
            || !plan.announce.is_finite()
            || !plan.incoming_gain.is_finite()
            || plan.duration <= 0.0
            || plan.handover <= 0.0
            || plan.handover >= plan.duration
            || plan.announce <= 0.0
            || plan.announce >= plan.duration
            || plan.incoming_gain < 0.5
            || plan.incoming_gain > 2.0
        {
            return Err("Mix plan is outside track coverage".to_string());
        }

        let mut clock_a = MixClock::parse(plan.clock_a)?;
        let clock_b = MixClock::parse(plan.clock_b)?;
        clock_a.set_bands(plan.band_knots, plan.duration)?;
        clock_a.set_filters(plan.filter_knots, plan.duration)?;

        if clock_a.points.first().unwrap()[0].abs() > 1e-6
            || clock_b.points.first().unwrap()[0].abs() > 1e-6
            || (clock_a.points.first().unwrap()[1] - plan.a_start).abs() > 1e-6
            || (clock_b.points.first().unwrap()[1] - plan.b_entry).abs() > 1e-6
            || (clock_a.points.last().unwrap()[0] - plan.duration).abs() > 1e-6
            || (clock_b.points.last().unwrap()[0] - plan.duration).abs() > 1e-6
        {
            return Err("Mix plan is outside track coverage".to_string());
        }

        let (
            sample_rate,
            next_session,
            next_path,
            queued_status,
            seek_generation,
            dur_a,
            dur_b,
            pos_now,
        ) = {
            let player_lock = self.player.lock().unwrap();
            let Some(handle) = player_lock.as_ref() else {
                return Ok(false);
            };
            if handle.session_id != session_id
                || handle.shared.mixing.load(Ordering::Relaxed)
                || handle.shared.ended.load(Ordering::Acquire)
            {
                return Ok(false);
            }
            let Some(next) = handle.next_deck.as_ref() else {
                return Ok(false);
            };
            if next.token.as_deref() != Some(token.as_str())
                || handle
                    .current_deck
                    .clock
                    .as_ref()
                    .is_some_and(|c| c.outgoing)
                || !handle.cmd_tx.can_accept(MixerCommandKind::InstallMixPlan)
            {
                return Ok(false);
            }
            let dur_a = handle
                .metadata
                .as_ref()
                .map(|m| m.duration as f64)
                .filter(|&d| d > 0.0)
                .unwrap_or(f64::INFINITY);
            let dur_b = next
                .metadata
                .as_ref()
                .map(|m| m.duration as f64)
                .filter(|&d| d > 0.0)
                .unwrap_or(f64::INFINITY);
            (
                handle.shared.sample_rate,
                next.session_id,
                next.path.clone(),
                next.status.clone(),
                handle.shared.seek_generation.load(Ordering::Acquire),
                dur_a,
                dur_b,
                handle.shared.position() as f64,
            )
        };

        if clock_a.points.last().unwrap()[1] > dur_a + 1.5
            || clock_b.points.last().unwrap()[1] > dur_b + 1.5
        {
            return Err("Mix plan is outside track coverage".to_string());
        }
        if pos_now + 4.0 >= plan.a_start {
            return Ok(false);
        }

        // Keep the queued decoder at frame zero until the prepared mix can commit.
        let next_output_start = clock_b.output(plan.b_entry);
        let clock_b_arc = Arc::new(clock_b);
        let (next_consumer, next_status, control_tx, join_handle) = spawn_deck_decoder(
            next_path.clone(),
            sample_rate,
            plan.b_entry,
            self.auto_mix_enabled.clone(),
            Some(clock_b_arc.clone()),
        )?;
        let mut prepared = DeckHandle {
            session_id: next_session,
            token: Some(token.clone()),
            path: next_path,
            metadata: None,
            clock: Some(clock_b_arc.clone()),
            status: next_status.clone(),
            control_tx,
            join_handle: Some(join_handle),
        };

        let preroll_frames = (sample_rate as u64) / 2;
        {
            let mut guard = next_status.progress_mutex.lock().unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            while next_status.buffered_frames.load(Ordering::Relaxed) < preroll_frames
                && !next_status.eof.load(Ordering::Relaxed)
                && !next_status.failed.load(Ordering::Relaxed)
            {
                let rem = deadline.saturating_duration_since(Instant::now());
                if rem.is_zero() {
                    break;
                }
                let (g, _) = next_status.progress_cv.wait_timeout(guard, rem).unwrap();
                guard = g;
            }
        }

        let mut player_lock = self.player.lock().unwrap();
        let Some(handle) = player_lock.as_mut() else {
            return Ok(false);
        };
        if !self.auto_mix_enabled.load(Ordering::Acquire)
            || handle.session_id != session_id
            || handle.shared.active_session_id.load(Ordering::Acquire) != session_id
            || handle.shared.seek_generation.load(Ordering::Acquire) != seek_generation
            || !handle.next_deck.as_ref().is_some_and(|next| {
                Arc::ptr_eq(&next.status, &queued_status)
                    && next.session_id == next_session
                    && next.token.as_deref() == Some(token.as_str())
            })
            || next_status.failed.load(Ordering::Acquire)
            || handle.shared.mixing.load(Ordering::Relaxed)
            || handle.shared.ended.load(Ordering::Acquire)
            || handle
                .current_deck
                .clock
                .as_ref()
                .is_some_and(|c| c.outgoing)
            || handle.shared.position() as f64 + 3.0 >= plan.a_start
            || next_status.buffered_frames.load(Ordering::Relaxed) < preroll_frames
        {
            return Ok(false);
        }

        let origin = handle
            .current_deck
            .clock
            .as_ref()
            .map(|c| c.output(plan.a_start))
            .unwrap_or(plan.a_start);
        for pt in &mut clock_a.points {
            pt[0] += origin;
        }
        clock_a.outgoing = true;
        clock_a.handover = plan.handover;
        clock_a.announce = plan.announce;
        clock_a.lead_beat = plan.lead_beat;
        clock_a.lead_body = plan.lead_body;
        let clock_a_arc = Arc::new(clock_a);

        handle.try_install_mix_plan(
            clock_a_arc,
            plan.incoming_gain as f32,
            next_consumer,
            next_status,
            clock_b_arc,
            next_output_start,
        )?;
        prepared.metadata = handle
            .next_deck
            .as_mut()
            .and_then(|next| next.metadata.take());
        handle.next_deck = Some(prepared);

        Ok(true)
    }

    pub fn confirm_advance(&self, session_id: u64, token: String) -> bool {
        let player_lock = self.player.lock().unwrap();
        let Some(handle) = player_lock.as_ref() else {
            return false;
        };
        handle.session_id == session_id && handle.token.as_deref() == Some(token.as_str())
    }

    pub fn set_volume(&self, volume: f32) {
        let clamped = volume.clamp(0.0, 1.0);
        *self.volume.lock().unwrap() = clamped;
        if let Some(handle) = self.player.lock().unwrap().as_ref() {
            handle.player.set_volume(clamped);
        }
    }

    pub fn list_outputs(&self) -> Result<Vec<AudioOutputInfo>, String> {
        let host = cpal::default_host();
        let default_id = host
            .default_output_device()
            .as_ref()
            .and_then(Self::device_id);
        let active = self.active_device_name.lock().ok().and_then(|g| g.clone());
        let devices = host
            .output_devices()
            .map_err(|e| format!("Failed to enumerate output devices: {}", e))?;
        let mut out: Vec<AudioOutputInfo> = Vec::new();
        for device in devices {
            let Some(id) = Self::device_id(&device) else {
                continue;
            };
            let Some(name) = Self::device_display_name(&device) else {
                continue;
            };
            out.push(AudioOutputInfo {
                is_system_default: default_id.as_deref() == Some(id.as_str()),
                is_active: active.as_deref() == Some(name.as_str()),
                id,
                name,
            });
        }
        Ok(out)
    }

    pub fn get_output_state(&self) -> AudioOutputState {
        let preference = match self.output_preference.lock().unwrap().clone() {
            OutputPreference::SystemDefault => None,
            OutputPreference::Pinned(name) => Some(name),
        };
        let active_device = self.active_device_name.lock().ok().and_then(|g| g.clone());
        AudioOutputState {
            preference,
            active_device,
        }
    }

    pub fn set_output_preference(&self, device: Option<String>) -> Result<(), String> {
        // Resolve the persisted/user-facing value before applying it. Output stream
        // recovery remains lock-free because WASAPI device calls may block during hot-plug.
        let previous_preference = self.output_preference.lock().unwrap().clone();
        {
            let mut lock = self.output_preference.lock().unwrap();
            *lock = match device {
                Some(value) if !value.is_empty() => {
                    // Preserve a stable endpoint ID even while that device is unplugged.
                    // Older name-based preferences are migrated whenever the device is present.
                    let id = Self::resolve_output_device_id(&value).unwrap_or(value);
                    OutputPreference::Pinned(id)
                }
                _ => OutputPreference::SystemDefault,
            };
        }

        if let Err(error) = self.swap_output_now() {
            *self.output_preference.lock().unwrap() = previous_preference;
            return Err(error);
        }
        Ok(())
    }

    fn swap_output_now(&self) -> Result<(), String> {
        let snapshot = {
            let player_lock = self.player.lock().unwrap();
            player_lock.as_ref().map(|h| {
                (
                    h.path.clone(),
                    h.metadata.clone(),
                    h.shared.position(),
                    h.monitor_stop.clone(),
                    h.session_id,
                )
            })
        };

        let Some((path, metadata, position, monitor_stop, session_id)) = snapshot else {
            // Nothing playing right now; preference will apply on next play_file.
            if let Some(app_handle) = self.app_handle.lock().ok().and_then(|h| h.clone()) {
                Self::emit_output_changed(&app_handle, &self.active_device_name);
            }
            return Ok(());
        };

        let app_handle = self
            .app_handle
            .lock()
            .ok()
            .and_then(|h| h.clone())
            .ok_or_else(|| "No app handle available".to_string())?;

        Self::recover_output_device(
            self.player.clone(),
            self.volume.clone(),
            self.output_preference.clone(),
            self.active_device_name.clone(),
            self.reactive_background_enabled.clone(),
            self.low_frequency_level.clone(),
            self.auto_mix_enabled.clone(),
            app_handle,
            monitor_stop,
            path,
            metadata,
            position,
            session_id,
        )
    }

    pub fn get_snapshot(&self) -> PlaybackSnapshot {
        self.snapshot()
    }

    pub fn get_position(&self) -> Result<f32, String> {
        if let Some(handle) = self.player.lock().unwrap().as_ref() {
            let position = handle.shared.position();
            smtc::set_position(position);
            return Ok(position);
        }
        Ok(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn superseded_load_is_rejected_before_opening_the_source() {
        let state = AudioState::new();
        let old = state.begin_load_request();
        let current = state.begin_load_request();
        assert!(state.check_load_request(Some(old)).is_err());
        assert!(state.check_load_request(Some(current)).is_ok());
        assert_eq!(
            state
                .load_file("missing.flac".into(), None, Some(old))
                .err()
                .as_deref(),
            Some("音频加载请求已被替代")
        );
        assert!(state.get_snapshot().path.is_none());
    }

    #[test]
    fn output_recovery_stops_after_four_failures_until_devices_change() {
        let mut recovery = OutputRecovery::default();
        let topology = (Some("speaker".into()), vec!["speaker".into()]);
        let start = Instant::now();
        let mut now = start;
        for attempt in 0..4 {
            assert!(recovery.ready(topology.clone(), now));
            assert_eq!(recovery.failed(now), attempt == 3);
            assert!(!recovery.ready(topology.clone(), now));
            now += Duration::from_secs(3);
        }
        assert!(!recovery.ready(topology.clone(), start + Duration::from_secs(3600)));
        assert!(recovery.ready((None, vec![]), now));
        assert!(recovery.ready(topology, now));
    }

    #[test]
    fn output_recovery_waits_between_attempts_and_rearms_on_default_change() {
        let mut recovery = OutputRecovery::default();
        let topology = (
            Some("speaker".into()),
            vec!["headphone".into(), "speaker".into()],
        );
        let start = Instant::now();
        assert!(recovery.ready(topology.clone(), start));
        recovery.failed(start);
        assert!(!recovery.ready(topology.clone(), start + Duration::from_millis(249)));
        assert!(recovery.ready(topology.clone(), start + Duration::from_millis(250)));
        recovery.failed(start + Duration::from_millis(250));
        assert!(!recovery.ready(topology.clone(), start + Duration::from_millis(999)));
        assert!(recovery.ready(topology.clone(), start + Duration::from_millis(1000)));
        recovery.failed(start + Duration::from_millis(1000));
        assert!(!recovery.ready(topology.clone(), start + Duration::from_millis(2999)));
        assert!(recovery.ready(topology.clone(), start + Duration::from_millis(3000)));
        recovery.failed(start + Duration::from_millis(3000));
        assert!(recovery.ready(
            (Some("headphone".into()), topology.1),
            start + Duration::from_millis(3001)
        ));
    }
    #[test]
    fn missing_audio_file_returns_code_without_loading_playback() {
        let state = AudioState::new();
        let path = std::env::temp_dir()
            .join(format!("simple-player-missing-{}", std::process::id()))
            .join("missing.mp3")
            .to_string_lossy()
            .into_owned();

        assert_eq!(
            state.play_file(path.clone(), None).err().as_deref(),
            Some("AUDIO_FILE_NOT_FOUND")
        );
        assert_eq!(
            state.load_file(path, None, None).err().as_deref(),
            Some("AUDIO_FILE_NOT_FOUND")
        );
        assert!(matches!(state.get_snapshot().status, PlaybackStatus::Idle));
    }

    #[test]
    fn install_mix_plan_push_failure_preserves_clock_and_decoder_state() {
        let rate = 48_000_u32;
        let (cmd_tx, _cmd_rx) = mixer_command_channel(1);
        let (_p0, c0) = rtrb::RingBuffer::<f32>::new(64);
        cmd_tx
            .push(MixerCommand::ReplaceCurrent {
                consumer: c0,
                output_start: 0.0,
                clock: None,
                generation: 1,
            })
            .unwrap();

        let (cur_tx, cur_rx) = mpsc::channel();
        let (next_tx, _next_rx) = mpsc::channel();
        let sink = rodio::DeviceSinkBuilder::open_default_sink();
        let Ok(stream) = sink else {
            // Skip if no audio output device exists on CI runner; queue-full rollback is still
            // verified by rejected_install_keeps_original_next_buffer_readable.
            return;
        };
        let player = Arc::new(Player::connect_new(stream.mixer()));
        let shared = Arc::new(MixerSharedState::new(
            rate,
            1,
            "a.flac".into(),
            None,
            0.0,
            true,
        ));
        let mut handle = PlaybackHandle {
            _stream: stream,
            output_device_id: None,
            player,
            monitor_stop: Arc::new(AtomicBool::new(false)),
            stream_error: Arc::new(AtomicBool::new(false)),
            path: "a.flac".into(),
            metadata: None,
            session_id: 1,
            token: None,
            shared,
            cmd_tx,
            current_deck: DeckHandle {
                session_id: 1,
                token: None,
                path: "a.flac".into(),
                metadata: None,
                clock: None,
                status: Arc::new(super::super::mixer::DeckStatus::new()),
                control_tx: cur_tx,
                join_handle: None,
            },
            next_deck: Some(DeckHandle {
                session_id: 2,
                token: Some("tok-b".into()),
                path: "b.flac".into(),
                metadata: None,
                clock: None,
                status: Arc::new(super::super::mixer::DeckStatus::new()),
                control_tx: next_tx,
                join_handle: None,
            }),
            retiring_deck: None,
        };

        let (_p1, next_consumer) = rtrb::RingBuffer::<f32>::new(64);
        let clock_a = Arc::new(MixClock::parse(vec![[0.0, 0.0], [1.0, 1.0]]).unwrap());
        let clock_b = Arc::new(MixClock::parse(vec![[0.0, 0.0], [1.0, 1.0]]).unwrap());
        let err = handle
            .try_install_mix_plan(
                clock_a,
                1.0,
                next_consumer,
                Arc::new(super::super::mixer::DeckStatus::new()),
                clock_b,
                0.0,
            )
            .unwrap_err();
        assert!(err.contains("混音命令队列已满"));
        assert!(handle.current_deck.clock.is_none());
        assert!(handle.next_deck.as_ref().unwrap().clock.is_none());
        assert!(cur_rx.try_recv().is_err());
    }
}
