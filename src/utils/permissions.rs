//! Permission utilities for macOS
//!
//! Handles Full Disk Access and other permission checks

use tracing::{debug, info};

/// Check if Full Disk Access is granted
#[cfg(target_os = "macos")]
pub fn has_full_disk_access() -> bool {
    use std::fs;

    // The most reliable way to check FDA is to try reading ~/.Trash
    // which always exists but requires FDA to list its contents
    let trash_path = crate::home_dir()
        .map(|h| h.join(".Trash"))
        .unwrap_or_default();

    if !trash_path.exists() {
        debug!("Trash path doesn't exist, cannot verify FDA");
        return false; // Cannot verify — assume not granted for safety
    }

    // Try to read the directory
    match fs::read_dir(&trash_path) {
        Ok(_) => {
            debug!("Full Disk Access check passed (can read ~/.Trash)");
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            debug!("Full Disk Access not granted (permission denied on ~/.Trash)");
            false
        }
        Err(e) => {
            debug!("Full Disk Access check failed with unexpected error: {}", e);
            false
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn has_full_disk_access() -> bool {
    true // Not applicable on other platforms
}

/// Open System Preferences to grant Full Disk Access
#[cfg(target_os = "macos")]
pub fn open_full_disk_access_settings() -> Result<(), std::io::Error> {
    use std::process::Command;

    info!("Opening System Preferences for Full Disk Access");

    Command::new("open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
        .spawn()?;

    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn open_full_disk_access_settings() -> Result<(), std::io::Error> {
    warn!("Full Disk Access settings are only available on macOS");
    Ok(())
}

/// Check if app has accessibility permissions
#[cfg(target_os = "macos")]
pub fn has_accessibility_access() -> bool {
    // Use macOS native AXIsProcessTrusted API from ApplicationServices framework
    extern "C" {
        fn AXIsProcessTrusted() -> bool;
    }
    let trusted = unsafe { AXIsProcessTrusted() };
    debug!("Accessibility access check: {}", trusted);
    trusted
}

#[cfg(not(target_os = "macos"))]
pub fn has_accessibility_access() -> bool {
    true
}

/// Request accessibility permissions with an interactive prompt
#[cfg(target_os = "macos")]
pub fn prompt_accessibility_access() -> bool {
    // AXIsProcessTrustedWithOptions with kAXTrustedCheckOptionPrompt = true
    // This shows the system prompt asking the user to grant accessibility access
    use std::ffi::c_void;

    extern "C" {
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            c_str: *const u8,
            encoding: u32,
        ) -> *const c_void;
        fn CFDictionaryCreate(
            allocator: *const c_void,
            keys: *const *const c_void,
            values: *const *const c_void,
            num_values: isize,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> *const c_void;
        fn AXIsProcessTrustedWithOptions(options: *const c_void) -> bool;
        fn CFRelease(cf: *const c_void);

        static kCFBooleanTrue: *const c_void;
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
    }

    // kCFStringEncodingUTF8 = 0x08000100
    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    unsafe {
        let key_str = b"AXTrustedCheckOptionPrompt\0";
        let key = CFStringCreateWithCString(
            std::ptr::null(),
            key_str.as_ptr(),
            K_CF_STRING_ENCODING_UTF8,
        );

        if key.is_null() {
            tracing::warn!("CFStringCreateWithCString returned null");
            return false;
        }

        let keys = [key];
        let values = [kCFBooleanTrue];

        let options = CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            1,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        );

        if options.is_null() {
            CFRelease(key);
            tracing::warn!("CFDictionaryCreate returned null");
            return false;
        }

        let trusted = AXIsProcessTrustedWithOptions(options);

        CFRelease(options);
        CFRelease(key);

        info!("Accessibility prompt result: {}", trusted);
        trusted
    }
}

#[cfg(not(target_os = "macos"))]
pub fn prompt_accessibility_access() -> bool {
    true
}

/// Request accessibility permissions
#[cfg(target_os = "macos")]
pub fn request_accessibility_access() -> Result<(), std::io::Error> {
    use std::process::Command;

    info!("Opening System Preferences for Accessibility");

    Command::new("open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
        .spawn()?;

    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn request_accessibility_access() -> Result<(), std::io::Error> {
    Ok(())
}

/// Check all required permissions and return status
#[derive(Debug, Clone)]
pub struct PermissionStatus {
    pub full_disk_access: bool,
    pub accessibility: bool,
}

impl PermissionStatus {
    /// Check all permissions
    pub fn check() -> Self {
        Self {
            full_disk_access: has_full_disk_access(),
            accessibility: has_accessibility_access(),
        }
    }

    /// Check if all required permissions are granted
    pub fn all_granted(&self) -> bool {
        self.full_disk_access && self.accessibility
    }

    /// Get list of missing permissions
    pub fn missing(&self) -> Vec<&'static str> {
        let mut missing = Vec::new();

        if !self.full_disk_access {
            missing.push("Full Disk Access");
        }
        if !self.accessibility {
            missing.push("Accessibility");
        }

        missing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "layer-b: reads current macOS privacy permission state"]
    fn test_permission_status() {
        let status = PermissionStatus::check();
        // Just ensure it runs without panicking
        let _ = status.all_granted();
        let _ = status.missing();
    }
}
