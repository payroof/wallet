//! The user's send settings: the limits that keep a send cheap and safe. Every default is
//! safe and every setting sits under "Advanced". The host stores the JSON this module
//! reads and writes and never interprets it.
use crate::assets::atomic;
use crate::ids::{AssetId, ChainId};
use num_bigint::BigUint;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Most gas payers the user may name, over all networks and accounts.
const MAX_PAYERS: usize = 200;

/// Send settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    /// Per-asset least balance worth moving, asset ID to atomic units.
    pub min_amounts: BTreeMap<String, String>,
    /// Stop reading payment addresses (without an index) after this many empty ones in a row.
    pub gap_limit: u32,
    /// Addresses read per round trip.
    pub scan_batch: u32,
    /// The most payment addresses one plan draws on; send again for the rest.
    pub max_sources: u32,
    /// Transactions signed and sent per round.
    pub run_batch: u32,
    /// A source is left out when moving it would cost more than this percentage of what it holds.
    pub max_fee_percent: u8,
    /// Refuse to plan while the fee cap per gas is above this (wei).
    pub max_fee_per_gas: Option<String>,
    /// The plan's total worst-case fee budget (wei).
    pub max_total_fee: Option<String>,
    /// Pay the gas of addresses that hold none, from a gas payer.
    pub gas_help: bool,
    /// The addresses that may pay gas for others, in order of preference. For a network and
    /// an account without any, the planner chooses.
    pub gas_payers: Vec<GasPayer>,
}

/// An address the user chose to pay gas on one network: coin on one network pays for nothing
/// on another.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GasPayer {
    /// The network's ID.
    pub chain: String,
    /// The address's derivation path.
    pub path: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            min_amounts: BTreeMap::new(),
            gap_limit: 500,
            scan_batch: 50,
            max_sources: 200,
            run_batch: 25,
            max_fee_percent: 25,
            max_fee_per_gas: None,
            max_total_fee: None,
            gas_help: true,
            gas_payers: Vec::new(),
        }
    }
}

/// What the derivation paths of an account begin with.
fn account(slot: u32) -> String {
    format!("m/44'/60'/{slot}'/")
}

/// An optional decimal wei amount.
fn parse_wei(value: Option<&str>) -> anyhow::Result<Option<BigUint>> {
    value.map(atomic).transpose()
}

/// One edit of the settings, as a host sends it.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Edit {
    /// Sets the least balance worth moving of one asset, or clears it.
    SetMinimum {
        /// The asset ID.
        asset: String,
        /// Atomic units, or none for no minimum.
        amount: Option<String>,
    },
    /// Changes the limits; fields left out keep their value.
    Limits {
        /// See [`Settings::gap_limit`].
        gap_limit: Option<u32>,
        /// See [`Settings::scan_batch`].
        scan_batch: Option<u32>,
        /// See [`Settings::max_sources`].
        max_sources: Option<u32>,
        /// See [`Settings::run_batch`].
        run_batch: Option<u32>,
        /// See [`Settings::max_fee_percent`].
        max_fee_percent: Option<u8>,
    },
    /// Sets the fee limits (wei), or clears them.
    FeeLimits {
        /// See [`Settings::max_fee_per_gas`].
        max_fee_per_gas: Option<String>,
        /// See [`Settings::max_total_fee`].
        max_total_fee: Option<String>,
    },
    /// Returns every setting to its default.
    Reset,
    /// Turns paying the gas of addresses that hold none on or off.
    SetGasHelp {
        /// Whether to pay it.
        enabled: bool,
    },
    /// Names the addresses of one account that may pay gas on one network, in order of
    /// preference. The choices for other networks and accounts stay.
    SetGasPayers {
        /// The network's ID.
        chain: String,
        /// The account.
        slot: u32,
        /// Derivation paths. Empty lets the planner choose.
        paths: Vec<String>,
    },
}

impl Settings {
    /// Applies an edit. The settings are unchanged when the result would be invalid.
    pub fn edit(&mut self, edit: Edit) -> anyhow::Result<()> {
        let mut next = self.clone();
        match edit {
            Edit::SetMinimum { asset, amount } => match amount {
                Some(amount) => {
                    next.min_amounts.insert(asset, amount);
                }
                None => {
                    next.min_amounts.remove(&asset);
                }
            },
            Edit::Limits {
                gap_limit,
                scan_batch,
                max_sources,
                run_batch,
                max_fee_percent,
            } => {
                next.gap_limit = gap_limit.unwrap_or(next.gap_limit);
                next.scan_batch = scan_batch.unwrap_or(next.scan_batch);
                next.max_sources = max_sources.unwrap_or(next.max_sources);
                next.run_batch = run_batch.unwrap_or(next.run_batch);
                next.max_fee_percent = max_fee_percent.unwrap_or(next.max_fee_percent);
            }
            Edit::FeeLimits {
                max_fee_per_gas,
                max_total_fee,
            } => {
                next.max_fee_per_gas = max_fee_per_gas;
                next.max_total_fee = max_total_fee;
            }
            Edit::Reset => next = Self::default(),
            Edit::SetGasHelp { enabled } => next.gas_help = enabled,
            Edit::SetGasPayers { chain, slot, paths } => {
                let account = account(slot);
                anyhow::ensure!(
                    paths.iter().all(|p| p.starts_with(&account)),
                    "a gas payer of another account"
                );
                next.gas_payers
                    .retain(|p| p.chain != chain || !p.path.starts_with(&account));
                next.gas_payers
                    .extend(paths.into_iter().map(|path| GasPayer {
                        chain: chain.clone(),
                        path,
                    }));
            }
        }
        next.validate()?;
        *self = next;
        Ok(())
    }

    /// Parses stored settings (empty text is the defaults) and validates them.
    pub fn from_json(text: &str) -> anyhow::Result<Self> {
        let settings = if text.trim().is_empty() {
            Self::default()
        } else {
            serde_json::from_str(text)?
        };
        settings.validate()?;
        Ok(settings)
    }

    /// The document to store.
    pub fn to_json(&self) -> anyhow::Result<String> {
        Ok(serde_json::to_string(self)?)
    }

    /// Checks every field; the defaults always pass.
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            (1..=5_000).contains(&self.gap_limit)
                && (1..=200).contains(&self.scan_batch)
                && (1..=1_000).contains(&self.max_sources)
                && (1..=100).contains(&self.run_batch)
                && (1..=100).contains(&self.max_fee_percent),
            "a send limit is out of range"
        );
        for asset in self.min_amounts.keys() {
            asset.parse::<AssetId>()?;
        }
        for amount in self.min_amounts.values() {
            atomic(amount)?;
        }
        parse_wei(self.max_fee_per_gas.as_deref())?;
        parse_wei(self.max_total_fee.as_deref())?;
        anyhow::ensure!(
            self.gas_payers.len() <= MAX_PAYERS
                && self.gas_payers.iter().enumerate().all(|(i, p)| {
                    p.path.len() <= 64
                        && p.path.parse::<bip32::DerivationPath>().is_ok()
                        && p.chain.parse::<ChainId>().is_ok()
                        && !self.gas_payers[..i].contains(p)
                }),
            "invalid gas payers"
        );
        Ok(())
    }

    /// The paths of the gas payers the user chose for `slot` on `chain`, in order.
    pub fn payers(&self, chain: ChainId, slot: u32) -> Vec<String> {
        let (chain, account) = (chain.to_string(), account(slot));
        self.gas_payers
            .iter()
            .filter(|p| p.chain == chain && p.path.starts_with(&account))
            .map(|p| p.path.clone())
            .collect()
    }

    /// The fee cap per gas the user set, if any.
    pub fn fee_cap(&self) -> anyhow::Result<Option<BigUint>> {
        parse_wei(self.max_fee_per_gas.as_deref())
    }

    /// The total fee budget the user set, if any.
    pub fn fee_budget(&self) -> anyhow::Result<Option<BigUint>> {
        parse_wei(self.max_total_fee.as_deref())
    }

    /// The least balance of `asset` worth moving: the user's figure, else none.
    pub fn minimum(&self, asset: &AssetId) -> anyhow::Result<BigUint> {
        self.min_amounts
            .get(&asset.to_string())
            .map_or_else(|| Ok(BigUint::default()), |own| atomic(own))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const USDC: &str = "eip155:1/erc20:0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48";

    #[test]
    fn defaults_validate_and_round_trip() {
        let s = Settings::default();
        s.validate().unwrap();
        assert_eq!(Settings::from_json(&s.to_json().unwrap()).unwrap(), s);
        assert_eq!(Settings::from_json("").unwrap(), s);
    }

    #[test]
    fn edits_are_applied_whole_or_not_at_all() {
        let mut s = Settings::default();
        let before = s.clone();
        for bad in [
            r#"{"op":"limits","gap_limit":0}"#,
            r#"{"op":"limits","max_sources":1001}"#,
            r#"{"op":"set_minimum","asset":"eip155:1/slip44:60","amount":"x"}"#,
            r#"{"op":"fee_limits","max_fee_per_gas":"-5"}"#,
            r#"{"op":"set_gas_payers","chain":"eip155:1","slot":0,"paths":["nope"]}"#,
            r#"{"op":"set_gas_payers","chain":"eip155:1","slot":0,"paths":["m/44'/60'/0'/x"]}"#,
            r#"{"op":"set_gas_payers","chain":"mainnet","slot":0,"paths":["m/44'/60'/0'/0/1"]}"#,
            r#"{"op":"set_gas_payers","chain":"eip155:1","slot":0,"paths":["m/44'/60'/1'/0/1"]}"#,
            r#"{"op":"set_gas_payers","chain":"eip155:1","slot":0,"paths":["m/44'/60'/0'/0/1","m/44'/60'/0'/0/1"]}"#,
        ] {
            assert!(s.edit(serde_json::from_str(bad).unwrap()).is_err(), "{bad}");
            assert_eq!(s, before);
        }
        s.edit(serde_json::from_str(r#"{"op":"limits","gap_limit":900}"#).unwrap())
            .unwrap();
        assert_eq!((s.gap_limit, s.scan_batch), (900, 50));
        s.edit(serde_json::from_str(r#"{"op":"set_gas_help","enabled":false}"#).unwrap())
            .unwrap();
        assert!(!s.gas_help);
        assert!(Settings::from_json(r#"{"unknown":1}"#).is_err());
    }

    #[test]
    fn gas_payers_are_chosen_for_one_network_and_one_account() {
        let mut s = Settings::default();
        let mut set = |chain: &str, slot: u32, paths: &[&str]| {
            s.edit(Edit::SetGasPayers {
                chain: chain.into(),
                slot,
                paths: paths.iter().map(|p| (*p).to_string()).collect(),
            })
            .unwrap();
        };
        set("eip155:137", 0, &["m/44'/60'/0'/1/3", "m/44'/60'/0'/0/0"]);
        set("eip155:8453", 0, &["m/44'/60'/0'/1/4"]);
        set("eip155:137", 1, &["m/44'/60'/1'/0/0"]);
        set("eip155:8453", 0, &["m/44'/60'/0'/1/5"]);
        let payers = |chain: u64, slot| s.payers(format!("eip155:{chain}").parse().unwrap(), slot);
        assert_eq!(payers(137, 0), ["m/44'/60'/0'/1/3", "m/44'/60'/0'/0/0"]);
        assert_eq!(payers(8453, 0), ["m/44'/60'/0'/1/5"]);
        assert_eq!(payers(137, 1), ["m/44'/60'/1'/0/0"]);
        assert!(payers(8453, 1).is_empty() && payers(1, 0).is_empty());
        assert_eq!(Settings::from_json(&s.to_json().unwrap()).unwrap(), s);
    }

    #[test]
    fn the_minimum_is_only_what_the_user_set() {
        let usdc: AssetId = USDC.parse().unwrap();
        let mut s = Settings::default();
        assert_eq!(s.minimum(&usdc).unwrap(), BigUint::default());
        s.min_amounts.insert(USDC.into(), "5".into());
        assert_eq!(s.minimum(&usdc).unwrap(), BigUint::from(5u8));
    }
}
