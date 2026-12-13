use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};

use crate::utils::automix::{resolve_analyzer_binary, resolve_automix_resource_dir};
use crate::utils::paths::AppDirectories;

const ANALYSIS_VERSION: u64 = 2;
const IDLE_MS: u64 = 30_000;
const INFERENCE_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_REPLY_LENGTH: usize = 4 * 1024 * 1024;

pub const MODEL_HASHES: [(&str, &str); 3] = [
    (
        "beat_this.onnx",
        "bf9885805ce12990bdbf85ebf334eda13ee6323d19b38ea7625897c6611a03bf",
    ),
    (
        "mel-filterbank.bin",
        "1ee975d96f44ccf2c3bfe37825c1c1f0b089f5703c7a12a84b1f0a3bce004533",
    ),
    (
        "UVR-MDX-NET-Voc_FT.onnx",
        "1f902f374ddd851582ff116487dfc3dc7187f0e919aa71bdc8071e9daac7ec53",
    ),
];

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn hash_file(path: &Path, is_cancelled: Option<&dyn Fn() -> bool>) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("无法读取文件 {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0_u8; 64 * 1024];
    loop {
        if let Some(check) = is_cancelled
            && check()
        {
            return Err("分析已取消".to_string());
        }
        let read = file
            .read(&mut buf)
            .map_err(|e| format!("读取文件失败 {}: {e}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(encode_hex(&hasher.finalize()))
}

pub fn validate_analysis(value: &Value) -> Result<(), String> {
    let obj = value
        .as_object()
        .ok_or_else(|| "无效自动混音分析结果".to_string())?;
    let version = obj.get("version").and_then(Value::as_u64);
    let start = obj.get("start").and_then(Value::as_f64);
    let end = obj.get("end").and_then(Value::as_f64);
    let valid_start = obj.get("valid_start").and_then(Value::as_f64);
    let valid_end = obj.get("valid_end").and_then(Value::as_f64);

    let (Some(ANALYSIS_VERSION), Some(start), Some(end), Some(valid_start), Some(valid_end)) =
        (version, start, end, valid_start, valid_end)
    else {
        return Err("无效自动混音分析结果".to_string());
    };

    if !start.is_finite()
        || !end.is_finite()
        || !valid_start.is_finite()
        || !valid_end.is_finite()
        || valid_start < start
        || valid_end > end
        || valid_start >= valid_end
    {
        return Err("无效自动混音分析结果".to_string());
    }

    let beats = obj
        .get("beats")
        .and_then(Value::as_array)
        .ok_or_else(|| "无效自动混音分析结果".to_string())?;
    let downbeats = obj
        .get("downbeats")
        .and_then(Value::as_array)
        .ok_or_else(|| "无效自动混音分析结果".to_string())?;
    let anchors = obj
        .get("anchors")
        .and_then(Value::as_array)
        .ok_or_else(|| "无效自动混音分析结果".to_string())?;
    let rms = obj
        .get("rms")
        .and_then(Value::as_array)
        .ok_or_else(|| "无效自动混音分析结果".to_string())?;
    let pulse = obj
        .get("pulse")
        .and_then(Value::as_array)
        .ok_or_else(|| "无效自动混音分析结果".to_string())?;
    let vocal_ratio = obj
        .get("vocal_ratio")
        .and_then(Value::as_array)
        .ok_or_else(|| "无效自动混音分析结果".to_string())?;

    let min_rms = ((end - start) * 10.0).floor().max(1.0) as usize - 1;
    if rms.len() != vocal_ratio.len() || rms.len() != pulse.len() || rms.len() < min_rms {
        return Err("无效自动混音分析结果".to_string());
    }

    if rms
        .iter()
        .any(|v| v.as_f64().is_none_or(|n| !n.is_finite() || n < 0.0))
    {
        return Err("无效自动混音分析结果".to_string());
    }
    if vocal_ratio.iter().any(|v| {
        v.as_f64()
            .is_none_or(|n| !n.is_finite() || !(0.0..=1.0).contains(&n))
    }) {
        return Err("无效自动混音分析结果".to_string());
    }
    if pulse.iter().any(|v| {
        v.as_f64()
            .is_none_or(|n| !n.is_finite() || !(0.0..=1.0).contains(&n))
    }) {
        return Err("无效自动混音分析结果".to_string());
    }

    for beat in beats.iter().chain(downbeats.iter()) {
        let time = beat.get("time").and_then(Value::as_f64);
        let prob = beat.get("probability").and_then(Value::as_f64);
        let Some((t, p)) = time.zip(prob) else {
            return Err("无效自动混音分析结果".to_string());
        };
        if !t.is_finite() || t < start || t > end || !p.is_finite() || !(0.0..=1.0).contains(&p) {
            return Err("无效自动混音分析结果".to_string());
        }
    }

    for anchor in anchors {
        let time = anchor.get("time").and_then(Value::as_f64);
        let novelty = anchor.get("novelty").and_then(Value::as_f64);
        let Some((t, n)) = time.zip(novelty) else {
            return Err("无效自动混音分析结果".to_string());
        };
        if !t.is_finite() || t < valid_start || t > valid_end || !n.is_finite() {
            return Err("无效自动混音分析结果".to_string());
        }
    }

    Ok(())
}

pub fn verify_models(models_dir: &Path) -> Result<(), String> {
    for (name, expected) in MODEL_HASHES {
        let path = models_dir.join(name);
        let actual = hash_file(&path, None).map_err(|_| format!("混音模型校验失败：{name}"))?;
        if actual != expected {
            return Err(format!("混音模型校验失败：{name}"));
        }
    }
    Ok(())
}

pub fn analysis_cache_key(fingerprint: &str, start: f64, length: f64) -> String {
    let hashes = serde_json::json!({
        "beat_this.onnx": MODEL_HASHES[0].1,
        "mel-filterbank.bin": MODEL_HASHES[1].1,
        "UVR-MDX-NET-Voc_FT.onnx": MODEL_HASHES[2].1,
    });
    let payload = serde_json::json!([ANALYSIS_VERSION, hashes, fingerprint, start, length]);
    encode_hex(&Sha256::digest(payload.to_string().as_bytes()))
}

struct WorkerProcess {
    child: Arc<Mutex<Option<Child>>>,
    stdin: Option<ChildStdin>,
    lines_rx: mpsc::Receiver<std::io::Result<Option<String>>>,
    generation: u64,
}

#[derive(Default)]
struct AnalyzerControl {
    cancelled: HashSet<u64>,
    validated_models: bool,
    worker: Option<Arc<Mutex<Option<WorkerProcess>>>>,
    active_request: Option<(u64, Arc<Mutex<Option<Child>>>)>,
    generation: u64,
    idle_token: u64,
}

fn kill_child_now(child_arc: &Arc<Mutex<Option<Child>>>) {
    let child = child_arc.lock().ok().and_then(|mut guard| guard.take());
    let Some(mut child) = child else {
        return;
    };
    let _ = child.kill();
    if matches!(child.try_wait(), Ok(None)) {
        std::thread::Builder::new()
            .name("automix-reap".to_string())
            .spawn(move || {
                let _ = child.wait();
            })
            .ok();
    }
}

struct ActiveRequestGuard {
    control: Arc<Mutex<AnalyzerControl>>,
    request_id: u64,
}

impl Drop for ActiveRequestGuard {
    fn drop(&mut self) {
        if let Ok(mut ctrl) = self.control.lock()
            && ctrl
                .active_request
                .as_ref()
                .is_some_and(|(id, _)| *id == self.request_id)
        {
            ctrl.active_request = None;
        }
    }
}

pub struct AutoMixAnalyzerState {
    control: Arc<Mutex<AnalyzerControl>>,
    job_queue: Arc<(Mutex<bool>, Condvar)>,
}

impl Default for AutoMixAnalyzerState {
    fn default() -> Self {
        Self::new()
    }
}

impl AutoMixAnalyzerState {
    pub fn new() -> Self {
        Self {
            control: Arc::new(Mutex::new(AnalyzerControl::default())),
            job_queue: Arc::new((Mutex::new(false), Condvar::new())),
        }
    }

    fn is_cancelled(&self, request_id: u64) -> bool {
        self.control
            .lock()
            .map(|c| c.cancelled.contains(&request_id))
            .unwrap_or(true)
    }

    pub fn cancel_analysis(&self, request_id: u64) {
        let active_child = {
            let mut ctrl = self.control.lock().unwrap();
            ctrl.cancelled.insert(request_id);
            if ctrl.cancelled.len() > 256 {
                let min_keep = request_id.saturating_sub(128);
                ctrl.cancelled.retain(|&id| id >= min_keep);
            }
            if ctrl
                .active_request
                .as_ref()
                .is_some_and(|(id, _)| *id == request_id)
            {
                ctrl.active_request.take().map(|(_, child)| child)
            } else {
                None
            }
        };

        {
            let (lock, cv) = &*self.job_queue;
            let _busy = lock.lock().unwrap();
            cv.notify_all();
        }

        if let Some(child_arc) = active_child {
            kill_child_now(&child_arc);
        }
    }

    pub fn analyze_track(
        &self,
        app: &AppHandle,
        file: String,
        duration: f64,
        role: String,
        request_id: u64,
        cache_only: bool,
    ) -> Result<Option<Value>, String> {
        if self.is_cancelled(request_id) {
            return Err("分析已取消".to_string());
        }
        if !duration.is_finite() || duration < 12.0 {
            return Err("缺少有效歌曲时长".to_string());
        }
        let is_head = match role.as_str() {
            "head" => true,
            "tail" => false,
            _ => return Err("无效分析角色".to_string()),
        };

        let file_path = PathBuf::from(&file);
        let before_meta = fs::metadata(&file_path).map_err(|e| format!("无法访问音频文件: {e}"))?;
        let before_len = before_meta.len();
        let before_modified = before_meta.modified().ok();

        let fingerprint = hash_file(&file_path, Some(&|| self.is_cancelled(request_id)))?;
        let length = duration.min(50.0);
        let start = if is_head {
            0.0
        } else {
            (duration - length).max(0.0)
        };
        let key = analysis_cache_key(&fingerprint, start, length);

        let cache_dir = app.state::<AppDirectories>().cache.join("automix");
        fs::create_dir_all(&cache_dir).map_err(|e| format!("创建混音缓存目录失败: {e}"))?;
        let cache_path = cache_dir.join(format!("{key}.json"));

        if let Ok(text) = fs::read_to_string(&cache_path)
            && let Ok(parsed) = serde_json::from_str::<Value>(&text)
            && validate_analysis(&parsed).is_ok()
        {
            return Ok(Some(parsed));
        }

        if cache_only {
            return Ok(None);
        }

        // Serialize inference requests one at a time.
        let _job_guard = {
            let (lock, cv) = &*self.job_queue;
            let mut busy = lock.lock().unwrap();
            while *busy {
                if self.is_cancelled(request_id) {
                    return Err("分析已取消".to_string());
                }
                busy = cv.wait(busy).unwrap();
            }
            if self.is_cancelled(request_id) {
                return Err("分析已取消".to_string());
            }
            *busy = true;
            JobGuard {
                queue: self.job_queue.clone(),
            }
        };

        let models_dir = resolve_automix_resource_dir(app)
            .ok_or_else(|| "未找到智能混音模型目录".to_string())?;
        let executable =
            resolve_analyzer_binary(app).ok_or_else(|| "未找到智能混音分析程序".to_string())?;

        let need_verify = {
            let ctrl = self.control.lock().unwrap();
            !ctrl.validated_models
        };
        if need_verify {
            verify_models(&models_dir)?;
            self.control.lock().unwrap().validated_models = true;
        }

        if self.is_cancelled(request_id) {
            return Err("分析已取消".to_string());
        }

        let worker_arc = {
            let mut ctrl = self.control.lock().unwrap();
            ctrl.idle_token = ctrl.idle_token.wrapping_add(1);
            if let Some(existing) = ctrl.worker.clone() {
                existing
            } else {
                let created = Arc::new(Mutex::new(None));
                ctrl.worker = Some(created.clone());
                created
            }
        };

        let analysis = self.run_worker_request(
            &worker_arc,
            &executable,
            &models_dir,
            &file,
            start,
            length,
            request_id,
        )?;

        if self.is_cancelled(request_id) {
            return Err("分析已取消".to_string());
        }

        let after_meta = fs::metadata(&file_path).map_err(|e| format!("无法访问音频文件: {e}"))?;
        if after_meta.len() != before_len || after_meta.modified().ok() != before_modified {
            return Err("分析期间音源发生变化".to_string());
        }

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let temp_path = cache_dir.join(format!("{key}.{}.{}.tmp", std::process::id(), stamp));
        let serialized =
            serde_json::to_string(&analysis).map_err(|e| format!("序列化分析结果失败: {e}"))?;
        fs::write(&temp_path, serialized).map_err(|e| format!("写入混音缓存失败: {e}"))?;
        fs::rename(&temp_path, &cache_path).map_err(|e| format!("保存混音缓存失败: {e}"))?;

        Ok(Some(analysis))
    }

    #[allow(clippy::too_many_arguments)]
    fn run_worker_request(
        &self,
        worker_arc: &Arc<Mutex<Option<WorkerProcess>>>,
        executable: &Path,
        models_dir: &Path,
        file: &str,
        start: f64,
        seconds: f64,
        request_id: u64,
    ) -> Result<Value, String> {
        let payload = serde_json::json!({
            "file": file,
            "start": start,
            "seconds": seconds,
        });
        self.run_worker_command_with_timeout(
            worker_arc,
            || self.spawn_worker(executable, models_dir),
            &payload,
            request_id,
            INFERENCE_TIMEOUT,
        )
    }

    fn run_worker_command_with_timeout<F>(
        &self,
        worker_arc: &Arc<Mutex<Option<WorkerProcess>>>,
        mut spawn_fn: F,
        payload: &Value,
        request_id: u64,
        timeout: Duration,
    ) -> Result<Value, String>
    where
        F: FnMut() -> Result<WorkerProcess, String>,
    {
        let mut guard = worker_arc.lock().unwrap();
        let needs_spawn = guard
            .as_ref()
            .is_none_or(|w| w.child.lock().map(|c| c.is_none()).unwrap_or(true));
        if needs_spawn {
            *guard = Some(spawn_fn()?);
        }

        let worker = guard.as_mut().unwrap();
        let generation = worker.generation;
        let child_arc = worker.child.clone();

        {
            let mut ctrl = self.control.lock().unwrap();
            if ctrl.cancelled.contains(&request_id) {
                return Err("分析已取消".to_string());
            }
            ctrl.active_request = Some((request_id, child_arc.clone()));
        }
        let _active_guard = ActiveRequestGuard {
            control: self.control.clone(),
            request_id,
        };

        let write_result = worker
            .stdin
            .as_mut()
            .ok_or_else(|| std::io::Error::other("stdin closed"))
            .and_then(|stdin| writeln!(stdin, "{payload}").and_then(|_| stdin.flush()));
        if let Err(err) = write_result {
            kill_child_now(&child_arc);
            *guard = None;
            return Err(format!("发送音频分析请求失败: {err}"));
        }

        let recv_result = worker.lines_rx.recv_timeout(timeout);

        if self.is_cancelled(request_id) {
            kill_child_now(&child_arc);
            *guard = None;
            return Err("分析已取消".to_string());
        }

        let line = match recv_result {
            Ok(Ok(Some(line))) => {
                if line.len() > MAX_REPLY_LENGTH {
                    kill_child_now(&child_arc);
                    *guard = None;
                    return Err("自动混音进程回包过长".to_string());
                }
                line
            }
            Ok(Ok(None)) | Err(RecvTimeoutError::Disconnected) => {
                kill_child_now(&child_arc);
                *guard = None;
                return Err("音频分析进程意外退出".to_string());
            }
            Ok(Err(err)) => {
                kill_child_now(&child_arc);
                *guard = None;
                return Err(format!("无法读取自动混音进程回包: {err}"));
            }
            Err(RecvTimeoutError::Timeout) => {
                kill_child_now(&child_arc);
                *guard = None;
                return Err("音频分析超时".to_string());
            }
        };

        let parsed: Value = match serde_json::from_str(line.trim_end()) {
            Ok(v) => v,
            Err(err) => {
                kill_child_now(&child_arc);
                *guard = None;
                return Err(format!("无法读取自动混音进程回包: {err}"));
            }
        };

        if let Some(error_msg) = parsed.get("error").and_then(Value::as_str) {
            self.schedule_idle_reclaim(worker_arc.clone(), generation);
            return Err(format!("音频分析失败：{error_msg}"));
        }

        let Some(result) = parsed.get("result") else {
            kill_child_now(&child_arc);
            *guard = None;
            return Err("无效自动混音进程回包".to_string());
        };

        if let Err(err) = validate_analysis(result) {
            kill_child_now(&child_arc);
            *guard = None;
            return Err(err);
        }

        self.schedule_idle_reclaim(worker_arc.clone(), generation);
        Ok(result.clone())
    }

    fn spawn_worker(&self, executable: &Path, models_dir: &Path) -> Result<WorkerProcess, String> {
        let mut cmd = Command::new(executable);
        cmd.arg(models_dir).arg(models_dir);
        self.spawn_worker_command(cmd)
    }

    fn spawn_worker_command(&self, mut cmd: Command) -> Result<WorkerProcess, String> {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("启动音频分析进程失败: {e}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "无法获取音频分析进程 stdin".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "无法获取音频分析进程 stdout".to_string())?;
        if let Some(stderr) = child.stderr.take() {
            std::thread::Builder::new()
                .name("automix-stderr".to_string())
                .spawn(move || {
                    let reader = BufReader::new(stderr);
                    for line in reader.lines().map_while(Result::ok) {
                        if !line.trim().is_empty() {
                            eprintln!("[automix] {line}");
                        }
                    }
                })
                .ok();
        }

        let (lines_tx, lines_rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("automix-stdout".to_string())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line) {
                        Ok(0) => {
                            let _ = lines_tx.send(Ok(None));
                            break;
                        }
                        Ok(_) => {
                            let too_long = line.len() > MAX_REPLY_LENGTH;
                            if lines_tx.send(Ok(Some(line))).is_err() || too_long {
                                break;
                            }
                        }
                        Err(err) => {
                            let _ = lines_tx.send(Err(err));
                            break;
                        }
                    }
                }
            })
            .ok();

        let mut ctrl = self.control.lock().unwrap();
        ctrl.generation = ctrl.generation.wrapping_add(1);
        Ok(WorkerProcess {
            child: Arc::new(Mutex::new(Some(child))),
            stdin: Some(stdin),
            lines_rx,
            generation: ctrl.generation,
        })
    }

    fn schedule_idle_reclaim(
        &self,
        worker_arc: Arc<Mutex<Option<WorkerProcess>>>,
        generation: u64,
    ) {
        let token = {
            let mut ctrl = self.control.lock().unwrap();
            ctrl.idle_token = ctrl.idle_token.wrapping_add(1);
            ctrl.idle_token
        };
        let control = self.control.clone();
        std::thread::Builder::new()
            .name("automix-idle".to_string())
            .spawn(move || {
                std::thread::sleep(Duration::from_millis(IDLE_MS));
                let should_reclaim = {
                    let ctrl = control.lock().unwrap();
                    ctrl.idle_token == token && ctrl.active_request.is_none()
                };
                if !should_reclaim {
                    return;
                }
                let taken = {
                    let Ok(mut guard) = worker_arc.try_lock() else {
                        return;
                    };
                    if guard.as_ref().is_some_and(|w| w.generation == generation) {
                        guard.take()
                    } else {
                        None
                    }
                };
                let Some(mut worker) = taken else {
                    return;
                };
                drop(worker.stdin.take());
                let child = worker.child.lock().ok().and_then(|mut c| c.take());
                let Some(mut child) = child else {
                    return;
                };
                let start = Instant::now();
                while start.elapsed() < Duration::from_secs(2) {
                    if let Ok(Some(_)) = child.try_wait() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                let _ = child.kill();
                let _ = child.wait();
            })
            .ok();
    }
}

struct JobGuard {
    queue: Arc<(Mutex<bool>, Condvar)>,
}

impl Drop for JobGuard {
    fn drop(&mut self) {
        let (lock, cv) = &*self.queue;
        let mut busy = lock.lock().unwrap();
        *busy = false;
        cv.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_valid_analysis() -> Value {
        serde_json::json!({
            "version": 2,
            "start": 0.0,
            "end": 12.0,
            "valid_start": 2.0,
            "valid_end": 10.0,
            "beats": [{ "time": 2.5, "probability": 0.9 }],
            "downbeats": [{ "time": 2.5, "probability": 0.8 }],
            "anchors": [{ "time": 4.0, "novelty": 0.5 }],
            "rms": vec![0.2; 120],
            "pulse": vec![0.5; 120],
            "vocal_ratio": vec![0.1; 120]
        })
    }

    #[test]
    fn validate_analysis_accepts_valid_v2_and_rejects_bad_versions_or_lengths() {
        let valid = sample_valid_analysis();
        assert!(validate_analysis(&valid).is_ok());

        let mut wrong_version = valid.clone();
        wrong_version["version"] = serde_json::json!(3);
        assert!(validate_analysis(&wrong_version).is_err());

        let mut short_pulse = valid.clone();
        short_pulse["pulse"] = serde_json::json!(vec![0.5; 10]);
        assert!(validate_analysis(&short_pulse).is_err());
    }

    #[test]
    fn verify_models_reports_mismatch_on_corrupted_file() {
        let dir = std::env::temp_dir().join(format!("automix-verify-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for (name, _) in MODEL_HASHES {
            fs::write(dir.join(name), b"not-a-model").unwrap();
        }
        let err = verify_models(&dir).unwrap_err();
        assert!(err.contains("混音模型校验失败"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_key_is_deterministic_for_same_inputs() {
        let a = analysis_cache_key("abc", 10.0, 50.0);
        let b = analysis_cache_key("abc", 10.0, 50.0);
        let c = analysis_cache_key("abc", 0.0, 50.0);
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    fn sleeping_command() -> Command {
        #[cfg(target_os = "windows")]
        {
            let mut cmd = Command::new("powershell");
            cmd.args(["-NoProfile", "-Command", "Start-Sleep -Seconds 30"]);
            cmd
        }
        #[cfg(not(target_os = "windows"))]
        {
            let mut cmd = Command::new("sleep");
            cmd.arg("30");
            cmd
        }
    }

    fn healthy_reply_command(reply_json: &str) -> Command {
        #[cfg(target_os = "windows")]
        {
            let mut cmd = Command::new("powershell");
            let script = format!(
                "$null = [Console]::In.ReadLine(); [Console]::Out.WriteLine('{}')",
                reply_json.replace('\'', "''")
            );
            cmd.args(["-NoProfile", "-Command", &script]);
            cmd
        }
        #[cfg(not(target_os = "windows"))]
        {
            let mut cmd = Command::new("sh");
            let script = format!(
                "IFS= read -r _; printf '%s\\n' '{}'",
                reply_json.replace('\'', "'\\''")
            );
            cmd.args(["-c", &script]);
            cmd
        }
    }

    #[test]
    fn cancel_analysis_unblocks_waiting_worker_without_blocking_caller() {
        let state = Arc::new(AutoMixAnalyzerState::new());
        let worker_arc = Arc::new(Mutex::new(None));
        let request_id = 42_u64;

        let state_bg = state.clone();
        let worker_bg = worker_arc.clone();
        let handle = std::thread::spawn(move || {
            state_bg.run_worker_command_with_timeout(
                &worker_bg,
                || state_bg.spawn_worker_command(sleeping_command()),
                &serde_json::json!({ "file": "a.flac", "start": 0.0, "seconds": 12.0 }),
                request_id,
                Duration::from_secs(30),
            )
        });

        let wait_start = Instant::now();
        loop {
            let registered = state
                .control
                .lock()
                .unwrap()
                .active_request
                .as_ref()
                .is_some_and(|(id, _)| *id == request_id);
            if registered {
                break;
            }
            assert!(
                wait_start.elapsed() < Duration::from_secs(5),
                "worker did not register active_request in time"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        let cancel_start = Instant::now();
        state.cancel_analysis(request_id);
        assert!(
            cancel_start.elapsed() < Duration::from_millis(300),
            "cancel_analysis blocked caller for {:?}",
            cancel_start.elapsed()
        );

        let result = handle.join().unwrap();
        assert_eq!(result.unwrap_err(), "分析已取消");
        assert!(wait_start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn inference_timeout_kills_stuck_worker_and_recovers() {
        let state = AutoMixAnalyzerState::new();
        let worker_arc = Arc::new(Mutex::new(None));

        let err = state
            .run_worker_command_with_timeout(
                &worker_arc,
                || state.spawn_worker_command(sleeping_command()),
                &serde_json::json!({ "file": "a.flac", "start": 0.0, "seconds": 12.0 }),
                1,
                Duration::from_millis(300),
            )
            .unwrap_err();
        assert_eq!(err, "音频分析超时");
        assert!(worker_arc.lock().unwrap().is_none());

        let valid = sample_valid_analysis();
        let reply = serde_json::json!({ "result": valid }).to_string();
        let ok = state
            .run_worker_command_with_timeout(
                &worker_arc,
                || state.spawn_worker_command(healthy_reply_command(&reply)),
                &serde_json::json!({ "file": "b.flac", "start": 0.0, "seconds": 12.0 }),
                2,
                Duration::from_secs(10),
            )
            .unwrap();
        assert_eq!(ok["version"], serde_json::json!(2));
    }
}
