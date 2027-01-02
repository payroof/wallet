---
title: Features
description: 'What Payroof Wallet does on macOS and iOS: accounts, sending, portfolio, activity, projects and collecting.'
---

# Features

A self-custody EVM wallet for macOS and iOS. Keys are generated, encrypted and used
on the device. An optional [Payroof server](https://github.com/payroof/payroof) connection
discovers payment addresses and lets the wallet approve integrations such as
[Stor](https://github.com/payroof/stor).

```text
Recovery words ──▶ encrypted local vault ──▶ local signing ──▶ the network's RPC
                          │
                          └── optional Payroof API: public payment key + recovery key
```

- **Accounts and addresses**: BIP-39 recovery words, BIP-44 accounts
  (`m/44'/60'/{account}'/0/{index}`), new, exact-index or exact-path addresses. A
  Payroof project's payment addresses are apart from them: regular addresses on their own
  branch (`m/44'/60'/{account}'/1/{index}`), or deposit contracts computed on the device,
  so money sent to the account's own addresses is never taken for a customer's payment.
- **Send and receive**: one Send for everything. Pick an asset (with the account's total
  balance, own and payment addresses together), an amount or Max, and a recipient; one review
  says what you send, what the network fee is and how many transfers it takes. The wallet
  draws on the fewest addresses it needs, pays the gas of addresses that hold none, skips dust
  and holds back sources screening flags. Exact atomic amounts, local signing, receipts
  tracked automatically; an interrupted send resumes without paying twice. Send options expose
  the addresses, fee payers, caps and every step. QR codes on Receive. See
  [send.md](send.md).
- **Your configuration**: networks, RPC endpoints (the others are fallbacks),
  tokens, block explorers and USD price sources are ordinary, editable settings.
- **Portfolio**: balances per address, read from the chain, plus what the payment
  addresses hold, with its age and what it may be missing. A balance that can't be read
  is never shown as zero. One number per asset, one USD total from the price sources you
  configure.
- **Activity**: incoming and outgoing transfers of your own addresses and assets, found
  on the device from the chain (optional provider keys or the RPC). The API
  never lists payments.
- **Provider keys**: optional Alchemy, Infura, Ankr and Etherscan keys, kept only in the
  encrypted vault, add provider endpoints and faster history. A key is verified with
  the provider before it is saved. Built-in keys serve the main networks until you add
  your own.
- **Project** (Payroof API): connect each account to one project (recovered
  automatically when the account already has one), with regular addresses or deposit
  contracts and an invite code where the server asks for one. The wallet verifies what
  the server says, warns about a changed fee, reads paid addresses, checks every address
  on the chain, exports and imports the payment data, creates Stor stores (any number,
  each from its own Google Sheet), and approves and revokes integrations.
- **Collect** (deposit contracts): pick a network and asset, see what arrives according to
  the network's simulation, the fee, the maximum gas and every address left out and why,
  then confirm. A payer that wasn't checked is shown as "Not checked". An interrupted
  collection resumes.
- **Security**: Argon2id-wrapped vault, six-digit PIN or passcode, Face ID
  / Touch ID (offered once after setup, asked for by itself when the app is opened), auto-lock. Recovery words are shown again only with the PIN (Security), to copy (the clipboard clears in a minute), save to a file or show as a
  QR code. Opening a wallet can scan that QR code on another device.

Only EVM chains are supported. The API is never needed to derive, check balances
or sign.
