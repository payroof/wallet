//! The wallet core as a plain library: no Payroof server, no Apple frameworks.
//!
//! ```text
//! cargo run --example standalone                       # offline: keys, vault, signing
//! RPC_URL=https://... cargo run --example standalone   # also plans a send of everything
//! ```
//!
//! With `RPC_URL` set (your own node, `eip155:1`), it reads the wallet's addresses and
//! prints the plan for sending everything to `RECIPIENT`. Nothing is signed or sent.
use num_bigint::BigUint;
use wallet::derivation::{self, KeyChain};
use wallet::ids::ChainId;
use wallet::screening::AddressList;
use wallet::send::source::DerivedRange;
use wallet::send::{Engine, Open, Planned, Request, Settings};
use wallet::spending::{EvmSigner, Mode, Tx, sign_transaction};
use wallet::vault::Vault;
use wallet::{amount, mnemonic};

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    // 1. A wallet: a 24-word phrase, kept encrypted under a passcode.
    let words = mnemonic::generate()?;
    let vault = Vault::create("example".into(), "correct horse", words.as_bytes())?;
    let key = vault.unlock("correct horse")?;
    assert_eq!(&*vault.read(&key)?, words.as_bytes());

    // 2. Addresses. The account's own are m/44'/60'/0'/0/i. Deposit addresses are
    //    m/44'/60'/0'/1/i and can be derived from the public watch root alone.
    let own = derivation::address(&words, "", "m/44'/60'/0'/0/0")?;
    let root = derivation::watch(&words, "", 0)?;
    let deposit = derivation::derive_evm_address(&root.key, 7)?;
    println!(
        "own address      {own}\ndeposit address  {deposit} (index 7, from the public key only)"
    );

    // 3. Signing, offline: an EIP-1559 transfer of 1.5 ETH.
    let keys = KeyChain::new(&words, "")?;
    let signer = EvmSigner::from_private_key(&keys.private_key("m/44'/60'/0'/0/0")?[..])?;
    let raw = sign_transaction(
        &signer,
        &Tx {
            mode: Mode::Eip1559,
            chain_id: BigUint::from(1u8),
            nonce: BigUint::default(),
            priority: BigUint::from(1_000_000_000u64),
            max_fee: BigUint::from(30_000_000_000u64),
            gas: BigUint::from(21_000u32),
            to: deposit.clone(),
            value: BigUint::parse_bytes(amount::parse("1.5", 18)?.as_bytes(), 10)
                .unwrap_or_default(),
            data: Vec::new(),
        },
    )?;
    println!("signed {} bytes from {}", raw.len(), signer.address());

    // 4. Sending everything the account holds: only with a node to ask. The planner reads
    //    the account's own addresses and its payment addresses (up to a gap of empty ones),
    //    and pays gas for the ones that hold none.
    let Ok(rpc) = std::env::var("RPC_URL") else {
        println!("set RPC_URL to plan a send of everything on mainnet");
        return Ok(());
    };
    let recipient = std::env::var("RECIPIENT").unwrap_or_else(|_| own.clone());
    let settings = Settings {
        gap_limit: 20,
        ..Settings::default()
    };
    let chain: ChainId = "eip155:1".parse()?;
    let mut engine = Engine::open(Open {
        endpoint: rpc,
        chain,
        asset: chain.native(),
        mode: Mode::Eip1559,
        development: false,
        own: vec![("m/44'/60'/0'/0/0".into(), own)],
        feed: Box::new(DerivedRange::new(&root, 0)?),
        settings,
        list: AddressList::default(),
        prices: None,
        decimals: 18,
    })
    .await?;
    let request = Request {
        to: recipient,
        amount: None,
        all: true,
        prefer: None,
    };
    match engine.plan(&request).await? {
        Planned::Plan { plan, more } => println!(
            "would send {} wei from {} addresses in {} transactions (fees up to {} wei){}",
            plan.amount,
            plan.sources.len(),
            plan.steps.len(),
            plan.maximum_fee,
            if more {
                "; more to send afterwards"
            } else {
                ""
            }
        ),
        Planned::Problem(problem) => println!("nothing to send: {problem:?}"),
    }
    Ok(())
}
