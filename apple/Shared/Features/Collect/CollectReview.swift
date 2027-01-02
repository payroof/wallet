import SwiftUI

/// The reviewed collection: what arrives, where, what it costs, and the addresses taken
/// and left. The amount that arrives is the one the network's simulation gives.
struct CollectReview: View {
  @Environment(WalletModel.self) private var model
  let plan: SendPlan
  /// Nothing can be changed once the collection is being signed.
  let editable: Bool
  @State private var showIncluded = false
  @State private var showExcluded = false
  private var review: SweepReview? { model.state.sweep }
  private var asset: WalletAsset? {
    model.state.planAsset.flatMap { $0.id == plan.asset ? $0 : nil }
  }

  var body: some View {
    VStack(alignment: .leading, spacing: 14) {
      summary
      if let preview = review?.preview {
        if let asset,
          model.state.feeOutweighs(preview.expectedGasFee, amount: preview.received, asset: asset)
        {
          WalletNote(
            "The network fee is more than what arrives. Collecting several payments at once, or when the network is cheaper, costs less.",
            tone: .warning, icon: "exclamationmark.triangle")
        }
        if preview.more {
          WalletNote(
            "More addresses hold money than one collection takes. Collect again afterwards.",
            tone: .accent, icon: "tray.full")
        }
        if let missing = preview.missingGas {
          WalletNote(
            "The first address can't pay the network fee of every deposit. Add \(model.state.feeAmount(missing, chain: plan.network)) to it to collect the rest, or collect again afterwards.",
            tone: .warning, icon: "fuelpump")
        }
        if preview.payerUnchecked > 0 {
          WalletNote(
            "\(preview.payerUnchecked) \(preview.payerUnchecked == 1 ? "address has" : "addresses have") a payer that was not checked.",
            icon: "questionmark.circle")
        }
        addresses(preview)
      }
    }
  }

  private var summary: some View {
    let preview = review?.preview
    return WalletCard {
      VStack(alignment: .leading, spacing: 14) {
        VStack(alignment: .leading, spacing: 2) {
          HStack(spacing: 6) {
            if let asset { WalletAssetGlyph(asset: asset, size: 18) }
            WalletEyebrow("You receive")
          }
          Text(amount(preview?.received ?? plan.amount))
            .font(RoofFont.sign(44, relativeTo: .title)).monospacedDigit()
            .offset(y: SignMetrics.centering(44))
            .lineLimit(1).minimumScaleFactor(0.45).textSelection(.enabled)
          if let asset, let usd = model.state.usd(preview?.received ?? plan.amount, asset: asset) {
            Text("≈ \(usd)").font(.subheadline).monospacedDigit()
              .foregroundStyle(WalletTheme.muted)
          }
        }
        .accessibilityElement(children: .combine)
        if let preview, preview.calculated != preview.received {
          WalletNote(
            "Calculated \(amount(preview.calculated)). "
              + preview.differenceReasons.joined(separator: " "),
            tone: .warning, icon: "exclamationmark.triangle")
        }
        VStack(alignment: .leading, spacing: 0) {
          PublicValue(label: "Recipient", value: plan.recipient)
          if let preview {
            WalletDetailRow(label: "Fee", value: amount(preview.fee) + rates(preview))
            WalletDetailRow(label: "On the addresses", value: amount(preview.balance))
          }
          WalletDetailRow(
            label: "Network fee",
            value: "about "
              + model.state.feeAmount(
                preview?.expectedGasFee ?? plan.expectedFee, chain: plan.network)
              + ", at most "
              + model.state.feeAmount(
                preview?.maximumGasFee ?? plan.maximumFee, chain: plan.network),
            emphasis: true)
          WalletDetailRow(
            label: "Sent as",
            value: "\(plan.steps.count) \(plan.steps.count == 1 ? "transaction" : "transactions")")
          WalletNetworkRow(label: "Network", state: model.state, chain: plan.network)
        }
      }
    }
  }

  private func addresses(_ preview: SweepPreview) -> some View {
    VStack(alignment: .leading, spacing: 10) {
      list("Included", preview.included, expanded: $showIncluded) { entry in
        ("Leave out", "minus.circle", entry.index, false)
      }
      if !preview.excluded.isEmpty {
        list("Left out", preview.excluded, expanded: $showExcluded) { entry in
          entry.left?.overridable == true ? ("Include", "plus.circle", entry.index, true) : nil
        }
      }
    }
  }

  private func list(
    _ title: String, _ entries: [SweepEntry], expanded: Binding<Bool>,
    choice: @escaping (SweepEntry) -> (title: String, icon: String, index: UInt32, take: Bool)?
  ) -> some View {
    WalletCard {
      WalletDisclosure(
        title, detail: "\(entries.count) \(entries.count == 1 ? "address" : "addresses")",
        expanded: expanded
      ) {
        LazyVStack(alignment: .leading, spacing: 0) {
          ForEach(entries) { entry in
            SweepEntryRow(
              entry: entry, amount: amount(entry.amount),
              choose: editable
                ? choice(entry).map { option in
                  (option.title, option.icon, { change(option.index, take: option.take) })
                } : nil)
          }
        }
      }
    }
  }

  private func change(_ index: UInt32, take: Bool) {
    guard let selection = review?.selection else { return }
    model.run(.collect(selection.taking(index, take)))
  }

  private func amount(_ atomic: String) -> String {
    guard let asset else { return atomic + " atomic units" }
    return ExactAmount.rounded(atomic, decimals: asset.decimals) + " " + asset.symbol
  }

  private func rates(_ preview: SweepPreview) -> String {
    let rates = Set(preview.rates.map(\.feeBps)).sorted().map(FeeRate.text)
    return rates.isEmpty ? "" : " · " + rates.joined(separator: ", ")
  }
}
