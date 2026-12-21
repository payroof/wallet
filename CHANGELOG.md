# Changelog

All notable changes to this project are documented here. The format follows
Keep a Changelog, and the project follows Semantic Versioning.

## [0.4.1] - 2026-12-22

### Fixed

- The crate could not be published: logo paths under `assets/icons` contained `:`, which
  crates.io refuses. Logos now use portable names (`eip155-1/erc20-0x…/icon.svg`), and the
  build rejects any logo path outside `[a-z0-9-_./]`.

## [0.4.0] - 2026-12-21

### Added

- **One Send for everything.** Pick an asset, an amount (or Max) and a recipient; the wallet
  plans the payment from everything the account holds: its own addresses and the payment
  addresses its project handed out, however many there are. The largest balances go first
  and only as many as needed; a source with no coin for gas is paid for by a gas payer (a
  signed permission when the token takes one, else an exact top-up); dust that costs more than
  it moves is left out; sources screening flags are held back by default (one plain sentence
  in the review); every step is simulated by the chain before it is signed. Collecting to a
  "hot" or "cold" wallet is not a separate feature: it is a Send.
- **Home shows one balance per asset** across the account's own and payment addresses, from
  the project's holdings index when it has one.
- **Advanced** on Send (macOS and iOS): which addresses the send draws on (switch any off or
  on, with risk badges, reasons and overrides, filters), who pays the network fee (any
  addresses, in order), fee caps and a fee budget, the smallest balance worth moving, read
  and send sizes, and your deny and allow list. **Details** in the review shows every step
  (what it does, addresses, gas, simulation, nonce) and edits one where that is safe.
- **Safe to interrupt.** A send runs in rounds. Each round journals the signed transactions
  (`send::run::Journal`, `send.json`'s sibling `send-run.json` in the apps) before it
  broadcasts, so a run that stops resumes from the journal, asks the chain what became of each
  transaction and rebroadcasts the same bytes: nothing is paid twice. Home offers "Review
  and continue".
- `wallet::send`: `Engine` (the session), `plan` (the pure planner), `source` (feeds of
  payment addresses in bounded pages), `run`, `view`, `settings`.
- Payroof holdings index (Payroof 0.6.0, permission `holdings`): `Api::holdings`,
  `Api::holding_addresses`, `payroof::holdings::{totals, IndexFeed}`, FFI `holdings`. The
  index feeds totals and candidate sources and the payers for screening. It is never trusted
  for amounts: each address is derived from its index number, read from the chain and
  screened before it is planned, and simulated again before it is signed.
- `wallet::screening`: issuer blacklists (USDT, USDC), the Chainalysis sanctions oracle, and a
  local deny/allow list with plain-list import and notes, all through your own RPC node, for
  the payer and for the receiving address. Contract addresses live in `assets/screening.json`.
- `wallet::amount`: exact parsing, formatting and arithmetic of amounts, now in Rust. The
  apps no longer do money math.
- `wallet::rpc`: JSON-RPC batching; `balances` reads thousands of addresses in a few requests.
- `derivation::Deriver` and `KeyChain`: prepared public derivation and one seed stretch for
  many keys.
- Tests against a real Anvil (`tests/anvil_send.rs`, run with `tests/anvil-send.sh`): Max of
  a token over 50 gasless payment addresses, a partial send over the fewest sources, an
  excluded source, a source held back by screening, signature and no-return tokens, native
  coin, an interrupted run resumed in a new session, and the holdings index served by a fake.
- `examples/standalone.rs` and a documented library API.

### Changed

- Payment addresses are no longer stored. `Imported` and `Projects::add_payment_paths` are
  gone; an account keeps a constant-size `PaymentFeed` (cursors and the highest index seen)
  and addresses are derived from the watch key on demand. `Wallet::sync` no longer takes or
  returns the address set (`{"added","next_index","more"}`), the apps' `sources.json` is gone,
  and payment addresses no longer appear in an account's `paths`. The old window of the newest
  500 payment addresses a send considered (`SEND_PAYMENT_WINDOW`) is gone: a send reads the
  index in pages, or a derived range to a gap limit.
  The persisted shape changed; no migration.
- The send FFI is one session: `send_open`, `send_plan`, `send_sources`, `send_choose`,
  `send_edit_step`, `send_confirm`, `send_round` (with a `SendJournal`), `send_resume`,
  `send_cancel`, `send_edit`/`send_documents` for settings. `plan_send`, `send_maximum`,
  `confirm_plan` and `execute_step` are gone.
- The Payroof permission `holdings` is accepted when creating credentials (up to five
  permissions).
- The crate core works without Payroof or UniFFI. New features: `payroof` (API client,
  pairing, recovery key, Stor) and `ffi` (the UniFFI surface); both are off by default and the
  crate is a plain `lib`. The apps' build requests the static library itself.
- Modules reorganised: `payroof::{api, pairing, recovery, stor}`, `http`, `rpc`, `send::*`,
  `ffi::{amount, send}`.
- Dependencies updated: anyhow 1.0.105, altcha 1.1.0, getrandom 0.4.4, serde 1.0.230,
  serde_json 1.0.157, sha2 0.11.3, tokio 1.55.0, uniffi 0.33.0, url 2.5.9, zeroize 1.9.2.
- Rust 1.100 (`rust-version` and `rust-toolchain.toml`).

### Removed

- The "Collect payments" screen and the `sweep` module, with its hot and cold wallet
  destinations: a Send does it. The per-reference payer lookup (`payroof::payers`,
  `Api::transfers`, the `references` map): the holdings index reports the payers.

### Fixed

- The Payroof API client checked the credential's origin pin on some calls only; every call
  that carries the token now does, and project names are validated before use in a route.

## [0.3.0] - 2026-11-12

### Changed

- The crate is renamed from `payroof-wallet-core` to `wallet` (library name `wallet`).

## [0.2.0] - 2026-10-26

### Changed

- The macOS app is now `Payroof.app` (was `PayroofWallet.app`). Its bundle identifier is
  unchanged, so an existing wallet is kept; delete the old `PayroofWallet.app` from
  Applications after installing.
- Releases ship `Payroof.dmg`, a disk image with a drag-to-Applications window, instead of a
  zip. The latest one is always at
  https://github.com/payroof/wallet/releases/latest/download/Payroof.dmg.

## [0.1.1] - 2026-10-25

### Added

- The macOS app is a universal build: it runs on Intel Macs as well as Apple Silicon.
- `./build-apple.sh macos-universal` builds that app locally.

## [0.1.0] - 2026-10-25

- First public release of Payroof Wallet, a self-custody EVM wallet for macOS and iOS.
- Encrypted local vault with BIP-39 recovery words, BIP-44 accounts, and local signing.
- Send, receive, portfolio and activity read from the chain, with editable networks and tokens.
- Optional Payroof API connection for payment addresses and integration pairing.
- macOS app distributed through Homebrew (`brew install --cask payroof/tap/wallet`) and GitHub Releases.
- Rust core published on crates.io as `payroof-wallet-core`.
