//! The project as the Payroof API (or an export) describes it, and its verification.
//! Nothing of a view is used before every value that decides where money goes matches
//! what this wallet derives itself.
use super::{Blocked, BlockedCode, Project, Range};
use crate::abi::{ZERO_ADDRESS, normalize_address};
use crate::create2::{self, Terms};
use crate::derivation::HARDENED;
use crate::ids::ChainId;
use crate::watch_root::WatchRoot;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// How a project's addresses are made. Never changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectMode {
    /// Children of the account's public payment key.
    Bip32,
    /// Deposit contracts.
    Create2,
}

/// `GET /v1/projects/{project}`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProjectView {
    pub id: String,
    pub project: String,
    pub mode: ProjectMode,
    pub next_address_index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_root: Option<WatchRootView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub create2: Option<Create2View>,
    #[serde(default)]
    pub chains: Vec<ChainInfo>,
    #[serde(default)]
    pub quota: Option<Quota>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WatchRootView {
    pub family: String,
    pub path: String,
    pub fingerprint: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Create2View {
    pub namespace: String,
    pub merchant: String,
    pub terms: Vec<TermsRange>,
}

/// The terms of the indexes of one chain from `from_index` on.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermsRange {
    pub chain: String,
    pub from_index: u32,
    pub factory: String,
    pub init_code_hash: String,
    pub merchant: String,
    pub fee_recipient: Option<String>,
    pub fee_bps: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub assets: Vec<AssetInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetInfo {
    pub id: String,
    pub symbol: String,
    pub decimals: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quota {
    pub unpaid: u64,
    pub limit: u64,
    pub permanent: u64,
}

/// What this wallet derives for an account: the only values a view may confirm.
#[derive(Clone)]
pub struct Local {
    pub slot: u32,
    pub watch_root: WatchRoot,
    pub namespace: [u8; 32],
    pub merchant: String,
}

impl Local {
    pub fn derive(mnemonic: &str, passphrase: &str, slot: u32) -> anyhow::Result<Self> {
        Ok(Self {
            slot,
            watch_root: crate::derivation::watch(mnemonic, passphrase, slot)?,
            namespace: create2::namespace(mnemonic, passphrase, slot)?,
            merchant: create2::merchant(mnemonic, passphrase, slot)?,
        })
    }

    pub fn namespace_hex(&self) -> String {
        format!("0x{}", hex::encode(self.namespace))
    }
}

const MAX_RANGES: usize = 1_000;
const MAX_CHAINS: usize = 64;

fn blocked(code: BlockedCode, reason: impl Into<String>) -> Blocked {
    Blocked {
        code,
        reason: reason.into(),
    }
}

fn invalid() -> Blocked {
    blocked(
        BlockedCode::InvalidView,
        "The server's answer is not valid.",
    )
}

/// A project name as the API defines it.
pub fn valid_name(name: &str) -> bool {
    (1..=63).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-')
}

/// A project ID that can name a credential.
pub fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

/// Checks `view` against what the wallet derives and what it stored, and returns the
/// terms ranges to keep (stored ones first). Every failure blocks the project.
pub fn verify(
    view: &ProjectView,
    local: &Local,
    stored: Option<&Project>,
) -> Result<Vec<Range>, Blocked> {
    if !valid_id(&view.id)
        || !valid_name(&view.project)
        || view.next_address_index > HARDENED
        || view.chains.len() > MAX_CHAINS
        || view
            .chains
            .iter()
            .any(|c| c.id.parse::<ChainId>().is_err() || c.assets.len() > 256)
    {
        return Err(invalid());
    }
    if let Some(stored) = stored {
        if !stored.id.is_empty() && stored.id != view.id {
            return Err(blocked(
                BlockedCode::OtherProject,
                "The server describes another project than this account's.",
            ));
        }
        if stored.mode.is_some_and(|mode| mode != view.mode) {
            return Err(blocked(
                BlockedCode::WrongMode,
                "The project's mode changed.",
            ));
        }
        if view.next_address_index < stored.next_address_index {
            return Err(blocked(
                BlockedCode::IndexDecreased,
                format!(
                    "The server's next address index went back from {} to {}: its database was \
                     reset and it would hand out the same addresses again.",
                    stored.next_address_index, view.next_address_index
                ),
            ));
        }
    }
    match view.mode {
        ProjectMode::Bip32 => verify_root(view, local).map(|()| Vec::new()),
        ProjectMode::Create2 => verify_terms(view, local, stored),
    }
}

fn verify_root(view: &ProjectView, local: &Local) -> Result<(), Blocked> {
    let root = view.watch_root.as_ref().ok_or_else(invalid)?;
    let fingerprint = local.watch_root.fingerprint().map_err(|_| invalid())?;
    if root.family != local.watch_root.family
        || root.path != local.watch_root.path
        || root.fingerprint != fingerprint
    {
        return Err(blocked(
            BlockedCode::WatchRoot,
            "The server watches another key than this account's payment key.",
        ));
    }
    Ok(())
}

/// One range, checked on its own.
fn range(terms: &TermsRange, local: &Local) -> Result<Range, Blocked> {
    let chain: ChainId = terms.chain.parse().map_err(|_| invalid())?;
    let at = format!("{chain} from address {}", terms.from_index);
    if normalize_address(&terms.factory).ok().as_deref() != Some(create2::DEPLOYED_FACTORY) {
        return Err(blocked(
            BlockedCode::Factory,
            format!("Unknown deposit factory on {at}. This version of the wallet refuses it."),
        ));
    }
    if normalize_address(&terms.merchant).ok().as_ref() != Some(&local.merchant) {
        return Err(blocked(
            BlockedCode::Merchant,
            format!("Another recipient than this account is named on {at}."),
        ));
    }
    let recipient = match &terms.fee_recipient {
        None => None,
        Some(r) => Some(
            normalize_address(r)
                .ok()
                .filter(|r| r != ZERO_ADDRESS)
                .ok_or_else(invalid)?,
        ),
    };
    let fee_bps = u16::try_from(terms.fee_bps)
        .ok()
        .filter(|bps| *bps <= create2::MAX_FEE_BPS && (*bps == 0) == recipient.is_none())
        .ok_or_else(|| {
            blocked(
                BlockedCode::FeeTerms,
                format!("Fee terms the deposit contracts do not allow on {at}."),
            )
        })?;
    let expected = Terms {
        merchant: local.merchant.clone(),
        fee_recipient: recipient.clone(),
        fee_bps,
    }
    .init_code_hash()
    .map_err(|_| invalid())?;
    let expected = format!("0x{}", hex::encode(expected));
    if !terms.init_code_hash.eq_ignore_ascii_case(&expected) {
        return Err(blocked(
            BlockedCode::InitCodeHash,
            format!("The deposit code on {at} is not the one this wallet knows."),
        ));
    }
    Ok(Range {
        chain: chain.to_string(),
        from_index: terms.from_index,
        factory: create2::DEPLOYED_FACTORY.to_string(),
        init_code_hash: expected,
        merchant: local.merchant.clone(),
        fee_recipient: recipient,
        fee_bps,
        acknowledged: false,
    })
}

fn verify_terms(
    view: &ProjectView,
    local: &Local,
    stored: Option<&Project>,
) -> Result<Vec<Range>, Blocked> {
    let data = view.create2.as_ref().ok_or_else(invalid)?;
    if !data.namespace.eq_ignore_ascii_case(&local.namespace_hex()) {
        return Err(blocked(
            BlockedCode::Namespace,
            "The project uses another namespace than this account's.",
        ));
    }
    if normalize_address(&data.merchant).ok().as_ref() != Some(&local.merchant) {
        return Err(blocked(
            BlockedCode::Merchant,
            "The project's recipient is not this account.",
        ));
    }
    if data.terms.len() > MAX_RANGES {
        return Err(invalid());
    }
    let mut chains: BTreeMap<String, Vec<Range>> = BTreeMap::new();
    for terms in &data.terms {
        let range = range(terms, local)?;
        let list = chains.entry(range.chain.clone()).or_default();
        let ordered = match list.last() {
            None => range.from_index == 0,
            Some(previous) => range.from_index > previous.from_index,
        };
        if !ordered {
            return Err(blocked(
                BlockedCode::RangeOrder,
                format!("The terms of {} are not in order.", range.chain),
            ));
        }
        list.push(range);
    }
    let mut kept = stored.map_or_default(|p| p.ranges.clone());
    // Every stored range must still be there, unchanged.
    for old in &kept {
        let same = chains
            .get(&old.chain)
            .and_then(|list| list.iter().find(|r| r.from_index == old.from_index))
            .is_some_and(|new| new.same_terms(old));
        if !same {
            return Err(blocked(
                BlockedCode::RangeChanged,
                format!(
                    "The terms of {} from address {} changed or disappeared.",
                    old.chain, old.from_index
                ),
            ));
        }
    }
    let issued = stored.map_or(0, |p| p.next_address_index);
    for (chain, list) in chains {
        let mut previous: Option<(u16, Option<String>)> = None;
        let known_chain = kept.iter().any(|r| r.chain == chain);
        for mut range in list {
            let rate = (range.fee_bps, range.fee_recipient.clone());
            let held = kept
                .iter()
                .any(|r| r.chain == chain && r.from_index == range.from_index);
            if !held {
                // A range opened below an issued index would move addresses already given out.
                if known_chain && range.from_index < issued {
                    return Err(blocked(
                        BlockedCode::RangeChanged,
                        format!("New terms of {chain} cover addresses already handed out."),
                    ));
                }
                range.acknowledged = rate == previous.clone().unwrap_or((0, None));
                kept.push(range);
            }
            previous = Some(rate);
        }
    }
    Ok(kept)
}

#[cfg(test)]
mod tests;
