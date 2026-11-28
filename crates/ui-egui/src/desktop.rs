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

/// The window's app id: the Wayland `app_id` and the X11 `WM_CLASS` class,
/// which the desktop matches against `<APP_ID>.desktop` (or its
/// `StartupWMClass`) to find the dock/taskbar icon. Set on every viewport so
/// dialogs group under the main window instead of showing up as an extra,
/// iconless app.
pub const APP_ID: &str = "0xchat";

/// Linux desktops (GNOME on Wayland in particular) ignore the icon a window
/// sets on itself and take it from a `.desktop` file matching the window's
/// app id; without one the dock shows a generic cog. The Linux package is a
/// plain binary with no installer, so the app registers itself: it writes
/// the icon and `~/.local/share/applications/0xchat.desktop` pointing at the
/// running binary, rewriting them only when they differ (a moved or newer
/// binary). Best-effort: a failure leaves the generic icon. GNOME picks a new
/// entry up within a moment; a window already open when the entry first
/// appears may keep the generic icon until the next launch.
#[cfg(target_os = "linux")]
pub fn register_linux_desktop_entry() {
    use std::path::PathBuf;

    let data_home = match std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => match std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            Some(home) => PathBuf::from(home).join(".local/share"),
            None => return,
        },
    };
    // An AppImage's own path is in $APPIMAGE; current_exe is the
    // temporary mount, gone after exit.
    let exe = match std::env::var_os("APPIMAGE").filter(|v| !v.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => match std::env::current_exe() {
            Ok(path) => path,
            Err(_) => return,
        },
    };

    let icon = data_home.join("icons").join(format!("{APP_ID}.png"));
    let entry = data_home
        .join("applications")
        .join(format!("{APP_ID}.desktop"));
    write_if_changed(&icon, include_bytes!("../../../assets/icon.png"));
    write_if_changed(&entry, desktop_entry(&exe, &icon).as_bytes());
}

#[cfg(target_os = "linux")]
fn write_if_changed(path: &std::path::Path, contents: &[u8]) {
    if std::fs::read(path).is_ok_and(|old| old == contents) {
        return;
    }
    let Some(dir) = path.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    // via a temp file, so the desktop never reads a half-written entry
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, contents).is_ok() && std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// The `.desktop` file for `exe`, with `icon` as an absolute path (works
/// whatever icon theme is active, and needs no theme-cache update).
#[cfg(any(target_os = "linux", test))]
fn desktop_entry(exe: &std::path::Path, icon: &std::path::Path) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=0xchat\n\
         GenericName=IRC Client\n\
         Comment=Chat on IRC\n\
         Exec={}\n\
         Icon={}\n\
         Terminal=false\n\
         Categories=Network;Chat;IRCClient;\n\
         StartupWMClass={APP_ID}\n\
         StartupNotify=true\n",
        exec_quote(&exe.to_string_lossy()),
        escape_value(&icon.to_string_lossy()),
    )
}

/// One `Exec` argument, quoted per the Desktop Entry spec: inside double
/// quotes, `"`, `` ` ``, `$` and `\` take a backslash, `%` doubles (field
/// codes), and then the whole key's value is escaped once more as a string.
#[cfg(any(target_os = "linux", test))]
fn exec_quote(arg: &str) -> String {
    let mut quoted = String::from("\"");
    for c in arg.chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                quoted.push('\\');
                quoted.push(c);
            }
            '%' => quoted.push_str("%%"),
            _ => quoted.push(c),
        }
    }
    quoted.push('"');
    escape_value(&quoted)
}

/// A string value's escapes: `\\`, and the control characters a path could
/// in theory hold.
#[cfg(any(target_os = "linux", test))]
fn escape_value(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
        .replace('\r', "\\r")
}

#[cfg(test)]
mod tests {

    #[test]
    fn desktop_entry_points_at_the_binary_and_matches_the_app_id() {
        use std::path::Path;
        let entry = super::desktop_entry(
            Path::new("/home/u/My Apps/0xchat"),
            Path::new("/home/u/.local/share/icons/0xchat.png"),
        );
        assert!(entry.starts_with("[Desktop Entry]\n"));
        assert!(
            entry.contains("\nExec=\"/home/u/My Apps/0xchat\"\n"),
            "{entry}"
        );
        assert!(entry.contains("\nIcon=/home/u/.local/share/icons/0xchat.png\n"));
        assert!(entry.contains(&format!("\nStartupWMClass={}\n", super::APP_ID)));
    }

    #[test]
    fn exec_paths_are_quoted_per_the_spec() {
        // `$` and `"` get a backslash, which the string escape then doubles;
        // `%` doubles so it isn't read as a field code
        assert_eq!(super::exec_quote("/a b/$x\"%"), r#""/a b/\\$x\\"%%""#);
        assert_eq!(super::exec_quote(r"/a\b"), r#""/a\\\\b""#);
    }

    #[cfg(unix)]
    #[test]
    fn a_launched_helper_process_is_reaped() {
        let reaper = crate::desktop::spawn_and_reap(std::process::Command::new("true"))
            .expect("`true` starts");
        // the thread returns only once wait() has collected the exit status
        reaper.join().unwrap();
    }
}
