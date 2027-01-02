import SwiftUI

/// The reviewed plan, before anything is signed, and then its transfers as they go out.
/// One card says what is sent, to whom, what the network fee comes to and in how many
/// transfers. The flow of funds and every step (with editing, before the send is
/// confirmed) are under Details. Every value fits its line: amounts are rounded (the exact
/// ones under Technical details) and the recipient is shown in full on one line, its first
/// and last characters picked out for checking.
struct TransferConfirmationView: View {
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @Environment(WalletModel.self) private var model
  @State private var showDetails = false
  @State private var showTechnical = false
  /// A transfer is being signed and sent (or the plan is being dropped).
  private var sending: Bool { model.isRunning(.send) }
  private var progress: SendRun? { model.progress }
  private var failed: Bool { (progress?.failed ?? 0) > 0 }
  /// A started send that can go on: it stopped, but its journal and plan are kept.
  private var canContinue: Bool { model.interrupted && !sending }
  /// The plan collects from deposit contracts rather than sending.
  private var collecting: Bool { model.state.plan?.isSweep == true }
  private var title: String {
    if collecting { return model.resuming ? "Continue collecting" : "Review collection" }
    return model.resuming ? "Continue sending" : "Review transfer"
  }

  var body: some View {
    WalletSheet(
      title,
      subtitle: model.resuming
        ? "It was interrupted. Nothing is sent twice."
        : collecting
          ? "Into your own account. Transactions can't be reversed."
          : "Transfers can't be reversed.",
      icon: collecting ? "tray.and.arrow.down" : "paperplane",
      closeTitle: failed ? "Close" : collecting ? "Cancel" : "Cancel transfer",
      closeDisabled: sending,
      status: model.feedback?.status ?? .idle, dismissStatus: { model.feedback = nil },
      close: { model.run(.confirmPlan(false)) }
    ) {
      if let plan = model.state.plan {
        if let banner = progressBanner(plan) { banner }
        if plan.isSweep {
          CollectReview(plan: plan, editable: progress == nil && !sending)
        } else {
          summary(plan)
        }
        if model.state.planPayerUnchecked > 0 {
          WalletNote(
            "\(model.state.planPayerUnchecked) \(model.state.planPayerUnchecked == 1 ? "address" : "addresses"): payer not checked.",
            icon: "questionmark.circle")
        }
        if plan.heldBack > 0 { heldBackNote(plan) }
        if model.state.planMore {
          WalletNote(
            "More payments are waiting than one send draws on. Send again afterwards to move the rest.",
            tone: .accent, icon: "tray.full")
        }
        if plan.needsFlow && !plan.isSweep {
          WalletCard {
            VStack(alignment: .leading, spacing: 12) {
              Text(flowCaption(plan)).font(.footnote).foregroundStyle(WalletTheme.muted)
                .fixedSize(horizontal: false, vertical: true)
              if plan.sources.count <= 30 { SendFlowView(plan: plan) { amountText($0, plan) } }
            }
          }
        }
        WalletCard {
          WalletDisclosure(
            "Details", detail: "\(plan.steps.count) \(plan.steps.count == 1 ? "step" : "steps")",
            expanded: $showDetails
          ) {
            SendDetails(plan: plan, editable: progress == nil && !plan.isSweep)
          }
        }
        WalletDisclosure("Technical details", expanded: $showTechnical) {
          VStack(alignment: .leading, spacing: 0) {
            if let asset = model.state.planAsset, asset.id == plan.asset {
              WalletDetailRow(
                label: "Exact amount",
                value: ExactAmount.display(plan.amount, decimals: asset.decimals) + " "
                  + asset.symbol, copyable: true)
            }
            PublicValue(label: "Recipient", value: plan.recipient)
            PublicValue(label: "Asset", value: plan.asset.rawValue)
            WalletDetailRow(
              label: "Fee cap per gas",
              value: ExactAmount.short(plan.maxFeePerGas, decimals: 9, fraction: 3) + " gwei")
            WalletDetailRow(
              label: "Exact maximum fee", value: plan.maximumFee, monospaced: true, copyable: true)
            if let endpoint = model.state.planEndpoint {
              WalletDetailRow(
                label: "RPC",
                value: model.state.endpointName(endpoint, chain: plan.network) + " · "
                  + RPCText.redacted(endpoint))
            }
          }
        }
      }
    } footer: {
      WalletSheetActions(
        cancelTitle: failed ? "Close" : "Cancel", cancelDisabled: sending,
        cancel: { model.run(.confirmPlan(false)) }
      ) {
        // Deliberately no default (Return) shortcut: signing needs an explicit click.
        WalletAction(
          title: canContinue
            ? (collecting ? "Continue collecting" : "Continue sending") : "Confirm & sign locally",
          icon: "lock.shield",
          busy: sending, busyTitle: "Signing securely…"
        ) { model.send() }
        .disabled(sending || (progress != nil && !canContinue) || model.state.plan == nil)
      }
    }
    .walletModal(width: 620, busy: sending)
  }

  // MARK: Summary

  /// What is sent and to whom: the amount large with its value, the recipient in full,
  /// then what the network fee comes to and in how many transfers.
  private func summary(_ plan: SendPlan) -> some View {
    WalletCard {
      VStack(alignment: .leading, spacing: 14) {
        VStack(alignment: .leading, spacing: 2) {
          HStack(spacing: 6) {
            if let asset = model.state.planAsset { WalletAssetGlyph(asset: asset, size: 18) }
            WalletEyebrow("You send")
          }
          Text(amountText(plan.amount, plan))
            .font(RoofFont.sign(44, relativeTo: .title)).monospacedDigit()
            .offset(y: SignMetrics.centering(44))
            .lineLimit(1).minimumScaleFactor(0.45).textSelection(.enabled)
          if let asset = model.state.planAsset, let usd = model.state.usd(plan.amount, asset: asset)
          {
            Text("≈ \(usd)").font(.subheadline).monospacedDigit()
              .foregroundStyle(WalletTheme.muted).lineLimit(1)
          }
        }
        ReviewRecipient(address: plan.recipient, name: model.ownName(of: plan.recipient))
        VStack(alignment: .leading, spacing: 0) {
          WalletDetailRow(label: "Recipient gets", value: amountText(plan.amount, plan))
          WalletDetailRow(
            label: "Network fee",
            value: "about " + feeText(plan.expectedFee, plan, usd: false) + ", at most "
              + feeText(plan.maximumFee, plan),
            emphasis: true)
          if let total = nativeTotal(plan) {
            WalletDetailRow(label: "Total from your account", value: "Up to " + total)
          }
          WalletDetailRow(
            label: "Sent as",
            value: "\(plan.transfers) \(plan.transfers == 1 ? "transfer" : "transfers")"
              + (plan.sources.count > 1 ? " from \(plan.sources.count) addresses" : ""))
          if plan.sources.count == 1, let source = plan.sources.first {
            WalletDetailRow(
              label: "From",
              value: "\(WalletText.addressName(source.path)) · \(WalletText.short(source.address))"
            )
          }
          WalletNetworkRow(label: "Network", state: model.state, chain: plan.network)
        }
        Text(
          "The fee quote holds for a few hours. The chain is checked again before each signature."
        )
        .font(.caption).foregroundStyle(WalletTheme.muted)
        .fixedSize(horizontal: false, vertical: true)
      }
    }
  }

  /// Sources screening held back, in one plain sentence.
  private func heldBackNote(_ plan: SendPlan) -> WalletNote {
    WalletNote(
      plan.heldBack == 1
        ? "1 address was left out because it looks risky. You can review it in Send options."
        : "\(plan.heldBack) addresses were left out because they look risky. You can review them in Send options.",
      tone: .warning, icon: "exclamationmark.shield")
  }

  /// While the transfers go out, how many are done. After a stop, plainly what is safe.
  private func progressBanner(_ plan: SendPlan) -> WalletNote? {
    if canContinue {
      return WalletNote(
        "The send stopped. What already went out is on its way, and nothing is sent twice. Continue to finish.",
        tone: .warning, icon: "wifi.exclamationmark")
    }
    guard let progress else { return nil }
    if progress.failed > 0 {
      return WalletNote(
        "\(progress.failed) \(progress.failed == 1 ? "step" : "steps") could not be sent. The others go on. Nothing is lost: send again afterwards for what is left.",
        tone: .danger, icon: "xmark.octagon.fill")
    }
    if plan.isSweep {
      return WalletNote(
        "Collecting: \(progress.confirmed) of \(progress.total) transactions confirmed…",
        tone: .accent, icon: "tray.and.arrow.down")
    }
    return WalletNote(
      progress.transfers <= 1
        ? "Signing on this device and sending to \(model.state.networkName(plan.network))…"
        : "Sending: \(progress.transfersDone) of \(progress.transfers) transfers done…",
      tone: .accent, icon: "paperplane")
  }

  private func amountText(_ atomic: String, _ plan: SendPlan) -> String {
    guard let asset = model.state.planAsset, asset.id == plan.asset else {
      return atomic + " atomic units"
    }
    return ExactAmount.rounded(atomic, decimals: asset.decimals) + " " + asset.symbol
  }

  /// Why the plan has more than one step, in a sentence.
  private func flowCaption(_ plan: SendPlan) -> String {
    var parts: [String] = []
    if plan.sources.count > 1 {
      parts.append("\(plan.sources.count) addresses of yours send a part each.")
    }
    if let payer = plan.gasPayers.first {
      parts.append(
        plan.gasPayers.count == 1
          ? "\(WalletText.addressName(payer.path)) pays the network fee for the others."
          : "\(plan.gasPayers.count) addresses pay the network fee for the others.")
    }
    if plan.steps.contains(where: { $0.kind == .topUp }) {
      parts.append("A little coin is moved first to cover fees.")
    }
    if plan.steps.contains(where: { $0.kind == .permit || $0.kind == .authorization }) {
      parts.append("A permission is signed so the transfer can be paid for by another address.")
    }
    return parts.isEmpty ? "How the funds move:" : parts.joined(separator: " ")
  }

  /// Amount plus the maximum fee, when both are in the network's coin.
  private func nativeTotal(_ plan: SendPlan) -> String? {
    guard let native = model.state.nativeAsset(plan.network), native.id == plan.asset,
      let sum = AtomicText.add(plan.amount, plan.maximumFee)
    else { return nil }
    let text =
      ExactAmount.rounded(sum, decimals: native.decimals, rounding: .up) + " " + native.symbol
    return model.state.usd(sum, asset: native).map { text + " · " + $0 } ?? text
  }

  /// A fee in the network's coin, with its USD value when a price is cached.
  private func feeText(_ wei: String, _ plan: SendPlan, usd: Bool = true) -> String {
    let fee = model.state.feeAmount(wei, chain: plan.network)
    guard usd, let native = model.state.nativeAsset(plan.network),
      let value = model.state.usd(wei, asset: native)
    else { return fee }
    return fee + " · " + value
  }
}

/// The recipient, what the user must check before signing: this wallet's name for it
/// (or "External address") and the full address on one line, monospaced, with the
/// first six and last four characters in the accent. Shrinks to fit rather than wrap.
private struct ReviewRecipient: View {
  let address: String
  let name: String?
  var body: some View {
    HStack(spacing: 12) {
      WalletIconTile(systemName: name == nil ? "person.crop.circle" : "house")
      VStack(alignment: .leading, spacing: 2) {
        HStack(spacing: 6) {
          WalletEyebrow("To")
          Text(name.map { "Your \($0)" } ?? "External address")
            .font(.caption.weight(.semibold)).foregroundStyle(WalletTheme.muted).lineLimit(1)
        }
        highlighted
          .font(.system(.callout, design: .monospaced))
          .lineLimit(1).minimumScaleFactor(0.5)
          .textSelection(.enabled)
      }
      Spacer(minLength: 4)
      WalletCopyButton(label: "recipient address", value: address)
    }
    .padding(10)
    .background(WalletTheme.raised.opacity(0.6), in: WalletShape.field)
    .accessibilityElement(children: .contain)
    .accessibilityLabel("To \(name ?? "external address"), \(address)")
  }
  /// The ends people compare stand out, the middle stays quieter.
  private var highlighted: Text {
    guard address.count > 12 else { return Text(address).fontWeight(.semibold) }
    let head = String(address.prefix(6))
    let tail = String(address.suffix(4))
    let middle = String(address.dropFirst(6).dropLast(4))
    return Text(
      "\(Text(head).fontWeight(.bold).foregroundStyle(WalletTheme.accent))\(Text(middle).foregroundStyle(WalletTheme.text))\(Text(tail).fontWeight(.bold).foregroundStyle(WalletTheme.accent))"
    )
  }
}
