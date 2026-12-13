mod audio;
mod dsp;
mod inference;
mod platform;

use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use serde::Deserialize;

use crate::inference::{Models, analyze_track, init_ort_environment};
use crate::platform::lower_process_priorities;

#[derive(Deserialize)]
struct AnalyzeRequest {
    file: String,
    start: f64,
    seconds: f64,
}

fn run() -> Result<(), String> {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if args.is_empty() || args.len() > 2 {
        return Err("Usage: automix-analyzer <models_dir> [runtime_dir]".to_string());
    }
    let models_dir = &args[0];
    let runtime_dir = args.get(1).map(PathBuf::as_path);

    lower_process_priorities();

    let env = init_ort_environment(models_dir, runtime_dir)?;
    let mut models = Models::load(&env, models_dir)?;

    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();

    for line_result in stdin.lock().lines() {
        let line = match line_result {
            Ok(line) => line,
            Err(err) => return Err(format!("Failed reading stdin: {err}")),
        };
        if line.trim().is_empty() {
            continue;
        }

        let reply = match serde_json::from_str::<AnalyzeRequest>(&line) {
            Ok(req) => {
                if !req.start.is_finite()
                    || !req.seconds.is_finite()
                    || req.start < 0.0
                    || req.seconds < 8.0
                    || req.seconds > 60.0
                {
                    serde_json::json!({ "error": "Invalid analysis range" })
                } else {
                    match analyze_track(&req.file, &mut models, req.start, req.seconds) {
                        Ok(result) => serde_json::json!({ "result": result }),
                        Err(err) => {
                            // An ORT failure may leave the DirectML device/session unusable.
                            // Exiting lets the host respawn with fresh sessions (or CPU fallback).
                            eprintln!("ORT analysis error: {err}");
                            return Err(err.to_string());
                        }
                    }
                }
            }
            Err(err) => serde_json::json!({ "error": format!("Invalid request JSON: {err}") }),
        };

        writeln!(stdout, "{reply}").map_err(|e| format!("Failed writing stdout: {e}"))?;
        stdout
            .flush()
            .map_err(|e| format!("Failed flushing stdout: {e}"))?;
    }

    Ok(())
}

fn main() -> ExitCode {
    if let Err(err) = run() {
        eprintln!("{err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
