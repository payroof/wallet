---
title: Sending and screening
description: How a send is planned across many addresses, who pays the fees, what is held back and how it resumes.
---

# Sending, and screening

There is one way to move money out of an account: **Send**. Pick an asset, an amount (or
Max) and a recipient. The wallet plans the payment from everything the account holds: its
own addresses and the payment addresses its Payroof project handed out, however many there
are. Whether the funds sit on one address or on a million is not something you manage.

Everything below is decided in the Rust core (`wallet::send`, `wallet::screening`). The apps
only show it. The same code is available to any Rust program: see the README.

## The flow in the apps

1. **Amount.** The asset shows the account's total. Type an amount or tap **Max**.
2. **Recipient.**
3. **Review**, one card: what you send, what the recipient gets, the network fee in plain
   words (about, and at most), and how many transfers it takes. One sentence says if
   screening held back addresses that look risky.
4. **Confirm.** Transfers go out in small rounds with progress ("12 of 40 transfers done").

If the app closes or the network drops mid-way, Home offers **Review and continue**. What
went out stays sent, and nothing is ever sent twice (see [Resuming](#resuming)).

**Send options**, the sliders in the header of Send, hold what a plain send never needs. Each
section is folded and says what is chosen now: the addresses the send draws on (switch any on or
off; risk badges say why one is held back, and you may override), who pays the network fee, limits
(the largest share a fee may take, the smallest balance worth moving, a fee cap and a fee budget),
screening with your deny and allow list, and how much is read and sent at a time. **Reset** makes
everything automatic again. In the review, **Details** shows every step: what it
does, from which address to which, its gas, whether the chain already simulated it, its
nonce once signed. Before you confirm, a step's gas limit, and who pays for it, can be
changed.

## How a send is planned

| Rule | Detail |
| --- | --- |
| Sources | Everything the account holds of the asset, largest balances first, and only as many as the amount needs. Max uses them all, up to `max_sources` per send (default 200); the review says when more are waiting, and sending again takes the next ones. |
| One address is enough | When one address covers the whole amount, it is used alone, preferring one that pays its own fee. |
| Own gas | A source holding enough coin for its own transfer pays its own fee. |
| No gas | A source holding a token but no coin is paid for by a **gas payer**: with a signed permission when the token supports one (EIP-3009, then EIP-2612), else with a top-up of the exact coin its transfer needs. The account's own addresses pay first, the one with the most coin before the others. When they cannot pay for everything, payment addresses that hold coin do too: a customer who paid in the coin left the gas for the tokens of the others (addresses screening flags never pay). Or name the payers in Send options, payment addresses included; the choice counts for that network and account. Several may share the load. No payer can afford it: that source is left out; when an exact amount needs it, the answer says how much can go now and how much coin the rest lacks; and when nothing can be sent, a plain "no address holds enough coin to pay the network fee". |
| Dust | A source whose transfer fee is more than `max_fee_percent` (25) of what it holds is left out, using the coin's and the asset's prices for tokens. A limit in Send options sets a smallest balance too. |
| Data fee | OP Stack networks (Base, Optimism) charge for a transaction's data on top of its gas. The network's `GasPriceOracle` states the most it can be; twice that is set aside in Max, in top-ups and in every maximum fee, and only what is used is charged. An operator fee, which none of the preset networks charges, is not counted. |
| Fees | `max_fee_per_gas` refuses to plan above a fee cap per gas; `max_total_fee` bounds the worst-case fees of one plan. |
| Screening | Sources flagged or blocked are held back by default (below). |
| Recipient | A token is never sent to its own contract. |
| Simulation | Every step is simulated by the chain before it is signed: a transfer that would revert (a frozen address, a paused token, a balance that moved) is not signed and costs nothing. |

The planner (`send::plan`) is pure: balances, one fee quote and what the token supports go
in; the plan and the reason for everything left out come out.

## Where the sources come from

`send::source::Feed` hands out candidate payment addresses in bounded pages.

* **A `bip32` project** (`payments::feed::KnownFeed`): the addresses known to be paid, from
  the server's address list and from checks, largest cached balance first. Each balance is
  read from the chain again. Run a sync or a full check to learn of more.
* **No project** (`send::source::DerivedRange`): addresses derived from the account's public
  watch key in index order, read in JSON-RPC batches until a gap of `gap_limit` (500) empty
  ones. Funds beyond a gap are not found.
* **A `create2` project** has no keys for its deposit addresses, so a send never draws on
  them, and coin on them pays no gas: they are collected.

Either way memory is bounded by `max_sources`, and by 20 more addresses that only pay gas.
`Feed::coin_holders` names those from the cached balances, so that a payer is found without
reading every address.

## Collecting from deposit contracts

The Wallet supports the contracts of Payroof 0.9 and later only. Its CREATE2 factory is
`0x8761e36e97d902EdAd5c0766558109B66aAA63E8`. Check the
[network deployment records](https://payroof.github.io/payroof/contracts) and
[review status](https://payroof.github.io/payroof/contract-review) before use.

`sweep_preview` plans the factory calls that move one asset from a project's deposit
contracts to the merchant (`m/44'/60'/{account}'/0/0`), who pays the gas. It works without
Payroof: the addresses come from `payments.json`.

* Addresses of the same terms are collected together, in batches bounded by gas and count.
* The preview names the recipient, the fee recipient and rate, the balance, the fee, the
  calculated net, what the merchant really receives (from a simulation), the maximum gas cost
  and every address left out with its reason: excluded by the owner, flagged, frozen, would
  fail, only a deferred fee left, or no coin left to pay for it. Where calculated and received differ (a token that
  charges for transfers, addresses that fail) it says why.
* When the merchant's coin does not pay for everything, the preview takes the largest deposits it
  pays for and says how much coin is missing for the others. There is a refusal only when it pays
  for none.
* The factory must be the one the wallet derives addresses with, with both the expected runtime
  code and deposit creation code hash. The chain simulates each batch before the preview and again before signing; a
  batch that would now pay less than reviewed, or need more gas, is not signed.
* `send_confirm` and `send_round` carry the preview out, journaled and resumable like a send.
  A transaction can succeed while one address inside it fails; a check of the balances shows
  what is left.

## Resuming

A round signs its transactions, hands the **whole state** to the host's journal
(`run::Journal`), and only then broadcasts. The state holds each signed transaction's raw
bytes, hash and nonce. After an interruption the run is resumed from the journal: the chain
is asked what became of every signed transaction (mined, replaced by another transaction on
its nonce, or still pending), and the ones still pending are rebroadcast **unchanged**. A
step the journal has not signed cannot have been sent. So no step is paid twice. A plan older
than six hours is not continued with new signatures. The journal is read as strictly as a
fresh plan, and the resumed review shows the recipient and amounts again: the user confirms
before anything more is signed.

## When nodes disagree

A public endpoint is many nodes, some of them a few blocks behind. One may say that a nonce is
used while the next has no receipt yet, or not know the top-up a transfer needs. So no single
answer fails a step: it fails when the answers speak against it in five rounds, about two seconds
apart. Until then it is tried again, and a signed transaction always with the same bytes. What is
still not mined is sent again every fifteen rounds, and at once after a lost connection.

Each failed step has a reason: `would_fail`, `pays_less` and `no_coin` (nothing was signed),
`refused` (no node took it), `replaced` (another transaction used its nonce) or `reverted`.

## Screening

There is **no complete public blacklist**, and this wallet does not pretend otherwise.
It asks your own RPC node a few questions and applies your own list. The shipped questions
are data in [`assets/screening.json`](../assets/screening.json); add chains or issuers there
(or build a `screening::Config` yourself).

| Check | Covers | Does not cover |
| --- | --- | --- |
| Issuer blacklist: `isBlackListed(address)` (USDT) and `isBlacklisted(address)` (USDC) | Addresses the issuer has frozen, on that chain | Other chains, other tokens, anything not frozen yet |
| Chainalysis sanctions oracle `isSanctioned(address)` | OFAC-listed addresses the oracle knows, on chains where it is deployed | Illicit funds that are not sanctioned, chains without the oracle |
| Your deny / allow list | Whatever you put in it (plain address lists can be imported, with notes) | Anything you did not add |

Checked for **both** the payers and the address holding the money. A frozen address
cannot be sent from: the issuer's contract would revert, so it is blocked and cannot be
overridden.

| Level | Meaning | Used by default |
| --- | --- | --- |
| Clean | Nothing found (informational notes may remain) | yes |
| Flagged | An issuer of another configured token froze the address | no, you may include it |
| Blocked | Sanctioned, frozen for this token, payer frozen by the issuer, or on your deny list | no, you may include it (not if frozen) |

A check that cannot run (no contract at the configured address on this chain) is reported
as a note and never as clean-by-default: verify the contract addresses in
`assets/screening.json` against the issuer's and Chainalysis's own documentation. The allow
list lets a *flag* through; it never overrides a hard on-chain hit.

Payers of a project's addresses are found by `payers_step`: ERC-20 `Transfer` logs (an
indexer when there is a provider key, else `eth_getLogs` in adaptive ranges), native coin
only through Etherscan or Alchemy. Payers count as known only when the transfers found add up
to at least the balance; otherwise the address shows **payer not checked**, is never shown as
clean on that account, and is counted in the review.

## Settings are data

`send::Settings` is one JSON document (limits, minimums, gas payers) edited with
`Settings::edit` and stored by the host as is; `AddressList` is the other. The apps keep
both in `send.json`. Hosts never interpret either.

## Tests on a real chain

`tests/anvil_send.rs` and `tests/anvil_sweep.rs` run against a real Anvil node. Each test
starts its own Anvil and compiles the test tokens (`tests/contracts/Tokens.sol`) with
`solc` 0.9.0 targeting Cancun. Set `PAYROOF_SOLC` to the compiler path if it is not
the default on `PATH`:

```sh
tests/anvil-send.sh            # needs Foundry's anvil and solc; fails, not skips, without them
tests/anvil-send.sh a_permit   # one test
```

The send tests cover a Max send of a token spread over 50 payment addresses with no gas, a
partial send that draws on the fewest sources, a source excluded, one held back by screening
and overridden, signature and no-return tokens, native coin and an interrupted run resumed in
a new session without a second payment. The collecting tests, with no server, cover coin,
standard and USDT-like tokens with a fee, a late payment only a full check finds, a repeated
collection, a token that charges for transfers, a deferred fee, a failing address, several
batches with an interruption after the journal, a payment that would now be smaller, and a
flagged payer.
