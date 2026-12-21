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

Under **Advanced** on the Send screen: which addresses the send draws on (switch any on or
off; risk badges say why one is held back, and you may override), who pays the network fee,
fee caps and a fee budget, the smallest balance worth moving, how much is read and sent at a
time, and your deny and allow list. In the review, **Details** shows every step: what it
does, from which address to which, its gas, whether the chain already simulated it, its
nonce once signed. Before you confirm, a step's gas limit, and who pays for it, can be
changed.

## How a send is planned

| Rule | Detail |
| --- | --- |
| Sources | Everything the account holds of the asset, largest balances first, and only as many as the amount needs. Max uses them all, up to `max_sources` per send (default 200); the review says when more are waiting, and sending again takes the next ones. |
| One address is enough | When one address covers the whole amount, it is used alone, preferring one that pays its own fee. |
| Own gas | A source holding enough coin for its own transfer pays its own fee. |
| No gas | A source holding a token but no coin is paid for by a **gas payer**: with a signed permission when the token supports one (EIP-3009, then EIP-2612), else with a top-up of the exact coin its transfer needs. The payer is chosen by the planner (the account address holding the most coin) or named under Advanced; several may share the load. No payer can afford it: that source is left out, or, when nothing can be sent, a plain "no address holds enough coin to pay the network fee". |
| Dust | A source whose transfer fee is more than `max_fee_percent` (25) of what it holds is left out, using the coin's and the asset's prices for tokens. A figure under Advanced sets a smallest balance too. |
| Fees | `max_fee_per_gas` refuses to plan above a fee cap per gas; `max_total_fee` bounds the worst-case fees of one plan. |
| Screening | Sources flagged or blocked are held back by default (below). |
| Simulation | Every step is simulated by the chain before it is signed: a transfer that would revert (a frozen address, a paused token, a balance that moved) is not signed and costs nothing. |

The planner (`send::plan`) is pure: balances, one fee quote and what the token supports go
in; the plan and the reason for everything left out come out.

## Where the sources come from

`send::source::Feed` hands out candidate payment addresses in bounded pages.

* **The holdings index** (Payroof 0.6.0, permission `holdings`). `GET …/holdings` gives one
  total per asset (the Home balance), and `GET …/holdings/{asset}/addresses` lists the
  addresses holding it, largest first, in keyset pages with the payers. A send reads pages
  only until the amount is covered (all of them, for Max, up to the cap). The index is only
  an index: the wallet derives each address itself from the index number (a row that does
  not match is dropped), reads its balance from the chain, and screens it. What is planned
  and signed is what the chain says now.
* **A derived range** (no Payroof, or a server without the index). Addresses are derived from
  the account's public watch key in index order and read in JSON-RPC batches until a gap of
  `gap_limit` (500) empty ones. Funds beyond a gap are not found: connect a project to find
  them.

Either way memory is bounded by `max_sources`, never by how many addresses exist, and the
wallet stores no addresses: only how far a project's feed was read.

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

Checked for **both** the payers (the holdings index reports them, see
[api-client.md](api-client.md#holdings)) and the address holding the money. A frozen address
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

## Settings are data

`send::Settings` is one JSON document (limits, minimums, gas payers) edited with
`Settings::edit` and stored by the host as is; `AddressList` is the other. The apps keep
both in `send.json`. Hosts never interpret either.

## Tests on a real chain

`tests/anvil_send.rs` runs against a real Anvil node. Each test starts its own Anvil and
compiles the test tokens (`tests/contracts/Tokens.sol`) with `solc`:

```sh
tests/anvil-send.sh            # needs Foundry's anvil and solc; fails, not skips, without them
tests/anvil-send.sh a_permit   # one test
```

They cover a Max send of a token spread over 50 payment addresses with no gas (automatic
top-ups), a partial send that draws on the fewest sources, a source excluded, a source held
back by screening and overridden, signature and no-return tokens, native coin, an interrupted
run resumed in a new session without a second payment, and the holdings index served by a
fake Payroof (rows the chain contradicts, a flagged payer, addresses far beyond any gap).
