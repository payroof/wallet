//! Who paid the known addresses. The server does not say, so the wallet asks the chain:
//! `Transfer` logs for tokens, and the history sources (Etherscan, Alchemy) for the coin
//! and, with a key, for tokens too.
//!
//! An address's payers count as known only when the transfers found add up to at least its
//! balance. Otherwise it is *not checked*, which is never the same as clean.
use super::Project;
use crate::history::Transfer;
use crate::ids::{AssetId, ChainId};
use crate::providers::{Keys, Provider};
use crate::rpc::{check_chain, parse_quantity, rpc};
use crate::{indexer, send::dec};
use num_bigint::BigUint;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

/// Requests one step makes at most.
const BUDGET: usize = 24;
/// Addresses one scan covers.
const TARGETS: usize = 128;
/// Addresses in one `eth_getLogs` topic filter.
const TOPICS: usize = 32;
const WINDOW: u64 = 10_000;
const MAX_WINDOW: u64 = 100_000;
const MIN_WINDOW: u64 = 8;
/// More payers than this on one address are not screened one by one.
const MAX_PAYERS: usize = 32;
const TRANSFER: &str = "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";

/// What is known of the payments into one address.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    /// Lowercase addresses that paid.
    pub payers: Vec<String>,
    /// The sum of the transfers they were found in.
    #[serde(with = "dec")]
    pub total: BigUint,
    /// The balance the last finished scan looked for.
    #[serde(with = "dec")]
    pub scanned: BigUint,
    /// More payers than are kept.
    pub overflow: bool,
}

impl Finding {
    /// The amount whose payers are all listed.
    pub fn accounted(&self) -> Option<BigUint> {
        (!self.overflow && !self.payers.is_empty()).then(|| self.total.clone())
    }

    /// Whether the payers of `balance` are known.
    pub fn covers(&self, balance: &BigUint) -> bool {
        self.accounted().is_some_and(|paid| paid >= *balance)
    }

    fn add(&mut self, from: &str, amount: &BigUint) {
        self.total += amount;
        if !self.payers.iter().any(|p| p == from) {
            if self.payers.len() < MAX_PAYERS {
                self.payers.push(from.to_string());
            } else {
                self.overflow = true;
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Target {
    #[serde(with = "dec")]
    pub balance: BigUint,
    pub finding: Finding,
}

/// A scan in progress, saved between steps.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Scan {
    pub asset: String,
    pub head: u64,
    /// The highest block the log search has not read yet.
    pub end: u64,
    pub window: u64,
    /// The first block the indexer has not reported for the address being read.
    pub indexed_from: u64,
    pub targets: BTreeMap<u32, Target>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Progress {
    /// Addresses with money whose payers are known.
    pub checked: u64,
    /// Addresses with money whose payers are not.
    pub not_checked: u64,
    /// Nothing more is left to try.
    pub finished: bool,
}

/// Where to look.
pub struct Sources<'a> {
    pub endpoint: &'a str,
    pub keys: &'a Keys,
    pub development: bool,
}

fn counts(project: &Project, asset: &str) -> (u64, u64) {
    let findings = project.payers.get(asset);
    project.balances.get(asset).map_or((0, 0), |holdings| {
        holdings
            .values
            .iter()
            .fold((0, 0), |(checked, not), (index, cached)| {
                if findings
                    .and_then(|f| f.get(index))
                    .is_some_and(|f| f.covers(&cached.amount))
                {
                    (checked + 1, not)
                } else {
                    (checked, not + 1)
                }
            })
    })
}

/// Addresses with money whose payers were not looked for at this balance yet.
fn wanted(project: &Project, asset: &str) -> BTreeMap<u32, Target> {
    let findings = project.payers.get(asset);
    project
        .balances
        .get(asset)
        .into_iter()
        .flat_map(|h| &h.values)
        .filter(|(index, cached)| {
            findings
                .and_then(|f| f.get(index))
                .is_none_or(|f| !f.covers(&cached.amount) && cached.amount > f.scanned)
        })
        .take(TARGETS)
        .map(|(index, cached)| {
            (
                *index,
                Target {
                    balance: cached.amount.clone(),
                    finding: Finding::default(),
                },
            )
        })
        .collect()
}

/// Records a target's result.
fn settle(project: &mut Project, asset: &str, index: u32, mut target: Target) {
    target.finding.scanned = target.balance;
    project
        .payers
        .entry(asset.to_string())
        .or_default()
        .insert(index, target.finding);
}

/// Does one bounded part of the search for the payers of `asset`. With `retry`, what an
/// earlier search could not find is looked for again.
pub async fn step(
    project: &mut Project,
    asset: &str,
    sources: &Sources<'_>,
    retry: bool,
) -> anyhow::Result<Progress> {
    let id: AssetId = asset.parse()?;
    let chain: ChainId = id.chain;
    if retry {
        if let Some(findings) = project.payers.get_mut(asset) {
            let held = project.balances.get(asset);
            findings.retain(|index, f| {
                held.and_then(|h| h.values.get(index))
                    .is_some_and(|c| f.covers(&c.amount))
            });
        }
        project.scan = None;
    }
    let number = chain.number();
    let mut indexes = Vec::new();
    if let Some(key) = Provider::Etherscan.key(sources.keys, number)
        && let Some(base) = Provider::Etherscan.indexer(number)
    {
        indexes.push(indexer::Index::Etherscan(indexer::Etherscan::keyed(
            base, number, key,
        )));
    }
    if let Some(key) = Provider::Alchemy.key(sources.keys, number)
        && let Some(url) = Provider::Alchemy.rpc(number, key)
    {
        indexes.push(indexer::Index::Alchemy(url));
    }
    let token = id.contract();
    // Without an indexer the coin's payers cannot be found at all.
    if token.is_none() && indexes.is_empty() {
        let (checked, not_checked) = counts(project, asset);
        return Ok(Progress {
            checked,
            not_checked,
            finished: true,
        });
    }
    crate::networks::validate_rpc(sources.endpoint, sources.development)?;
    let http = crate::http::client()?;
    check_chain(&http, sources.endpoint, &chain.to_string()).await?;
    let mut scan = match project.scan.take() {
        Some(scan) if scan.asset == asset && !scan.targets.is_empty() => scan,
        _ => {
            let targets = wanted(project, asset);
            let head = u64::try_from(parse_quantity(
                &rpc(&http, sources.endpoint, "eth_blockNumber", json!([])).await?,
            )?)?;
            Scan {
                asset: asset.to_string(),
                head,
                end: head,
                window: WINDOW,
                indexed_from: 0,
                targets,
            }
        }
    };
    if !scan.targets.is_empty() {
        let outcome = if indexes.is_empty() {
            Err(anyhow::anyhow!("no indexer"))
        } else {
            by_index(project, &mut scan, &http, &indexes, token).await
        };
        if let Err(error) = outcome {
            let Some(contract) = token else {
                return Err(error);
            };
            by_logs(project, &mut scan, &http, sources.endpoint, contract).await?;
        }
    }
    if !scan.targets.is_empty() {
        project.scan = Some(scan);
    }
    let (checked, not_checked) = counts(project, asset);
    let finished = project.scan.is_none() && wanted(project, asset).is_empty();
    Ok(Progress {
        checked,
        not_checked,
        finished,
    })
}

fn incoming<'a>(
    transfers: &'a [Transfer],
    address: &'a str,
    token: Option<&'a str>,
) -> impl Iterator<Item = &'a Transfer> {
    transfers.iter().filter(move |t| {
        !t.failed && t.to == address && t.from != address && t.token.as_deref() == token
    })
}

/// Reads targets one after the other from the indexer, from the first block on.
async fn by_index(
    project: &mut Project,
    scan: &mut Scan,
    http: &reqwest::Client,
    indexes: &[indexer::Index],
    token: Option<&str>,
) -> anyhow::Result<()> {
    let mut throttle = indexer::Throttle::new(BUDGET);
    while !throttle.spent() {
        let Some((&index, _)) = scan.targets.first_key_value() else {
            break;
        };
        let chain = scan.asset.parse::<AssetId>()?.chain.to_string();
        let address = project.addresses()?.get(&chain, index)?;
        if let Some(address) = address {
            let mut failure = anyhow::anyhow!("no indexer");
            let mut pages = None;
            for source in indexes {
                match source
                    .pages(http, &mut throttle, &address, scan.indexed_from, scan.head)
                    .await
                {
                    Ok(answer) => {
                        pages = Some(answer);
                        break;
                    }
                    Err(error) => failure = error,
                }
            }
            let Some(pages) = pages else {
                return Err(failure);
            };
            let covered = pages
                .iter()
                .map(|p| p.covered(scan.head))
                .min()
                .unwrap_or(scan.head);
            let from = scan.indexed_from;
            if let Some(target) = scan.targets.get_mut(&index) {
                for page in &pages {
                    for t in incoming(&page.transfers, &address, token) {
                        if (from..=covered).contains(&t.block) {
                            let amount = crate::assets::atomic(&t.amount)?;
                            target.finding.add(&t.from, &amount);
                        }
                    }
                }
            }
            if covered < scan.head && covered >= from {
                scan.indexed_from = covered + 1;
                continue;
            }
        }
        if let Some(target) = scan.targets.remove(&index) {
            settle(project, &scan.asset, index, target);
        }
        scan.indexed_from = 0;
    }
    Ok(())
}

/// Reads `Transfer` logs into the targets, newest blocks first, several addresses per
/// filter, halving the range when the node refuses it. A target is done as soon as what
/// was found covers its balance.
async fn by_logs(
    project: &mut Project,
    scan: &mut Scan,
    http: &reqwest::Client,
    endpoint: &str,
    contract: &str,
) -> anyhow::Result<()> {
    let chain = scan.asset.parse::<AssetId>()?.chain.to_string();
    let mut mine = BTreeMap::new();
    {
        let addresses = project.addresses()?;
        for index in scan.targets.keys() {
            if let Some(address) = addresses.get(&chain, *index)? {
                mine.insert(address, *index);
            }
        }
    }
    let tokens = BTreeSet::from([contract.to_string()]);
    let mut requests = 0;
    loop {
        if mine.is_empty() {
            break;
        }
        let from = scan.end.saturating_sub(scan.window - 1);
        let padded: Vec<String> = mine.keys().map(|a| format!("0x{:0>64}", &a[2..])).collect();
        if requests + padded.len().div_ceil(TOPICS) > BUDGET {
            return Ok(());
        }
        let mut found = Vec::new();
        let mut refused = None;
        for chunk in padded.chunks(TOPICS) {
            requests += 1;
            let filter = json!([{
                "fromBlock": format!("0x{from:x}"), "toBlock": format!("0x{:x}", scan.end),
                "address": contract, "topics": [TRANSFER, null, chunk]
            }]);
            match rpc(http, endpoint, "eth_getLogs", filter).await {
                Ok(logs) => match crate::history::parse_logs(&logs, &tokens, from, scan.end) {
                    Ok(transfers) => found.extend(transfers),
                    Err(error) => refused = Some(error),
                },
                Err(error) => refused = Some(error),
            }
            if refused.is_some() {
                break;
            }
        }
        if let Some(error) = refused {
            if scan.window > MIN_WINDOW {
                scan.window /= 2;
                continue;
            }
            // The node serves no older logs: what is left stays unchecked. A node that
            // answered nothing at all is an error, to be tried again.
            if scan.end == scan.head {
                return Err(error);
            }
            break;
        }
        for (address, index) in &mine {
            if let Some(target) = scan.targets.get_mut(index) {
                for t in incoming(&found, address, Some(contract)) {
                    target
                        .finding
                        .add(&t.from, &crate::assets::atomic(&t.amount)?);
                }
            }
        }
        mine.retain(|_, index| {
            let done = scan
                .targets
                .get(index)
                .is_none_or(|t| t.finding.covers(&t.balance) || t.finding.overflow);
            if done && let Some(target) = scan.targets.remove(index) {
                settle(project, &scan.asset, *index, target);
            }
            !done
        });
        if from == 0 {
            break;
        }
        scan.end = from - 1;
        scan.window = (scan.window * 2).min(MAX_WINDOW);
    }
    // The search is over: the rest could not be accounted for.
    for (index, target) in std::mem::take(&mut scan.targets) {
        settle(project, &scan.asset, index, target);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
