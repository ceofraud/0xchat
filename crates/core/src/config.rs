//! Persistence of connection & identity settings to `config.json` in the
//! app's data directory (see [`crate::paths`]). [`Config::load`] restores it
//! on startup; [`Config::save`] writes it back. Saves are atomic; a corrupt
//! file is quarantined rather than overwritten.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

/// A saved server: connection target plus the identity to use for it.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct ServerEntry {
    pub name: String,
    pub nick: String,
    pub username: String,
    pub realname: String,
    pub password: String,
    /// SASL account name; empty means log in as the nick.
    pub account: String,
    pub host: String,
    /// Kept textual so the UI can hold an invalid mid-edit value.
    pub port: String,
    pub tls: bool,
    /// Refuse a TLS certificate that doesn't verify, instead of connecting
    /// without verification. On for servers added from now on; a saved
    /// entry without the field keeps the old fallback (serde's `false`).
    #[serde(default)]
    pub require_valid_cert: bool,
    pub auto_reconnect: bool,
    /// Comma-separated channels to `JOIN` after registering.
    #[serde(default)]
    pub auto_join: String,
    /// Use this server's own identity instead of the global one. Entries
    /// predating this flag default to `true` (legacy per-server identity
    /// preserved); a new entry defaults to `false`.
    #[serde(default = "default_override_identity")]
    pub override_identity: bool,
    /// Connect automatically on app start.
    #[serde(default)]
    pub auto_connect: bool,
    /// Sent to NickServ as `IDENTIFY` once registered. Plain in memory and
    /// over the FFI; `config.json` only ever holds it sealed (see
    /// [`NICKSERV_SEALED_KEY`]).
    #[serde(default)]
    pub nickserv_password: String,
    /// The NickServ account to identify to; empty means the current nick.
    #[serde(default)]
    pub nickserv_account: String,
}

/// The on-disk key a server's NickServ password is stored under, encrypted
/// by [`crate::secrets::seal`]. The plain `nickserv_password` key is never
/// written.
pub const NICKSERV_SEALED_KEY: &str = "nickserv_password_sealed";

fn default_override_identity() -> bool {
    true
}

impl Default for ServerEntry {
    fn default() -> Self {
        Self {
            name: String::new(),
            nick: "guest".into(),
            username: "guest".into(),
            realname: "Guest User".into(),
            password: String::new(),
            account: String::new(),
            host: String::new(),
            port: "6697".into(),
            tls: true,
            require_valid_cert: true,
            auto_reconnect: false,
            auto_join: String::new(),
            override_identity: false,
            auto_connect: false,
            nickserv_password: String::new(),
            nickserv_account: String::new(),
        }
    }
}

impl ServerEntry {
    /// Build from the legacy flat config fields, for migrating old configs.
    fn from_flat(cfg: &Config) -> Self {
        Self {
            name: cfg.host.trim().to_string(),
            nick: cfg.nick.clone(),
            username: cfg.username.clone(),
            realname: cfg.realname.clone(),
            password: cfg.password.clone(),
            account: cfg.account.clone(),
            host: cfg.host.clone(),
            port: cfg.port.clone(),
            tls: cfg.tls,
            require_valid_cert: false,
            auto_reconnect: cfg.auto_reconnect,
            auto_join: String::new(),
            override_identity: true,
            auto_connect: false,
            nickserv_password: String::new(),
            nickserv_account: String::new(),
        }
    }
}

/// How the MOTD (RFC 2812 §5.1, `375`/`372`/`376`) is shown once it arrives.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
#[derive(Default)]
pub enum MotdDisplay {
    /// Dismissible block at the top of the Server tab.
    Panel,
    /// Separate "MOTD" row in the sidebar.
    Tab,
    /// Written straight into the server transcript text.
    #[default]
    Inline,
}

/// How message timestamps are shown, e.g. `12:34 <nick> text`. Chat lines
/// only, not `***` status lines.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
#[derive(Default)]
pub enum TimeDisplay {
    Off,
    Short,
    #[default]
    Seconds,
}

/// Main window's last geometry, so a restart reopens where the user left
/// it. `x`/`y` are the outer top-left (`ViewportBuilder::with_position`);
/// `width`/`height` are the inner size (`with_inner_size`). Recorded only
/// in normal (non-maximized) state; `maximized` is tracked separately.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct WindowState {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
    /// Size of the monitor the window was on, in points. A different
    /// monitor size at the saved position next time means the display
    /// setup changed and the position may be off-screen.
    #[serde(default)]
    pub monitor: Option<[f32; 2]>,
}

fn default_true() -> bool {
    true
}

/// Default persisted scrollback per channel (live in-memory cap is larger).
fn default_channel_history_lines() -> usize {
    1000
}

/// How long an XDCC pack may go unannounced before it's cleaned up: a
/// week. iroffer bots re-announce their whole catalogue every few minutes
/// to hours, so anything still offered is refreshed many times over in
/// that span — what goes stale is a pack the bot dropped, or a bot that's
/// gone. Long enough that a weekend or a few days offline doesn't wipe a
/// catalogue the user will be back for.
fn default_xdcc_cleanup_after() -> u32 {
    7
}

fn default_ui_font_size() -> f32 {
    13.0
}

fn default_chat_font_size() -> f32 {
    12.0
}

/// A user-chosen font. `family` is the portable identity (survives moving
/// `config.json` to another machine); `path`/`index` cache where it resolved
/// on *this* machine and are re-resolved from `family` when stale.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Hash, Default)]
pub struct FontChoice {
    pub family: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub index: u32,
    /// Cached bold face for mIRC `\x02` bold in the chat font (`ui_font` has
    /// no bold twin).
    #[serde(default)]
    pub bold_path: Option<String>,
    #[serde(default)]
    pub bold_index: u32,
    /// Settings-picker style toggles, resolved against the family's own
    /// bold/italic faces (`fonts::resolve`), distinct from `bold_path`.
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub italic: bool,
}

/// Follow the OS, pin dark/light, or pin Darcula. `System` never resolves to
/// `Darcula` — the OS only reports light/dark.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    System,
    Dark,
    Light,
    Darcula,
}

impl ThemeMode {
    /// Display order for every theme picker.
    pub const ALL: [Self; 4] = [Self::System, Self::Dark, Self::Light, Self::Darcula];

    pub const fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Dark => "Dark",
            Self::Light => "Light",
            Self::Darcula => "Darcula",
        }
    }
}

/// Dark palette used when the resolved theme is dark. `ThemeMode::Darcula`
/// pins Darcula outright and ignores this.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum DarkTheme {
    Default,
    #[default]
    Darcula,
}

impl DarkTheme {
    pub const ALL: [Self; 2] = [Self::Default, Self::Darcula];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Default => "Default Dark",
            Self::Darcula => "Darcula",
        }
    }
}

/// Brand copper vs. OS accent. `Darcula` ignores this (see `Platform::accent`).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum AccentMode {
    #[default]
    Brand,
    System,
}

impl AccentMode {
    pub const ALL: [Self; 2] = [Self::Brand, Self::System];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Brand => "0xchat copper",
            Self::System => "Match system accent",
        }
    }
}

/// The unit of Settings > Files "Remove packs not seen for".
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum RetentionUnit {
    Hours,
    #[default]
    Days,
}

impl RetentionUnit {
    pub const ALL: [Self; 2] = [Self::Hours, Self::Days];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hours => "hours",
            Self::Days => "days",
        }
    }

    pub const fn secs(self) -> u64 {
        match self {
            Self::Hours => 3600,
            Self::Days => 86_400,
        }
    }
}

/// One-line-per-message ("classic", default) or grouped-by-author with
/// day/unread dividers ("modern").
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum TranscriptDensity {
    Modern,
    #[default]
    Classic,
}

impl TranscriptDensity {
    pub const ALL: [Self; 2] = [Self::Modern, Self::Classic];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Modern => "Modern",
            Self::Classic => "Classic",
        }
    }
}

/// Network rail + scoped channel column ("modern", default), a single
/// mixed sidebar tree ("classic"), or the conversation-focused Studio bar.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum NavStyle {
    #[default]
    Modern,
    Classic,
    Studio,
}

impl NavStyle {
    pub const ALL: [Self; 3] = [Self::Modern, Self::Classic, Self::Studio];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Modern => "Modern",
            Self::Classic => "Classic",
            Self::Studio => "Studio",
        }
    }
}

/// Settings persisted to `config.json`. Field names become the JSON keys.
/// A missing field takes its default rather than failing the whole file.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    /// Global identity, used by servers that don't override it.
    pub nick: String,
    pub username: String,
    pub realname: String,
    pub password: String,
    /// SASL account name; empty means log in as the nick.
    pub account: String,
    /// Whether the user has ever explicitly saved the Identity dialog —
    /// distinct from "nick non-empty" since `default()` seeds `guest`.
    /// Drives the first-run checklist's Identity mark.
    #[serde(default)]
    pub identity_configured: bool,
    pub host: String,
    pub port: String,
    pub tls: bool,
    #[serde(default)]
    pub auto_reconnect: bool,
    /// Superseded by `theme`; kept and mirrored on save for older builds
    /// reading the same file.
    #[serde(default)]
    pub light_theme: bool,
    /// `None` means this config predates the setting; resolved from
    /// `light_theme` by [`Config::theme_mode`].
    #[serde(default)]
    pub theme: Option<ThemeMode>,
    #[serde(default)]
    pub dark_theme: DarkTheme,
    #[serde(default)]
    pub accent_mode: AccentMode,
    /// Show incoming `PING`s (RFC 2812 §3.7.3) in the server view; always
    /// answered with `PONG` regardless.
    #[serde(default)]
    pub show_pings: bool,
    #[serde(default)]
    pub motd_display: MotdDisplay,
    /// Channels joined per server (`host:port`), for rejoin-on-restart.
    /// Written through on every JOIN/PART.
    #[serde(default)]
    pub channels_by_server: HashMap<String, Vec<String>>,
    /// Saved servers; `load` seeds this from the flat fields for configs
    /// written before the server list existed.
    #[serde(default)]
    pub servers: Vec<ServerEntry>,
    /// `None` if never saved — window is centered on launch instead.
    #[serde(default)]
    pub window: Option<WindowState>,
    #[serde(default = "default_true")]
    pub sidebar_open: bool,
    #[serde(default = "default_true")]
    pub show_users: bool,
    /// `None` means follow `dcc::downloads_dir()`.
    #[serde(default)]
    pub download_dir: Option<String>,
    /// Auto-accept every incoming DCC/XDCC offer. Off by default (opt-in) —
    /// an offer is an arbitrary file from a stranger.
    #[serde(default)]
    pub dcc_auto_accept: bool,
    /// Durable record of completed downloads, opt-in like `dcc_auto_accept`.
    #[serde(default)]
    pub track_downloads: bool,
    /// Keep the XDCC Browser's catalogue across launches
    /// (`xdcc-packs.json`), rather than rebuilding it from scratch.
    #[serde(default = "default_true")]
    pub save_xdcc_packs: bool,
    /// Drop XDCC packs not announced again within `xdcc_cleanup_after`
    /// `xdcc_cleanup_unit`s.
    #[serde(default = "default_true")]
    pub xdcc_cleanup: bool,
    #[serde(default = "default_xdcc_cleanup_after")]
    pub xdcc_cleanup_after: u32,
    #[serde(default)]
    pub xdcc_cleanup_unit: RetentionUnit,
    /// The address DCC offers advertise; empty means automatic.
    pub dcc_address: String,
    /// The port or range DCC listeners bind in; empty means any.
    pub dcc_ports: String,
    #[serde(default)]
    pub time_display: TimeDisplay,
    /// Separate from `config.json` so a busy channel doesn't make every
    /// preference save rewrite a large document.
    #[serde(default = "default_true")]
    pub save_channel_history: bool,
    /// Clamped by [`Config::channel_history_limit`].
    #[serde(default = "default_channel_history_lines")]
    pub channel_history_lines: usize,
    /// Skip the startup rejoin dialog and JOIN every channel in
    /// `channels_by_server` straight away.
    #[serde(default = "default_true")]
    pub auto_rejoin: bool,
    /// Servers connected when the app last exited, keyed by `host:port` —
    /// offered via the first-run checklist's "Restore Connections" step.
    #[serde(default)]
    pub last_connected_servers: Vec<String>,
    /// `None` means the per-OS default UI font.
    #[serde(default)]
    pub ui_font: Option<FontChoice>,
    /// Clamped by [`Config::ui_font_size`].
    #[serde(default = "default_ui_font_size")]
    pub ui_font_size: f32,
    /// `None` means the bundled Hack monospace font.
    #[serde(default)]
    pub chat_font: Option<FontChoice>,
    /// Clamped by [`Config::chat_font_size`].
    #[serde(default = "default_chat_font_size")]
    pub chat_font_size: f32,
    #[serde(default)]
    pub transcript_density: TranscriptDensity,
    #[serde(default)]
    pub nav_style: NavStyle,
    /// Set by [`Config::load`] when some or all of the file could not be
    /// read, for the app to show once. Never saved.
    #[serde(skip)]
    pub load_notice: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            nick: "guest".into(),
            username: "guest".into(),
            realname: "Guest User".into(),
            password: String::new(),
            account: String::new(),
            identity_configured: false,
            host: "irc.libera.chat".into(),
            port: "6697".into(),
            tls: true,
            auto_reconnect: false,
            light_theme: false,
            theme: None,
            dark_theme: DarkTheme::default(),
            accent_mode: AccentMode::Brand,
            show_pings: false,
            motd_display: MotdDisplay::Inline,
            channels_by_server: HashMap::new(),
            servers: Vec::new(),
            window: None,
            sidebar_open: true,
            show_users: true,
            download_dir: None,
            dcc_auto_accept: false,
            track_downloads: false,
            save_xdcc_packs: true,
            xdcc_cleanup: true,
            xdcc_cleanup_after: default_xdcc_cleanup_after(),
            xdcc_cleanup_unit: RetentionUnit::Days,
            dcc_address: String::new(),
            dcc_ports: String::new(),
            time_display: TimeDisplay::Seconds,
            save_channel_history: true,
            channel_history_lines: default_channel_history_lines(),
            auto_rejoin: true,
            last_connected_servers: Vec::new(),
            ui_font: None,
            ui_font_size: default_ui_font_size(),
            chat_font: None,
            chat_font_size: default_chat_font_size(),
            transcript_density: TranscriptDensity::Classic,
            nav_style: NavStyle::Modern,
            load_notice: None,
        }
    }
}

impl Config {
    /// Persisted-history cap, bounded by the live transcript cap so a
    /// malformed config can't request unbounded memory/disk work.
    pub fn channel_history_limit(&self) -> usize {
        self.channel_history_lines
            .clamp(1, crate::transcript::MAX_TRANSCRIPT_LINES)
    }

    /// Resolves a pre-`theme` config from `light_theme` (`true` → `Light`,
    /// `false` → `System`).
    pub fn theme_mode(&self) -> ThemeMode {
        self.theme.unwrap_or(if self.light_theme {
            ThemeMode::Light
        } else {
            ThemeMode::System
        })
    }

    pub fn ui_font_size(&self) -> f32 {
        self.ui_font_size.clamp(9.0, 24.0)
    }

    pub fn chat_font_size(&self) -> f32 {
        self.chat_font_size.clamp(9.0, 24.0)
    }

    pub fn path() -> PathBuf {
        crate::paths::in_data_dir("config.json")
    }

    /// A missing file loads [`Default`]. A field this build can't read is
    /// reset on its own and the rest kept, with a copy of the original left
    /// next to it; a file that isn't JSON at all is quarantined and every
    /// setting reset. Either way `load_notice` says so.
    pub fn load() -> Self {
        Self::load_from(Self::path())
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(Self::path())
    }

    fn load_from(path: PathBuf) -> Self {
        let Some(text) = crate::persistence::jsonfile::read_for_load(&path) else {
            return Self::default();
        };
        let mut value = match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(value) => value,
            Err(e) => return Self::reset(&path, &format!("not valid JSON: {e}")),
        };
        let unsealed = open_secrets(&mut value, &key_dir(&path));
        let mut cfg = match Self::deserialize(&value) {
            Ok(cfg) => cfg,
            // valid JSON with a field this build can't read (a variant from
            // a newer build, a wrong type): keep every other field
            Err(e) => match salvage_config(&value) {
                Some((mut cfg, dropped)) => {
                    let backup = crate::persistence::jsonfile::preserve_copy(&path, &e.to_string());
                    cfg.load_notice = Some(partial_reset_notice(&dropped, backup.as_deref()));
                    cfg
                }
                None => return Self::reset(&path, &e.to_string()),
            },
        };
        // legacy config (no `servers` key at all): migrate the flat fields.
        // Not merely an empty list — that's a user who deleted every
        // server, and the flat fields must not bring one back.
        if value.get("servers").is_none() && !cfg.host.trim().is_empty() {
            cfg.servers.push(ServerEntry::from_flat(&cfg));
        }
        if let Err(names) = unsealed {
            let notice = format!(
                "[config] The saved NickServ password for {} could not be decrypted and has to be entered again.",
                names.join(", ")
            );
            cfg.load_notice = Some(match cfg.load_notice.take() {
                Some(earlier) => format!("{earlier} {notice}"),
                None => notice,
            });
        }
        cfg
    }

    /// Nothing in the file was usable: quarantine it rather than silently
    /// clobber it on the next save, and start from defaults.
    fn reset(path: &std::path::Path, why: &str) -> Self {
        let backup = crate::persistence::jsonfile::quarantine_corrupt(path, why);
        let mut notice =
            "[config] config.json could not be read, so all settings were reset.".to_string();
        if let Some(backup) = backup {
            notice.push_str(&format!(" The original is saved at {}.", backup.display()));
        }
        Self {
            load_notice: Some(notice),
            ..Self::default()
        }
    }

    fn save_to(&self, path: PathBuf) -> std::io::Result<()> {
        let mut value = serde_json::to_value(self).map_err(std::io::Error::other)?;
        seal_secrets(&mut value, &key_dir(&path)).map_err(std::io::Error::other)?;
        let json = serde_json::to_string_pretty(&value).map_err(std::io::Error::other)?;
        crate::persistence::jsonfile::write_atomically(&path, json.as_bytes())
    }
}

/// Where the key sealing `path`'s secrets lives: beside it.
fn key_dir(path: &std::path::Path) -> PathBuf {
    path.parent().map(PathBuf::from).unwrap_or_default()
}

/// Replace each server's plain `nickserv_password` with its sealed form, or
/// drop it when empty. Fails rather than fall back to writing it in the
/// clear.
fn seal_secrets(value: &mut serde_json::Value, dir: &std::path::Path) -> Result<(), String> {
    let Some(servers) = value.get_mut("servers").and_then(|v| v.as_array_mut()) else {
        return Ok(());
    };
    for server in servers.iter_mut().filter_map(|s| s.as_object_mut()) {
        let plain = server.remove("nickserv_password");
        if let Some(plain) = plain
            .as_ref()
            .and_then(|p| p.as_str())
            .filter(|p| !p.is_empty())
        {
            let sealed = crate::secrets::seal(dir, plain)
                .map_err(|e| format!("could not encrypt a NickServ password: {e}"))?;
            server.insert(NICKSERV_SEALED_KEY.into(), sealed.into());
        }
    }
    Ok(())
}

/// The reverse of [`seal_secrets`], in place on the raw JSON before it is
/// deserialized. A value that won't open is dropped; the error names the
/// servers that lost theirs.
fn open_secrets(value: &mut serde_json::Value, dir: &std::path::Path) -> Result<(), Vec<String>> {
    let Some(servers) = value.get_mut("servers").and_then(|v| v.as_array_mut()) else {
        return Ok(());
    };
    let mut failed = Vec::new();
    for server in servers.iter_mut().filter_map(|s| s.as_object_mut()) {
        let Some(sealed) = server.remove(NICKSERV_SEALED_KEY) else {
            continue;
        };
        match sealed.as_str().map(|s| crate::secrets::open(dir, s)) {
            Some(Ok(plain)) => {
                server.insert("nickserv_password".into(), plain.into());
            }
            _ => {
                let name = server
                    .get("name")
                    .and_then(|n| n.as_str())
                    .filter(|n| !n.trim().is_empty())
                    .or_else(|| server.get("host").and_then(|h| h.as_str()))
                    .unwrap_or("a server");
                failed.push(format!("\"{name}\""));
            }
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(failed)
    }
}

/// Rebuild a `T` from a JSON object that fails to deserialize as a whole:
/// keep each field that still deserializes together with those kept before
/// it, and leave the rest to `T`'s serde defaults. `None` when `value` isn't
/// an object. Also returns the names of the fields left out.
fn salvage<T: serde::de::DeserializeOwned>(value: &serde_json::Value) -> Option<(T, Vec<String>)> {
    let fields = value.as_object()?;
    let mut kept = serde_json::Value::Object(serde_json::Map::new());
    let mut dropped = Vec::new();
    for (key, field) in fields {
        let map = kept.as_object_mut()?;
        map.insert(key.clone(), field.clone());
        if T::deserialize(&kept).is_err() {
            kept.as_object_mut()?.remove(key);
            dropped.push(key.clone());
        }
    }
    Some((T::deserialize(&kept).ok()?, dropped))
}

/// [`salvage`] for a whole config, one saved server at a time first, so a
/// bad field in one server doesn't cost the whole server list.
fn salvage_config(value: &serde_json::Value) -> Option<(Config, Vec<String>)> {
    let mut value = value.clone();
    let mut dropped = Vec::new();
    if let Some(servers) = value.get_mut("servers").and_then(|v| v.as_array_mut()) {
        let mut repaired = Vec::with_capacity(servers.len());
        for (i, entry) in servers.drain(..).enumerate() {
            if ServerEntry::deserialize(&entry).is_ok() {
                repaired.push(entry);
                continue;
            }
            match salvage::<ServerEntry>(&entry)
                .and_then(|(e, d)| Some((serde_json::to_value(e).ok()?, d)))
            {
                Some((entry, fields)) => {
                    dropped.extend(fields.iter().map(|f| format!("servers[{i}].{f}")));
                    repaired.push(entry);
                }
                None => dropped.push(format!("servers[{i}]")),
            }
        }
        *servers = repaired;
    }
    let (cfg, fields) = salvage::<Config>(&value)?;
    dropped.extend(fields);
    Some((cfg, dropped))
}

/// The one-time line shown after [`salvage_config`] dropped `dropped`.
fn partial_reset_notice(dropped: &[String], backup: Option<&std::path::Path>) -> String {
    let mut notice = format!(
        "[config] Some settings in config.json could not be read and were reset: {}.",
        dropped.join(", ")
    );
    if let Some(backup) = backup {
        notice.push_str(&format!(" The original is saved at {}.", backup.display()));
    }
    notice
}

#[cfg(test)]
mod tests {
    use super::{
        AccentMode, Config, DarkTheme, FontChoice, MotdDisplay, NavStyle, RetentionUnit,
        ServerEntry, ThemeMode, TimeDisplay, TranscriptDensity, WindowState,
    };
    use std::env;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn scratch(tag: &str) -> std::path::PathBuf {
        let mut p = env::temp_dir();
        p.push(format!(
            "0xchat_cfg_{tag}_{}.json",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        p
    }

    #[test]
    fn studio_navigation_style_round_trips() {
        let encoded = serde_json::to_string(&NavStyle::Studio).expect("Studio should serialize");
        assert_eq!(encoded, "\"studio\"");
        assert_eq!(
            serde_json::from_str::<NavStyle>(&encoded).expect("Studio should deserialize"),
            NavStyle::Studio
        );
        assert_eq!(NavStyle::Studio.label(), "Studio");
    }

    #[test]
    fn a_nickserv_password_is_stored_sealed_and_loads_back() {
        let dir = scratch("nickserv_dir");
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let path = dir.join("config.json");
        let cfg = Config {
            servers: vec![
                ServerEntry {
                    name: "Net".into(),
                    host: "irc.example.net".into(),
                    nickserv_password: "hunter2-secret".into(),
                    nickserv_account: "kestrel".into(),
                    ..ServerEntry::default()
                },
                ServerEntry {
                    name: "Other".into(),
                    host: "irc.other.net".into(),
                    ..ServerEntry::default()
                },
            ],
            ..Config::default()
        };
        cfg.save_to(path.clone()).expect("save");

        let text = std::fs::read_to_string(&path).expect("read back");
        assert!(
            !text.contains("hunter2-secret"),
            "plaintext on disk: {text}"
        );
        assert!(!text.contains("\"nickserv_password\""), "{text}");
        let raw: serde_json::Value = serde_json::from_str(&text).expect("json");
        assert!(raw["servers"][0][super::NICKSERV_SEALED_KEY]
            .as_str()
            .is_some_and(|s| s.starts_with("v1.")));
        assert!(raw["servers"][1].get(super::NICKSERV_SEALED_KEY).is_none());

        let loaded = Config::load_from(path.clone());
        assert_eq!(loaded.load_notice, None);
        assert_eq!(loaded.servers[0].nickserv_password, "hunter2-secret");
        assert_eq!(loaded.servers[0].nickserv_account, "kestrel");
        assert_eq!(loaded.servers[1].nickserv_password, "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_nickserv_password_that_wont_decrypt_is_dropped_with_a_notice() {
        let dir = scratch("nickserv_bad");
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let path = dir.join("config.json");
        let cfg = Config {
            servers: vec![ServerEntry {
                name: "Net".into(),
                host: "irc.example.net".into(),
                nickserv_password: "pw".into(),
                ..ServerEntry::default()
            }],
            ..Config::default()
        };
        cfg.save_to(path.clone()).expect("save");
        // the key is lost: a fresh install directory, same config
        let moved = scratch("nickserv_moved");
        std::fs::create_dir_all(&moved).expect("scratch dir");
        let moved_path = moved.join("config.json");
        std::fs::copy(&path, &moved_path).expect("copy");

        let loaded = Config::load_from(moved_path);
        assert_eq!(loaded.servers[0].nickserv_password, "");
        assert_eq!(
            loaded.servers[0].name, "Net",
            "the rest of the server survives"
        );
        let notice = loaded.load_notice.expect("a notice");
        assert!(notice.contains("\"Net\""), "{notice}");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&moved);
    }

    #[test]
    fn saving_leaves_no_temp_file_behind() {
        let path = scratch("no_tmp");
        Config::default().save_to(path.clone()).expect("save");
        let tmp = path.with_extension("json.tmp");
        assert!(path.exists(), "the config itself should exist");
        assert!(!tmp.exists(), "temp file {} should be gone", tmp.display());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    #[cfg(unix)]
    fn saved_config_is_owner_only_readable() {
        use std::os::unix::fs::PermissionsExt;

        let path = scratch("owner_only");
        Config::default().save_to(path.clone()).expect("save");
        let mode = std::fs::metadata(&path)
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(
            mode & 0o777,
            0o600,
            "config.json must be 0600, got {mode:o}"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn overwriting_an_existing_config_keeps_it_parseable() {
        let path = scratch("overwrite");
        let first = Config {
            nick: "alice".into(),
            ..Config::default()
        };
        first.save_to(path.clone()).expect("first save");

        let second = Config {
            nick: "bob".into(),
            ..Config::default()
        };
        second.save_to(path.clone()).expect("second save");

        assert_eq!(Config::load_from(path.clone()).nick, "bob");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn corrupt_config_is_quarantined_not_clobbered() {
        let path = scratch("corrupt");
        std::fs::write(&path, "{\"nick\": \"alice\", \"serve").expect("write partial file");

        let loaded = Config::load_from(path.clone());
        assert_eq!(loaded.nick, Config::default().nick, "should fall back");
        let notice = loaded.load_notice.expect("a reset notice");
        assert!(notice.contains("all settings were reset"), "{notice}");

        assert!(!path.exists(), "corrupt file should have been moved aside");

        let dir = path.parent().expect("temp dir");
        let stem = path
            .file_name()
            .expect("file name")
            .to_string_lossy()
            .to_string();
        let mut found = None;
        for entry in std::fs::read_dir(dir).expect("read temp dir").flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with(&format!("{stem}.corrupt-")) {
                found = Some(entry.path());
                break;
            }
        }
        let backup = found.expect("a .corrupt-<ts> backup should exist");
        assert_eq!(
            std::fs::read_to_string(&backup).expect("read backup"),
            "{\"nick\": \"alice\", \"serve",
            "the original bytes must be preserved verbatim"
        );
        let _ = std::fs::remove_file(&backup);
    }

    #[test]
    fn non_utf8_config_is_quarantined_not_clobbered() {
        let path = scratch("non_utf8");
        std::fs::write(&path, b"{\"realname\": \"J\xfcrgen\"}").expect("write latin-1 file");
        let loaded = Config::load_from(path.clone());
        assert_eq!(loaded.nick, Config::default().nick, "should fall back");
        assert!(!path.exists(), "the file should have been moved aside");
    }

    #[test]
    fn unreadable_config_is_never_overwritten_with_defaults() {
        // A directory where the file should be: exists, but can't be read
        // as text on any platform — like a permission or sharing error.
        let path = scratch("unreadable");
        std::fs::create_dir(&path).expect("create blocking dir");
        let loaded = Config::load_from(path.clone());
        assert_eq!(loaded.nick, Config::default().nick, "should fall back");
        let err = loaded.save_to(path.clone()).expect_err("save must refuse");
        assert!(err.to_string().contains("could not be read"), "{err}");
        assert!(path.is_dir(), "the original must be left alone");
        let _ = std::fs::remove_dir(&path);
    }

    #[test]
    fn save_then_load_round_trips() {
        let mut tmp = env::temp_dir();
        tmp.push(format!(
            "0xchat_config_test_{}.json",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));

        let cfg = Config {
            nick: "alice".into(),
            username: "al".into(),
            realname: "Alice Example".into(),
            password: "s3cret".into(),
            account: String::new(),
            identity_configured: true,
            host: "irc.example.net".into(),
            port: "7000".into(),
            tls: false,
            auto_reconnect: true,
            light_theme: true,
            theme: Some(ThemeMode::Light),
            dark_theme: DarkTheme::Darcula,
            accent_mode: AccentMode::System,
            show_pings: true,
            motd_display: MotdDisplay::Inline,
            channels_by_server: {
                let mut m = std::collections::HashMap::new();
                m.insert(
                    "irc.example.net:7000".into(),
                    vec!["#dev".to_string(), "#rust".to_string()],
                );
                m
            },
            servers: vec![ServerEntry {
                name: "Example Net".into(),
                nick: "alice".into(),
                username: "al".into(),
                realname: "Alice Example".into(),
                password: "s3cret".into(),
                account: String::new(),
                host: "irc.example.net".into(),
                port: "7000".into(),
                tls: false,
                require_valid_cert: true,
                auto_reconnect: true,
                auto_join: "#general, #linux".into(),
                override_identity: true,
                auto_connect: true,
                nickserv_password: String::new(),
                nickserv_account: String::new(),
            }],
            window: Some(WindowState {
                x: 12.0,
                y: 34.0,
                width: 1100.0,
                height: 720.0,
                maximized: false,
                monitor: None,
            }),
            sidebar_open: false,
            show_users: false,
            download_dir: Some("D:\\downloads".into()),
            dcc_auto_accept: true,
            track_downloads: true,
            save_xdcc_packs: false,
            xdcc_cleanup: true,
            xdcc_cleanup_after: 36,
            xdcc_cleanup_unit: RetentionUnit::Hours,
            dcc_address: "203.0.113.7".into(),
            dcc_ports: "5000-5010".into(),
            time_display: TimeDisplay::Seconds,
            save_channel_history: true,
            channel_history_lines: 777,
            auto_rejoin: false,
            last_connected_servers: vec!["irc.example.net:7000".to_string()],
            ui_font: Some(FontChoice {
                family: "Segoe UI".into(),
                path: Some("C:\\Windows\\Fonts\\segoeui.ttf".into()),
                index: 0,
                bold_path: None,
                bold_index: 0,
                bold: false,
                italic: false,
            }),
            ui_font_size: 14.0,
            chat_font: Some(FontChoice {
                family: "Consolas".into(),
                path: Some("C:\\Windows\\Fonts\\consola.ttf".into()),
                index: 0,
                bold_path: Some("C:\\Windows\\Fonts\\consolab.ttf".into()),
                bold_index: 0,
                bold: false,
                italic: false,
            }),
            chat_font_size: 15.0,
            transcript_density: TranscriptDensity::Classic,
            nav_style: NavStyle::Classic,
            load_notice: None,
        };
        cfg.save_to(tmp.clone()).expect("save should succeed");

        let loaded = Config::load_from(tmp.clone());
        assert_eq!(loaded.nick, "alice");
        assert_eq!(loaded.username, "al");
        assert_eq!(loaded.realname, "Alice Example");
        assert_eq!(loaded.password, "s3cret");
        assert!(loaded.identity_configured);
        assert_eq!(loaded.host, "irc.example.net");
        assert_eq!(loaded.port, "7000");
        assert!(!loaded.tls);
        assert!(loaded.auto_reconnect);
        assert!(loaded.light_theme);
        assert_eq!(loaded.theme, Some(ThemeMode::Light));
        assert_eq!(loaded.theme_mode(), ThemeMode::Light);
        assert_eq!(loaded.dark_theme, DarkTheme::Darcula);
        assert_eq!(loaded.accent_mode, AccentMode::System);
        assert!(loaded.show_pings);
        assert_eq!(loaded.motd_display, MotdDisplay::Inline);
        assert_eq!(loaded.time_display, TimeDisplay::Seconds);
        assert_eq!(
            loaded.channels_by_server.get("irc.example.net:7000"),
            Some(&vec!["#dev".to_string(), "#rust".to_string()])
        );
        assert_eq!(loaded.servers.len(), 1);
        assert_eq!(loaded.servers[0].name, "Example Net");
        assert_eq!(loaded.servers[0].nick, "alice");
        assert_eq!(loaded.servers[0].host, "irc.example.net");
        assert_eq!(loaded.servers[0].port, "7000");
        assert!(!loaded.servers[0].tls);
        assert!(loaded.servers[0].auto_reconnect);
        assert_eq!(loaded.servers[0].auto_join, "#general, #linux");
        assert!(loaded.servers[0].override_identity);
        assert!(loaded.servers[0].auto_connect);
        assert_eq!(
            loaded.window,
            Some(WindowState {
                x: 12.0,
                y: 34.0,
                width: 1100.0,
                height: 720.0,
                maximized: false,
                monitor: None,
            })
        );
        assert!(!loaded.sidebar_open);
        assert!(!loaded.show_users);
        assert_eq!(loaded.download_dir, Some("D:\\downloads".to_string()));
        assert!(loaded.dcc_auto_accept);
        assert!(loaded.track_downloads);
        assert!(!loaded.save_xdcc_packs);
        assert!(loaded.xdcc_cleanup);
        assert_eq!(loaded.xdcc_cleanup_after, 36);
        assert_eq!(loaded.xdcc_cleanup_unit, RetentionUnit::Hours);
        assert_eq!(loaded.dcc_address, "203.0.113.7");
        assert_eq!(loaded.dcc_ports, "5000-5010");
        assert!(loaded.save_channel_history);
        assert_eq!(loaded.channel_history_lines, 777);
        assert!(!loaded.auto_rejoin);
        assert_eq!(
            loaded.last_connected_servers,
            vec!["irc.example.net:7000".to_string()]
        );
        assert_eq!(
            loaded.ui_font,
            Some(FontChoice {
                family: "Segoe UI".into(),
                path: Some("C:\\Windows\\Fonts\\segoeui.ttf".into()),
                index: 0,
                bold_path: None,
                bold_index: 0,
                bold: false,
                italic: false,
            })
        );
        assert_eq!(loaded.ui_font_size, 14.0);
        assert_eq!(
            loaded.chat_font,
            Some(FontChoice {
                family: "Consolas".into(),
                path: Some("C:\\Windows\\Fonts\\consola.ttf".into()),
                index: 0,
                bold_path: Some("C:\\Windows\\Fonts\\consolab.ttf".into()),
                bold_index: 0,
                bold: false,
                italic: false,
            })
        );
        assert_eq!(loaded.chat_font_size, 15.0);
        assert_eq!(loaded.transcript_density, TranscriptDensity::Classic);
        assert_eq!(loaded.nav_style, NavStyle::Classic);

        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn legacy_config_without_fonts_defaults_to_system_fonts() {
        let mut tmp = env::temp_dir();
        tmp.push(format!(
            "0xchat_config_test_legacy_fonts_{}.json",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::write(
            &tmp,
            r#"{"nick":"bob","username":"b","realname":"Bob","password":"","host":"","port":"6667","tls":false}"#,
        )
        .expect("write legacy config");

        let loaded = Config::load_from(tmp.clone());
        assert_eq!(loaded.ui_font, None);
        assert_eq!(loaded.ui_font_size(), 13.0);
        assert_eq!(loaded.chat_font, None);
        assert_eq!(loaded.chat_font_size(), 12.0);

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn hand_edited_font_sizes_are_clamped() {
        let cfg = Config {
            ui_font_size: 400.0,
            chat_font_size: 0.1,
            ..Config::default()
        };
        assert_eq!(cfg.ui_font_size(), 24.0);
        assert_eq!(cfg.chat_font_size(), 9.0);
    }

    #[test]
    fn missing_last_connected_servers_defaults_to_empty() {
        let mut tmp = env::temp_dir();
        tmp.push(format!(
            "0xchat_config_test_no_last_connected_{}.json",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::write(
            &tmp,
            r#"{"nick":"bob","username":"b","realname":"Bob","password":"","host":"irc.example.net","port":"6667","tls":false}"#,
        )
        .expect("write should succeed");

        let loaded = Config::load_from(tmp.clone());
        assert!(loaded.last_connected_servers.is_empty());

        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn missing_download_dir_defaults_to_none() {
        let mut tmp = env::temp_dir();
        tmp.push(format!(
            "0xchat_config_test_nodir_{}.json",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::write(
            &tmp,
            r#"{"nick":"bob","username":"b","realname":"Bob","password":"","host":"irc.example.net","port":"6667","tls":false}"#,
        )
        .expect("write should succeed");

        let loaded = Config::load_from(tmp.clone());
        assert_eq!(loaded.download_dir, None);

        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn missing_dcc_auto_accept_defaults_to_false() {
        let mut tmp = env::temp_dir();
        tmp.push(format!(
            "0xchat_config_test_noautoaccept_{}.json",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::write(
            &tmp,
            r#"{"nick":"bob","username":"b","realname":"Bob","password":"","host":"irc.example.net","port":"6667","tls":false}"#,
        )
        .expect("write should succeed");

        let loaded = Config::load_from(tmp.clone());
        assert!(!loaded.dcc_auto_accept);

        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn missing_track_downloads_defaults_to_false() {
        let mut tmp = env::temp_dir();
        tmp.push(format!(
            "0xchat_config_test_notrackdownloads_{}.json",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::write(
            &tmp,
            r#"{"nick":"bob","username":"b","realname":"Bob","password":"","host":"irc.example.net","port":"6667","tls":false}"#,
        )
        .expect("write should succeed");

        let loaded = Config::load_from(tmp.clone());
        assert!(!loaded.track_downloads);

        let _ = std::fs::remove_file(tmp);
    }

    /// A config from before the XDCC catalogue was saved turns saving and
    /// the one-week cleanup on, rather than off.
    #[test]
    fn missing_xdcc_pack_settings_default_to_saving_with_weekly_cleanup() {
        let mut tmp = env::temp_dir();
        tmp.push(format!(
            "0xchat_config_test_noxdccpacks_{}.json",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::write(
            &tmp,
            r#"{"nick":"bob","username":"b","realname":"Bob","password":"","host":"irc.example.net","port":"6667","tls":false}"#,
        )
        .expect("write should succeed");

        let loaded = Config::load_from(tmp.clone());
        assert!(loaded.save_xdcc_packs);
        assert!(loaded.xdcc_cleanup);
        assert_eq!(loaded.xdcc_cleanup_after, 7);
        assert_eq!(loaded.xdcc_cleanup_unit, RetentionUnit::Days);

        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn missing_identity_configured_defaults_to_false() {
        let mut tmp = env::temp_dir();
        tmp.push(format!(
            "0xchat_config_test_noidentflag_{}.json",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::write(
            &tmp,
            r#"{"nick":"bob","username":"b","realname":"Bob","password":"","host":"irc.example.net","port":"6667","tls":false}"#,
        )
        .expect("write should succeed");

        let loaded = Config::load_from(tmp.clone());
        assert!(!loaded.identity_configured);

        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn legacy_server_entries_default_to_override_identity() {
        let mut tmp = env::temp_dir();
        tmp.push(format!(
            "0xchat_config_test_legacy_override_{}.json",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::write(
            &tmp,
            r#"{"nick":"bob","username":"b","realname":"Bob","password":"","host":"irc.old.net","port":"6667","tls":false,"servers":[{"name":"Old Net","nick":"oldnick","username":"b","realname":"Bob","password":"","host":"irc.old.net","port":"6667","tls":false,"auto_reconnect":false}]}"#,
        )
        .unwrap();
        let cfg = Config::load_from(tmp.clone());
        assert_eq!(cfg.servers.len(), 1);
        assert_eq!(cfg.servers[0].nick, "oldnick");
        assert!(cfg.servers[0].override_identity);
        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn new_server_entry_defaults_to_global_identity() {
        assert!(!ServerEntry::default().override_identity);
    }

    #[test]
    fn missing_file_falls_back_to_defaults() {
        let mut tmp = env::temp_dir();
        tmp.push("0xchat_config_test_does_not_exist.json");
        let _ = std::fs::remove_file(&tmp);

        let cfg = Config::load_from(tmp);
        assert_eq!(cfg.nick, "guest");
        assert_eq!(cfg.port, "6697");
        assert!(cfg.tls);
        assert!(!cfg.auto_reconnect);
        assert!(!cfg.light_theme);
        assert!(!cfg.show_pings);
        assert_eq!(cfg.motd_display, MotdDisplay::Inline);
        assert_eq!(cfg.time_display, TimeDisplay::Seconds);
        assert!(cfg.channels_by_server.is_empty());
        assert!(cfg.servers.is_empty());
        assert_eq!(cfg.theme, None);
        assert_eq!(cfg.theme_mode(), ThemeMode::System);
        assert_eq!(cfg.dark_theme, DarkTheme::Darcula);
        assert_eq!(cfg.window, None);
        assert!(cfg.sidebar_open);
        assert!(cfg.show_users);
        assert!(cfg.last_connected_servers.is_empty());
    }

    #[test]
    fn legacy_config_without_window_state_defaults_to_shown_panels() {
        let mut tmp = env::temp_dir();
        tmp.push(format!(
            "0xchat_config_test_legacy_window_{}.json",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::write(
            &tmp,
            r#"{"nick":"bob","username":"b","realname":"Bob","password":"","host":"","port":"6667","tls":false}"#,
        )
        .unwrap();
        let cfg = Config::load_from(tmp.clone());
        assert_eq!(cfg.window, None);
        assert!(cfg.sidebar_open);
        assert!(cfg.show_users);
        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn legacy_light_theme_true_resolves_to_light_mode() {
        let mut tmp = env::temp_dir();
        tmp.push(format!(
            "0xchat_config_test_legacy_theme_light_{}.json",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::write(
            &tmp,
            r#"{"nick":"bob","username":"b","realname":"Bob","password":"","host":"","port":"6667","tls":false,"light_theme":true}"#,
        )
        .unwrap();
        let cfg = Config::load_from(tmp.clone());
        assert_eq!(cfg.theme, None);
        assert_eq!(cfg.theme_mode(), ThemeMode::Light);
        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn legacy_light_theme_false_resolves_to_system_mode() {
        let mut tmp = env::temp_dir();
        tmp.push(format!(
            "0xchat_config_test_legacy_theme_system_{}.json",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::write(
            &tmp,
            r#"{"nick":"bob","username":"b","realname":"Bob","password":"","host":"","port":"6667","tls":false,"light_theme":false}"#,
        )
        .unwrap();
        let cfg = Config::load_from(tmp.clone());
        assert_eq!(cfg.theme, None);
        assert_eq!(cfg.theme_mode(), ThemeMode::System);
        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn explicit_theme_mode_round_trips_and_wins_over_light_theme() {
        let mut tmp = env::temp_dir();
        tmp.push(format!(
            "0xchat_config_test_explicit_theme_{}.json",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        let cfg = Config {
            theme: Some(ThemeMode::Dark),
            // deliberately inconsistent with `theme` — `theme` must win
            light_theme: true,
            ..Config::default()
        };
        cfg.save_to(tmp.clone()).expect("save should succeed");

        let loaded = Config::load_from(tmp.clone());
        assert_eq!(loaded.theme, Some(ThemeMode::Dark));
        assert_eq!(loaded.theme_mode(), ThemeMode::Dark);
        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn darcula_theme_mode_round_trips() {
        let mut tmp = env::temp_dir();
        tmp.push(format!(
            "0xchat_config_test_darcula_{}.json",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        let cfg = Config {
            theme: Some(ThemeMode::Darcula),
            ..Config::default()
        };
        cfg.save_to(tmp.clone()).expect("save should succeed");

        let raw = std::fs::read_to_string(&tmp).unwrap();
        assert!(raw.contains("\"darcula\""), "raw json: {raw}");

        let loaded = Config::load_from(tmp.clone());
        assert_eq!(loaded.theme, Some(ThemeMode::Darcula));
        assert_eq!(loaded.theme_mode(), ThemeMode::Darcula);
        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn legacy_config_without_servers_is_seeded() {
        let mut tmp = env::temp_dir();
        tmp.push(format!(
            "0xchat_config_test_legacy_{}.json",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::write(
            &tmp,
            r#"{"nick":"bob","username":"b","realname":"Bob","password":"","host":"irc.example.net","port":"6667","tls":false,"auto_reconnect":true,"light_theme":false}"#,
        )
        .unwrap();

        let cfg = Config::load_from(tmp.clone());
        assert_eq!(cfg.servers.len(), 1);
        assert_eq!(cfg.servers[0].name, "irc.example.net");
        assert_eq!(cfg.servers[0].nick, "bob");
        assert_eq!(cfg.servers[0].username, "b");
        assert_eq!(cfg.servers[0].host, "irc.example.net");
        assert_eq!(cfg.servers[0].port, "6667");
        assert!(!cfg.servers[0].tls);
        assert!(cfg.servers[0].auto_reconnect);

        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn server_entries_without_auto_join_load_with_default() {
        let mut tmp = env::temp_dir();
        tmp.push(format!(
            "0xchat_config_test_no_auto_join_{}.json",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::write(
            &tmp,
            r#"{"nick":"bob","username":"b","realname":"Bob","password":"","host":"irc.old.net","port":"6667","tls":false,"servers":[{"name":"Old Net","nick":"bob","username":"b","realname":"Bob","password":"","host":"irc.old.net","port":"6667","tls":false,"auto_reconnect":false}]}"#,
        )
        .unwrap();
        let cfg = Config::load_from(tmp.clone());
        assert_eq!(cfg.servers.len(), 1);
        assert_eq!(cfg.servers[0].host, "irc.old.net");
        assert_eq!(cfg.servers[0].auto_join, "");
        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn an_emptied_server_list_stays_empty() {
        let tmp = scratch("emptied_servers");
        std::fs::write(
            &tmp,
            r#"{"nick":"bob","username":"b","realname":"Bob","password":"","host":"irc.example.net","port":"6667","tls":false,"servers":[]}"#,
        )
        .unwrap();
        let cfg = Config::load_from(tmp.clone());
        assert!(cfg.servers.is_empty());
        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn deleting_every_server_survives_a_restart() {
        let tmp = scratch("delete_all_servers");
        let mut cfg = Config::default();
        cfg.servers.push(ServerEntry {
            host: "irc.example.net".into(),
            ..ServerEntry::default()
        });
        cfg.save_to(tmp.clone()).unwrap();
        let mut cfg = Config::load_from(tmp.clone());
        assert_eq!(cfg.servers.len(), 1);
        cfg.servers.clear();
        cfg.save_to(tmp.clone()).unwrap();
        assert!(Config::load_from(tmp.clone()).servers.is_empty());
        let _ = std::fs::remove_file(tmp);
    }

    /// Every `.corrupt-<ts>` sibling of `path`, removed as they're found.
    fn take_backups(path: &std::path::Path) -> Vec<String> {
        let stem = path.file_name().unwrap().to_string_lossy().to_string();
        let mut found = Vec::new();
        for entry in std::fs::read_dir(path.parent().unwrap()).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with(&format!("{stem}.corrupt-")) {
                found.push(std::fs::read_to_string(entry.path()).unwrap());
                let _ = std::fs::remove_file(entry.path());
            }
        }
        found
    }

    #[test]
    fn an_unknown_enum_variant_resets_only_that_setting() {
        let path = scratch("unknown_variant");
        let text =
            r#"{"nick":"alice","nav_style":"from-the-future","show_pings":true,"servers":[]}"#;
        std::fs::write(&path, text).unwrap();

        let cfg = Config::load_from(path.clone());
        assert_eq!(cfg.nick, "alice");
        assert!(cfg.show_pings);
        assert_eq!(cfg.nav_style, NavStyle::Modern);
        let notice = cfg.load_notice.expect("a notice");
        assert!(notice.contains("nav_style"), "{notice}");
        assert!(notice.contains(".corrupt-"), "{notice}");

        // the original stays in place (the next save replaces it) and a
        // verbatim copy is kept
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert_eq!(take_backups(&path), vec![text.to_string()]);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_bad_server_field_keeps_the_rest_of_the_server_list() {
        let path = scratch("bad_server_field");
        std::fs::write(
            &path,
            r#"{"servers":[{"name":"A","host":"a.example","port":6667},{"name":"B","host":"b.example","port":"7000"}]}"#,
        )
        .unwrap();

        let cfg = Config::load_from(path.clone());
        assert_eq!(cfg.servers.len(), 2);
        assert_eq!(cfg.servers[0].host, "a.example");
        assert_eq!(cfg.servers[0].port, ServerEntry::default().port);
        assert_eq!(cfg.servers[1].port, "7000");
        let notice = cfg.load_notice.expect("a notice");
        assert!(notice.contains("servers[0].port"), "{notice}");
        take_backups(&path);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn missing_fields_take_their_defaults_without_a_notice() {
        let path = scratch("missing_fields");
        std::fs::write(
            &path,
            r#"{"nick":"alice","servers":[{"host":"a.example"}]}"#,
        )
        .unwrap();
        let cfg = Config::load_from(path.clone());
        assert_eq!(cfg.nick, "alice");
        assert_eq!(cfg.username, Config::default().username);
        assert_eq!(cfg.servers[0].host, "a.example");
        // a legacy entry keeps its own identity, as before
        assert!(cfg.servers[0].override_identity);
        assert!(cfg.load_notice.is_none());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn new_servers_require_a_valid_certificate_but_saved_ones_keep_the_fallback() {
        assert!(ServerEntry::default().require_valid_cert);
        let saved: ServerEntry =
            serde_json::from_str(r#"{"name":"Old","host":"irc.old.net","port":"6697","tls":true}"#)
                .unwrap();
        assert!(!saved.require_valid_cert);
    }
}
