use std::f32::consts::PI;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use realfft::{RealFftPlanner, RealToComplex, num_complex::Complex};
use serde::Serialize;

pub type MelWeights = Vec<Vec<(usize, f32)>>;

#[derive(Debug, Clone, Serialize)]
pub struct BeatEvent {
    pub time: f64,
    pub probability: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AnchorEvent {
    pub time: f64,
    pub novelty: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrackAnalysis {
    pub version: u32,
    pub start: f64,
    pub end: f64,
    pub valid_start: f64,
    pub valid_end: f64,
    pub beats: Vec<BeatEvent>,
    pub downbeats: Vec<BeatEvent>,
    pub anchors: Vec<AnchorEvent>,
    pub rms: Vec<f64>,
    pub pulse: Vec<f64>,
    pub vocal_ratio: Vec<f64>,
}

pub fn load_mel_weights(models_dir: &Path) -> Result<MelWeights, String> {
    let path = models_dir.join("mel-filterbank.bin");
    let mut file = File::open(&path).map_err(|_| "Cannot read mel filterbank".to_string())?;
    let mut bytes = vec![0_u8; 513 * 128 * 4];
    file.read_exact(&mut bytes)
        .map_err(|_| "Cannot read mel filterbank".to_string())?;

    let mut result = vec![Vec::new(); 513];
    for (bin, row) in result.iter_mut().enumerate() {
        for band in 0..128 {
            let offset = (bin * 128 + band) * 4;
            let weight = f32::from_le_bytes([
                bytes[offset],
                bytes[offset + 1],
                bytes[offset + 2],
                bytes[offset + 3],
            ]);
            if weight != 0.0 {
                row.push((band, weight));
            }
        }
    }
    Ok(result)
}

pub struct Spectrum {
    fft: Arc<dyn RealToComplex<f32>>,
    input: Vec<f32>,
    window: Vec<f32>,
    output: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
}

impl Spectrum {
    pub fn new(size: usize) -> Self {
        let mut planner = RealFftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(size);
        let input = vec![0.0_f32; size];
        let output = fft.make_output_vec();
        let scratch = fft.make_scratch_vec();
        let window = (0..size)
            .map(|i| {
                (0.5 - 0.5 * (2.0 * std::f64::consts::PI * (i as f64) / (size as f64)).cos()) as f32
            })
            .collect();
        Self {
            fft,
            input,
            window,
            output,
            scratch,
        }
    }

    pub fn run(
        &mut self,
        signal: &[f32],
        frame: i32,
        hop: i32,
        channel: usize,
        channels: usize,
    ) -> &[Complex<f32>] {
        let size = self.input.len();
        let length = (signal.len() / channels) as i32;
        let first = frame * hop - (size as i32) / 2;

        if first >= 0 && first + (size as i32) <= length {
            let base = (first as usize) * channels + channel;
            for i in 0..size {
                self.input[i] = signal[base + i * channels] * self.window[i];
            }
        } else {
            // Reflect padding matches the ONNX preprocessing contract at the edges.
            for i in 0..size {
                let mut pos = first + (i as i32);
                while pos < 0 || pos >= length {
                    pos = if pos < 0 { -pos } else { 2 * length - 2 - pos };
                }
                self.input[i] = signal[(pos as usize) * channels + channel] * self.window[i];
            }
        }

        self.fft
            .process_with_scratch(&mut self.input, &mut self.output, &mut self.scratch)
            .expect("RDFT length matches planner");
        &self.output
    }
}

pub fn compute_mel_spectrogram(mono: &[f32], mel_weights: &MelWeights) -> (Vec<f32>, usize) {
    let frames = mono.len() / 441 + 1;
    let mut mel = vec![0.0_f32; frames * 128];
    let mut fft = Spectrum::new(1024);

    for i in 0..frames {
        let spectrum = fft.run(mono, i as i32, 441, 0, 1);
        for (bin, c) in spectrum.iter().enumerate() {
            if mel_weights[bin].is_empty() {
                continue;
            }
            let value = c.re.hypot(c.im) / 32.0;
            for &(band, weight) in &mel_weights[bin] {
                mel[i * 128 + band] += value * weight;
            }
        }
        for band in 0..128 {
            let idx = i * 128 + band;
            mel[idx] = (1000.0 * mel[idx]).ln_1p();
        }
    }

    (mel, frames)
}

pub fn compute_rms(mono: &[f32]) -> Vec<f64> {
    let mut rms = Vec::with_capacity(mono.len() / 2205);
    let mut first = 0;
    while first + 2205 <= mono.len() {
        let mut power = 0.0_f64;
        for &s in &mono[first..first + 2205] {
            let v = s as f64;
            power += v * v;
        }
        rms.push((power / 2205.0).sqrt());
        first += 2205;
    }
    rms
}

pub fn compute_pulse(mel: &[f32], frames: usize, rms_count: usize) -> Vec<f64> {
    let mut onset = vec![0.0_f64; frames];
    for i in 1..frames {
        let mut sum = 0.0_f64;
        for band in 0..128 {
            let diff = mel[i * 128 + band] - mel[(i - 1) * 128 + band];
            if diff > 0.0 {
                sum += diff as f64;
            }
        }
        onset[i] = sum;
    }

    let mut rise = vec![0.0_f64; frames];
    for i in 0..frames {
        let lo = i.saturating_sub(25);
        let hi = (i + 25).min(frames);
        let sum: f64 = onset[lo..hi].iter().sum();
        rise[i] = onset[i] - sum / ((hi - lo) as f64);
    }

    let mut pulse = Vec::with_capacity(rms_count);
    for k in 0..rms_count {
        let centre = k * 5 + 2;
        let lo = centre.saturating_sub(200);
        let hi = (centre + 200).min(frames);
        if hi - lo < 100 {
            pulse.push(0.0);
            continue;
        }
        let n = (hi - lo) as f64;
        let mean = rise[lo..hi].iter().sum::<f64>() / n;
        let zero: f64 = rise[lo..hi].iter().map(|&r| (r - mean) * (r - mean)).sum();
        let mut best = 0.0_f64;
        for lag in 15..=50 {
            let mut sum = 0.0_f64;
            for i in lo..(hi - lag) {
                sum += (rise[i] - mean) * (rise[i + lag] - mean);
            }
            if zero > 0.0 {
                best = best.max(sum / zero);
            }
        }
        pulse.push(best.clamp(0.0, 1.0));
    }
    pulse
}

pub fn extract_events(logits: &[f32], start: f64) -> Vec<BeatEvent> {
    let mut result = Vec::new();
    let mut group: Vec<usize> = Vec::new();

    let flush = |group: &mut Vec<usize>, result: &mut Vec<BeatEvent>| {
        if group.is_empty() {
            return;
        }
        let center: f64 = group.iter().map(|&i| i as f64).sum();
        let index = group[group.len() / 2];
        result.push(BeatEvent {
            time: start + center / (group.len() as f64) / 50.0,
            probability: 1.0 / (1.0 + (-logits[index] as f64).exp()),
        });
        group.clear();
    };

    for i in 0..logits.len() {
        let first = i.saturating_sub(3);
        let last = (i + 4).min(logits.len());
        let window_max = logits[first..last]
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, f32::max);
        if logits[i] > 0.0 && logits[i] == window_max {
            if let Some(&back) = group.last()
                && i != back + 1
            {
                flush(&mut group, &mut result);
            }
            group.push(i);
        }
    }
    flush(&mut group, &mut result);
    result
}

pub fn snap_downbeats(downbeats: &mut [BeatEvent], beats: &[BeatEvent]) {
    for beat in downbeats.iter_mut() {
        let mut nearest = 1e10_f64;
        let mut position = beat.time;
        for candidate in beats {
            let distance = (candidate.time - beat.time).abs();
            if distance < nearest {
                nearest = distance;
                position = candidate.time;
            }
        }
        if nearest <= 0.15 {
            beat.time = position;
        } else {
            beat.probability = 0.0;
        }
    }
}

pub fn compute_anchors(
    downbeats: &[BeatEvent],
    mel: &[f32],
    start: f64,
    duration: f64,
) -> Vec<AnchorEvent> {
    let mut anchors = Vec::new();
    for beat in downbeats {
        if beat.time < start + 4.0 || beat.time > start + duration - 4.0 || beat.probability < 0.7 {
            continue;
        }
        let at = ((beat.time - start) * 50.0) as isize;
        let mut novelty = 0.0_f64;
        for band in 0..128 {
            let mut before = 0.0_f64;
            let mut after = 0.0_f64;
            for j in 0..150_isize {
                let b_idx = ((at - 150 + j) as usize) * 128 + band;
                let a_idx = ((at + j) as usize) * 128 + band;
                before += mel[b_idx] as f64;
                after += mel[a_idx] as f64;
            }
            novelty += (after - before).abs() / 150.0;
        }
        anchors.push(AnchorEvent {
            time: beat.time,
            novelty: novelty / 128.0,
        });
    }
    anchors
}

pub fn compute_vocal_ratios(vocals: &[f64], mixture: &[f64], rms_count: usize) -> Vec<f64> {
    let count = vocals.len();
    let mut smoothed_v = vec![0.0_f64; count];
    let mut smoothed_m = vec![0.0_f64; count];
    for i in 0..count {
        let lo = i.saturating_sub(9);
        let hi = (i + 10).min(count);
        let mut v = 0.0;
        let mut m = 0.0;
        for j in lo..hi {
            v += vocals[j] / 19.0;
            m += mixture[j] / 19.0;
        }
        smoothed_v[i] = v;
        smoothed_m[i] = m;
    }

    let max_power = smoothed_m.iter().copied().fold(0.0_f64, f64::max);
    let threshold = (max_power * 0.01).max(1e-9);
    let ratios: Vec<f64> = (0..count)
        .map(|i| {
            if smoothed_m[i] > threshold {
                (smoothed_v[i] / smoothed_m[i]).clamp(0.0, 1.0)
            } else {
                0.0
            }
        })
        .collect();

    let mut voice = Vec::with_capacity(rms_count);
    for i in 0..rms_count {
        let at = ((i as f64) * 4410.0 / 1024.0).min((count - 1) as f64);
        let first = at as usize;
        let last = (count - 1).min(first + 1);
        voice.push(ratios[first] + (ratios[last] - ratios[first]) * (at - (first as f64)));
    }
    voice
}

#[allow(dead_code)]
fn _unused_pi() -> f32 {
    PI
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spectrum_reflect_padding_handles_boundary_frames() {
        let signal = vec![1.0_f32, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        let mut spec = Spectrum::new(8);
        let out = spec.run(&signal, 0, 4, 0, 1);
        assert_eq!(out.len(), 5);
        assert!(out.iter().all(|c| c.re.is_finite() && c.im.is_finite()));
    }

    #[test]
    fn events_merge_contiguous_plateaus_and_apply_sigmoid() {
        let mut logits = vec![-2.0_f32; 30];
        logits[10] = 2.0;
        logits[11] = 2.0;
        logits[20] = 0.5;
        let events = extract_events(&logits, 10.0);
        assert_eq!(events.len(), 2);
        assert!((events[0].time - (10.0 + 10.5 / 50.0)).abs() < 1e-6);
        assert!((events[0].probability - 1.0 / (1.0 + (-2.0_f64).exp())).abs() < 1e-6);
        assert!((events[1].time - (10.0 + 20.0 / 50.0)).abs() < 1e-6);
    }

    #[test]
    fn rms_and_pulse_have_expected_lengths_and_range() {
        let mono: Vec<f32> = (0..22050 * 8)
            .map(|i| if i % 11025 < 500 { 0.8 } else { 0.05 })
            .collect();
        let rms = compute_rms(&mono);
        assert_eq!(rms.len(), 80);
        assert!(rms.iter().all(|&v| v > 0.0));

        let mel_weights = vec![Vec::new(); 513];
        let (mel, frames) = compute_mel_spectrogram(&mono, &mel_weights);
        let pulse = compute_pulse(&mel, frames, rms.len());
        assert_eq!(pulse.len(), rms.len());
        assert!(pulse.iter().all(|&p| (0.0..=1.0).contains(&p)));
    }

    #[test]
    fn snap_downbeats_zeros_unmatched_downbeat() {
        let beats = vec![BeatEvent {
            time: 1.0,
            probability: 0.9,
        }];
        let mut downbeats = vec![
            BeatEvent {
                time: 1.05,
                probability: 0.8,
            },
            BeatEvent {
                time: 2.0,
                probability: 0.8,
            },
        ];
        snap_downbeats(&mut downbeats, &beats);
        assert!((downbeats[0].time - 1.0).abs() < 1e-9);
        assert!((downbeats[0].probability - 0.8).abs() < 1e-9);
        assert_eq!(downbeats[1].probability, 0.0);
    }
}
