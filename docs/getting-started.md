---
title: Getting started
description: Install Payroof Wallet, create an account, receive a first payment and connect a project.
---

# Getting started

## 1. Install

[Download Payroof.dmg](https://github.com/payroof/wallet/releases/latest/download/Payroof.dmg) for
macOS 15 or later, on Apple silicon or Intel. Open it and drag **Payroof** onto **Applications**.

![Drag Payroof onto the Applications folder](install.png)

The app is not notarized yet, so macOS blocks the first launch. Open **System Settings → Privacy &
Security** and click **Open Anyway**.

With [Homebrew](https://brew.sh):

```sh
brew install --cask payroof/tap/wallet
```

For an iPhone, [build the app](apple.md) with Xcode, or let
[Roofer](https://payroof.github.io/roofer/ios) install it.

## 2. Create or open a wallet

Create a wallet, or open one with recovery words you already have. Then choose a six-digit PIN or a
passcode.

> [!CAUTION]
> Write the recovery words down on paper. They are the only way back to your money, and whoever has them
> has the money. Nobody at Payroof will ever ask for them.

## 3. Receive

**Receive** shows an address of your account with its QR code. Your balance updates once the
transfer is on the chain.

## 4. Send

Pick an asset, an amount and a recipient, check the one review card and confirm. If your money lies on
many addresses, the Wallet picks them for you. See [how a send is planned](send.md).

## 5. Take payments for orders

Connect the account to a [Payroof](https://payroof.github.io/payroof/) server on the **Project** page.
From then on every order gets an address of its own, and the money is still only yours.

| Choose | When |
|---|---|
| **Regular addresses** | The usual choice. The Wallet signs for each address and sends from all of them |
| **Deposit contracts** | Collect many payments in a few transactions. Read the [contract review](https://payroof.github.io/payroof/contract-review) before use; an independent audit is outstanding. |

The choice is final for the project. To sell something right away, create a store under **Stores**; see
[Stor](https://payroof.github.io/stor/getting-started).

To give another app access, open its pairing link or scan its QR code, and approve what it asks for. You can
revoke it at any time.
