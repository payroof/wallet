//! Sending: one engine for every send.
//!
//! The user picks an asset, an amount (or everything) and a recipient. The engine plans
//! the payment from everything the account holds: its own addresses and the payment
//! addresses its project handed out, however many there are.
//!
//! ```text
//!   Feed ──pages──▶ gather ──▶ Found (bounded) ──▶ plan::build ──▶ Plan ──▶ Run
//!   (index or      balances     screening,         sources, gas     steps    sign, send,
//!    derived        read on      dust, gas          payers,          to       follow, journal
//!    range)         chain        estimates          top-ups          review   and resume
//! ```
//!
//! * [`source`]: where candidate payment addresses come from, in bounded pages. A feed may
//!   hint at balances; every balance is read from the chain again before it is planned.
//! * [`plan`]: pure decisions. Which sources fund the amount (largest balances first, as
//!   few as possible), who pays the gas of the ones that hold none, what is not worth
//!   moving, and the steps with the order they must run in.
//! * [`view`]: filtered pages of the sources, for a host to draw.
//! * [`run`]: signs and broadcasts the steps in bounded rounds, simulating each against
//!   the chain before it is signed. The state is journaled before anything is broadcast,
//!   so an interrupted run resumes without sending anything twice.
//! * [`Engine`]: the session that ties these together.
//!
//! Sources that [`crate::screening`] flags or blocks are held back by default; the user
//! may include any of them (except frozen ones) or exclude any other.

mod engine;
pub mod found;
pub mod plan;
pub mod run;
pub mod settings;
pub mod source;
#[cfg(test)]
pub(crate) mod testing;
pub mod view;

pub use engine::{Engine, Open, Planned, Request, StepEdit};
pub use settings::{Edit, Settings};

/// Serde for amounts that are exact decimal strings in JSON and `BigUint` in Rust.
pub(crate) mod dec {
    use num_bigint::BigUint;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &BigUint, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(value)
    }

    /// The same for an amount that may be missing.
    pub mod optional {
        use super::BigUint;
        use serde::Serializer;

        #[allow(clippy::ref_option, reason = "the signature serde calls")]
        pub fn serialize<S: Serializer>(
            value: &Option<BigUint>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            match value {
                Some(value) => serializer.collect_str(value),
                None => serializer.serialize_none(),
            }
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<BigUint, D::Error> {
        let text = String::deserialize(deserializer)?;
        crate::assets::atomic(&text).map_err(serde::de::Error::custom)
    }
}
