//! 0xchat — a minimal RFC 2812 Internet Relay Chat client with a GUI.

/// The app's version, sourced at compile time from the workspace's
/// version.json (see build.rs) rather than a hand-kept duplicate of the
/// number.
pub const VERSION: &str = env!("OXCHAT_VERSION");

/// The short id of the git commit this binary was built from (see
/// build.rs), or "unknown" when it was built outside a git checkout.
pub const BUILD: &str = env!("OXCHAT_BUILD");

pub mod app;
pub mod channel_history;
pub mod config;
pub mod conn;
#[cfg(feature = "dcc")]
pub mod dcc;
#[cfg(not(feature = "dcc"))]
#[path = "dcc/stub.rs"]
pub mod dcc;
pub mod download_history;
pub mod format;
pub mod ids;
pub(crate) mod linebuf;
pub mod members;
pub mod model;
pub mod paths;
mod persistence;
pub mod quick_connect;
pub mod secrets;
pub mod session;
#[cfg(test)]
pub mod test_tls;
pub mod transcript;
pub mod wake;
pub mod xdcc;
