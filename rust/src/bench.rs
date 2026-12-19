//! What the dock costs this process. DWM's share is not in here.

use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::Threading::*;
use windows::Win32::System::WindowsProgramming::QueryProcessCycleTime;
use windows::core::*;

/// CPU cycles this process has used, and the processor's clock now; their growth gives the share of one core.
/// Not GetProcessTimes: it counts in steps of 15 ms, and a frame's work is far shorter.
pub fn cycles() -> Result<(u64, u64)> {
    let mut used = 0;
    unsafe { QueryProcessCycleTime(GetCurrentProcess(), &mut used)? };
    Ok((used, unsafe { std::arch::x86_64::_rdtsc() }))
}

/// Private bytes and working set, in MB.
pub fn memory() -> Result<(f64, f64)> {
    let mut m = PROCESS_MEMORY_COUNTERS_EX::default();
    unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&raw mut m).cast(),
            size_of_val(&m) as u32,
        )?
    };
    Ok((
        m.PrivateUsage as f64 / 1048576.0,
        m.WorkingSetSize as f64 / 1048576.0,
    ))
}

/// Frame times in milliseconds: median, 95th percentile and the worst.
pub fn spread(mut times: Vec<f64>) -> (f64, f64, f64) {
    times.sort_by(f64::total_cmp);
    let at = |share: f64| {
        times
            .get(((times.len() as f64 * share) as usize).min(times.len().saturating_sub(1)))
            .copied()
            .unwrap_or(0.0)
    };
    (at(0.5), at(0.95), at(1.0))
}
