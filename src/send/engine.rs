//! The send session: reads what the account holds, screens it, plans the payment, lets the
//! user change the plan, and hands the confirmed plan to a [`Run`].
use super::found::{Choices, Found};
use super::plan::{
    self, DataFees, GAS_PAD_PERCENT, Holder, Input, Kind, Outcome, Plan, Problem, Skip, Support,
    Want, Worth,
};
use super::run::Run;
use super::settings::Settings;
use super::source::{Candidate, Feed};
use super::view::{self, Filter, View};
use crate::abi::{self, hex_data, normalize_address};
use crate::balance::balance_call;
use crate::capability::{self, Capability};
use crate::data_fee;
use crate::ids::{AssetId, ChainId};
use crate::rpc::{check_chain, parse_quantity, rpc, rpc_many};
use crate::screening::{AddressList, Config, Screener, Subject, Verdict};
use crate::spending::{self, Mode};
use num_bigint::BigUint;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use zeroize::Zeroizing;

/// Gas of a plain coin transfer, when nothing can be estimated.
const TRANSFER_GAS: u32 = 21_000;
/// The largest gas limit a step may be edited to.
const MAX_GAS: u32 = 3_000_000;
/// Payment addresses kept for the coin they hold, to pay gas for the others.
const MAX_HELPERS: usize = 20;

/// What a send session starts from.
pub struct Open {
    /// The RPC endpoint, provider key resolved.
    pub endpoint: String,
    pub chain: ChainId,
    /// The asset to send.
    pub asset: AssetId,
    pub mode: Mode,
    pub development: bool,
    /// The account.
    pub slot: u32,
    /// The account's own addresses, `(path, address)`.
    pub own: Vec<(String, String)>,
    /// The account's payment addresses.
    pub feed: Box<dyn Feed>,
    pub settings: Settings,
    pub list: AddressList,
    /// The coin's price and the asset's price in one currency, as plain decimals. They
    /// only decide what counts as dust.
    pub prices: Option<(String, String)>,
    /// Decimals of the asset, to value it by those prices.
    pub decimals: u8,
}

/// What to send, as a host asks.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// The recipient.
    pub to: String,
    /// Atomic units to send. Left out when sending everything.
    pub amount: Option<String>,
    /// Send everything that can be sent.
    #[serde(default)]
    pub all: bool,
    /// An address (derivation path) to draw on first.
    pub prefer: Option<String>,
}

impl Request {
    /// The recipient and the amount (`None` for everything), if they can be sent.
    fn check(&self, asset: &AssetId) -> anyhow::Result<(String, Option<BigUint>)> {
        let recipient = normalize_address(&self.to)?;
        anyhow::ensure!(recipient != abi::ZERO_ADDRESS, "zero recipient");
        // Tokens sent to their own contract are lost.
        anyhow::ensure!(
            asset.contract() != Some(recipient.as_str()),
            "the recipient is the token"
        );
        let amount = match (&self.amount, self.all) {
            (Some(amount), false) => {
                let amount = crate::assets::atomic(amount)?;
                anyhow::ensure!(amount > BigUint::default(), "positive amount required");
                Some(amount)
            }
            (None, true) => None,
            _ => anyhow::bail!("an amount or everything"),
        };
        Ok((recipient, amount))
    }
}

/// Changes to one step of the plan, where changing it is safe.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepEdit {
    /// A new gas limit. The step is simulated against the chain before it is signed, so a
    /// limit that is too low only fails that step.
    pub gas_limit: Option<u32>,
    /// Another address (derivation path) to pay the gas, for a step someone else pays.
    pub payer_path: Option<String>,
}

/// The answer to a planning request.
pub enum Planned {
    /// A plan to review. `more` is set when sending everything left sources unread.
    Plan { plan: Box<Plan>, more: bool },
    /// Why there is none.
    Problem(Problem),
}

impl Planned {
    /// `{"plan": …, "more": …}` or `{"problem": …}`.
    pub fn to_json(&self) -> anyhow::Result<String> {
        Ok(match self {
            Self::Plan { plan, more } => json!({"plan": plan, "more": more}),
            Self::Problem(problem) => json!({"problem": problem}),
        }
        .to_string())
    }
}

/// A plan made, with what a run of it needs.
struct Draft {
    plan: Plan,
    priority: BigUint,
    expected_fee_per_gas: BigUint,
    capability: Capability,
}

#[derive(Default)]
struct Helpers {
    kept: Vec<Found>,
    /// The ones the feed knows were read.
    loaded: bool,
}

/// A send session.
pub struct Engine {
    http: reqwest::Client,
    /// Provider keys may be inside the endpoint: wiped on drop.
    endpoint: Zeroizing<String>,
    chain: ChainId,
    asset: AssetId,
    mode: Mode,
    development: bool,
    settings: Settings,
    worth: Option<Worth>,
    screener: Screener,
    slot: u32,
    own: Vec<(String, String)>,
    feed: Box<dyn Feed>,
    feed_done: bool,
    /// Consecutive payment addresses that held nothing (feeds that are not sorted).
    empty_run: u32,
    payment_sources: usize,
    found: Vec<Found>,
    /// Payment addresses that hold coin but nothing to send: a customer who paid in the coin
    /// left the gas for the tokens of the others. Never sources, at most [`MAX_HELPERS`].
    helpers: Helpers,
    own_loaded: bool,
    choices: Choices,
    /// The recipient the sources' gas was simulated for, and the sources it covers.
    simulated_for: Option<String>,
    simulated: BTreeSet<String>,
    top_up_gas: Option<u32>,
    capability: Option<Capability>,
    draft: Option<Draft>,
}

fn padded(gas: &Value) -> Option<u32> {
    let gas = parse_quantity(gas).ok()?;
    u32::try_from(gas * GAS_PAD_PERCENT / 100u32).ok()
}

impl Engine {
    /// Prepares a session. Nothing is read beyond the chain's identity and the screening
    /// contracts.
    pub async fn open(open: Open) -> anyhow::Result<Self> {
        open.settings.validate()?;
        crate::networks::validate_rpc(&open.endpoint, open.development)?;
        anyhow::ensure!(open.asset.chain == open.chain, "asset chain mismatch");
        let http = crate::http::client()?;
        check_chain(&http, &open.endpoint, &open.chain.to_string()).await?;
        let screener = Screener::new(
            http.clone(),
            &open.endpoint,
            open.chain,
            &Config::embedded()?,
            open.list,
        )
        .await?;
        let worth = open
            .prices
            .and_then(|(coin, asset)| Worth::new(&coin, &asset, open.decimals));
        Ok(Self {
            http,
            endpoint: Zeroizing::new(open.endpoint),
            chain: open.chain,
            asset: open.asset,
            mode: open.mode,
            development: open.development,
            settings: open.settings,
            worth,
            screener,
            slot: open.slot,
            own: open.own,
            feed: open.feed,
            feed_done: false,
            empty_run: 0,
            payment_sources: 0,
            found: Vec::new(),
            helpers: Helpers::default(),
            own_loaded: false,
            choices: Choices::default(),
            simulated_for: None,
            simulated: BTreeSet::new(),
            top_up_gas: None,
            capability: None,
            draft: None,
        })
    }

    /// The sources read so far.
    pub fn found(&self) -> &[Found] {
        &self.found
    }

    /// The plan being reviewed.
    pub fn plan_ref(&self) -> Option<&Plan> {
        self.draft.as_ref().map(|d| &d.plan)
    }

    /// Drops the plan: anything changed since it was made makes it stale.
    pub fn discard(&mut self) {
        self.draft = None;
    }

    /// Includes (`Some(true)`), excludes (`Some(false)`) or returns to the default
    /// (`None`) one address.
    pub fn choose(&mut self, path: &str, included: Option<bool>) -> anyhow::Result<()> {
        anyhow::ensure!(self.found.iter().any(|f| f.path == path), "unknown address");
        self.choices.set(path, included);
        self.draft = None;
        Ok(())
    }

    /// Includes or excludes every source the filter matches. Returns how many.
    pub fn choose_matching(&mut self, filter: &Filter, included: bool) -> anyhow::Result<usize> {
        let paths = view::matching(&self.found, &self.choices, filter)?;
        for path in &paths {
            self.choices.set(path, Some(included));
        }
        self.draft = None;
        Ok(paths.len())
    }

    /// A page of the sources and the totals.
    pub fn view(&self, filter: &Filter) -> anyhow::Result<View> {
        view::view(&self.found, &self.choices, self.plan_ref(), filter)
    }

    /// Replaces the settings (the host applied an edit). Anything planned is stale.
    pub fn set_settings(&mut self, settings: Settings) {
        self.settings = settings;
        self.draft = None;
    }

    fn native(&self) -> AssetId {
        self.chain.native()
    }

    fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// Native and asset balances of `addresses`, read from the chain.
    async fn read(&self, addresses: &[&str]) -> anyhow::Result<Vec<(BigUint, BigUint)>> {
        let token = self.asset.contract().is_some();
        let native = self.native();
        let mut calls: Vec<(&str, Value)> = Vec::new();
        for address in addresses {
            calls.push(balance_call(&native, address));
            if token {
                calls.push(balance_call(&self.asset, address));
            }
        }
        let width = if token { 2 } else { 1 };
        let answers = rpc_many(&self.http, self.endpoint(), &calls).await?;
        answers
            .chunks(width)
            .map(|chunk| {
                let read = |value: &Option<Value>| {
                    parse_quantity(
                        value
                            .as_ref()
                            .ok_or_else(|| anyhow::anyhow!("balance unavailable"))?,
                    )
                };
                let native = read(&chunk[0])?;
                let balance = if token {
                    read(&chunk[1])?
                } else {
                    native.clone()
                };
                Ok((native, balance))
            })
            .collect()
    }

    /// Screens `sources` (each with its payers) and builds their `Found` entries.
    async fn admit(
        &mut self,
        sources: Vec<(Candidate, BigUint, BigUint, bool)>,
    ) -> anyhow::Result<Vec<Found>> {
        let subjects: Vec<Subject> = sources
            .iter()
            .map(|(candidate, ..)| Subject {
                address: candidate.address.clone(),
                asset: self.asset.clone(),
                payers: candidate.payers.clone(),
            })
            .collect();
        let verdicts: Vec<Verdict> = if subjects.is_empty() {
            Vec::new()
        } else {
            self.screener.screen(&subjects).await?
        };
        anyhow::ensure!(verdicts.len() == sources.len(), "missing verdict");
        Ok(sources
            .into_iter()
            .zip(verdicts)
            .map(|((candidate, native, balance, own), verdict)| Found {
                path: candidate.path,
                address: candidate.address,
                own,
                native,
                balance,
                verdict,
                paid: candidate.paid,
                gas: None,
            })
            .collect())
    }

    /// Reads the account's own addresses: those holding the asset or coin are kept.
    async fn load_own(&mut self) -> anyhow::Result<()> {
        if self.own_loaded {
            return Ok(());
        }
        let own = self.own.clone();
        let addresses: Vec<&str> = own.iter().map(|(_, a)| a.as_str()).collect();
        let mut kept = Vec::new();
        for (chunk, balances) in own.chunks(50).zip(self.read_chunks(&addresses, 50).await?) {
            for ((path, address), (native, balance)) in chunk.iter().zip(balances) {
                if native > BigUint::default() || balance > BigUint::default() {
                    kept.push((
                        Candidate {
                            path: path.clone(),
                            address: address.clone(),
                            payers: Vec::new(),
                            paid: None,
                        },
                        native,
                        balance,
                        true,
                    ));
                }
            }
        }
        let admitted = self.admit(kept).await?;
        self.found.extend(admitted);
        self.own_loaded = true;
        Ok(())
    }

    async fn read_chunks(
        &self,
        addresses: &[&str],
        size: usize,
    ) -> anyhow::Result<Vec<Vec<(BigUint, BigUint)>>> {
        let mut out = Vec::new();
        for chunk in addresses.chunks(size) {
            out.push(self.read(chunk).await?);
        }
        Ok(out)
    }

    /// Reads the balances of everything kept again: whatever was read before may have
    /// moved. Payment addresses that now hold nothing are dropped.
    async fn refresh(&mut self) -> anyhow::Result<()> {
        let addresses: Vec<String> = self.found.iter().map(|f| f.address.clone()).collect();
        let refs: Vec<&str> = addresses.iter().map(String::as_str).collect();
        let balances: Vec<(BigUint, BigUint)> = self
            .read_chunks(&refs, 50)
            .await?
            .into_iter()
            .flatten()
            .collect();
        let mut dropped = 0;
        for (found, (native, balance)) in self.found.iter_mut().zip(balances) {
            found.native = native;
            found.balance = balance;
        }
        self.found.retain(|f| {
            let keep = f.own || f.balance > BigUint::default();
            dropped += usize::from(!keep);
            keep
        });
        self.payment_sources -= dropped;
        let helpers = std::mem::take(&mut self.helpers.kept);
        let addresses: Vec<&str> = helpers.iter().map(|h| h.address.as_str()).collect();
        let balances = self.read_chunks(&addresses, 50).await?;
        self.helpers.kept = helpers
            .into_iter()
            .zip(balances.into_iter().flatten())
            .map(|(helper, (native, _))| Found { native, ..helper })
            .collect();
        self.trim_helpers();
        Ok(())
    }

    /// Keeps the helpers the user chose and those that hold the most coin, and none that is
    /// a source.
    fn trim_helpers(&mut self) {
        let found = &self.found;
        let chosen = self.settings.payers(self.chain, self.slot);
        self.helpers
            .kept
            .retain(|h| h.native > BigUint::default() && !found.iter().any(|f| f.path == h.path));
        self.helpers.kept.sort_by(|a, b| {
            let first = |h: &Found| chosen.contains(&h.path);
            first(b)
                .cmp(&first(a))
                .then_with(|| b.native.cmp(&a.native))
        });
        self.helpers.kept.truncate(MAX_HELPERS.max(chosen.len()));
    }

    /// The addresses that hold coin and may pay gas for others, the most coin first.
    pub async fn payers(&mut self) -> anyhow::Result<Vec<view::Payer>> {
        self.load_own().await?;
        self.load_helpers().await?;
        let mut payers: Vec<&Found> = self
            .found
            .iter()
            .chain(&self.helpers.kept)
            .filter(|f| f.native > BigUint::default() && f.may_pay())
            .collect();
        payers.sort_by(|a, b| b.native.cmp(&a.native));
        Ok(payers.into_iter().map(view::Payer::of).collect())
    }

    /// Screens addresses that hold coin and keeps them as helpers.
    async fn add_helpers(
        &mut self,
        holders: Vec<(Candidate, BigUint, BigUint, bool)>,
    ) -> anyhow::Result<()> {
        let fresh = holders
            .into_iter()
            .filter(|(c, native, ..)| {
                *native > BigUint::default() && !self.helpers.kept.iter().any(|h| h.path == c.path)
            })
            .collect();
        let admitted = self.admit(fresh).await?;
        self.helpers.kept.extend(admitted);
        self.trim_helpers();
        Ok(())
    }

    /// Reads the payment addresses the feed knows to hold coin, once. `false` when that was
    /// done before, or cannot help.
    async fn load_helpers(&mut self) -> anyhow::Result<bool> {
        if self.helpers.loaded || self.asset.contract().is_none() {
            return Ok(false);
        }
        self.helpers.loaded = true;
        let chosen = self.settings.payers(self.chain, self.slot);
        let holders = self.feed.coin_holders(MAX_HELPERS, &chosen)?;
        let addresses: Vec<&str> = holders.iter().map(|c| c.address.as_str()).collect();
        let balances = self.read_chunks(&addresses, 50).await?;
        let holders = holders
            .into_iter()
            .zip(balances.into_iter().flatten())
            .map(|(candidate, (native, balance))| (candidate, native, balance, false))
            .collect();
        self.add_helpers(holders).await?;
        Ok(!self.helpers.kept.is_empty())
    }

    /// Whether the sources read so far are enough for `want`.
    fn enough(&self, want: Want<'_>) -> bool {
        if self.feed_done || self.payment_sources >= self.capped() {
            return true;
        }
        match want {
            Want::Max => false,
            Want::Amount(amount) => {
                self.feed.largest_first()
                    && self
                        .found
                        .iter()
                        .filter(|f| self.choices.check(f).is_ok())
                        .fold(BigUint::default(), |sum, f| sum + &f.balance)
                        >= *amount
            }
        }
    }

    fn capped(&self) -> usize {
        self.settings.max_sources as usize
    }

    /// Reads the next page of payment addresses. `false` when there is nothing more to read.
    async fn pull(&mut self) -> anyhow::Result<bool> {
        if self.feed_done || self.payment_sources >= self.capped() {
            return Ok(false);
        }
        let page = self.feed.next(self.settings.scan_batch as usize).await?;
        if page.is_empty() {
            self.feed_done = true;
            return Ok(false);
        }
        let page: Vec<Candidate> = page
            .into_iter()
            .filter(|c| !self.found.iter().any(|f| f.path == c.path))
            .filter(|c| !self.own.iter().any(|(path, _)| *path == c.path))
            .collect();
        let addresses: Vec<&str> = page.iter().map(|c| c.address.as_str()).collect();
        let balances = if addresses.is_empty() {
            Vec::new()
        } else {
            self.read(&addresses).await?
        };
        let minimum = self.settings.minimum(&self.asset)?;
        let sorted = self.feed.largest_first();
        let token = self.asset.contract().is_some();
        let mut kept = Vec::new();
        let mut helpers = Vec::new();
        for (candidate, (native, balance)) in page.into_iter().zip(balances) {
            let used = native > BigUint::default() || balance > BigUint::default();
            self.empty_run = if used { 0 } else { self.empty_run + 1 };
            if balance > BigUint::default() && balance >= minimum {
                kept.push((candidate, native, balance, false));
            } else if token && native > BigUint::default() {
                helpers.push((candidate, native, balance, false));
            }
            if !sorted && self.empty_run >= self.settings.gap_limit {
                // Addresses after the gap are not read: they were never going to matter.
                self.feed_done = true;
                break;
            }
        }
        self.payment_sources += kept.len();
        let admitted = self.admit(kept).await?;
        self.found.extend(admitted);
        // Only the largest could be kept: the others are not worth screening.
        helpers.sort_by(|a, b| b.1.cmp(&a.1));
        helpers.truncate(MAX_HELPERS);
        self.add_helpers(helpers).await?;
        Ok(true)
    }

    /// Simulates every usable source's transfer to `recipient`, once each.
    async fn simulate(&mut self, recipient: &str) -> anyhow::Result<()> {
        if self.simulated_for.as_deref() != Some(recipient) {
            self.simulated_for = Some(recipient.to_string());
            self.simulated.clear();
            for found in &mut self.found {
                found.gas = None;
            }
        }
        let fresh: Vec<usize> = (0..self.found.len())
            .filter(|i| {
                let f = &self.found[*i];
                f.balance > BigUint::default()
                    && self.choices.check(f).is_ok()
                    && !self.simulated.contains(&f.path)
            })
            .collect();
        if fresh.is_empty() {
            return Ok(());
        }
        if let Some(contract) = self.asset.contract() {
            {
                let mut calls: Vec<(&str, Value)> = Vec::new();
                for i in &fresh {
                    let f = &self.found[*i];
                    calls.push((
                        "eth_estimateGas",
                        json!([{"from": f.address, "to": contract, "value": "0x0",
                                "data": hex_data(&abi::transfer(recipient, &f.balance)?)}, "latest"]),
                    ));
                }
                let answers = rpc_many(&self.http, self.endpoint(), &calls).await?;
                for (i, answer) in fresh.into_iter().zip(answers) {
                    self.found[i].gas = answer.as_ref().and_then(padded);
                    let path = self.found[i].path.clone();
                    self.simulated.insert(path);
                }
            }
        } else {
            {
                // One estimate serves every source: a coin transfer to the recipient costs
                // the same from any address (more than 21000 only for a contract recipient).
                let gas = self
                    .coin_gas(&self.found[fresh[0]].address, recipient)
                    .await?;
                for i in fresh {
                    self.found[i].gas = Some(gas);
                    let path = self.found[i].path.clone();
                    self.simulated.insert(path);
                }
            }
        }
        Ok(())
    }

    /// Gas of a plain coin transfer to one of the sources, for top-ups. More than 21000 on
    /// networks that count more than the transfer in it (Arbitrum).
    async fn top_up_gas(&mut self) -> anyhow::Result<u32> {
        if let Some(gas) = self.top_up_gas {
            return Ok(gas);
        }
        if self.asset.contract().is_none() {
            return Ok(TRANSFER_GAS);
        }
        let from = self
            .found
            .iter()
            .chain(&self.helpers.kept)
            .filter(|f| f.native > BigUint::default())
            .max_by(|a, b| a.native.cmp(&b.native));
        let target = self.found.iter().find(|f| f.balance > BigUint::default());
        let (Some(from), Some(target)) = (from, target) else {
            // Nothing to top up, or nobody to do it, among the sources read so far.
            return Ok(TRANSFER_GAS);
        };
        let gas = self.coin_gas(&from.address, &target.address).await?;
        self.top_up_gas = Some(gas);
        Ok(gas)
    }

    /// Gas limit of a transfer of the coin.
    async fn coin_gas(&self, from: &str, to: &str) -> anyhow::Result<u32> {
        let params = json!([{"from": from, "to": to, "value": "0x1"}, "latest"]);
        match rpc(&self.http, self.endpoint(), "eth_estimateGas", params).await {
            Ok(answer) => Ok(padded(&answer).unwrap_or(TRANSFER_GAS).max(TRANSFER_GAS)),
            Err(error) if error.is::<crate::rpc::Rejected>() => Ok(TRANSFER_GAS),
            Err(error) => Err(error),
        }
    }

    /// What the transactions a plan may hold pay for their data, by the size of their calls.
    async fn data_fees(&self) -> anyhow::Result<DataFees> {
        let words = |count: usize| 4 + 32 * count;
        // `transfer`, `transferWithAuthorization`, `permit` and `transferFrom`.
        let sizes = [0, words(2), words(9), words(7), words(3)];
        let fees = data_fee::quote(&self.http, self.endpoint(), &sizes).await?;
        let [coin, transfer, authorization, permit, transfer_from] =
            <[BigUint; 5]>::try_from(fees).map_err(|_| anyhow::anyhow!("missing data fee"))?;
        Ok(DataFees {
            coin,
            transfer,
            authorization,
            permit,
            transfer_from,
        })
    }

    /// The holders the planner works from.
    fn holders(&self) -> Vec<Holder> {
        let token = self.asset.contract().is_some();
        let helpers = self.helpers.kept.iter().map(|h| Holder {
            path: h.path.clone(),
            address: h.address.clone(),
            balance: BigUint::default(),
            native: h.native.clone(),
            gas: TRANSFER_GAS,
            source: Err(Skip::BelowMinimum),
            payer: h.may_pay(),
        });
        self.found
            .iter()
            .map(|f| {
                let source = self.choices.check(f).and_then(|()| {
                    if self.simulated.contains(&f.path) && f.gas.is_none() {
                        Err(Skip::WouldRevert)
                    } else {
                        Ok(())
                    }
                });
                Holder {
                    path: f.path.clone(),
                    address: f.address.clone(),
                    balance: f.balance.clone(),
                    native: f.native.clone(),
                    gas: f.gas.unwrap_or(if token { 100_000 } else { TRANSFER_GAS }),
                    source,
                    payer: f.may_pay(),
                }
            })
            .chain(helpers)
            .collect()
    }

    /// Plans the payment. Reads as many payment addresses as the amount needs (all, for
    /// everything), screens and simulates them, and builds the plan. Nothing is signed.
    pub async fn plan(&mut self, request: &Request) -> anyhow::Result<Planned> {
        self.draft = None;
        let (recipient, amount) = request.check(&self.asset)?;
        let want = amount.as_ref().map_or(Want::Max, Want::Amount);
        check_chain(&self.http, self.endpoint(), &self.chain.to_string()).await?;
        let quote = spending::quote_fee(&self.http, self.endpoint(), self.mode).await?;
        if let Some(cap) = self.settings.fee_cap()?
            && quote.max_fee_per_gas > cap
        {
            return Ok(Planned::Problem(Problem::FeeAboveCap {
                quoted: quote.max_fee_per_gas,
                cap,
            }));
        }
        if self.own_loaded {
            self.refresh().await?;
        } else {
            self.load_own().await?;
        }
        if let Some(prefer) = &request.prefer {
            anyhow::ensure!(
                self.own.iter().any(|(path, _)| path == prefer)
                    || self.found.iter().any(|f| f.path == *prefer),
                "unknown preferred path"
            );
        }
        let data_fees = self.data_fees().await?;
        let network = self.chain.to_string();
        let asset_id = self.asset.to_string();
        let payers = self.settings.payers(self.chain, self.slot);
        let worth = self.worth.clone();
        let budget = self.settings.fee_budget()?;
        loop {
            while !self.enough(want) && self.pull().await? {}
            self.simulate(&recipient).await?;
            let top_up_gas = self.top_up_gas().await?;
            let holders = self.holders();
            let mut input = Input {
                network: &network,
                asset: &asset_id,
                recipient: &recipient,
                want,
                native_asset: self.asset.contract().is_none(),
                holders: &holders,
                prefer: request.prefer.as_deref(),
                payers: &payers,
                gas_help: self.settings.gas_help,
                mode: self.mode,
                max_fee_per_gas: &quote.max_fee_per_gas,
                expected_fee_per_gas: &quote.expected_fee_per_gas,
                top_up_gas,
                data_fees: &data_fees,
                support: Support::default(),
                fee_budget: budget.as_ref(),
                max_fee_percent: self.settings.max_fee_percent,
                worth: worth.as_ref(),
            };
            let mut capability = Capability::default();
            if plan::uses_support(&input) {
                capability = self.detect(&holders).await?;
                input.support = Support {
                    authorization: capability.authorization,
                    permit: capability.permit,
                };
            }
            let outcome = plan::build(&input);
            // The account's own addresses pay first. When they cannot pay for everything, the
            // payment addresses that hold coin do.
            if self.settings.gas_help && outcome.lacks_gas(want) && self.load_helpers().await? {
                continue;
            }
            match outcome {
                Outcome::Plan(plan) => {
                    let more = request.all && !self.feed_done;
                    self.draft = Some(Draft {
                        plan: (*plan).clone(),
                        priority: quote.priority,
                        expected_fee_per_gas: quote.expected_fee_per_gas,
                        capability,
                    });
                    return Ok(Planned::Plan { plan, more });
                }
                Outcome::Problem(
                    problem @ (Problem::InsufficientFunds { .. }
                    | Problem::NoGasPayer { .. }
                    | Problem::NotWorthFee { .. }),
                ) => {
                    // More sources may still cover it.
                    if !self.pull().await? {
                        return Ok(Planned::Problem(problem));
                    }
                }
                Outcome::Problem(problem) => return Ok(Planned::Problem(problem)),
            }
        }
    }

    /// What the token supports, probed once per session.
    async fn detect(&mut self, holders: &[Holder]) -> anyhow::Result<Capability> {
        if let Some(known) = &self.capability {
            return Ok(known.clone());
        }
        let contract = self
            .asset
            .contract()
            .ok_or_else(|| anyhow::anyhow!("not a token"))?;
        let probe = holders
            .first()
            .map(|h| h.address.clone())
            .ok_or_else(|| anyhow::anyhow!("no addresses"))?;
        let found = capability::detect(
            &self.http,
            self.endpoint(),
            &BigUint::from(self.chain.number()),
            contract,
            &probe,
        )
        .await;
        self.capability = Some(found.clone());
        Ok(found)
    }

    /// Changes one step of the plan and totals it again. The plan must be confirmed again.
    pub fn edit_step(&mut self, index: usize, edit: &StepEdit) -> anyhow::Result<()> {
        let draft = self
            .draft
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("missing review"))?;
        let plan = self.edited(draft, index, edit)?;
        if let Some(draft) = &mut self.draft {
            draft.plan = plan;
        }
        Ok(())
    }

    fn edited(&self, draft: &Draft, index: usize, edit: &StepEdit) -> anyhow::Result<Plan> {
        let mut plan = draft.plan.clone();
        anyhow::ensure!(index < plan.steps.len(), "unknown step");
        if let Some(gas) = edit.gas_limit {
            anyhow::ensure!(
                (TRANSFER_GAS..=MAX_GAS).contains(&gas),
                "gas limit out of range"
            );
            let step = &mut plan.steps[index];
            step.gas_limit = BigUint::from(gas);
            step.maximum_fee = &step.gas_limit * &plan.max_fee_per_gas + &step.data_fee;
            // The chain's simulation no longer covers this limit.
            step.simulated = false;
        }
        if let Some(path) = &edit.payer_path {
            let payer = self
                .found
                .iter()
                .chain(&self.helpers.kept)
                .find(|f| f.path == *path && f.may_pay())
                .ok_or_else(|| anyhow::anyhow!("unknown gas payer"))?;
            let step = &plan.steps[index];
            anyhow::ensure!(
                matches!(step.kind, Kind::TopUp | Kind::Authorization | Kind::Permit)
                    && step.owner != payer.address
                    || step.kind == Kind::TopUp,
                "this step pays its own gas"
            );
            anyhow::ensure!(
                !(step.kind == Kind::TopUp && step.to == payer.address),
                "a top-up cannot come from its own address"
            );
            // A permit and the transfer that spends it are paid by the same address.
            let group: Vec<usize> = std::iter::once(index)
                .chain((0..plan.steps.len()).filter(|j| {
                    plan.steps[*j].kind == Kind::TransferFrom && plan.steps[*j].after == [index]
                }))
                .collect();
            for j in group {
                let step = &mut plan.steps[j];
                step.payer_path.clone_from(&payer.path);
                step.payer.clone_from(&payer.address);
                if step.kind == Kind::TopUp {
                    step.owner_path.clone_from(&payer.path);
                    step.owner.clone_from(&payer.address);
                }
            }
        }
        plan.retotal(&draft.expected_fee_per_gas);
        // Every payer must still be able to afford what it signs.
        let pays_now = |s: &&plan::Step| s.after.is_empty() || s.payer != s.owner;
        for payer in plan.steps.iter().map(|s| &s.payer).collect::<BTreeSet<_>>() {
            let owed = plan
                .steps
                .iter()
                .filter(pays_now)
                .filter(|s| s.payer == *payer)
                .fold(BigUint::default(), |sum, s| {
                    sum + &s.maximum_fee
                        + if s.kind == Kind::TopUp {
                            s.amount.clone()
                        } else {
                            BigUint::default()
                        }
                });
            let held = self
                .found
                .iter()
                .chain(&self.helpers.kept)
                .find(|f| f.address == *payer)
                .map_or_default(|f| f.native.clone());
            anyhow::ensure!(held >= owed, "that address cannot afford the gas");
        }
        if let Some(budget) = self.settings.fee_budget()? {
            anyhow::ensure!(plan.maximum_fee <= budget, "above the fee budget");
        }
        Ok(plan)
    }

    /// Starts the run of the plan the user reviewed and confirmed.
    pub fn start(&self) -> anyhow::Result<Run> {
        let draft = self
            .draft
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("missing review"))?;
        Run::new(
            draft.plan.clone(),
            draft.priority.clone(),
            Some(draft.capability.clone()),
            self.endpoint(),
            self.development,
            self.settings.run_batch,
        )
    }
}

#[cfg(test)]
mod tests;
