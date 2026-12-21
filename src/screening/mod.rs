//! Payer and address screening with no external service.
//!
//! Every check is a question put to the user's own RPC node, plus a local list the user
//! edits. **There is no complete public blacklist.** What is covered:
//!
//! | Check | Covers | Does not cover |
//! | --- | --- | --- |
//! | Issuer blacklist (`isBlackListed` / `isBlacklisted` of a stablecoin) | Addresses the issuer froze, on that chain | Other chains, other tokens, addresses not yet frozen |
//! | Sanctions oracle (Chainalysis, where deployed) | OFAC-listed addresses the oracle knows | Non-sanctioned illicit funds, chains without the oracle |
//! | Local deny / allow list | Whatever you put in it | Anything you did not |
//!
//! The result for each source is a [`Level`] (clean, flagged, blocked) with the
//! [`Reason`]s behind it. A check that could not run (no contract on the chain, a
//! reverting call) is reported as an informational reason, never silently as clean.
//! Which contracts are asked is data: `assets/screening.json`, or a [`Config`] you build.
//!
//! The address being collected from is checked too: a token issuer may have frozen it, and
//! frozen funds cannot be swept ([`Code::ReceiverFrozen`], never overridable).

mod check;
mod list;

pub use check::{Screener, Subject};
pub use list::{AddressList, Edit as ListEdit, ImportReport, ListEntry, ListKind};

use crate::ids::{AssetId, ChainId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const SOURCE: &str = include_str!("../../assets/screening.json");

/// How risky a source is. Ordered: the worst reason wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// Nothing found.
    Clean,
    /// Worth a look; held back from sends by default.
    Flagged,
    /// A hard hit; held back from sends by default.
    Blocked,
}

/// What a reason is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    /// The sanctions oracle lists the address.
    Sanctioned,
    /// The issuer of the collected token froze the address.
    IssuerBlacklisted,
    /// An issuer of a different configured token froze the address.
    OtherIssuerBlacklisted,
    /// The address holding the funds is frozen for this token: the transfer would revert.
    ReceiverFrozen,
    /// The address is on the local deny list.
    LocalDeny,
    /// The address is on the local allow list.
    LocalAllow,
    /// A check could not run on this chain.
    Unchecked,
    /// No payer is known for this address, so only the address itself was screened.
    PayerUnknown,
}

/// One finding about one address.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reason {
    /// What was found.
    pub code: Code,
    /// The severity of this finding alone.
    pub level: Level,
    /// The address the finding is about (the payer or the address holding the funds).
    pub address: String,
    /// The check or list that said so, for display.
    pub source: String,
}

/// The screening result of one source: the worst level and everything behind it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verdict {
    /// The worst level among the reasons.
    pub level: Level,
    /// Every finding, informational ones included.
    pub reasons: Vec<Reason>,
    /// Whether the user may include this source anyway. False when the funds cannot move.
    pub overridable: bool,
}

impl Verdict {
    /// A clean verdict with no findings.
    pub fn clean() -> Self {
        Self::from_reasons(Vec::new())
    }

    /// The verdict for a set of reasons.
    pub fn from_reasons(reasons: Vec<Reason>) -> Self {
        Self {
            level: reasons
                .iter()
                .map(|r| r.level)
                .max()
                .unwrap_or(Level::Clean),
            overridable: !reasons.iter().any(|r| r.code == Code::ReceiverFrozen),
            reasons,
        }
    }
}

/// A contract answering "is this address listed?" for one address argument.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Oracle {
    /// The contract, lowercase `0x` address.
    pub contract: String,
    /// Shown to the user.
    pub label: String,
}

/// An issuer's blacklist function on its token contract.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Issuer {
    /// The token, as an asset ID; its contract is asked.
    pub asset: String,
    /// Shown to the user.
    pub label: String,
    /// Canonical signature taking one address and returning a bool, such as
    /// `isBlacklisted(address)`.
    pub function: String,
}

/// The checks of one chain.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChainChecks {
    /// The sanctions oracle, where one is deployed.
    #[serde(default)]
    pub sanctions_oracle: Option<Oracle>,
    /// The issuers' blacklists.
    #[serde(default)]
    pub issuers: Vec<Issuer>,
}

/// Which contracts to ask, per chain.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    note: String,
    chains: BTreeMap<String, ChainChecks>,
}

impl Config {
    /// The checks shipped in `assets/screening.json`.
    pub fn embedded() -> anyhow::Result<Self> {
        Self::from_json(SOURCE)
    }

    /// Parses and validates a configuration: every key is a chain, every issuer asset is a
    /// token of that chain, every function takes one address.
    pub fn from_json(text: &str) -> anyhow::Result<Self> {
        let config: Self = serde_json::from_str(text)?;
        for (chain, checks) in &config.chains {
            let chain: ChainId = chain.parse()?;
            if let Some(oracle) = &checks.sanctions_oracle {
                crate::assets::address(&oracle.contract)?;
            }
            for issuer in &checks.issuers {
                let asset: AssetId = issuer.asset.parse()?;
                anyhow::ensure!(
                    asset.chain == chain && asset.contract().is_some(),
                    "issuer asset is not a token of its chain"
                );
                check::function_selector(&issuer.function)?;
            }
        }
        Ok(config)
    }

    /// The checks of `chain`, empty when none are configured.
    pub fn chain(&self, chain: ChainId) -> ChainChecks {
        self.chains
            .get(&chain.to_string())
            .cloned()
            .unwrap_or_default()
    }

    /// A human-readable description of the shipped coverage, for the settings screen.
    pub fn note(&self) -> &str {
        &self.note
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_configuration_is_valid() {
        let config = Config::embedded().unwrap();
        let ethereum = config.chain("eip155:1".parse().unwrap());
        assert!(ethereum.sanctions_oracle.is_some());
        assert_eq!(ethereum.issuers.len(), 2);
        assert!(
            config
                .chain("eip155:999999".parse().unwrap())
                .issuers
                .is_empty()
        );
    }

    #[test]
    fn a_bad_configuration_is_refused() {
        for bad in [
            r#"{"chains":{"eip155:1":{"issuers":[{"asset":"eip155:1/slip44:60","label":"x","function":"isBlacklisted(address)"}]}}}"#,
            r#"{"chains":{"eip155:1":{"issuers":[{"asset":"eip155:10/erc20:0x00000000000000000000000000000000000000c3","label":"x","function":"isBlacklisted(address)"}]}}}"#,
            r#"{"chains":{"eip155:1":{"issuers":[{"asset":"eip155:1/erc20:0x00000000000000000000000000000000000000c3","label":"x","function":"isBlacklisted(address,uint256)"}]}}}"#,
            r#"{"chains":{"eip155:1":{"sanctions_oracle":{"contract":"0x12","label":"x"}}}}"#,
            r#"{"chains":{"nope":{}}}"#,
        ] {
            assert!(Config::from_json(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_worst_reason_decides() {
        let reason = |code, level| Reason {
            code,
            level,
            address: "0x0".into(),
            source: "t".into(),
        };
        assert_eq!(Verdict::clean().level, Level::Clean);
        let v = Verdict::from_reasons(vec![
            reason(Code::Unchecked, Level::Clean),
            reason(Code::OtherIssuerBlacklisted, Level::Flagged),
        ]);
        assert_eq!(v.level, Level::Flagged);
        assert!(v.overridable);
        let v = Verdict::from_reasons(vec![reason(Code::ReceiverFrozen, Level::Blocked)]);
        assert!(!v.overridable);
    }
}
