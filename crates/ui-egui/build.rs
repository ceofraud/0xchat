//! Embeds `assets/icon.ico` as the `0xchat.exe` resource icon (Explorer,
//! taskbar, Alt+Tab, pinned shortcuts) — separate from the runtime window
//! icon set via `eframe::icon_data` in `main.rs`, which only takes effect
//! once the window is actually open. Also names the exe for Task Manager
//! and the firewall prompt a DCC listener triggers; winresource would
//! otherwise show the crate name, `oxchat-egui`.

fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("../../assets/icon.ico")
            .set("FileDescription", "0xchat")
            .set("ProductName", "0xchat")
            .set("OriginalFilename", "0xchat.exe")
            .compile()
            .expect("failed to embed assets/icon.ico into the exe resources");
    }
}
