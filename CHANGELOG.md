# Changelog

All notable changes to this project are documented here. The format follows
Keep a Changelog, and the project follows Semantic Versioning.

## [0.11.0] - 2027-01-02

For Payroof 0.10 and later. The vault, accounts and settings are kept.

### Added

- **Collecting goes as far as the gas does.** When the first address can't pay the network fee of
  every deposit, the largest ones it can pay for are collected, and the review says how much coin the
  rest needs. Until now nothing could be collected.
- A refusal for lack of gas shows the address to add coin to, ready to copy.
- An account with a project says where its customers' payments are when Activity is empty.

- **Face ID and Touch ID** are offered once after setup, and asked for by themselves when the app is
  opened. They were a choice in Security that had to be found, and a button on the unlock screen.
  After Lock is pressed, or when the wallet locks while it is on screen, nothing pops up.
- The account is in the header of Send, Receive, Activity and Settings, and can be changed there.
  Send did not say whose money it was.

### Changed

- **Send options** replace Advanced, which lay under the amount. They are a sheet behind the sliders in
  Send's header: folded sections that say what is chosen now, explanations behind an "i", filters only
  when there are many addresses, and Reset.
- Every header follows one rule: who in the leading corner, what in the middle, the screen's one action
  in the trailing corner. On iOS, Send is read again by pulling it down; adding networks and tokens and
  Lock are in the headers of their pages.
- Library: `send::settings::Edit::Reset` is new.
- Library: `payments::sweep::Preview` has `missing_gas`, `Left` has `NoGas`, and
  `Problem::InsufficientGas` means that not even one address can be collected. `rpc::look_up` and
  `rpc::broadcast` are new.

### Fixed

- A collection right after another one no longer finds "nothing to collect" when more than 200
  deposits wait and the balances were not read again in between.
- **Sending on public nodes that refuse to look for unknown transactions** (PublicNode, the default on
  Polygon, Base and Arbitrum, answers 403) is no longer interrupted, and the status of a transfer that
  waits for a block can be read there.
- The fee limits and the smallest balance to move can be set on an iPhone, whose number pad has no
  Return, and setting one fee limit no longer clears the other.
- An address in Activity is not cut short beside a long amount.
- A node that answers "already known" to a transaction has taken it. It counted as a refusal, so a
  transfer that waited long could be reported as not sent.

## [0.10.0] - 2026-12-31

For Payroof 0.10 and later. The vault and accounts are kept.

### Breaking

- The gas payers under Advanced are chosen for one network and one account. Send settings of an
  older version that name gas payers are reset; the deny and allow list is kept.
- Library: `Settings::gas_payers` holds `GasPayer`s, `Edit::SetGasPayers` takes `chain` and
  `slot`, `Open` has `slot`, `Problem::InsufficientFunds` has `gas`, `Problem::NotWorthFee` is
  new, and `Feed` has `coin_holders`.

### Fixed

- **An amount that is typed is the amount that is sent.** Since 0.4.0 the apps handed the typed text
  to the core as the smallest units: an amount with decimals could not be reviewed ("Could not
  prepare this transfer"), and a whole one was reviewed as that many smallest units, 5 USDC as
  0.000005. Max was right. The form now hands over exact units only.
- **Sales in the coin pay the gas of token sales.** A payment address that held the network's
  coin but not the token being sent was ignored: an account with USDC on some addresses and POL
  on another said that nobody could pay the network fee. Such addresses now pay when the
  account's own cannot.
- A gas payer chosen for one network no longer stops sends on the others, or in other accounts.
- Asking for more than can go for lack of gas no longer says "that's all this account holds". It
  says how much can go now, and how much coin the rest needs.
- When the chosen endpoint limits the rate or fails while a send is prepared, the network's next one
  is used. Every other one was refused before.
- A single call to a node that limits the rate waits and is repeated, like the reads of many
  balances. Looking for payers with a shared provider key does not wait.
- An account whose balance is not worth its fee says so, instead of "No USDC to send in this
  account".
- After a send, Advanced and the most that can be sent no longer show what was there before.
- The advice in messages about missing gas is no longer cut off on a phone.
- Settings the wallet cannot read no longer take the deny and allow list with them.
- iOS: UI tests can run on a build with a bundle ID of its own.

### Added

- **Pick who pays the network fee among all addresses that hold the coin**, payment addresses
  included, each with its balance. `Wallet::send_payers` lists them.
- `LiveStoresUITests` replaces `LiveSendUITests`: shops with regular addresses and with deposit
  contracts, sends with a chosen gas payer and collections, through the iPhone app on real
  networks.

## [0.9.0] - 2026-12-30

For Payroof 0.10 and later. The vault, accounts and settings of 0.8 are kept.

### Breaking

- The journal of a run has version 2. A send interrupted in an older version cannot be
  continued: check Activity, then send the rest again.
- A step of a running send answers with `hash`, `nonce` and a typed `reason` in place of
  `detail`. Library: `run::State`, `run::Failure`, `run::Reason`, `plan::DataFees`.

### Fixed

- **Max of the coin on Base and other OP Stack networks.** These networks charge a data fee on
  top of the gas, and a node refuses a transaction whose sender cannot cover it. The plan now
  sets it aside, also in top-ups and in the gas of a collection.
- **A transfer that went out is not called failed.** Public endpoints spread requests over nodes
  that are some blocks apart. One answer of a node that is behind (a nonce already used, no
  receipt yet, a top-up not seen) failed the step, and sending again would have paid twice. A step
  now fails only when the answers speak against it in several rounds.
- A connection lost while a round is sent out no longer leaves signed transfers unsent until the
  app restarts. Transactions a node forgot are sent again as well.
- The nonce of a refused transaction is used again, so later ones do not wait forever.
- Top-ups on Arbitrum have the gas the network asks for, also in the first plan of a session.
- Max can be reviewed when the money is on payment addresses the last balance read did not cover.
- iOS: the first tap on a button while the keyboard is open works. It only closed the keyboard.
- iOS: the recipient field shows the whole address. **Max** is a button of its own for Voice
  Control and Switch Control.
- A send of which nothing went out is no longer shown as waiting for confirmation, and one that
  went out in part shows the amount that arrived.

### Added

- Sending a token to its own contract is refused: such tokens are lost.
- A collection says what its network fee is expected to be, and warns when that is more than
  what arrives.
- Details name the reason a step failed.
- `LiveSendUITests`: a send through the iPhone app on a real network, when asked for.

## [0.8.0] - 2026-12-27

For Payroof 0.10.0 and Stor 0.6.0. There is no compatibility with older servers.

### Breaking

- The client speaks the Payroof 0.10 API: the token selects the project, and an account is
  registered with one `address_source`, either its extended public key as standard BIP-32 text
  (`xpub...`) or the namespace and merchant of its deposit contracts.
- The URL for a store's Payments tab is only the payment server. The KEY selects the project.
- Stored project data (`payments.json`) of older versions is dropped. Connect each account
  again: the server finds its project by the account's recovery key.
- Exported project files have version 2 and name the `address_source`. Older files are refused.
- Library: `Xpub` replaces `WatchRoot`. `derivation::payment_key` returns it in place of
  `derivation::watch`, `Xpub::address` replaces `derive_evm_address`, and `DerivedRange::new`
  takes the key, the account and the first index.

### Changed

- The macOS unit tests run in the background: the app that hosts them opens no window.

## [0.7.2] - 2026-12-26

### Changed

- Arbitrum One starts with the PublicNode endpoint. The former default allows too few
  requests to check a new account.

### Fixed

- Connecting a new account to a Payroof server no longer fails on a node that limits the
  rate. A read refused with 429 is repeated after the time the node asks for; before, its
  calls were sent again one by one at once, which made the limit worse.

## [0.7.1] - 2026-12-26

### Changed

- The example store link in the app no longer names a particular server.
- The Anvil tests compile their tokens with Solidity 0.9.0 for Cancun, like the factory.

## [0.7.0] - 2026-12-26

### Breaking

- Pin the Solidity 0.9.0 factory and deposit creation code for Payroof 0.9.0. This is
  the only supported CREATE2 build. Check the runtime and deposit hashes before sweeping.

## [0.6.0] - 2026-12-26

### Breaking

- For Payroof 0.8.0: pin the new CREATE2 factory, deposit bytecode and shared vectors.
  Wallet supports only this contract build. There is no compatibility or migration mode.

### Security

- Check the factory's runtime code hash as well as its deposit code hash before a sweep.

## [0.5.0] - 2026-12-26

For Payroof 0.7.0. Keys, vault and accounts of 0.4.1 are kept. API connections of 0.4.1 are
not: connect again (an account that already had a project recovers it, or uses a new account).

### Added

- A documentation site, <https://payroof.github.io/wallet/>, with a guide for getting started.
- **Two kinds of projects.** `bip32` projects pay into addresses the account can send from;
  `create2` projects pay into deposit contracts that are collected into the account's first
  address (`m/44'/60'/{account}'/0/0`). The wallet derives the namespace and merchant from the
  recovery words and computes every address itself.
- **Verified project view.** Watch root or namespace, merchant, factory, fee terms and the
  address count are checked against the recovery words before anything is stored. A wrong
  value blocks the project with a reason. A new fee rate waits for the owner to acknowledge it.
- **Old addresses are never handed out again.** An account that ever had a project can only
  recover it; a new project starts on an unused account, after a look at the chain.
- **`payments.json`**: the paid addresses, cached balances and terms of each project, read
  page by page, with **export and import** so that money can be found and collected without
  any Payroof server.
- **Full check** of every address up to the project's next index (or a higher limit), in
  resumable portions. It also finds payments to addresses the server deleted, and native
  coin sent from inside contracts, which the server's scanner does not see.
- **Collect** from deposit contracts: batched factory sweeps with a preview of what arrives,
  the fee, the gas and what is left out and why; simulated before it is signed, journaled and
  resumable like a send.
- **Payer screening** of paid addresses from ERC-20 transfer logs and, with a provider key,
  from indexers. An address whose payers are not all known is marked "payer not checked".
- Invite codes, `registration_closed`, and server errors with their codes.
- FFI: `connect_project`, `payment_projects`, `project_refresh`, `project_sync`,
  `acknowledge_fees`, `project_balances`, `check_start`, `check_step`, `payers_step`,
  `export_project`, `import_project`, `sweep_preview`, `payments_load`, `payments_json`,
  `adopt_legacy_settings`, `next_unused_account`.
- Anvil tests of collecting (`tests/anvil_sweep.rs`).

### Changed

- The API client speaks the Payroof 0.7.0 contract: `addresses` instead of `paths` and the
  holdings index, four permissions (`references`, `addresses`, `webhooks`, `access`).
- A project is identified by the server origin and its id: `pairing_*`, `create_grant`,
  `create_store*`, `revoke_grant`, `connection_status` and `disconnect` take `(origin, id)`.
- A send of an account with a project draws on its own and its known paid addresses.
- Refreshed the default public RPC endpoints of the built-in networks.
- A store's key has `references` and `webhooks` only: it sits in a shared Google Sheet and
  Stor never reads the address list.

### Removed

- The holdings index (`Api::holdings`, `payroof::holdings`, FFI `holdings`), the path feed
  (`path_source`, FFI `sync`) and FFI `connect`.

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
