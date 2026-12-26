//! The payment side of accounts that have a Payroof project, kept locally so that money
//! can be found, checked and collected without the server: `payments.json`.
//!
//! Everything here is public data. Nothing is a secret or a token.
//!
//! * [`view`]: a project as the API describes it, and its verification.
//! * [`export`]: the document that carries a project to another device.
//! * [`check`]: balances of the known addresses, and the full check of every index.
//! * [`payers`]: who paid an address, for screening.
//! * [`probe`]: whether an account's payment addresses were ever used.
//! * [`feed`]: the known addresses as sources of a send.
//! * [`sweep`]: collecting from deposit contracts.
pub mod check;
pub mod export;
pub mod feed;
pub mod payers;
pub mod probe;
pub mod runs;
pub mod sweep;
#[cfg(test)]
pub(crate) mod testing;
pub mod view;

use crate::create2::{self, Terms};
use crate::derivation::HARDENED;
use crate::xpub::Xpub;
use runs::Runs;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use view::{ChainInfo, Local, ProjectMode, ProjectView, Quota};

/// The format of `payments.json`.
const VERSION: u32 = 2;
/// The most a stored file may weigh.
const MAX_FILE: usize = 64 << 20;

/// Why a project's data is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockedCode {
    InvalidView,
    OtherProject,
    WrongMode,
    IndexDecreased,
    PaymentKey,
    Namespace,
    Merchant,
    Factory,
    InitCodeHash,
    FeeTerms,
    RangeOrder,
    RangeChanged,
    /// Deposit addresses of the terms the server charges were already used.
    UsedAddresses,
    /// Not a finding: the check that could find one has not run yet.
    NotVerified,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blocked {
    pub code: BlockedCode,
    pub reason: String,
}

impl Blocked {
    /// Blocks that a later, matching answer does not lift.
    fn permanent(&self) -> bool {
        matches!(
            self.code,
            BlockedCode::IndexDecreased | BlockedCode::UsedAddresses
        )
    }
}

/// A verified terms range.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Range {
    pub chain: String,
    pub from_index: u32,
    pub factory: String,
    pub init_code_hash: String,
    pub merchant: String,
    pub fee_recipient: Option<String>,
    pub fee_bps: u16,
    /// The owner saw this fee rate (or it is the same as before it).
    pub acknowledged: bool,
}

impl Range {
    pub fn terms(&self) -> Terms {
        Terms {
            merchant: self.merchant.clone(),
            fee_recipient: self.fee_recipient.clone(),
            fee_bps: self.fee_bps,
        }
    }

    fn same_terms(&self, other: &Self) -> bool {
        self.chain == other.chain
            && self.from_index == other.from_index
            && self.factory == other.factory
            && self.init_code_hash == other.init_code_hash
            && self.terms() == other.terms()
    }
}

/// A fee rate the owner has not acknowledged.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FeeWarning {
    pub chain: String,
    pub from_index: u32,
    pub old_fee_bps: u16,
    pub old_fee_recipient: Option<String>,
    pub fee_bps: u16,
    pub fee_recipient: Option<String>,
}

/// The one project an account ever had.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Project {
    pub slot: u32,
    pub origin: String,
    /// Unique on its server: with the origin it names the connection.
    pub id: String,
    /// Its label. Other projects may have the same.
    pub name: String,
    pub mode: Option<ProjectMode>,
    #[serde(default)]
    pub blocked: Option<Blocked>,
    /// The deposit addresses of its fee terms were not yet looked at on the chain: they
    /// must not be handed out until they were.
    #[serde(default)]
    pub unverified: bool,
    /// The address list was restarted and has not been read to its end since.
    #[serde(default)]
    pub restarted: bool,
    /// The account's public payment key.
    pub xpub: Xpub,
    pub namespace: String,
    pub merchant: String,
    #[serde(default)]
    pub ranges: Vec<Range>,
    #[serde(default)]
    pub next_address_index: u32,
    #[serde(default)]
    pub chains: Vec<ChainInfo>,
    #[serde(default)]
    pub quota: Option<Quota>,
    /// Where the address list was read up to.
    #[serde(default)]
    pub cursor: Option<String>,
    /// Addresses that were paid, per chain.
    #[serde(default)]
    pub known: BTreeMap<String, Runs>,
    /// Cached balances, per asset ID.
    #[serde(default)]
    pub balances: BTreeMap<String, check::Holdings>,
    /// The pass over the known addresses.
    #[serde(default)]
    pub pass: Option<check::Pass>,
    /// The full check, kept apart so a refresh never discards a stopped one.
    #[serde(default)]
    pub full: Option<check::Pass>,
    /// Payer findings, per asset ID and index.
    #[serde(default)]
    pub payers: BTreeMap<String, BTreeMap<u32, payers::Finding>>,
    #[serde(default)]
    pub scan: Option<payers::Scan>,
}

impl Project {
    pub fn new(slot: u32, origin: &str, local: &Local) -> Self {
        Self {
            slot,
            origin: origin.to_string(),
            id: String::new(),
            name: String::new(),
            mode: None,
            blocked: None,
            unverified: false,
            restarted: false,
            xpub: local.xpub.clone(),
            namespace: local.namespace_hex(),
            merchant: local.merchant.clone(),
            ranges: Vec::new(),
            next_address_index: 0,
            chains: Vec::new(),
            quota: None,
            cursor: None,
            known: BTreeMap::new(),
            balances: BTreeMap::new(),
            pass: None,
            full: None,
            payers: BTreeMap::new(),
            scan: None,
        }
    }

    /// Takes a view over if it verifies. Otherwise nothing of it is stored except that
    /// the project is blocked, and why.
    pub fn adopt(&mut self, view: &ProjectView, local: &Local) -> Result<(), Blocked> {
        match view::verify(view, local, Some(self)) {
            Ok(ranges) => {
                let new_terms = ranges.iter().any(|new| {
                    new.fee_bps > 0 && !self.ranges.iter().any(|old| old.terms() == new.terms())
                });
                self.id.clone_from(&view.id);
                self.name.clone_from(&view.name);
                self.mode = Some(view.address_source.mode());
                self.ranges = ranges;
                self.next_address_index = view.next_address_index;
                self.chains.clone_from(&view.chains);
                self.quota.clone_from(&view.quota);
                if !self.blocked.as_ref().is_some_and(Blocked::permanent) {
                    self.blocked = None;
                }
                self.unverified |= new_terms && self.needs_probe();
                Ok(())
            }
            Err(blocked) => {
                // The connection is still named, so it can be shown and checked again.
                if self.id.is_empty() && view::valid_id(&view.id) {
                    self.id.clone_from(&view.id);
                }
                if self.name.is_empty() && view::valid_name(&view.name) {
                    self.name.clone_from(&view.name);
                }
                if !self.blocked.as_ref().is_some_and(Blocked::permanent) {
                    self.blocked = Some(blocked.clone());
                }
                Err(blocked)
            }
        }
    }

    pub fn fee_warnings(&self) -> Vec<FeeWarning> {
        self.ranges
            .iter()
            .filter(|r| !r.acknowledged)
            .map(|range| {
                let old = self
                    .ranges
                    .iter()
                    .filter(|o| o.chain == range.chain && o.from_index < range.from_index)
                    .max_by_key(|o| o.from_index);
                FeeWarning {
                    chain: range.chain.clone(),
                    from_index: range.from_index,
                    old_fee_bps: old.map_or(0, |o| o.fee_bps),
                    old_fee_recipient: old.and_then(|o| o.fee_recipient.clone()),
                    fee_bps: range.fee_bps,
                    fee_recipient: range.fee_recipient.clone(),
                }
            })
            .collect()
    }

    /// The fee terms whose deposit addresses a new project must not have used before.
    pub fn fee_terms(&self) -> Vec<Terms> {
        let mut terms: Vec<Terms> = Vec::new();
        for range in self.ranges.iter().filter(|r| r.fee_bps > 0) {
            if !terms.contains(&range.terms()) {
                terms.push(range.terms());
            }
        }
        terms
    }

    /// Whether the chain still has to be asked about this project's deposit addresses:
    /// it has fee terms (those without were looked at before registering) and never
    /// issued an address.
    pub fn needs_probe(&self) -> bool {
        self.mode == Some(ProjectMode::Create2)
            && self.next_address_index == 0
            && !self.fee_terms().is_empty()
    }

    /// Takes the answer about the fee terms' deposit addresses; `None` is no answer.
    pub fn probed(&mut self, trace: Option<probe::Trace>) {
        self.unverified = trace.is_none();
        if trace == Some(probe::Trace::Found) {
            self.blocked = Some(Blocked {
                code: BlockedCode::UsedAddresses,
                reason: "Deposit addresses of this project were used before. Do not hand them \
                         out: connect a new account."
                    .into(),
            });
        }
    }

    /// Why the project must not be shown or used as healthy, if so.
    pub fn health(&self) -> Option<Blocked> {
        self.blocked.clone().or_else(|| {
            self.unverified.then(|| Blocked {
                code: BlockedCode::NotVerified,
                reason: "Not verified yet: the chain could not be asked whether these deposit \
                         addresses were used before. Refresh to check again."
                    .into(),
            })
        })
    }

    pub fn acknowledge_fees(&mut self) {
        for range in &mut self.ranges {
            range.acknowledged = true;
        }
    }

    /// Takes a page of paid addresses read from the cursor `from`: the addresses become
    /// known and the cursor moves to `next`. A page whose start is no longer the cursor
    /// (another call read on meanwhile) is dropped. Returns how many addresses were new
    /// and whether there is more to read. A refused page changes nothing.
    pub fn take_page(
        &mut self,
        from: Option<&str>,
        items: &[(&str, u32)],
        next: &str,
        has_more: bool,
    ) -> anyhow::Result<(u32, bool)> {
        if self.cursor.as_deref() != from {
            return Ok((0, true));
        }
        let mut known = self.known.clone();
        let mut added = Vec::new();
        for (chain, index) in items {
            chain.parse::<crate::ids::ChainId>()?;
            anyhow::ensure!(*index < HARDENED, "invalid address index");
            if known.entry((*chain).into()).or_default().insert(*index) {
                added.push((*chain, *index));
            }
        }
        anyhow::ensure!(known.len() <= 64, "too many chains");
        self.known = known;
        // A new payment outdates what was read before it: the total lacks it until the
        // address is read again.
        for (asset, holdings) in &mut self.balances {
            let chain = asset.split_once('/').map_or("", |(chain, _)| chain);
            for (_, index) in added.iter().filter(|(c, _)| *c == chain) {
                holdings.read.remove(*index);
            }
        }
        self.cursor = Some(next.into());
        self.restarted &= has_more;
        Ok((added.len().try_into()?, has_more))
    }

    /// The terms of `index` on `chain`: those of the highest range not above it.
    pub fn range(&self, chain: &str, index: u32) -> Option<&Range> {
        self.ranges
            .iter()
            .filter(|r| r.chain == chain && r.from_index <= index)
            .max_by_key(|r| r.from_index)
    }

    /// The chains this project has addresses on.
    pub fn chain_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .chains
            .iter()
            .map(|c| c.id.clone())
            .chain(self.known.keys().cloned())
            .chain(self.ranges.iter().map(|r| r.chain.clone()))
            .collect();
        ids.sort();
        ids.dedup();
        if self.mode == Some(ProjectMode::Create2) {
            ids.retain(|id| self.ranges.iter().any(|r| r.chain == *id));
        }
        ids
    }

    /// Derives this project's addresses.
    pub fn addresses(&self) -> anyhow::Result<Addresses<'_>> {
        Ok(Addresses {
            project: self,
            namespace: parse_word(&self.namespace)?,
        })
    }

    pub fn known_count(&self) -> u64 {
        self.known.values().map(Runs::len).sum()
    }

    /// The first index not issued and not known as paid.
    pub fn end(&self) -> u32 {
        self.known
            .values()
            .map(Runs::end)
            .max()
            .unwrap_or(0)
            .max(self.next_address_index)
    }

    fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.slot < HARDENED && self.next_address_index <= HARDENED,
            "invalid project state"
        );
        parse_word(&self.namespace)?;
        for range in &self.ranges {
            range.terms().validate()?;
            anyhow::ensure!(
                range.factory == create2::DEPLOYED_FACTORY && range.merchant == self.merchant,
                "invalid terms"
            );
        }
        Ok(())
    }
}

/// `0x` and 64 hex digits.
pub fn parse_word(text: &str) -> anyhow::Result<[u8; 32]> {
    let hex = text
        .strip_prefix("0x")
        .ok_or_else(|| anyhow::anyhow!("expected 0x"))?;
    hex::decode(hex)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("expected 32 bytes"))
}

/// Derives the address of an index, per chain.
pub struct Addresses<'a> {
    project: &'a Project,
    namespace: [u8; 32],
}

impl Addresses<'_> {
    /// `None` when the project has no address of `index` on `chain`.
    pub fn get(&self, chain: &str, index: u32) -> anyhow::Result<Option<String>> {
        match self.project.mode {
            Some(ProjectMode::Bip32) => Ok(Some(self.project.xpub.address(index)?)),
            Some(ProjectMode::Create2) => self
                .project
                .range(chain, index)
                .map(|range| {
                    create2::address(
                        &range.factory,
                        &self.namespace,
                        &parse_word(&range.init_code_hash)?,
                        index,
                    )
                })
                .transpose(),
            None => Ok(None),
        }
    }
}

/// The one field every version of the file has.
#[derive(Deserialize)]
struct Format {
    version: u32,
}

/// All projects of the wallet: the content of `payments.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Book {
    version: u32,
    pub projects: Vec<Project>,
}

impl Default for Book {
    fn default() -> Self {
        Self {
            version: VERSION,
            projects: Vec::new(),
        }
    }
}

impl Book {
    pub fn parse(text: &str) -> anyhow::Result<Self> {
        if text.is_empty() {
            return Ok(Self::default());
        }
        anyhow::ensure!(text.len() <= MAX_FILE, "file too large");
        let Format { version } = serde_json::from_str(text)?;
        // Only a copy of what the server and the chain know: connecting the account again
        // rebuilds it. A file of a later wallet is refused, so it is not overwritten.
        if version < VERSION {
            return Ok(Self::default());
        }
        anyhow::ensure!(version == VERSION, "unknown payments version");
        let book: Self = serde_json::from_str(text)?;
        for (i, project) in book.projects.iter().enumerate() {
            project.validate()?;
            anyhow::ensure!(
                !book.projects[..i].iter().any(|p| p.slot == project.slot),
                "two projects of one account"
            );
        }
        Ok(book)
    }

    pub fn of_slot(&self, slot: u32) -> Option<&Project> {
        self.projects.iter().find(|p| p.slot == slot)
    }

    pub fn get(&self, origin: &str, id: &str) -> anyhow::Result<&Project> {
        self.projects
            .iter()
            .find(|p| p.origin == origin && p.id == id)
            .ok_or_else(|| anyhow::anyhow!("unknown project"))
    }

    pub fn get_mut(&mut self, origin: &str, id: &str) -> anyhow::Result<&mut Project> {
        self.projects
            .iter_mut()
            .find(|p| p.origin == origin && p.id == id)
            .ok_or_else(|| anyhow::anyhow!("unknown project"))
    }

    /// Replaces the project of the same account, or adds it.
    pub fn put(&mut self, project: Project) {
        match self.projects.iter_mut().find(|p| p.slot == project.slot) {
            Some(held) => *held = project,
            None => self.projects.push(project),
        }
    }
}

pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
