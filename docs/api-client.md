---
title: Payroof client
description: How the Wallet connects an account to a Payroof server and verifies what the server says.
---

# Payroof API client contract

All authenticated requests use an origin-pinned `Authorization: Bearer …`. Redirects and
ambient HTTP proxies are disabled. The full contract is the Payroof API's
[HTTP reference](https://github.com/payroof/payroof/blob/main/docs/http-api.md); the deposit
contracts are in [contracts.md](https://github.com/payroof/payroof/blob/main/docs/contracts.md).

| Resource | Method and route |
|---|---|
| Proof | `GET /v1/altcha?purpose=project` (also `pairing`, `recovery`) |
| Project | `POST /v1/projects` · `GET /v1/project` |
| Reference | `PUT /v1/references/{reference}` |
| Addresses | `GET /v1/addresses?cursor=` |
| Access | `GET /v1/access` · `POST` · `DELETE …/access/{acc_…}` |
| Webhooks | `GET/POST /v1/webhooks` · `DELETE …/webhooks/{id}` |
| Pairing | `GET /v1/pairings/{id}` · bodyless `PUT` approval · `POST …/token` |
| Recovery | `POST /v1/recovery` begin · `PUT /v1/recovery/{id}` complete |

Tokens carry up to four permissions: **`references`, `addresses`, `webhooks`, `access`**.
Approval of a pairing infers the project from the wallet's bearer token; it needs explicit
confirmation. Dismissing a request is local. The token selects the project, so no route names it. Project names are labels: the wallet identifies
a project by the server origin and the project id.

## Connecting an account

`connect_project` takes the origin, a name, the account, the kind of addresses (`bip32` or `create2`), an
invite code if the server wants one, and every enabled network with its watched assets.

1. **Recovery first.** The account's recovery key (Ed25519, independent of spending keys) owns
   at most one project. If the server knows it, a new token is issued and the project's view
   is read. The private key never leaves the wallet.
2. **An account that ever had a project never gets a second one**, so that old addresses are
   never handed out again. It is marked used in `projects.json` before the registration
   request is sent; a definite refusal (4xx) takes the mark back.
3. **An unused account is probed** on every enabled network before registration: the first 100
   payment or deposit addresses must have no balance, nonce or code. A trace, or a probe that
   cannot finish, means no registration.
4. A registration sends the public recovery key and an `address_source`: either the account's
   extended public key (`xpub…`, `m/44'/60'/{account}'/1`) or the namespace and merchant of its
   deposit contracts.

The namespace is `HMAC-SHA256(recovery entropy of the account, "payroof.namespace.v1")`; the
merchant is `m/44'/60'/{account}'/0/0`.

## The project view is verified

The server's view is used only when it matches what the recovery words derive: the
fingerprint of the extended public key, or namespace and merchant; the factory address, init code hash, fee
recipient and rate (at most 500 basis points) of every terms range; ranges in order, stored
ranges unchanged; the next address index never smaller. A wrong view blocks the project with
a reason and stores nothing. A new deposit contract project with fee terms is not verified
until the chain was asked about its first addresses; `project_refresh` asks again until it
was answered, and until then the project is not used. A range with another fee than the one before it is marked
unacknowledged until the owner accepts it.

## Addresses, balances and payers

The address list names the (chain, index) pairs that were paid. `project_sync` reads one page
and keeps the cursor; a cursor the server refuses (`invalid_cursor`) restarts the list from
its beginning, once. The list is a shortcut, not the truth: `check_start` and `check_step`
read balances from the chain, either of the known addresses or of every index below the next
address index. `check_step(origin, id, kind, endpoints_json)` takes `"known"` or `"all"`: the
two passes are kept apart, so a refresh never discards a stopped full
check. A read the node does not answer is retried; a balance that can never be read (the
token reverts or answers something else) is passed, counted as unreadable and marks the
total as incomplete, never as zero. `payers_step` finds who paid each address (see [send.md](send.md#screening)).
`export_project` and `import_project` carry a project's public data to another device that
holds the same recovery words, with no server involved.

## Stor stores

`stor_info(stor)` asks a Stor server what a new store needs: the account a sheet is
shared with and the stores' address pattern. `create_store(origin, id, stor,
subdomain, sheet)` creates the store for a connected project in one request. The core issues a credential named `Stor <subdomain>`
with `references` and `webhooks` only, solves Stor's `store` proof of work, and
posts `{"subdomain","source","payments":{"url":"<origin>","key"},"altcha"}`
to that server. The default configuration's `storOrigin` (the local stack's `:8081` in
local development) is only the suggestion the app fills in. It returns `{"url"}`, or
Stor's refusal as `{"error":code}`, in which case the credential is revoked again.

The full contract is the Payroof API's [HTTP reference](https://github.com/payroof/payroof/blob/main/docs/http-api.md).
