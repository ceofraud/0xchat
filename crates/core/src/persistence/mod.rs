//! Saving the app's state to disk. [`jsonfile`] holds the crash-safe file
//! primitives every store (settings, channel history, download history, the
//! XDCC catalogue) writes through; [`writer`] is the background thread that
//! serializes and fsyncs their snapshots off the caller; [`schedule`]
//! decides when `IrcApp` takes one.

pub(crate) mod jsonfile;
mod schedule;
mod writer;

pub(crate) use schedule::Persistence;
pub(crate) use writer::{Completion, Kind, Writer, KINDS};
