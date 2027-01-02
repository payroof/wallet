<h1 align="center">Payroof Wallet</h1>

<p align="center">
  <img src="docs/assets/send.svg" alt="Many payment addresses show up as one balance; a Send draws on the largest, a gas payer covers the fee of those with no coin, a risky source is held back, and the coins arrive together at one recipient" width="900">
</p>

<p align="center">
  A self-custody EVM wallet for macOS and iOS, built to <b>receive on millions of addresses</b>
  and <b>send</b> from all of them as one balance. Your keys never leave your device.
</p>

<p align="center">
  <a href="https://github.com/payroof/wallet/actions/workflows/ci.yml"><img src="https://github.com/payroof/wallet/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://crates.io/crates/wallet"><img src="https://img.shields.io/crates/v/wallet.svg" alt="crates.io"></a>
  <a href="#license"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg" alt="License: MIT OR Apache-2.0"></a>
</p>

<img src="docs/screenshot.png" alt="Payroof Wallet">

## Highlights

| | |
| --- | --- |
| **Self-custody** | Recovery words, accounts and addresses are derived and stored on your device, in an Argon2id and XChaCha20-Poly1305 vault. |
| **One balance, one Send** | Pick an asset, an amount (or Max) and a recipient. The wallet draws on the fewest addresses it needs, pays the gas of the ones that hold none, skips dust, and shows one review: what you send, the network fee, "N transfers". Choose addresses, fee payers, caps and every step in Send options. |
| **Screening, no third party** | Stablecoin issuer freezes and the Chainalysis sanctions oracle, asked through *your own* RPC node, plus your own deny and allow list. |
| **Built for scale** | Paid addresses are read from the server page by page and checked on the chain in bounded portions; every address is read again before it is signed for. Millions of addresses never sit in memory. |
| **Safe to interrupt** | A send runs in rounds and journals what it signed before it broadcasts. Stopped half way, it resumes without paying anything twice. |
| **Exact money** | Amounts are exact atomic strings end to end. No floating point, in Rust or in Swift. |
| **Standalone core** | The Rust crate works as a library without any server and without Apple frameworks. |
| **Optional Payroof** | Payment addresses and integrations such as [Stor](https://github.com/payroof/stor) through a [Payroof](https://github.com/payroof/payroof) server. Never needed to check balances or sign. |

## How a Send works

```text
 your addresses              one Send                                  the recipient
 ┌───────────────────┐ plan ┌────────────────────────────────────┐ run ┌───────────────┐
 │ own + payment     │─────▶│ 0x3fa1…  80.00 USDC  ✔  own gas    │────▶│ 100.00 USDC   │
 │ addresses: those  │      │ 0x91bd…  12.50 USDC  ✔  gas payer  │     │ "4 transfers" │
 │ known to be paid, │      │ 0x07ce…   9.00 USDC  ⚠  held back  │     │ fee ≈ 0.0007  │
 │ or a derived range│      │ 0xc2e8…   3.00 USDC  ·  not needed │     └───────────────┘
 └───────────────────┘      └────────────────────────────────────┘
     public key only            screened and simulated on-chain          signed locally
```

| Step | What happens | Where |
| --- | --- | --- |
| Read | Candidate payment addresses arrive in bounded pages (largest known balance first) and each balance is read from the chain again. Only what holds something is kept, up to a cap. | `send::source`, `send::Engine` |
| Screen | Each source, and the payers that paid it when known, is checked against issuer blacklists, the sanctions oracle and your list. Result: clean, flagged or blocked, with reasons. | `screening` |
| Choose | Clean sources may be used. Flagged and blocked ones are held back until you include them (frozen ones cannot be included: the transfer would fail). | `send::found::Choices` |
| Plan | Largest balances first, only as many as needed; a gas payer for sources with no coin; dust left out; fee cap and budget enforced; steps ordered by what must be mined first. | `send::plan` |
| Run | Every transaction is simulated by the chain before it is signed, journaled, then sent in small rounds and followed to confirmation. Resumable. | `send::run` |

What screening covers, honestly: there is **no complete public blacklist**. See
[docs/send.md](docs/send.md) for exactly what each check does and does not cover.

## Install

**[⬇ Download Payroof.dmg](https://github.com/payroof/wallet/releases/latest/download/Payroof.dmg)**
· macOS 15 or later · Apple Silicon and Intel ·
[SHA256SUMS](https://github.com/payroof/wallet/releases/latest/download/SHA256SUMS)

1. Open `Payroof.dmg`.
2. Drag **Payroof** onto **Applications**:

   <img src="docs/install.png" width="560" alt="Drag Payroof.app onto the Applications folder">

3. Eject the Payroof disk (⏏ in the Finder sidebar) and open Payroof from Applications or
   Launchpad.
4. First launch only: the app is not notarized yet, so macOS blocks it once. Open
   **System Settings → Privacy & Security** and click **Open Anyway**.

Or with [Homebrew](https://brew.sh), which does all of the above:

```sh
brew install --cask payroof/tap/wallet
```

To update, install the new version the same way; your wallet stays in the app's sandbox and
is kept. Earlier releases are on [GitHub Releases](https://github.com/payroof/wallet/releases).

## Use as a Rust library

The `wallet` crate does not need Payroof, Apple frameworks or UniFFI. Everything beyond the
core is behind a feature:

| Feature | Adds | Default |
| --- | --- | --- |
| *(none)* | Mnemonics, derivation, vault, signing, balances, the send engine, screening | yes |
| `payroof` | The Payroof API client, pairing links, recovery key, Stor | no |
| `ffi` | The UniFFI surface the Apple apps link (implies `payroof`) | no |
| `local-development` | Plain-HTTP local stack for development builds | no |

```sh
cargo add wallet
```

```rust
use wallet::{derivation, mnemonic, vault::Vault, amount};

let words = mnemonic::generate()?;                       // 24 words, zeroized on drop
let vault = Vault::create("main".into(), "a passcode", words.as_bytes())?;
let dek = vault.unlock("a passcode")?;                   // Argon2id, then XChaCha20-Poly1305

// Addresses: the account's own, and deposit addresses from the public key alone.
let own = derivation::address(&words, "", "m/44'/60'/0'/0/0")?;
let xpub = derivation::payment_key(&words, "", 0)?;      // share this, not the words
let deposit = xpub.address(42)?;

// Exact amounts.
assert_eq!(amount::parse("1.5", 6)?, "1500000");
# Ok::<(), anyhow::Error>(())
```

Sending everything an account holds, from its own and its payment addresses (all of it is
plain async Rust over your own RPC node; nothing is signed until you start the run):

```rust
use wallet::send::{source::DerivedRange, Engine, Open, Planned, Request, Settings};
use wallet::screening::AddressList;

let mut engine = Engine::open(Open {
    endpoint: rpc, chain, asset: usdc, mode: wallet::spending::Mode::Eip1559, development: false,
    own: vec![("m/44'/60'/0'/0/0".into(), own)],        // the account's own addresses
    feed: Box::new(DerivedRange::new(&root, 0)?),        // payment addresses: derived, or an index
    settings: Settings::default(), list: AddressList::default(), prices: None, decimals: 6,
}).await?;
let planned = engine.plan(&Request { to: recipient, amount: None, all: true, prefer: None }).await?;
if let Planned::Plan { plan, .. } = planned {            // review it, then:
    let mut run = engine.start()?;
    while !run.advance(&keys, &journal).await?.finished {    // rounds; `journal` makes it resumable
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
}
```

A complete, runnable version is [`examples/standalone.rs`](examples/standalone.rs)
(`cargo run --example standalone`; set `RPC_URL` to also plan a send). The public API is
documented with rustdoc: `cargo doc --open`. Network functions need a Tokio runtime.

## Build from source

You need Xcode, [XcodeGen](https://github.com/yonaskolb/XcodeGen) and the Rust
toolchain pinned in [`rust-toolchain.toml`](rust-toolchain.toml).

```sh
./build-apple.sh macos                        # or ios-simulator
CONFIGURATION=Release ./build-apple.sh macos  # stripped, size-optimised app
cargo test --locked --all-targets --features ffi   # Rust core tests
cargo build --locked --no-default-features         # the standalone library
```

The app is built under `target/apple-*`. Device builds, signing and local development
are in [docs/apple.md](docs/apple.md).

## Layout

```text
src/            Rust core (lib crate `wallet`)
  send/         the send engine: sources, plan, run (journal and resume), view, settings
  screening/    issuer blacklists, sanctions oracle, local deny/allow list
  payroof/      Payroof server client (feature `payroof`)
  ffi/          UniFFI surface for the apps (feature `ffi`)
assets/         defaults.json, providers.json, screening.json (data, not code)
apple/Shared    SwiftUI code shared by macOS and iOS: presentation only
macos/ ios/     app targets (XcodeGen)
```

## Documentation

Read it at **[payroof.github.io/wallet](https://payroof.github.io/wallet/)**, or here:

- [Getting started](docs/getting-started.md)
- [Features](docs/features.md)
- [Sending and screening](docs/send.md)
- [Apple apps: build variants, signing, development, release](docs/apple.md)
- [Architecture, vault and safety boundaries](docs/architecture.md)
- [Payroof API client contract](docs/api-client.md)
- [Changelog](CHANGELOG.md)

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT](LICENSE-MIT), at your option.
