use super::*;

const RECIPIENT: &str = "0x00000000000000000000000000000000000000ee";
// With a fee of one wei per gas, fees equal gas: transfer 1_000, top-up 100,
// authorization 150_000, permit + transferFrom 240_000.
const NATIVE: u64 = 10_000_000;

fn n(v: u64) -> BigUint {
    BigUint::from(v)
}

fn holder(index: u8, balance: u64, native: u64) -> Holder {
    Holder {
        path: format!("m/44'/60'/0'/0/{index}"),
        address: format!("0x{index:040x}"),
        balance: n(balance),
        native: n(native),
        gas: 1_000,
        source: Ok(()),
        payer: true,
    }
}

struct Case {
    holders: Vec<Holder>,
    want: Option<u64>,
    prefer: Option<String>,
    payers: Vec<String>,
    native_asset: bool,
    gas_help: bool,
    support: Support,
    budget: Option<BigUint>,
    worth: Option<Worth>,
    data_fees: DataFees,
}

impl Case {
    fn token(holders: Vec<Holder>, amount: u64) -> Self {
        Self {
            holders,
            want: Some(amount),
            prefer: None,
            payers: vec![],
            native_asset: false,
            gas_help: true,
            support: Support {
                authorization: true,
                permit: true,
            },
            budget: None,
            worth: None,
            data_fees: DataFees::default(),
        }
    }
    fn max(holders: Vec<Holder>) -> Self {
        Self {
            want: None,
            ..Self::token(holders, 0)
        }
    }
    fn input<'a>(&'a self, amount: &'a BigUint, fee: &'a BigUint) -> Input<'a> {
        Input {
            network: "eip155:1",
            asset: "eip155:1/erc20:0x00000000000000000000000000000000000000c3",
            recipient: RECIPIENT,
            want: if self.want.is_some() {
                Want::Amount(amount)
            } else {
                Want::Max
            },
            native_asset: self.native_asset,
            holders: &self.holders,
            prefer: self.prefer.as_deref(),
            payers: &self.payers,
            gas_help: self.gas_help,
            mode: Mode::Eip1559,
            max_fee_per_gas: fee,
            expected_fee_per_gas: fee,
            top_up_gas: 100,
            data_fees: &self.data_fees,
            support: self.support,
            fee_budget: self.budget.as_ref(),
            max_fee_percent: 25,
            worth: self.worth.as_ref(),
        }
    }
    fn build(&self) -> Outcome {
        let (amount, fee) = (n(self.want.unwrap_or(0)), n(1));
        build(&self.input(&amount, &fee))
    }
    fn plan(&self) -> Plan {
        match self.build() {
            Outcome::Plan(plan) => *plan,
            Outcome::Problem(problem) => panic!("{problem:?}"),
        }
    }
    fn problem(&self) -> Problem {
        match self.build() {
            Outcome::Problem(problem) => problem,
            Outcome::Plan(_) => panic!("expected a problem"),
        }
    }
}

fn kinds(plan: &Plan) -> Vec<Kind> {
    plan.steps.iter().map(|s| s.kind).collect()
}

fn legs(plan: &Plan) -> Vec<(String, u64)> {
    plan.sources
        .iter()
        .map(|s| (s.address.clone(), u64::try_from(&s.amount).unwrap()))
        .collect()
}

#[test]
fn one_address_that_covers_the_amount_wins_and_self_paying_comes_first() {
    // h0 covers 400 but cannot pay gas. h1 covers it too and can.
    let holders = vec![holder(0, 500, 0), holder(1, 450, NATIVE)];
    let plan = Case::token(holders.clone(), 400).plan();
    assert_eq!(legs(&plan), [(holders[1].address.clone(), 400)]);
    assert_eq!(kinds(&plan), [Kind::Transfer]);
    assert_eq!(plan.gas_payers.len(), 0);
    assert_eq!(plan.maximum_fee, n(1_000));
    // Only h0 covers 480: it needs a gas payer, h1 (the one with native coin).
    let plan = Case::token(holders.clone(), 480).plan();
    assert_eq!(legs(&plan), [(holders[0].address.clone(), 480)]);
    assert_eq!(kinds(&plan), [Kind::Authorization]);
    let step = &plan.steps[0];
    assert_eq!(
        (&step.payer, &step.owner),
        (&holders[1].address, &holders[0].address)
    );
    assert_eq!(step.gas_limit, n(150_000));
    assert_eq!(plan.gas_payers[0].address, holders[1].address);
}

#[test]
fn the_preferred_path_goes_first_even_when_it_does_not_cover_everything() {
    let holders = vec![
        holder(0, 500, NATIVE),
        holder(1, 300, NATIVE),
        holder(2, 100, NATIVE),
    ];
    let mut case = Case::token(holders.clone(), 350);
    case.prefer = Some(holders[2].path.clone());
    assert_eq!(
        legs(&case.plan()),
        [
            (holders[2].address.clone(), 100),
            (holders[0].address.clone(), 250)
        ]
    );
    case.prefer = Some(holders[0].path.clone());
    assert_eq!(legs(&case.plan()), [(holders[0].address.clone(), 350)]);
}

#[test]
fn without_a_single_cover_the_largest_balances_are_used_first_and_only_as_many_as_needed() {
    let holders = vec![
        holder(0, 100, NATIVE),
        holder(1, 300, NATIVE),
        holder(2, 200, NATIVE),
        holder(3, 50, NATIVE),
    ];
    let plan = Case::token(holders.clone(), 550).plan();
    assert_eq!(
        legs(&plan),
        [
            (holders[1].address.clone(), 300),
            (holders[2].address.clone(), 200),
            (holders[0].address.clone(), 50)
        ]
    );
    assert_eq!(plan.amount, n(550));
    assert_eq!(plan.maximum_fee, n(3_000));
    // Everything uses every source.
    let all = Case::max(holders).plan();
    assert_eq!(all.sources.len(), 4);
    assert_eq!(all.amount, n(650));
}

#[test]
fn the_gas_payer_is_the_richest_address_that_can_cover_every_sponsored_fee() {
    let holders = vec![
        holder(0, 100, 0),
        holder(1, 100, 0),
        holder(2, 0, 400_000),
        holder(3, 0, 900_000),
    ];
    let plan = Case::token(holders.clone(), 200).plan();
    assert_eq!(plan.gas_payers.len(), 1);
    assert_eq!(plan.gas_payers[0].address, holders[3].address);
    assert_eq!(kinds(&plan), [Kind::Authorization, Kind::Authorization]);
    assert_eq!(plan.maximum_fee, n(300_000));
}

#[test]
fn several_gas_payers_share_the_load_in_the_users_order() {
    // One authorization costs 150_000: each payer can afford one.
    let holders = vec![
        holder(0, 100, 0),
        holder(1, 100, 0),
        holder(2, 0, 200_000),
        holder(3, 0, 160_000),
    ];
    let mut case = Case::token(holders.clone(), 200);
    let plan = case.plan();
    let payers: Vec<_> = plan.steps.iter().map(|s| s.payer.clone()).collect();
    assert_eq!(
        payers,
        [holders[2].address.clone(), holders[3].address.clone()]
    );
    assert_eq!(plan.gas_payers.len(), 2);
    // The user names the payers and their order.
    case.payers = vec![holders[3].path.clone(), holders[2].path.clone()];
    let plan = case.plan();
    assert_eq!(plan.steps[0].payer, holders[3].address);
    assert_eq!(plan.steps[1].payer, holders[2].address);
    // A payer that is not named never pays.
    case.payers = vec![holders[3].path.clone()];
    case.want = None;
    let plan = case.plan();
    assert_eq!(plan.sources.len(), 1);
    assert!(plan.skipped.iter().any(|s| s.reason == Skip::NoGas));
}

#[test]
fn a_source_no_payer_can_afford_is_left_out_and_everything_still_goes() {
    let holders = vec![holder(0, 300, 0), holder(1, 200, 0), holder(2, 0, 150_000)];
    // Max sends what can be sent: one authorization is affordable.
    let plan = Case::max(holders.clone()).plan();
    assert_eq!(legs(&plan), [(holders[0].address.clone(), 300)]);
    assert_eq!(plan.skipped.len(), 1);
    assert_eq!(plan.skipped[0].reason, Skip::NoGas);
    assert_eq!(plan.skipped[0].address, holders[1].address);
    // Asking for more says how much can go.
    assert_eq!(
        Case::token(holders.clone(), 400).problem(),
        Problem::InsufficientFunds {
            held: n(300),
            needed: n(400),
            gas: Some(n(150_000))
        }
    );
    // More than there is, with or without gas: only what is missing counts.
    assert_eq!(
        Case::token(holders.clone(), 501).problem(),
        Problem::InsufficientFunds {
            held: n(300),
            needed: n(501),
            gas: None
        }
    );
    // Nobody can pay at all: a gas payer problem, in plain data.
    let nobody = vec![holder(0, 12, 0), holder(1, 0, 0)];
    let problem = Case::token(nobody, 12).problem();
    assert_eq!(
        problem,
        Problem::NoGasPayer {
            held: n(0),
            needed: n(150_000)
        }
    );
    assert_eq!(
        serde_json::to_value(problem).unwrap(),
        serde_json::json!({"code": "no_gas_payer", "held": "0", "needed": "150000"})
    );
}

#[test]
fn a_self_paying_source_that_pays_for_others_keeps_what_its_own_transfer_needs() {
    // h1 pays 150_000 for h0's authorization and 1_000 for its own transfer.
    let holders = vec![holder(0, 300, 0), holder(1, 300, 150_999)];
    let case = Case::token(holders, 600);
    assert_eq!(
        case.problem(),
        Problem::InsufficientFunds {
            held: n(300),
            needed: n(600),
            gas: Some(n(150_000))
        }
    );
    let holders = vec![holder(0, 300, 0), holder(1, 300, 151_000)];
    let plan = Case::token(holders, 600).plan();
    assert_eq!(kinds(&plan), [Kind::Authorization, Kind::Transfer]);
    assert_eq!(plan.steps[1].payer, plan.steps[1].owner);
}

#[test]
fn methods_fall_back_from_authorization_to_permit_to_top_up() {
    let holders = vec![holder(0, 1_000, 300), holder(1, 0, NATIVE)];
    let mut case = Case::token(holders.clone(), 1_000);
    case.support = Support {
        authorization: false,
        permit: true,
    };
    let plan = case.plan();
    assert_eq!(kinds(&plan), [Kind::Permit, Kind::TransferFrom]);
    assert_eq!(plan.steps[1].after, [0]);
    assert_eq!(plan.steps[0].gas_limit, n(120_000));
    assert_eq!(plan.steps[1].payer, holders[1].address);
    assert_eq!(plan.steps[1].owner, holders[0].address);
    assert_eq!(plan.maximum_fee, n(240_000));
    assert!(!plan.steps[0].simulated);

    case.support = Support::default();
    let plan = case.plan();
    assert_eq!(kinds(&plan), [Kind::TopUp, Kind::Transfer]);
    // The exact missing native coin: the source's fee (1_000) less what it holds (300).
    assert_eq!(plan.steps[0].amount, n(700));
    assert_eq!(plan.steps[0].to, holders[0].address);
    assert_eq!(plan.steps[0].payer, holders[1].address);
    assert_eq!(plan.steps[0].owner, holders[1].address);
    assert_eq!(plan.steps[0].gas_limit, n(100));
    assert_eq!(plan.steps[1].after, [0]);
    assert_eq!(plan.steps[1].payer, holders[0].address);
    assert_eq!(plan.maximum_fee, n(1_100));
    assert!(plan.steps.iter().all(|s| s.simulated));
}

#[test]
fn without_gas_help_a_source_that_holds_no_coin_is_left_out() {
    let holders = vec![holder(0, 1_000, 0), holder(1, 500, NATIVE)];
    let mut case = Case::max(holders.clone());
    case.gas_help = false;
    let plan = case.plan();
    assert_eq!(legs(&plan), [(holders[1].address.clone(), 500)]);
    assert_eq!(plan.skipped[0].reason, Skip::NoGas);
}

#[test]
fn many_gasless_sources_are_all_topped_up_before_any_transfer_waits() {
    let mut holders: Vec<Holder> = (0..50).map(|i| holder(i, 100 + u64::from(i), 0)).collect();
    holders.push(holder(60, 0, NATIVE));
    let mut case = Case::max(holders);
    case.support = Support::default();
    let plan = case.plan();
    assert_eq!(plan.sources.len(), 50);
    assert_eq!(plan.steps.len(), 100);
    assert!(plan.steps[..50].iter().all(|s| s.kind == Kind::TopUp));
    assert!(plan.steps[50..].iter().all(|s| s.kind == Kind::Transfer));
    // The most valuable source goes first.
    assert_eq!(plan.sources[0].amount, n(149));
    for (i, step) in plan.steps.iter().enumerate() {
        assert!(step.after.iter().all(|d| *d < i));
    }
}

#[test]
fn native_coin_sources_pay_their_own_fee_and_spend_balance_minus_it() {
    let holders = vec![
        holder(0, 5_000, 5_000),
        holder(1, 1_000, 1_000),
        holder(2, 900, 900),
    ];
    let mut case = Case::token(holders.clone(), 3_500);
    case.native_asset = true;
    let plan = case.plan();
    assert_eq!(legs(&plan), [(holders[0].address.clone(), 3_500)]);
    assert_eq!(kinds(&plan), [Kind::Transfer]);
    assert_eq!(plan.gas_payers.len(), 0);
    assert_eq!(plan.maximum_fee, n(1_000));
    case.want = Some(4_000);
    assert_eq!(legs(&case.plan()), [(holders[0].address.clone(), 4_000)]);
    case.want = Some(4_001);
    assert_eq!(
        case.problem(),
        Problem::InsufficientFunds {
            held: n(4_000),
            needed: n(4_001),
            gas: None
        }
    );
    case.want = None;
    let plan = case.plan();
    assert_eq!(plan.amount, n(4_000));
    assert_eq!(plan.skipped.len(), 2);
    assert!(plan.skipped.iter().all(|s| s.reason == Skip::BelowMinimum));
}

#[test]
fn dust_that_costs_more_than_it_moves_is_skipped_when_its_worth_is_known() {
    // 1 coin = 2000 tokens; the token has 6 decimals, so one atomic unit is worth
    // 10^18 / 2000 / 10^6 wei = 500_000_000 wei.
    let holders = vec![holder(0, 1_000_000, NATIVE), holder(1, 1, NATIVE)];
    let mut case = Case::max(holders.clone());
    case.worth = Worth::new("2000", "1", 6);
    let worth = case.worth.clone().unwrap();
    assert_eq!(worth.wei(&n(1)), n(500_000_000));
    let plan = case.plan();
    // The fee is 1_000 wei: the dust of 1 atomic unit is worth 5e8, far above it.
    assert_eq!(plan.sources.len(), 2);
    // At a price making the fee a large share of the small source, it is skipped.
    case.worth = Worth::new("2000000000", "1", 6);
    let plan = case.plan();
    assert_eq!(legs(&plan), [(holders[0].address.clone(), 1_000_000)]);
    assert_eq!(plan.skipped[0].reason, Skip::FeeTooHigh);
    // Alone, it is there but not worth moving, which is not the same as nothing.
    let mut alone = Case::max(vec![holder(1, 1, NATIVE)]);
    alone.worth.clone_from(&case.worth);
    assert_eq!(alone.problem(), Problem::NotWorthFee { held: n(1) });
    // Without prices only the user's minimum (applied before planning) decides.
    case.worth = None;
    assert_eq!(case.plan().sources.len(), 2);
}

#[test]
fn held_back_sources_are_listed_and_never_used() {
    let mut holders = vec![
        holder(0, 500, NATIVE),
        holder(1, 300, NATIVE),
        holder(2, 200, NATIVE),
    ];
    holders[0].source = Err(Skip::Risk);
    holders[2].source = Err(Skip::Excluded);
    let plan = Case::max(holders.clone()).plan();
    assert_eq!(legs(&plan), [(holders[1].address.clone(), 300)]);
    let reasons: Vec<_> = plan.skipped.iter().map(|s| s.reason).collect();
    assert_eq!(reasons, [Skip::Risk, Skip::Excluded]);
    // The recipient itself is never a source.
    let mut own = holder(5, 100, NATIVE);
    own.address = RECIPIENT.into();
    let plan = Case::max(vec![own, holder(1, 300, NATIVE)]).plan();
    assert_eq!(plan.sources.len(), 1);
    assert_eq!(plan.skipped[0].reason, Skip::IsRecipient);
}

#[test]
fn the_fee_budget_limits_how_many_sources_are_used() {
    let holders: Vec<Holder> = (0..4).map(|i| holder(i, 100, NATIVE)).collect();
    let mut case = Case::max(holders);
    case.budget = Some(n(2_500));
    let plan = case.plan();
    assert_eq!(plan.sources.len(), 2);
    assert!(plan.maximum_fee <= n(2_500));
    assert_eq!(
        plan.skipped
            .iter()
            .filter(|s| s.reason == Skip::OverBudget)
            .count(),
        2
    );
    case.budget = Some(n(10));
    assert_eq!(
        case.problem(),
        Problem::FeeBudget {
            budget: n(10),
            needed: n(1_000)
        }
    );
}

#[test]
fn problems_are_structured() {
    assert_eq!(Case::token(vec![], 1).problem(), Problem::NoAddresses);
    let short = Case::token(vec![holder(0, 5, NATIVE), holder(1, 6, NATIVE)], 12);
    assert_eq!(
        short.problem(),
        Problem::InsufficientFunds {
            held: n(11),
            needed: n(12),
            gas: None
        }
    );
    assert_eq!(
        serde_json::to_value(Problem::NoAddresses).unwrap(),
        serde_json::json!({"code": "no_addresses"})
    );
}

#[test]
fn the_plan_round_trips_through_json_as_the_host_and_the_journal_expect() {
    let holders = vec![holder(0, 300, 300), holder(1, 100, 0), holder(2, 0, NATIVE)];
    let mut case = Case::token(holders, 400);
    case.support = Support::default();
    let plan = case.plan();
    let json = serde_json::to_value(&plan).unwrap();
    assert_eq!(json["mode"], "eip1559");
    assert_eq!(json["amount"], "400");
    assert_eq!(json["max_fee_per_gas"], "1");
    assert_eq!(json["steps"][0]["kind"], "top_up");
    assert_eq!(json["steps"][0]["gas_limit"], "100");
    assert_eq!(json["steps"][0]["simulated"], true);
    assert_eq!(json["steps"][2]["after"], serde_json::json!([0]));
    assert_eq!(json["sources"][0]["amount"], "300");
    assert!(
        json["gas_payers"][0]["path"]
            .as_str()
            .unwrap()
            .starts_with("m/")
    );
    let back: Plan = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(back, plan);
    let mut bad = json;
    bad["extra"] = serde_json::json!(1);
    assert!(serde_json::from_value::<Plan>(bad).is_err());
}

#[test]
fn support_matters_only_to_plans_with_sources_that_lack_gas() {
    let uses = |case: &Case| {
        let (amount, fee) = (n(1), n(1));
        uses_support(&case.input(&amount, &fee))
    };
    assert!(uses(&Case::token(
        vec![holder(0, 10, 0), holder(1, 0, NATIVE)],
        10
    )));
    assert!(!uses(&Case::token(vec![holder(0, 10, NATIVE)], 10)));
    let mut native = Case::token(vec![holder(0, 10, 0)], 10);
    native.native_asset = true;
    assert!(!uses(&native));
}

#[test]
fn worth_reads_plain_decimals_only() {
    assert!(Worth::new("2000.5", "1.00", 6).is_some());
    for bad in ["", "0", "-1", "1e3", "x", ".5", "1.2.3"] {
        assert!(Worth::new(bad, "1", 6).is_none(), "{bad}");
        assert!(Worth::new("1", bad, 6).is_none(), "{bad}");
    }
}

#[test]
fn the_data_fee_is_set_aside_wherever_a_transaction_is_paid_for() {
    let data_fees = DataFees {
        coin: n(10),
        transfer: n(20),
        authorization: n(30),
        permit: n(40),
        transfer_from: n(50),
    };
    let with = |case: Case| Case {
        data_fees: data_fees.clone(),
        ..case
    };
    // Everything of the coin: the balance less the gas and the data fee.
    let plan = with(Case {
        native_asset: true,
        ..Case::max(vec![holder(0, NATIVE, NATIVE)])
    })
    .plan();
    assert_eq!(plan.amount, n(NATIVE - 1_010));
    assert_eq!(plan.steps[0].data_fee, n(10));
    assert_eq!(plan.maximum_fee, n(1_010));
    // The expected fee counts the quote, not its margin.
    assert_eq!(plan.expected_fee, n(805));
    // Coin for the gas alone does not make an address pay for itself.
    let none = Support::default();
    let token = |native, support| {
        with(Case {
            support,
            ..Case::max(vec![holder(0, 500, native), holder(1, 0, NATIVE)])
        })
        .plan()
    };
    assert_eq!(kinds(&token(1_020, none)), [Kind::Transfer]);
    let plan = token(1_019, none);
    assert_eq!(kinds(&plan), [Kind::TopUp, Kind::Transfer]);
    assert_eq!(plan.steps[0].amount, n(1));
    assert_eq!(plan.maximum_fee, n(110 + 1_020));
    let signed = |authorization, permit| {
        token(
            0,
            Support {
                authorization,
                permit,
            },
        )
        .maximum_fee
    };
    assert_eq!(signed(true, false), n(150_030));
    assert_eq!(signed(false, true), n(240_090));
}
