//! The send plan: which addresses fund a payment and who pays the gas. Pure decisions over
//! balances, one fee quote and what the token supports. No network and no keys.
//!
//! Rules, in order:
//!
//! 1. A source the user excluded, that screening holds back, whose transfer the chain's
//!    simulation refuses, or that is the recipient itself, is left out.
//! 2. Sources are used largest first, and only as many as the amount needs. "Everything"
//!    uses them all.
//! 3. A source whose full balance costs too large a share of itself to move is left out as
//!    dust (when its worth is known, see [`Worth`]).
//! 4. A source holding enough coin pays its own gas. Otherwise a gas payer does: with a
//!    signed authorization or permit when the token supports one (the cheapest), else with
//!    a top-up of the coin. The payer is the user's choice, or the address holding the most
//!    coin among those offered. A source no payer can afford is left out.
//! 5. The plan's worst-case fees stay within the user's budget.
//!
//! A fee is the gas at the fee cap plus, on OP Stack networks, the data fee ([`DataFees`]).
use crate::data_fee;
use crate::send::dec;
use crate::spending::Mode;
use num_bigint::BigUint;
use serde::{Deserialize, Serialize};

/// Gas ceilings of calls whose cost is not estimated (reviewed, then enforced).
pub const AUTHORIZATION_GAS: u32 = 150_000;
pub const PERMIT_GAS: u32 = 120_000;
pub const TRANSFER_FROM_GAS: u32 = 120_000;
/// Gas limits are the node's estimate plus a quarter.
pub const GAS_PAD_PERCENT: u32 = 125;

/// Why a source is not part of the plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Skip {
    /// The user excluded it.
    Excluded,
    /// Screening flagged or blocked it and the user did not override.
    Risk,
    /// Worth less than the minimum worth moving (or less than its own fee).
    BelowMinimum,
    /// Moving it would cost too large a share of what it holds.
    FeeTooHigh,
    /// It holds no coin for gas and no gas payer can afford to help.
    NoGas,
    /// The plan's fee budget is used up.
    OverBudget,
    /// The chain's simulation says the transfer would fail (frozen, paused, ...).
    WouldRevert,
    /// The address is the recipient itself.
    IsRecipient,
}

/// One of the account's addresses and what it holds.
#[derive(Clone, Debug)]
pub struct Holder {
    /// Derivation path, needed to sign.
    pub path: String,
    /// Lowercase `0x` address.
    pub address: String,
    /// Balance of the asset being sent.
    pub balance: BigUint,
    /// Balance of the network's coin.
    pub native: BigUint,
    /// Gas limit of this address's transfer of the asset to the recipient.
    pub gas: u32,
    /// Whether it may be a source, or why not.
    pub source: Result<(), Skip>,
    /// Whether it may pay gas for others.
    pub payer: bool,
}

/// What the token proves it supports.
#[derive(Clone, Copy, Debug, Default)]
pub struct Support {
    pub authorization: bool,
    pub permit: bool,
}

/// What each kind of transaction pays besides its gas, for its data. Zero except on OP Stack
/// networks.
#[derive(Clone, Debug, Default)]
pub struct DataFees {
    /// A transfer of the coin.
    pub coin: BigUint,
    /// `transfer` of a token.
    pub transfer: BigUint,
    pub authorization: BigUint,
    pub permit: BigUint,
    pub transfer_from: BigUint,
}

/// How much the asset is worth in wei: `balance * num / den`. Built from two prices in the
/// same currency, whatever it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worth {
    num: BigUint,
    den: BigUint,
}

/// A positive decimal such as `12.5` as `(digits, scale)`: the value is `digits / 10^scale`.
fn decimal(text: &str) -> Option<(BigUint, u32)> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let digits = format!("{whole}{fraction}");
    if whole.is_empty()
        || digits.len() > 40
        || fraction.len() > 30
        || !digits.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let value = BigUint::parse_bytes(digits.as_bytes(), 10)?;
    (value > BigUint::default()).then_some((value, u32::try_from(fraction.len()).ok()?))
}

impl Worth {
    /// The worth of an asset of `decimals` from its price and the coin's price. `None` when
    /// either price is missing or not a positive decimal.
    pub fn new(native_price: &str, asset_price: &str, decimals: u8) -> Option<Self> {
        let (native, native_scale) = decimal(native_price)?;
        let (asset, asset_scale) = decimal(asset_price)?;
        let ten = BigUint::from(10u8);
        Some(Self {
            num: asset * ten.pow(native_scale) * ten.pow(18),
            den: native * ten.pow(asset_scale) * ten.pow(u32::from(decimals)),
        })
    }

    /// `balance` in wei.
    pub fn wei(&self, balance: &BigUint) -> BigUint {
        balance * &self.num / &self.den
    }
}

/// What to send.
#[derive(Clone, Copy, Debug)]
pub enum Want<'a> {
    /// This much, atomic units.
    Amount(&'a BigUint),
    /// Everything that can be sent.
    Max,
}

pub struct Input<'a> {
    pub network: &'a str,
    pub asset: &'a str,
    pub recipient: &'a str,
    pub want: Want<'a>,
    /// The asset is the network's coin, so every source pays its own fee.
    pub native_asset: bool,
    pub holders: &'a [Holder],
    pub prefer: Option<&'a str>,
    /// The user's gas payers (derivation paths), in order. Empty: the planner chooses.
    pub payers: &'a [String],
    /// Whether gas may be paid for addresses that hold none.
    pub gas_help: bool,
    pub mode: Mode,
    pub max_fee_per_gas: &'a BigUint,
    pub expected_fee_per_gas: &'a BigUint,
    /// Gas limit of a plain coin transfer (the top-up).
    pub top_up_gas: u32,
    pub data_fees: &'a DataFees,
    pub support: Support,
    pub fee_budget: Option<&'a BigUint>,
    /// A source is dust when its fee exceeds this percentage of its worth.
    pub max_fee_percent: u8,
    pub worth: Option<&'a Worth>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Transfer,
    TopUp,
    Authorization,
    Permit,
    TransferFrom,
    /// The deposit factory's `sweep`, sent by the merchant.
    Sweep,
}

/// What a `sweep` step is made of. The calldata is always built from these, never stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SweepCall {
    /// `0x` and 64 hex digits.
    pub namespace: String,
    /// The token, or the zero address for the coin.
    pub asset: String,
    pub fee_recipient: Option<String>,
    pub fee_bps: u16,
    pub indexes: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Party {
    pub path: String,
    pub address: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub path: String,
    pub address: String,
    #[serde(with = "dec")]
    pub amount: BigUint,
}

/// A source left out, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Skipped {
    pub path: String,
    pub address: String,
    pub reason: Skip,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub kind: Kind,
    /// Who signs the transaction and pays its gas.
    pub payer_path: String,
    pub payer: String,
    /// Whose funds move. The payer for `top_up`.
    pub owner_path: String,
    pub owner: String,
    pub to: String,
    #[serde(with = "dec")]
    pub amount: BigUint,
    #[serde(with = "dec")]
    pub gas_limit: BigUint,
    /// What is set aside for the transaction's data, besides its gas.
    #[serde(with = "dec")]
    pub data_fee: BigUint,
    /// The gas at the fee cap, plus `data_fee`.
    #[serde(with = "dec")]
    pub maximum_fee: BigUint,
    /// Indexes of the steps that must be mined first.
    pub after: Vec<usize>,
    /// Whether the chain already simulated this call while planning. Otherwise it is
    /// simulated right before it is signed (a signature call cannot be earlier).
    pub simulated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sweep: Option<SweepCall>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub network: String,
    pub asset: String,
    pub recipient: String,
    /// What the recipient gets in all.
    #[serde(with = "dec")]
    pub amount: BigUint,
    pub mode: Mode,
    #[serde(with = "dec")]
    pub max_fee_per_gas: BigUint,
    /// The most the fees can come to, in the coin's atomic units.
    #[serde(with = "dec")]
    pub maximum_fee: BigUint,
    /// What the fees are expected to come to.
    #[serde(with = "dec")]
    pub expected_fee: BigUint,
    /// The addresses paying gas for others, in the order they were needed.
    pub gas_payers: Vec<Party>,
    pub sources: Vec<Source>,
    pub steps: Vec<Step>,
    pub skipped: Vec<Skipped>,
}

impl Plan {
    /// Recomputes the totals after a step changed.
    pub fn retotal(&mut self, expected_fee_per_gas: &BigUint) {
        self.maximum_fee = self
            .steps
            .iter()
            .fold(BigUint::default(), |sum, s| sum + &s.maximum_fee);
        self.expected_fee = self.steps.iter().fold(BigUint::default(), |sum, s| {
            sum + &s.gas_limit * 100u32 / GAS_PAD_PERCENT * expected_fee_per_gas
                + data_fee::expected(&s.data_fee)
        });
        let mut payers: Vec<Party> = Vec::new();
        for step in &self.steps {
            if (step.payer != step.owner || step.kind == Kind::TopUp)
                && !payers.iter().any(|p| p.address == step.payer)
            {
                payers.push(Party {
                    path: step.payer_path.clone(),
                    address: step.payer.clone(),
                });
            }
        }
        self.gas_payers = payers;
    }
}

/// Why no plan exists. Amounts are atomic units, or wei for fees.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum Problem {
    /// Less can be sent than asked: `held` is the most that can.
    InsufficientFunds {
        #[serde(with = "dec")]
        held: BigUint,
        #[serde(with = "dec")]
        needed: BigUint,
        /// The account holds enough, but the rest is on addresses whose gas nobody can pay:
        /// the coin (wei) the first of them lacks.
        #[serde(with = "dec::optional", skip_serializing_if = "Option::is_none")]
        gas: Option<BigUint>,
    },
    /// Sources hold the asset but nobody can pay their gas.
    NoGasPayer {
        #[serde(with = "dec")]
        held: BigUint,
        #[serde(with = "dec")]
        needed: BigUint,
    },
    /// The fee budget is too small for even one source.
    FeeBudget {
        #[serde(with = "dec")]
        budget: BigUint,
        #[serde(with = "dec")]
        needed: BigUint,
    },
    /// There is some, but moving any of it costs too large a share of it.
    NotWorthFee {
        /// What the addresses left out for that hold.
        #[serde(with = "dec")]
        held: BigUint,
    },
    /// The network's fee is above the cap the user set.
    FeeAboveCap {
        #[serde(with = "dec")]
        quoted: BigUint,
        #[serde(with = "dec")]
        cap: BigUint,
    },
    NoAddresses,
}

pub enum Outcome {
    Plan(Box<Plan>),
    Problem(Problem),
}

impl Outcome {
    /// Whether more could be sent if somebody paid the gas. A payment of an exact amount that
    /// has a plan lacks nothing.
    pub fn lacks_gas(&self, want: Want<'_>) -> bool {
        match self {
            Self::Plan(plan) => {
                matches!(want, Want::Max) && plan.skipped.iter().any(|s| s.reason == Skip::NoGas)
            }
            Self::Problem(problem) => matches!(
                problem,
                Problem::NoGasPayer { .. } | Problem::InsufficientFunds { gas: Some(_), .. }
            ),
        }
    }
}

/// How one leg's gas is paid.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Method {
    SelfPay,
    Authorization,
    Permit,
    TopUp,
}

struct Leg<'a> {
    holder: &'a Holder,
    amount: BigUint,
    method: Method,
    /// Index into the payer pool.
    payer: Option<usize>,
}

struct Payer<'a> {
    holder: &'a Holder,
    left: BigUint,
}

#[derive(Default)]
struct Shortage {
    gas: Option<(BigUint, BigUint)>,
    budget: Option<(BigUint, BigUint)>,
}

struct Selection<'a> {
    legs: Vec<Leg<'a>>,
    pool: Vec<Payer<'a>>,
    skipped: Vec<Skipped>,
    remaining: BigUint,
    short: Shortage,
}

fn minus(a: &BigUint, b: &BigUint) -> BigUint {
    if a > b { a - b } else { BigUint::default() }
}

/// The worst-case fee of a transaction of that much gas and that data fee.
fn fee_for(input: &Input<'_>, gas: u32, data_fee: &BigUint) -> BigUint {
    BigUint::from(gas) * input.max_fee_per_gas + data_fee
}

/// The worst-case fee of a holder's own transfer of the asset.
fn transfer_fee(input: &Input<'_>, holder: &Holder) -> BigUint {
    let data_fee = if input.native_asset {
        &input.data_fees.coin
    } else {
        &input.data_fees.transfer
    };
    fee_for(input, holder.gas, data_fee)
}

/// The worst-case fee of a top-up.
fn top_up_fee(input: &Input<'_>) -> BigUint {
    fee_for(input, input.top_up_gas, &input.data_fees.coin)
}

/// Whether a plan's shape depended on what the token supports, so that the caller must
/// probe the token and build again.
pub fn uses_support(input: &Input<'_>) -> bool {
    !input.native_asset
        && input.holders.iter().any(|h| {
            h.source.is_ok() && h.balance != BigUint::default() && h.native < transfer_fee(input, h)
        })
}

/// How a holder's leg pays for its gas. `None`: it cannot pay and help is off.
fn method_for(input: &Input<'_>, holder: &Holder) -> Option<Method> {
    if input.native_asset || holder.native >= transfer_fee(input, holder) {
        Some(Method::SelfPay)
    } else if !input.gas_help {
        None
    } else if input.support.authorization {
        Some(Method::Authorization)
    } else if input.support.permit {
        Some(Method::Permit)
    } else {
        Some(Method::TopUp)
    }
}

/// The worst-case fee of everything a leg does.
fn leg_fee(input: &Input<'_>, holder: &Holder, method: Method) -> BigUint {
    match method {
        Method::SelfPay => transfer_fee(input, holder),
        Method::Authorization => fee_for(input, AUTHORIZATION_GAS, &input.data_fees.authorization),
        Method::Permit => {
            fee_for(input, PERMIT_GAS, &input.data_fees.permit)
                + fee_for(input, TRANSFER_FROM_GAS, &input.data_fees.transfer_from)
        }
        Method::TopUp => top_up_fee(input) + transfer_fee(input, holder),
    }
}

/// What the gas payer spends on a leg.
fn payer_cost(input: &Input<'_>, holder: &Holder, method: Method) -> BigUint {
    match method {
        Method::SelfPay => BigUint::default(),
        Method::Authorization | Method::Permit => leg_fee(input, holder, method),
        Method::TopUp => top_up_fee(input) + minus(&transfer_fee(input, holder), &holder.native),
    }
}

/// Whether moving all of `holder`'s balance costs too large a share of it.
fn dust(input: &Input<'_>, holder: &Holder, method: Method) -> Option<Skip> {
    let cost = leg_fee(input, holder, method);
    let worth = if input.native_asset {
        holder.balance.clone()
    } else {
        input.worth?.wei(&holder.balance)
    };
    (&cost * 100u32 > worth * u32::from(input.max_fee_percent)).then_some(Skip::FeeTooHigh)
}

fn gas_payers<'a>(input: &Input<'a>, candidates: &[(&Holder, BigUint)]) -> Vec<Payer<'a>> {
    if input.native_asset {
        return Vec::new();
    }
    let mut pool: Vec<Payer<'a>> = input
        .holders
        .iter()
        .filter(|h| h.payer && (input.payers.is_empty() || input.payers.contains(&h.path)))
        .filter_map(|h| {
            // A source keeps what its own transfer needs; one that cannot pay for itself
            // cannot pay for others either.
            let own = if candidates.iter().any(|(c, _)| c.path == h.path) {
                transfer_fee(input, h)
            } else {
                BigUint::default()
            };
            (h.native >= own).then(|| Payer {
                holder: h,
                left: &h.native - own,
            })
        })
        .collect();
    if input.payers.is_empty() {
        pool.sort_by(|a, b| {
            b.left
                .cmp(&a.left)
                .then_with(|| a.holder.path.cmp(&b.holder.path))
        });
    } else {
        pool.sort_by_key(|p| input.payers.iter().position(|x| *x == p.holder.path));
    }
    pool
}

/// The sources that may be used, largest first, and the ones left out for a reason.
fn candidates<'a>(input: &Input<'a>, want: Want<'_>) -> (Vec<(&'a Holder, BigUint)>, Vec<Skipped>) {
    let mut skipped = Vec::new();
    let mut candidates: Vec<(&Holder, BigUint)> = Vec::new();
    for holder in input.holders {
        let out = |skipped: &mut Vec<Skipped>, reason| {
            if holder.balance != BigUint::default() {
                skipped.push(Skipped {
                    path: holder.path.clone(),
                    address: holder.address.clone(),
                    reason,
                });
            }
        };
        if let Err(reason) = holder.source {
            out(&mut skipped, reason);
        } else if holder.address == input.recipient {
            out(&mut skipped, Skip::IsRecipient);
        } else {
            let usable = if input.native_asset {
                minus(&holder.balance, &transfer_fee(input, holder))
            } else {
                holder.balance.clone()
            };
            if usable == BigUint::default() {
                out(&mut skipped, Skip::BelowMinimum);
            } else {
                candidates.push((holder, usable));
            }
        }
    }
    candidates.sort_by(|a, b| {
        let first = |c: &(&Holder, BigUint)| input.prefer == Some(c.0.path.as_str());
        first(b)
            .cmp(&first(a))
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.0.path.cmp(&b.0.path))
    });
    // One source that covers the whole amount is the cheapest way to send it, and the one
    // that pays its own gas is cheaper than one that needs help.
    if let Want::Amount(amount) = want
        && input.prefer.is_none()
        && let Some(best) = candidates
            .iter()
            .enumerate()
            .filter(|(_, (_, usable))| usable >= amount)
            .filter_map(|(i, (h, _))| Some((i, leg_fee(input, h, method_for(input, h)?))))
            .min_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)))
            .map(|(i, _)| i)
    {
        let chosen = candidates.remove(best);
        candidates.insert(0, chosen);
    }
    (candidates, skipped)
}

fn select<'a>(input: &Input<'a>, want: Want<'_>) -> Selection<'a> {
    let (candidates, mut skipped) = candidates(input, want);
    let mut pool = gas_payers(input, &candidates);
    let (everything, mut remaining) = match want {
        Want::Amount(amount) => (false, amount.clone()),
        Want::Max => (true, BigUint::default()),
    };
    let mut budget_left = input.fee_budget.cloned();
    let mut short = Shortage::default();
    let mut legs: Vec<Leg<'a>> = Vec::new();
    for (holder, usable) in candidates {
        if !everything && remaining == BigUint::default() {
            break;
        }
        let take = if everything {
            usable.clone()
        } else {
            usable.clone().min(remaining.clone())
        };
        let reject = |skipped: &mut Vec<Skipped>, reason| {
            skipped.push(Skipped {
                path: holder.path.clone(),
                address: holder.address.clone(),
                reason,
            });
        };
        let Some(method) = method_for(input, holder) else {
            short
                .gas
                .get_or_insert_with(|| (holder.native.clone(), transfer_fee(input, holder)));
            reject(&mut skipped, Skip::NoGas);
            continue;
        };
        if take == usable
            && let Some(reason) = dust(input, holder, method)
        {
            reject(&mut skipped, reason);
            continue;
        }
        let cost = payer_cost(input, holder, method);
        let payer = if method == Method::SelfPay {
            None
        } else if let Some(index) = pool.iter().position(|p| p.left >= cost) {
            Some(index)
        } else {
            let held = pool
                .iter()
                .map(|p| &p.left)
                .max()
                .cloned()
                .unwrap_or_default();
            short.gas.get_or_insert((held, cost));
            reject(&mut skipped, Skip::NoGas);
            continue;
        };
        let fee = leg_fee(input, holder, method);
        if let Some(left) = &mut budget_left {
            if *left < fee {
                let budget = input.fee_budget.cloned().unwrap_or_default();
                short.budget.get_or_insert((budget, fee));
                reject(&mut skipped, Skip::OverBudget);
                continue;
            }
            *left -= &fee;
        }
        if let Some(index) = payer {
            pool[index].left -= &cost;
        }
        if !everything {
            remaining -= &take;
        }
        legs.push(Leg {
            holder,
            amount: take,
            method,
            payer,
        });
    }
    Selection {
        legs,
        pool,
        skipped,
        remaining,
        short,
    }
}

/// The steps in dispatch order, with what waits for another step after it.
#[allow(
    clippy::too_many_lines,
    reason = "one flat match over how each leg's gas is paid"
)]
fn build_steps(input: &Input<'_>, selection: &Selection<'_>) -> Vec<Step> {
    let mut steps: Vec<Step> = Vec::new();
    let mut waiting: Vec<(usize, &Leg<'_>)> = Vec::new();
    let step = |kind: Kind,
                payer: &Holder,
                owner: &Holder,
                to: &str,
                amount: &BigUint,
                gas: u32,
                after: Vec<usize>,
                simulated: bool| {
        let data_fee = match kind {
            Kind::Transfer if !input.native_asset => &input.data_fees.transfer,
            Kind::Authorization => &input.data_fees.authorization,
            Kind::Permit => &input.data_fees.permit,
            Kind::TransferFrom => &input.data_fees.transfer_from,
            // Sweeps are planned in `payments::sweep`.
            Kind::Transfer | Kind::TopUp | Kind::Sweep => &input.data_fees.coin,
        };
        Step {
            kind,
            payer_path: payer.path.clone(),
            payer: payer.address.clone(),
            owner_path: owner.path.clone(),
            owner: owner.address.clone(),
            to: to.to_string(),
            amount: amount.clone(),
            gas_limit: BigUint::from(gas),
            data_fee: data_fee.clone(),
            maximum_fee: fee_for(input, gas, data_fee),
            after,
            simulated,
            sweep: None,
        }
    };
    for leg in &selection.legs {
        let holder = leg.holder;
        let sponsor = leg.payer.map(|i| selection.pool[i].holder);
        match (leg.method, sponsor) {
            (Method::SelfPay, _) => steps.push(step(
                Kind::Transfer,
                holder,
                holder,
                input.recipient,
                &leg.amount,
                holder.gas,
                vec![],
                true,
            )),
            (Method::Authorization, Some(sponsor)) => steps.push(step(
                Kind::Authorization,
                sponsor,
                holder,
                input.recipient,
                &leg.amount,
                AUTHORIZATION_GAS,
                vec![],
                false,
            )),
            (Method::Permit, Some(sponsor)) => {
                waiting.push((steps.len(), leg));
                steps.push(step(
                    Kind::Permit,
                    sponsor,
                    holder,
                    input.recipient,
                    &leg.amount,
                    PERMIT_GAS,
                    vec![],
                    false,
                ));
            }
            (Method::TopUp, Some(sponsor)) => {
                waiting.push((steps.len(), leg));
                steps.push(step(
                    Kind::TopUp,
                    sponsor,
                    sponsor,
                    &holder.address,
                    &minus(&transfer_fee(input, holder), &holder.native),
                    input.top_up_gas,
                    vec![],
                    true,
                ));
            }
            // A payer was found whenever a leg needs one: selection never keeps a leg without.
            _ => {}
        }
    }
    for (first, leg) in waiting {
        let holder = leg.holder;
        let sponsor = leg.payer.map(|i| selection.pool[i].holder);
        steps.push(match (leg.method, sponsor) {
            (Method::Permit, Some(sponsor)) => step(
                Kind::TransferFrom,
                sponsor,
                holder,
                input.recipient,
                &leg.amount,
                TRANSFER_FROM_GAS,
                vec![first],
                false,
            ),
            _ => step(
                Kind::Transfer,
                holder,
                holder,
                input.recipient,
                &leg.amount,
                holder.gas,
                vec![first],
                true,
            ),
        });
    }
    steps
}

/// The most that can be sent, as a plain count (zero when nothing can).
fn most(input: &Input<'_>) -> BigUint {
    select(input, Want::Max)
        .legs
        .iter()
        .fold(BigUint::default(), |sum, l| sum + &l.amount)
}

pub fn build(input: &Input<'_>) -> Outcome {
    if input.holders.is_empty() {
        return Outcome::Problem(Problem::NoAddresses);
    }
    let selection = select(input, input.want);
    let needed = match input.want {
        Want::Amount(amount) => amount.clone(),
        Want::Max => BigUint::default(),
    };
    if selection.legs.is_empty() || selection.remaining != BigUint::default() {
        let held = match input.want {
            Want::Amount(_) => most(input),
            Want::Max => BigUint::default(),
        };
        let left = |reason: Skip| {
            selection
                .skipped
                .iter()
                .filter(|s| s.reason == reason)
                .filter_map(|s| input.holders.iter().find(|h| h.path == s.path))
                .fold(BigUint::default(), |sum, h| sum + &h.balance)
        };
        let gasless = left(Skip::NoGas);
        let dust = left(Skip::FeeTooHigh);
        let Shortage { gas, budget } = selection.short;
        return Outcome::Problem(if held != BigUint::default() {
            Problem::InsufficientFunds {
                held,
                needed,
                gas: gas
                    .filter(|_| selection.remaining <= gasless)
                    .map(|(_, cost)| cost),
            }
        } else if let Some((held, needed)) = gas {
            Problem::NoGasPayer { held, needed }
        } else if let Some((budget, needed)) = budget {
            Problem::FeeBudget { budget, needed }
        } else if dust != BigUint::default() {
            Problem::NotWorthFee { held: dust }
        } else {
            Problem::InsufficientFunds {
                held,
                needed,
                gas: None,
            }
        });
    }
    let steps = build_steps(input, &selection);
    let mut plan = Plan {
        network: input.network.to_string(),
        asset: input.asset.to_string(),
        recipient: input.recipient.to_string(),
        amount: selection
            .legs
            .iter()
            .fold(BigUint::default(), |sum, l| sum + &l.amount),
        mode: input.mode,
        max_fee_per_gas: input.max_fee_per_gas.clone(),
        maximum_fee: BigUint::default(),
        expected_fee: BigUint::default(),
        gas_payers: Vec::new(),
        sources: selection
            .legs
            .iter()
            .map(|l| Source {
                path: l.holder.path.clone(),
                address: l.holder.address.clone(),
                amount: l.amount.clone(),
            })
            .collect(),
        steps,
        skipped: selection.skipped,
    };
    plan.retotal(input.expected_fee_per_gas);
    if plan.maximum_fee.bits() > 256 {
        return Outcome::Problem(Problem::InsufficientFunds {
            held: BigUint::default(),
            needed,
            gas: None,
        });
    }
    Outcome::Plan(Box::new(plan))
}

#[cfg(test)]
mod tests;
