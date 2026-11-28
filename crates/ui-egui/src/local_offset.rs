//! The local timezone's offset from UTC, read again while the app runs so
//! message timestamps follow a daylight-saving change in a long session.
//!
//! `time::UtcOffset::current_local_offset` can't do that on Unix: it refuses
//! once the process has more than one thread, because the libc lookup
//! races a concurrent `setenv("TZ")`. Nothing in 0xchat sets environment
//! variables after startup, so on Unix this asks libc directly.

/// How often the offset is read again.
pub const RECHECK: std::time::Duration = std::time::Duration::from_secs(60);

/// Seconds east of UTC right now, or `None` when the platform can't say.
#[cfg(unix)]
pub fn current() -> Option<i32> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    let now = libc::time_t::try_from(now).ok()?;
    // SAFETY: `tm` is plain integers (and a nullable pointer), so zeroed is
    // a valid value, and localtime_r only writes the `tm` it is handed.
    let (tm, result) = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        let result = libc::localtime_r(&now, &mut tm);
        (tm, result)
    };
    if result.is_null() {
        return None;
    }
    i32::try_from(tm.tm_gmtoff).ok()
}

/// Seconds east of UTC right now, or `None` when the platform can't say.
/// Outside Unix the `time` crate has no thread restriction.
#[cfg(not(unix))]
pub fn current() -> Option<i32> {
    time::UtcOffset::current_local_offset()
        .ok()
        .map(|o| o.whole_seconds())
}

#[cfg(test)]
mod tests {
    #[test]
    fn works_with_threads_running() {
        // the test harness has several threads, the case `time` refuses
        let offset = super::current().expect("a local offset");
        assert!(offset.abs() <= 18 * 3600, "{offset}");
    }
}
