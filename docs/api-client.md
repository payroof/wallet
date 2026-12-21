# Payroof API client contract

All authenticated requests use an origin-pinned `Authorization: Bearer …`.
Redirects and ambient HTTP proxies are disabled.

| Resource | Method · route |
|---|---|
| Proof | `GET /v1/altcha?purpose=project` (also `pairing`, `recovery`) |
| Project | `POST /v1/projects` · `GET /v1/projects/{project}` |
| Reference | `PUT /v1/projects/{project}/references/{reference}` (empty body, allocate/read) |
| Paths | `GET /v1/projects/{project}/paths?scope=confirmed&limit=200` |
| Access | `GET /v1/projects/{project}/access` (live only) · `DELETE …/access/{acc_…}` (204) |
| Webhooks | `GET/POST /v1/projects/{project}/webhooks` · `DELETE …/webhooks/{id}` |
| Pairing URL | `GET /v1/pairings/{id}` metadata · **bodyless** `PUT` approval |
| Pairing retrieval | Requester `POST /v1/pairings/{id}/token` with its poll secret |
| Recovery | `POST /v1/recovery` begin · `PUT /v1/recovery/{id}` complete |

Tokens carry up to five permissions: **`references`, `paths`, `webhooks`, `access`, `holdings`**.
The API does not list payments. The wallet finds them itself. Approval infers the Project from the Wallet bearer.
Dismissing a request is local. Approval requires explicit user confirmation.

Registration body (replace placeholders with locally derived public values and
a solved ALTCHA payload):

```json
{
  "project": "my-project",
  "recovery_key": {"algorithm": "ed25519", "public_key": "<base64url public key>"},
  "watch_roots": [{"family": "eip155", "path": "m/44'/60'/0'/1", "key": {"algorithm": "bip32-secp256k1", "public_key": "<base64url SEC1 key>", "chain_code": "<base64url chain code>"}}],
  "altcha": {"challenge": "<challenge object>", "solution": "<solution object>"}
}
```

Recovery begins with the same `recovery_key` object and an ALTCHA payload for
`recovery`. The key alone selects its one Project. It returns `id`, `challenge`,
`expires_in`. Wallet signs the origin/challenge-bound message locally and completes
with:

```json
{"signature":"<base64url signature>","name":"Recovered wallet"}
```

**Recovery Key** is an independent recovery identity, not a spending key.
Only its `algorithm` and `public_key` leave Wallet. Its private part stays local.
Recover with the same mnemonic, passphrase and Project slot. The signature binds
the challenge to its API origin. The challenge binds the Project, whose name the
completion returns. Connect registers first and recovers when the API answers `409`
(the account already has a Project), so one action covers both.

## Stor stores

`stor_info(stor)` asks a Stor server what a new store needs: the account a sheet is
shared with and the stores' address pattern. `create_store(origin, project, stor,
subdomain, sheet)` creates the store for a connected project in one request. The core issues a credential named `Stor <subdomain>`
with `references`, `paths` and `webhooks` only, solves Stor's `store` proof of work, and
posts `{"subdomain","source","payments":{"url":"<origin>/v1/projects/<project>","key"},"altcha"}`
to that server. The default configuration's `storOrigin` (the local stack's `:8081` in
local development) is only the suggestion the app fills in. It returns `{"url"}`, or
Stor's refusal as `{"error":code}`, in which case the credential is revoked again.

The full contract is the Payroof API's [HTTP reference](https://github.com/payroof/payroof/blob/main/docs/http-api.md).

## Holdings

Payroof 0.6.0 indexes what a project's payment addresses hold. A wallet with millions of
payment addresses shows one total per asset and finds the few addresses that hold something
without asking the chain about every one. Permission `holdings` (the wallet's own credential
has it; a credential created for another device may be given it).

* `GET /v1/projects/{project}/holdings` returns `{"assets":[{"chain","asset","total",
  "addresses","height"}]}`, one aggregate per asset (O(assets)). The Home balance adds it to
  the account's own addresses.
* `GET /v1/projects/{project}/holdings/{asset}/addresses?limit=<1..1000>&cursor=` returns
  `{"items":[{"address","index","reference","balance","approximate","payers"}],"next"}`,
  addresses with a positive balance, largest first, keyset-paged. The asset ID contains `/`
  and is sent as one escaped path segment. `payers` are the distinct payers of confirmed
  incoming transfers (at most 8, most recent first): screening reads them.

The index is an index, never the source of truth: only confirmed movements change it, and it
may be behind or approximate. The wallet derives each address itself from `index` (a row whose
address does not match is dropped), reads its balance from the chain before planning, and
simulates every transfer before signing. A send reads pages only as far as it needs and keeps
at most `max_sources` addresses. A server without the index, or a credential without the
permission (HTTP 401, 403 or 404), makes the send fall back to a derived range read to a gap
limit; any other failure is an error, so a network problem never means fewer funds are read.

## Payment addresses are not stored

`sync(origin, project, slot, scope)` reads one page of the project's path feed, checks that
every line is an exact child of the account's payment root and keeps only how far the feed was
read: its cursors and one past the highest index seen (`next_index`), a few bytes per account
whatever the number of addresses. Addresses are derived from the watch key when they are
needed (`send::source::DerivedRange`), so nothing grows with the project. A send spends from
the account's own addresses and its payment addresses, read through the holdings index or the
derived range, as many as it needs.
