//! 0xchat — a minimal RFC 2812 Internet Relay Chat client with a GUI.

// Release builds are GUI apps on Windows: without this a console window
// opens alongside the app, and closing it kills 0xchat. Debug builds keep
// the console for stderr.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod bars;
mod command_palette;
mod desktop;
mod dialogs;
mod fonts;
mod helpers;
mod local_offset;
#[cfg(target_os = "macos")]
mod native_menu;
mod nav;
mod nickserv;
mod platform;
mod render;
mod tabs;
#[cfg(test)]
mod test_support;
mod theme;
mod view;
mod waker;
mod windows;

use eframe::egui;
use oxchat_core::app::IrcApp;
use oxchat_core::config;

fn main() -> eframe::Result<()> {
    // Deliberately no `set_data_dir`: this frontend wants the engine's own
    // resolution (the platform config dir, or the exe dir in portable mode
    // — `set_data_dir` is for frontends whose host dictates it).

    // Falls back to UTC on failure; re-read every minute while running.
    let utc_offset_secs = local_offset::current().unwrap_or(0);

    // Double-click launches have no console, so a crash otherwise leaves no trace.
    let default_hook = std::panic::take_hook();
    // The backtrace makes a user's crash.log actionable; force-captured
    // since RUST_BACKTRACE is never set on a double-click launch.
    std::panic::set_hook(Box::new(move |info| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        oxchat_core::paths::log_crash(&format!("{info}\n{backtrace}"));
        default_hook(info);
    }));

    // Reloaded inside `build_app` (which only gets `CreationContext`); reading
    // one small JSON file twice is negligible and keeps this next to `NativeOptions`.
    let cfg = config::Config::load();

    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1100.0, 695.0])
        .with_min_inner_size([480.0, 360.0])
        .with_clamp_size_to_monitor_size(true)
        .with_title("0xchat")
        .with_app_id(desktop::APP_ID)
        .with_icon(windows::app_icon());

    // Before the window maps, so the dock finds the entry for it.
    #[cfg(target_os = "linux")]
    desktop::register_linux_desktop_entry();

    // eframe's `centered` overwrites `position`, so only center when there's
    // no saved geometry to restore.
    let mut centered = true;
    if let Some(w) = cfg.window.filter(|w| w.width >= 480.0 && w.height >= 360.0) {
        viewport = viewport
            .with_inner_size([w.width, w.height])
            .with_position([w.x, w.y])
            .with_maximized(w.maximized);
        centered = false;
    }

    let options = eframe::NativeOptions {
        viewport,
        centered,
        ..Default::default()
    };

    let result = eframe::run_native(
        "0xchat",
        options,
        Box::new(move |cc| Ok(Box::new(app::EguiApp::new(build_app(cc, utc_offset_secs))))),
    );
    if let Err(e) = &result {
        report_startup_failure(e);
    }
    result
}

/// The window never opened — when the renderer failed, typically for want
/// of a usable graphics driver (RDP sessions, VMs, a basic display
/// adapter). A double-click launch has no console to print to, so say so
/// in a native dialog and in `crash.log`.
fn report_startup_failure(error: &eframe::Error) {
    let detail = format!("could not open the 0xchat window: {error}");
    oxchat_core::paths::log_crash(&detail);
    let hint = if matches!(error, eframe::Error::Wgpu(_)) {
        "\n\n0xchat draws its window on the GPU, through Metal, Direct3D 12, \
         Vulkan or OpenGL. Updating the graphics driver usually fixes this; \
         remote-desktop sessions and virtual machines often lack one."
    } else {
        ""
    };
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("0xchat could not start")
        .set_description(format!("{detail}{hint}"))
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}

/// Build the shared engine state plus everything egui-specific that has to
/// happen once at startup: a [`waker::waker`] that repaints via
/// `cc.egui_ctx`, and the bold monospace font registration.
fn build_app(cc: &eframe::CreationContext<'_>, utc_offset_secs: i32) -> IrcApp {
    let mut app = IrcApp::new(waker::waker(cc.egui_ctx.clone()));
    // through the same guard as every frame, so the first one doesn't
    // install the same fonts again
    app::sync_fonts(
        &cc.egui_ctx,
        fonts::FontPrefs {
            ui_font: app.ui.ui_font.as_ref(),
            chat_font: app.ui.chat_font.as_ref(),
        },
    );
    app.ui.utc_offset_secs = utc_offset_secs;
    app
}
