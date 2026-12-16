//! CPU and memory sampling for processes of the current user.
//!
//! Inside the App Sandbox `proc_listallpids` and `proc_listpids` fail with
//! EPERM, which leaves sysinfo with no processes at all. The sandbox still
//! allows the `sysctl(KERN_PROC_ALL)` process table and `proc_pidinfo` for
//! processes owned by the same user; other users' processes (root and system
//! daemons) stay unreadable and are skipped.

use std::collections::HashMap;
use std::ffi::CStr;
use std::path::Path;
use std::time::{Duration, Instant};

/// `struct kinfo_proc` size on 64-bit macOS and the offset of `kp_proc.p_pid`.
const KINFO_PROC_SIZE: usize = 648;
const P_PID_OFFSET: usize = 40;

/// One process's resource use over a sampling interval.
#[derive(Debug, Clone, PartialEq)]
pub struct UserProcessUsage {
    pub pid: u32,
    pub name: String,
    /// Percent of one CPU core over the interval, as Activity Monitor's "% CPU".
    pub cpu_usage: f32,
    /// Resident memory in bytes (Activity Monitor's "Real Memory", not its
    /// footprint-based "Memory" column, which the sandbox cannot read).
    pub memory_bytes: u64,
}

/// A process reading at one instant. `start` guards against pid reuse.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TaskSample {
    pub pid: u32,
    pub start: (u64, u64),
    pub cpu_ns: u64,
    pub resident_bytes: u64,
    pub name: String,
}

/// Samples same-user processes twice, `interval` apart.
pub fn sample_user_processes(interval: Duration) -> Vec<UserProcessUsage> {
    let before = snapshot();
    let started = Instant::now();
    std::thread::sleep(interval);
    let after = snapshot();
    let elapsed_ns = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
    usage_between(&before, &after, elapsed_ns)
}

/// Pairs two readings of the same processes into usage figures. Processes that
/// exited, started, or reused a pid between the readings are left out.
pub(crate) fn usage_between(
    before: &[TaskSample],
    after: &[TaskSample],
    elapsed_ns: u64,
) -> Vec<UserProcessUsage> {
    let earlier: HashMap<(u32, (u64, u64)), &TaskSample> =
        before.iter().map(|s| ((s.pid, s.start), s)).collect();
    after
        .iter()
        .filter_map(|now| {
            let then = earlier.get(&(now.pid, now.start))?;
            let cpu_usage = if elapsed_ns == 0 {
                0.0
            } else {
                now.cpu_ns.saturating_sub(then.cpu_ns) as f64 / elapsed_ns as f64 * 100.0
            };
            Some(UserProcessUsage {
                pid: now.pid,
                name: now.name.clone(),
                cpu_usage: cpu_usage as f32,
                memory_bytes: now.resident_bytes,
            })
        })
        .collect()
}

/// Reads every same-user process the sandbox allows.
pub(crate) fn snapshot() -> Vec<TaskSample> {
    let ns_per_tick = ns_per_mach_tick();
    process_ids()
        .into_iter()
        .filter_map(|pid| read_task(pid, ns_per_tick))
        .collect()
}

fn process_ids() -> Vec<libc::pid_t> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ALL, 0];
    let mut size: libc::size_t = 0;
    // SAFETY: a size query passes a null buffer and a valid length pointer.
    let queried = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            4,
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if queried != 0 {
        return Vec::new();
    }
    // Leave room for processes started between the two calls.
    size += size / 8 + KINFO_PROC_SIZE * 16;
    let mut buffer = vec![0u8; size];
    // SAFETY: `buffer` is writable for `size` bytes and sysctl updates `size`.
    let read = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            4,
            buffer.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    // An unexpected record size means an unknown layout: report nothing rather
    // than misread pids.
    if read != 0 || !size.is_multiple_of(KINFO_PROC_SIZE) {
        return Vec::new();
    }
    buffer[..size]
        .chunks_exact(KINFO_PROC_SIZE)
        .filter_map(|entry| {
            let bytes = entry.get(P_PID_OFFSET..P_PID_OFFSET + 4)?;
            Some(libc::pid_t::from_ne_bytes(bytes.try_into().ok()?))
        })
        .filter(|&pid| pid > 0)
        .collect()
}

fn read_task(pid: libc::pid_t, ns_per_tick: f64) -> Option<TaskSample> {
    // SAFETY: zeroed plain C structs are valid initial values for proc_pidinfo.
    let mut task: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
    let task_size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
    // SAFETY: the buffer is exactly `task_size` bytes; other users' processes
    // fail with EPERM and are skipped.
    let task_read = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTASKINFO,
            0,
            (&mut task as *mut libc::proc_taskinfo).cast(),
            task_size,
        )
    };
    if task_read != task_size {
        return None;
    }
    // SAFETY: as above.
    let mut bsd: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let bsd_size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: the buffer is exactly `bsd_size` bytes.
    let bsd_read = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut bsd as *mut libc::proc_bsdinfo).cast(),
            bsd_size,
        )
    };
    if bsd_read != bsd_size {
        return None;
    }
    let ticks = task.pti_total_user.saturating_add(task.pti_total_system);
    Some(TaskSample {
        pid: u32::try_from(pid).ok()?,
        start: (bsd.pbi_start_tvsec, bsd.pbi_start_tvusec),
        cpu_ns: (ticks as f64 * ns_per_tick) as u64,
        resident_bytes: task.pti_resident_size,
        name: process_name(pid, &bsd),
    })
}

/// The executable's file name, falling back to the kernel's process name.
fn process_name(pid: libc::pid_t, bsd: &libc::proc_bsdinfo) -> String {
    let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: `path` is writable for its full length.
    let length = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
    if let Ok(length) = usize::try_from(length) {
        if let Some(name) = std::str::from_utf8(&path[..length.min(path.len())])
            .ok()
            .and_then(|p| Path::new(p).file_name())
            .and_then(|n| n.to_str())
        {
            return name.to_string();
        }
    }
    // SAFETY: the kernel NUL-terminates these fixed-size name fields.
    unsafe { CStr::from_ptr(bsd.pbi_name.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

/// Task CPU times are Mach absolute-time ticks (not nanoseconds on Apple silicon).
#[allow(deprecated)] // libc's Mach timebase items point to the mach2 crate.
fn ns_per_mach_tick() -> f64 {
    let mut info = libc::mach_timebase_info { numer: 0, denom: 0 };
    // SAFETY: `info` is a valid writable timebase struct.
    let status = unsafe { libc::mach_timebase_info(&mut info) };
    if status == 0 && info.denom != 0 {
        f64::from(info.numer) / f64::from(info.denom)
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(pid: u32, start: u64, cpu_ns: u64, resident: u64) -> TaskSample {
        TaskSample {
            pid,
            start: (start, 0),
            cpu_ns,
            resident_bytes: resident,
            name: format!("p{pid}"),
        }
    }

    #[test]
    fn usage_uses_cpu_time_deltas_and_the_later_resident_size() {
        let before = [sample(10, 1, 1_000_000_000, 100)];
        let after = [sample(10, 1, 1_500_000_000, 300)];
        let usage = usage_between(&before, &after, 1_000_000_000);
        assert_eq!(usage.len(), 1);
        assert_eq!(usage[0].pid, 10);
        assert!((usage[0].cpu_usage - 50.0).abs() < 0.01);
        assert_eq!(usage[0].memory_bytes, 300);
    }

    #[test]
    fn exited_new_and_reused_pids_are_not_paired() {
        let before = [
            sample(1, 1, 10, 1),
            sample(2, 1, 10, 1),
            sample(3, 1, 10, 1),
        ];
        // pid 1 exited, pid 2 was reused by a new process, pid 4 is new.
        let after = [
            sample(2, 9, 99, 1),
            sample(3, 1, 20, 1),
            sample(4, 1, 50, 1),
        ];
        let pids: Vec<u32> = usage_between(&before, &after, 1_000)
            .iter()
            .map(|u| u.pid)
            .collect();
        assert_eq!(pids, vec![3]);
    }

    #[test]
    fn a_zero_interval_reports_no_cpu_rather_than_dividing_by_zero() {
        let before = [sample(5, 1, 10, 7)];
        let after = [sample(5, 1, 20, 7)];
        let usage = usage_between(&before, &after, 0);
        assert_eq!(usage.len(), 1);
        assert_eq!(usage[0].cpu_usage, 0.0);
    }

    #[test]
    fn the_live_process_table_includes_this_process() {
        let own = std::process::id();
        let snap = snapshot();
        let me = snap
            .iter()
            .find(|s| s.pid == own)
            .expect("own pid must be readable");
        assert!(me.resident_bytes > 0);
        assert!(!me.name.is_empty());
        assert!(sample_user_processes(Duration::from_millis(50))
            .iter()
            .any(|u| u.pid == own));
    }

    #[test]
    fn a_busy_thread_reads_as_roughly_one_core() {
        // Validates the Mach tick conversion with bounds no load can move: the process's CPU time
        // holds this thread's (unconverted ticks read 41.7 times too little on Apple silicon) and
        // is at most every core's share of the wall time. Other tests' threads count too.
        fn thread_cpu_ns() -> u64 {
            let mut now = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            // SAFETY: `now` is a valid writable timespec.
            let status = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut now) };
            assert_eq!(status, 0);
            now.tv_sec as u64 * 1_000_000_000 + now.tv_nsec as u64
        }
        let own = std::process::id();
        let cpu = |samples: &[TaskSample]| {
            samples
                .iter()
                .find(|s| s.pid == own)
                .expect("own process")
                .cpu_ns
        };
        let wall = Instant::now();
        let before = snapshot();
        let thread_before = thread_cpu_ns();
        let started = Instant::now();
        let mut x = 0u64;
        while started.elapsed() < Duration::from_millis(300) {
            x = std::hint::black_box(x.wrapping_add(1));
        }
        let thread_spent = thread_cpu_ns() - thread_before;
        let after = snapshot();
        let wall_ns = u64::try_from(wall.elapsed().as_nanos()).unwrap_or(u64::MAX);
        let spent = cpu(&after).saturating_sub(cpu(&before));
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as u64;
        assert!(
            spent >= thread_spent / 2,
            "process {spent} ns, this thread {thread_spent} ns"
        );
        assert!(
            spent <= wall_ns * cores * 2,
            "process {spent} ns in {wall_ns} ns on {cores} cores"
        );
    }
}
