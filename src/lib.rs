//! # wallet
//!
//! A self-custody EVM wallet core. It is the engine of the Payroof Wallet apps and is
//! usable on its own: nothing here needs a Payroof server.
//!
//! | Area | Modules |
//! | --- | --- |
//! | Keys and storage | [`mnemonic`], [`derivation`], [`xpub`], [`vault`], [`secret`], [`state`] |
//! | Chain access (your own RPC node) | [`rpc`], [`balance`], [`networks`], [`providers`], [`http`] |
//! | Payment data of Payroof projects | [`payments`], [`create2`] |
//! | Signing and sending | [`spending`], [`defaults`], [`send`] |
//! | Payer and address screening | [`screening`] |
//! | History, prices, amounts | [`history`], [`price`], [`amount`] |
//!
//! Features:
//!
//! * `payroof`: the Payroof server integration ([`payroof`]): API client, pairing links,
//!   recovery key and Stor. Off by default.
//! * `ffi`: the `UniFFI` surface the Apple apps link (implies `payroof`). Off by default.
//! * `local-development`: plain-HTTP local stack, for development builds of the apps.
//!
//! All network functions are `async` and need a Tokio runtime (reqwest requires one).
//! Secrets are held in `zeroize`-on-drop containers. Every server, RPC node included, is
//! treated as untrusted: answers are size-capped and parsed strictly, and the chain
//! identity is checked before anything is read or signed.
//!
//! See `examples/standalone.rs` for a complete run without any server.

pub(crate) mod abi;
pub mod amount;
pub mod assets;
pub mod balance;
pub(crate) mod capability;
pub mod create2;
pub(crate) mod data_fee;
pub mod defaults;
pub mod derivation;
pub(crate) mod eip712;
#[cfg(feature = "ffi")]
pub mod ffi;
pub mod history;
pub mod http;
pub mod ids;
pub(crate) mod indexer;
pub mod mnemonic;
pub mod networks;
pub mod payments;
#[cfg(feature = "payroof")]
pub mod payroof;
pub mod price;
pub mod projects;
pub mod providers;
pub mod rpc;
pub mod screening;
pub mod secret;
pub mod send;
pub mod spending;
pub mod state;
#[cfg(test)]
pub(crate) mod test_support;
pub mod vault;
pub mod xpub;

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();

/// A single-threaded runtime for one blocking call from the host app. Each FFI call
/// runs its network work to completion on the calling (worker) thread.
#[cfg(any(feature = "ffi", test))]
pub(crate) fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}
