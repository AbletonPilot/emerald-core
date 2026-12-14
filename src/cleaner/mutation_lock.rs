//! Read-only verification: a one-way lock that refuses every change to user files (Trash,
//! delete, quarantine, restore, exclusion writes) for the rest of the process. Only a DEBUG
//! build of the app turns it on; nothing turns it off.

#[cfg(not(test))]
static LOCKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
thread_local! {
    // shortcut: per test thread, so the unit tests that lock run beside the ones that change
    // files; the shipped lock is process-wide.
    static LOCKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn lock() {
    #[cfg(not(test))]
    LOCKED.store(true, std::sync::atomic::Ordering::SeqCst);
    #[cfg(test)]
    LOCKED.with(|locked| locked.set(true));
}

pub fn is_locked() -> bool {
    #[cfg(not(test))]
    return LOCKED.load(std::sync::atomic::Ordering::SeqCst);
    #[cfg(test)]
    return LOCKED.with(std::cell::Cell::get);
}

/// The refusal every central mutation returns first while the lock is on.
pub(crate) fn refuse_if_locked() -> Result<(), super::CleanError> {
    if is_locked() {
        return Err(super::CleanError::InvalidPlan {
            reason: "changes are locked for this session".into(),
        });
    }
    Ok(())
}
