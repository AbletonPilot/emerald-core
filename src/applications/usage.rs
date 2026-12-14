//! Probe **how recently** an application bundle was opened by the user.
//!
//! Uses Spotlight's `kMDItemLastUsedDate` attribute, which LaunchServices
//! updates every time the user activates an app. This is distinct from
//! bundle mtime (which only changes on install/update) — an app updated
//! yesterday but never opened is still _unused_.
//!
//! ## Implementation
//!
//! Calls the Metadata framework directly via `MDItemCreateWithURL` +
//! `MDItemCopyAttribute`. This replaced an earlier `mdls(1)` subprocess
//! shellout — fork+exec dominated the cost (~12 ms/app), so a 200-app
//! machine spent multiple seconds in the Smart Care Applications axis.
//! The native call is single-process IPC to `mds` and runs ~50× faster.
//!
//! Apps that have never been opened return a NULL attribute, surfaced as
//! `None` to the caller — _never opened_ is intentionally NOT classified
//! as _unused_, since a freshly installed app is just new, not abandoned.
//!
//! Batch lookups run in parallel via Rayon. `MDItemCopyAttribute` is
//! thread-safe, and each query holds only its own CF retain — no shared
//! mutable state.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use rayon::prelude::*;

#[cfg(target_os = "macos")]
use core_foundation::{
    base::{CFType, CFTypeRef, TCFType},
    date::CFDate,
    string::CFString,
    url::CFURL,
};

/// Reads `kMDItemLastUsedDate` from Spotlight metadata.
pub struct UsageProbe;

impl UsageProbe {
    /// Days since the bundle at `path` was last opened by the user.
    ///
    /// Returns `None` when:
    /// - the bundle has never been opened (Spotlight returns a NULL attribute),
    /// - Spotlight has no record (indexing disabled / volume not indexed),
    /// - the path can't be converted to a CFURL or `MDItemCreateWithURL` fails.
    pub fn last_used_days(path: &Path) -> Option<u64> {
        Self::last_used_days_at(path, Utc::now())
    }

    /// Same as [`UsageProbe::last_used_days`], but with an injected clock for testing.
    pub fn last_used_days_at(path: &Path, now: DateTime<Utc>) -> Option<u64> {
        let last_used = read_last_used_date(path)?;
        Some(days_since(last_used, now))
    }

    /// Resolve `last_used_days` for many bundles in parallel.
    ///
    /// Returns a map from each input path to its result. Paths whose probe
    /// failed map to `None` so callers can distinguish "never opened" from
    /// "not in input" without a separate signal.
    pub fn batch(paths: &[PathBuf]) -> HashMap<PathBuf, Option<u64>> {
        let now = Utc::now();
        paths
            .par_iter()
            .map(|p| (p.clone(), Self::last_used_days_at(p, now)))
            .collect()
    }
}

/// Read `kMDItemLastUsedDate` for `path` via the Metadata framework.
///
/// `None` covers every failure mode (path conversion, missing MDItem,
/// NULL attribute, type mismatch) — callers don't need to distinguish.
#[cfg(target_os = "macos")]
fn read_last_used_date(path: &Path) -> Option<DateTime<Utc>> {
    use core_foundation::base::kCFAllocatorDefault;

    let url = CFURL::from_path(path, true)?;
    let attr_name = CFString::new("kMDItemLastUsedDate");

    // SAFETY: `MDItemCreateWithURL` returns a +1 retained `MDItemRef` (or NULL).
    // We hand it to `MDItem`, which adopts the +1 and releases on drop. The
    // CFURL ref passed in remains owned by `url`'s `TCFType` wrapper.
    let item = unsafe {
        let raw = ffi::MDItemCreateWithURL(kCFAllocatorDefault, url.as_concrete_TypeRef());
        if raw.is_null() {
            return None;
        }
        MDItem::from_raw(raw)
    };

    // SAFETY: `MDItemCopyAttribute` returns a +1 retained CFTypeRef (or NULL)
    // for an existing attribute. We adopt that +1 with `wrap_under_create_rule`
    // — `CFType` releases on drop. Passing `attr_name.as_concrete_TypeRef()`
    // hands an unretained CFStringRef which the callee does not store.
    let value = unsafe {
        let raw = ffi::MDItemCopyAttribute(item.as_ptr(), attr_name.as_concrete_TypeRef());
        if raw.is_null() {
            return None;
        }
        CFType::wrap_under_create_rule(raw)
    };

    // Spotlight stores the timestamp as a CFDate — bail rather than guess if
    // a future macOS version changes the type.
    let date = value.downcast::<CFDate>()?;
    Some(cf_date_to_utc(&date))
}

#[cfg(not(target_os = "macos"))]
fn read_last_used_date(_path: &Path) -> Option<DateTime<Utc>> {
    None
}

/// Convert `CFDate`'s seconds-since-2001 epoch to `DateTime<Utc>`.
///
/// `CFAbsoluteTime` is fractional seconds; we take whole seconds since the
/// caller only wants day-level granularity. `from_timestamp` returns `None`
/// on overflow (< 1970 or > i64 max), which covers garbage CFDates safely.
#[cfg(target_os = "macos")]
fn cf_date_to_utc(date: &CFDate) -> DateTime<Utc> {
    use core_foundation::date::kCFAbsoluteTimeIntervalSince1970;

    // SAFETY: `kCFAbsoluteTimeIntervalSince1970` is a static `f64` constant
    // exported by CoreFoundation; reading it is always safe.
    let unix_secs = date.abs_time() + unsafe { kCFAbsoluteTimeIntervalSince1970 };
    DateTime::<Utc>::from_timestamp(unix_secs as i64, 0).unwrap_or_else(Utc::now)
}

#[cfg(target_os = "macos")]
struct MDItem(ffi::MDItemRef);

#[cfg(target_os = "macos")]
impl MDItem {
    /// Adopt a +1 retained `MDItemRef`. Caller must not release it again.
    unsafe fn from_raw(ptr: ffi::MDItemRef) -> Self {
        debug_assert!(!ptr.is_null());
        Self(ptr)
    }

    fn as_ptr(&self) -> ffi::MDItemRef {
        self.0
    }
}

#[cfg(target_os = "macos")]
impl Drop for MDItem {
    fn drop(&mut self) {
        // SAFETY: `self.0` was a +1 retained MDItemRef from `MDItemCreateWithURL`,
        // never released elsewhere; releasing once balances the create.
        unsafe { core_foundation::base::CFRelease(self.0 as CFTypeRef) }
    }
}

#[cfg(target_os = "macos")]
mod ffi {
    use core_foundation::base::{CFAllocatorRef, CFTypeRef};
    use core_foundation::string::CFStringRef;
    use core_foundation::url::CFURLRef;

    pub type MDItemRef = *const std::ffi::c_void;

    extern "C" {
        pub fn MDItemCreateWithURL(allocator: CFAllocatorRef, url: CFURLRef) -> MDItemRef;
        pub fn MDItemCopyAttribute(item: MDItemRef, name: CFStringRef) -> CFTypeRef;
    }
}

/// Whole days from `last_used` to `now`, saturating at 0 for clock skew.
fn days_since(last_used: DateTime<Utc>, now: DateTime<Utc>) -> u64 {
    let delta = now.signed_duration_since(last_used).num_seconds();
    if delta <= 0 {
        0
    } else {
        (delta as u64) / crate::SECS_PER_DAY
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(year: i32, month: u32, day: u32, hour: u32, min: u32, sec: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(year, month, day, hour, min, sec)
            .unwrap()
    }

    #[test]
    fn days_since_simple() {
        let last = at(2026, 1, 1, 0, 0, 0);
        let now = at(2026, 1, 11, 0, 0, 0);
        assert_eq!(days_since(last, now), 10);
    }

    #[test]
    fn days_since_partial_day_rounds_down() {
        let last = at(2026, 1, 1, 0, 0, 0);
        let now = at(2026, 1, 1, 23, 59, 59);
        assert_eq!(days_since(last, now), 0);
    }

    #[test]
    fn days_since_future_clock_skew_saturates_zero() {
        let last = at(2026, 1, 10, 0, 0, 0);
        let now = at(2026, 1, 1, 0, 0, 0);
        assert_eq!(days_since(last, now), 0);
    }

    #[test]
    fn last_used_days_at_returns_none_for_nonexistent_path() {
        let path = Path::new("/Applications/__definitely_not_real__.app");
        let now = Utc::now();
        assert_eq!(UsageProbe::last_used_days_at(path, now), None);
    }

    #[test]
    fn batch_handles_empty_input() {
        let result = UsageProbe::batch(&[]);
        assert!(result.is_empty());
    }

    /// `CFDate` epoch is 2001-01-01 UTC. Verify the conversion lands on the
    /// known unix timestamp for that instant — guards against accidental sign
    /// flips or off-by-one when refactoring the time math.
    #[cfg(target_os = "macos")]
    #[test]
    fn cf_date_epoch_maps_to_2001_unix() {
        let date = core_foundation::date::CFDate::new(0.0);
        let converted = cf_date_to_utc(&date);
        assert_eq!(converted.timestamp(), 978_307_200);
    }

    /// Real-world smoke test: probing every bundle in `/Applications` must
    /// not panic, and the result map must be 1:1 with the input. Skipped
    /// when no apps are present (CI sandboxes, fresh VMs).
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "layer-b: probes Spotlight metadata for apps in /Applications"]
    fn last_used_days_resolves_for_real_app() {
        let apps: Vec<PathBuf> = std::fs::read_dir("/Applications")
            .ok()
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("app"))
            .collect();

        if apps.is_empty() {
            return;
        }

        let result = UsageProbe::batch(&apps);
        assert_eq!(result.len(), apps.len());
    }
}
