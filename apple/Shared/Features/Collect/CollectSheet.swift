import SwiftUI

/// Chooses what to collect from a project's deposit contracts. The preview is the
/// review sheet: nothing is signed here.
struct CollectSheet: View {
  @Environment(WalletModel.self) private var model
  let intent: CollectIntent
  @State private var asset: AssetID?
  private var project: ProjectSummary? { model.state.project(id: intent.project) }
  private var checking: Bool { model.isRunning(.send) }
  private var chosen: WalletAsset? { assets.first { $0.id == asset } }
  private var refusal: SweepRefusal? {
    model.state.sweepRefusal.flatMap {
      $0.selection.project == intent.project && $0.selection.asset == asset ? $0 : nil
    }
  }
  /// The assets of the project's networks.
  private var assets: [WalletAsset] {
    let chains = Set(project?.chains.map(\.id) ?? [])
    return model.state.usableAssets.filter { chains.contains($0.chain.rawValue) }
  }

  var body: some View {
    WalletSheet(
      "Collect payments", subtitle: project?.name ?? "", icon: "tray.and.arrow.down",
      closeDisabled: checking,
      status: model.feedback?.status ?? .idle, dismissStatus: { model.feedback = nil },
      close: close
    ) {
      if assets.isEmpty {
        WalletNote(
          "Turn on one of the project's networks in Networks to collect.", tone: .warning,
          icon: "point.3.connected.trianglepath.dotted")
      } else {
        WalletChoice(
          "Asset", options: assets.map(option),
          selection: Binding(get: { asset ?? assets[0].id }, set: { asset = $0 }),
          inlineLimit: 4
        )
        .disabled(checking)
        Text(
          "The deposits are collected into this account's first address, which also pays the network fee. You review the amount before anything is signed."
        )
        .font(.footnote).foregroundStyle(WalletTheme.muted)
        .fixedSize(horizontal: false, vertical: true)
      }
      if let refusal { refused(refusal) }
    } footer: {
      WalletSheetActions(cancelDisabled: checking, cancel: close) {
        WalletAction(
          title: "Preview", icon: "eye", busy: checking, busyTitle: "Checking…"
        ) {
          if let chosen {
            preview(
              SweepSelection(project: intent.project, chain: chosen.chain, asset: chosen.id))
          }
        }
        .disabled(chosen == nil || !model.canRun(.send)).keyboardShortcut(.defaultAction)
      }
    }
    .walletModal(width: 560, busy: checking)
    .onAppear {
      asset = intent.asset ?? assets.first { held($0) != nil }?.id ?? assets.first?.id
    }
  }

  private func held(_ asset: WalletAsset) -> String? {
    model.state.projectTotals[intent.project]?
      .first { $0.asset == asset.id.rawValue && $0.total != "0" }
      .map { ExactAmount.short($0.total, decimals: asset.decimals) + " " + asset.symbol }
  }

  private func option(_ asset: WalletAsset) -> WalletOption<AssetID> {
    WalletOption(
      value: asset.id, title: asset.symbol,
      subtitle: [model.state.networkName(asset.chain), held(asset)].compactMap { $0 }
        .joined(separator: " · "))
  }

  private func refused(_ refusal: SweepRefusal) -> some View {
    VStack(alignment: .leading, spacing: 8) {
      WalletNote(refusal.message, tone: .warning, icon: "exclamationmark.triangle")
      if let fund = refusal.fund {
        WalletCard(padding: 12) { PublicValue(label: "First address", value: fund) }
      }
      if !refusal.excluded.isEmpty, let chosen {
        WalletCard(padding: 12) {
          VStack(alignment: .leading, spacing: 0) {
            ForEach(refusal.excluded.prefix(100)) { entry in
              SweepEntryRow(
                entry: entry,
                amount: ExactAmount.short(entry.amount, decimals: chosen.decimals) + " "
                  + chosen.symbol,
                choose: entry.left?.overridable == true
                  ? (
                    "Include", "plus.circle",
                    { preview(refusal.selection.taking(entry.index, true)) }
                  )
                  : nil)
            }
          }
        }
      }
    }
  }

  private func preview(_ selection: SweepSelection) {
    model.run(.collect(selection)) { close() }
  }
  private func close() { model.collectIntent = nil }
}
