//! Carrying a plan out: signing and broadcasting its steps in bounded rounds and following
//! their receipts.
//!
//! Safe to interrupt. A round signs its transactions first, hands the whole state to the
//! [`Journal`] (the host stores it), and only then broadcasts. A transaction in the journal
//! is never signed again: after an interruption the run is resumed from the journal, asks
//! the chain what became of every signed transaction, and rebroadcasts exactly the same
//! bytes (same nonce, same hash) of those still unmined. A step the journal has not signed
//! cannot have been sent. So no step is ever paid twice.
//!
//! One answer of a node settles nothing against a step. Public endpoints spread requests over
//! nodes that are some blocks apart: one says the nonce is used, the next does not have the
//! receipt yet, a third has not seen the top-up a transfer needs. A step fails only when the
//! answers speak against it in [`PATIENCE`] rounds. Calling a paid transfer failed would make
//! the user pay again.
//!
//! Every step is simulated by the chain right before it is signed, so a transfer that
//! would fail (a frozen address, a paused token, a balance that moved) is never paid for.
//! The index and the planning stage are never trusted for what is signed: the simulation
//! runs against the chain as it is now.
use super::plan::{Kind, Plan, Step};
use crate::abi::{self, hex_data, hex_quantity};
use crate::capability::{self, Capability};
use crate::derivation::KeyChain;
use crate::ids::AssetId;
use crate::rpc::{Rejected, parse_quantity, rpc, rpc_many};
use crate::send::dec;
use crate::spending::{EvmSigner, Tx, WalletSigner, send_raw, sign_transaction, transaction_hash};
use crate::{eip712, rpc as node};
use anyhow::Context;
use num_bigint::BigUint;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::time::{SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

/// A plan older than this must be made again: its fee quote is stale.
const PLAN_LIFETIME: u64 = 6 * 60 * 60;
/// How long a signed permit or authorization stays valid.
const SIGNATURE_LIFETIME: u64 = 15 * 60;
/// The most steps a journal may hold: far more than any plan makes.
const MAX_STEPS: usize = 4_000;
/// The largest gas limit a step may carry.
const MAX_GAS: u32 = 3_000_000;
/// The most addresses one sweep step may name.
const MAX_SWEEP_ADDRESSES: usize = 64;
/// Rounds in which the node must speak against a step before it fails. Hosts leave about two
/// seconds between rounds, so this outlasts a node that is some blocks behind.
const PATIENCE: u32 = 5;
/// After this many rounds what is still not mined is sent again: nodes forget transactions.
const REBROADCAST_ROUNDS: u32 = 15;
/// The journal's format.
const VERSION: u32 = 2;

/// Where the host keeps the state of a run, so that it can be resumed.
pub trait Journal: Send + Sync {
    /// Stores the state. `false` when it could not be stored: the round then stops before
    /// anything is broadcast.
    fn record(&self, state_json: &str) -> bool;
}

/// A signed transaction, kept so that it can be rebroadcast unchanged.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signed {
    /// Its transaction hash.
    pub hash: String,
    /// The payer's nonce it uses.
    pub nonce: u64,
    /// The raw transaction, `0x` hex.
    pub raw: String,
}

/// A transaction the chain has.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mined {
    pub hash: String,
    /// The payer's nonce it used.
    pub nonce: u64,
}

/// Why a step failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// The chain's simulation says its call would fail. Nothing was signed.
    WouldFail,
    /// The merchant would now receive less than was reviewed. Nothing was signed.
    PaysLess,
    /// The payer has too little coin for the fee. Nothing was signed.
    NoCoin,
    /// The node does not take the transaction.
    Refused,
    /// Another transaction used its nonce.
    Replaced,
    /// It was mined and failed.
    Reverted,
}

/// A step that failed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Failure {
    pub reason: Reason,
    /// Its transaction, if one was signed.
    pub hash: Option<String>,
}

/// Where a step stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "detail", rename_all = "snake_case")]
pub enum State {
    /// Not signed yet.
    Waiting,
    /// Signed and journaled; broadcast, not mined.
    Signed(Signed),
    /// Mined successfully.
    Confirmed(Mined),
    Failed(Failure),
    /// Not attempted because a step it depends on failed.
    Skipped,
}

/// What is stored between runs.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u32,
    plan: Plan,
    #[serde(with = "dec")]
    priority: BigUint,
    /// Unix time the plan was made.
    created: u64,
    states: Vec<State>,
}

/// One step as a host shows it.
#[derive(Clone, Debug, Serialize)]
pub struct StepProgress {
    /// `waiting`, `sent`, `confirmed`, `failed` or `skipped`.
    pub state: &'static str,
    /// The hash of its transaction, once one is signed.
    pub hash: Option<String>,
    /// The payer's nonce the transaction uses.
    pub nonce: Option<u64>,
    /// Why it failed.
    pub reason: Option<Reason>,
}

impl From<&State> for StepProgress {
    fn from(state: &State) -> Self {
        let (state, hash, nonce, reason) = match state {
            State::Waiting => ("waiting", None, None, None),
            State::Signed(s) => ("sent", Some(&s.hash), Some(s.nonce), None),
            State::Confirmed(m) => ("confirmed", Some(&m.hash), Some(m.nonce), None),
            State::Failed(f) => ("failed", f.hash.as_ref(), None, Some(f.reason)),
            State::Skipped => ("skipped", None, None, None),
        };
        Self {
            state,
            hash: hash.cloned(),
            nonce,
            reason,
        }
    }
}

/// The standing of the run, for progress display.
#[derive(Clone, Debug, Serialize)]
pub struct Progress {
    /// Steps in the plan.
    pub total: usize,
    /// Not signed yet.
    pub waiting: usize,
    /// Broadcast, not mined.
    pub sent: usize,
    /// Mined successfully.
    pub confirmed: usize,
    /// Failed or skipped.
    pub failed: usize,
    /// Nothing more will happen.
    pub finished: bool,
    /// Transfers to the recipient mined successfully.
    pub transfers_done: usize,
    /// Transfers to the recipient in the plan.
    pub transfers: usize,
    /// Every step's standing, in plan order.
    pub steps: Vec<StepProgress>,
}

fn is_transfer(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Transfer | Kind::Authorization | Kind::TransferFrom | Kind::Sweep
    )
}

fn unix_now() -> anyhow::Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

/// The key of `path`, accepted only if it belongs to the address the plan shows.
fn signer(keys: &KeyChain, path: &str, address: &str) -> anyhow::Result<EvmSigner> {
    let key = keys.private_key(path)?;
    let signer = EvmSigner::from_private_key(&key[..])?;
    anyhow::ensure!(signer.address() == address, "signing path mismatch");
    Ok(signer)
}

/// Checks a plan read from storage as strictly as one just made: whatever the file says,
/// what moves is what the plan shows, and only to its recipient.
fn check(plan: &Plan) -> anyhow::Result<()> {
    let chain: crate::ids::ChainId = plan.network.parse()?;
    let asset: AssetId = plan.asset.parse()?;
    anyhow::ensure!(asset.chain == chain, "asset chain mismatch");
    anyhow::ensure!(
        abi::normalize_address(&plan.recipient)? == plan.recipient
            && plan.recipient != abi::ZERO_ADDRESS,
        "invalid recipient"
    );
    anyhow::ensure!(
        !plan.steps.is_empty() && plan.steps.len() <= MAX_STEPS,
        "invalid steps"
    );
    let mut moved = BigUint::default();
    for (index, step) in plan.steps.iter().enumerate() {
        anyhow::ensure!(
            [&step.payer, &step.owner, &step.to]
                .iter()
                .all(|a| abi::normalize_address(a).is_ok_and(|n| n == **a))
                && step.after.iter().all(|d| *d < index)
                && step.gas_limit <= BigUint::from(max_gas(step.kind))
                && step.maximum_fee == &step.gas_limit * &plan.max_fee_per_gas + &step.data_fee,
            "invalid step"
        );
        anyhow::ensure!(
            (step.kind == Kind::Sweep) == step.sweep.is_some(),
            "invalid step"
        );
        if is_transfer(step.kind) {
            if step.kind == Kind::Sweep {
                check_sweep(plan, step)?;
            } else {
                anyhow::ensure!(step.to == plan.recipient, "step does not pay the recipient");
            }
            moved += &step.amount;
        }
        if step.kind == Kind::TopUp {
            // A top-up pays exactly the gas of the transfer that waits for it.
            anyhow::ensure!(
                plan.steps.iter().any(|t| {
                    t.kind == Kind::Transfer
                        && t.after == [index]
                        && t.owner == step.to
                        && step.amount <= t.maximum_fee
                }),
                "a top-up pays no transfer"
            );
        }
    }
    anyhow::ensure!(moved == plan.amount, "steps do not add up to the amount");
    Ok(())
}

fn max_gas(kind: Kind) -> u32 {
    if kind == Kind::Sweep {
        crate::payments::sweep::MAX_SWEEP_GAS
    } else {
        MAX_GAS
    }
}

/// A sweep pays the merchant named in its terms, who signs it, through a factory the
/// wallet knows.
fn check_sweep(plan: &Plan, step: &Step) -> anyhow::Result<()> {
    let sweep = step.sweep.as_ref().context("not a sweep")?;
    let asset: AssetId = plan.asset.parse()?;
    crate::payments::parse_word(&sweep.namespace)?;
    crate::create2::Terms {
        merchant: plan.recipient.clone(),
        fee_recipient: sweep.fee_recipient.clone(),
        fee_bps: sweep.fee_bps,
    }
    .validate()?;
    anyhow::ensure!(
        step.to == crate::create2::DEPLOYED_FACTORY
            && step.payer == plan.recipient
            && step.owner == plan.recipient
            && sweep.asset == asset.contract().unwrap_or(abi::ZERO_ADDRESS)
            && (1..=MAX_SWEEP_ADDRESSES).contains(&sweep.indexes.len())
            && sweep
                .indexes
                .iter()
                .all(|i| *i < crate::derivation::HARDENED),
        "invalid sweep"
    );
    Ok(())
}

/// The calldata of a sweep step.
fn sweep_data(merchant: &str, step: &Step) -> anyhow::Result<Vec<u8>> {
    let sweep = step.sweep.as_ref().context("not a sweep")?;
    crate::create2::sweep_call(
        &crate::create2::Terms {
            merchant: merchant.to_string(),
            fee_recipient: sweep.fee_recipient.clone(),
            fee_bps: sweep.fee_bps,
        },
        &crate::payments::parse_word(&sweep.namespace)?,
        &sweep.asset,
        &sweep.indexes,
    )
}

/// A plan being carried out.
pub struct Run {
    plan: Plan,
    endpoint: Zeroizing<String>,
    development: bool,
    chain_id: BigUint,
    priority: BigUint,
    created: u64,
    batch: usize,
    states: Vec<State>,
    /// `None` until a signature call needs it (a resumed run probes the token then).
    capability: Option<Capability>,
    /// The next round sends what is signed and not mined again: the run was resumed, or a
    /// broadcast was cut off.
    rebroadcast: bool,
    /// Signed steps whose transaction the node refused last time.
    refused: BTreeSet<usize>,
    /// In how many rounds the node spoke against a step.
    doubts: HashMap<usize, u32>,
    /// The next nonce of each payer, as far as mined transactions show it. A node that is
    /// behind may answer with a lower one.
    mined: HashMap<String, u64>,
    rounds: u32,
}

impl Run {
    /// Starts a run of a reviewed plan. `batch` is how many transactions one round signs.
    pub(crate) fn new(
        plan: Plan,
        priority: BigUint,
        capability: Option<Capability>,
        endpoint: &str,
        development: bool,
        batch: u32,
    ) -> anyhow::Result<Self> {
        check(&plan)?;
        let chain: crate::ids::ChainId = plan.network.parse()?;
        Ok(Self {
            states: vec![State::Waiting; plan.steps.len()],
            plan,
            endpoint: Zeroizing::new(endpoint.to_string()),
            development,
            chain_id: BigUint::from(chain.number()),
            priority,
            created: unix_now()?,
            batch: usize::try_from(batch)?.max(1),
            capability,
            rebroadcast: false,
            refused: BTreeSet::new(),
            doubts: HashMap::new(),
            mined: HashMap::new(),
            rounds: 0,
        })
    }

    /// Takes a run up again from what the journal stored.
    pub fn resume(
        state_json: &str,
        endpoint: &str,
        development: bool,
        batch: u32,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(state_json.len() <= 16 << 20, "journal too large");
        let saved: Saved = serde_json::from_str(state_json)?;
        anyhow::ensure!(saved.version == VERSION, "unknown journal version");
        anyhow::ensure!(
            saved.states.len() == saved.plan.steps.len(),
            "invalid states"
        );
        for (state, step) in saved.states.iter().zip(&saved.plan.steps) {
            if let State::Signed(signed) = state {
                let raw = hex::decode(signed.raw.trim_start_matches("0x"))?;
                anyhow::ensure!(
                    raw.len() <= 8192
                        && transaction_hash(&raw) == signed.hash
                        && step
                            .after
                            .iter()
                            .all(|d| { matches!(saved.states.get(*d), Some(State::Confirmed(_))) }),
                    "invalid signed step"
                );
            }
        }
        let mut run = Self::new(
            saved.plan,
            saved.priority,
            None,
            endpoint,
            development,
            batch,
        )?;
        run.created = saved.created;
        run.rebroadcast = true;
        for (index, state) in saved.states.iter().enumerate() {
            if let State::Confirmed(mined) = state {
                let payer = run.plan.steps[index].payer.clone();
                run.note_mined(&payer, mined.nonce.saturating_add(1));
            }
        }
        run.states = saved.states;
        Ok(run)
    }

    /// The plan being run.
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// What the journal stores.
    pub fn saved(&self) -> anyhow::Result<String> {
        Ok(serde_json::to_string(&json!({
            "version": VERSION,
            "plan": self.plan,
            "priority": self.priority.to_string(),
            "created": self.created,
            "states": self.states,
        }))?)
    }

    /// The standing of the run.
    pub fn progress(&self) -> Progress {
        let count = |f: fn(&State) -> bool| self.states.iter().filter(|s| f(s)).count();
        let waiting = count(|s| *s == State::Waiting);
        let sent = count(|s| matches!(s, State::Signed(_)));
        let done =
            |kind: Kind, state: &State| is_transfer(kind) && matches!(state, State::Confirmed(_));
        Progress {
            total: self.states.len(),
            waiting,
            sent,
            confirmed: count(|s| matches!(s, State::Confirmed(_))),
            failed: count(|s| matches!(s, State::Failed(_) | State::Skipped)),
            finished: waiting == 0 && sent == 0,
            transfers_done: self
                .plan
                .steps
                .iter()
                .zip(&self.states)
                .filter(|(step, state)| done(step.kind, state))
                .count(),
            transfers: self
                .plan
                .steps
                .iter()
                .filter(|s| is_transfer(s.kind))
                .count(),
            steps: self.states.iter().map(StepProgress::from).collect(),
        }
    }

    /// One round: follows what was sent, then signs up to a batch of the steps that are
    /// ready, journals them, and broadcasts them. Call again until the run is finished,
    /// about every two seconds: a node gets some rounds to catch up before a step fails.
    pub async fn advance(
        &mut self,
        keys: &KeyChain,
        journal: &dyn Journal,
    ) -> anyhow::Result<Progress> {
        crate::networks::validate_rpc(&self.endpoint, self.development)?;
        let http = crate::http::client()?;
        node::check_chain(&http, &self.endpoint, &self.plan.network).await?;
        self.follow(&http).await?;
        let ready = self.ready();
        if !ready.is_empty() {
            anyhow::ensure!(
                unix_now()?.saturating_sub(self.created) < PLAN_LIFETIME,
                "the plan is too old; make a new one"
            );
            let before = self.states.clone();
            let signed = self.sign(&http, keys, &ready).await?;
            if !journal.record(&self.saved()?) {
                // Nothing was broadcast, so nothing is owed: sign again next time.
                self.states = before;
                anyhow::bail!("the journal could not be written");
            }
            for index in signed {
                self.send(&http, index).await?;
            }
        }
        // Best effort: the signed steps are already stored.
        let _ = journal.record(&self.saved()?);
        Ok(self.progress())
    }

    /// Reads the chain's answer on every signed transaction.
    async fn follow(&mut self, http: &reqwest::Client) -> anyhow::Result<()> {
        let signed: Vec<(usize, Signed)> = self
            .states
            .iter()
            .enumerate()
            .filter_map(|(i, s)| match s {
                State::Signed(signed) => Some((i, signed.clone())),
                _ => None,
            })
            .collect();
        if signed.is_empty() {
            return Ok(());
        }
        // The nonce count is read before the receipts: a nonce that was already used when
        // the count was read, by a transaction that has no receipt afterwards, was used by
        // another transaction than ours.
        let payers: Vec<String> = signed
            .iter()
            .map(|(i, _)| self.plan.steps[*i].payer.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let counts: Vec<(&str, Value)> = payers
            .iter()
            .map(|p| ("eth_getTransactionCount", json!([p, "latest"])))
            .collect();
        let counted: HashMap<String, BigUint> = payers
            .iter()
            .cloned()
            .zip(rpc_many(http, &self.endpoint, &counts).await?)
            .filter_map(|(payer, count)| Some((payer, parse_quantity(count.as_ref()?).ok()?)))
            .collect();
        for (payer, count) in &counted {
            self.note_mined(payer, u64::try_from(count.clone())?);
        }
        let calls: Vec<(&str, Value)> = signed
            .iter()
            .map(|(_, s)| ("eth_getTransactionReceipt", json!([s.hash])))
            .collect();
        let receipts = rpc_many(http, &self.endpoint, &calls).await?;
        self.rounds += 1;
        let again =
            std::mem::take(&mut self.rebroadcast) || self.rounds.is_multiple_of(REBROADCAST_ROUNDS);
        let mut unmined = Vec::new();
        for ((index, signed), receipt) in signed.into_iter().zip(receipts) {
            let payer = self.plan.steps[index].payer.clone();
            if let Some(receipt) = receipt {
                self.note_mined(&payer, signed.nonce + 1);
                if receipt["status"] == "0x1" {
                    let mined = Mined {
                        hash: signed.hash,
                        nonce: signed.nonce,
                    };
                    self.settle(index, State::Confirmed(mined));
                } else {
                    self.fail(index, Reason::Reverted, Some(signed.hash));
                }
                continue;
            }
            let used = counted
                .get(&payer)
                .is_some_and(|count| *count > BigUint::from(signed.nonce));
            if used {
                // Our own transaction may have used it, on a node that has the receipt.
                if self.doubted(index)
                    && self.look_up(http, &signed.hash).await?["blockNumber"].is_null()
                {
                    self.fail(index, Reason::Replaced, Some(signed.hash));
                }
            } else if again || self.refused.contains(&index) {
                unmined.push(index);
            }
        }
        for index in unmined {
            self.send(http, index).await?;
        }
        Ok(())
    }

    /// The payer's nonces below `next` are used.
    fn note_mined(&mut self, payer: &str, next: u64) {
        let known = self.mined.entry(payer.to_string()).or_default();
        *known = (*known).max(next);
    }

    /// Counts a round that spoke against a step. `true` once it was enough of them.
    fn doubted(&mut self, index: usize) -> bool {
        let rounds = self.doubts.entry(index).or_default();
        *rounds += 1;
        *rounds >= PATIENCE
    }

    fn settle(&mut self, index: usize, state: State) {
        self.doubts.remove(&index);
        self.refused.remove(&index);
        self.states[index] = state;
    }

    fn fail(&mut self, index: usize, reason: Reason, hash: Option<String>) {
        self.settle(index, State::Failed(Failure { reason, hash }));
    }

    /// Fails a step that is not signed yet, once the node spoke against it often enough.
    /// Until then it waits for the next round.
    fn doubt_waiting(&mut self, index: usize, reason: Reason) {
        if self.doubted(index) {
            self.fail(index, reason, None);
        }
    }

    /// The node's record of a transaction, mined or not; null when it has none.
    async fn look_up(&self, http: &reqwest::Client, hash: &str) -> anyhow::Result<Value> {
        let method = "eth_getTransactionByHash";
        match rpc(http, &self.endpoint, method, json!([hash])).await {
            Err(error) if error.is::<Rejected>() => Ok(Value::Null),
            answer => answer,
        }
    }

    /// The next waiting steps whose dependencies are mined; steps whose dependency failed
    /// are marked skipped on the way.
    fn ready(&mut self) -> Vec<usize> {
        let mut ready = Vec::new();
        for index in 0..self.states.len() {
            if self.states[index] != State::Waiting {
                continue;
            }
            let dependencies = &self.plan.steps[index].after;
            if dependencies
                .iter()
                .any(|d| matches!(self.states[*d], State::Failed(_) | State::Skipped))
            {
                self.states[index] = State::Skipped;
            } else if ready.len() < self.batch
                && dependencies
                    .iter()
                    .all(|d| matches!(self.states[*d], State::Confirmed(_)))
            {
                ready.push(index);
            }
        }
        ready
    }

    /// The coin each payer has committed to transactions that are signed and not mined.
    fn in_flight(&self) -> HashMap<String, BigUint> {
        let mut committed: HashMap<String, BigUint> = HashMap::new();
        for (step, state) in self.plan.steps.iter().zip(&self.states) {
            if matches!(state, State::Signed(_)) {
                let value = if step.kind == Kind::TopUp {
                    step.amount.clone()
                } else {
                    BigUint::default()
                };
                *committed.entry(step.payer.clone()).or_default() += &step.maximum_fee + value;
            }
        }
        committed
    }

    /// Simulates and signs the steps in `ready`. A step the chain would refuse is failed,
    /// not signed. Returns the steps now signed.
    async fn sign(
        &mut self,
        http: &reqwest::Client,
        keys: &KeyChain,
        ready: &[usize],
    ) -> anyhow::Result<Vec<usize>> {
        let mut calls: Vec<Call> = Vec::new();
        for index in ready {
            let step = self.plan.steps[*index].clone();
            calls.push(self.call(http, keys, &step).await?);
        }
        // The chain's own simulation, and the payer's coin, before anything is signed.
        let on = |method: &'static str,
                  f: &dyn Fn(usize, &Call) -> Value|
         -> Vec<(&'static str, Value)> {
            ready
                .iter()
                .zip(&calls)
                .map(|(i, call)| (method, f(*i, call)))
                .collect()
        };
        let simulate = on("eth_estimateGas", &|i, call| {
            json!([{"from": self.plan.steps[i].payer, "to": call.to,
                    "value": hex_quantity(&call.value), "data": hex_data(&call.data)}, "latest"])
        });
        let balances = on("eth_getBalance", &|i, _| {
            json!([self.plan.steps[i].payer, "latest"])
        });
        let counts = on("eth_getTransactionCount", &|i, _| {
            json!([self.plan.steps[i].payer, "pending"])
        });
        let simulated = rpc_many(http, &self.endpoint, &simulate).await?;
        let held = rpc_many(http, &self.endpoint, &balances).await?;
        let counted = rpc_many(http, &self.endpoint, &counts).await?;
        let mut committed = self.in_flight();
        let mut taken: BTreeSet<(String, u64)> = BTreeSet::new();
        for (step, state) in self.plan.steps.iter().zip(&self.states) {
            if let State::Signed(signed) = state {
                taken.insert((step.payer.clone(), signed.nonce));
            }
        }
        let mut signed_now = Vec::new();
        for (slot, index) in ready.iter().copied().enumerate() {
            let step = self.plan.steps[index].clone();
            let call = &calls[slot];
            let need = &step.maximum_fee + &call.value;
            let spent = committed.entry(step.payer.clone()).or_default();
            let fits = simulated[slot]
                .as_ref()
                .and_then(|g| parse_quantity(g).ok())
                .is_some_and(|gas| gas <= step.gas_limit);
            if !fits {
                self.doubt_waiting(index, Reason::WouldFail);
                continue;
            }
            if step.kind == Kind::Sweep && !self.still_pays(http, call, &step).await? {
                self.doubt_waiting(index, Reason::PaysLess);
                continue;
            }
            let balance = held[slot].as_ref().map(parse_quantity).transpose()?;
            if balance.is_none_or(|b| b < &*spent + &need) {
                self.doubt_waiting(index, Reason::NoCoin);
                continue;
            }
            let pending = counted[slot]
                .as_ref()
                .map(parse_quantity)
                .transpose()?
                .context("nonce unavailable")?;
            // The first free nonce: one a refused transaction gave back is used again, or
            // what was signed after it would wait forever.
            let mined = self.mined.get(&step.payer).copied().unwrap_or_default();
            let mut nonce = u64::try_from(pending)?.max(mined);
            while taken.contains(&(step.payer.clone(), nonce)) {
                nonce += 1;
            }
            let payer = signer(keys, &step.payer_path, &step.payer)?;
            let raw = sign_transaction(
                &payer,
                &Tx {
                    mode: self.plan.mode,
                    chain_id: self.chain_id.clone(),
                    nonce: BigUint::from(nonce),
                    priority: self.priority.clone(),
                    max_fee: self.plan.max_fee_per_gas.clone(),
                    gas: step.gas_limit.clone(),
                    to: call.to.clone(),
                    value: call.value.clone(),
                    data: call.data.clone(),
                },
            )?;
            *spent += &need;
            taken.insert((step.payer.clone(), nonce));
            self.settle(
                index,
                State::Signed(Signed {
                    hash: transaction_hash(&raw),
                    nonce,
                    raw: hex_data(&raw),
                }),
            );
            signed_now.push(index);
        }
        Ok(signed_now)
    }

    /// Whether a sweep, within its gas limit, still pays the merchant at least what was
    /// reviewed.
    async fn still_pays(
        &self,
        http: &reqwest::Client,
        call: &Call,
        step: &Step,
    ) -> anyhow::Result<bool> {
        let count = step.sweep.as_ref().map_or(0, |s| s.indexes.len());
        let params = json!([{"from": step.payer, "to": call.to, "data": hex_data(&call.data),
                             "gas": hex_quantity(&step.gas_limit)}, "latest"]);
        match rpc(http, &self.endpoint, "eth_call", params).await {
            Ok(value) => {
                let (_, received) =
                    crate::create2::decode_sweep(&abi::result_bytes(&value)?, count)?;
                Ok(received >= step.amount)
            }
            Err(error) if error.is::<Rejected>() => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Broadcasts a signed step. When the way to the node breaks, the next round sends
    /// everything unmined again: what follows in this round was not sent either.
    async fn send(&mut self, http: &reqwest::Client, index: usize) -> anyhow::Result<()> {
        let sent = self.broadcast(http, index).await;
        self.rebroadcast |= sent.is_err();
        sent
    }

    /// Sends a signed step's transaction. A node that refuses it, and does not know it
    /// either, is asked again in the next rounds before the step fails. One that already
    /// knows it is not an error.
    async fn broadcast(&mut self, http: &reqwest::Client, index: usize) -> anyhow::Result<()> {
        let State::Signed(signed) = &self.states[index] else {
            return Ok(());
        };
        let raw = hex::decode(signed.raw.trim_start_matches("0x"))?;
        let hash = signed.hash.clone();
        match send_raw(http, &self.endpoint, &raw).await {
            Ok(_) => {}
            Err(error) if error.is::<Rejected>() => {
                if self.look_up(http, &hash).await?.is_null() {
                    self.refused.insert(index);
                    if self.doubted(index) {
                        self.fail(index, Reason::Refused, Some(hash));
                    }
                    return Ok(());
                }
            }
            Err(error) => return Err(error),
        }
        self.refused.remove(&index);
        self.doubts.remove(&index);
        Ok(())
    }

    /// The token's capabilities, probed once for a resumed run.
    async fn capability(
        &mut self,
        http: &reqwest::Client,
        owner: &str,
    ) -> anyhow::Result<&Capability> {
        if self.capability.is_none() {
            let asset: AssetId = self.plan.asset.parse()?;
            let contract = asset.contract().context("not a token plan")?;
            self.capability = Some(
                capability::detect(http, &self.endpoint, &self.chain_id, contract, owner).await,
            );
        }
        self.capability.as_ref().context("capability unavailable")
    }

    /// The call a step makes: destination, native value and data. A signature the call
    /// carries (an authorization, a permit) is made here, by the owner's key.
    #[allow(
        clippy::too_many_lines,
        reason = "one arm per kind of step, each a few lines"
    )]
    async fn call(
        &mut self,
        http: &reqwest::Client,
        keys: &KeyChain,
        step: &Step,
    ) -> anyhow::Result<Call> {
        let asset: AssetId = self.plan.asset.parse()?;
        let contract = asset.contract().map(str::to_string);
        let token = || contract.clone().context("not a token plan");
        let recipient = self.plan.recipient.clone();
        let valid_before = || Ok::<_, anyhow::Error>(unix_now()? + SIGNATURE_LIFETIME);
        Ok(match step.kind {
            Kind::Transfer => match &contract {
                Some(contract) => Call {
                    to: contract.clone(),
                    value: BigUint::default(),
                    data: abi::transfer(&recipient, &step.amount)?,
                },
                None => Call {
                    to: recipient,
                    value: step.amount.clone(),
                    data: vec![],
                },
            },
            Kind::TopUp => Call {
                to: step.to.clone(),
                value: step.amount.clone(),
                data: vec![],
            },
            Kind::Authorization => {
                let owner = signer(keys, &step.owner_path, &step.owner)?;
                let domain = self
                    .capability(http, &step.owner)
                    .await?
                    .domain
                    .clone()
                    .context("token domain unproven")?;
                let nonce = crate::secret::random::<32>()?;
                let valid_before = valid_before()?;
                let digest = eip712::Transfer {
                    from: &step.owner,
                    to: &recipient,
                    value: &step.amount,
                    valid_after: 0,
                    valid_before,
                    nonce,
                }
                .digest(&domain.separator()?)?;
                let (signature, parity) = owner.sign_recoverable(&digest)?;
                Call {
                    to: token()?,
                    value: BigUint::default(),
                    data: abi::transfer_with_authorization(
                        &abi::Authorization {
                            from: &step.owner,
                            to: &recipient,
                            value: &step.amount,
                            valid_after: 0,
                            valid_before,
                            nonce,
                        },
                        &abi::Split::new(&signature, parity),
                    )?,
                }
            }
            Kind::Permit => {
                let owner = signer(keys, &step.owner_path, &step.owner)?;
                let domain = self
                    .capability(http, &step.owner)
                    .await?
                    .domain
                    .clone()
                    .context("token domain unproven")?;
                let contract = token()?;
                let nonce = BigUint::from_bytes_be(&abi::one_word(
                    &rpc(
                        http,
                        &self.endpoint,
                        "eth_call",
                        json!([{"to": contract, "data": abi::query("nonces(address)", Some(&step.owner))?}, "latest"]),
                    )
                    .await?,
                )?);
                let deadline = valid_before()?;
                let digest = eip712::Permit {
                    owner: &step.owner,
                    spender: &step.payer,
                    value: &step.amount,
                    nonce: &nonce,
                    deadline,
                }
                .digest(&domain.separator()?)?;
                let (signature, parity) = owner.sign_recoverable(&digest)?;
                Call {
                    to: contract,
                    value: BigUint::default(),
                    data: abi::permit(
                        &step.owner,
                        &step.payer,
                        &step.amount,
                        deadline,
                        &abi::Split::new(&signature, parity),
                    )?,
                }
            }
            Kind::Sweep => Call {
                to: step.to.clone(),
                value: BigUint::default(),
                data: sweep_data(&recipient, step)?,
            },
            Kind::TransferFrom => Call {
                to: token()?,
                value: BigUint::default(),
                data: abi::transfer_from(&step.owner, &recipient, &step.amount)?,
            },
        })
    }
}

/// The destination, value and data of a transaction.
struct Call {
    to: String,
    value: BigUint,
    data: Vec<u8>,
}

#[cfg(test)]
mod tests;
