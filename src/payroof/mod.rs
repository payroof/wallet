//! The Payroof server integration (feature `payroof`): the origin-pinned API client,
//! device pairing links, the recovery key and the Stor store set-up. Everything else in
//! the crate works without it.
pub mod api;
pub mod holdings;
pub mod pairing;
pub(crate) mod proof;
pub mod recovery;
pub mod stor;
