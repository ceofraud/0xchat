//! The parts of DCC that are pure: byte-count, rate and ETA formatting,
//! and turning a stranger's filename into one that is safe to create.
//!
//! Compiled whether or not the `dcc` feature is on. Both `crate::dcc` and
//! `stub.rs` (the `--no-default-features` stand-in) re-export from
//! here rather than each carrying an implementation — the two copies had
//! drifted, and the stub was the weaker one (missing the trailing-dot/
//! space trim and Windows device-name defusal). Nothing here does I/O or
//! reads a clock, so it costs a stub build nothing to include.

/// A human-readable byte count: `900 B`, `1.5 MB`, …
pub fn format_size(bytes: u64) -> String {
    const K: f64 = 1024.0;
    let b = bytes as f64;
    if b < K {
        format!("{bytes} B")
    } else if b < K * K {
        format!("{:.1} KB", b / K)
    } else if b < K * K * K {
        format!("{:.1} MB", b / K / K)
    } else {
        format!("{:.1} GB", b / K / K / K)
    }
}

/// A human-readable transfer rate: `8.4 MB/s`. Empty when there's no
/// meaningful rate yet (0 or non-finite, e.g. before a second sample).
pub fn format_rate(bytes_per_sec: f64) -> String {
    if !bytes_per_sec.is_finite() || bytes_per_sec <= 0.0 {
        return String::new();
    }
    format!("{}/s", format_size(bytes_per_sec.round() as u64))
}

/// `1_339_200` seconds -> `"15d 12h"`. Used for a pack's age/last-seen in
/// the XDCC Browser — a coarser, elapsed-time cousin of [`format_eta`]'s
/// remaining-time estimate, kept next to it so the two duration formats
/// stay reasoned about together instead of drifting.
pub fn humanize_age(secs: u64) -> String {
    const MIN: u64 = 60;
    const HOUR: u64 = 60 * MIN;
    const DAY: u64 = 24 * HOUR;
    if secs < MIN {
        format!("{secs}s")
    } else if secs < HOUR {
        format!("{}m", secs / MIN)
    } else if secs < DAY {
        format!("{}h {:02}m", secs / HOUR, (secs % HOUR) / MIN)
    } else {
        format!("{}d {:02}h", secs / DAY, (secs % DAY) / HOUR)
    }
}

/// A human-readable ETA for `remaining` bytes at `rate` bytes/second:
/// `9s`, `4m 12s`, `1h 02m`. Empty when the rate is 0/non-finite (no basis
/// for an estimate) or there's nothing left to transfer.
pub fn format_eta(remaining: u64, rate: f64) -> String {
    if !rate.is_finite() || rate <= 0.0 || remaining == 0 {
        return String::new();
    }
    let secs = (remaining as f64 / rate).round() as u64;
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m {s:02}s")
    } else {
        format!("{s}s")
    }
}

/// Strip path separators and other filesystem-hostile characters from a
/// peer-supplied filename before saving it (a `DCC SEND` filename is
/// attacker-controlled). Leading dots are dropped too so the result can
/// never be a hidden/`..`-style name.
pub fn sanitize_filename(name: &str) -> String {
    let mut out: String = name
        .chars()
        .filter(|c| {
            !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                && !c.is_control()
                && !is_bidi_control(*c)
        })
        .collect();
    while out.starts_with('.') {
        out.remove(0);
    }
    // Windows silently strips trailing dots/spaces when opening a file, so
    // "report.txt " and "report.txt" are the same file there
    out = out.trim_end_matches(['.', ' ']).to_string();
    if out.trim().is_empty() {
        return "download".into();
    }
    if is_reserved_device_name(&out) {
        // on Windows, "NUL"/"COM1" etc. are devices whatever the
        // extension; opening one wouldn't create a file and could block
        // on hardware. Prefixing keeps the name visible as an ordinary file.
        out.insert(0, '_');
    }
    out
}

/// Unicode bidirectional formatting characters. Invisible, but they reorder
/// what is displayed: `invoice\u{202E}fdp.exe` shows as `invoiceexe.pdf`.
fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// Whether `name` is one of the MS-DOS device names Windows still
/// reserves. Applies to the stem (`CON`, `con.txt`, `COM1.bin` are all the
/// device), case-insensitive. Checked on every platform, not just
/// `cfg(windows)`: a file received on Linux may get copied to Windows later.
fn is_reserved_device_name(name: &str) -> bool {
    const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    if RESERVED.iter().any(|r| stem.eq_ignore_ascii_case(r)) {
        return true;
    }
    // COM1-COM9 and LPT1-LPT9 (COM0/LPT0 are not reserved). Split off the
    // last *character*, not byte: the name is attacker-controlled and
    // sanitize_filename passes non-ASCII through, so len()-1 can land
    // mid-character and str::split_at would panic.
    let Some((last_start, last)) = stem.char_indices().next_back() else {
        return false;
    };
    let prefix = &stem[..last_start];
    (prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT"))
        && matches!(last, '1'..='9')
}

#[cfg(test)]
mod tests {
    //! Live here (not dcc/tests.rs) so they run in the
    //! --no-default-features build too, where filename sanitising had
    //! silently diverged before.

    use super::*;
    #[test]

    fn format_size_is_human_readable() {
        assert_eq!(format_size(0), "0 B");

        assert_eq!(format_size(900), "900 B");

        assert_eq!(format_size(1024), "1.0 KB");

        assert_eq!(format_size(1536), "1.5 KB");

        assert_eq!(format_size(5 * 1024 * 1024), "5.0 MB");

        assert_eq!(format_size(2 * 1024 * 1024 * 1024), "2.0 GB");
    }
    #[test]

    fn humanize_age_buckets() {
        assert_eq!(humanize_age(45), "45s");
        assert_eq!(humanize_age(200), "3m");
        assert_eq!(humanize_age(3700), "1h 01m");
        assert_eq!(humanize_age(1_339_200), "15d 12h");
    }
    #[test]

    fn format_rate_and_eta_are_total() {
        assert_eq!(format_rate(0.0), "");

        assert_eq!(format_rate(-5.0), "");

        assert_eq!(format_rate(f64::NAN), "");

        assert_eq!(format_rate(f64::INFINITY), "");

        assert_eq!(format_rate(1024.0), "1.0 KB/s");

        assert_eq!(format_rate(5.0 * 1024.0 * 1024.0), "5.0 MB/s");

        assert_eq!(format_eta(0, 100.0), "");

        assert_eq!(format_eta(100, 0.0), "");

        assert_eq!(format_eta(100, -1.0), "");

        assert_eq!(format_eta(100, f64::NAN), "");

        assert_eq!(format_eta(100, 10.0), "10s");

        assert_eq!(format_eta(252, 1.0), "4m 12s");

        assert_eq!(format_eta(3723, 1.0), "1h 02m");
        assert!(!format_eta(u64::MAX, 1.0).is_empty()); // no overflow/panic
    }
    #[test]

    fn sanitize_filename_strips_paths() {
        assert_eq!(sanitize_filename("..\\..\\evil.bat"), "evil.bat");

        assert_eq!(
            sanitize_filename("C:\\Users\\x\\file.bin"),
            "CUsersxfile.bin"
        );

        assert_eq!(sanitize_filename("a/b/c.txt"), "abc.txt");

        assert_eq!(sanitize_filename("weird:name*?.txt"), "weirdname.txt");

        assert_eq!(sanitize_filename("...hidden"), "hidden");

        assert_eq!(sanitize_filename(""), "download");

        assert_eq!(sanitize_filename("   "), "download");
    }
    #[test]

    fn sanitize_filename_defuses_windows_device_names() {
        for name in [
            "NUL", "nul", "CON", "con.txt", "AUX", "PRN", "COM1", "com9.bin", "LPT1", "lpt3.dat",
        ] {
            let safe = sanitize_filename(name);

            assert!(
                safe.starts_with('_'),
                "{name} should have been defused, got {safe}"
            );
        }
    }
    /// `sanitize_filename` passes non-ASCII through, so the device-name
    /// check it runs must be UTF-8 safe (splitting a stem a byte from its
    /// end can land mid-character and panic). Non-ASCII names are routine
    /// on XDCC bots, and the panic would fire inside a render frame.
    #[test]

    fn sanitize_filename_survives_multibyte_names() {
        for name in [
            "résumé.pdf", // stem ends in a 2-byte char
            "曲.mp3",     // stem is a single 3-byte char
            "видео.avi",
            "アニメ", // no extension at all
            "café",
            "🎵",   // 4-byte char
            "COMé", // looks like a device name until the last char
        ] {
            // not panicking is the point; the assertion is secondary
            let safe = sanitize_filename(name);

            assert!(!safe.is_empty(), "{name} sanitised to nothing");
        }
    }
    #[test]

    fn sanitize_filename_leaves_lookalike_names_alone() {
        for name in [
            "console.log",
            "connection.txt",
            "COM.txt",
            "COM10.bin",
            "COM0",
            "LPT0",
            "auxiliary.dat",
            "nulls.csv",
        ] {
            assert_eq!(sanitize_filename(name), name, "{name} should be untouched");
        }
    }
    #[test]
    fn sanitize_filename_strips_bidi_overrides() {
        assert_eq!(
            sanitize_filename("invoice\u{202E}fdp.exe"),
            "invoicefdp.exe"
        );
        assert_eq!(
            sanitize_filename("a\u{2066}b\u{2069}c\u{200F}.txt"),
            "abc.txt"
        );
    }
    #[test]

    fn sanitize_filename_trims_trailing_dots_and_spaces() {
        assert_eq!(sanitize_filename("report.txt "), "report.txt");

        assert_eq!(sanitize_filename("report.txt."), "report.txt");

        assert_eq!(sanitize_filename("report.txt . . "), "report.txt");

        assert_eq!(sanitize_filename("..."), "download");
    }
}
