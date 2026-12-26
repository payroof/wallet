import SwiftUI

/// What the payment addresses hold, the full check that reads every one of them, the
/// export and import of the payment data, and collecting from deposit contracts.
struct ProjectBalances: View {
  @Environment(WalletModel.self) private var model
  let project: ProjectSummary
  let importData: () -> Void
  @State private var limit = ""
  private var totals: [ProjectTotal] {
    (model.state.projectTotals[project.id] ?? []).filter { $0.total != "0" || $0.missing }
  }
  private var checking: Bool { model.checkingProject == project.id }
  private var check: CheckProgress? { project.check }
  /// A limit typed by the owner. Nil when there is none or it isn't a number.
  private var parsedLimit: UInt32? { UInt32(limit.trimmingCharacters(in: .whitespaces)) }
  private var limitValid: Bool { limit.isEmpty || parsedLimit != nil }

  var body: some View {
    VStack(alignment: .leading, spacing: 8) {
      WalletSectionHeader("Payments") {
        HStack(spacing: 2) {
          WalletIconButton(
            title: "Export payment data", icon: "square.and.arrow.up", quiet: true
          ) { model.run(.exportPayments(project.id)) }
          .disabled(!model.canRun(.connection(project.id)))
          WalletIconButton(
            title: "Import payment data", icon: "square.and.arrow.down", quiet: true,
            action: importData
          )
          .disabled(!model.canRun(.connecting))
        }
      }
      WalletCard(padding: 12) {
        VStack(alignment: .leading, spacing: 10) {
          if totals.isEmpty {
            Text("Nothing found on the payment addresses yet.").font(.callout)
              .foregroundStyle(WalletTheme.muted)
              .frame(maxWidth: .infinity, alignment: .leading)
          }
          ForEach(totals, id: \.asset) { row($0) }
          Divider()
          checkArea
        }
      }
      if project.mode == .create2 {
        WalletAction(title: "Collect payments", icon: "tray.and.arrow.down") {
          model.feedback = nil
          model.collectIntent = CollectIntent(project: project.id)
        }
        .disabled(project.blocked != nil || !model.canRun(.send))
      }
    }
  }

  private func row(_ total: ProjectTotal) -> some View {
    let asset = model.state.assets.first { $0.id.rawValue == total.asset }
    let amount =
      total.checkedAt == nil
      ? "Unknown"
      : asset.map { ExactAmount.short(total.total, decimals: $0.decimals) + " " + $0.symbol }
        ?? total.total
    return VStack(alignment: .leading, spacing: 2) {
      HStack {
        Text(model.state.networkName(raw: total.chain)).font(.callout)
        Spacer(minLength: 8)
        Text(amount).font(.callout.weight(.semibold)).monospacedDigit().lineLimit(1)
          .minimumScaleFactor(0.6).textSelection(.enabled)
      }
      let age = total.checked.map { "Checked " + WalletFreshness.relative($0) }
      let note = [age, total.caveat].compactMap { $0 }.joined(separator: " · ")
      if !note.isEmpty {
        Text(note).font(.caption)
          .foregroundStyle(total.caveat == nil ? WalletTheme.muted : WalletTheme.warning)
      }
    }
    .accessibilityElement(children: .combine)
  }

  @ViewBuilder private var checkArea: some View {
    if checking {
      progress
      WalletAction(title: "Cancel", icon: "stop.circle", role: .secondary) { model.cancelCheck() }
    } else {
      if let check, !check.finished {
        progress
        WalletAction(title: "Continue check", icon: "play") {
          model.check(project.id, restart: false)
        }
        .disabled(model.checkingProject != nil)
      } else if let check {
        Text(
          "Last check: \(check.done) addresses read, \(check.found) newly found."
        )
        .font(.caption).foregroundStyle(WalletTheme.muted)
      }
      WalletField("Check up to address number (optional)") {
        TextField("\(project.nextAddressIndex)", text: $limit)
          #if os(iOS)
            .keyboardType(.numberPad)
          #endif
      }
      WalletAction(title: "Check all addresses", icon: "magnifyingglass", role: .secondary) {
        model.check(project.id, restart: true, limit: parsedLimit)
      }
      .disabled(!limitValid || model.checkingProject != nil)
    }
    unreadable
  }

  @ViewBuilder private var progress: some View {
    if let check {
      ProgressView(value: check.fraction) {
        Text("\(check.done) of \(check.total) addresses · \(check.found) newly found")
          .font(.caption).monospacedDigit()
      }
      .walletTint()
      ForEach(check.errors, id: \.chain) { error in
        Text(
          "\(model.state.networkName(raw: error.chain)) didn't answer. It is asked again."
        )
        .font(.caption).foregroundStyle(WalletTheme.warning)
      }
    } else {
      ProgressView().frame(maxWidth: .infinity)
    }
  }

  @ViewBuilder private var unreadable: some View {
    if let check, !check.unreadable.isEmpty {
      WalletNote(
        "Some balances can't be read and are not counted: "
          + check.unreadable.map { item in
            let symbol = model.state.assets.first { $0.id.rawValue == item.asset }?.symbol
            return
              "\(item.addresses) \(symbol ?? item.asset) on \(model.state.networkName(raw: item.chain))"
          }.joined(separator: ", ") + ".",
        tone: .warning, icon: "eye.slash")
    }
  }
}
