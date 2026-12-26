use super::*;
use crate::payments::testing::{local, view_of};
use crate::payments::view::{ChainInfo, ProjectMode};
use crate::test_support::Server;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const CHAIN: &str = "eip155:31337";
const COIN: &str = "eip155:31337/slip44:60";

/// A node holding the given coin balances; while `broken`, every balance read is refused.
fn node(balances: Arc<Mutex<BTreeMap<String, u64>>>, broken: Arc<Mutex<bool>>) -> Server {
    Server::start(Arc::new(move |_, body| {
        let answer = |call: &Value| {
            let id = call["id"].clone();
            match call["method"].as_str().unwrap() {
                "eth_chainId" => json!({"jsonrpc": "2.0", "id": id, "result": "0x7a69"}),
                _ if *broken.lock().unwrap() => {
                    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -1, "message": "no"}})
                }
                _ => {
                    let address = call["params"][0].as_str().unwrap();
                    let value = balances.lock().unwrap().get(address).copied().unwrap_or(0);
                    json!({"jsonrpc": "2.0", "id": id, "result": format!("0x{value:x}")})
                }
            }
        };
        let answer = match body.as_array() {
            Some(calls) => Value::Array(calls.iter().map(answer).collect()),
            None => answer(body),
        };
        (200, answer)
    }))
}

fn project(next: u32) -> Project {
    let local = local(0);
    let mut view = view_of(0, ProjectMode::Bip32, next);
    view.chains = vec![ChainInfo {
        id: CHAIN.into(),
        name: "Test".into(),
        assets: vec![],
    }];
    let mut project = Project::new(0, "https://api.example", &local);
    project.adopt(&view, &local).unwrap();
    project
}

fn request(kind: Kind, limit: Option<u32>) -> Request {
    Request {
        kind,
        limit,
        chains: vec![Watched {
            chain: CHAIN.into(),
            assets: vec![COIN.into()],
        }],
    }
}

async fn step(project: &mut Project, server: &Server, kind: Kind) -> bool {
    let Some(portion) = portion(project, kind).unwrap() else {
        return false;
    };
    let reads = read(&portion, &server.base, true)
        .await
        .map_err(|e| e.to_string());
    apply(project, &portion, reads);
    true
}

fn address(project: &Project, index: u32) -> String {
    project
        .addresses()
        .unwrap()
        .get(CHAIN, index)
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn a_full_check_finds_unlisted_payments_resumes_and_keeps_values_on_errors() {
    let balances = Arc::new(Mutex::new(BTreeMap::new()));
    let broken = Arc::new(Mutex::new(false));
    let server = node(balances.clone(), broken.clone());
    let mut project = project(900);
    // A small payment and a late one, neither listed by the server.
    balances.lock().unwrap().insert(address(&project, 3), 1);
    balances.lock().unwrap().insert(address(&project, 899), 7);
    start(&mut project, &request(Kind::All, None)).unwrap();
    assert!(step(&mut project, &server, Kind::All).await);
    let first = progress(&project, Kind::All).unwrap();
    assert_eq!((first.total, first.done, first.found), (900, 400, 1));

    // Stopped here; the stored state continues where it was.
    let mut project: Project =
        serde_json::from_str(&serde_json::to_string(&project).unwrap()).unwrap();
    *broken.lock().unwrap() = true;
    assert!(step(&mut project, &server, Kind::All).await);
    let failed = progress(&project, Kind::All).unwrap();
    assert_eq!(failed.done, 400, "a failed portion does not advance");
    assert_eq!(failed.errors.len(), 1);
    *broken.lock().unwrap() = false;
    while step(&mut project, &server, Kind::All).await {}
    let done = progress(&project, Kind::All).unwrap();
    assert!(done.finished && done.errors.is_empty());
    assert_eq!(done.found, 2);
    assert_eq!(project.known[CHAIN].iter().collect::<Vec<_>>(), [3, 899]);
    let total = &totals(&project)[0];
    assert_eq!((total.total.as_str(), total.addresses), ("8", 2));
    assert!(!total.missing && total.stale == 0 && total.checked_at.is_some());

    // A refresh that cannot read keeps the values and says they are stale.
    *broken.lock().unwrap() = true;
    start(&mut project, &request(Kind::Known, None)).unwrap();
    step(&mut project, &server, Kind::Known).await;
    let total = &totals(&project)[0];
    assert_eq!((total.total.as_str(), total.stale), ("8", 2));
    assert!(total.missing);

    // An address synced since is missing until it is read; a swept one leaves the total.
    *broken.lock().unwrap() = false;
    balances.lock().unwrap().remove(&address(&project, 3));
    while step(&mut project, &server, Kind::Known).await {}
    assert_eq!(totals(&project)[0].total, "7");
    let cursor = project.cursor.clone();
    project
        .take_page(cursor.as_deref(), &[(CHAIN, 5)], "next", false)
        .unwrap();
    assert!(totals(&project)[0].missing);
    server.finish();
}

#[tokio::test]
async fn a_higher_limit_reads_past_the_next_index_and_an_unreachable_node_is_not_zero() {
    let balances = Arc::new(Mutex::new(BTreeMap::new()));
    let server = node(balances.clone(), Arc::new(Mutex::new(false)));
    let mut project = project(2);
    balances.lock().unwrap().insert(address(&project, 40), 5);
    assert_eq!(
        start(&mut project, &request(Kind::All, Some(50)))
            .unwrap()
            .total,
        50
    );
    while step(&mut project, &server, Kind::All).await {}
    assert_eq!(totals(&project)[0].total, "5");
    let url = server.base.clone();
    server.finish();
    start(&mut project, &request(Kind::Known, None)).unwrap();
    let portion = portion(&mut project, Kind::Known).unwrap().unwrap();
    let outcome = read(&portion, &url, true).await.map_err(|e| e.to_string());
    apply(&mut project, &portion, outcome);
    assert_eq!(totals(&project)[0].total, "5");
    assert_eq!(totals(&project)[0].stale, 1);
}

#[tokio::test]
async fn a_read_that_always_fails_is_passed_and_reported_but_a_failing_node_is_not() {
    const TOKEN: &str = "eip155:31337/erc20:0x1111111111111111111111111111111111111111";
    let mut project = project(900);
    let reverting = address(&project, 3)[2..].to_string();
    let malformed = address(&project, 4)[2..].to_string();
    let limited = Arc::new(Mutex::new(true));
    let node_limited = limited.clone();
    let server = Server::start(Arc::new(move |_, body| {
        let answer = |call: &Value| {
            let id = call["id"].clone();
            if call["method"] == "eth_chainId" {
                return json!({"jsonrpc": "2.0", "id": id, "result": "0x7a69"});
            }
            if *node_limited.lock().unwrap() {
                return json!({"jsonrpc": "2.0", "id": id,
                              "error": {"code": -32005, "message": "limit exceeded"}});
            }
            let data = call["params"][0]["data"].as_str().unwrap_or_default();
            if data.ends_with(&reverting) {
                json!({"jsonrpc": "2.0", "id": id,
                       "error": {"code": 3, "message": "execution reverted"}})
            } else if data.ends_with(&malformed) {
                json!({"jsonrpc": "2.0", "id": id, "result": "0x"})
            } else {
                json!({"jsonrpc": "2.0", "id": id, "result": "0x2"})
            }
        };
        let answer = match body.as_array() {
            Some(calls) => Value::Array(calls.iter().map(answer).collect()),
            None => answer(body),
        };
        (200, answer)
    }));
    let request = Request {
        kind: Kind::All,
        limit: None,
        chains: vec![Watched {
            chain: CHAIN.into(),
            assets: vec![TOKEN.into()],
        }],
    };
    start(&mut project, &request).unwrap();
    assert!(step(&mut project, &server, Kind::All).await);
    assert_eq!(progress(&project, Kind::All).unwrap().done, 0);
    assert_eq!(progress(&project, Kind::All).unwrap().errors.len(), 1);
    *limited.lock().unwrap() = false;
    while step(&mut project, &server, Kind::All).await {}
    let done = progress(&project, Kind::All).unwrap();
    assert!(done.finished && done.errors.is_empty());
    assert_eq!(
        done.unreadable,
        [Unreadable {
            chain: CHAIN.into(),
            asset: TOKEN.into(),
            addresses: 2,
        }]
    );
    let total = &totals(&project)[0];
    assert_eq!((total.total.as_str(), total.unreadable), ("1796", 2));
    assert!(total.missing && total.stale == 0);
    assert!(!project.balances[TOKEN].read.contains(3));
    server.finish();
}

#[tokio::test]
async fn a_refresh_never_discards_a_stopped_full_check() {
    let server = node(Arc::default(), Arc::default());
    let mut project = project(900);
    project
        .take_page(None, &[(CHAIN, 5)], "next", false)
        .unwrap();
    start(&mut project, &request(Kind::All, None)).unwrap();
    assert!(step(&mut project, &server, Kind::All).await);
    start(&mut project, &request(Kind::Known, None)).unwrap();
    while step(&mut project, &server, Kind::Known).await {}
    assert!(progress(&project, Kind::Known).unwrap().finished);
    let full = progress(&project, Kind::All).unwrap();
    assert_eq!((full.done, full.finished), (400, false));
    server.finish();
}
