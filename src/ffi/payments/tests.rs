use super::*;
use crate::create2::Terms;
use crate::payments::testing::{FEE_RECIPIENT, WORDS, create2_view, local, range};
use crate::test_support::Server;
use std::sync::Mutex;

fn wallet() -> Arc<Wallet> {
    crate::ffi::LOOPBACK.set(true);
    let wallet = Wallet::create(WORDS.into(), "123456".into()).unwrap();
    wallet.unlock("123456".into()).unwrap();
    wallet.add_project("First".into(), None).unwrap();
    wallet
}

#[test]
fn settings_of_0_4_1_mark_connected_and_paid_accounts() {
    let wallet = wallet();
    let settings = r#"{"version":3,
        "connections":[{"origin":"https://api.example","project":"shop","slot":1,"root":"r","fingerprint":"f"}],
        "balances":{"m/44'/60'/2'/1/7#eip155:1/slip44:60":{},"m/44'/60'/3'/0/0#eip155:1/slip44:60":{}}}"#;
    assert!(wallet.adopt_legacy_settings(settings.into()).unwrap());
    assert!(!wallet.adopt_legacy_settings(settings.into()).unwrap());
    // Slot 0 is listed, 1 was connected, 2 was paid; 3 only holds its own address.
    assert_eq!(wallet.next_unused_account().unwrap(), 3);
    assert_eq!(wallet.add_project("Next".into(), None).unwrap(), 3);
    assert!(
        wallet
            .public_json()
            .unwrap()
            .contains("\"payment_used\":[1,2]")
    );
}

#[test]
fn an_export_recovers_a_project_on_another_device_without_a_server() {
    let local = local(2);
    let mut project = Project::new(2, "https://api.example", &local);
    project
        .adopt(
            &create2_view(2, 3, vec![range(2, "eip155:1", 0, 0)]),
            &local,
        )
        .unwrap();
    project
        .known
        .entry("eip155:1".into())
        .or_default()
        .insert(1);
    let document = serde_json::to_string(&export::export(&project).unwrap()).unwrap();

    let wallet = wallet();
    let summary: Value =
        serde_json::from_str(&wallet.import_project(document.clone()).unwrap()).unwrap();
    assert_eq!(summary["slot"], 2);
    assert_eq!(summary["known"], 1);
    assert_eq!(summary["connected"], false);
    let public = wallet.public_json().unwrap();
    assert!(
        public.contains("m/44'/60'/2'/0/0"),
        "the merchant: {public}"
    );
    assert_ne!(wallet.next_unused_account().unwrap(), 2);
    // The stored file loads again, and exports the same data.
    let stored = wallet.payments_json().unwrap();
    wallet.payments_load(stored).unwrap();
    let again = wallet
        .export_project("https://api.example".into(), "prj_2".into())
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&again).unwrap(),
        serde_json::from_str::<Value>(&document).unwrap()
    );
    let other =
        Wallet::create(super::super::generate_mnemonic().unwrap(), "123456".into()).unwrap();
    other.unlock("123456".into()).unwrap();
    assert!(other.import_project(document).is_err());
}

const CHAIN: &str = "eip155:31337";

struct Stores;

impl AccountStore for Stores {
    fn record(&self, _: String) -> bool {
        true
    }
}

/// How the fake server and chain behave.
#[derive(Default)]
struct World {
    fee_bps: u16,
    /// The server knows the account's recovery key.
    registered: bool,
    /// The node stops answering once a project was registered.
    breaks_after_registration: bool,
    broken_chain: bool,
    used_address: Option<String>,
    /// Cursors the server no longer takes.
    rejected: Vec<&'static str>,
}

fn page(cursor: Option<&str>) -> (u16, Value) {
    let item = |index: u32| json!({"chain": CHAIN, "index": index});
    let (items, next, has_more) = match cursor {
        None => (vec![item(0), item(1)], "a", true),
        Some("a") => (vec![item(2)], "b", false),
        Some(_) => (vec![], "b", false),
    };
    (
        200,
        json!({"items": items, "next": next, "has_more": has_more}),
    )
}

/// One server answering both the API and the node.
fn server(world: Arc<Mutex<World>>, mode: &'static str) -> Server {
    Server::start(Arc::new(move |path, body| {
        let mut world = world.lock().unwrap();
        if path == "/" {
            if world.broken_chain {
                return (500, json!({}));
            }
            let answer = |call: &Value| {
                let address = call["params"][0].as_str().unwrap_or_default();
                let result = match call["method"].as_str().unwrap() {
                    "eth_chainId" => "0x7a69",
                    "eth_getCode" => "0x",
                    "eth_getTransactionCount" if world.used_address.as_deref() == Some(address) => {
                        "0x1"
                    }
                    _ => "0x0",
                };
                json!({"jsonrpc": "2.0", "id": call["id"], "result": result})
            };
            return (
                200,
                match body.as_array() {
                    Some(calls) => Value::Array(calls.iter().map(answer).collect()),
                    None => answer(body),
                },
            );
        }
        if path.starts_with("/v1/altcha") {
            let challenge = altcha::create_challenge(altcha::CreateChallengeOptions {
                counter: Some(0),
                cost: 1,
                ..Default::default()
            })
            .unwrap();
            return (200, serde_json::to_value(challenge).unwrap());
        }
        if let Some(query) = path.strip_prefix("/v1/projects/shop/addresses") {
            let cursor = query.split_once("cursor=").map(|(_, c)| c);
            if cursor.is_some_and(|c| world.rejected.contains(&c)) {
                return (400, json!({"error": "invalid_cursor"}));
            }
            return page(cursor);
        }
        let local = local(0);
        match path {
            "/v1/recovery" if world.registered => (200, json!({"id": "rcv_1", "challenge": "c"})),
            "/v1/recovery/rcv_1" => (200, json!({"project": "shop", "token": "prf_again"})),
            "/v1/projects" => {
                world.broken_chain = world.breaks_after_registration;
                (
                    201,
                    json!({"id": "prj_1", "project": "shop", "token": "prf_new"}),
                )
            }
            "/v1/projects/shop" => {
                let mut view = json!({"id": "prj_1", "project": "shop", "mode": mode,
                    "next_address_index": 0, "chains": [{"id": CHAIN, "name": "Test"}]});
                if mode == "bip32" {
                    view["watch_root"] = json!({"family": "eip155",
                        "path": local.watch_root.path,
                        "fingerprint": local.watch_root.fingerprint().unwrap()});
                } else {
                    view["create2"] = json!({"namespace": local.namespace_hex(),
                        "merchant": local.merchant,
                        "terms": [range(0, CHAIN, 0, world.fee_bps)]});
                }
                (200, view)
            }
            _ => (404, json!({"error": "not_found"})),
        }
    }))
}

fn networks(server: &Server) -> Value {
    json!([{"chain": CHAIN, "endpoint": server.base, "assets": []}])
}

fn connect_to(wallet: &Wallet, server: &Server, mode: &str) -> Value {
    let request = json!({"origin": server.base, "name": "shop", "slot": 0, "mode": mode,
                         "chains": networks(server)});
    let answer = wallet
        .connect_project(request.to_string(), Arc::new(Stores))
        .unwrap();
    serde_json::from_str(&answer).unwrap()
}

fn sync(wallet: &Wallet, server: &Server) -> Result<Value, WalletError> {
    let answer = wallet.project_sync(server.base.clone(), "prj_1".into())?;
    Ok(serde_json::from_str(&answer).unwrap())
}

#[test]
fn the_address_list_is_paged_resumed_and_restarted_once_when_its_cursor_is_refused() {
    let world = Arc::new(Mutex::new(World {
        registered: true,
        ..World::default()
    }));
    let server = server(world.clone(), "bip32");
    let first = wallet();
    assert_eq!(connect_to(&first, &server, "bip32")["outcome"], "connected");
    let page = sync(&first, &server).unwrap();
    assert_eq!(
        (page["added"].as_u64(), page["more"].as_bool()),
        (Some(2), Some(true))
    );
    // Reloaded from what was stored, the next call reads on.
    first.payments_load(first.payments_json().unwrap()).unwrap();
    let page = sync(&first, &server).unwrap();
    assert_eq!(
        (page["added"].as_u64(), page["more"].as_bool()),
        (Some(1), Some(false))
    );
    assert_eq!(page["project"]["known"], 3);

    // The server no longer takes the stored cursor: the list is read from its start.
    world.lock().unwrap().rejected = vec!["b"];
    let page = sync(&first, &server).unwrap();
    assert_eq!(
        (page["added"].as_u64(), page["more"].as_bool()),
        (Some(0), Some(true))
    );
    assert_eq!(sync(&first, &server).unwrap()["more"], false);

    // A server that refuses every cursor is not read in circles.
    world.lock().unwrap().rejected = vec!["a", "b"];
    assert_eq!(sync(&first, &server).unwrap()["more"], true);
    assert!(sync(&first, &server).is_err());
    assert!(sync(&first, &server).is_err());
    server.finish();
}

#[test]
fn fee_deposits_that_could_not_be_looked_at_keep_the_project_unverified() {
    let world = Arc::new(Mutex::new(World {
        fee_bps: 100,
        breaks_after_registration: true,
        ..World::default()
    }));
    let server = server(world.clone(), "create2");
    let wallet = wallet();
    let answer = connect_to(&wallet, &server, "create2");
    assert_eq!(answer["outcome"], "blocked");
    assert_eq!(answer["project"]["blocked"]["code"], "not_verified");
    let refresh = || {
        let answer = wallet
            .project_refresh(
                server.base.clone(),
                "prj_1".into(),
                networks(&server).to_string(),
            )
            .unwrap();
        serde_json::from_str::<Value>(&answer).unwrap()
    };
    // The mark is stored, and nothing hands out addresses meanwhile.
    wallet
        .payments_load(wallet.payments_json().unwrap())
        .unwrap();
    assert!(
        wallet
            .create_store_key(server.base.clone(), "prj_1".into(), "shop".into())
            .is_err()
    );
    assert_eq!(refresh()["unverified"], true);

    let terms = Terms {
        merchant: local(0).merchant,
        fee_recipient: Some(FEE_RECIPIENT.into()),
        fee_bps: 100,
    };
    let used = crate::create2::address(
        crate::create2::DEPLOYED_FACTORY,
        &local(0).namespace,
        &terms.init_code_hash().unwrap(),
        0,
    )
    .unwrap();
    let stored = wallet.payments_json().unwrap();
    world.lock().unwrap().broken_chain = false;
    let healthy = refresh();
    assert_eq!(healthy["unverified"], false);
    assert_eq!(healthy["blocked"], Value::Null);

    wallet.payments_load(stored).unwrap();
    world.lock().unwrap().used_address = Some(used);
    assert_eq!(refresh()["blocked"]["code"], "used_addresses");
    server.finish();
}
