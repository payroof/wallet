//! A fake node and helpers shared by the send tests: it answers (batched) JSON-RPC from a
//! small model of a chain, and takes signed transactions apart to see who signed what.
use crate::abi::keccak;
use crate::eip712;
use crate::test_support::{Server, recover};
use num_bigint::BigUint;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};

pub(crate) const WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
pub(crate) const TOKEN: &str = "0x00000000000000000000000000000000000000c3";
pub(crate) const RECIPIENT: &str = "0x00000000000000000000000000000000000000ee";
pub(crate) const CHAIN: &str = "eip155:31337";
pub(crate) const ETHER: u128 = 1_000_000_000_000_000_000;
/// Fees: priority 1 gwei, base fee 10 gwei, so the maximum is 21 gwei per gas.
pub(crate) const MAX_FEE: u64 = 21_000_000_000;

/// The account's own address `index`.
pub(crate) fn own(index: usize) -> (String, String) {
    let path = format!("m/44'/60'/0'/0/{index}");
    let address = crate::derivation::address(WORDS, "", &path).unwrap();
    (path, address)
}

/// The payment address `index`.
pub(crate) fn payment(index: usize) -> (String, String) {
    let path = format!("m/44'/60'/0'/1/{index}");
    let address = crate::derivation::address(WORDS, "", &path).unwrap();
    (path, address)
}

pub(crate) fn token_asset() -> String {
    format!("{CHAIN}/erc20:{TOKEN}")
}

pub(crate) fn token_domain() -> eip712::Domain {
    eip712::Domain {
        name: "USD Coin".into(),
        version: "2".into(),
        chain_id: BigUint::from(31337u32),
        contract: TOKEN.into(),
    }
}

/// What the fake node knows and has been asked.
#[allow(
    clippy::struct_excessive_bools,
    clippy::struct_field_names,
    reason = "a test model: each field is one switch or table of the fake node"
)]
pub(crate) struct Chain {
    pub chain_id: u64,
    pub token: BTreeMap<String, u128>,
    pub native: BTreeMap<String, u128>,
    pub authorization: bool,
    pub permit: bool,
    pub authorization_gas: u64,
    /// Addresses whose token transfer the node refuses to simulate.
    pub frozen: BTreeSet<String>,
    pub sent: Vec<Vec<u8>>,
    /// Transaction hash to its success; absent while pending.
    pub mined: BTreeMap<String, bool>,
    /// Mine every transaction as it arrives.
    pub auto_mine: bool,
    /// Refuse `eth_sendRawTransaction`.
    pub refuse: bool,
    /// Transactions mined per sender (the nonce count of `latest`).
    pub latest: BTreeMap<String, u64>,
    pub calls: Vec<String>,
    /// What the oracle of an OP Stack network quotes. The node then refuses a transaction
    /// whose sender cannot pay for its gas, value and data.
    pub data_fee: Option<u128>,
    /// Gas of a coin transfer.
    pub coin_gas: u64,
    /// How many times the node still answers from an older block, by method.
    pub behind: BTreeMap<&'static str, u32>,
    /// How many broadcasts still break on the way to the node.
    pub cut: u32,
}

impl Chain {
    pub fn new() -> Self {
        Self {
            chain_id: 31337,
            token: BTreeMap::new(),
            native: BTreeMap::new(),
            authorization: false,
            permit: false,
            authorization_gas: 90_000,
            frozen: BTreeSet::new(),
            sent: Vec::new(),
            mined: BTreeMap::new(),
            auto_mine: false,
            refuse: false,
            latest: BTreeMap::new(),
            calls: Vec::new(),
            data_fee: None,
            coin_gas: 21_000,
            behind: BTreeMap::new(),
            cut: 0,
        }
    }

    /// Mines a sent transaction: its effects on balances and its sender's nonce.
    pub fn mine(&mut self, hash: &str, success: bool) {
        let Some(raw) = self.sent.iter().find(|r| hash_of(r) == hash).cloned() else {
            return;
        };
        self.mined.insert(hash.to_string(), success);
        let tx = decode(&raw);
        let count = self.latest.entry(tx.signer.clone()).or_default();
        *count = (*count).max(tx.nonce + 1);
        if !success {
            return;
        }
        let value = u128::try_from(&tx.value).unwrap();
        if value > 0 {
            let from = self.native.entry(tx.signer.clone()).or_default();
            *from = from.saturating_sub(value);
            *self.native.entry(tx.to.clone()).or_default() += value;
        }
        if tx.data.starts_with(&[0xa9, 0x05, 0x9c, 0xbb]) {
            let to = format!("0x{}", hex::encode(&tx.data[16..36]));
            let amount = u128::try_from(BigUint::from_bytes_be(&tx.data[36..68])).unwrap();
            let from = self.token.entry(tx.signer).or_default();
            *from = from.saturating_sub(amount);
            *self.token.entry(to).or_default() += amount;
        }
    }

    fn pending_count(&self, who: &str) -> u64 {
        // Like a node: transactions after a gap are queued, not counted.
        let queued: BTreeSet<u64> = self
            .sent
            .iter()
            .filter(|raw| !self.mined.contains_key(&hash_of(raw)))
            .map(|raw| decode(raw))
            .filter(|tx| tx.signer == who)
            .map(|tx| tx.nonce)
            .collect();
        let mut next = self.latest.get(who).copied().unwrap_or(0);
        while queued.contains(&next) {
            next += 1;
        }
        next
    }
}

pub(crate) fn abi_string(text: &str) -> String {
    let padded = text.len().div_ceil(32) * 32;
    format!(
        "0x{:064x}{:064x}{}{}",
        32,
        text.len(),
        hex::encode(text),
        "0".repeat((padded - text.len()) * 2)
    )
}

pub(crate) fn word(value: u128) -> Value {
    json!(format!("0x{value:064x}"))
}

/// A raw transaction arrives at the node.
fn take(chain: &mut Chain, raw: &str) -> Result<Value, ()> {
    if chain.refuse {
        return Err(());
    }
    let raw = hex::decode(raw.trim_start_matches("0x")).unwrap();
    let hash = hash_of(&raw);
    if let Some(data_fee) = chain.data_fee {
        let tx = decode(&raw);
        let held = chain.native.get(&tx.signer).copied().unwrap_or(0);
        if BigUint::from(held) < tx.gas * tx.max_fee + tx.value + data_fee {
            return Err(());
        }
    }
    if !chain.sent.contains(&raw) {
        chain.sent.push(raw);
        if chain.auto_mine {
            chain.mine(&hash, true);
        }
    }
    Ok(json!(hash))
}

fn answer(chain: &mut Chain, request: &Value) -> Result<Value, ()> {
    let method = request["method"].as_str().unwrap_or_default().to_string();
    chain.calls.push(method.clone());
    let params = &request["params"];
    if let Some(left) = chain.behind.get_mut(method.as_str())
        && *left > 0
    {
        *left -= 1;
        return match method.as_str() {
            "eth_getTransactionReceipt" | "eth_getTransactionByHash" => Ok(Value::Null),
            "eth_getBalance" | "eth_getTransactionCount" => Ok(json!("0x0")),
            _ => Err(()),
        };
    }
    Ok(match method.as_str() {
        "eth_chainId" => json!(format!("0x{:x}", chain.chain_id)),
        "eth_gasPrice" | "eth_maxPriorityFeePerGas" => json!("0x3b9aca00"),
        "eth_getBlockByNumber" => json!({"baseFeePerGas": "0x2540be400"}),
        "eth_getCode" => json!("0x6001"),
        "eth_getTransactionCount" => {
            let who = params[0].as_str().unwrap();
            let count = if params[1] == "pending" {
                chain.pending_count(who)
            } else {
                chain.latest.get(who).copied().unwrap_or(0)
            };
            json!(format!("0x{count:x}"))
        }
        "eth_getBalance" => {
            let who = params[0].as_str().unwrap();
            json!(format!(
                "0x{:x}",
                chain.native.get(who).copied().unwrap_or(0)
            ))
        }
        "eth_estimateGas" => {
            let data = params[0]["data"].as_str().unwrap_or("0x");
            let from = params[0]["from"].as_str().unwrap_or_default();
            if data.len() > 2 && chain.frozen.contains(from) {
                return Err(());
            }
            let gas = if data.starts_with("0xe3ee160e") {
                chain.authorization_gas
            } else if data == "0x" {
                chain.coin_gas
            } else {
                50_000
            };
            json!(format!("0x{gas:x}"))
        }
        "eth_sendRawTransaction" => {
            return take(chain, params[0].as_str().unwrap());
        }
        "eth_getTransactionByHash" => {
            let hash = params[0].as_str().unwrap();
            if chain.sent.iter().any(|r| hash_of(r) == hash) {
                json!({"hash": hash})
            } else {
                Value::Null
            }
        }
        "eth_getTransactionReceipt" => match chain.mined.get(params[0].as_str().unwrap()) {
            Some(ok) => json!({"status": if *ok { "0x1" } else { "0x0" }}),
            None => Value::Null,
        },
        "eth_call" => {
            let to = params[0]["to"].as_str().unwrap();
            let data = params[0]["data"].as_str().unwrap();
            if to == crate::data_fee::ORACLE {
                return Ok(chain.data_fee.map_or_else(|| json!("0x"), word));
            }
            if to != TOKEN {
                return Ok(word(0));
            }
            let argument = data
                .get(34..74)
                .map_or_else(String::new, |a| format!("0x{a}"));
            match &data[2..10] {
                "70a08231" => word(chain.token.get(&argument).copied().unwrap_or(0)),
                "3644e515" if chain.authorization || chain.permit => {
                    json!(format!(
                        "0x{}",
                        hex::encode(token_domain().separator().unwrap())
                    ))
                }
                "06fdde03" => json!(abi_string("USD Coin")),
                "54fd4d50" => json!(abi_string("2")),
                "e94a0102" if chain.authorization => word(0),
                "7ecebe00" if chain.permit => word(0),
                _ => return Err(()),
            }
        }
        _ => return Err(()),
    })
}

/// A fake node on a local port.
pub(crate) struct Node {
    pub server: Server,
    chain: Arc<Mutex<Chain>>,
}

impl Node {
    pub fn start(chain: Chain) -> Self {
        let chain = Arc::new(Mutex::new(chain));
        let shared = chain.clone();
        let server = Server::start(Arc::new(move |_, body| {
            let mut chain = shared.lock().unwrap();
            if chain.cut > 0 && body["method"] == "eth_sendRawTransaction" {
                chain.cut -= 1;
                return (503, Value::Null);
            }
            let mut one = |call: &Value| match answer(&mut chain, call) {
                Ok(result) => json!({"jsonrpc":"2.0","id":call["id"],"result":result}),
                Err(()) => {
                    json!({"jsonrpc":"2.0","id":call["id"],"error":{"code":3,"message":"reverted"}})
                }
            };
            let result = match body {
                Value::Array(calls) => Value::Array(calls.iter().map(one).collect()),
                call => one(call),
            };
            (200, result)
        }));
        Self { server, chain }
    }

    pub fn url(&self) -> String {
        self.server.base.clone()
    }

    pub fn chain(&self) -> MutexGuard<'_, Chain> {
        self.chain.lock().unwrap()
    }
}

pub(crate) fn hash_of(raw: &[u8]) -> String {
    format!("0x{}", hex::encode(keccak(raw)))
}

/// A sent EIP-1559 transaction taken apart: the fields and who signed it.
pub(crate) struct Sent {
    pub nonce: u64,
    pub max_fee: BigUint,
    pub gas: BigUint,
    pub to: String,
    pub value: BigUint,
    pub data: Vec<u8>,
    pub signer: String,
}

fn item(data: &[u8]) -> (usize, usize) {
    let long = |base: u8| {
        let n = (data[0] - base) as usize;
        (
            1 + n,
            data[1..=n].iter().fold(0usize, |l, b| l << 8 | *b as usize),
        )
    };
    match data[0] {
        0..=0x7f => (0, 1),
        0x80..=0xb7 => (1, (data[0] - 0x80) as usize),
        0xb8..=0xbf => long(0xb7),
        0xc0..=0xf7 => (1, (data[0] - 0xc0) as usize),
        _ => long(0xf7),
    }
}

/// The items of an RLP list as (whole encoding, payload).
fn items(list: &[u8]) -> Vec<(&[u8], &[u8])> {
    let (header, length) = item(list);
    let mut rest = &list[header..header + length];
    let mut out = Vec::new();
    while !rest.is_empty() {
        let (h, l) = item(rest);
        out.push((&rest[..h + l], &rest[h..h + l]));
        rest = &rest[h + l..];
    }
    out
}

pub(crate) fn number(payload: &[u8]) -> BigUint {
    BigUint::from_bytes_be(payload)
}

fn pad(payload: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    out[32 - payload.len()..].copy_from_slice(payload);
    out
}

pub(crate) fn decode(raw: &[u8]) -> Sent {
    assert_eq!(raw[0], 2, "EIP-1559 transaction");
    let fields = items(&raw[1..]);
    assert_eq!(fields.len(), 12);
    let body: Vec<u8> = fields[..9]
        .iter()
        .flat_map(|(e, _)| e.iter().copied())
        .collect();
    let mut unsigned = vec![2];
    unsigned.extend(if body.len() < 56 {
        vec![0xc0 + u8::try_from(body.len()).unwrap()]
    } else {
        let length = BigUint::from(body.len()).to_bytes_be();
        let mut header = vec![0xf7 + u8::try_from(length.len()).unwrap()];
        header.extend(length);
        header
    });
    unsigned.extend(&body);
    let digest = keccak(&unsigned);
    let mut signature = [0u8; 64];
    signature[..32].copy_from_slice(&pad(fields[10].1));
    signature[32..].copy_from_slice(&pad(fields[11].1));
    let parity = fields[9].1.first().copied().unwrap_or(0);
    Sent {
        nonce: u64::try_from(number(fields[1].1)).unwrap(),
        max_fee: number(fields[3].1),
        gas: number(fields[4].1),
        to: format!("0x{}", hex::encode(fields[5].1)),
        value: number(fields[6].1),
        data: fields[7].1.to_vec(),
        signer: recover(&digest, &signature, parity),
    }
}
