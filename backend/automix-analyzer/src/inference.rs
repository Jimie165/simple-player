use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ort::environment::Environment;
#[cfg(target_os = "windows")]
use ort::ep;
#[cfg(target_os = "windows")]
use ort::ep::directml::{DeviceFilter, PerformancePreference};
use ort::session::Session;
use ort::session::builder::{GraphOptimizationLevel, SessionBuilder};
use ort::value::TensorRef;

use crate::audio::{decode_stereo_segment, resample_stereo, stereo_to_mono_scaled};
use crate::dsp::{
    MelWeights, Spectrum, TrackAnalysis, compute_anchors, compute_mel_spectrogram, compute_pulse,
    compute_rms, compute_vocal_ratios, extract_events, load_mel_weights, snap_downbeats,
};
use crate::platform::late_desktop_frames;

pub struct Network {
    pub session: Session,
    pub gpu: bool,
}

pub struct Models {
    pub mel: MelWeights,
    pub beat: Network,
    pub vocal: Network,
    next_gpu_run: Option<Instant>,
    late_at_completion: Option<u64>,
}

fn onnxruntime_library_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "onnxruntime.dll"
    } else if cfg!(target_os = "macos") {
        "libonnxruntime.dylib"
    } else {
        "libonnxruntime.so"
    }
}

fn find_onnxruntime_library(
    models_dir: &Path,
    runtime_dir: Option<&Path>,
) -> Result<PathBuf, String> {
    let lib_name = onnxruntime_library_name();
    let mut candidates = Vec::new();
    if let Some(dir) = runtime_dir {
        candidates.push(dir.join(lib_name));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join(lib_name));
    }
    candidates.push(models_dir.join(lib_name));

    candidates
        .into_iter()
        .find(|p| p.exists())
        .ok_or_else(|| format!("{lib_name} not found in runtime, executable, or models directory"))
}

pub fn init_ort_environment(
    models_dir: &Path,
    runtime_dir: Option<&Path>,
) -> Result<Environment, String> {
    let lib_path = find_onnxruntime_library(models_dir, runtime_dir)?;
    let builder = ort::init_from(&lib_path)
        .map_err(|e| format!("Cannot load ONNX Runtime from {}: {e}", lib_path.display()))?;
    let env = builder
        .with_name("simple-player-automix")
        .build()
        .map_err(|e| format!("Cannot initialize ONNX Runtime environment: {e}"))?;
    env.set_log_level(ort::logging::LogLevel::Error);
    Ok(env)
}

fn analysis_options(env: &Environment) -> ort::Result<SessionBuilder> {
    Ok(Session::builder(env)?
        .with_intra_threads(2)?
        .with_parallel_execution(false)?
        .with_optimization_level(GraphOptimizationLevel::Level3)?
        .with_config_entry("session.intra_op.allow_spinning", "0")?)
}

#[cfg(target_os = "windows")]
fn load_network(env: &Environment, file: &Path, fixed: &[(&str, i64)]) -> ort::Result<Network> {
    let try_dml = || -> ort::Result<Network> {
        let mut builder = analysis_options(env)?.with_memory_pattern(false)?;
        for &(name, value) in fixed {
            builder = builder.with_dimension_override(name, value)?;
        }
        let dml = ep::DirectML::default()
            .with_performance_preference(PerformancePreference::HighPerformance)
            .with_device_filter(DeviceFilter::Gpu)
            .build()
            .error_on_failure();
        let session = builder
            .with_execution_providers([dml])?
            .commit_from_file(file)?;
        Ok(Network { session, gpu: true })
    };

    match try_dml() {
        Ok(net) => Ok(net),
        Err(err) => {
            let name = file
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            eprintln!("DirectML unavailable for {name}, using CPU: {err}");
            let session = analysis_options(env)?.commit_from_file(file)?;
            Ok(Network {
                session,
                gpu: false,
            })
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn load_network(env: &Environment, file: &Path, _fixed: &[(&str, i64)]) -> ort::Result<Network> {
    let session = analysis_options(env)?.commit_from_file(file)?;
    Ok(Network {
        session,
        gpu: false,
    })
}

impl Models {
    pub fn load(env: &Environment, models_dir: &Path) -> Result<Self, String> {
        let mel = load_mel_weights(models_dir)?;
        let beat = load_network(
            env,
            &models_dir.join("beat_this.onnx"),
            &[("windows", 1), ("frames", 1500)],
        )
        .map_err(|e| format!("Cannot load beat_this.onnx: {e}"))?;
        let vocal = load_network(
            env,
            &models_dir.join("UVR-MDX-NET-Voc_FT.onnx"),
            &[("batch_size", 1)],
        )
        .map_err(|e| format!("Cannot load UVR-MDX-NET-Voc_FT.onnx: {e}"))?;

        Ok(Self {
            mel,
            beat,
            vocal,
            next_gpu_run: None,
            late_at_completion: None,
        })
    }

    fn wait_for_gpu_budget(&mut self) {
        let Some(next_run) = self.next_gpu_run else {
            return;
        };
        let now = Instant::now();
        if now < next_run {
            std::thread::sleep(next_run - now);
        }
        let limit = next_run + Duration::from_millis(250);
        while let Some(prev_late) = self.late_at_completion {
            let now = Instant::now();
            if now >= limit {
                break;
            }
            let Some(late) = late_desktop_frames() else {
                break;
            };
            if late <= prev_late {
                break;
            }
            self.late_at_completion = Some(late);
            let wake = (now + Duration::from_millis(50)).min(limit);
            if wake > now {
                std::thread::sleep(wake - now);
            }
        }
    }

    fn record_gpu_run(&mut self, elapsed: Duration) {
        let end = Instant::now();
        self.next_gpu_run = Some(end + elapsed * 2);
        self.late_at_completion = late_desktop_frames();
    }
}

pub fn analyze_track(
    file: &str,
    models: &mut Models,
    start: f64,
    seconds: f64,
) -> Result<TrackAnalysis, ort::Error> {
    let (decoded_stereo, decoded_rate) =
        decode_stereo_segment(file, start, seconds).map_err(ort::Error::new)?;

    let stereo_22k =
        resample_stereo(&decoded_stereo, decoded_rate, 22_050, seconds).map_err(ort::Error::new)?;
    let mono = stereo_to_mono_scaled(&stereo_22k);
    let duration = (mono.len() as f64) / 22_050.0;

    let (mel, frames) = compute_mel_spectrogram(&mono, &models.mel);
    let mut logits = [vec![0.0_f32; frames], vec![0.0_f32; frames]];
    {
        let mut chunk = vec![0.0_f32; 1500 * 128];
        let mut first = -6_i32;
        while first < (frames as i32) - 6 {
            chunk.fill(0.0);
            let lo = first.max(0);
            let hi = (first + 1500).min(frames as i32);
            for i in lo..hi {
                let src = (i as usize) * 128;
                let dst = ((i - first) as usize) * 128;
                chunk[dst..dst + 128].copy_from_slice(&mel[src..src + 128]);
            }

            let is_gpu = models.beat.gpu;
            if is_gpu {
                models.wait_for_gpu_budget();
            }
            let tensor = TensorRef::from_array_view(([1_usize, 1500, 128], &*chunk))?;
            let begin = Instant::now();
            let elapsed = {
                let outputs = models.beat.session.run(ort::inputs!["spect" => tensor])?;
                let elapsed = begin.elapsed();
                for (row, out_name) in ["beat", "downbeat"].iter().enumerate() {
                    let (_shape, values) = outputs[*out_name].try_extract_tensor::<f32>()?;
                    if values.len() != 1500 {
                        return Err(ort::Error::new("Unexpected beat model output"));
                    }
                    let out_lo = (first + 6).max(0);
                    let out_hi = (first + 1494).min(frames as i32);
                    for i in out_lo..out_hi {
                        logits[row][i as usize] = values[(i - first) as usize];
                    }
                }
                elapsed
            };
            if is_gpu {
                models.record_gpu_run(elapsed);
            }

            first += 1488;
        }
    }

    let rms = compute_rms(&mono);
    let pulse = compute_pulse(&mel, frames, rms.len());
    let beats = extract_events(&logits[0], start);
    let mut downbeats = extract_events(&logits[1], start);
    snap_downbeats(&mut downbeats, &beats);
    let anchors = compute_anchors(&downbeats, &mel, start, duration);

    let stereo = resample_stereo(&decoded_stereo, decoded_rate, 44_100, duration)
        .map_err(ort::Error::new)?;
    let count = stereo.len() / 2 / 1024 + 1;
    let mut vocals = vec![0.0_f64; count];
    let mut mixture = vec![0.0_f64; count];
    {
        let mut vocal_fft = Spectrum::new(7680);
        let mut block = vec![0.0_f32; 4 * 3072 * 256];
        let peak = stereo.iter().fold(1e-9_f32, |acc, &v| acc.max(v.abs()));
        let scale = (0.9_f32 / peak).min(1.0);

        let mut first = 0_i32;
        while first < count as i32 {
            block.fill(0.0);
            for frame in 0..256_i32 {
                let index = first - 16 + frame;
                if index < 0 || index >= count as i32 {
                    continue;
                }
                for channel in 0..2_usize {
                    let spectrum = vocal_fft.run(&stereo, index, 1024, channel, 2);
                    for bin in 3..3072_usize {
                        let re_idx = (channel * 2 * 3072 + bin) * 256 + (frame as usize);
                        let im_idx = ((channel * 2 + 1) * 3072 + bin) * 256 + (frame as usize);
                        block[re_idx] = spectrum[bin].re * scale;
                        block[im_idx] = spectrum[bin].im * scale;
                    }
                }
            }

            let is_gpu = models.vocal.gpu;
            if is_gpu {
                models.wait_for_gpu_budget();
            }
            let tensor = TensorRef::from_array_view(([1_usize, 4, 3072, 256], &*block))?;
            let begin = Instant::now();
            let elapsed = {
                let outputs = models.vocal.session.run(ort::inputs!["input" => tensor])?;
                let elapsed = begin.elapsed();
                let (_shape, values) = outputs["output"].try_extract_tensor::<f32>()?;
                if values.len() != block.len() {
                    return Err(ort::Error::new("Unexpected vocal model output"));
                }

                let start_frame = first as usize;
                let valid_frames = 224_usize.min(count - start_frame);
                for bin in 0..(4 * 3072) {
                    let offset = bin * 256 + 16;
                    for j in 0..valid_frames {
                        let v = values[offset + j] as f64;
                        let m = block[offset + j] as f64;
                        vocals[start_frame + j] += v * v;
                        mixture[start_frame + j] += m * m;
                    }
                }
                elapsed
            };
            if is_gpu {
                models.record_gpu_run(elapsed);
            }

            first += 224;
        }
    }

    let vocal_ratio = compute_vocal_ratios(&vocals, &mixture, rms.len());

    Ok(TrackAnalysis {
        version: 2,
        start,
        end: start + duration,
        valid_start: start + 2.0,
        valid_end: start + duration - 2.0,
        beats,
        downbeats,
        anchors,
        rms,
        pulse,
        vocal_ratio,
    })
}
