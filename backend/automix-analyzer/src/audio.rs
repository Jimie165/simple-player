use std::fs::File;
use std::time::Duration;

use rodio::{Decoder, Source};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

/// Decodes a segment `[start, start + seconds]` from `file` as interleaved stereo `f32`
/// at its native sample rate, returning `(stereo_samples, sample_rate)`.
pub fn decode_stereo_segment(
    file: &str,
    start: f64,
    seconds: f64,
) -> Result<(Vec<f32>, u32), String> {
    let opened = File::open(file).map_err(|e| format!("Failed to open audio file: {e}"))?;
    let mut decoder =
        Decoder::try_from(opened).map_err(|e| format!("Failed to decode audio file: {e}"))?;
    let rate = decoder.sample_rate().get();
    let channels = decoder.channels().get() as usize;
    if rate == 0 || channels == 0 {
        return Err("Invalid audio stream parameters".to_string());
    }

    let mut remaining_skip_samples = 0usize;
    if start > 0.0 {
        let target = Duration::from_secs_f64(start);
        if decoder.try_seek(target).is_err() {
            remaining_skip_samples = (start * rate as f64).round() as usize * channels;
        }
    }

    let target_frames = (seconds * rate as f64).floor() as usize;
    let mut stereo = Vec::with_capacity(target_frames.saturating_mul(2));
    let mut frame_buf = vec![0.0_f32; channels];
    let mut ch = 0usize;

    for sample in decoder {
        if remaining_skip_samples > 0 {
            remaining_skip_samples -= 1;
            continue;
        }
        frame_buf[ch] = sample;
        ch += 1;
        if ch == channels {
            ch = 0;
            let left = frame_buf[0];
            let right = if channels > 1 { frame_buf[1] } else { left };
            stereo.push(left);
            stereo.push(right);
            if stereo.len() / 2 >= target_frames {
                break;
            }
        }
    }

    if stereo.len() < (rate as usize) * 4 {
        return Err("Insufficient decoded context".to_string());
    }

    Ok((stereo, rate))
}

/// Resamples interleaved stereo `f32` audio from `from_rate` to `to_rate` using `rubato`'s
/// synchronous FFT resampler.
pub fn resample_stereo(
    stereo: &[f32],
    from_rate: u32,
    to_rate: u32,
    seconds: f64,
) -> Result<Vec<f32>, String> {
    if from_rate == to_rate {
        let limit = ((seconds * to_rate as f64) as usize * 2).min(stereo.len());
        return Ok(stereo[..limit].to_vec());
    }

    let total_in_frames = stereo.len() / 2;
    let chunk_size = 1024usize;
    let mut resampler = Fft::<f32>::new(
        from_rate as usize,
        to_rate as usize,
        chunk_size,
        2,
        FixedSync::Input,
    )
    .map_err(|e| format!("Failed to construct resampler: {e}"))?;

    let in_adapter = InterleavedSlice::new(stereo, 2, total_in_frames)
        .map_err(|e| format!("Invalid input audio buffer: {e}"))?;
    let resampled = resampler
        .process_all(&in_adapter, total_in_frames, None)
        .map_err(|e| format!("Resampling failed: {e}"))?;

    let mut trimmed = resampled.take_data();
    let limit = (seconds * to_rate as f64) as usize * 2;
    if trimmed.len() > limit {
        trimmed.truncate(limit);
    }
    if trimmed.len() < (to_rate as usize) * 4 {
        return Err("Insufficient decoded context".to_string());
    }
    Ok(trimmed)
}

/// Mixes interleaved stereo to mono using `0.70710678` (1/sqrt(2)) sum scaling,
/// matching `automix_analysis.cpp`.
pub fn stereo_to_mono_scaled(stereo: &[f32]) -> Vec<f32> {
    let frames = stereo.len() / 2;
    let mut mono = Vec::with_capacity(frames);
    for i in 0..frames {
        mono.push((stereo[i * 2] + stereo[i * 2 + 1]) * 0.707_106_77_f32);
    }
    mono
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resample_stereo_preserves_impulse_timing_without_delay_shift() {
        for &(from_rate, to_rate) in &[(44_100, 22_050), (48_000, 22_050), (48_000, 44_100)] {
            let secs = 6.0;
            let in_frames = (secs * from_rate as f64) as usize;
            let mut stereo = vec![0.0_f32; in_frames * 2];
            let peak_in_frame = (2.0 * from_rate as f64) as usize;
            stereo[peak_in_frame * 2] = 1.0;
            stereo[peak_in_frame * 2 + 1] = 1.0;

            let out = resample_stereo(&stereo, from_rate, to_rate, secs)
                .expect("resample_stereo should succeed");
            let out_frames = out.len() / 2;
            let expected_frames = (secs * to_rate as f64) as usize;
            assert!(
                out_frames.abs_diff(expected_frames) <= 8,
                "{from_rate}->{to_rate}: out_frames={out_frames}, expected={expected_frames}"
            );

            let (peak_idx, _) = out
                .iter()
                .step_by(2)
                .enumerate()
                .max_by(|a, b| a.1.abs().partial_cmp(&b.1.abs()).unwrap())
                .unwrap();
            let peak_time = (peak_idx as f64) / (to_rate as f64);
            assert!(
                (peak_time - 2.0).abs() <= 0.005,
                "{from_rate}->{to_rate}: peak_time={peak_time}"
            );
        }
    }
}
