//! What the engine knows about each source it has read, and the user's decisions on them.
use super::plan::Skip;
use crate::screening::{Level, Verdict};
use num_bigint::BigUint;
use std::collections::BTreeMap;

/// One address holding the asset, verified on the chain.
#[derive(Clone, Debug)]
pub struct Found {
    /// Derivation path, needed to sign.
    pub path: String,
    /// Lowercase `0x` address.
    pub address: String,
    /// Whether it is one of the account's own addresses (not a payment address).
    pub own: bool,
    /// Balance of the network's coin, which pays for the address's own transfers.
    pub native: BigUint,
    /// Balance of the asset being sent.
    pub balance: BigUint,
    /// What screening found.
    pub verdict: Verdict,
    /// The amount all of whose payers are known (see [`Found::payer_checked`]).
    pub paid: Option<BigUint>,
    /// Gas limit of its transfer to the current recipient, once the chain simulated it.
    /// `None` while not simulated or when the simulation failed.
    pub gas: Option<u32>,
}

impl Found {
    /// Whether its coin may pay gas for other addresses.
    pub fn may_pay(&self) -> bool {
        self.own || self.verdict.level == Level::Clean
    }

    /// Whether the payers of the whole balance are known. `None` for the account's own
    /// addresses, which are not paid by customers.
    pub fn payer_checked(&self) -> Option<bool> {
        (!self.own).then(|| self.paid.as_ref().is_some_and(|paid| *paid >= self.balance))
    }
}

/// The user's decisions by derivation path: included despite the risk, or excluded.
#[derive(Clone, Debug, Default)]
pub struct Choices(BTreeMap<String, bool>);

impl Choices {
    /// Includes (`Some(true)`), excludes (`Some(false)`) or returns to what screening
    /// decided (`None`).
    pub fn set(&mut self, path: &str, included: Option<bool>) {
        match included {
            Some(included) => {
                self.0.insert(path.to_string(), included);
            }
            None => {
                self.0.remove(path);
            }
        }
    }

    /// The user's decision on the address, if any.
    pub fn decision(&self, path: &str) -> Option<bool> {
        self.0.get(path).copied()
    }

    /// Whether `found` may be a source, or why not.
    pub fn check(&self, found: &Found) -> Result<(), Skip> {
        match self.decision(&found.path) {
            Some(false) => Err(Skip::Excluded),
            Some(true) if found.verdict.overridable => Ok(()),
            None if found.verdict.level == Level::Clean => Ok(()),
            Some(true) | None => Err(Skip::Risk),
        }
    }
}
