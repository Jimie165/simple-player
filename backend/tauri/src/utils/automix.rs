use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

fn binary_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "automix-analyzer.exe"
    } else {
        "automix-analyzer"
    }
}

fn dev_manifest_dir() -> Option<&'static Path> {
    #[cfg(debug_assertions)]
    {
        Some(Path::new(env!("CARGO_MANIFEST_DIR")))
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

fn analyzer_binary_candidates(
    exe_dir: Option<&Path>,
    resource_dir: Option<&Path>,
    manifest_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let bin = binary_name();
    let mut candidates = Vec::new();

    if let Some(resource_dir) = resource_dir {
        candidates.push(resource_dir.join("resources").join("automix").join(bin));
        candidates.push(resource_dir.join("automix").join(bin));
        candidates.push(resource_dir.join(bin));
    }

    if let Some(dir) = exe_dir {
        candidates.push(dir.join("resources").join("automix").join(bin));
        candidates.push(dir.join("binaries").join(bin));
        candidates.push(dir.join(bin));
    }

    if let Some(manifest_dir) = manifest_dir {
        if let Some(workspace_dir) = manifest_dir.parent() {
            candidates.push(workspace_dir.join("target").join("debug").join(bin));
            candidates.push(workspace_dir.join("target").join("release").join(bin));
        }
        candidates.push(manifest_dir.join("binaries").join(bin));
        candidates.push(manifest_dir.join("resources").join("automix").join(bin));
    }

    candidates
}

fn automix_resource_dir_candidates(
    exe_dir: Option<&Path>,
    resource_dir: Option<&Path>,
    manifest_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();

    if let Some(resource_dir) = resource_dir {
        candidates.push(resource_dir.join("resources").join("automix"));
        candidates.push(resource_dir.join("automix"));
    }

    if let Some(dir) = exe_dir {
        candidates.push(dir.join("resources").join("automix"));
        candidates.push(dir.join("automix"));
    }

    if let Some(manifest_dir) = manifest_dir {
        candidates.push(manifest_dir.join("resources").join("automix"));
    }

    candidates
}

/// Resolves the `automix-analyzer` executable path across bundled and debug layouts.
pub fn resolve_analyzer_binary(app: &AppHandle) -> Option<PathBuf> {
    let exe_path = std::env::current_exe().ok();
    let exe_dir = exe_path.as_deref().and_then(Path::parent);
    let resource_dir = app.path().resource_dir().ok();
    analyzer_binary_candidates(exe_dir, resource_dir.as_deref(), dev_manifest_dir())
        .into_iter()
        .find(|path| path.is_file())
}

/// Resolves the directory containing `beat_this.onnx`, `mel-filterbank.bin`,
/// `UVR-MDX-NET-Voc_FT.onnx`, and DirectML/ONNX Runtime DLLs.
pub fn resolve_automix_resource_dir(app: &AppHandle) -> Option<PathBuf> {
    let exe_path = std::env::current_exe().ok();
    let exe_dir = exe_path.as_deref().and_then(Path::parent);
    let resource_dir = app.path().resource_dir().ok();
    automix_resource_dir_candidates(exe_dir, resource_dir.as_deref(), dev_manifest_dir())
        .into_iter()
        .find(|dir| {
            dir.join("beat_this.onnx").is_file()
                && dir.join("mel-filterbank.bin").is_file()
                && dir.join("UVR-MDX-NET-Voc_FT.onnx").is_file()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_candidates_exclude_dev_paths_and_include_portable_and_bundled_layouts() {
        let exe_dir = Path::new("C:/portable");
        let resource_dir = Path::new("C:/Program Files/Simple Player");
        let bin = binary_name();

        let bins = analyzer_binary_candidates(Some(exe_dir), Some(resource_dir), None);
        assert_eq!(
            bins,
            vec![
                resource_dir.join("resources").join("automix").join(bin),
                resource_dir.join("automix").join(bin),
                resource_dir.join(bin),
                exe_dir.join("resources").join("automix").join(bin),
                exe_dir.join("binaries").join(bin),
                exe_dir.join(bin),
            ]
        );

        let resources = automix_resource_dir_candidates(Some(exe_dir), Some(resource_dir), None);
        assert_eq!(
            resources,
            vec![
                resource_dir.join("resources").join("automix"),
                resource_dir.join("automix"),
                exe_dir.join("resources").join("automix"),
                exe_dir.join("automix"),
            ]
        );
    }

    #[test]
    fn debug_candidates_prioritize_bundled_paths_before_dev_fallbacks() {
        let exe_dir = Path::new("C:/app");
        let resource_dir = Path::new("C:/app/res");
        let manifest_dir = Path::new("D:/repo/backend/tauri");

        let resources =
            automix_resource_dir_candidates(Some(exe_dir), Some(resource_dir), Some(manifest_dir));
        assert_eq!(
            resources.first().unwrap(),
            &resource_dir.join("resources").join("automix")
        );
        assert_eq!(
            resources.last().unwrap(),
            &manifest_dir.join("resources").join("automix")
        );
    }
}
