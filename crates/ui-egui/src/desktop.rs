//! Desktop integration: handing a folder to the OS file manager and
//! launching helper processes without leaving zombies behind.

/// Open `path` in the OS's file manager (Explorer/Finder/whatever the
/// desktop's `xdg-open` resolves to) — the Transfers view's "Open Download
/// Location" button. Best-effort: a launch failure (missing file manager,
/// deleted folder, …) is silently ignored rather than surfaced, matching how
/// the rest of the desktop-integration code in this frontend behaves.
pub fn open_folder(path: &std::path::Path) {
    #[cfg(target_os = "windows")]
    let mut command = std::process::Command::new("explorer");
    #[cfg(target_os = "macos")]
    let mut command = std::process::Command::new("open");
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = std::process::Command::new("xdg-open");
    command.arg(path);
    let _ = spawn_and_reap(command);
}
/// Start `command` and wait for it on a short-lived thread. A dropped
/// `Child` is never waited for, and on Unix every one of them stays behind
/// as a zombie process until the app exits. Returns the waiting thread.
pub fn spawn_and_reap(mut command: std::process::Command) -> Option<std::thread::JoinHandle<()>> {
    let mut child = command.spawn().ok()?;
    std::thread::Builder::new()
        .name("reap-child".into())
        .spawn(move || {
            let _ = child.wait();
        })
        .ok()
}

#[cfg(test)]
mod tests {

    #[cfg(unix)]
    #[test]
    fn a_launched_helper_process_is_reaped() {
        let reaper = crate::desktop::spawn_and_reap(std::process::Command::new("true"))
            .expect("`true` starts");
        // the thread returns only once wait() has collected the exit status
        reaper.join().unwrap();
    }
}
