//! Time-based debounce cache for FSEvents.
//!
//! Backed by `lru::LruCache` so capacity is bounded under high event volumes —
//! the least-recently-used path is evicted when the configured limit is hit.

use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Time-based debounce cache: tracks (path → last_scan_time).
pub(super) struct DebounceCache {
    pub(super) entries: lru::LruCache<PathBuf, Instant>,
    ttl: Duration,
}

impl DebounceCache {
    pub(super) fn new(ttl: Duration, max_entries: usize) -> Self {
        let cap = NonZeroUsize::new(max_entries).unwrap_or(NonZeroUsize::new(50_000).unwrap());
        Self {
            entries: lru::LruCache::new(cap),
            ttl,
        }
    }

    /// Check if a path was recently scanned (within TTL).
    /// If not recently scanned, inserts it and returns false.
    /// If recently scanned, returns true (should skip).
    pub(super) fn should_skip(&mut self, path: &PathBuf) -> bool {
        let now = Instant::now();

        // `get` promotes the entry to most-recently-used
        if let Some(last_scan) = self.entries.get(path) {
            if now.duration_since(*last_scan) < self.ttl {
                return true; // Still within TTL, skip
            }
        }

        // Insert or update; LruCache auto-evicts oldest when at capacity
        self.entries.put(path.clone(), now);
        false
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
    }

    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_debounce_cache_ttl_skip() {
        let mut cache = DebounceCache::new(Duration::from_secs(2), 100);
        let path = PathBuf::from("/test/file.txt");

        // First access: should NOT skip
        assert!(!cache.should_skip(&path));
        // Immediate second access: should skip (within TTL)
        assert!(cache.should_skip(&path));
    }

    #[test]
    fn test_debounce_cache_ttl_expiry() {
        let mut cache = DebounceCache::new(Duration::from_millis(50), 100);
        let path = PathBuf::from("/test/file.txt");

        assert!(!cache.should_skip(&path));
        // Wait for TTL to expire
        std::thread::sleep(Duration::from_millis(60));
        // Should NOT skip after TTL expiry
        assert!(!cache.should_skip(&path));
    }

    #[test]
    fn test_debounce_cache_different_paths() {
        let mut cache = DebounceCache::new(Duration::from_secs(2), 100);
        let path_a = PathBuf::from("/test/a.txt");
        let path_b = PathBuf::from("/test/b.txt");

        assert!(!cache.should_skip(&path_a));
        assert!(!cache.should_skip(&path_b)); // Different path, should NOT skip
        assert!(cache.should_skip(&path_a)); // Same path, SHOULD skip
    }

    #[test]
    fn test_debounce_cache_eviction() {
        let mut cache = DebounceCache::new(Duration::from_secs(10), 10);

        // Fill to capacity
        for i in 0..10 {
            let path = PathBuf::from(format!("/test/{i}.txt"));
            assert!(!cache.should_skip(&path));
        }
        assert_eq!(cache.len(), 10);

        // One more should trigger eviction (LRU drops oldest)
        let overflow = PathBuf::from("/test/overflow.txt");
        assert!(!cache.should_skip(&overflow));
        // Should still be at-or-under capacity
        assert!(cache.len() <= 10);
    }

    #[test]
    fn test_debounce_cache_clear() {
        let mut cache = DebounceCache::new(Duration::from_secs(2), 100);
        cache.should_skip(&PathBuf::from("/a"));
        cache.should_skip(&PathBuf::from("/b"));
        assert_eq!(cache.len(), 2);

        cache.clear();
        assert_eq!(cache.len(), 0);
    }
}
