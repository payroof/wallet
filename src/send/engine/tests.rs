use super::*;
use crate::derivation::KeyChain;
use crate::screening::ListKind;
use crate::send::run::Journal;
use crate::send::testing::{
    CHAIN, Chain, ETHER, Node, RECIPIENT, WORDS, own, payment, token_asset,
};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const BAD_PAYER: &str = "0x00000000000000000000000000000000000bad01";

/// A feed over a fixed list, counting the pages it handed out.
struct Listed {
    rest: VecDeque<Candidate>,
    sorted: bool,
    pages: Arc<AtomicUsize>,
    coin: Vec<Candidate>,
}

impl Feed for Listed {
    fn largest_first(&self) -> bool {
        self.sorted
    }
    fn next(&mut self, max: usize) -> crate::send::source::PageFuture<'_> {
        self.pages.fetch_add(1, Ordering::SeqCst);
        let count = max.min(self.rest.len());
        let page: Vec<Candidate> = self.rest.drain(..count).collect();
        Box::pin(std::future::ready(Ok(page)))
    }
    fn coin_holders(&self, max: usize, _: &[String]) -> anyhow::Result<Vec<Candidate>> {
        Ok(self.coin.iter().take(max).cloned().collect())
    }
}

fn candidate(index: usize, payers: &[&str]) -> Candidate {
    let (path, address) = payment(index);
    Candidate {
        path,
        address,
        payers: payers.iter().map(|p| (*p).to_string()).collect(),
        paid: None,
    }
}

struct Journal0;

impl Journal for Journal0 {
    fn record(&self, _: &str) -> bool {
        true
    }
}

/// A session over `count` payment addresses holding `balance(i)` tokens and no coin, and
/// the account's first own address holding 10 coins.
struct Setup {
    node: Node,
    pages: Arc<AtomicUsize>,
}

fn setup(count: usize, balance: impl Fn(usize) -> u128) -> Setup {
    let mut chain = Chain::new();
    chain.auto_mine = true;
    chain.native.insert(own(0).1, 10 * ETHER);
    for i in 0..count {
        chain.token.insert(payment(i).1, balance(i));
    }
    Setup {
        node: Node::start(chain),
        pages: Arc::new(AtomicUsize::new(0)),
    }
}

async fn engine(
    setup: &Setup,
    asset: &str,
    candidates: Vec<Candidate>,
    sorted: bool,
    settings: Settings,
    list: AddressList,
) -> Engine {
    engine_knowing(setup, asset, candidates, sorted, settings, list, Vec::new()).await
}

/// The same, over a feed that knows which addresses hold coin.
async fn engine_knowing(
    setup: &Setup,
    asset: &str,
    candidates: Vec<Candidate>,
    sorted: bool,
    settings: Settings,
    list: AddressList,
    coin: Vec<Candidate>,
) -> Engine {
    Engine::open(Open {
        endpoint: setup.node.url(),
        chain: CHAIN.parse().unwrap(),
        asset: asset.parse().unwrap(),
        mode: Mode::Eip1559,
        development: true,
        slot: 0,
        own: vec![own(0)],
        feed: Box::new(Listed {
            rest: candidates.into(),
            sorted,
            pages: setup.pages.clone(),
            coin,
        }),
        settings,
        list,
        prices: None,
        decimals: 6,
    })
    .await
    .unwrap()
}

fn small_pages() -> Settings {
    Settings {
        scan_batch: 4,
        ..Settings::default()
    }
}

fn everything() -> Request {
    Request {
        to: RECIPIENT.into(),
        amount: None,
        all: true,
        prefer: None,
    }
}

fn amount(value: &str) -> Request {
    Request {
        to: RECIPIENT.into(),
        amount: Some(value.into()),
        all: false,
        prefer: None,
    }
}

fn plan_of(planned: Planned) -> Plan {
    match planned {
        Planned::Plan { plan, .. } => *plan,
        Planned::Problem(problem) => panic!("{problem:?}"),
    }
}

async fn execute(engine: &Engine) -> crate::send::run::Progress {
    let mut run = engine.start().unwrap();
    let keys = KeyChain::new(WORDS, "").unwrap();
    for _ in 0..40 {
        let progress = run.advance(&keys, &Journal0).await.unwrap();
        if progress.finished {
            return progress;
        }
    }
    panic!("the run did not finish");
}

#[tokio::test]
async fn everything_from_many_payment_addresses_without_gas_is_topped_up_and_sent() {
    let s = setup(50, |i| 1_000 + u128::try_from(i).unwrap());
    let candidates = (0..50).map(|i| candidate(i, &[])).collect();
    let mut engine = engine(
        &s,
        &token_asset(),
        candidates,
        true,
        small_pages(),
        AddressList::default(),
    )
    .await;
    let planned = engine.plan(&everything()).await.unwrap();
    let Planned::Plan { plan, more } = planned else {
        panic!("a plan")
    };
    assert!(!more);
    let total: u128 = (0..50u128).map(|i| 1_000 + i).sum();
    assert_eq!(plan.amount, BigUint::from(total));
    assert_eq!(plan.sources.len(), 50);
    // A token without signature standards: a top-up and a transfer per source, all paid
    // for by the one own address that holds coin.
    assert_eq!(plan.steps.len(), 100);
    assert_eq!(plan.gas_payers.len(), 1);
    assert_eq!(plan.gas_payers[0].address, own(0).1);
    // The largest balance goes first.
    assert_eq!(plan.sources[0].address, payment(49).1);
    let progress = execute(&engine).await;
    assert_eq!((progress.confirmed, progress.failed), (100, 0));
    let chain = s.node.chain();
    assert_eq!(chain.token[RECIPIENT], total);
    assert!((0..50).all(|i| chain.token[&payment(i).1] == 0));
}

#[tokio::test]
async fn a_partial_send_reads_and_uses_only_the_sources_it_needs() {
    let s = setup(40, |i| 1_000 - u128::try_from(i).unwrap());
    let candidates = (0..40).map(|i| candidate(i, &[])).collect();
    let mut engine = engine(
        &s,
        &token_asset(),
        candidates,
        true,
        small_pages(),
        AddressList::default(),
    )
    .await;
    // 1_000 + 999 + 998 = 2_997: three sources, the last one partly. Four are read (one page).
    let plan = plan_of(engine.plan(&amount("2500")).await.unwrap());
    assert_eq!(plan.amount, BigUint::from(2_500u32));
    assert_eq!(plan.sources.len(), 3);
    assert_eq!(plan.sources[2].amount, BigUint::from(501u32));
    assert_eq!(
        s.pages.load(Ordering::SeqCst),
        1,
        "one page of four was enough"
    );
    assert!(engine.found().len() <= 5);
    let progress = execute(&engine).await;
    assert_eq!(progress.failed, 0);
    let chain = s.node.chain();
    assert_eq!(chain.token[RECIPIENT], 2_500);
    assert_eq!(chain.token[&payment(2).1], 497);
    assert_eq!(chain.token[&payment(3).1], 997);
}

#[tokio::test]
async fn asking_for_more_than_the_account_holds_says_how_much_can_go() {
    let s = setup(3, |_| 100);
    let candidates = (0..3).map(|i| candidate(i, &[])).collect();
    let mut engine = engine(
        &s,
        &token_asset(),
        candidates,
        true,
        small_pages(),
        AddressList::default(),
    )
    .await;
    match engine.plan(&amount("301")).await.unwrap() {
        Planned::Problem(Problem::InsufficientFunds { held, needed, gas }) => {
            assert_eq!(
                (held, needed),
                (BigUint::from(300u32), BigUint::from(301u32))
            );
            assert_eq!(gas, None);
        }
        _ => panic!("expected insufficient funds"),
    }
    assert!(
        engine.start().is_err(),
        "a problem leaves nothing to confirm"
    );
}

#[tokio::test]
async fn an_excluded_source_is_left_out_and_planning_goes_on_without_it() {
    let s = setup(3, |_| 100);
    let candidates = (0..3).map(|i| candidate(i, &[])).collect();
    let mut engine = engine(
        &s,
        &token_asset(),
        candidates,
        true,
        small_pages(),
        AddressList::default(),
    )
    .await;
    let plan = plan_of(engine.plan(&everything()).await.unwrap());
    assert_eq!(plan.sources.len(), 3);
    engine.choose(&payment(1).0, Some(false)).unwrap();
    assert!(engine.plan_ref().is_none(), "a choice makes the plan stale");
    let plan = plan_of(engine.plan(&everything()).await.unwrap());
    assert_eq!(plan.sources.len(), 2);
    assert!(plan.sources.iter().all(|s| s.address != payment(1).1));
    assert_eq!(plan.skipped[0].reason, Skip::Excluded);
    assert!(engine.choose("m/44'/60'/0'/1/99", Some(true)).is_err());
    execute(&engine).await;
    assert_eq!(s.node.chain().token[&payment(1).1], 100);
    assert_eq!(s.node.chain().token[RECIPIENT], 200);
}

#[tokio::test]
async fn a_source_paid_by_a_flagged_payer_is_held_back_until_the_user_includes_it() {
    let s = setup(3, |_| 100);
    let candidates = vec![
        candidate(0, &[]),
        candidate(1, &[BAD_PAYER]),
        candidate(2, &[]),
    ];
    let mut list = AddressList::default();
    list.set(BAD_PAYER, ListKind::Deny, "chargeback").unwrap();
    let mut engine = engine(&s, &token_asset(), candidates, true, small_pages(), list).await;
    let plan = plan_of(engine.plan(&everything()).await.unwrap());
    assert_eq!(plan.sources.len(), 2);
    assert!(plan.sources.iter().all(|s| s.address != payment(1).1));
    let held = plan
        .skipped
        .iter()
        .find(|s| s.address == payment(1).1)
        .unwrap();
    assert_eq!(held.reason, Skip::Risk);
    let view = engine.view(&Filter::default()).unwrap();
    let row = view
        .rows
        .iter()
        .find(|r| r.address == payment(1).1)
        .unwrap();
    assert_eq!(row.risk, crate::screening::Level::Blocked);
    assert!(!row.included && row.overridable);
    assert_eq!(row.skipped, Some(Skip::Risk));
    // Overriding includes it.
    engine.choose(&payment(1).0, Some(true)).unwrap();
    let plan = plan_of(engine.plan(&everything()).await.unwrap());
    assert_eq!(plan.sources.len(), 3);
}

#[tokio::test]
async fn an_unsorted_feed_is_read_to_its_end_and_everything_still_goes_largest_first() {
    let s = setup(10, |i| 100 + u128::try_from(i).unwrap());
    let candidates = (0..10).map(|i| candidate(i, &[])).collect();
    let mut engine = engine(
        &s,
        &token_asset(),
        candidates,
        false,
        small_pages(),
        AddressList::default(),
    )
    .await;
    let plan = plan_of(engine.plan(&amount("105")).await.unwrap());
    // Without an order the feed is read in full (3 pages of 4, then the end) to find the
    // largest, which then covers the amount alone.
    assert_eq!(plan.sources.len(), 1);
    assert_eq!(plan.sources[0].address, payment(9).1);
    assert!(s.pages.load(Ordering::SeqCst) >= 3);
}

#[tokio::test]
async fn the_cap_on_sources_bounds_one_plan_and_says_there_is_more() {
    let s = setup(30, |_| 100);
    let candidates = (0..30).map(|i| candidate(i, &[])).collect();
    let settings = Settings {
        scan_batch: 5,
        max_sources: 10,
        ..Settings::default()
    };
    let mut engine = engine(
        &s,
        &token_asset(),
        candidates,
        true,
        settings,
        AddressList::default(),
    )
    .await;
    let Planned::Plan { plan, more } = engine.plan(&everything()).await.unwrap() else {
        panic!("a plan")
    };
    assert_eq!(plan.sources.len(), 10);
    assert!(more);
    assert!(engine.found().len() <= 11);
    execute(&engine).await;
    // Sending again takes the next ones: the earlier ones are empty now.
    let Planned::Plan { plan, .. } = engine.plan(&everything()).await.unwrap() else {
        panic!("a plan")
    };
    assert_eq!(plan.sources.len(), 10);
    assert!(
        plan.sources
            .iter()
            .all(|s| s.amount == BigUint::from(100u32))
    );
}

/// No own address holds coin; payment addresses 0..3 hold only tokens and 3 only coin, as
/// after three token sales and one in the coin.
fn sold_for_the_coin() -> Setup {
    let s = setup(3, |_| 100);
    let mut chain = s.node.chain();
    chain.native.clear();
    chain.native.insert(payment(3).1, ETHER);
    drop(chain);
    s
}

#[tokio::test]
async fn a_payment_in_the_coin_pays_the_gas_of_the_token_payments() {
    for sorted in [true, false] {
        let s = sold_for_the_coin();
        let candidates = (0..4).map(|i| candidate(i, &[])).collect();
        let list = AddressList::default();
        let mut engine = engine(&s, &token_asset(), candidates, sorted, small_pages(), list).await;
        for request in [amount("250"), everything()] {
            let plan = plan_of(engine.plan(&request).await.unwrap());
            assert_eq!(plan.gas_payers.len(), 1);
            assert_eq!(plan.gas_payers[0].address, payment(3).1);
            assert_eq!(plan.sources.len(), 3);
            assert_eq!(plan.skipped, []);
        }
        // It is no source of the token, so it is not shown as one.
        assert_eq!(engine.view(&Filter::default()).unwrap().rows.len(), 3);
        assert_eq!(execute(&engine).await.failed, 0);
        assert_eq!(s.node.chain().token[RECIPIENT], 300);
    }
}

#[tokio::test]
async fn the_known_holders_of_the_coin_pay_without_reading_every_address() {
    let s = sold_for_the_coin();
    let candidates = || (0..3).map(|i| candidate(i, &[])).collect::<Vec<_>>();
    let capped = Settings {
        max_sources: 2,
        ..small_pages()
    };
    // The holder of the coin comes after the cap: only the feed can name it.
    let list = AddressList::default();
    let coin = vec![candidate(3, &[])];
    let mut knowing =
        engine_knowing(&s, &token_asset(), candidates(), true, capped, list, coin).await;
    let plan = plan_of(knowing.plan(&amount("100")).await.unwrap());
    assert_eq!(plan.gas_payers[0].address, payment(3).1);
    // Once its coin is gone it cannot pay, and planning again says so.
    s.node.chain().native.clear();
    assert!(matches!(
        knowing.plan(&amount("100")).await.unwrap(),
        Planned::Problem(Problem::NoGasPayer { .. })
    ));
}

#[tokio::test]
async fn the_user_picks_a_payment_address_to_pay_the_gas() {
    let s = sold_for_the_coin();
    s.node.chain().native.insert(own(0).1, 10 * ETHER);
    s.node.chain().native.insert(payment(4).1, 2 * ETHER);
    let candidates = (0..3).map(|i| candidate(i, &[])).collect();
    let coin = vec![candidate(4, &[]), candidate(3, &[])];
    let list = AddressList::default();
    let mut engine = engine_knowing(
        &s,
        &token_asset(),
        candidates,
        true,
        small_pages(),
        list,
        coin,
    )
    .await;
    let offered: Vec<String> = engine
        .payers()
        .await
        .unwrap()
        .into_iter()
        .map(|p| p.address)
        .collect();
    assert_eq!(offered, [own(0).1, payment(4).1, payment(3).1]);
    // Left to the wallet, the address with the most coin pays.
    let plan = plan_of(engine.plan(&everything()).await.unwrap());
    assert_eq!(plan.gas_payers[0].address, own(0).1);
    let choose = |chain: &str, path: String| {
        let mut settings = small_pages();
        let edit = json!({"op": "set_gas_payers", "chain": chain, "slot": 0, "paths": [path]});
        settings
            .edit(serde_json::from_value(edit).unwrap())
            .unwrap();
        settings
    };
    engine.set_settings(choose(CHAIN, payment(3).0));
    let plan = plan_of(engine.plan(&everything()).await.unwrap());
    assert_eq!(plan.gas_payers.len(), 1);
    assert_eq!(plan.gas_payers[0].address, payment(3).1);
    // A choice for another network changes nothing here.
    engine.set_settings(choose("eip155:1", payment(3).0));
    let plan = plan_of(engine.plan(&everything()).await.unwrap());
    assert_eq!(plan.gas_payers[0].address, own(0).1);
}

#[tokio::test]
async fn a_flagged_payment_in_the_coin_pays_for_nobody() {
    let s = sold_for_the_coin();
    let mut candidates: Vec<Candidate> = (0..3).map(|i| candidate(i, &[])).collect();
    candidates.push(candidate(3, &[BAD_PAYER]));
    let mut list = AddressList::default();
    list.set(BAD_PAYER, ListKind::Deny, "chargeback").unwrap();
    let mut engine = engine(&s, &token_asset(), candidates, true, small_pages(), list).await;
    assert!(matches!(
        engine.plan(&everything()).await.unwrap(),
        Planned::Problem(Problem::NoGasPayer { .. })
    ));
}

#[tokio::test]
async fn the_native_coin_is_sent_from_every_address_that_holds_it() {
    let mut chain = Chain::new();
    chain.auto_mine = true;
    chain.native.insert(own(0).1, ETHER);
    for i in 0..4 {
        chain.native.insert(payment(i).1, ETHER / 10);
    }
    let s = Setup {
        node: Node::start(chain),
        pages: Arc::new(AtomicUsize::new(0)),
    };
    let candidates = (0..4).map(|i| candidate(i, &[])).collect();
    // Prices make the coin worth itself: the dust rule needs none for the coin.
    let mut engine = engine(
        &s,
        &format!("{CHAIN}/slip44:60"),
        candidates,
        true,
        small_pages(),
        AddressList::default(),
    )
    .await;
    let plan = plan_of(engine.plan(&everything()).await.unwrap());
    assert_eq!(plan.sources.len(), 5);
    assert_eq!(plan.gas_payers.len(), 0);
    assert!(plan.steps.iter().all(|s| s.payer == s.owner));
    let progress = execute(&engine).await;
    assert_eq!(progress.failed, 0);
    let received = s.node.chain().native[RECIPIENT];
    assert_eq!(BigUint::from(received), plan.amount);
}

#[tokio::test]
async fn a_fee_above_the_users_cap_is_a_problem_not_a_plan() {
    let s = setup(1, |_| 100);
    let settings = Settings {
        max_fee_per_gas: Some("1".into()),
        ..Settings::default()
    };
    let mut engine = engine(
        &s,
        &token_asset(),
        vec![candidate(0, &[])],
        true,
        settings,
        AddressList::default(),
    )
    .await;
    assert!(matches!(
        engine.plan(&everything()).await.unwrap(),
        Planned::Problem(Problem::FeeAboveCap { .. })
    ));
}

#[tokio::test]
async fn a_step_can_be_edited_where_it_is_safe_and_only_there() {
    let s = setup(2, |_| 100);
    let candidates = (0..2).map(|i| candidate(i, &[])).collect();
    let mut engine = engine(
        &s,
        &token_asset(),
        candidates,
        true,
        small_pages(),
        AddressList::default(),
    )
    .await;
    let plan = plan_of(engine.plan(&everything()).await.unwrap());
    let before = plan.maximum_fee.clone();
    engine
        .edit_step(
            0,
            &StepEdit {
                gas_limit: Some(40_000),
                payer_path: None,
            },
        )
        .unwrap();
    let edited = engine.plan_ref().unwrap();
    assert_eq!(edited.steps[0].gas_limit, BigUint::from(40_000u32));
    assert!(edited.maximum_fee > before);
    assert!(!edited.steps[0].simulated);
    for bad in [
        StepEdit {
            gas_limit: Some(1),
            payer_path: None,
        },
        StepEdit {
            gas_limit: Some(u32::MAX),
            payer_path: None,
        },
        // A transfer pays its own gas: it has no other payer.
        StepEdit {
            gas_limit: None,
            payer_path: Some(own(0).0),
        },
    ] {
        let index = if bad.payer_path.is_some() { 2 } else { 0 };
        assert!(engine.edit_step(index, &bad).is_err());
    }
    assert!(
        engine
            .edit_step(
                99,
                &StepEdit {
                    gas_limit: Some(40_000),
                    payer_path: None
                }
            )
            .is_err()
    );
    // A payer that cannot afford the gas is refused.
    assert!(
        engine
            .edit_step(
                0,
                &StepEdit {
                    gas_limit: Some(3_000_000),
                    payer_path: None
                }
            )
            .is_ok()
    );
    assert!(
        engine
            .edit_step(
                0,
                &StepEdit {
                    gas_limit: None,
                    payer_path: Some(payment(0).0)
                }
            )
            .is_err()
    );
}

#[tokio::test]
async fn the_request_is_checked_before_the_chain_is_read() {
    let s = setup(1, |_| 100);
    let mut engine = engine(
        &s,
        &token_asset(),
        vec![candidate(0, &[])],
        true,
        small_pages(),
        AddressList::default(),
    )
    .await;
    s.node.chain().calls.clear();
    for request in [
        Request {
            to: "0x12".into(),
            amount: Some("1".into()),
            all: false,
            prefer: None,
        },
        Request {
            to: RECIPIENT.into(),
            amount: Some("0".into()),
            all: false,
            prefer: None,
        },
        Request {
            to: RECIPIENT.into(),
            amount: Some("01".into()),
            all: false,
            prefer: None,
        },
        Request {
            to: "0x0000000000000000000000000000000000000000".into(),
            amount: Some("1".into()),
            all: false,
            prefer: None,
        },
        Request {
            to: crate::send::testing::TOKEN.into(),
            amount: Some("1".into()),
            all: false,
            prefer: None,
        },
        Request {
            to: RECIPIENT.into(),
            amount: None,
            all: false,
            prefer: None,
        },
        Request {
            to: RECIPIENT.into(),
            amount: Some("1".into()),
            all: true,
            prefer: None,
        },
    ] {
        assert!(engine.plan(&request).await.is_err(), "{request:?}");
    }
    assert_eq!(s.node.chain().calls.len(), 0);
    let mut unknown = amount("1");
    unknown.prefer = Some("m/44'/60'/9'/0/0".into());
    assert!(engine.plan(&unknown).await.is_err());
    // A node on another chain is refused after the identity check.
    s.node.chain().chain_id = 1;
    assert!(engine.plan(&amount("1")).await.is_err());
}

#[tokio::test]
async fn a_top_up_carries_the_gas_the_network_asks_for() {
    let s = setup(1, |_| 1_000);
    s.node.chain().coin_gas = 22_000;
    let candidates = vec![candidate(0, &[])];
    let mut engine = engine(
        &s,
        &token_asset(),
        candidates,
        true,
        small_pages(),
        AddressList::default(),
    )
    .await;
    let plan = plan_of(engine.plan(&everything()).await.unwrap());
    assert_eq!(plan.steps[0].kind, Kind::TopUp);
    assert_eq!(plan.steps[0].gas_limit, BigUint::from(27_500u32));
    assert_eq!(execute(&engine).await.failed, 0);
}

#[tokio::test]
async fn on_an_op_stack_network_the_data_fee_is_kept_for_the_coin_and_for_top_ups() {
    let data_fee = 5_000_000_000_000;
    let s = setup(2, |_| 1_000);
    s.node.chain().data_fee = Some(data_fee);
    let candidates = || (0..2).map(|i| candidate(i, &[])).collect::<Vec<_>>();
    let list = AddressList::default;
    let mut tokens = engine(
        &s,
        &token_asset(),
        candidates(),
        true,
        small_pages(),
        list(),
    )
    .await;
    let plan = plan_of(tokens.plan(&everything()).await.unwrap());
    assert_eq!(plan.steps.len(), 4);
    assert!(
        plan.steps
            .iter()
            .all(|step| step.data_fee == BigUint::from(2 * data_fee))
    );
    let progress = execute(&tokens).await;
    assert_eq!((progress.confirmed, progress.failed), (4, 0));
    assert_eq!(s.node.chain().token[RECIPIENT], 2_000);

    let coin = format!("{CHAIN}/slip44:60");
    let mut coins = engine(&s, &coin, candidates(), true, small_pages(), list()).await;
    plan_of(coins.plan(&everything()).await.unwrap());
    let progress = execute(&coins).await;
    assert_eq!(progress.failed, 0);
    assert!(s.node.chain().native[RECIPIENT] > 9 * ETHER);
}

#[test]
fn request_json_rejects_unknown_fields() {
    assert!(serde_json::from_str::<Request>(r#"{"to":"0x1","all":true}"#).is_ok());
    assert!(serde_json::from_str::<Request>(r#"{"to":"0x1","all":true,"x":1}"#).is_err());
    assert!(serde_json::from_str::<StepEdit>(r#"{"gas_limit":1,"x":1}"#).is_err());
}
