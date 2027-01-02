//! Collecting from deposit contracts against a real Anvil chain, through the public wallet
//! API only and without any Payroof server: the project comes from an export document.
//! Run with `tests/anvil-send.sh` (see that script).

use serde_json::{Value, json};
use std::sync::Arc;
use wallet::create2::{self, DEPLOYED_FACTORY, Terms};
use wallet::ffi::Wallet;

mod common;
use common::{Anvil, CHAIN, Journal, MNEMONIC, ONE, PIN, hex_u128, num, pad};

const FEE_RECIPIENT: &str = "0x00000000000000000000000000000000000000fe";
const PAYER: &str = "0x00000000000000000000000000000000000000b1";
const ORIGIN: &str = "https://api.example";
const ID: &str = "prj_sweep";
/// The deterministic deployment proxy, present on Anvil.
const PROXY: &str = "0x4e59b44847b379578588920ca78fbf26c0b4956c";

fn coin() -> String {
    format!("{CHAIN}/slip44:60")
}

fn token_id(token: &str) -> String {
    format!("{CHAIN}/erc20:{}", token.to_lowercase())
}

fn parse(text: &str) -> Value {
    serde_json::from_str(text).expect("json")
}

/// Deploys the factory at the address every chain has it.
fn deploy_factory(anvil: &Anvil) {
    // `keccak256("payroof.factory.v1")`, the deployment script's salt.
    let salt = {
        use sha3::{Digest, Keccak256};
        hex::encode(Keccak256::digest(b"payroof.factory.v1"))
    };
    let code = include_str!("contracts/factory.creation.hex")
        .trim()
        .trim_start_matches("0x");
    anvil.funder_tx(Some(PROXY), &format!("0x{salt}{code}"));
    let deployed = anvil.rpc("eth_getCode", json!([DEPLOYED_FACTORY, "latest"]));
    assert!(deployed.as_str().expect("code").len() > 2, "no factory");
}

struct Shop {
    anvil: Anvil,
    wallet: Arc<Wallet>,
    merchant: String,
    terms: Terms,
}

impl Shop {
    /// A wallet restored from words with a `create2` project of the given fee, from an
    /// export, on a chain with the factory.
    fn new(fee_bps: u16) -> Self {
        let anvil = Anvil::start();
        deploy_factory(&anvil);
        let wallet = Wallet::create(MNEMONIC.into(), PIN.into()).expect("create");
        wallet.unlock(PIN.into()).expect("unlock");
        wallet.add_project("shop".into(), Some(0)).expect("account");
        let merchant = create2::merchant(MNEMONIC, "", 0).expect("merchant");
        let terms = Terms {
            merchant: merchant.clone(),
            fee_recipient: (fee_bps > 0).then(|| FEE_RECIPIENT.to_string()),
            fee_bps,
        };
        let shop = Self {
            anvil,
            wallet,
            merchant,
            terms,
        };
        shop.wallet
            .import_project(shop.document().to_string())
            .expect("import");
        shop
    }

    fn document(&self) -> Value {
        let namespace = format!(
            "0x{}",
            hex::encode(create2::namespace(MNEMONIC, "", 0).expect("namespace"))
        );
        let hash = format!(
            "0x{}",
            hex::encode(self.terms.init_code_hash().expect("hash"))
        );
        json!({
            "format": "payroof-wallet-payments", "version": 2, "origin": ORIGIN, "id": ID,
            "name": "shop", "slot": 0,
            "address_source": {"type": "create2", "namespace": namespace, "merchant": self.merchant, "terms": [{
                "chain": CHAIN, "from_index": 0, "factory": DEPLOYED_FACTORY,
                "init_code_hash": hash,
                "fee_recipient": self.terms.fee_recipient, "fee_bps": self.terms.fee_bps,
            }]},
            "next_address_index": 4,
            "chains": [{"id": CHAIN, "name": "Anvil", "assets": []}],
            "known": {},
        })
    }

    fn deposit(&self, index: u32) -> String {
        create2::address(
            DEPLOYED_FACTORY,
            &create2::namespace(MNEMONIC, "", 0).expect("namespace"),
            &self.terms.init_code_hash().expect("hash"),
            index,
        )
        .expect("address")
    }

    fn pay(&self, token: Option<&str>, index: u32, amount: u128) {
        match token {
            None => {
                let accounts = self.anvil.rpc("eth_accounts", json!([]));
                let hash = self.anvil.rpc(
                    "eth_sendTransaction",
                    json!([{"from": accounts[9], "to": self.deposit(index),
                            "value": format!("0x{amount:x}")}]),
                );
                assert!(hash.is_string());
            }
            Some(token) => self.anvil.give(token, &self.deposit(index), amount),
        }
    }

    /// The full check: every index below `limit`, the given assets.
    fn check(&self, assets: &[String], limit: u32) -> Value {
        let request = json!({"kind": "all", "limit": limit,
                             "chains": [{"chain": CHAIN, "assets": assets}]});
        self.wallet
            .check_start(ORIGIN.into(), ID.into(), request.to_string())
            .expect("check_start");
        let endpoints = json!({ CHAIN: self.anvil.url }).to_string();
        for _ in 0..200 {
            let progress = parse(
                &self
                    .wallet
                    .check_step(ORIGIN.into(), ID.into(), "all".into(), endpoints.clone())
                    .expect("check_step"),
            );
            assert_eq!(progress["errors"], json!([]));
            if progress["finished"] == true {
                return progress;
            }
        }
        panic!("the check did not finish");
    }

    fn preview_with(&self, asset: &str, include: &[u32]) -> Value {
        let request = json!({"origin": ORIGIN, "id": ID, "endpoint": self.anvil.url,
                             "chain": CHAIN, "asset": asset, "include": include});
        parse(
            &self
                .wallet
                .sweep_preview(request.to_string(), false)
                .expect("sweep_preview"),
        )
    }

    fn preview(&self, asset: &str) -> Value {
        self.preview_with(asset, &[])
    }

    /// Confirms the preview and runs it to the end.
    fn collect(&self, journal: &Arc<Journal>) -> Value {
        self.wallet.send_confirm(true).expect("confirm");
        finish(&self.wallet, journal)
    }
}

fn finish(wallet: &Wallet, journal: &Arc<Journal>) -> Value {
    for _ in 0..80 {
        let progress = parse(&wallet.send_round(journal.clone()).expect("send_round"));
        if progress["finished"] == true {
            return progress;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("the run did not finish");
}

fn preview_of(answer: &Value) -> &Value {
    assert!(answer["preview"].is_object(), "no preview: {answer}");
    &answer["preview"]
}

fn indexes(entries: &Value) -> Vec<u64> {
    let mut list: Vec<u64> = entries
        .as_array()
        .expect("entries")
        .iter()
        .map(|e| e["index"].as_u64().expect("index"))
        .collect();
    list.sort_unstable();
    list
}

#[test]
fn coin_and_tokens_are_collected_again_and_again_without_payroof() {
    let shop = Shop::new(100);
    let standard = shop.anvil.deploy("Token", false, false);
    let tether = shop.anvil.deploy("TetherToken", false, false);
    // Index 9 is a late payment above the next index: only the full check finds it.
    for index in [0, 2, 9] {
        shop.pay(None, index, ONE);
        shop.pay(Some(&standard), index, 1_000);
        shop.pay(Some(&tether), index, 2_000);
    }
    let assets = [coin(), token_id(&standard), token_id(&tether)];
    assert_eq!(shop.check(&assets, 12)["found"], 3);

    for (token, each) in [
        (None, ONE),
        (Some(&standard), 1_000),
        (Some(&tether), 2_000),
    ] {
        let asset = token.map_or_else(coin, |t| token_id(t));
        let answer = shop.preview(&asset);
        let preview = preview_of(&answer);
        assert_eq!(indexes(&preview["included"]), [0, 2, 9]);
        let fee = each * 3 / 100;
        assert_eq!(num(&preview["received"]), each * 3 - fee);
        assert_eq!(num(&preview["calculated"]), each * 3 - fee);
        assert_eq!(num(&preview["fee"]), fee);
        assert_eq!(preview["differences"], json!([]));
        assert_eq!(preview["payer_unchecked"], 3);
        let before = shop.anvil.eth(&shop.merchant);
        let fee_before = token.map_or_else(
            || shop.anvil.eth(FEE_RECIPIENT),
            |t| shop.anvil.token_balance(t, FEE_RECIPIENT),
        );
        let progress = shop.collect(&Arc::new(Journal::default()));
        assert_eq!(progress["failed"], 0, "{progress}");
        match token {
            None => {
                let tx = progress["steps"][0]["hash"].as_str().expect("hash");
                let receipt = shop.anvil.rpc("eth_getTransactionReceipt", json!([tx]));
                let gas = hex_u128(&receipt["gasUsed"]) * hex_u128(&receipt["effectiveGasPrice"]);
                assert_eq!(
                    shop.anvil.eth(&shop.merchant),
                    before + each * 3 - fee - gas
                );
                assert_eq!(shop.anvil.eth(FEE_RECIPIENT) - fee_before, fee);
            }
            Some(t) => {
                assert_eq!(shop.anvil.token_balance(t, &shop.merchant), each * 3 - fee);
                assert_eq!(shop.anvil.token_balance(t, FEE_RECIPIENT) - fee_before, fee);
            }
        }
    }

    // The contracts exist now; a second payment is collected the same way.
    shop.pay(Some(&standard), 0, 500);
    shop.check(&assets, 12);
    let answer = shop.preview(&token_id(&standard));
    assert_eq!(indexes(&preview_of(&answer)["included"]), [0]);
    assert_eq!(shop.collect(&Arc::new(Journal::default()))["failed"], 0);
    assert_eq!(shop.anvil.token_balance(&standard, &shop.deposit(0)), 0);
    shop.check(&assets, 12);
    assert_eq!(
        shop.preview(&token_id(&standard))["problem"]["code"],
        "nothing_to_collect"
    );
}

#[test]
fn a_token_that_charges_for_transfers_shows_what_arrives() {
    let shop = Shop::new(0);
    let token = shop.anvil.deploy("FeeToken", false, false);
    shop.pay(Some(&token), 0, 100_000);
    let held = shop.anvil.token_balance(&token, &shop.deposit(0));
    let asset = token_id(&token);
    shop.check(std::slice::from_ref(&asset), 4);
    let answer = shop.preview(&asset);
    let preview = preview_of(&answer);
    assert_eq!(num(&preview["calculated"]), held);
    assert_eq!(num(&preview["received"]), held - held / 100);
    assert_eq!(preview["differences"], json!(["token_charges"]));
    assert_eq!(shop.collect(&Arc::new(Journal::default()))["failed"], 0);
    assert_eq!(
        shop.anvil.token_balance(&token, &shop.merchant),
        held - held / 100
    );
}

#[test]
fn a_deferred_fee_stays_behind_and_is_not_the_merchants() {
    let shop = Shop::new(250);
    let token = shop.anvil.deploy("BlockToken", false, false);
    shop.anvil.funder_tx(
        Some(&token),
        &selector_call("blockTo(address)", FEE_RECIPIENT),
    );
    shop.pay(Some(&token), 1, 10_000);
    let asset = token_id(&token);
    shop.check(std::slice::from_ref(&asset), 4);
    let answer = shop.preview(&asset);
    let preview = preview_of(&answer);
    assert_eq!(num(&preview["received"]), 9_750);
    assert_eq!(preview["differences"], json!([]));
    assert_eq!(shop.collect(&Arc::new(Journal::default()))["failed"], 0);
    assert_eq!(shop.anvil.token_balance(&token, &shop.merchant), 9_750);
    assert_eq!(shop.anvil.token_balance(&token, &shop.deposit(1)), 250);
    shop.check(std::slice::from_ref(&asset), 4);
    let again = shop.preview(&asset);
    assert_eq!(again["problem"]["code"], "nothing_to_collect", "{again}");
    assert_eq!(again["excluded"][0]["left"], "fee_only");
}

fn selector_call(signature: &str, address: &str) -> String {
    use sha3::{Digest, Keccak256};
    let selector = hex::encode(&Keccak256::digest(signature.as_bytes())[..4]);
    format!("0x{selector}{}", pad(address))
}

#[test]
fn one_failing_address_is_left_out_and_the_others_are_collected() {
    let shop = Shop::new(0);
    let token = shop.anvil.deploy("BlockToken", false, false);
    for index in 0..4 {
        shop.pay(Some(&token), index, 100);
    }
    shop.anvil.funder_tx(
        Some(&token),
        &selector_call("blockFrom(address)", &shop.deposit(2)),
    );
    let asset = token_id(&token);
    shop.check(std::slice::from_ref(&asset), 4);
    let answer = shop.preview(&asset);
    let preview = preview_of(&answer);
    assert_eq!(indexes(&preview["included"]), [0, 1, 3]);
    assert_eq!(indexes(&preview["excluded"]), [2]);
    assert_eq!(preview["excluded"][0]["left"], "would_fail");
    assert_eq!(num(&preview["calculated"]), 400);
    assert_eq!(num(&preview["received"]), 300);
    assert_eq!(preview["differences"], json!(["addresses_fail"]));
    assert_eq!(shop.collect(&Arc::new(Journal::default()))["failed"], 0);
    assert_eq!(shop.anvil.token_balance(&token, &shop.merchant), 300);
}

#[test]
fn the_gas_there_is_collects_the_largest_deposits_first() {
    let shop = Shop::new(0);
    let token = shop.anvil.deploy("Token", false, false);
    for (index, amount) in [(0, 100), (1, 400), (2, 300), (3, 200)] {
        shop.pay(Some(&token), index, amount);
    }
    let asset = token_id(&token);
    shop.check(std::slice::from_ref(&asset), 4);
    let fund = |wei: u128| {
        shop.anvil.rpc(
            "anvil_setBalance",
            json!([shop.merchant, format!("0x{wei:x}")]),
        );
    };
    let needed = num(&preview_of(&shop.preview(&asset))["maximum_gas_fee"]);
    fund(1);
    let answer = shop.preview(&asset);
    assert_eq!(answer["problem"]["code"], "insufficient_gas", "{answer}");
    fund(needed * 3 / 5);
    let answer = shop.preview(&asset);
    let preview = preview_of(&answer);
    assert_eq!(indexes(&preview["included"]), [1, 2]);
    assert_eq!(indexes(&preview["excluded"]), [0, 3]);
    assert_eq!(preview["excluded"][0]["left"], "no_gas");
    assert_eq!(num(&preview["received"]), 700);
    assert_eq!(preview["differences"], json!([]));
    assert!(num(&preview["missing_gas"]) > 0, "{answer}");
    assert_eq!(shop.collect(&Arc::new(Journal::default()))["failed"], 0);
    // The rest, without reading the balances again.
    fund(ONE);
    let answer = shop.preview(&asset);
    let preview = preview_of(&answer);
    assert_eq!(indexes(&preview["included"]), [0, 3]);
    assert_eq!(preview["missing_gas"], Value::Null);
    assert_eq!(shop.collect(&Arc::new(Journal::default()))["failed"], 0);
    assert_eq!(shop.anvil.token_balance(&token, &shop.merchant), 1_000);
}

#[test]
fn many_addresses_take_several_transactions_and_a_crash_after_the_journal_pays_once() {
    let shop = Shop::new(0);
    let token = shop.anvil.deploy("Token", false, false);
    for index in 0..30 {
        shop.pay(Some(&token), index, 10);
    }
    let asset = token_id(&token);
    shop.check(std::slice::from_ref(&asset), 30);
    let answer = shop.preview(&asset);
    let preview = preview_of(&answer);
    assert_eq!(preview["plan"]["steps"].as_array().expect("steps").len(), 3);
    assert_eq!(num(&preview["received"]), 300);

    // The host stores the journal and dies before anything is broadcast.
    let journal = Arc::new(Journal::default());
    journal.refuse_after_recording();
    shop.wallet.send_confirm(true).expect("confirm");
    assert!(shop.wallet.send_round(journal.clone()).is_err());
    assert_eq!(shop.anvil.token_balance(&token, &shop.merchant), 0);
    let stored = journal.last();
    shop.wallet.send_cancel();
    shop.wallet
        .send_resume(shop.anvil.url.clone(), stored.clone())
        .expect("resume");
    shop.wallet.send_confirm(true).expect("confirm");
    let progress = finish(&shop.wallet, &Arc::new(Journal::default()));
    assert_eq!(progress["confirmed"], 3, "{progress}");
    assert_eq!(shop.anvil.token_balance(&token, &shop.merchant), 300);
    let nonce = hex_u128(
        &shop
            .anvil
            .rpc("eth_getTransactionCount", json!([shop.merchant, "latest"])),
    );
    assert_eq!(nonce, 3, "each step was sent once");

    // A journal that names another factory is refused.
    let mut bad = parse(&stored);
    bad["plan"]["steps"][0]["to"] = json!("0x000000000000000000000000000000000000fac7");
    assert!(
        shop.wallet
            .send_resume(shop.anvil.url.clone(), bad.to_string())
            .is_err()
    );
}

#[test]
fn a_sweep_that_would_now_pay_less_is_not_signed() {
    let shop = Shop::new(0);
    let token = shop.anvil.deploy("BlockToken", false, false);
    shop.pay(Some(&token), 0, 100);
    shop.pay(Some(&token), 1, 100);
    let asset = token_id(&token);
    shop.check(std::slice::from_ref(&asset), 4);
    preview_of(&shop.preview(&asset));
    shop.anvil.funder_tx(
        Some(&token),
        &selector_call("blockFrom(address)", &shop.deposit(1)),
    );
    let progress = shop.collect(&Arc::new(Journal::default()));
    assert_eq!(progress["steps"][0]["state"], "failed", "{progress}");
    assert_eq!(shop.anvil.token_balance(&token, &shop.merchant), 0);
}

#[test]
fn a_flagged_payer_holds_its_address_back_until_the_owner_includes_it() {
    let shop = Shop::new(0);
    let token = shop.anvil.deploy("Token", false, false);
    // The first address is paid by a listed account, the second by the funder.
    shop.anvil.rpc("anvil_impersonateAccount", json!([PAYER]));
    shop.anvil.set_eth(PAYER, ONE);
    shop.anvil.give(&token, PAYER, 700);
    let data = format!("0xa9059cbb{}{:064x}", pad(&shop.deposit(0)), 700);
    shop.anvil.rpc(
        "eth_sendTransaction",
        json!([{"from": PAYER, "to": token, "data": data}]),
    );
    shop.pay(Some(&token), 1, 300);
    shop.wallet
        .screening_edit(
            json!({"op": "set", "address": PAYER, "kind": "deny", "note": "chargeback"})
                .to_string(),
        )
        .expect("deny");
    let asset = token_id(&token);
    shop.check(std::slice::from_ref(&asset), 4);
    let payers = parse(
        &shop
            .wallet
            .payers_step(
                ORIGIN.into(),
                ID.into(),
                json!({"chain": CHAIN, "endpoint": shop.anvil.url, "asset": asset}).to_string(),
            )
            .expect("payers"),
    );
    assert_eq!(
        payers,
        json!({"checked": 2, "not_checked": 0, "finished": true})
    );
    let answer = shop.preview(&asset);
    let preview = preview_of(&answer);
    assert_eq!(indexes(&preview["included"]), [1]);
    assert_eq!(preview["excluded"][0]["left"], "risk");
    assert_eq!(preview["payer_unchecked"], 0);
    let answer = shop.preview_with(&asset, &[0]);
    assert_eq!(indexes(&preview_of(&answer)["included"]), [0, 1]);
    assert_eq!(shop.collect(&Arc::new(Journal::default()))["failed"], 0);
    assert_eq!(shop.anvil.token_balance(&token, &shop.merchant), 1_000);
}
