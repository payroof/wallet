//! Collecting from deposit contracts: which addresses hold money, what the factory's
//! `sweep` would do with them right now, and the plan of the transactions. Nothing is
//! signed here; the plan is run like a send (`send::run`). Needs no server.
use super::{Project, Range, parse_word};
use crate::abi::{self, ZERO_ADDRESS, hex_data, hex_quantity};
use crate::create2::{self, Status};
use crate::data_fee;
use crate::ids::{AssetId, ChainId};
use crate::rpc::{Rejected, check_chain, parse_quantity, rpc, rpc_many, rpc_reads};
use crate::screening::{AddressList, Code, Config, Level, Reason, Screener, Subject, Verdict};
use crate::send::plan::{GAS_PAD_PERCENT, Kind, Plan, Source, Step, SweepCall};
use crate::spending::{self, FeeQuote, Mode};
use num_bigint::BigUint;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

/// The most gas one sweep transaction may take.
pub const MAX_SWEEP_GAS: u32 = 10_000_000;
/// Addresses in one sweep transaction, before splitting for gas.
const BATCH: usize = 12;
/// Addresses read at a time and, at most, collected by one plan; the rest wait for the next.
const MAX_ADDRESSES: usize = 200;

/// What to collect.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub chain: String,
    pub asset: String,
    /// Indexes to collect although screening flags them.
    #[serde(default)]
    pub include: Vec<u32>,
    /// Indexes to leave.
    #[serde(default)]
    pub exclude: Vec<u32>,
}

/// Where and how to look.
pub struct Context<'a> {
    pub endpoint: &'a str,
    pub development: bool,
    pub mode: Mode,
    pub list: AddressList,
    pub fee_cap: Option<BigUint>,
    pub fee_budget: Option<BigUint>,
}

/// Why an address is left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Left {
    Excluded,
    /// Screening flags it; it may be included.
    Risk,
    /// The token's issuer froze it: its transfer would fail.
    Frozen,
    WouldFail,
    /// Only a fee owed to the fee recipient is on it.
    FeeOnly,
    /// Its balance cannot be read: unknown, not empty.
    Unreadable,
    /// The merchant's coin pays for others, not for this one too.
    NoGas,
}

/// Why the merchant receives another amount than balance less fee.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Difference {
    /// Some addresses fail; they are listed as left out.
    AddressesFail,
    /// The token charges for transfers.
    TokenCharges,
}

/// One address in the preview.
#[derive(Clone, Debug, Serialize)]
pub struct Entry {
    pub index: u32,
    pub address: String,
    /// What a sweep would distribute.
    pub amount: String,
    pub fee: String,
    pub fee_recipient: Option<String>,
    pub fee_bps: u16,
    /// Whether the payers of the balance are known. Not checked is not clean.
    pub payer_checked: bool,
    pub risk: Level,
    pub reasons: Vec<Reason>,
    /// Why it is left out, if it is.
    pub left: Option<Left>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Rate {
    pub fee_recipient: Option<String>,
    pub fee_bps: u16,
}

#[derive(Clone, Debug, Serialize)]
pub struct Preview {
    pub chain: String,
    pub asset: String,
    /// The merchant: receives, signs and pays the gas.
    pub recipient: String,
    pub rates: Vec<Rate>,
    /// What the chosen addresses hold, and the fee on it.
    pub balance: String,
    pub fee: String,
    pub calculated: String,
    /// What the chain's simulation says the merchant receives: the figure that counts.
    pub received: String,
    pub differences: Vec<Difference>,
    pub maximum_gas_fee: String,
    pub expected_gas_fee: String,
    pub included: Vec<Entry>,
    pub excluded: Vec<Entry>,
    /// Included addresses whose payers are not known.
    pub payer_unchecked: usize,
    /// More addresses wait for the next collection.
    pub more: bool,
    /// The coin (wei) the merchant lacks to collect the addresses left out as `no_gas` too.
    pub missing_gas: Option<String>,
    pub plan: Plan,
}

/// Why there is nothing to confirm.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum Problem {
    FactoryMissing,
    /// The factory on this chain creates other deposits than the wallet knows.
    FactoryMismatch,
    NothingToCollect,
    /// The merchant's coin does not pay to collect even one address; `needed` is the fee of
    /// the cheapest transaction planned.
    InsufficientGas {
        needed: String,
        held: String,
        missing: String,
    },
    FeeAboveCap {
        quoted: String,
        cap: String,
    },
    FeeBudget {
        budget: String,
        needed: String,
    },
}

pub enum Outcome {
    /// The preview, with the priority fee its run signs with.
    Preview(Box<Preview>, BigUint),
    /// Left-out addresses come along, to say why nothing can be collected.
    Problem(Problem, Vec<Entry>),
}

/// An address read from the chain.
struct Deposit {
    index: u32,
    address: String,
    range: Range,
    available: BigUint,
    verdict: Verdict,
    payer_checked: bool,
    readable: bool,
}

impl Deposit {
    fn entry(&self, left: Option<Left>) -> Entry {
        Entry {
            index: self.index,
            address: self.address.clone(),
            amount: self.available.to_string(),
            fee: self.range.terms().fee_of(&self.available).to_string(),
            fee_recipient: self.range.fee_recipient.clone(),
            fee_bps: self.range.fee_bps,
            payer_checked: self.payer_checked,
            risk: self.verdict.level,
            reasons: self.verdict.reasons.clone(),
            left,
        }
    }
}

/// The factory is there and creates the deposits this wallet computes.
async fn check_factory(http: &reqwest::Client, endpoint: &str) -> anyhow::Result<Option<Problem>> {
    let code = rpc(
        http,
        endpoint,
        "eth_getCode",
        json!([create2::DEPLOYED_FACTORY, "latest"]),
    )
    .await?;
    let code = code.as_str().unwrap_or_default();
    if code.len() <= 2 {
        return Ok(Some(Problem::FactoryMissing));
    }
    if !create2::matches_factory(code) {
        return Ok(Some(Problem::FactoryMismatch));
    }
    let call = json!([{"to": create2::DEPLOYED_FACTORY,
                       "data": abi::query("DEPOSIT_CODE_HASH()", None)?}, "latest"]);
    let hash = match rpc(http, endpoint, "eth_call", call).await {
        Ok(value) => abi::one_word(&value).ok(),
        Err(error) if error.is::<Rejected>() => None,
        Err(error) => return Err(error),
    };
    Ok((hash != Some(create2::deposit_code_hash())).then_some(Problem::FactoryMismatch))
}

/// Indexes that may hold money: cached balances largest first, then the never read.
fn candidates(project: &Project, request: &Request) -> Vec<u32> {
    let holdings = project.balances.get(&request.asset);
    let mut indexes: Vec<u32> = project
        .known
        .get(&request.chain)
        .into_iter()
        .flat_map(super::runs::Runs::iter)
        .filter(|index| {
            holdings.is_none_or(|h| h.values.contains_key(index) || !h.read.contains(*index))
        })
        .collect();
    indexes.sort_by_cached_key(|index| {
        std::cmp::Reverse((
            holdings
                .and_then(|h| h.values.get(index))
                .map(|c| c.amount.clone()),
            std::cmp::Reverse(*index),
        ))
    });
    indexes
}

/// Reads the candidates' balances, less deferred fees, and screens them.
async fn read(
    project: &Project,
    context: &Context<'_>,
    http: &reqwest::Client,
    asset: &AssetId,
    indexes: &[u32],
) -> anyhow::Result<Vec<Deposit>> {
    let addresses = project.addresses()?;
    let chain = asset.chain.to_string();
    let mut listed = Vec::new();
    for index in indexes {
        if let Some(address) = addresses.get(&chain, *index)? {
            let range = project
                .range(&chain, *index)
                .ok_or_else(|| anyhow::anyhow!("no terms"))?;
            listed.push((*index, address, range.clone()));
        }
    }
    let calls: Vec<_> = listed
        .iter()
        .flat_map(|(_, address, _)| {
            [
                crate::balance::balance_call(asset, address),
                ("eth_getCode", json!([address, "latest"])),
            ]
        })
        .collect();
    let answers = rpc_reads(http, context.endpoint, &calls).await?;
    let mut held = Vec::new();
    for (item, answer) in listed.into_iter().zip(answers.chunks(2)) {
        let [balance, Some(code)] = answer else {
            anyhow::bail!("balance unavailable");
        };
        let balance = balance.as_ref().and_then(|b| parse_quantity(b).ok());
        if balance.as_ref() != Some(&BigUint::default()) {
            let deployed = code.as_str().is_some_and(|c| c.len() > 2);
            held.push((item, balance, deployed));
        }
    }
    let token = asset.contract().unwrap_or(ZERO_ADDRESS);
    let owed: Vec<_> = held
        .iter()
        .filter(|(_, balance, deployed)| *deployed && balance.is_some())
        .map(|((_, address, _), _, _)| {
            Ok((
                "eth_call",
                json!([{"to": address,
                        "data": abi::query("deferredFee(address)", Some(token))?}, "latest"]),
            ))
        })
        .collect::<anyhow::Result<_>>()?;
    let mut owed = rpc_many(http, context.endpoint, &owed).await?.into_iter();
    let findings = project.payers.get(&asset.to_string());
    let mut deposits = Vec::new();
    for ((index, address, range), balance, deployed) in held {
        let readable = balance.is_some();
        let deferred = if deployed && readable {
            let answer = owed.next().flatten();
            let answer = answer.ok_or_else(|| anyhow::anyhow!("deferred fee unavailable"))?;
            BigUint::from_bytes_be(&abi::one_word(&answer)?)
        } else {
            BigUint::default()
        };
        let balance = balance.unwrap_or_default();
        let available = if balance > deferred {
            balance - deferred
        } else {
            BigUint::default()
        };
        let finding = findings.and_then(|f| f.get(&index));
        deposits.push(Deposit {
            index,
            address,
            range,
            payer_checked: finding.is_some_and(|f| f.covers(&available)),
            available,
            verdict: Verdict::clean(),
            readable,
        });
    }
    screen(project, context, http, asset, &mut deposits).await?;
    Ok(deposits)
}

/// Screens each address and its payers, and notes where not every payer is known.
async fn screen(
    project: &Project,
    context: &Context<'_>,
    http: &reqwest::Client,
    asset: &AssetId,
    deposits: &mut [Deposit],
) -> anyhow::Result<()> {
    let findings = project.payers.get(&asset.to_string());
    let subjects: Vec<Subject> = deposits
        .iter()
        .map(|d| Subject {
            address: d.address.clone(),
            asset: asset.clone(),
            payers: findings
                .and_then(|f| f.get(&d.index))
                .map_or_default(|f| f.payers.clone()),
        })
        .collect();
    if !subjects.is_empty() {
        let mut screener = Screener::new(
            http.clone(),
            context.endpoint,
            asset.chain,
            &Config::embedded()?,
            context.list.clone(),
        )
        .await?;
        for (deposit, verdict) in deposits.iter_mut().zip(screener.screen(&subjects).await?) {
            deposit.verdict = verdict;
            // Partly found payers are screened, but do not make the address checked.
            if !deposit.payer_checked
                && !deposit
                    .verdict
                    .reasons
                    .iter()
                    .any(|r| r.code == Code::PayerUnknown)
            {
                deposit.verdict.reasons.push(Reason {
                    code: Code::PayerUnknown,
                    level: Level::Clean,
                    address: deposit.address.clone(),
                    source: "not every payment was found".into(),
                });
            }
        }
    }
    Ok(())
}

/// The sweep of some addresses of one terms range, as simulated.
struct Batch {
    range: Range,
    indexes: Vec<u32>,
    /// Sum of what the contracts send.
    net: BigUint,
    received: BigUint,
    gas: u32,
}

struct Simulator<'a> {
    http: &'a reqwest::Client,
    endpoint: &'a str,
    merchant: &'a str,
    namespace: [u8; 32],
    asset: &'a str,
}

struct Answer {
    results: Vec<create2::Swept>,
    received: BigUint,
}

impl Simulator<'_> {
    fn data(&self, range: &Range, indexes: &[u32]) -> anyhow::Result<String> {
        Ok(hex_data(&create2::sweep_call(
            &range.terms(),
            &self.namespace,
            self.asset,
            indexes,
        )?))
    }

    /// `None` when the chain says the call would fail.
    async fn call(&self, data: &str, count: usize, gas: u32) -> anyhow::Result<Option<Answer>> {
        let call = json!([{"from": self.merchant, "to": create2::DEPLOYED_FACTORY,
                           "data": data, "gas": hex_quantity(&gas.into())}, "latest"]);
        match rpc(self.http, self.endpoint, "eth_call", call).await {
            Ok(value) => {
                let (results, received) =
                    create2::decode_sweep(&abi::result_bytes(&value)?, count)?;
                Ok(Some(Answer { results, received }))
            }
            Err(error) if error.is::<Rejected>() => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn estimate(&self, data: &str) -> anyhow::Result<Option<u32>> {
        let call = json!([{"from": self.merchant, "to": create2::DEPLOYED_FACTORY, "data": data},
                          "latest"]);
        match rpc(self.http, self.endpoint, "eth_estimateGas", call).await {
            Ok(value) => Ok(u32::try_from(parse_quantity(&value)?).ok()),
            Err(error) if error.is::<Rejected>() => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Simulates batches until each does the same within its gas limit as with all the
    /// gas there is (the factory catches a failure, so an estimate alone can be too low
    /// and lose addresses). Returns the batches and the addresses that fail.
    async fn simulate(
        &self,
        range: &Range,
        indexes: Vec<u32>,
    ) -> anyhow::Result<(Vec<Batch>, Vec<u32>)> {
        let mut batches = Vec::new();
        let mut failed = Vec::new();
        let mut queue = vec![indexes];
        while let Some(mut indexes) = queue.pop() {
            if indexes.is_empty() {
                continue;
            }
            let data = self.data(range, &indexes)?;
            let Some(reference) = self.call(&data, indexes.len(), MAX_SWEEP_GAS).await? else {
                split(&mut queue, &mut failed, indexes);
                continue;
            };
            let bad: Vec<u32> = indexes
                .iter()
                .zip(&reference.results)
                .filter(|(_, r)| matches!(r.status, Status::Failed | Status::Empty))
                .map(|(i, _)| *i)
                .collect();
            if !bad.is_empty() {
                indexes.retain(|i| !bad.contains(i));
                failed.extend(bad);
                queue.push(indexes);
                continue;
            }
            let Some(estimate) = self.estimate(&data).await? else {
                split(&mut queue, &mut failed, indexes);
                continue;
            };
            let mut gas = u64::from(estimate) * u64::from(GAS_PAD_PERCENT) / 100;
            let mut limit = None;
            while gas <= u64::from(MAX_SWEEP_GAS) {
                let gas32 = u32::try_from(gas)?;
                let same = self
                    .call(&data, indexes.len(), gas32)
                    .await?
                    .is_some_and(|a| {
                        a.received == reference.received && a.results == reference.results
                    });
                if same {
                    limit = Some(gas32);
                    break;
                }
                gas = gas * 3 / 2;
            }
            let Some(gas) = limit else {
                split(&mut queue, &mut failed, indexes);
                continue;
            };
            batches.push(Batch {
                range: range.clone(),
                net: reference
                    .results
                    .iter()
                    .fold(BigUint::default(), |sum, r| sum + &r.net),
                received: reference.received,
                indexes,
                gas,
            });
        }
        Ok((batches, failed))
    }
}

/// A batch and the transaction that collects it.
type Planned = (Batch, Step);

/// Makes transactions of batches.
struct Pricing<'a> {
    simulator: &'a Simulator<'a>,
    project: &'a Project,
    asset: &'a str,
    quote: &'a FeeQuote,
}

impl Pricing<'_> {
    async fn plan(&self, batches: Vec<Batch>) -> anyhow::Result<Vec<Planned>> {
        let simulator = self.simulator;
        let sizes = batches
            .iter()
            .map(|batch| Ok(simulator.data(&batch.range, &batch.indexes)?.len() / 2))
            .collect::<anyhow::Result<Vec<_>>>()?;
        let data_fees = data_fee::quote(simulator.http, simulator.endpoint, &sizes).await?;
        batches
            .into_iter()
            .zip(data_fees)
            .map(|(batch, data_fee)| {
                let step = step(self.project, self.asset, self.quote, &batch, data_fee)?;
                Ok((batch, step))
            })
            .collect()
    }

    /// What the merchant's coin pays for, in order, and the indexes it does not: whole batches,
    /// then the largest deposits of the first batch that was too much.
    async fn afford(
        &self,
        batches: Vec<Planned>,
        coin: &BigUint,
    ) -> anyhow::Result<(Vec<Planned>, BTreeSet<u32>)> {
        let mut left = coin.clone();
        let (mut paid, unpaid): (Vec<Planned>, Vec<Planned>) =
            batches.into_iter().partition(|(_, step)| {
                let fits = step.maximum_fee <= left;
                if fits {
                    left -= &step.maximum_fee;
                }
                fits
            });
        let mut waiting: BTreeSet<u32> = unpaid
            .iter()
            .flat_map(|(batch, _)| batch.indexes.iter().copied())
            .collect();
        let Some((batch, step)) = unpaid.first() else {
            return Ok((paid, waiting));
        };
        let share = &left * BigUint::from(batch.indexes.len()) / &step.maximum_fee;
        let mut count = usize::try_from(share)?;
        while count > 0 {
            let part = batch.indexes[..count].to_vec();
            let (made, failed) = self.simulator.simulate(&batch.range, part).await?;
            let made = self.plan(made).await?;
            let fee = sum(made.iter().map(|(_, step)| &step.maximum_fee));
            if failed.is_empty() && fee <= left {
                waiting.retain(|index| !made.iter().any(|(b, _)| b.indexes.contains(index)));
                paid.extend(made);
                break;
            }
            count /= 2;
        }
        Ok((paid, waiting))
    }
}

fn sum<'a>(values: impl Iterator<Item = &'a BigUint>) -> BigUint {
    values.fold(BigUint::default(), |sum, value| sum + value)
}

/// Halves a batch the chain refuses; a single address it refuses fails.
fn split(queue: &mut Vec<Vec<u32>>, failed: &mut Vec<u32>, mut indexes: Vec<u32>) {
    if indexes.len() == 1 {
        failed.append(&mut indexes);
    } else {
        let rest = indexes.split_off(indexes.len() / 2);
        queue.push(rest);
        queue.push(indexes);
    }
}

fn step(
    project: &Project,
    asset: &str,
    quote: &FeeQuote,
    batch: &Batch,
    data_fee: BigUint,
) -> anyhow::Result<Step> {
    let path = crate::derivation::merchant_path(project.slot)?;
    let gas = BigUint::from(batch.gas);
    Ok(Step {
        kind: Kind::Sweep,
        payer_path: path.clone(),
        payer: project.merchant.clone(),
        owner_path: path,
        owner: project.merchant.clone(),
        to: create2::DEPLOYED_FACTORY.into(),
        amount: batch.received.clone(),
        maximum_fee: &gas * &quote.max_fee_per_gas + &data_fee,
        data_fee,
        gas_limit: gas,
        after: Vec::new(),
        simulated: true,
        sweep: Some(SweepCall {
            namespace: project.namespace.clone(),
            asset: asset
                .parse::<AssetId>()?
                .contract()
                .unwrap_or(ZERO_ADDRESS)
                .into(),
            fee_recipient: batch.range.fee_recipient.clone(),
            fee_bps: batch.range.fee_bps,
            indexes: batch.indexes.clone(),
        }),
    })
}

/// What collecting `request` would do right now.
#[allow(
    clippy::too_many_lines,
    reason = "read, choose, simulate and total, in the order a preview is made"
)]
pub async fn preview(
    project: &Project,
    context: Context<'_>,
    request: &Request,
) -> anyhow::Result<Outcome> {
    let chain: ChainId = request.chain.parse()?;
    let asset: AssetId = request.asset.parse()?;
    anyhow::ensure!(asset.chain == chain, "asset chain mismatch");
    anyhow::ensure!(
        project.mode == Some(super::view::ProjectMode::Create2),
        "not a deposit project"
    );
    crate::networks::validate_rpc(context.endpoint, context.development)?;
    let http = crate::http::client()?;
    check_chain(&http, context.endpoint, &request.chain).await?;
    let waiting = candidates(project, request);
    if waiting.is_empty() {
        return Ok(Outcome::Problem(Problem::NothingToCollect, Vec::new()));
    }
    if let Some(problem) = check_factory(&http, context.endpoint).await? {
        return Ok(Outcome::Problem(problem, Vec::new()));
    }
    // What is cached may have been collected since: go on until something can be.
    let mut parts = waiting.chunks(MAX_ADDRESSES);
    let mut excluded = Vec::new();
    let mut chosen: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut ranges = BTreeMap::new();
    let mut selected = Vec::new();
    while selected.is_empty()
        && let Some(part) = parts.next()
    {
        for deposit in read(project, &context, &http, &asset, part).await? {
            let left = if !deposit.readable {
                Some(Left::Unreadable)
            } else if deposit.available == BigUint::default() {
                Some(Left::FeeOnly)
            } else if request.exclude.contains(&deposit.index) {
                Some(Left::Excluded)
            } else if !deposit.verdict.overridable {
                Some(Left::Frozen)
            } else if deposit.verdict.level != Level::Clean
                && !request.include.contains(&deposit.index)
            {
                Some(Left::Risk)
            } else {
                None
            };
            if let Some(left) = left {
                excluded.push(deposit.entry(Some(left)));
            } else {
                chosen
                    .entry(deposit.range.from_index)
                    .or_default()
                    .push(deposit.index);
                ranges.insert(deposit.range.from_index, deposit.range.clone());
                selected.push(deposit);
            }
        }
    }
    let more = parts.next().is_some();
    let simulator = Simulator {
        http: &http,
        endpoint: context.endpoint,
        merchant: &project.merchant,
        namespace: parse_word(&project.namespace)?,
        asset: asset.contract().unwrap_or(ZERO_ADDRESS),
    };
    let mut batches = Vec::new();
    let mut failing = Vec::new();
    for (from, indexes) in chosen {
        let range = &ranges[&from];
        for chunk in indexes.chunks(BATCH) {
            let (made, failed) = simulator.simulate(range, chunk.to_vec()).await?;
            batches.extend(made);
            failing.extend(failed);
        }
    }
    batches.retain(|b| b.received > BigUint::default());
    let (failed, selected): (Vec<Deposit>, Vec<Deposit>) = selected
        .into_iter()
        .partition(|d| failing.contains(&d.index));
    excluded.extend(failed.iter().map(|d| d.entry(Some(Left::WouldFail))));
    if batches.is_empty() {
        return Ok(Outcome::Problem(Problem::NothingToCollect, excluded));
    }
    let quote = spending::quote_fee(&http, context.endpoint, context.mode).await?;
    if let Some(cap) = &context.fee_cap
        && quote.max_fee_per_gas > *cap
    {
        let problem = Problem::FeeAboveCap {
            quoted: quote.max_fee_per_gas.to_string(),
            cap: cap.to_string(),
        };
        return Ok(Outcome::Problem(problem, excluded));
    }
    let pricing = Pricing {
        simulator: &simulator,
        project,
        asset: &request.asset,
        quote: &quote,
    };
    let batches = pricing.plan(batches).await?;
    let coin = parse_quantity(
        &rpc(
            &http,
            context.endpoint,
            "eth_getBalance",
            json!([project.merchant, "latest"]),
        )
        .await?,
    )?;
    let all_fees = sum(batches.iter().map(|(_, step)| &step.maximum_fee));
    let least = batches.iter().map(|(_, s)| s.maximum_fee.clone()).min();
    let (paid, unpaid) = pricing.afford(batches, &coin).await?;
    if paid.is_empty() {
        let needed = least.unwrap_or_default();
        let problem = Problem::InsufficientGas {
            missing: (&needed - &coin).to_string(),
            needed: needed.to_string(),
            held: coin.to_string(),
        };
        return Ok(Outcome::Problem(problem, excluded));
    }
    let missing_gas = (!unpaid.is_empty()).then(|| (&all_fees - &coin).to_string());
    let (waiting, selected): (Vec<Deposit>, Vec<Deposit>) = selected
        .into_iter()
        .partition(|d| unpaid.contains(&d.index));
    excluded.extend(waiting.iter().map(|d| d.entry(Some(Left::NoGas))));
    let (batches, steps): (Vec<Batch>, Vec<Step>) = paid.into_iter().unzip();
    // What fails is part of the calculation, so that the difference is explained.
    let counted = || failed.iter().chain(&selected);
    let balance = sum(counted().map(|d| &d.available));
    let fee = counted().fold(BigUint::default(), |fee, d| {
        fee + d.range.terms().fee_of(&d.available)
    });
    let calculated = &balance - &fee;
    let received = sum(batches.iter().map(|b| &b.received));
    let mut differences = Vec::new();
    if received != calculated {
        if !failing.is_empty() {
            differences.push(Difference::AddressesFail);
        }
        if received < sum(batches.iter().map(|b| &b.net)) || failing.is_empty() {
            differences.push(Difference::TokenCharges);
        }
    }
    let included: Vec<Entry> = selected.iter().map(|d| d.entry(None)).collect();
    let mut plan = Plan {
        network: request.chain.clone(),
        asset: request.asset.clone(),
        recipient: project.merchant.clone(),
        amount: received.clone(),
        mode: context.mode,
        max_fee_per_gas: quote.max_fee_per_gas.clone(),
        maximum_fee: BigUint::default(),
        expected_fee: BigUint::default(),
        gas_payers: Vec::new(),
        sources: included
            .iter()
            .map(|e| {
                Ok(Source {
                    path: format!("deposit/{}", e.index),
                    address: e.address.clone(),
                    amount: crate::assets::atomic(&e.amount)?,
                })
            })
            .collect::<anyhow::Result<_>>()?,
        steps,
        skipped: Vec::new(),
    };
    plan.retotal(&quote.expected_fee_per_gas);
    if let Some(budget) = &context.fee_budget
        && plan.maximum_fee > *budget
    {
        let problem = Problem::FeeBudget {
            budget: budget.to_string(),
            needed: plan.maximum_fee.to_string(),
        };
        return Ok(Outcome::Problem(problem, excluded));
    }
    let mut rates: Vec<Rate> = Vec::new();
    for entry in &included {
        if !rates
            .iter()
            .any(|r| r.fee_bps == entry.fee_bps && r.fee_recipient == entry.fee_recipient)
        {
            rates.push(Rate {
                fee_recipient: entry.fee_recipient.clone(),
                fee_bps: entry.fee_bps,
            });
        }
    }
    let payer_unchecked = included.iter().filter(|e| !e.payer_checked).count();
    Ok(Outcome::Preview(
        Box::new(Preview {
            chain: request.chain.clone(),
            asset: request.asset.clone(),
            recipient: project.merchant.clone(),
            rates,
            balance: balance.to_string(),
            fee: fee.to_string(),
            calculated: calculated.to_string(),
            received: received.to_string(),
            differences,
            maximum_gas_fee: plan.maximum_fee.to_string(),
            expected_gas_fee: plan.expected_fee.to_string(),
            included,
            excluded,
            payer_unchecked,
            more,
            missing_gas,
            plan,
        }),
        quote.priority,
    ))
}
