//! A real Anvil chain and the test tokens, shared by the system tests.
#![allow(dead_code)]

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Mutex, OnceLock};
use wallet::ffi::{SendJournal, local_development_enabled};

pub const CHAIN: &str = "eip155:31337";
pub const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";
pub const PIN: &str = "123456";
pub const ONE: u128 = 1_000_000_000_000_000_000;

pub fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
    })
}

/// A port no other test of this process gets. It is below the range systems take the ports of
/// outgoing connections from: a connection of another test could take one of those before Anvil
/// listens on it.
fn free_port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let first = u16::try_from(std::process::id() % 10_000).expect("below 10,000");
    loop {
        let port = 20_000 + (first + NEXT.fetch_add(1, Ordering::Relaxed)) % 10_000;
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

/// A running Anvil, stopped when dropped.
pub struct Anvil {
    child: Child,
    pub url: String,
}

impl Drop for Anvil {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Anvil {
    pub fn start() -> Self {
        assert!(
            local_development_enabled(),
            "run with --features ffi,local-development and PAYROOF_WALLET_LOCAL_DEVELOPMENT=1 \
             (tests/anvil-send.sh does both)"
        );
        let port = free_port();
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

    pub fn rpc(&self, method: &str, params: Value) -> Value {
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

    pub fn eth(&self, addr: &str) -> u128 {
        hex_u128(&self.rpc("eth_getBalance", json!([addr, "latest"])))
    }

    pub fn set_eth(&self, addr: &str, wei: u128) {
        self.rpc("anvil_setBalance", json!([addr, format!("0x{wei:x}")]));
    }

    pub fn token_balance(&self, token: &str, addr: &str) -> u128 {
        let data = format!("0x70a08231{}", pad(addr));
        hex_u128(&self.rpc("eth_call", json!([{"to": token, "data": data}, "latest"])))
    }

    /// Sends from the funder account (Anvil account 9, outside the wallet).
    pub fn funder_tx(&self, to: Option<&str>, data: &str) -> Value {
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
    pub fn deploy(&self, contract: &str, permit: bool, authorization: bool) -> String {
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
    pub fn give(&self, token: &str, to: &str, amount: u128) {
        let data = format!("0xa9059cbb{}{:064x}", pad(to), amount);
        self.funder_tx(Some(token), &data);
    }
}

/// An ABI string tail: its length and its bytes, padded to words.
pub fn text_tail(text: &str) -> String {
    let padded = text.len().div_ceil(32) * 32;
    format!(
        "{:064x}{}{}",
        text.len(),
        hex::encode(text),
        "0".repeat((padded - text.len()) * 2)
    )
}

/// Creation code of a test token, compiled once with `solc`.
pub fn compiled(contract: &str) -> String {
    static CODE: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    CODE.get_or_init(|| {
        let solc = std::env::var("PAYROOF_SOLC").unwrap_or_else(|_| "solc".into());
        let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/contracts/Tokens.sol");
        let out = Command::new(&solc)
            .args([
                "--evm-version",
                "cancun",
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

pub fn hex_u128(v: &Value) -> u128 {
    u128::from_str_radix(v.as_str().expect("hex").trim_start_matches("0x"), 16).expect("u128")
}

pub fn pad(addr: &str) -> String {
    format!("{:0>64}", addr.trim_start_matches("0x").to_lowercase())
}

pub fn num(v: &Value) -> u128 {
    v.as_str().expect("decimal string").parse().expect("u128")
}

/// Remembers every state the wallet asks it to keep.
#[derive(Default)]
pub struct Journal {
    states: Mutex<Vec<String>>,
    refuses: std::sync::atomic::AtomicBool,
}

impl SendJournal for Journal {
    fn record(&self, state_json: String) -> bool {
        self.states.lock().expect("journal").push(state_json);
        !self.refuses.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Journal {
    /// Keeps the next states but reports failure, so nothing is broadcast: a host that
    /// died right after writing.
    pub fn refuse_after_recording(&self) {
        self.refuses
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn states(&self) -> usize {
        self.states.lock().expect("journal").len()
    }

    pub fn last(&self) -> String {
        self.states
            .lock()
            .expect("journal")
            .last()
            .expect("a state")
            .clone()
    }
}
