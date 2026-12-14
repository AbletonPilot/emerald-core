//! Token-bucket rate limiter for the real-time scan pipeline.

use std::time::Instant;

/// Token bucket rate limiter: allows sustained rate + burst capacity.
pub(super) struct RateLimiter {
    tokens: f64,
    max_tokens: f64,
    /// tokens per second
    refill_rate: f64,
    last_refill: Instant,
}

impl RateLimiter {
    pub(super) fn new(max_per_sec: u32, burst_capacity: u32) -> Self {
        Self {
            tokens: burst_capacity as f64,
            max_tokens: burst_capacity as f64,
            refill_rate: max_per_sec as f64,
            last_refill: Instant::now(),
        }
    }

    /// Try to consume one token. Returns true if allowed, false if rate-limited.
    pub(super) fn try_acquire(&mut self) -> bool {
        self.try_acquire_at(Instant::now())
    }

    /// [`Self::try_acquire`] against an explicit clock reading, so tests control time.
    fn try_acquire_at(&mut self, now: Instant) -> bool {
        self.refill(now);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    fn refill(&mut self, now: Instant) {
        let elapsed = now.duration_since(self.last_refill).as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.refill_rate).min(self.max_tokens);
        self.last_refill = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn test_rate_limiter_allows_burst() {
        let mut limiter = RateLimiter::new(10, 5);
        let start = limiter.last_refill;
        // Should allow burst of 5
        for _ in 0..5 {
            assert!(limiter.try_acquire_at(start));
        }
        // 6th should fail (no tokens left, no time elapsed)
        assert!(!limiter.try_acquire_at(start));
    }

    #[test]
    fn test_rate_limiter_refill() {
        let mut limiter = RateLimiter::new(1, 1);
        let start = limiter.last_refill;
        assert!(limiter.try_acquire_at(start));
        assert!(!limiter.try_acquire_at(start));

        // 1 token/sec: still empty just before the boundary, refilled exactly at it.
        assert!(!limiter.try_acquire_at(start + Duration::from_millis(999)));
        assert!(limiter.try_acquire_at(start + Duration::from_millis(1000)));
        assert!(!limiter.try_acquire_at(start + Duration::from_millis(1000)));
    }

    #[test]
    fn test_rate_limiter_refill_is_capped_at_burst() {
        let mut limiter = RateLimiter::new(1, 2);
        let start = limiter.last_refill;
        assert!(limiter.try_acquire_at(start));
        assert!(limiter.try_acquire_at(start));

        // A long idle period refills only up to the burst capacity.
        let later = start + Duration::from_secs(3600);
        assert!(limiter.try_acquire_at(later));
        assert!(limiter.try_acquire_at(later));
        assert!(!limiter.try_acquire_at(later));
    }

    #[test]
    fn test_rate_limiter_wall_clock_entry_uses_same_policy() {
        let mut limiter = RateLimiter::new(0, 1);
        assert!(limiter.try_acquire());
        assert!(!limiter.try_acquire());
    }
}
