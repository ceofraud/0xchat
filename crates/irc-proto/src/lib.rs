//! IRC protocol/text only, no `std::net`/`std::fs`/wall-clock — pure
//! functions and data types, linkable into any host.

pub mod casemap;
pub mod color;
pub mod command;
pub mod ctcp;
pub mod message;
pub mod mirc;
pub mod modes;
pub mod numerics;
pub mod palette;
pub mod tags;

pub use message::IrcMessage;
pub use tags::Tags;
