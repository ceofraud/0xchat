//! Stable, monotonic identity for sessions, channels, DMs and DCC chats.
//!
//! These used to be addressed by `Vec` position, which meant every removal
//! needed a hand-written fixup shifting later indices down — one of which
//! (`DccChat`/`DccTransfer`/`DccOffer`'s `si`) was never actually written,
//! so closing an earlier network could silently misfile a later network's
//! DCC chat under the wrong session. An id, once allocated, never changes
//! and is never reused, so a `Tab` either still resolves or it doesn't —
//! never silently to the *wrong* thing.
//!
//! Distinct newtypes rather than a bare `u64` so the compiler rejects a
//! `ChannelId` where a `SessionId` belongs. None of these are persisted —
//! allocated fresh every launch; durable state keys on names instead.

macro_rules! stable_id {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(u64);

        impl $name {
            pub const fn new(raw: u64) -> Self {
                Self(raw)
            }

            pub const fn get(self) -> u64 {
                self.0
            }
        }
    };
}

stable_id!(
    SessionId,
    "Identifies one `ServerSession` for its lifetime."
);
stable_id!(
    ChannelId,
    "Identifies one joined `Channel` within its session for its lifetime."
);
stable_id!(
    DmId,
    "Identifies one open `DmChannel` within its session for its lifetime."
);
stable_id!(DccChatId, "Identifies one `DccChat` for its lifetime.");
stable_id!(
    DccTransferId,
    "Identifies one `DccTransfer` for its lifetime."
);
stable_id!(
    DccOfferId,
    "Identifies one pending `DccOffer` for its lifetime, so accepting or \
     declining by id can't land on a different offer that shifted into \
     the same `Vec` position."
);

/// A monotonic counter that hands out ids of one kind, never reusing one.
#[derive(Debug, Clone, Copy, Default)]
pub struct IdGen<T> {
    next: u64,
    _marker: std::marker::PhantomData<fn() -> T>,
}

impl<T> IdGen<T> {
    pub const fn new() -> Self {
        Self {
            next: 0,
            _marker: std::marker::PhantomData,
        }
    }
}

/// Implemented by each newtype above so `IdGen::alloc` can construct one.
pub trait StableId {
    fn from_raw(raw: u64) -> Self;
}

macro_rules! impl_stable_id {
    ($name:ident) => {
        impl StableId for $name {
            fn from_raw(raw: u64) -> Self {
                Self::new(raw)
            }
        }
    };
}

impl_stable_id!(SessionId);
impl_stable_id!(ChannelId);
impl_stable_id!(DmId);
impl_stable_id!(DccChatId);
impl_stable_id!(DccTransferId);
impl_stable_id!(DccOfferId);

impl<T: StableId> IdGen<T> {
    pub fn alloc(&mut self) -> T {
        let id = T::from_raw(self.next);
        self.next += 1;
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alloc_never_repeats() {
        let mut gen: IdGen<SessionId> = IdGen::new();
        let a = gen.alloc();
        let b = gen.alloc();
        assert_ne!(a, b);
        assert_eq!(a.get(), 0);
        assert_eq!(b.get(), 1);
    }

    #[test]
    fn different_id_types_are_not_interchangeable() {
        // compile-time property; this just exercises both types side by side
        let s = SessionId::new(3);
        let c = ChannelId::new(3);
        assert_eq!(s.get(), c.get());
    }
}
