use std::collections::VecDeque;
use std::fs::File;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rodio::{ChannelCount, Decoder, SampleRate, Source, source::SeekError};
use rtrb::{Consumer, Producer, RingBuffer};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

use super::mix_clock::MixClock;
use super::mix_dsp::{MixBands, OutputLimiter, SweepFilter, mix_gains};
use super::reactive::AnalysisInput;
use super::tempo::TempoProcessor;
use crate::modules::library::SongMetadata;

const RING_SECONDS: usize = 4;

#[derive(Clone)]
pub struct AdvancePayload {
    pub session_id: u64,
    pub previous_session: u64,
    pub token: String,
    pub path: String,
    pub metadata: Option<SongMetadata>,
}

pub struct MixerSharedState {
    pub sample_rate: u32,
    pub auto_mix: AtomicBool,
    pub active_session_id: AtomicU64,
    pub position_bits: AtomicU64,
    pub playback_rate_bits: AtomicU64,
    pub seek_generation: AtomicU64,
    pub mixing: AtomicBool,
    pub ended: AtomicBool,
    pub state_changed_pending: AtomicBool,
    pub advance_triggered: AtomicBool,
    pub mix_missed: AtomicBool,
    #[allow(dead_code)]
    pub active_path: Mutex<Option<String>>,
    #[allow(dead_code)]
    pub active_metadata: Mutex<Option<SongMetadata>>,
    pub pending_advance: Mutex<Option<AdvancePayload>>,
}

impl MixerSharedState {
    pub fn new(
        sample_rate: u32,
        session_id: u64,
        path: String,
        metadata: Option<SongMetadata>,
        position: f32,
        auto_mix: bool,
    ) -> Self {
        Self {
            sample_rate,
            auto_mix: AtomicBool::new(auto_mix),
            active_session_id: AtomicU64::new(session_id),
            position_bits: AtomicU64::new((position.max(0.0) as f64).to_bits()),
            playback_rate_bits: AtomicU64::new(1.0_f64.to_bits()),
            seek_generation: AtomicU64::new(0),
            mixing: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            state_changed_pending: AtomicBool::new(false),
            advance_triggered: AtomicBool::new(false),
            mix_missed: AtomicBool::new(false),
            active_path: Mutex::new(Some(path)),
            active_metadata: Mutex::new(metadata),
            pending_advance: Mutex::new(None),
        }
    }

    pub fn position(&self) -> f32 {
        f64::from_bits(self.position_bits.load(Ordering::Relaxed)).max(0.0) as f32
    }

    pub fn playback_rate(&self) -> f64 {
        let rate = f64::from_bits(self.playback_rate_bits.load(Ordering::Relaxed));
        if rate.is_finite() && rate > 0.0 {
            rate
        } else {
            1.0
        }
    }
}

pub struct DeckStatus {
    pub eof: AtomicBool,
    pub failed: AtomicBool,
    pub end_frame: AtomicU64,
    pub source_end_frame: AtomicU64,
    pub progress_mutex: Mutex<()>,
    pub progress_cv: Condvar,
    pub buffered_frames: AtomicU64,
}

impl DeckStatus {
    pub fn new() -> Self {
        Self {
            eof: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            end_frame: AtomicU64::new(0),
            source_end_frame: AtomicU64::new(0),
            progress_mutex: Mutex::new(()),
            progress_cv: Condvar::new(),
            buffered_frames: AtomicU64::new(0),
        }
    }

    fn notify(&self) {
        let _guard = self.progress_mutex.lock().unwrap();
        self.progress_cv.notify_all();
    }
}

pub enum DecoderControl {
    Seek {
        position: f64,
        clock: Option<Arc<MixClock>>,
        reply: mpsc::Sender<Result<(Consumer<f32>, f64), String>>,
    },
    SetClock(Arc<MixClock>),
    CancelMixPlan {
        reply: mpsc::Sender<Option<Arc<MixClock>>>,
    },
    Stop,
}

pub struct DeckHandle {
    #[allow(dead_code)]
    pub session_id: u64,
    pub token: Option<String>,
    pub path: String,
    pub metadata: Option<SongMetadata>,
    pub clock: Option<Arc<MixClock>>,
    pub status: Arc<DeckStatus>,
    pub control_tx: mpsc::Sender<DecoderControl>,
    pub join_handle: Option<JoinHandle<()>>,
}

impl DeckHandle {
    pub fn stop(&mut self) {
        let _ = self.control_tx.send(DecoderControl::Stop);
        if let Some(handle) = self.join_handle.take() {
            thread::Builder::new()
                .name("deck_decoder_join".to_string())
                .spawn(move || {
                    let _ = handle.join();
                })
                .ok();
        }
    }
}

impl Drop for DeckHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn spawn_deck_decoder(
    path: String,
    target_rate: u32,
    start_position: f64,
    auto_mix: Arc<AtomicBool>,
    initial_clock: Option<Arc<MixClock>>,
) -> Result<
    (
        Consumer<f32>,
        Arc<DeckStatus>,
        mpsc::Sender<DecoderControl>,
        JoinHandle<()>,
    ),
    String,
> {
    let file = File::open(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "AUDIO_FILE_NOT_FOUND".to_string()
        } else {
            format!("Failed to open audio file: {e}")
        }
    })?;
    let mut decoder =
        Decoder::try_from(file).map_err(|e| format!("Failed to decode audio file: {e}"))?;
    if start_position > 0.0
        && let Err(err) = decoder.try_seek(Duration::from_secs_f64(start_position.max(0.0)))
    {
        return Err(format!("Failed to seek audio: {err}"));
    }

    let capacity_samples = (target_rate as usize) * 2 * RING_SECONDS;
    let (mut producer, consumer) = RingBuffer::<f32>::new(capacity_samples);
    let status = Arc::new(DeckStatus::new());
    if let Some(dur) = decoder.total_duration() {
        let frames = (dur.as_secs_f64() * (target_rate as f64)).round() as u64;
        status.source_end_frame.store(frames, Ordering::Relaxed);
        status.end_frame.store(frames, Ordering::Relaxed);
    }

    let (control_tx, control_rx) = mpsc::channel::<DecoderControl>();
    let status_clone = status.clone();

    let join_handle = thread::Builder::new()
        .name("deck_decoder".to_string())
        .spawn(move || {
            run_decoder_loop(
                path,
                decoder,
                target_rate,
                start_position.max(0.0),
                auto_mix,
                initial_clock,
                &mut producer,
                status_clone,
                control_rx,
            );
        })
        .map_err(|e| format!("Failed to spawn decoder thread: {e}"))?;

    Ok((consumer, status, control_tx, join_handle))
}

#[allow(clippy::too_many_arguments)]
fn handle_decoder_seek(
    path: &str,
    target_rate: u32,
    position: f64,
    new_clock: Option<Arc<MixClock>>,
    reply: mpsc::Sender<Result<(Consumer<f32>, f64), String>>,
    decoder: &mut Decoder<std::io::BufReader<File>>,
    src_rate: &mut u32,
    src_channels: &mut usize,
    channel_buf: &mut Vec<f32>,
    resampler: &mut Option<Fft<f32>>,
    resample_state: &mut ResampleState,
    resample_pending: &mut Vec<f32>,
    tempo: &mut Option<TempoProcessor>,
    clock: &mut Option<Arc<MixClock>>,
    source_pos: &mut f64,
    written_frames: &mut u64,
    status: &Arc<DeckStatus>,
    owned_producer: &mut Option<Producer<f32>>,
) {
    let target = position.max(0.0);
    let seek_res = File::open(path)
        .map_err(|e| format!("Failed to open audio file: {e}"))
        .and_then(|f| Decoder::try_from(f).map_err(|e| format!("Failed to decode audio file: {e}")))
        .and_then(|mut new_dec| {
            if target > 0.0 {
                new_dec
                    .try_seek(Duration::from_secs_f64(target))
                    .map_err(|err| format!("Failed to seek audio: {err}"))?;
            }
            Ok(new_dec)
        });

    match seek_res {
        Ok(new_dec) => {
            *decoder = new_dec;
            *src_rate = decoder.sample_rate().get();
            *src_channels = decoder.channels().get() as usize;
            channel_buf.resize((*src_channels).max(1), 0.0);
            *resampler = create_resampler(*src_rate, target_rate);
            *resample_state = ResampleState::new(resampler.as_ref());
            resample_pending.clear();
            *tempo = None;
            *clock = new_clock;
            *source_pos = target;
            let out_start = clock.as_ref().map(|c| c.output(target)).unwrap_or(target);
            *written_frames = (out_start * (target_rate as f64)).round() as u64;
            status.eof.store(false, Ordering::Relaxed);
            status.failed.store(false, Ordering::Relaxed);
            status.buffered_frames.store(0, Ordering::Relaxed);
            let cap = (target_rate as usize) * 2 * RING_SECONDS;
            let (new_prod, new_cons) = RingBuffer::<f32>::new(cap);
            *owned_producer = Some(new_prod);
            let _ = reply.send(Ok((new_cons, out_start)));
        }
        Err(err) => {
            let _ = reply.send(Err(err));
        }
    }
}

fn apply_decoder_clock(
    new_clock: Arc<MixClock>,
    target_rate: u32,
    clock: &mut Option<Arc<MixClock>>,
    status: &Arc<DeckStatus>,
) {
    let source_end = status.source_end_frame.load(Ordering::Relaxed);
    if !status.eof.load(Ordering::Relaxed) && source_end > 0 {
        let out_end = (new_clock.output((source_end as f64) / (target_rate as f64))
            * (target_rate as f64))
            .round() as u64;
        status.end_frame.store(out_end, Ordering::Relaxed);
    }
    *clock = Some(new_clock);
}

fn cancel_decoder_mix_plan(
    target_rate: u32,
    source_pos: f64,
    clock: &mut Option<Arc<MixClock>>,
    status: &Arc<DeckStatus>,
) -> Option<Arc<MixClock>> {
    let current = clock.as_ref()?;
    if !current.outgoing {
        return None;
    }
    let boundary = current.output(source_pos);
    let mut points: Vec<[f64; 2]> = current
        .points
        .iter()
        .copied()
        .filter(|p| p[0] < boundary)
        .collect();
    points.push([boundary, source_pos]);
    points.push([boundary + 1.0, source_pos + 1.0]);
    let continuation = Arc::new(MixClock {
        points,
        stretch_end: source_pos,
        outgoing: false,
        handover: 0.0,
        incoming_gain: 1.0,
        announce: 0.0,
        lead_beat: false,
        lead_body: false,
        band_knots: Vec::new(),
        filter_knots: Vec::new(),
    });
    let source_end = status.source_end_frame.load(Ordering::Relaxed);
    if !status.eof.load(Ordering::Relaxed) && source_end > 0 {
        let out_end = (continuation.output((source_end as f64) / (target_rate as f64))
            * (target_rate as f64))
            .round() as u64;
        status.end_frame.store(out_end, Ordering::Relaxed);
    }
    *clock = Some(continuation.clone());
    Some(continuation)
}

#[allow(clippy::too_many_arguments)]
fn run_decoder_loop(
    path: String,
    mut decoder: Decoder<std::io::BufReader<File>>,
    target_rate: u32,
    mut source_pos: f64,
    auto_mix: Arc<AtomicBool>,
    mut clock: Option<Arc<MixClock>>,
    producer: &mut Producer<f32>,
    status: Arc<DeckStatus>,
    control_rx: mpsc::Receiver<DecoderControl>,
) {
    let mut owned_producer: Option<Producer<f32>> = None;
    let mut src_rate = decoder.sample_rate().get();
    let mut src_channels = decoder.channels().get() as usize;
    let mut resampler = create_resampler(src_rate, target_rate);
    let mut resample_state = ResampleState::new(resampler.as_ref());
    let mut resample_pending: Vec<f32> = Vec::new();
    let mut tempo: Option<TempoProcessor> = None;
    let mut written_frames = clock
        .as_ref()
        .map(|c| (c.output(source_pos) * (target_rate as f64)).round() as u64)
        .unwrap_or_else(|| (source_pos * (target_rate as f64)).round() as u64);

    let chunk_frames = 1024_usize;
    let mut raw_stereo = Vec::with_capacity(chunk_frames * 2);
    let mut resampled = Vec::with_capacity(chunk_frames * 4);
    let mut channel_buf = vec![0.0_f32; src_channels.max(1)];

    'decode: loop {
        while let Ok(cmd) = control_rx.try_recv() {
            match cmd {
                DecoderControl::Stop => return,
                DecoderControl::SetClock(new_clock) => {
                    apply_decoder_clock(new_clock, target_rate, &mut clock, &status);
                }
                DecoderControl::CancelMixPlan { reply } => {
                    let cont =
                        cancel_decoder_mix_plan(target_rate, source_pos, &mut clock, &status);
                    let _ = reply.send(cont);
                }
                DecoderControl::Seek {
                    position,
                    clock: new_clock,
                    reply,
                } => {
                    handle_decoder_seek(
                        &path,
                        target_rate,
                        position,
                        new_clock,
                        reply,
                        &mut decoder,
                        &mut src_rate,
                        &mut src_channels,
                        &mut channel_buf,
                        &mut resampler,
                        &mut resample_state,
                        &mut resample_pending,
                        &mut tempo,
                        &mut clock,
                        &mut source_pos,
                        &mut written_frames,
                        &status,
                        &mut owned_producer,
                    );
                }
            }
        }

        raw_stereo.clear();
        let mut eof_hit = false;
        for _ in 0..chunk_frames {
            let mut got_frame = true;
            for ch in &mut channel_buf[..src_channels] {
                if let Some(sample) = decoder.next() {
                    *ch = sample;
                } else {
                    got_frame = false;
                    break;
                }
            }
            if !got_frame {
                eof_hit = true;
                break;
            }
            let left = channel_buf[0];
            let right = if src_channels > 1 {
                channel_buf[1]
            } else {
                left
            };
            raw_stereo.push(left);
            raw_stereo.push(right);
        }

        resampled.clear();
        if let Some(resamp) = resampler.as_mut() {
            resample_streaming(
                resamp,
                &raw_stereo,
                &mut resample_pending,
                &mut resample_state,
                &mut resampled,
                eof_hit,
            );
        } else if !raw_stereo.is_empty() {
            resampled.extend_from_slice(&raw_stereo);
        }

        let mut to_write: Vec<f32> = Vec::new();
        if tempo.is_none() && (auto_mix.load(Ordering::Relaxed) || clock.is_some()) {
            tempo = Some(TempoProcessor::new(target_rate));
        }

        if tempo.is_some() {
            if eof_hit {
                tempo.as_mut().unwrap().finish();
            }
            let step_samples = (target_rate as usize / 100).max(1) * 2;
            let mut offset = 0;
            while offset < resampled.len() {
                let end = (offset + step_samples).min(resampled.len());
                let input = &resampled[offset..end];
                let mut drop_tempo = false;
                let should_return = tempo.as_ref().is_some_and(|tp| {
                    tp.stretched() && clock.as_ref().is_none_or(|c| source_pos >= c.stretch_end)
                });
                if should_return {
                    let remaining_frames = clock.as_ref().map(|c| {
                        let join_frame =
                            (c.output(source_pos) * (target_rate as f64)).round() as u64;
                        let produced = written_frames + (to_write.len() / 2) as u64;
                        join_frame.saturating_sub(produced) as usize
                    });
                    let taken = tempo.take().unwrap();
                    to_write.extend(taken.return_to_native(input, remaining_frames));
                    drop_tempo = true;
                } else {
                    let tp = tempo.as_mut().unwrap();
                    let speed = clock.as_ref().map(|c| c.rate(source_pos)).unwrap_or(1.0);
                    tp.push(input, speed);
                    to_write.extend(tp.pull());
                }
                source_pos += ((input.len() / 2) as f64) / (target_rate as f64);
                offset = end;
                if drop_tempo {
                    if offset < resampled.len() {
                        let rest = &resampled[offset..];
                        to_write.extend_from_slice(rest);
                        source_pos += ((rest.len() / 2) as f64) / (target_rate as f64);
                    }
                    break;
                }
            }
            if eof_hit && let Some(tp) = tempo.as_mut() {
                to_write.extend(tp.pull());
            }
        } else {
            source_pos += ((resampled.len() / 2) as f64) / (target_rate as f64);
            to_write.extend_from_slice(&resampled);
        }

        let mut written_offset = 0;
        while written_offset < to_write.len() {
            let active_prod = owned_producer.as_mut().unwrap_or(producer);
            let slots = active_prod.slots();
            let avail = slots - (slots % 2);
            if avail == 0 {
                if let Ok(cmd) = control_rx.recv_timeout(Duration::from_millis(5)) {
                    match cmd {
                        DecoderControl::Stop => return,
                        DecoderControl::SetClock(new_clock) => {
                            apply_decoder_clock(new_clock, target_rate, &mut clock, &status);
                        }
                        DecoderControl::CancelMixPlan { reply } => {
                            let cont = cancel_decoder_mix_plan(
                                target_rate,
                                source_pos,
                                &mut clock,
                                &status,
                            );
                            let _ = reply.send(cont);
                        }
                        DecoderControl::Seek {
                            position,
                            clock: new_clock,
                            reply,
                        } => {
                            handle_decoder_seek(
                                &path,
                                target_rate,
                                position,
                                new_clock,
                                reply,
                                &mut decoder,
                                &mut src_rate,
                                &mut src_channels,
                                &mut channel_buf,
                                &mut resampler,
                                &mut resample_state,
                                &mut resample_pending,
                                &mut tempo,
                                &mut clock,
                                &mut source_pos,
                                &mut written_frames,
                                &status,
                                &mut owned_producer,
                            );
                            continue 'decode;
                        }
                    }
                }
                continue;
            }
            let count = avail.min(to_write.len() - written_offset);
            let wrote = if let Ok(mut chunk) = active_prod.write_chunk(count) {
                let (first, second) = chunk.as_mut_slices();
                let split = first.len();
                first.copy_from_slice(&to_write[written_offset..written_offset + split]);
                second.copy_from_slice(&to_write[written_offset + split..written_offset + count]);
                chunk.commit(count);
                true
            } else {
                false
            };
            if wrote {
                written_frames += (count / 2) as u64;
                written_offset += count;
                status.buffered_frames.store(
                    (active_prod.buffer().capacity() - active_prod.slots()) as u64 / 2,
                    Ordering::Relaxed,
                );
                status.notify();
            }
        }

        if eof_hit {
            status.end_frame.store(written_frames, Ordering::Relaxed);
            status.eof.store(true, Ordering::Relaxed);
            status.notify();
            while let Ok(cmd) = control_rx.recv() {
                match cmd {
                    DecoderControl::Stop => return,
                    DecoderControl::SetClock(new_clock) => {
                        apply_decoder_clock(new_clock, target_rate, &mut clock, &status);
                    }
                    DecoderControl::CancelMixPlan { reply } => {
                        let cont =
                            cancel_decoder_mix_plan(target_rate, source_pos, &mut clock, &status);
                        let _ = reply.send(cont);
                    }
                    DecoderControl::Seek {
                        position,
                        clock: new_clock,
                        reply,
                    } => {
                        handle_decoder_seek(
                            &path,
                            target_rate,
                            position,
                            new_clock,
                            reply,
                            &mut decoder,
                            &mut src_rate,
                            &mut src_channels,
                            &mut channel_buf,
                            &mut resampler,
                            &mut resample_state,
                            &mut resample_pending,
                            &mut tempo,
                            &mut clock,
                            &mut source_pos,
                            &mut written_frames,
                            &status,
                            &mut owned_producer,
                        );
                        continue 'decode;
                    }
                }
            }
            return;
        }
    }
}

fn create_resampler(src_rate: u32, target_rate: u32) -> Option<Fft<f32>> {
    if src_rate == target_rate || src_rate == 0 || target_rate == 0 {
        return None;
    }
    Fft::<f32>::new(
        src_rate as usize,
        target_rate as usize,
        1024,
        2,
        FixedSync::Input,
    )
    .ok()
}

struct ResampleState {
    discard_frames: usize,
    in_frames: usize,
    out_frames: usize,
}

impl ResampleState {
    fn new(resampler: Option<&Fft<f32>>) -> Self {
        Self {
            discard_frames: resampler.map_or(0, |r| r.output_delay()),
            in_frames: 0,
            out_frames: 0,
        }
    }
}

fn resample_streaming(
    resampler: &mut Fft<f32>,
    input: &[f32],
    pending: &mut Vec<f32>,
    state: &mut ResampleState,
    output: &mut Vec<f32>,
    eof: bool,
) {
    state.in_frames += input.len() / 2;
    pending.extend_from_slice(input);
    let mut out_buf = vec![0.0_f32; resampler.output_frames_max() * 2];

    let emit_chunk = |out_slice: &[f32], state: &mut ResampleState, out: &mut Vec<f32>| {
        let frames = out_slice.len() / 2;
        if state.discard_frames >= frames {
            state.discard_frames -= frames;
        } else {
            let kept = &out_slice[(state.discard_frames * 2)..];
            out.extend_from_slice(kept);
            state.out_frames += kept.len() / 2;
            state.discard_frames = 0;
        }
    };

    loop {
        let needed_frames = resampler.input_frames_next();
        let needed_samples = needed_frames * 2;
        if pending.len() < needed_samples {
            break;
        }
        if let (Ok(in_ad), Ok(mut out_ad)) = (
            InterleavedSlice::new(&pending[..needed_samples], 2, needed_frames),
            InterleavedSlice::new_mut(&mut out_buf, 2, resampler.output_frames_max()),
        ) && let Ok((_in_used, out_frames)) =
            resampler.process_into_buffer(&in_ad, &mut out_ad, None)
        {
            emit_chunk(&out_buf[..out_frames * 2], state, output);
        }
        pending.drain(..needed_samples);
    }

    if eof {
        let total_expected =
            ((state.in_frames as f64) * resampler.resample_ratio()).round() as usize;
        let expected_tail = total_expected.saturating_sub(state.out_frames);
        let start_len = output.len();
        while state.out_frames < total_expected {
            let needed_frames = resampler.input_frames_next();
            let needed_samples = needed_frames * 2;
            if pending.len() < needed_samples {
                pending.resize(needed_samples, 0.0);
            }
            if let (Ok(in_ad), Ok(mut out_ad)) = (
                InterleavedSlice::new(&pending[..needed_samples], 2, needed_frames),
                InterleavedSlice::new_mut(&mut out_buf, 2, resampler.output_frames_max()),
            ) && let Ok((_in_used, out_frames)) =
                resampler.process_into_buffer(&in_ad, &mut out_ad, None)
            {
                emit_chunk(&out_buf[..out_frames * 2], state, output);
            } else {
                break;
            }
            pending.drain(..needed_samples);
        }
        output.truncate(start_len + expected_tail * 2);
        state.out_frames = state.out_frames.min(total_expected);
        pending.clear();
    }
}

pub struct DeckAudioState {
    pub consumer: Consumer<f32>,
    pub status: Arc<DeckStatus>,
    pub clock: Option<Arc<MixClock>>,
    pub output_start: f64,
    pub frames_read: u64,
    pub fade_total: u32,
    pub fade_done: u32,
    pub fade_out_gain: f32,
    pub fade_in_gain: f32,
    pub recovery_gain: f32,
    pub normal_gain: f32,
    pub mix_level: f32,
    pub mix_exit_gain: f32,
    pub band_wet: f32,
    pub bands: MixBands,
    pub incoming_bands: Option<([f64; 3], bool)>,
    pub sweep_low: SweepFilter,
    pub sweep_high: SweepFilter,
    pub announced: bool,
    pub session_id: u64,
    pub token: Option<String>,
    pub path: String,
    pub metadata: Option<SongMetadata>,
}

impl DeckAudioState {
    pub fn new(
        consumer: Consumer<f32>,
        status: Arc<DeckStatus>,
        sample_rate: u32,
        output_start: f64,
        session_id: u64,
        token: Option<String>,
        path: String,
        metadata: Option<SongMetadata>,
    ) -> Self {
        let mut bands = MixBands::default();
        bands.configure(sample_rate);
        Self {
            consumer,
            status,
            clock: None,
            output_start,
            frames_read: 0,
            fade_total: 0,
            fade_done: 0,
            fade_out_gain: 1.0,
            fade_in_gain: 0.0,
            recovery_gain: 1.0,
            normal_gain: 1.0,
            mix_level: 1.0,
            mix_exit_gain: 1.0,
            band_wet: 0.0,
            bands,
            incoming_bands: None,
            sweep_low: SweepFilter::new(false),
            sweep_high: SweepFilter::new(true),
            announced: false,
            session_id,
            token,
            path,
            metadata,
        }
    }

    fn current_source_position(&self, sample_rate: u32) -> f64 {
        let out_time = self.output_start + (self.frames_read as f64) / (sample_rate as f64);
        match &self.clock {
            Some(c) => c.source(out_time),
            None => out_time,
        }
    }
}

pub const MIXER_COMMAND_CAPACITY: usize = 16;

pub enum MixerCommand {
    QueueNext(Box<DeckAudioState>),
    CancelNext(Option<Arc<MixClock>>),
    ResetNext {
        status: Arc<DeckStatus>,
        consumer: Consumer<f32>,
        output_start: f64,
    },
    InstallMixPlan {
        clock_a: Arc<MixClock>,
        incoming_gain: f32,
        next_consumer: Consumer<f32>,
        next_status: Arc<DeckStatus>,
        next_clock: Arc<MixClock>,
        next_output_start: f64,
    },
    ReplaceCurrent {
        consumer: Consumer<f32>,
        output_start: f64,
        clock: Option<Arc<MixClock>>,
        generation: u64,
    },
    CancelSeek {
        generation: u64,
    },
    CancelUnstartedPlan(Option<Arc<MixClock>>),
}

impl std::fmt::Debug for MixerCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::QueueNext(_) => f.write_str("QueueNext"),
            Self::CancelNext(_) => f.write_str("CancelNext"),
            Self::ResetNext { .. } => f.write_str("ResetNext"),
            Self::InstallMixPlan { .. } => f.write_str("InstallMixPlan"),
            Self::ReplaceCurrent { generation, .. } => f
                .debug_struct("ReplaceCurrent")
                .field("generation", generation)
                .finish(),
            Self::CancelSeek { generation } => f
                .debug_struct("CancelSeek")
                .field("generation", generation)
                .finish(),
            Self::CancelUnstartedPlan(_) => f.write_str("CancelUnstartedPlan"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MixerCommandKind {
    QueueNext,
    CancelNext { has_continuation: bool },
    ResetNext,
    InstallMixPlan,
    ReplaceCurrent,
    CancelSeek,
    CancelUnstartedPlan { has_continuation: bool },
}

impl MixerCommand {
    pub fn kind(&self) -> MixerCommandKind {
        match self {
            Self::QueueNext(_) => MixerCommandKind::QueueNext,
            Self::CancelNext(cont) => MixerCommandKind::CancelNext {
                has_continuation: cont.is_some(),
            },
            Self::ResetNext { .. } => MixerCommandKind::ResetNext,
            Self::InstallMixPlan { .. } => MixerCommandKind::InstallMixPlan,
            Self::ReplaceCurrent { .. } => MixerCommandKind::ReplaceCurrent,
            Self::CancelSeek { .. } => MixerCommandKind::CancelSeek,
            Self::CancelUnstartedPlan(cont) => MixerCommandKind::CancelUnstartedPlan {
                has_continuation: cont.is_some(),
            },
        }
    }
}

fn can_coalesce_tail(incoming: MixerCommandKind, tail: MixerCommandKind) -> bool {
    match incoming {
        MixerCommandKind::ReplaceCurrent => matches!(
            tail,
            MixerCommandKind::ReplaceCurrent | MixerCommandKind::CancelSeek
        ),
        MixerCommandKind::CancelSeek => matches!(tail, MixerCommandKind::CancelSeek),
        MixerCommandKind::QueueNext => {
            matches!(
                tail,
                MixerCommandKind::QueueNext | MixerCommandKind::ResetNext
            )
        }
        MixerCommandKind::ResetNext => matches!(tail, MixerCommandKind::ResetNext),
        MixerCommandKind::CancelNext {
            has_continuation: false,
        } => matches!(
            tail,
            MixerCommandKind::QueueNext
                | MixerCommandKind::ResetNext
                | MixerCommandKind::CancelNext {
                    has_continuation: false
                }
        ),
        MixerCommandKind::CancelNext {
            has_continuation: true,
        } => matches!(
            tail,
            MixerCommandKind::QueueNext
                | MixerCommandKind::ResetNext
                | MixerCommandKind::CancelNext { .. }
                | MixerCommandKind::InstallMixPlan
                | MixerCommandKind::CancelUnstartedPlan { .. }
        ),
        MixerCommandKind::CancelUnstartedPlan { .. } => matches!(
            tail,
            MixerCommandKind::InstallMixPlan
                | MixerCommandKind::CancelUnstartedPlan {
                    has_continuation: false
                }
        ),
        MixerCommandKind::InstallMixPlan => matches!(tail, MixerCommandKind::InstallMixPlan),
    }
}

#[derive(Clone)]
pub struct MixerCommandSender {
    queue: Arc<Mutex<VecDeque<MixerCommand>>>,
    capacity: usize,
}

pub struct MixerCommandReceiver {
    queue: Arc<Mutex<VecDeque<MixerCommand>>>,
}

pub fn mixer_command_channel(capacity: usize) -> (MixerCommandSender, MixerCommandReceiver) {
    let cap = capacity.max(1);
    let queue = Arc::new(Mutex::new(VecDeque::with_capacity(cap)));
    (
        MixerCommandSender {
            queue: queue.clone(),
            capacity: cap,
        },
        MixerCommandReceiver { queue },
    )
}

impl MixerCommandSender {
    pub fn push(&self, cmd: MixerCommand) -> Result<(), MixerCommand> {
        let mut guard = self.queue.lock().unwrap();
        let incoming = cmd.kind();
        while let Some(tail) = guard.back() {
            if can_coalesce_tail(incoming, tail.kind()) {
                guard.pop_back();
            } else {
                break;
            }
        }
        if guard.len() >= self.capacity {
            return Err(cmd);
        }
        guard.push_back(cmd);
        Ok(())
    }

    pub fn can_accept(&self, kind: MixerCommandKind) -> bool {
        let guard = self.queue.lock().unwrap();
        guard.len() < self.capacity
            || guard
                .back()
                .is_some_and(|tail| can_coalesce_tail(kind, tail.kind()))
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.queue.lock().unwrap().len()
    }
}

impl MixerCommandReceiver {
    pub fn try_pop(&self) -> Option<MixerCommand> {
        self.queue.try_lock().ok()?.pop_front()
    }
}

pub struct DualDeckMixerSource {
    sample_rate: u32,
    ramp_step: f32,
    cmd_rx: MixerCommandReceiver,
    shared: Arc<MixerSharedState>,
    analysis: AnalysisInput,
    limiter: OutputLimiter,
    current: DeckAudioState,
    next: Option<DeckAudioState>,
    fading: bool,
    applied_seek_generation: u64,
    pending_sample: Option<f32>,
    finished: bool,
}

impl DualDeckMixerSource {
    pub(super) fn new(
        sample_rate: u32,
        cmd_rx: MixerCommandReceiver,
        shared: Arc<MixerSharedState>,
        analysis: AnalysisInput,
        initial_deck: DeckAudioState,
    ) -> Self {
        Self {
            sample_rate,
            ramp_step: 1.0 / ((sample_rate as f32) * 0.01).max(1.0),
            cmd_rx,
            shared,
            analysis,
            limiter: OutputLimiter::new(sample_rate),
            current: initial_deck,
            next: None,
            fading: false,
            applied_seek_generation: 0,
            pending_sample: None,
            finished: false,
        }
    }

    fn process_commands(&mut self) {
        while let Some(cmd) = self.cmd_rx.try_pop() {
            match cmd {
                MixerCommand::QueueNext(deck) => {
                    if !self.fading {
                        self.next = Some(*deck);
                    }
                }
                MixerCommand::CancelNext(continuation) => {
                    if !self.fading {
                        self.next = None;
                        if let Some(cont) = continuation {
                            self.current.clock = Some(cont);
                        } else if let Some(c) = &self.current.clock
                            && c.outgoing
                        {
                            self.current.clock = None;
                        }
                    }
                }
                MixerCommand::ResetNext {
                    status,
                    consumer,
                    output_start,
                } => {
                    if !self.fading
                        && let Some(next_deck) = self.next.as_mut()
                    {
                        next_deck.status = status;
                        next_deck.consumer = consumer;
                        next_deck.clock = None;
                        next_deck.output_start = output_start;
                        next_deck.frames_read = 0;
                        next_deck.normal_gain = 1.0;
                        next_deck.sweep_high.reset();
                        next_deck.announced = false;
                    }
                }
                MixerCommand::InstallMixPlan {
                    clock_a,
                    incoming_gain,
                    next_consumer,
                    next_status,
                    next_clock,
                    next_output_start,
                } => {
                    if self.fading {
                        continue;
                    }
                    self.current.clock = Some(clock_a);
                    self.current.sweep_low.reset();
                    if let Some(next_deck) = self.next.as_mut() {
                        next_deck.consumer = next_consumer;
                        next_deck.status = next_status;
                        next_deck.clock = Some(next_clock);
                        next_deck.output_start = next_output_start;
                        next_deck.frames_read = 0;
                        next_deck.normal_gain = incoming_gain;
                        next_deck.sweep_high.reset();
                        next_deck.announced = false;
                    }
                }
                MixerCommand::ReplaceCurrent {
                    consumer,
                    output_start,
                    clock,
                    generation,
                } => {
                    self.applied_seek_generation = generation;
                    let was_fading = self.fading;
                    self.fading = false;
                    if was_fading {
                        if let Some(next_deck) = self.next.take()
                            && next_deck.announced
                        {
                            self.current = next_deck;
                        }
                    } else if let Some(next_deck) = self.next.as_mut() {
                        next_deck.clock = None;
                        next_deck.normal_gain = 1.0;
                    }
                    self.current.consumer = consumer;
                    self.current.output_start = output_start;
                    self.current.frames_read = 0;
                    self.current.clock = clock;
                    self.current.fade_total = 0;
                    self.current.fade_done = 0;
                    self.current.fade_out_gain = 1.0;
                    self.current.fade_in_gain = 0.0;
                    self.current.recovery_gain = 1.0;
                    self.current.mix_level = 1.0;
                    self.current.mix_exit_gain = 1.0;
                    self.current.band_wet = 0.0;
                    self.current.incoming_bands = None;
                    self.current.sweep_low.reset();
                    self.current.sweep_high.reset();
                    self.limiter.reset();
                    self.analysis.reset();
                    self.shared.mixing.store(false, Ordering::Relaxed);
                    self.shared.ended.store(false, Ordering::Relaxed);
                    self.shared.mix_missed.store(false, Ordering::Relaxed);
                    self.finished = false;
                    if self.applied_seek_generation
                        == self.shared.seek_generation.load(Ordering::Acquire)
                    {
                        let pos = self.current.current_source_position(self.sample_rate);
                        self.shared
                            .position_bits
                            .store(pos.to_bits(), Ordering::Relaxed);
                        self.shared
                            .playback_rate_bits
                            .store(1.0_f64.to_bits(), Ordering::Relaxed);
                    }
                }
                MixerCommand::CancelSeek { generation } => {
                    self.applied_seek_generation = generation;
                }
                MixerCommand::CancelUnstartedPlan(continuation) => {
                    if !self.fading {
                        if let Some(cont) = continuation {
                            self.current.clock = Some(cont);
                        } else if let Some(c) = &self.current.clock
                            && c.outgoing
                        {
                            self.current.clock = None;
                        }
                        if let Some(next_deck) = self.next.as_mut() {
                            next_deck.clock = None;
                            next_deck.normal_gain = 1.0;
                        }
                    }
                }
            }
        }
    }

    fn approach(&self, value: f32, target: f32) -> f32 {
        value + (target - value).clamp(-self.ramp_step, self.ramp_step)
    }

    fn glide(&self, value: f32, target: f32) -> f32 {
        let step = self.ramp_step / 20.0;
        value + (target - value).clamp(-step, step)
    }

    fn next_stereo_frame(&mut self) -> Option<[f32; 2]> {
        if self.finished {
            return None;
        }
        self.process_commands();

        loop {
            let buffered_a = self.current.consumer.slots() / 2;
            let smart = self.current.clock.as_ref().is_some_and(|c| c.outgoing);
            let natural_end = self.current.status.end_frame.load(Ordering::Relaxed);
            let planned_end = if smart {
                let c = self.current.clock.as_ref().unwrap();
                (c.points.last().unwrap()[0] * (self.sample_rate as f64)).round() as u64
            } else {
                0
            };
            let end = if smart {
                if natural_end > 0 {
                    natural_end.min(planned_end)
                } else {
                    planned_end
                }
            } else {
                natural_end
            };
            let head = ((self.current.output_start * (self.sample_rate as f64)).round() as u64)
                + self.current.frames_read;
            let remaining = end.saturating_sub(head);
            let fade = if smart {
                let c = self.current.clock.as_ref().unwrap();
                ((c.points.last().unwrap()[0] - c.points.first().unwrap()[0])
                    * (self.sample_rate as f64))
                    .round() as u64
            } else {
                0
            };
            let cue = if smart {
                let c = self.current.clock.as_ref().unwrap();
                (c.points.first().unwrap()[0] * (self.sample_rate as f64)).round() as u64
            } else {
                end.saturating_sub(fade)
            };

            if !self.fading
                && smart
                && self.shared.auto_mix.load(Ordering::Relaxed)
                && let Some(next_deck) = self.next.as_mut()
                && fade > 0
                && end > 0
                && !self.current.status.failed.load(Ordering::Relaxed)
                && !next_deck.status.failed.load(Ordering::Relaxed)
            {
                let ready = next_deck.consumer.slots() / 2;
                let preroll = (self.sample_rate as usize) / 2;
                if self.current.fade_total == 0
                    && remaining > 0
                    && head >= cue
                    && ready >= preroll
                    && buffered_a > 0
                    && remaining.min(buffered_a as u64) >= (self.sample_rate as u64) / 100
                {
                    self.current.fade_total = remaining as u32;
                    self.current.mix_exit_gain = 1.0;
                    self.current.incoming_bands = None;
                    next_deck.band_wet = 1.0;
                    self.fading = true;
                    self.shared.mixing.store(true, Ordering::Relaxed);
                    self.shared
                        .state_changed_pending
                        .store(true, Ordering::Release);
                } else if self.current.fade_total == 0 && head > cue + 256 {
                    self.shared.mix_missed.store(true, Ordering::Relaxed);
                }
            }

            let mixing = self.fading && self.next.is_some() && self.current.fade_total > 0;
            let smart_mixing = smart && mixing;

            let has_a = self.current.consumer.slots() >= 2;
            let has_b = mixing && self.next.as_ref().is_some_and(|n| n.consumer.slots() >= 2);
            let outgoing_underrun = smart_mixing && !has_a && has_b;

            if !has_a
                && (outgoing_underrun
                    || self.current.status.eof.load(Ordering::Relaxed)
                    || self.current.status.failed.load(Ordering::Relaxed))
            {
                if self.current.consumer.slots() >= 2 {
                    continue;
                }
                if mixing {
                    let mut next_deck = self.next.take().unwrap();
                    if !next_deck.announced
                        && let Ok(mut guard) = self.shared.pending_advance.try_lock()
                    {
                        next_deck.announced = true;
                        let next_pos = next_deck.current_source_position(self.sample_rate);
                        let prev_session = self.shared.active_session_id.load(Ordering::Relaxed);
                        self.shared
                            .active_session_id
                            .store(next_deck.session_id, Ordering::Relaxed);
                        self.shared
                            .position_bits
                            .store(next_pos.to_bits(), Ordering::Relaxed);
                        *guard = Some(AdvancePayload {
                            session_id: next_deck.session_id,
                            previous_session: prev_session,
                            token: next_deck.token.clone().unwrap_or_default(),
                            path: next_deck.path.clone(),
                            metadata: next_deck.metadata.clone(),
                        });
                        self.shared.advance_triggered.store(true, Ordering::Release);
                    }
                    next_deck.recovery_gain = if smart_mixing {
                        1.0
                    } else {
                        self.current.fade_in_gain
                    };
                    next_deck.normal_gain = 1.0;
                    self.fading = false;
                    self.shared.mixing.store(false, Ordering::Relaxed);
                    self.shared
                        .state_changed_pending
                        .store(true, Ordering::Release);
                    self.current = next_deck;
                    continue;
                }
                if smart && self.next.is_some() {
                    self.shared.mix_missed.store(true, Ordering::Relaxed);
                }
                self.shared.mixing.store(false, Ordering::Relaxed);
                self.shared.ended.store(true, Ordering::Release);
                self.finished = true;
                return None;
            }

            if !has_a && !has_b {
                // Temporary decoder refill gap: output silence without advancing deck clock.
                return Some([0.0, 0.0]);
            }

            let (in_l, in_r) = if has_a {
                let l = self.current.consumer.pop().unwrap_or(0.0);
                let r = self.current.consumer.pop().unwrap_or(0.0);
                self.current.frames_read += 1;
                (l, r)
            } else {
                (0.0, 0.0)
            };

            let (next_l, next_r) = if has_b {
                let next_deck = self.next.as_mut().unwrap();
                let l = next_deck.consumer.pop().unwrap_or(0.0);
                let r = next_deck.consumer.pop().unwrap_or(0.0);
                next_deck.frames_read += 1;
                (l, r)
            } else {
                (0.0, 0.0)
            };

            let peak_ceiling = if smart_mixing && has_a && has_b {
                0.841_395_f32
            } else {
                1.0_f32
            };

            if smart_mixing {
                self.current.band_wet = self.approach(self.current.band_wet, 1.0);
            } else {
                let step = self.ramp_step
                    / if self.current.incoming_bands.is_some() {
                        10.0
                    } else {
                        1.0
                    };
                self.current.band_wet = (self.current.band_wet - step).max(0.0);
                if self.current.band_wet == 0.0 {
                    self.current.incoming_bands = None;
                }
            }
            self.current.mix_level = self.glide(self.current.mix_level, 1.0);

            let (left, right) = if smart_mixing {
                let clock = self.current.clock.as_ref().unwrap().clone();
                let planned_frames = (fade.saturating_sub(1)).max(1) as f64;
                let p = ((self.current.fade_done as f64) / planned_frames).min(1.0);
                let duration = clock.points.last().unwrap()[0] - clock.points.first().unwrap()[0];
                let g = if clock.band_knots.is_empty() {
                    mix_gains(
                        p * duration,
                        duration,
                        clock.handover,
                        clock.lead_beat,
                        clock.lead_body,
                    )
                } else {
                    clock.bands(p * duration)
                };
                let sweep = !clock.filter_knots.is_empty();
                let to_end = (self.current.fade_total - 1).saturating_sub(self.current.fade_done);
                let rem_a = if has_a {
                    buffered_a.saturating_sub(1) as u32
                } else {
                    0
                };
                let exit_target = ((to_end.min(rem_a) as f32) * self.ramp_step).min(1.0);
                self.current.mix_exit_gain = self.approach(self.current.mix_exit_gain, exit_target);

                if has_b {
                    let next_deck = self.next.as_mut().unwrap();
                    let planned_rem = fade.saturating_sub(self.current.fade_done as u64 + 1);
                    let wet_target = ((planned_rem as f32) * self.ramp_step).min(1.0);
                    next_deck.band_wet = next_deck.band_wet
                        + (wet_target - next_deck.band_wet).clamp(-self.ramp_step, self.ramp_step);
                    next_deck.incoming_bands = Some(([g[3], g[4], g[5]], sweep));
                    let s = {
                        let c = p.clamp(0.0, 1.0);
                        (c * c * (3.0 - 2.0 * c)) as f32
                    };
                    next_deck.mix_level = next_deck.normal_gain + (1.0 - next_deck.normal_gain) * s;
                }

                if sweep && (self.current.fade_done % 16 == 0) {
                    let cutoffs = clock.cutoffs(p * duration);
                    self.current
                        .sweep_low
                        .set_cutoff(cutoffs[0], self.sample_rate as f64);
                    if let Some(next_deck) = self.next.as_mut() {
                        next_deck
                            .sweep_high
                            .set_cutoff(cutoffs[1], self.sample_rate as f64);
                    }
                }

                let mut process_ch = |c: usize, a_in: f32, b_in: f32| -> f32 {
                    let mut a = if has_a {
                        self.current.bands.process(a_in, c, g[0], g[1], g[2])
                    } else {
                        0.0
                    };
                    let mut b = if has_b {
                        self.next
                            .as_mut()
                            .unwrap()
                            .bands
                            .process(b_in, c, g[3], g[4], g[5])
                    } else {
                        0.0
                    };
                    if sweep {
                        if has_a {
                            a = self.current.sweep_low.process(a, c);
                        }
                        if has_b {
                            b = self.next.as_mut().unwrap().sweep_high.process(b, c);
                        }
                    }
                    if has_a && self.current.band_wet < 1.0 {
                        a = a_in + (a - a_in) * self.current.band_wet;
                    }
                    if has_b {
                        let wet = self.next.as_ref().unwrap().band_wet;
                        b = b_in + (b - b_in) * wet;
                    }
                    let a_out = a
                        * self.current.mix_exit_gain
                        * self.current.normal_gain
                        * self.current.mix_level;
                    let b_out = if let Some(n) = self.next.as_ref().filter(|_| has_b) {
                        b * n.mix_level
                    } else {
                        0.0
                    };
                    a_out + b_out
                };

                let l = process_ch(0, in_l, next_l);
                let r = process_ch(1, in_r, next_r);

                if ((self.current.fade_done as f64) / (self.sample_rate as f64)) >= clock.announce
                    && let Some(next_deck) = self.next.as_mut()
                    && !next_deck.announced
                    && let Ok(mut guard) = self.shared.pending_advance.try_lock()
                {
                    next_deck.announced = true;
                    let next_pos = next_deck.current_source_position(self.sample_rate);
                    let prev_session = self.shared.active_session_id.load(Ordering::Relaxed);
                    self.shared
                        .active_session_id
                        .store(next_deck.session_id, Ordering::Relaxed);
                    self.shared
                        .position_bits
                        .store(next_pos.to_bits(), Ordering::Relaxed);
                    *guard = Some(AdvancePayload {
                        session_id: next_deck.session_id,
                        previous_session: prev_session,
                        token: next_deck.token.clone().unwrap_or_default(),
                        path: next_deck.path.clone(),
                        metadata: next_deck.metadata.clone(),
                    });
                    self.shared.advance_triggered.store(true, Ordering::Release);
                }
                if !has_b {
                    self.shared.mix_missed.store(true, Ordering::Relaxed);
                }

                (l, r)
            } else if let Some((g, sweep)) = self.current.incoming_bands {
                self.current.recovery_gain = self.approach(self.current.recovery_gain, 1.0);
                let mut process_ch = |c: usize, dry: f32| -> f32 {
                    let mut wet = self.current.bands.process(dry, c, g[0], g[1], g[2]);
                    if sweep {
                        wet = self.current.sweep_high.process(wet, c);
                    }
                    (dry + (wet - dry) * self.current.band_wet)
                        * self.current.recovery_gain
                        * self.current.normal_gain
                        * self.current.mix_level
                };
                (process_ch(0, in_l), process_ch(1, in_r))
            } else {
                self.current.recovery_gain = self.approach(self.current.recovery_gain, 1.0);
                let wet_l = self.current.bands.process(in_l, 0, 1.0, 1.0, 1.0);
                let wet_r = self.current.bands.process(in_r, 1, 1.0, 1.0, 1.0);
                let l = (in_l * (1.0 - self.current.band_wet) + wet_l * self.current.band_wet)
                    * self.current.recovery_gain
                    * self.current.normal_gain
                    * self.current.mix_level;
                let r = (in_r * (1.0 - self.current.band_wet) + wet_r * self.current.band_wet)
                    * self.current.recovery_gain
                    * self.current.normal_gain
                    * self.current.mix_level;
                (l, r)
            };

            if mixing && has_b {
                self.current.fade_done += 1;
                if self.current.fade_done == self.current.fade_total {
                    let mut next_deck = self.next.take().unwrap();
                    if !next_deck.announced
                        && let Ok(mut guard) = self.shared.pending_advance.try_lock()
                    {
                        next_deck.announced = true;
                        let next_pos = next_deck.current_source_position(self.sample_rate);
                        let prev_session = self.shared.active_session_id.load(Ordering::Relaxed);
                        self.shared
                            .active_session_id
                            .store(next_deck.session_id, Ordering::Relaxed);
                        self.shared
                            .position_bits
                            .store(next_pos.to_bits(), Ordering::Relaxed);
                        *guard = Some(AdvancePayload {
                            session_id: next_deck.session_id,
                            previous_session: prev_session,
                            token: next_deck.token.clone().unwrap_or_default(),
                            path: next_deck.path.clone(),
                            metadata: next_deck.metadata.clone(),
                        });
                        self.shared.advance_triggered.store(true, Ordering::Release);
                    }
                    next_deck.recovery_gain = 1.0;
                    next_deck.normal_gain = 1.0;
                    self.fading = false;
                    self.shared.mixing.store(false, Ordering::Relaxed);
                    self.shared
                        .state_changed_pending
                        .store(true, Ordering::Release);
                    self.current = next_deck;
                }
            }

            let audible_deck = match &self.next {
                Some(n) if n.announced => n,
                _ => &self.current,
            };
            if self.applied_seek_generation == self.shared.seek_generation.load(Ordering::Acquire) {
                let pos = audible_deck.current_source_position(self.sample_rate);
                let rate = audible_deck
                    .clock
                    .as_ref()
                    .map(|c| c.rate(pos))
                    .unwrap_or(1.0);
                self.shared
                    .position_bits
                    .store(pos.to_bits(), Ordering::Relaxed);
                self.shared
                    .playback_rate_bits
                    .store(rate.to_bits(), Ordering::Relaxed);
            }

            let [out_l, out_r] = self.limiter.process(left, right, peak_ceiling);
            self.analysis.push([out_l, out_r]);
            return Some([out_l, out_r]);
        }
    }
}

impl Iterator for DualDeckMixerSource {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(right) = self.pending_sample.take() {
            return Some(right);
        }
        let [left, right] = self.next_stereo_frame()?;
        self.pending_sample = Some(right);
        Some(left)
    }
}

impl Source for DualDeckMixerSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> ChannelCount {
        std::num::NonZero::new(2).unwrap()
    }

    fn sample_rate(&self) -> SampleRate {
        std::num::NonZero::new(self.sample_rate).unwrap()
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }

    fn try_seek(&mut self, _pos: Duration) -> Result<(), SeekError> {
        Err(SeekError::NotSupported {
            underlying_source: "DualDeckMixerSource",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::player::reactive::ReactiveState;

    fn make_sine_deck(
        sample_rate: u32,
        frames: usize,
        session_id: u64,
        token: Option<&str>,
    ) -> (DeckAudioState, Arc<DeckStatus>) {
        let (mut prod, cons) = RingBuffer::<f32>::new(frames * 2 + 1024);
        let status = Arc::new(DeckStatus::new());
        status.end_frame.store(frames as u64, Ordering::Relaxed);
        status
            .source_end_frame
            .store(frames as u64, Ordering::Relaxed);
        status.eof.store(true, Ordering::Relaxed);

        let samples: Vec<f32> = (0..frames * 2)
            .map(|i| ((i as f32) * 0.02).sin() * 0.4)
            .collect();
        let mut chunk = prod.write_chunk(samples.len()).unwrap();
        let (first, second) = chunk.as_mut_slices();
        first.copy_from_slice(&samples[..first.len()]);
        second.copy_from_slice(&samples[first.len()..]);
        chunk.commit(samples.len());

        let deck = DeckAudioState::new(
            cons,
            status.clone(),
            sample_rate,
            0.0,
            session_id,
            token.map(str::to_string),
            format!("track-{session_id}.flac"),
            None,
        );
        (deck, status)
    }

    #[test]
    fn mixer_ends_cleanly_without_next_deck() {
        let rate = 48_000;
        let frames = 2400;
        let (deck, _) = make_sine_deck(rate, frames, 1, None);
        let (_tx, rx) = mixer_command_channel(MIXER_COMMAND_CAPACITY);
        let shared = Arc::new(MixerSharedState::new(
            rate,
            1,
            "track-1.flac".into(),
            None,
            0.0,
            false,
        ));
        let analysis = AnalysisInput::new(rate, Arc::new(ReactiveState::new()));
        let mut mixer = DualDeckMixerSource::new(rate, rx, shared.clone(), analysis, deck);
        let collected: Vec<f32> = mixer.by_ref().collect();
        assert_eq!(collected.len(), frames * 2);
        assert!(shared.ended.load(Ordering::Acquire));
    }

    #[test]
    fn mixer_performs_smart_mix_and_announces_handover() {
        let rate = 1000;
        let frames_a = 1500;
        let frames_b = 1500;
        let (deck_a, _) = make_sine_deck(rate, frames_a, 1, None);
        let (mut deck_b, _) = make_sine_deck(rate, frames_b, 2, Some("tok-2"));

        let (tx, rx) = mixer_command_channel(MIXER_COMMAND_CAPACITY);
        let shared = Arc::new(MixerSharedState::new(
            rate,
            1,
            "track-1.flac".into(),
            None,
            0.0,
            true,
        ));
        let analysis = AnalysisInput::new(rate, Arc::new(ReactiveState::new()));

        let mut clock_a = MixClock::parse(vec![[0.5, 0.5], [1.5, 1.5]]).unwrap();
        clock_a.outgoing = true;
        clock_a.handover = 0.5;
        clock_a.announce = 0.2;
        let clock_b = MixClock::parse(vec![[0.0, 0.0], [1.0, 1.0]]).unwrap();
        deck_b.clock = Some(Arc::new(clock_b));

        tx.push(MixerCommand::QueueNext(Box::new(deck_b))).unwrap();
        let mut mixer = DualDeckMixerSource::new(rate, rx, shared.clone(), analysis, deck_a);
        mixer.current.clock = Some(Arc::new(clock_a));

        let mut saw_mixing = false;
        let mut saw_advance = false;
        for _ in 0..(frames_a + frames_b) * 2 {
            if mixer.next().is_none() {
                break;
            }
            if shared.mixing.load(Ordering::Relaxed) {
                saw_mixing = true;
            }
            if shared.advance_triggered.load(Ordering::Acquire) {
                saw_advance = true;
            }
        }
        assert!(saw_mixing);
        assert!(saw_advance);
        assert_eq!(shared.active_session_id.load(Ordering::Relaxed), 2);
        assert!(!shared.mixing.load(Ordering::Relaxed));
        assert!(shared.ended.load(Ordering::Acquire));
    }

    #[test]
    fn seek_generation_prevents_stale_position_overwrite() {
        let rate = 1000;
        let (deck_a, _) = make_sine_deck(rate, 2000, 1, None);
        let (tx, rx) = mixer_command_channel(MIXER_COMMAND_CAPACITY);
        let shared = Arc::new(MixerSharedState::new(
            rate,
            1,
            "track-1.flac".into(),
            None,
            0.0,
            false,
        ));
        let analysis = AnalysisInput::new(rate, Arc::new(ReactiveState::new()));
        let mut mixer = DualDeckMixerSource::new(rate, rx, shared.clone(), analysis, deck_a);

        // Advance initial deck for 100 frames (~0.1s).
        for _ in 0..100 * 2 {
            assert!(mixer.next().is_some());
        }
        assert!((shared.position() - 0.1).abs() < 0.01);

        // Simulate AudioState::seek(12.5) starting before ReplaceCurrent is consumed.
        let seek_gen = shared.seek_generation.fetch_add(1, Ordering::AcqRel) + 1;
        shared
            .position_bits
            .store(12.5_f64.to_bits(), Ordering::Release);

        // Pre-seek audio frames must NOT overwrite position_bits back to ~0.1s.
        for _ in 0..50 * 2 {
            assert!(mixer.next().is_some());
        }
        assert!((shared.position() - 12.5).abs() < 1e-4);

        // Once ReplaceCurrent arrives with matching generation, position advances from 12.5s.
        let (new_deck, _) = make_sine_deck(rate, 2000, 1, None);
        tx.push(MixerCommand::ReplaceCurrent {
            consumer: new_deck.consumer,
            output_start: 12.5,
            clock: None,
            generation: seek_gen,
        })
        .unwrap();
        for _ in 0..100 * 2 {
            assert!(mixer.next().is_some());
        }
        assert!((shared.position() - 12.6).abs() < 0.01);
    }

    #[test]
    fn replace_current_preserves_next_when_not_fading_and_drops_when_fading() {
        let rate = 1000;
        let (deck_a, _) = make_sine_deck(rate, 2000, 1, None);
        let (mut deck_b, _) = make_sine_deck(rate, 2000, 2, Some("tok-2"));
        deck_b.clock = Some(Arc::new(
            MixClock::parse(vec![[0.0, 0.0], [1.0, 1.0]]).unwrap(),
        ));

        let (tx, rx) = mixer_command_channel(MIXER_COMMAND_CAPACITY);
        let shared = Arc::new(MixerSharedState::new(
            rate,
            1,
            "track-1.flac".into(),
            None,
            0.0,
            true,
        ));
        let analysis = AnalysisInput::new(rate, Arc::new(ReactiveState::new()));

        tx.push(MixerCommand::QueueNext(Box::new(deck_b))).unwrap();
        let mut mixer = DualDeckMixerSource::new(rate, rx, shared.clone(), analysis, deck_a);

        // Seek while not fading: next deck stays queued, with its clock cleared.
        let (seek_deck, _) = make_sine_deck(rate, 2000, 1, None);
        let seek_gen = shared.seek_generation.fetch_add(1, Ordering::AcqRel) + 1;
        tx.push(MixerCommand::ReplaceCurrent {
            consumer: seek_deck.consumer,
            output_start: 10.0,
            clock: None,
            generation: seek_gen,
        })
        .unwrap();
        assert!(mixer.next().is_some());
        let next = mixer.next.as_ref().expect("next deck should be preserved");
        assert!(next.clock.is_none());

        // Seek while fading: next deck is dropped.
        mixer.fading = true;
        let (seek_deck2, _) = make_sine_deck(rate, 2000, 1, None);
        let seek_gen2 = shared.seek_generation.fetch_add(1, Ordering::AcqRel) + 1;
        tx.push(MixerCommand::ReplaceCurrent {
            consumer: seek_deck2.consumer,
            output_start: 5.0,
            clock: None,
            generation: seek_gen2,
        })
        .unwrap();
        for _ in 0..2 {
            assert!(mixer.next().is_some());
        }
        assert!(mixer.next.is_none());
    }

    #[test]
    fn resample_streaming_preserves_impulse_and_tail_length() {
        let src_rate = 44_100_u32;
        let target_rate = 48_000_u32;
        let mut resampler = create_resampler(src_rate, target_rate).unwrap();
        let mut state = ResampleState::new(Some(&resampler));
        let mut pending = Vec::new();
        let mut output = Vec::new();

        let total_secs = 1.0_f64;
        let in_frames = (total_secs * src_rate as f64) as usize;
        let mut input = vec![0.0_f32; in_frames * 2];
        let peak_in = (0.5 * src_rate as f64) as usize;
        input[peak_in * 2] = 1.0;
        input[peak_in * 2 + 1] = 1.0;

        let chunks: Vec<&[f32]> = input.chunks(1024 * 2).collect();
        for (i, chunk) in chunks.iter().enumerate() {
            let eof = i + 1 == chunks.len();
            resample_streaming(
                &mut resampler,
                chunk,
                &mut pending,
                &mut state,
                &mut output,
                eof,
            );
        }

        let out_frames = output.len() / 2;
        let expected_frames = (total_secs * target_rate as f64) as usize;
        assert!(
            out_frames.abs_diff(expected_frames) <= 4,
            "out_frames={out_frames}, expected={expected_frames}"
        );
        let (peak_idx, _) = output
            .iter()
            .step_by(2)
            .enumerate()
            .max_by(|a, b| a.1.abs().partial_cmp(&b.1.abs()).unwrap())
            .unwrap();
        let peak_time = (peak_idx as f64) / (target_rate as f64);
        assert!((peak_time - 0.5).abs() <= 0.005, "peak_time={peak_time}");
    }

    #[test]
    fn replace_current_during_fading_after_announce_promotes_next() {
        let rate = 1000;
        let (deck_a, _) = make_sine_deck(rate, 2000, 1, None);
        let (mut deck_b, _) = make_sine_deck(rate, 2000, 2, Some("tok-2"));
        deck_b.announced = true;

        let (tx, rx) = mixer_command_channel(MIXER_COMMAND_CAPACITY);
        let shared = Arc::new(MixerSharedState::new(
            rate,
            1,
            "track-1.flac".into(),
            None,
            0.0,
            true,
        ));
        let analysis = AnalysisInput::new(rate, Arc::new(ReactiveState::new()));
        tx.push(MixerCommand::QueueNext(Box::new(deck_b))).unwrap();
        let mut mixer = DualDeckMixerSource::new(rate, rx, shared.clone(), analysis, deck_a);
        assert!(mixer.next().is_some());
        mixer.fading = true;

        let (seek_b, _) = make_sine_deck(rate, 2000, 2, Some("tok-2"));
        let seek_gen = shared.seek_generation.fetch_add(1, Ordering::AcqRel) + 1;
        tx.push(MixerCommand::ReplaceCurrent {
            consumer: seek_b.consumer,
            output_start: 15.0,
            clock: None,
            generation: seek_gen,
        })
        .unwrap();
        for _ in 0..2 {
            assert!(mixer.next().is_some());
        }
        assert!(mixer.next.is_none());
        assert_eq!(mixer.current.session_id, 2);
        assert_eq!(mixer.current.path, "track-2.flac");
    }

    #[test]
    fn cancel_unstarted_plan_with_continuation_preserves_position() {
        let rate = 1000;
        let (mut deck_a, status_a) = make_sine_deck(rate, 5000, 1, None);
        let mut clock = MixClock::parse(vec![[10.0, 10.0], [12.0, 12.2]]).unwrap();
        clock.outgoing = true;
        deck_a.clock = Some(Arc::new(clock));

        let (tx, rx) = mixer_command_channel(MIXER_COMMAND_CAPACITY);
        let shared = Arc::new(MixerSharedState::new(
            rate,
            1,
            "track-1.flac".into(),
            None,
            0.0,
            true,
        ));
        let analysis = AnalysisInput::new(rate, Arc::new(ReactiveState::new()));
        let mut mixer = DualDeckMixerSource::new(rate, rx, shared, analysis, deck_a);

        let mut opt_clock = mixer.current.clock.clone();
        let cont = cancel_decoder_mix_plan(rate, 11.1, &mut opt_clock, &status_a).unwrap();
        assert!(!cont.outgoing);

        tx.push(MixerCommand::CancelUnstartedPlan(Some(cont)))
            .unwrap();
        assert!(mixer.next().is_some());
        let c = mixer
            .current
            .clock
            .as_ref()
            .expect("continuation clock kept");
        assert!(!c.outgoing);
        // Output time 11.0 maps continuously to source position 11.1.
        assert!((c.source(11.0) - 11.1).abs() < 1e-6);
        // Future output time 12.0 advances at 1:1 native speed from 11.1 -> 12.1.
        assert!((c.source(12.0) - 12.1).abs() < 1e-6);
    }

    fn make_tone_deck(
        sample_rate: u32,
        frames: usize,
        freq_hz: f64,
        session_id: u64,
        token: Option<&str>,
        output_start: f64,
        eof: bool,
    ) -> (DeckAudioState, Arc<DeckStatus>) {
        let (mut prod, cons) = RingBuffer::<f32>::new(frames * 2 + 4096);
        let status = Arc::new(DeckStatus::new());
        if eof {
            status.end_frame.store(frames as u64, Ordering::Relaxed);
            status
                .source_end_frame
                .store(frames as u64, Ordering::Relaxed);
            status.eof.store(true, Ordering::Relaxed);
        }
        status
            .buffered_frames
            .store(frames as u64, Ordering::Relaxed);

        let samples: Vec<f32> = (0..frames)
            .flat_map(|f| {
                let s = (2.0 * std::f64::consts::PI * freq_hz * (f as f64) / (sample_rate as f64))
                    .sin() as f32
                    * 0.4;
                [s, s]
            })
            .collect();
        let mut chunk = prod.write_chunk(samples.len()).unwrap();
        let (first, second) = chunk.as_mut_slices();
        first.copy_from_slice(&samples[..first.len()]);
        second.copy_from_slice(&samples[first.len()..]);
        chunk.commit(samples.len());

        let deck = DeckAudioState::new(
            cons,
            status.clone(),
            sample_rate,
            output_start,
            session_id,
            token.map(str::to_string),
            format!("track-{session_id}.flac"),
            None,
        );
        (deck, status)
    }

    fn assert_no_clicks_or_silence(pcm: &[f32], rate: u32, max_step: f32) {
        let limiter_warmup = ((rate as usize) * 5 / 1000) * 2 + 4;
        assert!(pcm.len() > limiter_warmup + (rate as usize) / 10);
        let body = &pcm[limiter_warmup..];
        for i in (2..body.len()).step_by(2) {
            let delta = (body[i] - body[i - 2]).abs();
            assert!(
                delta < max_step,
                "waveform discontinuity {delta} at sample {i}"
            );
        }
        let win = (rate as usize / 100) * 2;
        for chunk in body.chunks_exact(win) {
            let rms = (chunk
                .iter()
                .step_by(2)
                .map(|&s| (s as f64) * (s as f64))
                .sum::<f64>()
                / (win as f64 / 2.0))
                .sqrt();
            assert!(rms > 0.02, "silent 10ms window rms={rms}");
        }
    }

    #[test]
    fn continuous_three_track_automix_chain_has_no_clicks_silence_or_position_regression() {
        let rate = 48_000_u32;
        // Track A: 3.0s, mix A->B at [1.5, 2.5]; Track B: 4.5s, mix B->C at [2.5, 3.5]; Track C: 2.0s.
        let (deck_a, _) = make_tone_deck(rate, rate as usize * 3, 440.0, 1, None, 0.0, true);
        let (mut deck_b, _) = make_tone_deck(
            rate,
            (rate as usize * 9) / 2,
            330.0,
            2,
            Some("tok-b"),
            0.0,
            true,
        );
        let (mut deck_c, _) =
            make_tone_deck(rate, rate as usize * 2, 523.25, 3, Some("tok-c"), 0.0, true);

        let (tx, rx) = mixer_command_channel(MIXER_COMMAND_CAPACITY);
        let shared = Arc::new(MixerSharedState::new(
            rate,
            1,
            "track-1.flac".into(),
            None,
            0.0,
            true,
        ));
        let analysis = AnalysisInput::new(rate, Arc::new(ReactiveState::new()));
        let mut mixer = DualDeckMixerSource::new(rate, rx, shared.clone(), analysis, deck_a);

        // Install Plan 1: A -> B over [1.5, 2.5] with handover at 0.3s.
        let mut clock_a = MixClock::parse(vec![[1.5, 1.5], [2.5, 2.5]]).unwrap();
        clock_a
            .set_bands(
                vec![
                    [0.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                ],
                1.0,
            )
            .unwrap();
        clock_a
            .set_filters(vec![[0.0, 16000.0, 2000.0], [1.0, 300.0, 20.0]], 1.0)
            .unwrap();
        clock_a.outgoing = true;
        clock_a.handover = 0.3;
        clock_a.announce = 0.3;
        let clock_b = MixClock::parse(vec![[0.0, 0.0], [1.0, 1.0]]).unwrap();
        let (dummy_prod, dummy_cons) = RingBuffer::<f32>::new(8);
        drop(dummy_prod);
        let next_b_status = deck_b.status.clone();
        let next_b_cons = std::mem::replace(&mut deck_b.consumer, dummy_cons);
        tx.push(MixerCommand::QueueNext(Box::new(deck_b))).unwrap();
        tx.push(MixerCommand::InstallMixPlan {
            clock_a: Arc::new(clock_a),
            incoming_gain: 1.0,
            next_consumer: next_b_cons,
            next_status: next_b_status,
            next_clock: Arc::new(clock_b),
            next_output_start: 0.0,
        })
        .unwrap();

        let mut pcm = Vec::new();
        let mut sessions = vec![1_u64];
        let mut last_pos = 0.0_f32;
        let mut mix_episodes = 0_usize;
        let mut was_mixing = false;

        for frame in 0..(rate as usize * 10) {
            let Some(l) = mixer.next() else { break };
            let r = mixer.next().unwrap();
            pcm.push(l);
            pcm.push(r);

            if frame % 48 == 0 {
                let mixing = shared.mixing.load(Ordering::Relaxed);
                if mixing && !was_mixing {
                    mix_episodes += 1;
                }
                was_mixing = mixing;

                let sess = shared.active_session_id.load(Ordering::Relaxed);
                let pos = shared.position();
                if *sessions.last().unwrap() != sess {
                    sessions.push(sess);
                    last_pos = pos;
                } else {
                    assert!(
                        pos + 1e-4 >= last_pos,
                        "position regressed in session {sess}: {pos} < {last_pos}"
                    );
                    last_pos = pos;
                }

                if sess == 2 && !mixing {
                    let mut clock_b_out = MixClock::parse(vec![[2.5, 2.5], [3.5, 3.5]]).unwrap();
                    clock_b_out.outgoing = true;
                    clock_b_out.handover = 0.3;
                    clock_b_out.announce = 0.3;
                    let clock_c = MixClock::parse(vec![[0.0, 0.0], [1.0, 1.0]]).unwrap();
                    let (dp, dc) = RingBuffer::<f32>::new(8);
                    drop(dp);
                    let next_c_status = deck_c.status.clone();
                    let next_c_cons = std::mem::replace(&mut deck_c.consumer, dc);
                    tx.push(MixerCommand::QueueNext(Box::new(deck_c))).unwrap();
                    tx.push(MixerCommand::InstallMixPlan {
                        clock_a: Arc::new(clock_b_out),
                        incoming_gain: 1.0,
                        next_consumer: next_c_cons,
                        next_status: next_c_status,
                        next_clock: Arc::new(clock_c),
                        next_output_start: 0.0,
                    })
                    .unwrap();
                    break;
                }
            }
        }
        // Drain Track B->C and Track C to completion.
        for frame in 0..(rate as usize * 10) {
            let Some(l) = mixer.next() else { break };
            let r = mixer.next().unwrap();
            pcm.push(l);
            pcm.push(r);
            if frame % 48 == 0 {
                let mixing = shared.mixing.load(Ordering::Relaxed);
                if mixing && !was_mixing {
                    mix_episodes += 1;
                }
                was_mixing = mixing;
                let sess = shared.active_session_id.load(Ordering::Relaxed);
                let pos = shared.position();
                if *sessions.last().unwrap() != sess {
                    sessions.push(sess);
                    last_pos = pos;
                } else {
                    assert!(
                        pos + 1e-4 >= last_pos,
                        "position regressed in session {sess}: {pos} < {last_pos}"
                    );
                    last_pos = pos;
                }
            }
        }

        assert_eq!(sessions, vec![1, 2, 3]);
        assert_eq!(mix_episodes, 2);
        assert!(shared.ended.load(Ordering::Acquire));
        assert!(!shared.mixing.load(Ordering::Relaxed));
        assert_no_clicks_or_silence(&pcm, rate, 0.12);
    }

    #[test]
    fn seek_during_active_mix_before_and_after_announce_recovers_cleanly() {
        let rate = 48_000_u32;
        let (deck_a, _) = make_tone_deck(rate, rate as usize * 3, 440.0, 1, None, 0.0, true);
        let (mut deck_b, _) =
            make_tone_deck(rate, rate as usize * 3, 330.0, 2, Some("tok-b"), 0.0, true);
        let mut clock_a = MixClock::parse(vec![[0.5, 0.5], [2.5, 2.5]]).unwrap();
        clock_a.outgoing = true;
        clock_a.handover = 1.0;
        clock_a.announce = 1.0;
        let clock_b = MixClock::parse(vec![[0.0, 0.0], [2.0, 2.0]]).unwrap();
        deck_b.clock = Some(Arc::new(clock_b));

        let (tx, rx) = mixer_command_channel(MIXER_COMMAND_CAPACITY);
        let shared = Arc::new(MixerSharedState::new(
            rate,
            1,
            "track-1.flac".into(),
            None,
            0.0,
            true,
        ));
        let analysis = AnalysisInput::new(rate, Arc::new(ReactiveState::new()));
        tx.push(MixerCommand::QueueNext(Box::new(deck_b))).unwrap();
        let mut mixer = DualDeckMixerSource::new(rate, rx, shared.clone(), analysis, deck_a);
        mixer.current.clock = Some(Arc::new(clock_a));

        // Run until mixing starts (past 0.5s), but before announce (1.5s).
        for _ in 0..(rate as usize) {
            assert!(mixer.next().is_some());
            assert!(mixer.next().is_some());
        }
        assert!(shared.mixing.load(Ordering::Relaxed));
        assert_eq!(shared.active_session_id.load(Ordering::Relaxed), 1);

        // Seek Track A before announce: drops next, clears mixing, resets rate to 1.0.
        let (seek_a, _) = make_tone_deck(rate, rate as usize * 2, 440.0, 1, None, 10.0, true);
        let gen1 = shared.seek_generation.fetch_add(1, Ordering::AcqRel) + 1;
        shared
            .position_bits
            .store(10.0_f64.to_bits(), Ordering::Release);
        tx.push(MixerCommand::ReplaceCurrent {
            consumer: seek_a.consumer,
            output_start: 10.0,
            clock: None,
            generation: gen1,
        })
        .unwrap();
        for _ in 0..4 {
            assert!(mixer.next().is_some());
        }
        assert!(!shared.mixing.load(Ordering::Relaxed));
        assert!(mixer.next.is_none());
        assert_eq!(mixer.current.session_id, 1);
        assert!((shared.playback_rate() - 1.0).abs() < 1e-6);
        assert!(shared.position() >= 10.0);
    }

    #[test]
    fn slow_next_deck_falls_back_to_sequential_playback_without_dropout() {
        let rate = 48_000_u32;
        let (mut deck_a, status_a) =
            make_tone_deck(rate, rate as usize * 3, 440.0, 1, None, 0.0, true);
        // Next deck only has 0.1s (< 0.5s preroll) buffered and not EOF.
        let (deck_b, _) = make_tone_deck(
            rate,
            rate as usize / 10,
            330.0,
            2,
            Some("tok-b"),
            0.0,
            false,
        );

        let mut clock_a = MixClock::parse(vec![[0.5, 0.5], [1.5, 1.5]]).unwrap();
        clock_a.outgoing = true;
        clock_a.handover = 0.5;
        clock_a.announce = 0.5;
        deck_a.clock = Some(Arc::new(clock_a));

        let (tx, rx) = mixer_command_channel(MIXER_COMMAND_CAPACITY);
        let shared = Arc::new(MixerSharedState::new(
            rate,
            1,
            "track-1.flac".into(),
            None,
            0.0,
            true,
        ));
        let analysis = AnalysisInput::new(rate, Arc::new(ReactiveState::new()));
        tx.push(MixerCommand::QueueNext(Box::new(deck_b))).unwrap();
        let mut mixer = DualDeckMixerSource::new(rate, rx, shared.clone(), analysis, deck_a);

        let mut pcm = Vec::new();
        let mut missed = false;
        for _ in 0..(rate as usize) {
            let l = mixer.next().unwrap();
            let r = mixer.next().unwrap();
            pcm.push(l);
            pcm.push(r);
            if shared.mix_missed.load(Ordering::Acquire) {
                missed = true;
                break;
            }
        }
        assert!(missed);
        assert!(!shared.mixing.load(Ordering::Relaxed));

        let mut opt_clock = mixer.current.clock.clone();
        let cont =
            cancel_decoder_mix_plan(rate, shared.position() as f64, &mut opt_clock, &status_a);
        tx.push(MixerCommand::CancelUnstartedPlan(cont)).unwrap();
        let (reset_b, _) = make_tone_deck(rate, rate as usize, 330.0, 2, Some("tok-b"), 0.0, true);
        tx.push(MixerCommand::ResetNext {
            status: reset_b.status,
            consumer: reset_b.consumer,
            output_start: 0.0,
        })
        .unwrap();

        // Track A plays cleanly past old planned_end (1.5s) to natural end (3.0s).
        while let Some(l) = mixer.next() {
            let r = mixer.next().unwrap();
            pcm.push(l);
            pcm.push(r);
        }
        assert!(shared.ended.load(Ordering::Acquire));
        assert!(shared.position() > 2.9);
        assert_no_clicks_or_silence(&pcm, rate, 0.12);
    }

    #[test]
    fn tempo_stretch_return_to_native_keeps_continuous_pcm_and_accurate_clock() {
        let rate = 48_000_u32;
        let (mut deck_a, _) = make_tone_deck(rate, rate as usize * 3, 440.0, 1, None, 0.0, true);
        // Stretch 1.08x between 0.5s..1.5s source, then 1:1 from 1.5s onward.
        let mut clock = MixClock::parse(vec![
            [0.5, 0.5],
            [0.5 + 1.0 / 1.08, 1.5],
            [0.5 + 1.0 / 1.08 + 1.0, 2.5],
        ])
        .unwrap();
        clock.outgoing = false;
        deck_a.clock = Some(Arc::new(clock));

        let (_tx, rx) = mixer_command_channel(MIXER_COMMAND_CAPACITY);
        let shared = Arc::new(MixerSharedState::new(
            rate,
            1,
            "track-1.flac".into(),
            None,
            0.0,
            true,
        ));
        let analysis = AnalysisInput::new(rate, Arc::new(ReactiveState::new()));
        let mut mixer = DualDeckMixerSource::new(rate, rx, shared.clone(), analysis, deck_a);

        let mut saw_stretched = false;
        let mut saw_restored = false;
        let mut prev_pos = 0.0_f32;
        for f in 0..(rate as usize * 2) {
            assert!(mixer.next().is_some());
            assert!(mixer.next().is_some());
            if f % 480 == 0 {
                let pos = shared.position();
                assert!(pos + 1e-4 >= prev_pos);
                prev_pos = pos;
                let r = shared.playback_rate();
                if (0.7..1.3).contains(&pos) && (r - 1.08).abs() < 0.01 {
                    saw_stretched = true;
                }
                if pos > 1.7 && (r - 1.0).abs() < 1e-6 {
                    saw_restored = true;
                }
            }
        }
        assert!(saw_stretched);
        assert!(saw_restored);
    }

    #[test]
    fn early_outgoing_eof_recovers_incoming_volume_and_bass_smoothly() {
        let rate = 48_000_u32;
        // Track A ends early at 1.5s while planned mix is [0.5, 4.5].
        let (mut deck_a, _) =
            make_tone_deck(rate, (rate as usize * 3) / 2, 440.0, 1, None, 0.0, true);
        let (mut deck_b, _) =
            make_tone_deck(rate, rate as usize * 4, 60.0, 2, Some("tok-b"), 0.0, true);

        let mut clock_a = MixClock::parse(vec![[0.5, 0.5], [4.5, 4.5]]).unwrap();
        clock_a
            .set_bands(
                vec![
                    [0.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0],
                    [0.2, 1.0, 1.0, 1.0, 0.15, 1.0, 1.0],
                    [3.8, 1.0, 1.0, 1.0, 0.15, 1.0, 1.0],
                    [4.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                ],
                4.0,
            )
            .unwrap();
        clock_a.outgoing = true;
        clock_a.handover = 2.0;
        clock_a.announce = 2.0;
        let clock_b = MixClock::parse(vec![[0.0, 0.0], [4.0, 4.0]]).unwrap();
        deck_a.clock = Some(Arc::new(clock_a));
        deck_b.clock = Some(Arc::new(clock_b));
        deck_b.normal_gain = 0.6;

        let (tx, rx) = mixer_command_channel(MIXER_COMMAND_CAPACITY);
        let shared = Arc::new(MixerSharedState::new(
            rate,
            1,
            "track-1.flac".into(),
            None,
            0.0,
            true,
        ));
        let analysis = AnalysisInput::new(rate, Arc::new(ReactiveState::new()));
        tx.push(MixerCommand::QueueNext(Box::new(deck_b))).unwrap();
        let mut mixer = DualDeckMixerSource::new(rate, rx, shared.clone(), analysis, deck_a);

        let mut pcm = Vec::new();
        while let Some(l) = mixer.next() {
            let r = mixer.next().unwrap();
            pcm.push(l);
            pcm.push(r);
        }

        assert_eq!(shared.active_session_id.load(Ordering::Relaxed), 2);
        assert!(!shared.mixing.load(Ordering::Relaxed));
        let window_rms = |sec: f64| -> f64 {
            let start = (sec * rate as f64) as usize * 2;
            let len = (rate as usize / 25) * 2;
            let sum: f64 = pcm[start..start + len]
                .iter()
                .step_by(2)
                .map(|&s| (s as f64) * (s as f64))
                .sum();
            (sum / (len as f64 / 2.0)).sqrt()
        };
        let solo = window_rms(3.0);
        assert!(solo > 0.2);
        // Right after early EOF (~1.53s) Track B's bass is still attenuated and recovering smoothly.
        assert!(window_rms(1.53) < solo * 0.75);
        // By ~1.8s Track B has recovered to full unfiltered level.
        assert!(window_rms(1.80) > solo * 0.95);
        assert_no_clicks_or_silence(&pcm, rate, 0.12);
    }

    #[test]
    fn queue_change_and_disable_automix_preserve_current_playback_and_active_mix() {
        let rate = 48_000_u32;
        // Part 1: cancelling an unstarted plan preserves continuous playback past old planned_end.
        {
            let (mut deck_a, status_a) =
                make_tone_deck(rate, rate as usize * 3, 440.0, 1, None, 0.0, true);
            let (deck_b, _) =
                make_tone_deck(rate, rate as usize * 2, 330.0, 2, Some("tok-b"), 0.0, true);
            let mut clock_a = MixClock::parse(vec![[1.0, 1.0], [2.0, 2.0]]).unwrap();
            clock_a.outgoing = true;
            clock_a.handover = 0.5;
            clock_a.announce = 0.5;
            deck_a.clock = Some(Arc::new(clock_a));

            let (tx, rx) = mixer_command_channel(MIXER_COMMAND_CAPACITY);
            let shared = Arc::new(MixerSharedState::new(
                rate,
                1,
                "track-1.flac".into(),
                None,
                0.0,
                true,
            ));
            let analysis = AnalysisInput::new(rate, Arc::new(ReactiveState::new()));
            tx.push(MixerCommand::QueueNext(Box::new(deck_b))).unwrap();
            let mut mixer = DualDeckMixerSource::new(rate, rx, shared.clone(), analysis, deck_a);

            let mut pcm = Vec::new();
            for _ in 0..(rate as usize / 2) {
                pcm.push(mixer.next().unwrap());
                pcm.push(mixer.next().unwrap());
            }
            let mut opt_clock = mixer.current.clock.clone();
            let cont =
                cancel_decoder_mix_plan(rate, shared.position() as f64, &mut opt_clock, &status_a);
            tx.push(MixerCommand::CancelNext(cont)).unwrap();

            while let Some(l) = mixer.next() {
                pcm.push(l);
                pcm.push(mixer.next().unwrap());
            }
            assert_eq!(shared.active_session_id.load(Ordering::Relaxed), 1);
            assert!(shared.position() > 2.9);
            assert_no_clicks_or_silence(&pcm, rate, 0.12);
        }

        // Part 2: CancelUnstartedPlan / CancelNext during active fading does NOT abort the active mix.
        {
            let (mut deck_a, _) =
                make_tone_deck(rate, rate as usize * 3, 440.0, 1, None, 0.0, true);
            let (mut deck_b, _) =
                make_tone_deck(rate, rate as usize * 2, 330.0, 2, Some("tok-b"), 0.0, true);
            let mut clock_a = MixClock::parse(vec![[0.5, 0.5], [1.5, 1.5]]).unwrap();
            clock_a.outgoing = true;
            clock_a.handover = 0.3;
            clock_a.announce = 0.3;
            let clock_b = MixClock::parse(vec![[0.0, 0.0], [1.0, 1.0]]).unwrap();
            deck_a.clock = Some(Arc::new(clock_a));
            deck_b.clock = Some(Arc::new(clock_b));

            let (tx, rx) = mixer_command_channel(MIXER_COMMAND_CAPACITY);
            let shared = Arc::new(MixerSharedState::new(
                rate,
                1,
                "track-1.flac".into(),
                None,
                0.0,
                true,
            ));
            let analysis = AnalysisInput::new(rate, Arc::new(ReactiveState::new()));
            tx.push(MixerCommand::QueueNext(Box::new(deck_b))).unwrap();
            let mut mixer = DualDeckMixerSource::new(rate, rx, shared.clone(), analysis, deck_a);

            let mut pcm = Vec::new();
            for _ in 0..((rate as usize * 3) / 4) {
                pcm.push(mixer.next().unwrap());
                pcm.push(mixer.next().unwrap());
            }
            assert!(shared.mixing.load(Ordering::Relaxed));
            tx.push(MixerCommand::CancelUnstartedPlan(None)).unwrap();
            tx.push(MixerCommand::CancelNext(None)).unwrap();

            while let Some(l) = mixer.next() {
                pcm.push(l);
                pcm.push(mixer.next().unwrap());
            }
            assert_eq!(shared.active_session_id.load(Ordering::Relaxed), 2);
            assert!(!shared.mixing.load(Ordering::Relaxed));
            assert_no_clicks_or_silence(&pcm, rate, 0.12);
        }
    }

    #[test]
    fn mixer_command_queue_coalesces_paused_seeks_and_queue_edits() {
        let rate = 48_000_u32;
        let (tx, rx) = mixer_command_channel(MIXER_COMMAND_CAPACITY);

        for generation in 1..=50_u64 {
            let (_prod, consumer) = RingBuffer::<f32>::new(64);
            tx.push(MixerCommand::ReplaceCurrent {
                consumer,
                output_start: generation as f64,
                clock: None,
                generation,
            })
            .unwrap();
        }
        assert_eq!(tx.len(), 1);
        match rx.try_pop() {
            Some(MixerCommand::ReplaceCurrent { generation, .. }) => assert_eq!(generation, 50),
            _ => panic!("expected coalesced ReplaceCurrent"),
        }
        assert!(rx.try_pop().is_none());

        for idx in 1..=20_u64 {
            tx.push(MixerCommand::CancelNext(None)).unwrap();
            let (deck, _) = make_tone_deck(rate, 256, 440.0, idx, None, 0.0, false);
            tx.push(MixerCommand::QueueNext(Box::new(deck))).unwrap();
        }
        assert_eq!(tx.len(), 2);
        assert!(matches!(rx.try_pop(), Some(MixerCommand::CancelNext(None))));
        match rx.try_pop() {
            Some(MixerCommand::QueueNext(deck)) => assert_eq!(deck.session_id, 20),
            _ => panic!("expected latest QueueNext"),
        }
    }

    #[test]
    fn rejected_install_keeps_original_next_buffer_readable() {
        let rate = 48_000_u32;
        let (tx, rx) = mixer_command_channel(2);

        let (_p1, c1) = RingBuffer::<f32>::new(64);
        let (deck_b, _) = make_tone_deck(rate, 256, 440.0, 2, None, 0.0, false);
        tx.push(MixerCommand::ReplaceCurrent {
            consumer: c1,
            output_start: 1.0,
            clock: None,
            generation: 1,
        })
        .unwrap();
        tx.push(MixerCommand::QueueNext(Box::new(deck_b))).unwrap();
        assert!(!tx.can_accept(MixerCommandKind::InstallMixPlan));

        let (_p2, next_consumer) = RingBuffer::<f32>::new(64);
        let clock_a = Arc::new(MixClock::parse(vec![[0.0, 0.0], [1.0, 1.0]]).unwrap());
        let next_clock = Arc::new(MixClock::parse(vec![[0.0, 0.0], [1.0, 1.0]]).unwrap());
        assert!(
            tx.push(MixerCommand::InstallMixPlan {
                clock_a,
                incoming_gain: 1.0,
                next_consumer,
                next_status: Arc::new(DeckStatus::new()),
                next_clock,
                next_output_start: 0.0,
            })
            .is_err()
        );
        assert_eq!(tx.len(), 2);
        assert!(matches!(
            rx.try_pop(),
            Some(MixerCommand::ReplaceCurrent { .. })
        ));
        let Some(MixerCommand::QueueNext(mut next)) = rx.try_pop() else {
            panic!("original deck was lost");
        };
        assert_eq!(next.consumer.slots(), 512);
        assert_eq!(next.consumer.pop().unwrap(), 0.0);
        assert_eq!(next.consumer.pop().unwrap(), 0.0);
        assert!(next.consumer.pop().unwrap() > 0.0);
    }
}
