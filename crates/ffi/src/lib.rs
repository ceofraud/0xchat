//! C ABI over the 0xchat engine for the native Swift frontend.
//!
//! The engine ([`oxchat_core::app::IrcApp`]) is a UI-agnostic state
//! machine; this crate owns one of them behind an opaque [`Engine`] handle
//! and exposes exactly four entry points, so the Swift side never needs to
//! know a Rust type:
//!
//! - [`oxc_new`] / [`oxc_free`] — create and tear down an engine.
//! - [`oxc_call`] — one JSON-in/JSON-out RPC: `method` names an operation,
//!   `args` is a JSON object, and the reply is a JSON value.
//! - [`oxc_string_free`] — release a string this crate returned.
//!
//! The Swift app calls `tick` whenever the engine's waker fires (and on a
//! timer) and renders the returned snapshot; every other method is a user
//! action or a request for heavy data (transcript rows, member lists, the
//! channel list, the XDCC table) that the snapshot only carries a revision
//! number for.

mod calls;
mod json;
mod snapshot;

use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, c_void, CStr, CString};

use oxchat_core::app::IrcApp;
use oxchat_core::ids::SessionId;
use oxchat_core::model::Tab;
use oxchat_core::transcript::rows::RowModel;
use oxchat_core::wake::Waker;

/// Everything the C ABI keeps alive between calls.
pub struct Engine {
    pub(crate) app: IrcApp,
    /// What the OS currently reports; resolves `ThemeMode::System`.
    pub(crate) system_dark: bool,
    /// Event runs the user expanded, per tab, by absolute message index.
    pub(crate) expanded: HashMap<Tab, HashSet<u64>>,
    /// The grouped-row model per tab, kept so an appended message only
    /// extends it instead of rebuilding the whole scrollback.
    pub(crate) rows: HashMap<Tab, RowModel>,
    /// When each unverified-TLS connection's toast first showed.
    pub(crate) tls_toasts: HashMap<SessionId, std::time::Instant>,
    /// The last tick's hints, folded into the next snapshot.
    pub(crate) attention: bool,
    pub(crate) repaint_after_ms: Option<u64>,
    /// Closed by `shutdown`; later calls become no-ops.
    pub(crate) down: bool,
}

struct SendPtr(*mut c_void);
// SAFETY: the pointer is an opaque token the Swift side handed us and only
// ever passes straight back to its own callback.
unsafe impl Send for SendPtr {}
unsafe impl Sync for SendPtr {}

/// Create an engine. `wake` is called from background threads whenever the
/// engine has something new to drain; it must be cheap and thread-safe.
///
/// # Safety
/// `wake`, when non-null, must stay callable from any thread for the
/// engine's lifetime, with `ctx` as its argument.
#[no_mangle]
pub unsafe extern "C" fn oxc_new(
    wake: Option<extern "C" fn(*mut c_void)>,
    ctx: *mut c_void,
) -> *mut Engine {
    let ctx = SendPtr(ctx);
    let waker = match wake {
        Some(f) => Waker::new(move || {
            let c = &ctx;
            f(c.0)
        }),
        None => Waker::noop(),
    };
    let app = IrcApp::new(waker);
    Box::into_raw(Box::new(Engine {
        app,
        system_dark: true,
        expanded: HashMap::new(),
        rows: HashMap::new(),
        tls_toasts: HashMap::new(),
        attention: false,
        repaint_after_ms: None,
        down: false,
    }))
}

/// Destroy an engine made by [`oxc_new`]. Flushes nothing — call the
/// `shutdown` method first for a clean exit.
///
/// # Safety
/// `engine` must come from [`oxc_new`] and not be used afterwards.
#[no_mangle]
pub unsafe extern "C" fn oxc_free(engine: *mut Engine) {
    if !engine.is_null() {
        drop(Box::from_raw(engine));
    }
}

/// Run one RPC. Returns a heap string the caller releases with
/// [`oxc_string_free`]; never null.
///
/// # Safety
/// `engine` must be live; `method` and `args` must be NUL-terminated UTF-8
/// or null (a null `args` means "no arguments").
#[no_mangle]
pub unsafe extern "C" fn oxc_call(
    engine: *mut Engine,
    method: *const c_char,
    args: *const c_char,
) -> *mut c_char {
    let reply = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Some(engine) = engine.as_mut() else {
            return r#"{"error":"no engine"}"#.to_string();
        };
        if method.is_null() {
            return r#"{"error":"no method"}"#.to_string();
        }
        let method = CStr::from_ptr(method).to_string_lossy().into_owned();
        let args = if args.is_null() {
            serde_json::Value::Null
        } else {
            let text = CStr::from_ptr(args).to_string_lossy();
            serde_json::from_str(&text).unwrap_or(serde_json::Value::Null)
        };
        calls::dispatch(engine, &method, &args).to_string()
    }))
    .unwrap_or_else(|_| r#"{"error":"panic"}"#.to_string());
    CString::new(reply)
        .unwrap_or_else(|_| CString::new("null").unwrap())
        .into_raw()
}

/// Release a string returned by [`oxc_call`].
///
/// # Safety
/// `s` must come from [`oxc_call`] and not be used afterwards.
#[no_mangle]
pub unsafe extern "C" fn oxc_string_free(s: *mut c_char) {
    if !s.is_null() {
        drop(CString::from_raw(s));
    }
}
