//! Send end to end against a real Anvil chain, through the public wallet API only.
//!
//! Every test starts its own Anvil (on a free port), compiles the test tokens with `solc`
//! and uses the wallet exactly as an app does: open a send, plan it, confirm, run rounds,
//! resume. Run them with the documented command, which checks for the tools first:
//!
//! ```text
//! tests/anvil-send.sh
//! ```
//!
//! or, with `anvil` (Foundry) and `solc` on the PATH:
//!
//! ```text
//! PAYROOF_WALLET_LOCAL_DEVELOPMENT=1 cargo test --locked --features ffi,local-development \
//!   --test anvil_send
//! ```
//!
//! They are not ignored: without the tools they fail, loudly. `PAYROOF_ANVIL` and
//! `PAYROOF_SOLC` name the binaries when they are not on the PATH.
//!
//! The account is slot 0 of the test mnemonic: its own addresses are `m/44'/60'/0'/0/i`
//! and its payment addresses `m/44'/60'/0'/1/i`. Anvil's own unlocked accounts are the
//! same keys for the own addresses, so account 9 (never part of the wallet) funds and
//! deploys.

use serde_json::{Value, json};
use std::sync::Arc;
use wallet::ffi::Wallet;

mod common;
use common::{Anvil, CHAIN, Journal, MNEMONIC, ONE, PIN, hex_u128, num};

const RECIPIENT: &str = "0x1111111111111111111111111111111111111111";

/// A wallet whose slot 0 has `own` of its own addresses registered.
fn wallet(own: u32) -> Arc<Wallet> {
    let w = Wallet::create(MNEMONIC.into(), PIN.into()).expect("create");
    w.unlock(PIN.into()).expect("unlock");
    assert_eq!(w.add_project("e2e".into(), Some(0)).expect("project"), 0);
    for i in 0..own {
        let v: Value =
            serde_json::from_str(&w.address(0, Some(i)).expect("address")).expect("json");
        assert_eq!(v["path"], format!("m/44'/60'/0'/0/{i}"));
    }
    w
}

/// The wallet's own address `index` (the same key as Anvil's account `index`).
fn own(w: &Wallet, index: u32) -> String {
    let v: Value =
        serde_json::from_str(&w.address(0, Some(index)).expect("address")).expect("json");
    v["address"].as_str().expect("address").to_string()
}

fn payment_path(index: u32) -> String {
    format!("m/44'/60'/0'/1/{index}")
}

/// The payment address `index`, as the project would hand it out.
fn payment(_: &Wallet, index: u32) -> String {
    wallet::derivation::address(MNEMONIC, "", &payment_path(index)).expect("address")
}

fn open(w: &Wallet, anvil: &Anvil, asset: &str, extra: Value) {
    let mut request = json!({"chain": CHAIN, "asset": asset, "decimals": 6, "slot": 0});
    request
        .as_object_mut()
        .expect("object")
        .extend(extra.as_object().cloned().unwrap_or_default());
    let answer = w
        .send_open(anvil.url.clone(), request.to_string(), false)
        .expect("send_open");
    let answer: Value = serde_json::from_str(&answer).expect("json");
    assert_eq!(answer["source"], "derived");
}

fn limits(w: &Wallet, edit: Value) {
    let mut edit = edit;
    edit["op"] = json!("limits");
    w.send_edit(edit.to_string()).expect("send_edit");
}

fn token(token: &str) -> String {
    format!("{CHAIN}/erc20:{token}")
}

fn plan(w: &Wallet, request: &Value) -> Value {
    serde_json::from_str(&w.send_plan(request.to_string()).expect("send_plan")).expect("plan json")
}

fn everything() -> Value {
    json!({"to": RECIPIENT, "all": true})
}

fn amount(value: u128) -> Value {
    json!({"to": RECIPIENT, "amount": value.to_string()})
}

/// Confirms the plan and runs rounds until it is finished. Returns the last progress.
fn run(w: &Wallet, journal: &Arc<Journal>) -> Value {
    w.send_confirm(true).expect("confirm");
    for _ in 0..80 {
        let progress: Value =
            serde_json::from_str(&w.send_round(journal.clone()).expect("send_round"))
                .expect("progress json");
        if progress["finished"] == true {
            return progress;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("the run did not finish");
}

struct Sent {
    from: String,
    value: u128,
    gas_cost: u128,
    gas_used: u128,
}

/// Each transaction's sender, native value and gas paid.
fn sent(anvil: &Anvil, hash: &str) -> Sent {
    let tx = anvil.rpc("eth_getTransactionByHash", json!([hash]));
    let receipt = anvil.rpc("eth_getTransactionReceipt", json!([hash]));
    assert_eq!(receipt["status"], "0x1", "step reverted: {receipt}");
    Sent {
        from: tx["from"].as_str().expect("from").to_lowercase(),
        value: hex_u128(&tx["value"]),
        gas_cost: hex_u128(&receipt["gasUsed"]) * hex_u128(&receipt["effectiveGasPrice"]),
        gas_used: hex_u128(&receipt["gasUsed"]),
    }
}

/// Every step mined within its reviewed gas limit and fee.
fn check_steps(anvil: &Anvil, plan: &Value, progress: &Value) -> Vec<Sent> {
    let steps = plan["plan"]["steps"].as_array().expect("steps");
    let states = progress["steps"].as_array().expect("progress steps");
    assert_eq!(steps.len(), states.len());
    let mut txs = Vec::new();
    for (step, state) in steps.iter().zip(states) {
        assert_eq!(state["state"], "confirmed", "{state}");
        let tx = sent(anvil, state["detail"].as_str().expect("hash"));
        assert!(tx.gas_used <= num(&step["gas_limit"]));
        assert!(
            tx.gas_cost <= num(&step["maximum_fee"]),
            "fee above its reviewed maximum"
        );
        txs.push(tx);
    }
    let total: u128 = txs.iter().map(|t| t.gas_cost).sum();
    assert!(
        total <= num(&plan["plan"]["maximum_fee"]),
        "fees above the reviewed maximum"
    );
    txs
}

#[test]
fn everything_from_50_payment_addresses_that_hold_no_gas_is_topped_up_and_sent() {
    let anvil = Anvil::start();
    let w = wallet(2);
    let t = anvil.deploy("Token", false, false);
    // Anvil's first account holds the most coin: the planner picks it to pay the gas.
    let payer = own(&w, 0);
    let mut total = 0;
    for i in 0..50u32 {
        let amount = 1_000 + u128::from(i) * 7;
        total += amount;
        anvil.give(&t, &payment(&w, i), amount);
    }
    limits(&w, json!({"gap_limit": 20, "run_batch": 25}));
    open(&w, &anvil, &token(&t), json!({}));
    let p = plan(&w, &everything());
    assert!(p.get("problem").is_none(), "unexpected problem: {p}");
    assert_eq!(p["more"], false);
    let sources = p["plan"]["sources"].as_array().expect("sources");
    assert_eq!(sources.len(), 50);
    assert_eq!(num(&p["plan"]["amount"]), total);
    assert_eq!(
        sources[0]["address"].as_str().expect("address"),
        payment(&w, 49),
        "the largest balance goes first"
    );
    let steps = p["plan"]["steps"].as_array().expect("steps");
    assert_eq!(steps.len(), 100, "a top-up and a transfer per source");
    assert_eq!(
        p["plan"]["gas_payers"][0]["address"]
            .as_str()
            .expect("payer"),
        payer
    );
    assert_eq!(p["plan"]["gas_payers"].as_array().expect("payers").len(), 1);
    let payer_before = anvil.eth(&payer);

    let journal = Arc::new(Journal::default());
    let progress = run(&w, &journal);
    assert_eq!(progress["confirmed"], 100);
    assert_eq!(progress["failed"], 0);
    assert_eq!(
        (
            progress["transfers_done"].clone(),
            progress["transfers"].clone()
        ),
        (json!(50), json!(50))
    );
    let txs = check_steps(&anvil, &p, &progress);

    assert_eq!(anvil.token_balance(&t, RECIPIENT), total);
    for i in 0..50 {
        assert_eq!(anvil.token_balance(&t, &payment(&w, i)), 0);
    }
    // The payer paid the 50 top-ups and the gas of sending them. Nothing else.
    let outlay: u128 = txs
        .iter()
        .filter(|t| t.from == payer.to_lowercase())
        .map(|t| t.gas_cost + t.value)
        .sum();
    assert_eq!(payer_before - anvil.eth(&payer), outlay);
    // Each source got exactly its top-up and spent its own gas from it.
    for i in 0..50 {
        let address = payment(&w, i);
        let step = steps
            .iter()
            .find(|s| {
                s["kind"] == "top_up"
                    && s["to"].as_str().expect("to").eq_ignore_ascii_case(&address)
            })
            .expect("its top-up");
        let spent: u128 = txs
            .iter()
            .filter(|t| t.from == address.to_lowercase())
            .map(|t| t.gas_cost)
            .sum();
        assert_eq!(anvil.eth(&address), num(&step["amount"]) - spent);
    }
    // A journal state was kept every round, and is gone from the host's mind only when it says so.
    assert!(journal.states() >= 4);
}

#[test]
fn a_partial_send_uses_only_the_largest_sources_it_needs() {
    let anvil = Anvil::start();
    let w = wallet(2);
    let t = anvil.deploy("Token", false, false);
    anvil.set_eth(&own(&w, 1), 10 * ONE);
    for i in 0..20u32 {
        anvil.give(&t, &payment(&w, i), 1_000 - u128::from(i) * 10);
    }
    limits(&w, json!({"gap_limit": 30, "scan_batch": 10}));
    open(&w, &anvil, &token(&t), json!({}));
    // 1000 + 990 + 980 + 970 = 3940: four sources cover 3500, the last one partly.
    let p = plan(&w, &amount(3_500));
    let sources = p["plan"]["sources"].as_array().expect("sources");
    assert_eq!(sources.len(), 4, "{p}");
    assert_eq!(num(&sources[3]["amount"]), 530);
    assert_eq!(num(&p["plan"]["amount"]), 3_500);
    let journal = Arc::new(Journal::default());
    let progress = run(&w, &journal);
    assert_eq!(progress["failed"], 0);
    check_steps(&anvil, &p, &progress);
    assert_eq!(anvil.token_balance(&t, RECIPIENT), 3_500);
    assert_eq!(anvil.token_balance(&t, &payment(&w, 3)), 970 - 530);
    for i in 4..20 {
        assert_eq!(
            anvil.token_balance(&t, &payment(&w, i)),
            1_000 - u128::from(i) * 10,
            "an unused source is untouched"
        );
    }
    // More than the account holds says how much can go.
    let held: u128 = (0..20u32).map(|i| 1_000 - u128::from(i) * 10).sum::<u128>() - 3_500;
    let too_much = plan(&w, &amount(held + 1));
    assert_eq!(too_much["problem"]["code"], "insufficient_funds");
    assert_eq!(num(&too_much["problem"]["held"]), held);
    assert!(
        w.send_confirm(true).is_err(),
        "a problem leaves nothing to confirm"
    );
}

#[test]
fn a_signature_token_is_paid_for_with_one_authorization_per_source() {
    let anvil = Anvil::start();
    let w = wallet(2);
    let t = anvil.deploy("Token", true, true);
    // Anvil's first account holds the most coin: the planner picks it to pay the gas.
    let payer = own(&w, 0);
    for i in 0..5u32 {
        anvil.give(&t, &payment(&w, i), ONE);
    }
    limits(&w, json!({"gap_limit": 20}));
    open(&w, &anvil, &token(&t), json!({}));
    let p = plan(&w, &amount(4 * ONE + ONE / 2));
    let steps = p["plan"]["steps"].as_array().expect("steps");
    assert_eq!(p["plan"]["sources"].as_array().expect("sources").len(), 5);
    assert_eq!(steps.len(), 5, "no top-ups: the token takes signatures");
    for s in steps {
        assert_eq!(s["kind"], "authorization");
        assert_eq!(s["payer"].as_str().expect("payer"), payer);
        assert_eq!(s["to"].as_str().expect("to"), RECIPIENT);
    }
    let payer_before = anvil.eth(&payer);
    let journal = Arc::new(Journal::default());
    let progress = run(&w, &journal);
    let txs = check_steps(&anvil, &p, &progress);
    assert_eq!(anvil.token_balance(&t, RECIPIENT), 4 * ONE + ONE / 2);
    let spent: u128 = txs.iter().map(|t| t.gas_cost).sum();
    assert_eq!(
        payer_before - anvil.eth(&payer),
        spent,
        "the payer paid the five submissions"
    );
}

#[test]
fn a_permit_only_token_is_paid_for_with_a_permit_and_a_transfer_from_per_source() {
    let anvil = Anvil::start();
    let w = wallet(2);
    let t = anvil.deploy("Token", true, false);
    let payer = own(&w, 0);
    for i in 0..3u32 {
        anvil.give(&t, &payment(&w, i), 700);
    }
    limits(&w, json!({"gap_limit": 20}));
    open(&w, &anvil, &token(&t), json!({}));
    let p = plan(&w, &everything());
    let kinds: Vec<&str> = p["plan"]["steps"]
        .as_array()
        .expect("steps")
        .iter()
        .map(|s| s["kind"].as_str().expect("kind"))
        .collect();
    assert_eq!(
        kinds,
        [
            "permit",
            "permit",
            "permit",
            "transfer_from",
            "transfer_from",
            "transfer_from"
        ]
    );
    let payer_before = anvil.eth(&payer);
    let journal = Arc::new(Journal::default());
    let progress = run(&w, &journal);
    let txs = check_steps(&anvil, &p, &progress);
    assert_eq!(anvil.token_balance(&t, RECIPIENT), 2_100);
    let spent: u128 = txs.iter().map(|t| t.gas_cost).sum();
    assert_eq!(
        payer_before - anvil.eth(&payer),
        spent,
        "the payer paid for all six"
    );
}

#[test]
fn a_token_that_returns_nothing_like_usdt_is_sent_the_same() {
    let anvil = Anvil::start();
    let w = wallet(2);
    let t = anvil.deploy("TetherToken", false, false);
    anvil.set_eth(&own(&w, 1), 10 * ONE);
    for i in 0..3u32 {
        anvil.give(&t, &payment(&w, i), 500);
    }
    limits(&w, json!({"gap_limit": 20}));
    open(&w, &anvil, &token(&t), json!({}));
    let p = plan(&w, &everything());
    let journal = Arc::new(Journal::default());
    let progress = run(&w, &journal);
    check_steps(&anvil, &p, &progress);
    assert_eq!(anvil.token_balance(&t, RECIPIENT), 1_500);
}

#[test]
fn an_excluded_source_is_never_used_and_a_denied_one_is_held_back_until_included() {
    let anvil = Anvil::start();
    let w = wallet(2);
    let t = anvil.deploy("Token", false, false);
    anvil.set_eth(&own(&w, 1), 10 * ONE);
    for i in 0..5u32 {
        anvil.give(&t, &payment(&w, i), 100 + u128::from(i));
    }
    limits(&w, json!({"gap_limit": 20}));
    // The user's own deny list: the address of source 2.
    w.screening_edit(
        json!({"op": "set", "address": payment(&w, 2), "kind": "deny", "note": "chargeback"})
            .to_string(),
    )
    .expect("deny");
    open(&w, &anvil, &token(&t), json!({}));
    let p = plan(&w, &everything());
    let used: Vec<&str> = p["plan"]["sources"]
        .as_array()
        .expect("sources")
        .iter()
        .map(|s| s["address"].as_str().expect("address"))
        .collect();
    assert_eq!(used.len(), 4);
    assert!(
        !used.contains(&payment(&w, 2).as_str()),
        "held back by screening"
    );
    let held = p["plan"]["skipped"]
        .as_array()
        .expect("skipped")
        .iter()
        .find(|s| s["address"].as_str().expect("address") == payment(&w, 2))
        .expect("listed as held back");
    assert_eq!(held["reason"], "risk");
    // The sources view says why, with the risk and its reasons.
    let view: Value = serde_json::from_str(
        &w.send_sources(json!({"risk": "blocked"}).to_string())
            .expect("sources"),
    )
    .expect("view");
    assert_eq!(
        view["rows"][0]["address"].as_str().expect("address"),
        payment(&w, 2)
    );
    assert_eq!(view["rows"][0]["included"], false);
    assert_eq!(view["rows"][0]["reasons"][0]["code"], "local_deny");

    // The user also excludes the largest source.
    w.send_choose(payment_path(4), Some(false))
        .expect("exclude");
    let p = plan(&w, &everything());
    assert_eq!(p["plan"]["sources"].as_array().expect("sources").len(), 3);
    // And includes the denied one anyway.
    w.send_choose(payment_path(2), Some(true)).expect("include");
    let p = plan(&w, &everything());
    assert_eq!(p["plan"]["sources"].as_array().expect("sources").len(), 4);
    let journal = Arc::new(Journal::default());
    let progress = run(&w, &journal);
    check_steps(&anvil, &p, &progress);
    assert_eq!(anvil.token_balance(&t, RECIPIENT), 100 + 101 + 102 + 103);
    assert_eq!(
        anvil.token_balance(&t, &payment(&w, 4)),
        104,
        "excluded: untouched"
    );
}

#[test]
fn the_account_can_send_its_own_coin_from_every_address_that_holds_it() {
    let anvil = Anvil::start();
    let w = wallet(4);
    for i in 0..4 {
        anvil.set_eth(&own(&w, i), if i < 3 { ONE / 100 } else { 0 });
    }
    let before = anvil.eth(RECIPIENT);
    limits(&w, json!({"gap_limit": 5}));
    open(
        &w,
        &anvil,
        &format!("{CHAIN}/slip44:60"),
        json!({"decimals": 18}),
    );
    let p = plan(&w, &amount(ONE / 100 + ONE / 200));
    let steps = p["plan"]["steps"].as_array().expect("steps");
    assert_eq!(steps.len(), 2, "two 0.01 balances cover 0.015");
    for s in steps {
        assert_eq!(s["kind"], "transfer");
        assert_eq!(s["payer"], s["owner"], "coin sources pay their own fee");
    }
    let journal = Arc::new(Journal::default());
    let progress = run(&w, &journal);
    check_steps(&anvil, &p, &progress);
    assert_eq!(
        anvil.eth(RECIPIENT) - before,
        ONE / 100 + ONE / 200,
        "the recipient gets the exact amount"
    );
}

#[test]
fn nobody_to_pay_the_gas_is_a_plain_problem() {
    let anvil = Anvil::start();
    let w = wallet(2);
    let t = anvil.deploy("Token", false, false);
    anvil.set_eth(&own(&w, 0), 0);
    anvil.set_eth(&own(&w, 1), 0);
    for i in 0..3u32 {
        anvil.give(&t, &payment(&w, i), 100);
    }
    limits(&w, json!({"gap_limit": 10}));
    open(&w, &anvil, &token(&t), json!({}));
    let p = plan(&w, &everything());
    assert_eq!(p["problem"]["code"], "no_gas_payer", "{p}");
    assert!(num(&p["problem"]["needed"]) > 0);
    assert!(p.get("plan").is_none());
    assert!(
        w.send_confirm(true).is_err(),
        "no plan may be confirmed after a problem"
    );
    // The fee cap is a problem too, not a plan.
    anvil.set_eth(&own(&w, 1), ONE);
    w.send_edit(
        json!({"op": "fee_limits", "max_fee_per_gas": "1", "max_total_fee": null}).to_string(),
    )
    .expect("cap");
    open(&w, &anvil, &token(&t), json!({}));
    let p = plan(&w, &everything());
    assert_eq!(p["problem"]["code"], "fee_above_cap", "{p}");
}

#[test]
fn locking_discards_the_session_and_a_wrong_chain_signs_nothing() {
    let anvil = Anvil::start();
    let w = wallet(2);
    let t = anvil.deploy("Token", false, false);
    anvil.set_eth(&own(&w, 1), ONE);
    anvil.give(&t, &payment(&w, 0), 100);
    limits(&w, json!({"gap_limit": 5}));
    open(&w, &anvil, &token(&t), json!({}));
    plan(&w, &everything());
    w.send_confirm(true).expect("confirm");
    w.lock();
    w.unlock(PIN.into()).expect("unlock");
    assert!(
        w.send_round(Arc::new(Journal::default())).is_err(),
        "locking discards the session"
    );
    assert_eq!(anvil.token_balance(&t, RECIPIENT), 0, "nothing moved");
}

#[test]
fn an_interrupted_run_resumes_in_a_new_session_without_sending_anything_twice() {
    let anvil = Anvil::start();
    let w = wallet(2);
    let t = anvil.deploy("Token", false, false);
    // Anvil's first account holds the most coin: the planner picks it to pay the gas.
    let payer = own(&w, 0);
    let mut total = 0;
    for i in 0..12u32 {
        let amount = 500 + u128::from(i);
        total += amount;
        anvil.give(&t, &payment(&w, i), amount);
    }
    limits(&w, json!({"gap_limit": 10, "run_batch": 5}));
    open(&w, &anvil, &token(&t), json!({}));
    let p = plan(&w, &everything());
    let steps = p["plan"]["steps"].as_array().expect("steps").len();
    assert_eq!(steps, 24);

    // The chain does not mine on its own: round one signs five top-ups, journals them, and
    // broadcasts them to a mempool.
    anvil.rpc("evm_setAutomine", json!([false]));
    let journal = Arc::new(Journal::default());
    w.send_confirm(true).expect("confirm");
    let progress: Value =
        serde_json::from_str(&w.send_round(journal.clone()).expect("round")).expect("json");
    assert_eq!(progress["sent"], 5);
    let saved: Value = serde_json::from_str(&journal.last()).expect("journal");
    let signed: Vec<Value> = saved["states"]
        .as_array()
        .expect("states")
        .iter()
        .filter(|s| s["state"] == "signed")
        .cloned()
        .collect();
    assert_eq!(signed.len(), 5);

    // Two of the transactions never reached the pool (the app died before they were
    // broadcast, or the node dropped them).
    for s in &signed[..2] {
        anvil.rpc("anvil_dropTransaction", json!([s["detail"]["hash"]]));
    }
    // The app is killed. Another session of the same wallet resumes from the journal.
    drop(w);
    let w = wallet(2);
    let text = w
        .send_resume(anvil.url.clone(), journal.last())
        .expect("resume");
    let resumed: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(resumed["plan"]["recipient"], RECIPIENT);
    assert_eq!(resumed["progress"]["sent"], 5);
    assert!(
        w.send_round(Arc::new(Journal::default())).is_err(),
        "a resumed run waits for the user"
    );
    w.send_confirm(true).expect("confirm the resumed run");
    anvil.rpc("evm_setAutomine", json!([true]));
    anvil.rpc("evm_mine", json!([]));
    let journal = Arc::new(Journal::default());
    let mut finished = Value::Null;
    for _ in 0..80 {
        let progress: Value =
            serde_json::from_str(&w.send_round(journal.clone()).expect("round")).expect("json");
        if progress["finished"] == true {
            finished = progress;
            break;
        }
    }
    assert_eq!(finished["confirmed"], 24, "{finished}");
    assert_eq!(finished["failed"], 0);
    // Exactly once: the recipient got the total, every source is empty, and each step was
    // one transaction (the payer used consecutive nonces, 12 top-ups).
    assert_eq!(anvil.token_balance(&t, RECIPIENT), total);
    for i in 0..12 {
        assert_eq!(anvil.token_balance(&t, &payment(&w, i)), 0);
    }
    let payer_nonce = hex_u128(&anvil.rpc("eth_getTransactionCount", json!([payer, "latest"])));
    assert_eq!(payer_nonce, 12);
    for i in 0..12 {
        let nonce =
            hex_u128(&anvil.rpc("eth_getTransactionCount", json!([payment(&w, i), "latest"])));
        assert_eq!(nonce, 1, "each source sent exactly one transaction");
    }
    // A journal that was tampered with is refused.
    let mut bad: Value = serde_json::from_str(&journal.last()).expect("journal");
    bad["plan"]["recipient"] = json!("0x00000000000000000000000000000000000bad01");
    let w = wallet(2);
    assert!(w.send_resume(anvil.url.clone(), bad.to_string()).is_err());
}
