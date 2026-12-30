use super::*;
use crate::eip712;
use crate::send::plan::{self, Holder, Input, Outcome, Support, Want};
use crate::send::testing::{
    CHAIN, Chain, ETHER, MAX_FEE, Node, RECIPIENT, TOKEN, WORDS, decode, hash_of, own, payment,
    token_asset,
};
use crate::spending::Mode;
use std::sync::Mutex;

/// A journal that remembers every state it was given.
#[derive(Default)]
struct Memory {
    states: Mutex<Vec<String>>,
    broken: std::sync::atomic::AtomicBool,
}

impl Journal for Memory {
    fn record(&self, state_json: &str) -> bool {
        if self.broken.load(std::sync::atomic::Ordering::SeqCst) {
            return false;
        }
        self.states.lock().unwrap().push(state_json.to_string());
        true
    }
}

impl Memory {
    fn last(&self) -> String {
        self.states.lock().unwrap().last().unwrap().clone()
    }
}

fn holder(path_address: (String, String), balance: u128, native: u128) -> Holder {
    Holder {
        path: path_address.0,
        address: path_address.1,
        balance: BigUint::from(balance),
        native: BigUint::from(native),
        gas: 62_500,
        source: Ok(()),
        payer: true,
    }
}

/// A plan paying the recipient everything from `count` gasless payment addresses holding
/// 1000 tokens each, topped up by the account's first own address.
fn plan_for(count: usize, support: Support) -> Plan {
    let mut holders = vec![holder(own(0), 0, 10 * ETHER)];
    holders.extend((0..count).map(|i| holder(payment(i), 1_000, 0)));
    let (fee, expected) = (BigUint::from(MAX_FEE), BigUint::from(15_000_000_000u64));
    let network = CHAIN;
    let asset = token_asset();
    match plan::build(&Input {
        network,
        asset: &asset,
        recipient: RECIPIENT,
        want: Want::Max,
        native_asset: false,
        holders: &holders,
        prefer: None,
        payers: &[],
        gas_help: true,
        mode: Mode::Eip1559,
        max_fee_per_gas: &fee,
        expected_fee_per_gas: &expected,
        top_up_gas: 26_250,
        data_fees: &plan::DataFees::default(),
        support,
        fee_budget: None,
        max_fee_percent: 25,
        worth: None,
    }) {
        Outcome::Plan(plan) => *plan,
        Outcome::Problem(problem) => panic!("{problem:?}"),
    }
}

fn node_for(count: usize) -> Node {
    let mut chain = Chain::new();
    chain.auto_mine = true;
    chain.native.insert(own(0).1, 10 * ETHER);
    for i in 0..count {
        chain.token.insert(payment(i).1, 1_000);
    }
    Node::start(chain)
}

fn run_for(plan: Plan, node: &Node, batch: u32) -> Run {
    Run::new(
        plan,
        BigUint::from(1_000_000_000u64),
        Some(Capability::default()),
        &node.url(),
        true,
        batch,
    )
    .unwrap()
}

fn keys() -> KeyChain {
    KeyChain::new(WORDS, "").unwrap()
}

async fn finish(run: &mut Run, journal: &Memory) -> Progress {
    for _ in 0..40 {
        let progress = run.advance(&keys(), journal).await.unwrap();
        if progress.finished {
            return progress;
        }
    }
    panic!("the run did not finish");
}

#[tokio::test]
async fn a_run_tops_up_first_then_sends_in_rounds_one_nonce_sequence_per_payer() {
    let node = node_for(3);
    let plan = plan_for(3, Support::default());
    assert_eq!(plan.steps.len(), 6);
    let mut run = run_for(plan, &node, 2);
    let journal = Memory::default();
    let progress = finish(&mut run, &journal).await;
    assert_eq!((progress.confirmed, progress.failed), (6, 0));
    assert_eq!((progress.transfers_done, progress.transfers), (3, 3));
    let chain = node.chain();
    assert_eq!(chain.sent.len(), 6);
    assert_eq!(chain.token[RECIPIENT], 3_000);
    // The first own address funded all three sources: nonces 0, 1, 2, signed in order.
    let funded: Vec<u64> = chain
        .sent
        .iter()
        .map(|raw| decode(raw))
        .filter(|tx| tx.signer == own(0).1)
        .map(|tx| tx.nonce)
        .collect();
    assert_eq!(funded, [0, 1, 2]);
    // A transfer is never sent before the top-up it needs was mined: 2 per round.
    assert!(journal.states.lock().unwrap().len() >= 3);
}

#[tokio::test]
async fn the_journal_has_the_signed_state_before_anything_is_broadcast_and_a_broken_one_stops_the_round()
 {
    let node = node_for(2);
    let journal = Memory::default();
    journal
        .broken
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut run = run_for(plan_for(2, Support::default()), &node, 25);
    assert!(run.advance(&keys(), &journal).await.is_err());
    assert_eq!(node.chain().sent.len(), 0, "nothing sent without a journal");
    assert_eq!(run.progress().waiting, 4, "nothing stays signed either");
    journal
        .broken
        .store(false, std::sync::atomic::Ordering::SeqCst);
    run.advance(&keys(), &journal).await.unwrap();
    // The first journaled state already holds the raw transactions that were then sent.
    let first: Value = serde_json::from_str(&journal.states.lock().unwrap()[0]).unwrap();
    let signed = first["states"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["state"] == "signed")
        .count();
    assert_eq!(signed, 2);
    assert_eq!(node.chain().sent.len(), 2);
}

#[tokio::test]
async fn an_interrupted_run_resumes_without_signing_or_paying_anything_twice() {
    let node = node_for(3);
    node.chain().auto_mine = false;
    let journal = Memory::default();
    let mut run = run_for(plan_for(3, Support::default()), &node, 25);
    run.advance(&keys(), &journal).await.unwrap();
    assert_eq!(node.chain().sent.len(), 3, "three top-ups, none mined");
    let before: Vec<Vec<u8>> = node.chain().sent.clone();
    // The app is killed here. A new session resumes from what the journal holds.
    drop(run);
    let mut resumed = Run::resume(&journal.last(), &node.url(), true, 25).unwrap();
    assert_eq!(resumed.progress().sent, 3);
    resumed.advance(&keys(), &journal).await.unwrap();
    // The same bytes were offered again: the node still holds exactly the same three.
    assert_eq!(node.chain().sent, before);
    // They are mined, and the run goes on to the transfers.
    let hashes: Vec<String> = before.iter().map(|r| hash_of(r)).collect();
    for hash in &hashes {
        node.chain().mine(hash, true);
    }
    node.chain().auto_mine = true;
    let progress = finish(&mut resumed, &journal).await;
    assert_eq!((progress.confirmed, progress.failed), (6, 0));
    let chain = node.chain();
    assert_eq!(chain.sent.len(), 6, "no step was sent twice");
    let mut nonces: Vec<(String, u64)> = chain
        .sent
        .iter()
        .map(|raw| decode(raw))
        .map(|tx| (tx.signer, tx.nonce))
        .collect();
    nonces.sort();
    nonces.dedup();
    assert_eq!(nonces.len(), 6, "every (sender, nonce) is used once");
    assert_eq!(chain.token[RECIPIENT], 3_000);
}

#[tokio::test]
async fn a_signed_transaction_that_never_arrived_is_rebroadcast_unchanged() {
    let node = node_for(1);
    node.chain().auto_mine = false;
    let journal = Memory::default();
    let mut run = run_for(plan_for(1, Support::default()), &node, 25);
    run.advance(&keys(), &journal).await.unwrap();
    // The node loses the transaction (a restart, a full pool).
    let lost = node.chain().sent.clone();
    node.chain().sent.clear();
    let mut resumed = Run::resume(&journal.last(), &node.url(), true, 25).unwrap();
    resumed.advance(&keys(), &journal).await.unwrap();
    assert_eq!(node.chain().sent, lost);
}

#[tokio::test]
async fn a_nonce_taken_by_another_transaction_fails_the_step_and_what_waited_for_it() {
    let node = node_for(1);
    node.chain().auto_mine = false;
    let journal = Memory::default();
    let mut run = run_for(plan_for(1, Support::default()), &node, 25);
    run.advance(&keys(), &journal).await.unwrap();
    // Someone else used the payer's nonce 0 (no receipt for ours).
    node.chain().latest.insert(own(0).1, 1);
    let mut resumed = Run::resume(&journal.last(), &node.url(), true, 25).unwrap();
    let progress = finish(&mut resumed, &journal).await;
    assert_eq!((progress.failed, progress.confirmed), (2, 0));
    let lost = hash_of(&node.chain().sent[0]);
    assert_eq!(progress.steps[0].hash.as_ref(), Some(&lost));
    assert_eq!(node.chain().sent.len(), 1, "the transfer was never sent");
}

#[tokio::test]
async fn a_node_that_is_behind_fails_no_step() {
    // Each in turn: the nonce is used but the receipt is not there yet, and the balance, the
    // simulation and the nonce are from before the top-up.
    for method in [
        "eth_getTransactionReceipt",
        "eth_getBalance",
        "eth_estimateGas",
        "eth_getTransactionCount",
    ] {
        let node = node_for(2);
        let journal = Memory::default();
        let mut run = run_for(plan_for(2, Support::default()), &node, 25);
        run.advance(&keys(), &journal).await.unwrap();
        node.chain().behind.insert(method, 4);
        let progress = finish(&mut run, &journal).await;
        assert_eq!((progress.confirmed, progress.failed), (4, 0), "{method}");
        assert_eq!(node.chain().sent.len(), 4, "{method}");
        assert_eq!(node.chain().token[RECIPIENT], 2_000, "{method}");
    }
}

#[tokio::test]
async fn a_broadcast_cut_off_is_made_up_for_in_the_next_round() {
    let node = node_for(3);
    node.chain().cut = 1;
    let journal = Memory::default();
    let mut run = run_for(plan_for(3, Support::default()), &node, 25);
    assert!(run.advance(&keys(), &journal).await.is_err());
    assert_eq!(node.chain().sent.len(), 0);
    let progress = finish(&mut run, &journal).await;
    assert_eq!((progress.confirmed, progress.failed), (6, 0));
    assert_eq!(node.chain().sent.len(), 6, "nothing was signed twice");
}

#[tokio::test]
async fn a_transaction_the_node_forgot_is_sent_again_unchanged() {
    let node = node_for(1);
    node.chain().auto_mine = false;
    let journal = Memory::default();
    let mut run = run_for(plan_for(1, Support::default()), &node, 25);
    run.advance(&keys(), &journal).await.unwrap();
    let forgotten = std::mem::take(&mut node.chain().sent);
    for _ in 0..REBROADCAST_ROUNDS {
        run.advance(&keys(), &journal).await.unwrap();
    }
    assert_eq!(node.chain().sent, forgotten);
}

#[tokio::test]
async fn a_nonce_given_back_is_used_before_later_ones() {
    let node = node_for(2);
    node.chain().auto_mine = false;
    // One payer tops up two addresses: the first transaction is lost, the second is queued.
    let journal = Memory::default();
    let mut run = run_for(plan_for(2, Support::default()), &node, 25);
    run.advance(&keys(), &journal).await.unwrap();
    node.chain().sent.remove(0);
    run.states[0] = State::Waiting;
    run.advance(&keys(), &journal).await.unwrap();
    let nonces: Vec<u64> = node.chain().sent.iter().map(|r| decode(r).nonce).collect();
    assert_eq!(nonces, [1, 0]);
}

#[tokio::test]
async fn a_transfer_the_chain_would_reject_is_never_signed() {
    let node = node_for(2);
    node.chain().frozen.insert(payment(0).1);
    let journal = Memory::default();
    // With top-ups off the table (own funds), the frozen source's transfer fails its
    // simulation at signing, and the other goes through.
    let mut run = run_for(plan_for(2, Support::default()), &node, 25);
    let progress = finish(&mut run, &journal).await;
    assert_eq!(progress.failed, 1);
    assert_eq!(progress.transfers_done, 1);
    assert_eq!(node.chain().token[RECIPIENT], 1_000);
    assert!(
        node.chain()
            .sent
            .iter()
            .map(|r| decode(r))
            .all(|tx| tx.signer != payment(0).1)
    );
}

#[tokio::test]
async fn the_wrong_chain_is_refused_before_anything_is_signed() {
    let node = node_for(1);
    node.chain().chain_id = 1;
    let mut run = run_for(plan_for(1, Support::default()), &node, 25);
    assert!(run.advance(&keys(), &Memory::default()).await.is_err());
    assert_eq!(node.chain().sent.len(), 0);
}

#[tokio::test]
async fn a_node_that_refuses_the_transaction_fails_the_step() {
    let node = node_for(1);
    node.chain().refuse = true;
    let mut run = run_for(plan_for(1, Support::default()), &node, 25);
    let progress = finish(&mut run, &Memory::default()).await;
    assert_eq!(progress.confirmed, 0);
    assert_eq!(progress.failed, 2);
}

#[tokio::test]
async fn only_the_plans_own_addresses_can_sign() {
    let node = node_for(1);
    let mut plan = plan_for(1, Support::default());
    plan.steps[0].payer_path = own(1).0;
    let mut run = run_for(plan, &node, 25);
    assert!(run.advance(&keys(), &Memory::default()).await.is_err());
    assert_eq!(node.chain().sent.len(), 0);
}

#[test]
fn a_journal_that_does_not_add_up_is_refused() {
    let node = node_for(1);
    let run = run_for(plan_for(1, Support::default()), &node, 25);
    let good = run.saved().unwrap();
    assert!(Run::resume(&good, &node.url(), true, 25).is_ok());
    let tamper = |edit: &dyn Fn(&mut Value)| {
        let mut value: Value = serde_json::from_str(&good).unwrap();
        edit(&mut value);
        Run::resume(&value.to_string(), &node.url(), true, 25).is_err()
    };
    // Another recipient than the one the reviewed plan names in a step.
    assert!(tamper(
        &|v| v["plan"]["steps"][1]["to"] = json!("0x00000000000000000000000000000000000bad01")
    ));
    // A top-up redirected.
    assert!(tamper(
        &|v| v["plan"]["steps"][0]["to"] = json!("0x00000000000000000000000000000000000bad01")
    ));
    // More than the plan's amount.
    assert!(tamper(&|v| v["plan"]["steps"][1]["amount"] = json!("1001")));
    // A fee that is not gas times the cap.
    assert!(tamper(
        &|v| v["plan"]["steps"][0]["maximum_fee"] = json!("1")
    ));
    // A step state count that does not match the steps.
    assert!(tamper(&|v| v["states"] = json!([])));
    // A signed step whose hash is not its raw transaction's.
    assert!(tamper(
        &|v| v["states"][0] = json!({"state": "signed", "detail": {"hash": format!("0x{}", "11".repeat(32)), "nonce": 0, "raw": "0x02"}})
    ));
    // Unknown fields and versions.
    assert!(tamper(&|v| v["extra"] = json!(1)));
    assert!(tamper(&|v| v["version"] = json!(VERSION + 1)));
}

#[test]
fn a_plan_that_pays_someone_else_than_its_recipient_is_not_run() {
    let mut plan = plan_for(1, Support::default());
    plan.steps[1].to = "0x00000000000000000000000000000000000bad01".into();
    assert!(check(&plan).is_err());
    let plan = plan_for(2, Support::default());
    assert!(check(&plan).is_ok());
    let _ = TOKEN;
}

fn token_capability(authorization: bool, permit: bool) -> Capability {
    Capability {
        domain: Some(crate::send::testing::token_domain()),
        authorization,
        permit,
    }
}

fn signed_plan(support: Support) -> Plan {
    let holders = vec![holder(own(0), 0, 10 * ETHER), holder(payment(0), 600, 0)];
    let (fee, expected) = (BigUint::from(MAX_FEE), BigUint::from(MAX_FEE));
    let asset = token_asset();
    match plan::build(&Input {
        network: CHAIN,
        asset: &asset,
        recipient: RECIPIENT,
        want: Want::Max,
        native_asset: false,
        holders: &holders,
        prefer: None,
        payers: &[],
        gas_help: true,
        mode: Mode::Eip1559,
        max_fee_per_gas: &fee,
        expected_fee_per_gas: &expected,
        top_up_gas: 26_250,
        data_fees: &plan::DataFees::default(),
        support,
        fee_budget: None,
        max_fee_percent: 25,
        worth: None,
    }) {
        Outcome::Plan(plan) => *plan,
        Outcome::Problem(problem) => panic!("{problem:?}"),
    }
}

fn arg(data: &[u8], index: usize) -> &[u8] {
    &data[4 + 32 * index..4 + 32 * (index + 1)]
}

#[tokio::test]
async fn an_authorization_is_signed_by_the_owner_for_the_recipient_and_paid_by_the_payer() {
    let node = node_for(0);
    node.chain().authorization = true;
    let plan = signed_plan(Support {
        authorization: true,
        permit: false,
    });
    assert_eq!(plan.steps[0].kind, Kind::Authorization);
    let mut run = Run::new(
        plan,
        BigUint::from(1_000_000_000u64),
        Some(token_capability(true, false)),
        &node.url(),
        true,
        25,
    )
    .unwrap();
    let progress = finish(&mut run, &Memory::default()).await;
    assert_eq!((progress.confirmed, progress.failed), (1, 0));
    let sent = node.chain().sent.clone();
    assert_eq!(sent.len(), 1);
    let tx = decode(&sent[0]);
    assert_eq!(tx.signer, own(0).1);
    assert_eq!(tx.to, TOKEN);
    assert_eq!(&tx.data[..4], &[0xe3, 0xee, 0x16, 0x0e]);
    assert_eq!(arg(&tx.data, 0), abi::word_address(&payment(0).1).unwrap());
    assert_eq!(arg(&tx.data, 1), abi::word_address(RECIPIENT).unwrap());
    assert_eq!(
        BigUint::from_bytes_be(arg(&tx.data, 2)),
        BigUint::from(600u32)
    );
    let valid_before = u64::try_from(BigUint::from_bytes_be(arg(&tx.data, 4))).unwrap();
    let now = unix_now().unwrap();
    assert!((now + 800..=now + SIGNATURE_LIFETIME).contains(&valid_before));
    let nonce: [u8; 32] = arg(&tx.data, 5).try_into().unwrap();
    assert_ne!(nonce, [0u8; 32]);
    let value = BigUint::from(600u32);
    let digest = eip712::Transfer {
        from: &payment(0).1,
        to: RECIPIENT,
        value: &value,
        valid_after: 0,
        valid_before,
        nonce,
    }
    .digest(&crate::send::testing::token_domain().separator().unwrap())
    .unwrap();
    let mut signature = [0u8; 64];
    signature[..32].copy_from_slice(arg(&tx.data, 7));
    signature[32..].copy_from_slice(arg(&tx.data, 8));
    let v = arg(&tx.data, 6)[31];
    assert_eq!(
        crate::test_support::recover(&digest, &signature, v - 27),
        payment(0).1
    );
}

#[tokio::test]
async fn a_permit_is_signed_for_the_payer_and_its_transfer_waits_for_the_permit() {
    let node = node_for(0);
    node.chain().permit = true;
    node.chain().auto_mine = false;
    let plan = signed_plan(Support {
        authorization: false,
        permit: true,
    });
    assert_eq!(
        plan.steps.iter().map(|s| s.kind).collect::<Vec<_>>(),
        [Kind::Permit, Kind::TransferFrom]
    );
    let mut run = Run::new(
        plan,
        BigUint::from(1_000_000_000u64),
        Some(token_capability(false, true)),
        &node.url(),
        true,
        25,
    )
    .unwrap();
    let journal = Memory::default();
    run.advance(&keys(), &journal).await.unwrap();
    // The permit is not mined yet: nothing more is sent.
    run.advance(&keys(), &journal).await.unwrap();
    assert_eq!(node.chain().sent.len(), 1);
    let hash = hash_of(&node.chain().sent[0]);
    node.chain().mine(&hash, true);
    node.chain().auto_mine = true;
    finish(&mut run, &journal).await;
    let sent = node.chain().sent.clone();
    assert_eq!(sent.len(), 2);
    let (permit, transfer) = (decode(&sent[0]), decode(&sent[1]));
    assert_eq!(
        (permit.signer.as_str(), transfer.signer.as_str()),
        (own(0).1.as_str(), own(0).1.as_str())
    );
    assert_eq!((permit.nonce, transfer.nonce), (0, 1));
    assert_eq!(
        transfer.data,
        abi::transfer_from(&payment(0).1, RECIPIENT, &BigUint::from(600u32)).unwrap()
    );
    assert_eq!(&permit.data[..4], &[0xd5, 0x05, 0xac, 0xcf]);
    assert_eq!(
        arg(&permit.data, 0),
        abi::word_address(&payment(0).1).unwrap()
    );
    assert_eq!(arg(&permit.data, 1), abi::word_address(&own(0).1).unwrap());
    let deadline = u64::try_from(BigUint::from_bytes_be(arg(&permit.data, 3))).unwrap();
    assert!(deadline <= unix_now().unwrap() + SIGNATURE_LIFETIME);
    let (value, nonce) = (BigUint::from(600u32), BigUint::default());
    let digest = eip712::Permit {
        owner: &payment(0).1,
        spender: &own(0).1,
        value: &value,
        nonce: &nonce,
        deadline,
    }
    .digest(&crate::send::testing::token_domain().separator().unwrap())
    .unwrap();
    let mut signature = [0u8; 64];
    signature[..32].copy_from_slice(arg(&permit.data, 5));
    signature[32..].copy_from_slice(arg(&permit.data, 6));
    assert_eq!(
        crate::test_support::recover(&digest, &signature, arg(&permit.data, 4)[31] - 27),
        payment(0).1
    );
}

#[tokio::test]
async fn a_call_above_the_reviewed_ceiling_is_refused_before_it_is_signed() {
    let node = node_for(0);
    node.chain().authorization = true;
    let plan = signed_plan(Support {
        authorization: true,
        permit: false,
    });
    let mut run = Run::new(
        plan,
        BigUint::from(1_000_000_000u64),
        Some(token_capability(true, false)),
        &node.url(),
        true,
        25,
    )
    .unwrap();
    // The chain's estimate of the signed call (which validates the signature on chain) is
    // what is held to the reviewed limit.
    node.chain().authorization_gas = 150_001;
    let progress = finish(&mut run, &Memory::default()).await;
    assert_eq!(progress.failed, 1);
    assert_eq!(node.chain().sent.len(), 0);
}

#[tokio::test]
async fn a_resumed_run_probes_the_token_for_the_signatures_it_still_has_to_make() {
    let node = node_for(0);
    node.chain().authorization = true;
    let plan = signed_plan(Support {
        authorization: true,
        permit: false,
    });
    let run = Run::new(
        plan,
        BigUint::from(1_000_000_000u64),
        Some(token_capability(true, false)),
        &node.url(),
        true,
        25,
    )
    .unwrap();
    let mut resumed = Run::resume(&run.saved().unwrap(), &node.url(), true, 25).unwrap();
    let progress = finish(&mut resumed, &Memory::default()).await;
    assert_eq!((progress.confirmed, progress.failed), (1, 0));
}
