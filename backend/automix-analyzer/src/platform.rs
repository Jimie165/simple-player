#[cfg(target_os = "windows")]
mod imp {
    use windows::Win32::Foundation::{HANDLE, HWND};
    use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo};
    use windows::Win32::System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, SetPriorityClass,
    };

    const D3DKMT_SCHEDULINGPRIORITYCLASS_IDLE: u32 = 0;

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn D3DKMTSetProcessSchedulingPriorityClass(h_process: HANDLE, priority: u32) -> i32;
    }

    pub fn lower_process_priorities() {
        unsafe {
            let process = GetCurrentProcess();
            if let Err(err) = SetPriorityClass(process, BELOW_NORMAL_PRIORITY_CLASS) {
                eprintln!("Cannot lower analysis process priority: {err}");
            }
            // DirectML submits GPU work independently of the process's CPU priority.
            let status = D3DKMTSetProcessSchedulingPriorityClass(
                process,
                D3DKMT_SCHEDULINGPRIORITYCLASS_IDLE,
            );
            if status != 0 {
                eprintln!(
                    "Cannot lower analysis GPU scheduling priority: {:#x}",
                    status as u32
                );
            }
        }
    }

    pub fn late_desktop_frames() -> Option<u64> {
        let mut timing = DWM_TIMING_INFO {
            cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32,
            ..Default::default()
        };
        let hr = unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut timing) };
        if hr.is_err() {
            None
        } else {
            Some(timing.cFramesLate)
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    pub fn lower_process_priorities() {}

    pub fn late_desktop_frames() -> Option<u64> {
        None
    }
}

pub use imp::{late_desktop_frames, lower_process_priorities};
