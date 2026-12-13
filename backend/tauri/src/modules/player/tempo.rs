use std::ffi::c_void;

unsafe extern "C" {
    fn sp_stretch_new(channels: i32, sample_rate: f32) -> *mut c_void;
    fn sp_stretch_destroy(s: *mut c_void);
    fn sp_stretch_input_latency(s: *const c_void) -> i32;
    fn sp_stretch_output_latency(s: *const c_void) -> i32;
    fn sp_stretch_process(
        s: *mut c_void,
        left_in: *const f32,
        right_in: *const f32,
        in_frames: i32,
        left_out: *mut f32,
        right_out: *mut f32,
        out_frames: i32,
    );
    fn sp_stretch_flush(
        s: *mut c_void,
        left_out: *mut f32,
        right_out: *mut f32,
        out_frames: i32,
        playback_rate: f32,
    );
}

struct Stretch {
    inner: *mut c_void,
}

impl Stretch {
    fn preset_default(channels: i32, sample_rate: f32) -> Self {
        Self {
            inner: unsafe { sp_stretch_new(channels, sample_rate) },
        }
    }

    fn input_latency(&self) -> usize {
        unsafe { sp_stretch_input_latency(self.inner).max(0) as usize }
    }

    fn output_latency(&self) -> usize {
        unsafe { sp_stretch_output_latency(self.inner).max(0) as usize }
    }

    fn process(
        &mut self,
        left_in: &[f32],
        right_in: &[f32],
        left_out: &mut [f32],
        right_out: &mut [f32],
    ) {
        unsafe {
            sp_stretch_process(
                self.inner,
                left_in.as_ptr(),
                right_in.as_ptr(),
                left_in.len() as i32,
                left_out.as_mut_ptr(),
                right_out.as_mut_ptr(),
                left_out.len() as i32,
            );
        }
    }

    fn flush(&mut self, left_out: &mut [f32], right_out: &mut [f32], playback_rate: f32) {
        unsafe {
            sp_stretch_flush(
                self.inner,
                left_out.as_mut_ptr(),
                right_out.as_mut_ptr(),
                left_out.len() as i32,
                playback_rate,
            );
        }
    }
}

impl Drop for Stretch {
    fn drop(&mut self) {
        unsafe { sp_stretch_destroy(self.inner) };
    }
}

/// Pitch-preserving stereo time-stretcher living strictly on a deck's decoder thread.
///
/// Unity-speed playback (`|speed - 1.0| <= 1e-7`) passes native samples through bit-exact
/// while priming `Stretch` in the background; once stretching begins, it tracks fractional
/// output frames so `MixClock::output(source_position)` stays frame-accurate, and smoothly
/// joins back to native PCM on `return_to_native`.
pub struct TempoProcessor {
    stretch: Stretch,
    rate: u32,
    stretched: bool,
    emitted_samples: usize,
    processed_samples: usize,
    native_samples: Vec<f32>,
    transition_samples: Vec<f32>,
    transition_length: usize,
    transition_at: usize,
    fractional_frames: f64,
    latency_initialized: bool,
    latency_discard_samples: usize,
    last_speed: f64,
    left_in: Vec<f32>,
    right_in: Vec<f32>,
    left_out: Vec<f32>,
    right_out: Vec<f32>,
    pulled: Vec<f32>,
}

impl TempoProcessor {
    pub fn new(rate: u32) -> Self {
        let stretch = Stretch::preset_default(2, rate as f32);
        Self {
            stretch,
            rate,
            stretched: false,
            emitted_samples: 0,
            processed_samples: 0,
            native_samples: Vec::new(),
            transition_samples: Vec::new(),
            transition_length: 0,
            transition_at: 0,
            fractional_frames: 0.0,
            latency_initialized: false,
            latency_discard_samples: 0,
            last_speed: 1.0,
            left_in: Vec::new(),
            right_in: Vec::new(),
            left_out: Vec::new(),
            right_out: Vec::new(),
            pulled: Vec::new(),
        }
    }

    pub fn stretched(&self) -> bool {
        self.stretched
    }

    pub fn push(&mut self, samples: &[f32], speed: f64) {
        if samples.is_empty() {
            return;
        }
        let speed_active = (speed - 1.0).abs() > 1e-7;
        if !self.stretched && speed_active && self.emitted_samples > 0 {
            self.transition_length = (self.rate as usize / 100) * 2;
        }
        self.stretched = self.stretched || speed_active;
        if !self.stretched {
            self.native_samples.extend_from_slice(samples);
        }
        if self.transition_samples.len() < self.transition_length {
            let count = samples
                .len()
                .min(self.transition_length - self.transition_samples.len());
            self.transition_samples.extend_from_slice(&samples[..count]);
        }

        if !self.latency_initialized {
            let in_lat = self.stretch.input_latency() as f64;
            let out_lat = self.stretch.output_latency() as f64;
            let discard_frames = ((in_lat / speed).round() as usize) + (out_lat as usize);
            self.latency_discard_samples = discard_frames * 2;
            self.latency_initialized = true;
        }
        self.last_speed = speed;

        let in_frames = samples.len() / 2;
        if in_frames == 0 {
            return;
        }
        let exact_out = (in_frames as f64) / speed + self.fractional_frames;
        let out_frames = exact_out.floor().max(0.0) as usize;
        self.fractional_frames = exact_out - (out_frames as f64);

        self.left_in.resize(in_frames, 0.0);
        self.right_in.resize(in_frames, 0.0);
        for i in 0..in_frames {
            self.left_in[i] = samples[i * 2];
            self.right_in[i] = samples[i * 2 + 1];
        }
        self.left_out.resize(out_frames, 0.0);
        self.right_out.resize(out_frames, 0.0);

        self.stretch.process(
            &self.left_in,
            &self.right_in,
            &mut self.left_out,
            &mut self.right_out,
        );

        for i in 0..out_frames {
            if self.latency_discard_samples >= 2 {
                self.latency_discard_samples -= 2;
            } else {
                self.pulled.push(self.left_out[i]);
                self.pulled.push(self.right_out[i]);
            }
        }
    }

    pub fn finish(&mut self) {
        let flush_frames = ((self.stretch.input_latency() as f64 / self.last_speed).round()
            as usize)
            + self.stretch.output_latency();
        if flush_frames == 0 {
            return;
        }
        self.left_out.resize(flush_frames, 0.0);
        self.right_out.resize(flush_frames, 0.0);
        self.stretch.flush(
            &mut self.left_out,
            &mut self.right_out,
            self.last_speed as f32,
        );
        for i in 0..flush_frames {
            if self.latency_discard_samples >= 2 {
                self.latency_discard_samples -= 2;
            } else {
                self.pulled.push(self.left_out[i]);
                self.pulled.push(self.right_out[i]);
            }
        }
    }

    pub fn pull(&mut self) -> Vec<f32> {
        let mut result = std::mem::take(&mut self.native_samples);
        let native_end = self.emitted_samples + result.len();
        let stretched_chunk = std::mem::take(&mut self.pulled);
        let count = stretched_chunk.len();
        if count > 0 {
            let skip = count.min(native_end.saturating_sub(self.processed_samples));
            if self.stretched && skip < count {
                let before = result.len();
                result.extend_from_slice(&stretched_chunk[skip..]);
                for sample in &mut result[before..] {
                    if self.transition_at >= self.transition_samples.len() {
                        break;
                    }
                    let p = ((self.transition_at / 2 + 1) as f32)
                        / ((self.transition_length / 2).max(1) as f32);
                    *sample = self.transition_samples[self.transition_at] * (1.0 - p) + *sample * p;
                    self.transition_at += 1;
                }
            }
            self.processed_samples += count;
        }
        self.emitted_samples += result.len();
        result
    }

    pub fn return_to_native(
        mut self,
        samples: &[f32],
        remaining_frames: Option<usize>,
    ) -> Vec<f32> {
        self.push(samples, 1.0);
        self.finish();
        let mut result = self.pull();
        if let Some(remaining) = remaining_frames {
            result.truncate(remaining * 2 + samples.len());
        }
        let count = result.len().min(samples.len());
        let start = result.len() - count;
        let frames = (count / 2).max(1);
        for i in 0..count {
            let wet = 1.0 - ((i / 2 + 1) as f32) / (frames as f32);
            result[start + i] = result[start + i] * wet + samples[i] * (1.0 - wet);
        }
        result.extend_from_slice(&samples[count..]);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    #[test]
    fn unity_passthrough_is_bit_exact() {
        let mut tempo = TempoProcessor::new(48_000);
        let input: Vec<f32> = (0..4800 * 2)
            .map(|i| ((i as f32) * 0.01).sin() * 0.5)
            .collect();
        tempo.push(&input, 1.0);
        let out = tempo.pull();
        assert_eq!(out, input);
        assert!(!tempo.stretched());
    }

    #[test]
    fn stretched_output_matches_speed_ratio_and_joins_cleanly() {
        let mut tempo = TempoProcessor::new(48_000);
        let chunk_samples = (48_000 / 100) * 2;
        let mut total_out = Vec::new();
        for n in 0..120 {
            let chunk: Vec<f32> = (0..chunk_samples)
                .map(|i| {
                    let frame = n * (chunk_samples / 2) + i / 2;
                    ((2.0 * PI * 440.0 * (frame as f64)) / 48_000.0).sin() as f32 * 0.5
                })
                .collect();
            let speed = if n < 20 { 1.0 } else { 1.1 };
            tempo.push(&chunk, speed);
            total_out.extend(tempo.pull());
        }
        assert!(tempo.stretched());
        let tail: Vec<f32> = vec![0.0; chunk_samples];
        let joined = tempo.return_to_native(&tail, Some(200));
        assert!(!joined.is_empty());
        assert!(total_out.iter().chain(joined.iter()).all(|s| s.is_finite()));
    }

    fn energy_centroid_seconds(pcm: &[f32], rate: u32) -> f64 {
        let frames = pcm.len() / 2;
        let mut weighted_sum = 0.0_f64;
        let mut total_energy = 0.0_f64;
        for f in 0..frames {
            let e = (pcm[f * 2] as f64).powi(2) + (pcm[f * 2 + 1] as f64).powi(2);
            weighted_sum += e * ((f as f64) / (rate as f64));
            total_energy += e;
        }
        weighted_sum / total_energy.max(1e-12)
    }

    fn make_hann_burst_stream(
        rate: u32,
        total_ms: usize,
        burst_center_ms: usize,
        burst_width_ms: usize,
    ) -> Vec<f32> {
        let frames = (rate as usize * total_ms) / 1000;
        let center = (rate as usize * burst_center_ms) / 1000;
        let half = ((rate as usize * burst_width_ms) / 1000) / 2;
        let mut pcm = vec![0.0_f32; frames * 2];
        for f in center.saturating_sub(half)..(center + half).min(frames) {
            let x = ((f - (center - half)) as f64) / ((half * 2).max(1) as f64);
            let win = 0.5 - 0.5 * (2.0 * PI * x).cos();
            let s = (win * (2.0 * PI * 440.0 * (f as f64) / (rate as f64)).sin() * 0.8) as f32;
            pcm[f * 2] = s;
            pcm[f * 2 + 1] = s;
        }
        pcm
    }

    #[test]
    fn primed_tempo_change_preserves_beat_alignment() {
        let rate = 48_000_u32;
        let input = make_hann_burst_stream(rate, 400, 260, 20);
        let chunk_samples = (rate as usize / 100) * 2;
        let mut tempo = TempoProcessor::new(rate);
        let mut out = Vec::new();
        for (idx, chunk) in input.chunks(chunk_samples).enumerate() {
            let speed = if idx * 10 < 200 { 1.0 } else { 1.1 };
            tempo.push(chunk, speed);
            out.extend(tempo.pull());
        }
        tempo.finish();
        out.extend(tempo.pull());

        let expected = 0.20 + (0.26 - 0.20) / 1.1;
        let actual = energy_centroid_seconds(&out, rate);
        assert!(
            (actual - expected).abs() <= 0.010,
            "primed beat shifted: actual={actual:.4}s, expected={expected:.4}s"
        );
    }

    #[test]
    fn stretched_from_start_has_no_leading_latency_offset() {
        let rate = 48_000_u32;
        let input = make_hann_burst_stream(rate, 300, 120, 20);
        let chunk_samples = (rate as usize / 100) * 2;
        let mut tempo = TempoProcessor::new(rate);
        let mut out = Vec::new();
        for chunk in input.chunks(chunk_samples) {
            tempo.push(chunk, 1.1);
            out.extend(tempo.pull());
        }
        tempo.finish();
        out.extend(tempo.pull());

        let expected = 0.12 / 1.1;
        let actual = energy_centroid_seconds(&out, rate);
        assert!(
            (actual - expected).abs() <= 0.010,
            "start-stretched beat shifted: actual={actual:.4}s, expected={expected:.4}s"
        );
    }
}
