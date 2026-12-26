use super::*;
use crate::payments::check::{Cached, Holdings};
use crate::payments::testing::{local, view_of};
use crate::payments::view::ProjectMode;
use crate::test_support::Server;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const TOKEN: &str = "0x00000000000000000000000000000000000000c3";
const ASSET: &str = "eip155:31337/erc20:0x00000000000000000000000000000000000000c3";
const COIN: &str = "eip155:31337/slip44:60";
const PAYER: &str = "0x00000000000000000000000000000000000000b1";
const HEAD: u64 = 50_000;

fn project(asset: &str, balances: &[(u32, u64)]) -> Project {
    let local = local(0);
    let mut project = Project::new(0, "https://api.example", &local);
    project
        .adopt(&view_of(0, ProjectMode::Bip32, 10), &local)
        .unwrap();
    let mut holdings = Holdings::default();
    for (index, amount) in balances {
        holdings.values.insert(
            *index,
            Cached {
                amount: (*amount).into(),
                checked_at: 1,
            },
        );
    }
    project.balances.insert(asset.into(), holdings);
    project
}

/// A node with token transfers at given blocks, refusing ranges wider than `widest`.
fn node(logs: Vec<(u64, String, u64)>, widest: u64, ranges: Arc<Mutex<Vec<u64>>>) -> Server {
    Server::start(Arc::new(move |_, body| {
        let id = body["id"].clone();
        let result = match body["method"].as_str().unwrap() {
            "eth_chainId" => json!("0x7a69"),
            "eth_blockNumber" => json!(format!("0x{HEAD:x}")),
            _ => {
                let filter = &body["params"][0];
                let block = |key: &str| {
                    u64::from_str_radix(&filter[key].as_str().unwrap()[2..], 16).unwrap()
                };
                let (from, to) = (block("fromBlock"), block("toBlock"));
                if to - from + 1 > widest {
                    return (
                        200,
                        json!({"jsonrpc": "2.0", "id": id, "error": {"code": -1, "message": "range"}}),
                    );
                }
                ranges.lock().unwrap().push(to);
                let wanted = filter["topics"][2].as_array().unwrap().clone();
                let word = |a: &str| format!("0x{:0>64}", &a[2..]);
                Value::Array(
                    logs.iter()
                        .filter(|(at, to_address, _)| {
                            (from..=to).contains(at)
                                && wanted.iter().any(|w| *w == json!(word(to_address)))
                        })
                        .map(|(at, to_address, amount)| {
                            json!({"address": TOKEN, "blockNumber": format!("0x{at:x}"),
                                   "logIndex": "0x0",
                                   "transactionHash": format!("0x{:064x}", at),
                                   "topics": [TRANSFER, word(PAYER), word(to_address)],
                                   "data": format!("0x{amount:064x}")})
                        })
                        .collect(),
                )
            }
        };
        (200, json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }))
}

fn address(project: &Project, index: u32) -> String {
    project
        .addresses()
        .unwrap()
        .get("eip155:31337", index)
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn payers_are_known_only_when_their_transfers_cover_the_balance() {
    let mut project = project(ASSET, &[(0, 100), (1, 100)]);
    let logs = vec![
        (49_000, address(&project, 0), 60),
        (20_000, address(&project, 0), 40),
        // Only half of address 1 is explained.
        (48_000, address(&project, 1), 50),
    ];
    let ranges = Arc::new(Mutex::new(Vec::new()));
    let server = node(logs, 2_000, ranges.clone());
    let keys = Keys::default();
    let sources = Sources {
        endpoint: &server.base,
        keys: &keys,
        development: true,
    };
    let mut progress = step(&mut project, ASSET, &sources, false).await.unwrap();
    assert!(!progress.finished, "one step is bounded");
    // The stored state resumes where it was.
    project = serde_json::from_str(&serde_json::to_string(&project).unwrap()).unwrap();
    for _ in 0..20 {
        if progress.finished {
            break;
        }
        progress = step(&mut project, ASSET, &sources, false).await.unwrap();
    }
    assert_eq!(
        progress,
        Progress {
            checked: 1,
            not_checked: 1,
            finished: true
        }
    );
    let findings = &project.payers[ASSET];
    assert_eq!(findings[&0].payers, [PAYER]);
    assert!(findings[&0].covers(&100u8.into()));
    assert!(!findings[&1].covers(&100u8.into()));
    assert!(findings[&1].covers(&50u8.into()));
    let read = ranges.lock().unwrap();
    assert!(read.windows(2).all(|w| w[0] > w[1]), "newest first");
    server.finish();
}

#[tokio::test]
async fn the_coin_without_an_indexer_is_never_checked_and_never_clean() {
    let mut project = project(COIN, &[(0, 5)]);
    let keys = Keys::default();
    let sources = Sources {
        endpoint: "https://unused.example",
        keys: &keys,
        development: false,
    };
    let progress = step(&mut project, COIN, &sources, false).await.unwrap();
    assert_eq!(
        progress,
        Progress {
            checked: 0,
            not_checked: 1,
            finished: true
        }
    );
    let mut none = Finding::default();
    assert!(!none.covers(&BigUint::default()));
    for i in 0..=MAX_PAYERS {
        none.add(&format!("0x{i:040x}"), &1u8.into());
    }
    assert!(none.overflow && none.accounted().is_none());
}
