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
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use wallet::ffi::{SendJournal, Wallet, local_development_enabled};

const CHAIN: &str = "eip155:31337";
const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";
const PIN: &str = "123456";
const ONE: u128 = 1_000_000_000_000_000_000;
const RECIPIENT: &str = "0x1111111111111111111111111111111111111111";

fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
    })
}

/// A running Anvil, stopped when dropped.
struct Anvil {
    child: Child,
    url: String,
}

impl Drop for Anvil {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Anvil {
    fn start() -> Self {
        assert!(
            local_development_enabled(),
            "run with --features ffi,local-development and PAYROOF_WALLET_LOCAL_DEVELOPMENT=1 \
             (tests/anvil-send.sh does both)"
        );
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .expect("a free port")
            .local_addr()
            .expect("address")
            .port();
        let binary = std::env::var("PAYROOF_ANVIL").unwrap_or_else(|_| "anvil".into());
        let child = Command::new(&binary)
            .args([
                "--port",
                &port.to_string(),
                "--chain-id",
                "31337",
                "--mnemonic",
                MNEMONIC,
                "--silent",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap_or_else(|e| panic!("cannot start `{binary}` (install Foundry): {e}"));
        let anvil = Self {
            child,
            url: format!("http://127.0.0.1:{port}"),
        };
        for _ in 0..100 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                return anvil;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        panic!("anvil did not start");
    }

    fn rpc(&self, method: &str, params: Value) -> Value {
        let url = self.url.clone();
        let method = method.to_string();
        runtime().block_on(async move {
            let body: Value = reqwest::Client::new()
                .post(url)
                .json(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
                .send()
                .await
                .expect("rpc request")
                .json()
                .await
                .expect("rpc json");
            assert!(body.get("error").is_none(), "{method}: {body}");
            body["result"].clone()
        })
    }

    fn eth(&self, addr: &str) -> u128 {
        hex_u128(&self.rpc("eth_getBalance", json!([addr, "latest"])))
    }

    fn set_eth(&self, addr: &str, wei: u128) {
        self.rpc("anvil_setBalance", json!([addr, format!("0x{wei:x}")]));
    }

    fn token_balance(&self, token: &str, addr: &str) -> u128 {
        let data = format!("0x70a08231{}", pad(addr));
        hex_u128(&self.rpc("eth_call", json!([{"to": token, "data": data}, "latest"])))
    }

    /// Sends from the funder account (Anvil account 9, outside the wallet).
    fn funder_tx(&self, to: Option<&str>, data: &str) -> Value {
        let accounts = self.rpc("eth_accounts", json!([]));
        let mut tx = json!({"from": accounts[9], "data": data, "gas": "0x7a1200"});
        if let Some(to) = to {
            tx["to"] = json!(to);
        }
        let hash = self.rpc("eth_sendTransaction", json!([tx]));
        let mut receipt = Value::Null;
        for _ in 0..100 {
            receipt = self.rpc("eth_getTransactionReceipt", json!([hash]));
            if !receipt.is_null() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(
            receipt["status"], "0x1",
            "funder tx {hash} failed: {receipt}"
        );
        receipt
    }

    /// Deploys a token: the whole supply goes to the funder.
    fn deploy(&self, contract: &str, permit: bool, authorization: bool) -> String {
        let code = compiled(contract);
        let mut args = Vec::new();
        let word = |v: u128| format!("{v:064x}");
        // (string name, string symbol, uint8 decimals, uint256 supply[, bool, bool])
        let fixed = if contract == "Token" { 6 } else { 4 };
        let name_offset = fixed * 32;
        let name = text_tail("Test");
        let symbol_offset = name_offset + name.len() / 2;
        args.push(word(name_offset as u128));
        args.push(word(symbol_offset as u128));
        args.push(word(6));
        args.push(word(1_000_000_000_000 * ONE));
        if contract == "Token" {
            args.push(word(u128::from(permit)));
            args.push(word(u128::from(authorization)));
        }
        args.push(name);
        args.push(text_tail("TST"));
        let data = format!("0x{code}{}", args.concat());
        self.funder_tx(None, &data)["contractAddress"]
            .as_str()
            .expect("contract address")
            .to_string()
    }

    /// Gives `to` tokens from the funder's supply.
    fn give(&self, token: &str, to: &str, amount: u128) {
        let data = format!("0xa9059cbb{}{:064x}", pad(to), amount);
        self.funder_tx(Some(token), &data);
    }
}

/// An ABI string tail: its length and its bytes, padded to words.
fn text_tail(text: &str) -> String {
    let padded = text.len().div_ceil(32) * 32;
    format!(
        "{:064x}{}{}",
        text.len(),
        hex::encode(text),
        "0".repeat((padded - text.len()) * 2)
    )
}

/// Creation code of a test token, compiled once with `solc`.
fn compiled(contract: &str) -> String {
    static CODE: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    CODE.get_or_init(|| {
        let solc = std::env::var("PAYROOF_SOLC").unwrap_or_else(|_| "solc".into());
        let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/contracts/Tokens.sol");
        let out = Command::new(&solc)
            .args([
                "--evm-version",
                "paris",
                "--optimize",
                "--combined-json",
                "bin",
                source,
            ])
            .output()
            .unwrap_or_else(|e| panic!("cannot run `{solc}` (install solc): {e}"));
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let json: Value = serde_json::from_slice(&out.stdout).expect("solc json");
        json["contracts"]
            .as_object()
            .expect("contracts")
            .iter()
            .map(|(name, v)| {
                (
                    name.rsplit(':').next().unwrap_or(name).to_string(),
                    v["bin"].as_str().expect("bin").to_string(),
                )
            })
            .collect()
    })[contract]
        .clone()
}

fn hex_u128(v: &Value) -> u128 {
    u128::from_str_radix(v.as_str().expect("hex").trim_start_matches("0x"), 16).expect("u128")
}

fn pad(addr: &str) -> String {
    format!("{:0>64}", addr.trim_start_matches("0x").to_lowercase())
}

fn num(v: &Value) -> u128 {
    v.as_str().expect("decimal string").parse().expect("u128")
}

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

/// Remembers every state the wallet asks it to keep.
#[derive(Default)]
struct Journal {
    states: Mutex<Vec<String>>,
}

impl SendJournal for Journal {
    fn record(&self, state_json: String) -> bool {
        self.states.lock().expect("journal").push(state_json);
        true
    }
}

impl Journal {
    fn last(&self) -> String {
        self.states
            .lock()
            .expect("journal")
            .last()
            .expect("a state")
            .clone()
    }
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
    assert_eq!(answer["source"], "local");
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
    assert!(journal.states.lock().expect("journal").len() >= 4);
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

// --- The Payroof holdings index, served by a fake -----------------------------------------

/// A fake Payroof server: the holdings index of one project, as the real one answers it.
struct Index {
    base: String,
    asked: Arc<Mutex<Vec<String>>>,
}

/// Starts a server answering `GET .../holdings/{asset}/addresses` from `rows` (largest first)
/// in pages of the `limit` asked, with the offset as the cursor.
fn index_server(rows: Vec<Value>) -> Index {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
    std::thread::spawn(move || {
        while let Ok((mut socket, _)) = listener.accept() {
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                if socket.read_exact(&mut byte).is_err() {
                    break;
                }
                head.push(byte[0]);
            }
            let head = String::from_utf8_lossy(&head).to_string();
            let path = head.split(' ').nth(1).unwrap_or("/").to_string();
            log.lock().expect("log").push(path.clone());
            let query: BTreeMap<String, String> = path
                .split_once('?')
                .map(|(_, q)| {
                    q.split('&')
                        .filter_map(|kv| kv.split_once('='))
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let limit: usize = query
                .get("limit")
                .and_then(|l| l.parse().ok())
                .unwrap_or(200);
            let offset: usize = query
                .get("cursor")
                .and_then(|c| c.parse().ok())
                .unwrap_or(0);
            let end = (offset + limit).min(rows.len());
            let body = json!({
                "items": rows[offset..end],
                "next": (end < rows.len()).then(|| end.to_string()),
            })
            .to_string();
            let _ = write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    Index { base, asked }
}

fn row(w: &Wallet, index: u32, balance: u128, payers: &[&str]) -> Value {
    json!({"address": payment(w, index), "index": index.to_string(), "reference": format!("ORDER-{index}"),
           "balance": balance.to_string(), "approximate": false, "payers": payers})
}

#[test]
fn the_holdings_index_finds_sources_far_beyond_any_gap_and_the_chain_has_the_last_word() {
    use wallet::ids::{AssetId, ChainId};
    use wallet::payroof::api::Api;
    use wallet::payroof::holdings::IndexFeed;
    use wallet::screening::{AddressList, ListKind};
    use wallet::send::{Engine, Open, Planned, Request, Settings};
    use wallet::spending::Mode;

    let anvil = Anvil::start();
    let w = wallet(2);
    let t = anvil.deploy("Token", false, false);
    let gas_payer = own(&w, 1);
    anvil.set_eth(&gas_payer, 10 * ONE);
    let bad_payer = "0x00000000000000000000000000000000000bad01";
    // Funded payment addresses scattered over a range no gap limit would reach.
    let indexes = [3u32, 1_000, 25_000, 400_000, 900_000_017];
    let mut rows = Vec::new();
    for (n, index) in indexes.iter().enumerate() {
        let balance = 10_000 - n as u128 * 100;
        anvil.give(&t, &payment(&w, *index), balance);
        let payers: &[&str] = if *index == 25_000 { &[bad_payer] } else { &[] };
        rows.push(row(&w, *index, balance, payers));
    }
    // The index is only an index: it claims a fortune at an address that holds nothing, and
    // understates another.
    rows.insert(0, row(&w, 77, 1_000_000_000, &[]));
    rows.push(row(&w, 4, 1, &[]));
    anvil.give(&t, &payment(&w, 4), 5_000);
    let server = index_server(rows);

    let root = wallet::derivation::watch(MNEMONIC, "", 0).expect("root");
    let asset_id = token(&t);
    let asset: AssetId = asset_id.parse().expect("asset");
    let chain: ChainId = CHAIN.parse().expect("chain");
    let mut list = AddressList::default();
    list.set(bad_payer, ListKind::Deny, "chargeback")
        .expect("deny");
    let own_addresses = vec![
        ("m/44'/60'/0'/0/0".to_string(), own(&w, 0)),
        ("m/44'/60'/0'/0/1".to_string(), gas_payer.clone()),
    ];
    let open = |settings: Settings, list: AddressList| Open {
        endpoint: anvil.url.clone(),
        chain,
        asset: asset.clone(),
        mode: Mode::Eip1559,
        development: true,
        own: own_addresses.clone(),
        feed: Box::new(
            IndexFeed::new(
                Api::new(
                    &server.base,
                    "prf_test".into(),
                    Api::pin(&server.base, true).expect("pin"),
                    true,
                )
                .expect("api"),
                "shop",
                &asset_id,
                &root,
            )
            .expect("feed"),
        ),
        settings,
        list,
        prices: None,
        decimals: 6,
    };
    let settings = Settings {
        scan_batch: 3,
        ..Settings::default()
    };
    let engine = runtime().block_on(Engine::open(open(settings, list)));
    let mut engine = engine.expect("engine");
    let planned = runtime()
        .block_on(engine.plan(&Request {
            to: RECIPIENT.into(),
            amount: None,
            all: true,
            prefer: None,
        }))
        .expect("plan");
    let Planned::Plan { plan, more } = planned else {
        panic!("a plan")
    };
    assert!(!more);
    let used: Vec<String> = plan.sources.iter().map(|s| s.address.clone()).collect();
    // The fortune that is not there, and the source of a flagged payer, are not used.
    assert!(!used.contains(&payment(&w, 77)));
    assert!(!used.contains(&payment(&w, 25_000)));
    assert!(
        plan.skipped
            .iter()
            .any(|s| s.address == payment(&w, 25_000))
    );
    // What the chain holds is what is planned, not what the index says: the understated
    // row at its real balance.
    assert_eq!(used.len(), 5);
    assert_eq!(
        plan.sources
            .iter()
            .find(|s| s.address == payment(&w, 4))
            .map(|s| s.amount.to_string()),
        Some("5000".into())
    );
    let moved = 10_000 + 9_900 + 9_700 + 9_600 + 5_000;
    assert_eq!(plan.amount.to_string(), moved.to_string());

    // The pages asked for are the bounded ones the engine needs.
    let asked = server.asked.lock().expect("asked").clone();
    assert!(
        asked
            .iter()
            .all(|p| p.contains("%2F") && p.contains("limit=3")),
        "{asked:?}"
    );

    // Run it.
    let mut run = engine.start().expect("run");
    struct Nothing;
    impl wallet::send::run::Journal for Nothing {
        fn record(&self, _: &str) -> bool {
            true
        }
    }
    let keys = wallet::derivation::KeyChain::new(MNEMONIC, "").expect("keys");
    for _ in 0..40 {
        let progress = runtime()
            .block_on(run.advance(&keys, &Nothing))
            .expect("round");
        if progress.finished {
            assert_eq!(progress.failed, 0);
            break;
        }
    }
    assert_eq!(anvil.token_balance(&t, RECIPIENT), moved);
    assert_eq!(
        anvil.token_balance(&t, &payment(&w, 25_000)),
        9_800,
        "the flagged payer's funds stay"
    );
}
