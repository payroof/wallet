//! Balances of payment addresses. A *pass* reads either the known addresses (a refresh)
//! or every index below a limit on every watched chain and asset (the full check, which
//! finds small and late payments the server does not list). One step is one bounded
//! portion; its position is saved, so a pass can be stopped, continued and survives a
//! restart. An error is never zero: the last value and its time stay.
use super::runs::Runs;
use super::{Project, unix_now};
use crate::balance::balance_call;
use crate::derivation::HARDENED;
use crate::ids::{AssetId, ChainId};
use crate::rpc::{check_chain, parse_quantity, rpc_reads};
use num_bigint::BigUint;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The most balance reads one step makes (four batch requests).
const PORTION: usize = 400;
const MAX_ASSETS: usize = 100;

/// A non-zero balance and when it was read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cached {
    #[serde(with = "crate::send::dec")]
    pub amount: BigUint,
    pub checked_at: u64,
}

/// What is cached of one asset.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Holdings {
    /// Indexes read successfully at least once.
    pub read: Runs,
    /// Indexes whose latest read failed.
    pub failed: Runs,
    /// Indexes the chain answers, but not with a balance (a token that reverts for them
    /// or answers something else). A check goes past them; they are never zero.
    #[serde(default)]
    pub unreadable: Runs,
    /// The non-zero balances.
    pub values: BTreeMap<u32, Cached>,
    /// When the oldest read of the last completed pass was made.
    pub covered_at: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// The known addresses.
    Known,
    /// Every index below the limit.
    All,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChainPass {
    pub chain: String,
    pub assets: Vec<String>,
    /// Indexes below this are done.
    pub next: u32,
    pub done: bool,
    /// Why the latest portion did not advance.
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pass {
    pub id: u64,
    pub kind: Kind,
    /// One past the highest index a full check reads.
    pub limit: u32,
    pub started_at: u64,
    pub chains: Vec<ChainPass>,
    /// Addresses found holding something that were not known.
    pub found: u32,
    /// Addresses per asset whose read this pass went past as unreadable.
    #[serde(default)]
    pub unreadable: BTreeMap<String, Runs>,
}

/// What a host asks to check.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub kind: Kind,
    /// A limit above the project's next index, for a full check.
    #[serde(default)]
    pub limit: Option<u32>,
    /// The enabled networks and the assets watched on each.
    pub chains: Vec<Watched>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Watched {
    pub chain: String,
    pub assets: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChainError {
    pub chain: String,
    pub error: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Progress {
    pub kind: Kind,
    /// Addresses to read, over all chains.
    pub total: u64,
    pub done: u64,
    pub found: u32,
    pub finished: bool,
    pub limit: u32,
    pub started_at: u64,
    pub errors: Vec<ChainError>,
    /// What this pass could not read and went past.
    pub unreadable: Vec<Unreadable>,
}

/// Addresses whose balance of an asset cannot be read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Unreadable {
    pub chain: String,
    pub asset: String,
    pub addresses: u64,
}

/// The pass of one kind. The two are kept apart, so reading the known addresses never
/// discards a full check that was stopped half way.
fn pass_of(project: &Project, kind: Kind) -> Option<&Pass> {
    match kind {
        Kind::Known => project.pass.as_ref(),
        Kind::All => project.full.as_ref(),
    }
}

fn pass_mut(project: &mut Project, kind: Kind) -> &mut Option<Pass> {
    match kind {
        Kind::Known => &mut project.pass,
        Kind::All => &mut project.full,
    }
}

/// Starts a pass. Only chains the project has addresses on are read.
pub fn start(project: &mut Project, request: &Request) -> anyhow::Result<Progress> {
    let limit = request.limit.unwrap_or(0).max(project.end());
    anyhow::ensure!(limit <= HARDENED, "limit too high");
    let mine = project.chain_ids();
    let mut chains = Vec::new();
    for watched in &request.chains {
        let chain: ChainId = watched.chain.parse()?;
        anyhow::ensure!(watched.assets.len() <= MAX_ASSETS, "too many assets");
        for asset in &watched.assets {
            anyhow::ensure!(
                asset.parse::<AssetId>()?.chain == chain,
                "asset chain mismatch"
            );
        }
        if mine.contains(&watched.chain) && !watched.assets.is_empty() {
            chains.push(ChainPass {
                chain: watched.chain.clone(),
                assets: watched.assets.clone(),
                next: 0,
                done: false,
                error: None,
            });
        }
    }
    anyhow::ensure!(!chains.is_empty(), "nothing to check");
    *pass_mut(project, request.kind) = Some(Pass {
        id: u64::from_le_bytes(crate::secret::random::<8>()?),
        kind: request.kind,
        limit,
        started_at: unix_now(),
        chains,
        found: 0,
        unreadable: BTreeMap::new(),
    });
    progress(project, request.kind).ok_or_else(|| anyhow::anyhow!("no check"))
}

pub fn progress(project: &Project, kind: Kind) -> Option<Progress> {
    let pass = pass_of(project, kind)?;
    let mut total = 0;
    let mut done = 0;
    for chain in &pass.chains {
        let (all, read) = match pass.kind {
            Kind::All => (u64::from(pass.limit), u64::from(chain.next.min(pass.limit))),
            Kind::Known => project.known.get(&chain.chain).map_or((0, 0), |known| {
                let left = known.iter_from(chain.next).count() as u64;
                (known.len(), known.len() - left)
            }),
        };
        total += all;
        done += if chain.done { all } else { read };
    }
    Some(Progress {
        kind: pass.kind,
        total,
        done,
        found: pass.found,
        finished: pass.chains.iter().all(|c| c.done),
        limit: pass.limit,
        started_at: pass.started_at,
        errors: pass
            .chains
            .iter()
            .filter_map(|c| {
                Some(ChainError {
                    chain: c.chain.clone(),
                    error: c.error.clone()?,
                })
            })
            .collect(),
        unreadable: pass
            .unreadable
            .iter()
            .filter_map(|(asset, indexes)| {
                Some(Unreadable {
                    chain: asset.parse::<AssetId>().ok()?.chain.to_string(),
                    asset: asset.clone(),
                    addresses: indexes.len(),
                })
            })
            .collect(),
    })
}

/// One portion to read.
pub struct Portion {
    pub pass: u64,
    kind: Kind,
    pub chain: String,
    pub assets: Vec<String>,
    /// `(index, address)`.
    pub targets: Vec<(u32, String)>,
    /// The position after this portion, and whether it ends the chain.
    next: u32,
    last: bool,
}

/// Picks the next portion: of the first chain that did not just fail, else of the failed
/// one again. Chains with nothing left are marked done. `None` when the pass is finished.
pub fn portion(project: &mut Project, kind: Kind) -> anyhow::Result<Option<Portion>> {
    loop {
        let Some(pass) = pass_of(project, kind) else {
            return Ok(None);
        };
        let open = |failed: bool| {
            pass.chains
                .iter()
                .position(|c| !c.done && c.error.is_some() == failed)
        };
        let Some(at) = open(false).or_else(|| open(true)) else {
            return Ok(None);
        };
        let chain = &pass.chains[at];
        let size = (PORTION / chain.assets.len().max(1)).max(1);
        let indexes: Vec<u32> = match pass.kind {
            Kind::All => (chain.next..pass.limit).take(size).collect(),
            Kind::Known => project
                .known
                .get(&chain.chain)
                .map_or_default(|k| k.iter_from(chain.next).take(size).collect()),
        };
        let Some(&highest) = indexes.last() else {
            finish_chain(project, kind, at);
            continue;
        };
        let next = highest + 1;
        let last = match pass.kind {
            Kind::All => next >= pass.limit,
            Kind::Known => project
                .known
                .get(&chain.chain)
                .is_none_or(|k| k.iter_from(next).next().is_none()),
        };
        let addresses = project.addresses()?;
        let mut targets = Vec::with_capacity(indexes.len());
        for index in indexes {
            if let Some(address) = addresses.get(&chain.chain, index)? {
                targets.push((index, address));
            }
        }
        return Ok(Some(Portion {
            pass: pass.id,
            kind,
            chain: chain.chain.clone(),
            assets: chain.assets.clone(),
            targets,
            next,
            last,
        }));
    }
}

fn finish_chain(project: &mut Project, kind: Kind, at: usize) {
    let Some(pass) = pass_mut(project, kind) else {
        return;
    };
    let started = pass.started_at;
    let Some(chain) = pass.chains.get_mut(at) else {
        return;
    };
    chain.done = true;
    chain.error = None;
    for asset in chain.assets.clone() {
        project.balances.entry(asset).or_default().covered_at = Some(started);
    }
}

/// The balances of a portion, per target and asset; `None` cannot be read at all.
pub type Reads = Vec<Vec<Option<BigUint>>>;

/// Reads a portion from the chain.
pub async fn read(portion: &Portion, endpoint: &str, development: bool) -> anyhow::Result<Reads> {
    crate::networks::validate_rpc(endpoint, development)?;
    let http = crate::http::client()?;
    check_chain(&http, endpoint, &portion.chain).await?;
    let assets = portion
        .assets
        .iter()
        .map(|a| a.parse::<AssetId>())
        .collect::<anyhow::Result<Vec<_>>>()?;
    let calls: Vec<_> = portion
        .targets
        .iter()
        .flat_map(|(_, address)| assets.iter().map(move |a| balance_call(a, address)))
        .collect();
    let answers = rpc_reads(&http, endpoint, &calls).await?;
    Ok(answers
        .chunks(assets.len().max(1))
        .map(|chunk| {
            chunk
                .iter()
                .map(|v| v.as_ref().and_then(|v| parse_quantity(v).ok()))
                .collect()
        })
        .collect())
}

/// Stores what a portion read, or why it could not. A portion the node did not answer
/// does not advance; a single balance that cannot be read is recorded and passed. A pass started since the portion was picked is left alone.
pub fn apply(project: &mut Project, portion: &Portion, outcome: Result<Reads, String>) {
    let now = unix_now();
    let error = outcome.as_ref().err().cloned();
    let reads = outcome.unwrap_or_default();
    let mut found = 0;
    let mut unreadable = Vec::new();
    if error.is_some() {
        for asset in &portion.assets {
            let holdings = project.balances.entry(asset.clone()).or_default();
            for (index, _) in &portion.targets {
                holdings.failed.insert(*index);
            }
        }
    }
    for ((index, _), values) in portion.targets.iter().zip(reads) {
        for (asset, value) in portion.assets.iter().zip(values) {
            let holdings = project.balances.entry(asset.clone()).or_default();
            holdings.failed.remove(*index);
            let Some(amount) = value else {
                // What was read before stays, with its time.
                holdings.unreadable.insert(*index);
                unreadable.push((asset, *index));
                continue;
            };
            holdings.unreadable.remove(*index);
            holdings.read.insert(*index);
            if amount == BigUint::default() {
                holdings.values.remove(index);
            } else {
                holdings.values.insert(
                    *index,
                    Cached {
                        amount,
                        checked_at: now,
                    },
                );
                let known = project.known.entry(portion.chain.clone()).or_default();
                found += u32::from(known.insert(*index));
            }
        }
    }
    let Some(pass) = pass_mut(project, portion.kind) else {
        return;
    };
    if pass.id != portion.pass {
        return;
    }
    pass.found += found;
    for (asset, index) in unreadable {
        pass.unreadable
            .entry(asset.clone())
            .or_default()
            .insert(index);
    }
    let Some(at) = pass.chains.iter().position(|c| c.chain == portion.chain) else {
        return;
    };
    pass.chains[at].error.clone_from(&error);
    if error.is_none() {
        pass.chains[at].next = portion.next;
        if portion.last {
            finish_chain(project, portion.kind, at);
        }
    }
}

/// The cached total of one asset.
#[derive(Clone, Debug, Serialize)]
pub struct Total {
    pub chain: String,
    pub asset: String,
    pub total: String,
    /// Addresses holding some.
    pub addresses: u64,
    /// The age of the oldest part, if anything was read.
    pub checked_at: Option<u64>,
    /// Some addresses were never read, or their latest read failed: the total may lack
    /// money, or be outdated.
    pub missing: bool,
    /// Addresses whose latest read failed.
    pub stale: u64,
    /// Addresses whose balance cannot be read at all.
    pub unreadable: u64,
}

pub fn totals(project: &Project) -> Vec<Total> {
    project
        .balances
        .iter()
        .filter_map(|(asset, holdings)| {
            let chain = asset.parse::<AssetId>().ok()?.chain.to_string();
            let total = holdings
                .values
                .values()
                .fold(BigUint::default(), |sum, c| sum + &c.amount);
            let oldest = holdings.values.values().map(|c| c.checked_at).min();
            let checked_at = [holdings.covered_at, oldest].into_iter().flatten().min();
            let unread = project
                .known
                .get(&chain)
                .is_some_and(|known| holdings.read.misses(known));
            Some(Total {
                chain,
                asset: asset.clone(),
                total: total.to_string(),
                addresses: holdings.values.len() as u64,
                checked_at,
                missing: unread
                    || !holdings.failed.is_empty()
                    || !holdings.unreadable.is_empty()
                    || holdings.covered_at.is_none(),
                stale: holdings.failed.len(),
                unreadable: holdings.unreadable.len(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;
