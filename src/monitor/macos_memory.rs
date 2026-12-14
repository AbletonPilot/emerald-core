//! A fallible, single-sample macOS physical-memory snapshot.

// Public libSystem API omitted by our pinned libc version. No private API or
// extra entitlement is used. mach_host_self returns a send right we must release.
extern "C" {
    fn mach_port_deallocate(task: libc::mach_port_t, name: libc::mach_port_t) -> libc::c_int;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MemorySnapshot {
    pub total: u64,
    pub used: u64,
    pub available: u64,
}

fn from_stats(total: u64, page_size: u64, stats: &libc::vm_statistics64) -> Option<MemorySnapshot> {
    if total == 0 || page_size == 0 {
        return None;
    }
    // Physical app memory (excluding purgeable pages), wired memory, and the
    // compressor's physical footprint. File cache is reclaimable headroom, not
    // app memory. Do not subtract the compressor again from free/inactive pages.
    // Accounting reference: sysinfo's corrected macOS used-memory calculation:
    // https://github.com/GuillaumeGomez/sysinfo/blob/main/src/unix/apple/system.rs
    let used = u64::from(stats.internal_page_count)
        .checked_sub(u64::from(stats.purgeable_count))?
        .checked_add(u64::from(stats.wire_count))?
        .checked_add(u64::from(stats.compressor_page_count))?
        .checked_mul(page_size)?;
    Some(MemorySnapshot {
        total,
        used,
        available: total.checked_sub(used)?,
    })
}

// `from_stats` reads only fields of the original 64-bit struct prefix, ending at
// `internal_page_count`. Newer libc headers append fields that older kernels never
// fill, so the kernel's shorter (but successful) response remains a valid sample.
const REQUIRED_VM_INFO64_COUNT: libc::mach_msg_type_number_t =
    ((std::mem::offset_of!(libc::vm_statistics64, internal_page_count)
        + std::mem::size_of::<libc::natural_t>())
        / std::mem::size_of::<libc::integer_t>()) as libc::mach_msg_type_number_t;

fn response_covers_read_fields(count: libc::mach_msg_type_number_t) -> bool {
    (REQUIRED_VM_INFO64_COUNT..=libc::HOST_VM_INFO64_COUNT).contains(&count)
}

pub(super) fn snapshot() -> Option<MemorySnapshot> {
    let mut total = 0_u64;
    let mut total_size = std::mem::size_of::<u64>();
    // SAFETY: sysctl receives a correctly sized writable integer; both Mach
    // calls use the documented output layout/count. The acquired host port is
    // released on both success and failure, including short responses.
    unsafe {
        let page_size = libc::sysconf(libc::_SC_PAGESIZE);
        if page_size <= 0
            || libc::sysctlbyname(
                c"hw.memsize".as_ptr(),
                (&mut total as *mut u64).cast(),
                &mut total_size,
                std::ptr::null_mut(),
                0,
            ) != 0
            || total_size != std::mem::size_of::<u64>()
        {
            return None;
        }
        #[allow(deprecated)]
        let port = libc::mach_host_self();
        if port == 0 {
            return None;
        }
        let mut stats: libc::vm_statistics64 = std::mem::zeroed();
        let mut count = libc::HOST_VM_INFO64_COUNT;
        let status = libc::host_statistics64(
            port,
            libc::HOST_VM_INFO64,
            (&mut stats as *mut libc::vm_statistics64).cast(),
            &mut count,
        );
        #[allow(deprecated)]
        mach_port_deallocate(libc::mach_task_self(), port);
        if status != libc::KERN_SUCCESS || !response_covers_read_fields(count) {
            return None;
        }
        from_stats(total, page_size as u64, &stats)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compressed_stats() -> libc::vm_statistics64 {
        // All fields are integers; the OS ABI uses zero-initialized output storage too.
        let mut stats: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
        stats.internal_page_count = 20;
        stats.purgeable_count = 2;
        stats.wire_count = 10;
        stats.compressor_page_count = 50;
        stats.free_count = 3;
        stats.inactive_count = 19;
        stats.speculative_count = 1;
        stats
    }

    #[test]
    fn compressed_memory_does_not_erase_available_headroom() {
        // Used = (20 - 2 + 10 + 50) * 4096 = 319488; total = 100 pages.
        assert_eq!(
            from_stats(409600, 4096, &compressed_stats()),
            Some(MemorySnapshot {
                total: 409600,
                used: 319488,
                available: 90112
            })
        );
    }

    #[test]
    fn respects_sixteen_kib_pages_without_double_counting_speculation() {
        assert_eq!(
            from_stats(1638400, 16384, &compressed_stats()),
            Some(MemorySnapshot {
                total: 1638400,
                used: 1277952,
                available: 360448
            })
        );
    }

    #[test]
    fn genuine_zero_headroom_remains_a_valid_measurement() {
        assert_eq!(
            from_stats(319488, 4096, &compressed_stats()),
            Some(MemorySnapshot {
                total: 319488,
                used: 319488,
                available: 0
            })
        );
    }

    #[test]
    fn kernel_responses_shorter_than_newer_libc_struct_still_cover_read_fields() {
        // Darwin 25 returns 62 words while libc 0.2.191 declares 104; the original
        // 64-bit struct was 38 words. All of them include every field we read.
        for count in [38, 62, libc::HOST_VM_INFO64_COUNT] {
            assert!(response_covers_read_fields(count), "count {count}");
        }
    }

    #[test]
    fn kernel_responses_missing_read_fields_are_unavailable() {
        assert!(!response_covers_read_fields(0));
        assert!(!response_covers_read_fields(REQUIRED_VM_INFO64_COUNT - 1));
        assert!(!response_covers_read_fields(libc::HOST_VM_INFO64_COUNT + 1));
    }

    #[test]
    fn unavailable_or_inconsistent_statistics_do_not_become_zero_measurements() {
        assert_eq!(from_stats(0, 4096, &compressed_stats()), None);
        assert_eq!(from_stats(409600, 0, &compressed_stats()), None);
        assert_eq!(from_stats(4096, 4096, &compressed_stats()), None);
        assert_eq!(from_stats(u64::MAX, u64::MAX, &compressed_stats()), None);
        let mut stats = compressed_stats();
        stats.purgeable_count = 21;
        assert_eq!(from_stats(409600, 4096, &stats), None);
    }
}
