use super::*;
use crate::payments::testing::{WORDS, local, range};
use crate::test_support::Server;
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Memory {
    used: Mutex<BTreeSet<u32>>,
    project: Option<Project>,
}

impl Ledger for Memory {
    fn stored(&self, slot: u32) -> Option<Project> {
        self.project.clone().filter(|p| p.slot == slot)
    }
    fn used(&self, slot: u32) -> bool {
        self.used.lock().unwrap().contains(&slot)
    }
    fn set_used(&self, slot: u32, used: bool) -> anyhow::Result<()> {
        let mut set = self.used.lock().unwrap();
        if used {
            set.insert(slot);
        } else {
            set.remove(&slot);
        }
        Ok(())
    }
}

/// How the fake server and chain behave.
#[derive(Default)]
struct World {
    /// The server knows the account's recovery key.
    exists: bool,
    /// The answer of `POST /v1/projects` other than success: status and code.
    refuse: Option<(u16, &'static str)>,
    /// An address with a transaction.
    used_address: Option<String>,
    broken_chain: bool,
    fee_bps: u16,
    registrations: Vec<Value>,
}

fn view(mode: &str, fee_bps: u16) -> Value {
    let local = local(0);
    let source = if mode == "bip32" {
        json!({"type": "bip32", "fingerprint": local.xpub.fingerprint()})
    } else {
        json!({"type": "create2", "namespace": local.namespace_hex(), "merchant": local.merchant,
               "terms": [range(0, "eip155:31337", 0, fee_bps)]})
    };
    json!({"id": "prj_1", "name": "shop", "address_source": source, "next_address_index": 0,
           "chains": [{"id": "eip155:31337", "name": "Test"}]})
}

/// One server answering both the API and the node.
fn server(world: Arc<Mutex<World>>, mode: &'static str) -> Server {
    Server::start(Arc::new(move |path, body| {
        let mut world = world.lock().unwrap();
        if path == "/" {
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
            if world.broken_chain {
                return (500, json!({}));
            }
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
        match path {
            "/v1/recovery" if world.exists => (200, json!({"id": "rcv_1", "challenge": "c"})),
            "/v1/recovery/rcv_1" => (
                200,
                json!({"project": {"id": "prj_1", "name": "shop"}, "access": {"token": "prf_again"}}),
            ),
            "/v1/projects" => {
                world.registrations.push(body.clone());
                match world.refuse {
                    Some((status, code)) => (status, json!({"error": code})),
                    None => (
                        201,
                        json!({"project": {"id": "prj_1", "name": "shop"}, "access": {"token": "prf_new"}}),
                    ),
                }
            }
            "/v1/project" => (200, view(mode, world.fee_bps)),
            _ => (404, json!({"error": "not_found"})),
        }
    }))
}

async fn run(server: &Server, mode: ProjectMode, ledger: &Memory, invite: Option<&str>) -> Outcome {
    let chains = [Chain {
        chain: "eip155:31337".into(),
        endpoint: server.base.clone(),
        assets: vec![],
    }];
    let request = Request {
        origin: &server.base,
        name: "shop",
        mode,
        invite,
        chains: &chains,
        development: true,
    };
    connect(WORDS, "", 0, &request, ledger).await.unwrap()
}

#[tokio::test]
async fn an_unused_account_is_marked_and_registered_in_either_mode() {
    for (mode, name) in [
        (ProjectMode::Bip32, "bip32"),
        (ProjectMode::Create2, "create2"),
    ] {
        let world = Arc::new(Mutex::new(World::default()));
        let server = server(world.clone(), name);
        let ledger = Memory::default();
        let Outcome::Connected {
            recovered, token, ..
        } = run(&server, mode, &ledger, Some("inv_1")).await
        else {
            panic!("not connected");
        };
        assert!(!recovered && *token == "prf_new" && ledger.used(0));
        let body = world.lock().unwrap().registrations[0].clone();
        let source = match mode {
            ProjectMode::Bip32 => json!({"type": name, "xpub": local(0).xpub}),
            ProjectMode::Create2 => json!({"type": name, "namespace": local(0).namespace_hex(),
                                           "merchant": local(0).merchant}),
        };
        assert_eq!(body["address_source"], source);
        assert_eq!(body["invite"], "inv_1");
        server.finish();
    }
}

#[tokio::test]
async fn a_used_account_is_only_recovered_never_registered() {
    let world = Arc::new(Mutex::new(World::default()));
    let server = server(world.clone(), "bip32");
    let ledger = Memory::default();
    ledger.set_used(0, true).unwrap();
    assert!(matches!(
        run(&server, ProjectMode::Bip32, &ledger, None).await,
        Outcome::NewAccount(NewAccount::Used)
    ));
    world.lock().unwrap().exists = true;
    assert!(matches!(
        run(&server, ProjectMode::Bip32, &ledger, None).await,
        Outcome::Connected {
            recovered: true,
            ..
        }
    ));
    // Its stored project is another one: the account never gets a second.
    let mut held = Project::new(0, &server.base, &local(0));
    held.id = "prj_other".into();
    let ledger = Memory {
        project: Some(held),
        ..Memory::default()
    };
    assert!(matches!(
        run(&server, ProjectMode::Bip32, &ledger, None).await,
        Outcome::NewAccount(NewAccount::Used)
    ));
    assert_eq!(world.lock().unwrap().registrations.len(), 0);
    server.finish();
}

#[tokio::test]
async fn traces_on_chain_or_a_failed_look_prevent_registration() {
    let local = local(0);
    let bip32 = crate::derivation::address(WORDS, "", "m/44'/60'/0'/1/99").unwrap();
    let deposit = crate::create2::address(
        crate::create2::DEPLOYED_FACTORY,
        &local.namespace,
        &Terms::free(&local.merchant).init_code_hash().unwrap(),
        5,
    )
    .unwrap();
    for address in [bip32, deposit] {
        let world = Arc::new(Mutex::new(World {
            used_address: Some(address),
            ..World::default()
        }));
        let server = server(world.clone(), "bip32");
        let ledger = Memory::default();
        assert!(matches!(
            run(&server, ProjectMode::Bip32, &ledger, None).await,
            Outcome::NewAccount(NewAccount::History)
        ));
        assert!(ledger.used(0) && world.lock().unwrap().registrations.is_empty());
        server.finish();
    }
    let world = Arc::new(Mutex::new(World {
        broken_chain: true,
        ..World::default()
    }));
    let server = server(world.clone(), "bip32");
    let ledger = Memory::default();
    assert!(matches!(
        run(&server, ProjectMode::Bip32, &ledger, None).await,
        Outcome::ProbeFailed
    ));
    assert!(!ledger.used(0) && world.lock().unwrap().registrations.is_empty());
    server.finish();
}

#[tokio::test]
async fn a_refused_registration_leaves_the_account_unused_a_lost_one_does_not() {
    let world = Arc::new(Mutex::new(World {
        refuse: Some((403, "invite_required")),
        ..World::default()
    }));
    let server = server(world.clone(), "bip32");
    let ledger = Memory::default();
    assert!(matches!(
        run(&server, ProjectMode::Bip32, &ledger, None).await,
        Outcome::Refused(code) if code == "invite_required"
    ));
    assert!(!ledger.used(0));
    world.lock().unwrap().refuse = Some((503, "database_unavailable"));
    let chains = [Chain {
        chain: "eip155:31337".into(),
        endpoint: server.base.clone(),
        assets: vec![],
    }];
    let request = Request {
        origin: &server.base,
        name: "shop",
        mode: ProjectMode::Bip32,
        invite: None,
        chains: &chains,
        development: true,
    };
    assert!(connect(WORDS, "", 0, &request, &ledger).await.is_err());
    assert!(ledger.used(0), "the server may have stored it");
    server.finish();
}
