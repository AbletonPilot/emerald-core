//! Integration tests for FFI thread safety.
//!
//! Regression coverage for §5.3 "`integration_ffi_concurrent.rs` — 동일
//! 메서드를 여러 스레드에서 동시 호출, deadlock / race 없음 검증".
//!
//! Motivation
//! ----------
//! UniFFI `#[derive(uniffi::Object)]` objects become `Arc<T>` on the Swift
//! side and are freely shared across Swift Tasks / GCD queues. `EmeraldEngine`
//! serialises some state via `Mutex<Monitor>` and `Mutex<Option<RealtimeProtection>>`.
//! These tests ensure:
//!
//!   1. Parallel calls to the **same** method (both monitor-locking and
//!      lock-free) complete without deadlock, poisoning, or panic escape.
//!   2. Interleaved calls to **different** methods do not deadlock (no
//!      hidden circular lock acquisition).
//!   3. Free functions (`emerald_version`, `emerald_app_name`) remain
//!      stable under stress.
//!   4. The panic boundary (`safe_call`) stays reliable under concurrent
//!      panic storms — one thread's caught panic does not poison another's.
//!
//! These tests use `std::sync::Barrier` to force near-simultaneous entry
//! and maximise contention.

use std::sync::{Arc, Barrier};
use std::thread;

use emerald_core::ffi::{
    _ffi_test_panic_trigger, emerald_app_name, emerald_version, EmeraldEngine, EmeraldError,
};

const THREADS: usize = 16;
const ITERATIONS_PER_THREAD: usize = 32;

fn spawn_barrier_threads<F>(count: usize, work: F) -> Vec<thread::JoinHandle<()>>
where
    F: Fn(usize, Arc<Barrier>) + Send + Sync + 'static,
{
    let barrier = Arc::new(Barrier::new(count));
    let work = Arc::new(work);
    (0..count)
        .map(|idx| {
            let b = Arc::clone(&barrier);
            let w = Arc::clone(&work);
            thread::spawn(move || w(idx, b))
        })
        .collect()
}

#[test]
#[ignore = "layer-b: repeatedly reads current system information under contention"]
fn same_method_parallel_no_deadlock_get_system_info() {
    // `get_system_info` takes `self.monitor.lock()`, so this serialises
    // under the mutex. We verify that N threads all complete without
    // deadlock, that none return an error, and that the returned record
    // is internally consistent (os_name non-empty, memory_total > 0).
    let engine = Arc::new(EmeraldEngine::new());
    let handles = {
        let e = Arc::clone(&engine);
        spawn_barrier_threads(THREADS, move |_, barrier| {
            barrier.wait();
            for _ in 0..ITERATIONS_PER_THREAD {
                let info = e
                    .get_system_info()
                    .expect("get_system_info must not fail under contention");
                assert!(info.memory_total > 0);
                assert!(!info.os_name.is_empty());
            }
        })
    };
    for h in handles {
        h.join()
            .expect("thread panicked — monitor lock must not poison");
    }
}

#[test]
fn lock_free_method_parallel_realtime_default_config() {
    // `realtime_default_config` touches no shared mutex. Under contention
    // it must return identical, deterministic values on every thread.
    let engine = Arc::new(EmeraldEngine::new());
    let handles = {
        let e = Arc::clone(&engine);
        spawn_barrier_threads(THREADS, move |_, barrier| {
            barrier.wait();
            for _ in 0..ITERATIONS_PER_THREAD {
                let cfg = e.realtime_default_config();
                assert_eq!(cfg.debounce_ttl_ms, 2000);
                assert_eq!(cfg.max_scans_per_sec, 50);
                assert_eq!(cfg.burst_capacity, 100);
                assert!(cfg.auto_quarantine);
            }
        })
    };
    for h in handles {
        h.join().expect("thread panicked");
    }
}

#[test]
#[ignore = "layer-b: interleaves live system, cloud-provider, and scheduler probes"]
fn mixed_methods_no_deadlock() {
    // Interleave methods that take the monitor lock with methods that
    // do not, from many threads. If any hidden circular lock order
    // existed (e.g., realtime → monitor vs monitor → realtime), this
    // would deadlock and the test harness would hang until timeout.
    let engine = Arc::new(EmeraldEngine::new());
    let handles = {
        let e = Arc::clone(&engine);
        spawn_barrier_threads(THREADS, move |idx, barrier| {
            barrier.wait();
            for i in 0..ITERATIONS_PER_THREAD {
                match (idx + i) % 4 {
                    0 => {
                        let _ = e.get_system_info();
                    }
                    1 => {
                        let _ = e.realtime_default_config();
                    }
                    2 => {
                        let _ = e.detect_cloud_providers();
                    }
                    _ => {
                        let _ = e.scheduler_status();
                    }
                }
            }
        })
    };
    for h in handles {
        h.join()
            .expect("thread panicked under mixed-method contention");
    }
}

#[test]
fn free_functions_under_stress() {
    // `emerald_version` / `emerald_app_name` are pure — they must be
    // reentrant and return stable values regardless of thread count.
    let handles = spawn_barrier_threads(THREADS, |_, barrier| {
        barrier.wait();
        for _ in 0..ITERATIONS_PER_THREAD * 4 {
            let v = emerald_version();
            let n = emerald_app_name();
            assert!(!v.is_empty());
            assert!(v.contains('.'));
            assert_eq!(n, "Emerald Core");
        }
    });
    for h in handles {
        h.join().expect("thread panicked on free-function call");
    }
}

#[test]
fn concurrent_panics_do_not_poison_safe_call() {
    // Stress the `catch_unwind` boundary: all threads panic repeatedly
    // via `safe_call`. Every call must return `InternalError`; no thread
    // may see a panic escape, and no thread may observe a panic from
    // another thread's closure.
    let handles = spawn_barrier_threads(THREADS, |idx, barrier| {
        barrier.wait();
        for i in 0..ITERATIONS_PER_THREAD {
            let variant = ((idx + i) % 3) as u8; // 0, 1, 2 — all panic variants
            let err =
                _ffi_test_panic_trigger(variant).expect_err("panic must be caught on every call");
            assert!(
                matches!(err, EmeraldError::InternalError { .. }),
                "variant {variant} produced {err:?}, expected InternalError"
            );
        }
    });
    for h in handles {
        h.join()
            .expect("thread panicked — catch_unwind failed under contention");
    }
}

#[test]
#[ignore = "layer-b: repeatedly reads current system information from independent engines"]
fn many_engine_instances_share_no_hidden_state() {
    // Each thread creates its own `EmeraldEngine`. Verify the per-thread
    // monitor mutexes are truly independent — a lock held on one engine
    // must not block another engine.
    let handles = spawn_barrier_threads(THREADS, |_, barrier| {
        barrier.wait();
        for _ in 0..ITERATIONS_PER_THREAD {
            let engine = EmeraldEngine::new();
            let info = engine
                .get_system_info()
                .expect("per-thread engine must work");
            assert!(info.memory_total > 0);
        }
    });
    for h in handles {
        h.join().expect("per-thread engine panicked");
    }
}

#[test]
#[ignore = "layer-b: repeatedly reads current system information while exercising the monitor mutex"]
fn mutex_not_poisoned_after_successful_calls() {
    // If `get_system_info` ever panicked inside the critical section,
    // the mutex would poison and subsequent lock acquisitions would
    // need manual recovery. The `safe_call` wrapper catches the panic
    // outside the lock, but confirm with a back-to-back sequence.
    let engine = Arc::new(EmeraldEngine::new());
    for _ in 0..64 {
        let info = engine.get_system_info().expect("sequential call failed");
        assert!(info.memory_total > 0);
    }
}
