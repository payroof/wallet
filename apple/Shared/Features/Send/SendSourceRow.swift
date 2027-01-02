import SwiftUI

/// One address: a switch, its balance, its risk and why, and a way back to what screening
/// decided once the user decided otherwise.
struct SendSourceRow: View {
  @Environment(WalletModel.self) private var model
  let row: SendSource
  let asset: WalletAsset
  let options: SendOptionsModel

  var body: some View {
    HStack(alignment: .top, spacing: 10) {
      Toggle(isOn: Binding(get: { row.included }, set: { _ in options.toggle(row) })) {
        EmptyView()
      }
      .labelsHidden().toggleStyle(.switch).controlSize(.small)
      .disabled(!row.overridable)
      .accessibilityLabel("Send from \(WalletText.short(row.address))")
      .accessibilityIdentifier("source.\(row.address)")
      VStack(alignment: .leading, spacing: 3) {
        HStack(spacing: 6) {
          Text(model.state.assetAmount(row.balance, asset: asset.id, rounding: .down))
            .font(.callout.weight(.semibold)).monospacedDigit().lineLimit(1)
          if row.risk != .clean {
            WalletBadge(
              title: row.risk.title.uppercased(),
              tone: row.risk == .blocked ? .danger : .warning,
              icon: row.risk == .blocked ? "xmark.octagon" : "exclamationmark.triangle")
          }
          if row.payerChecked == false {
            WalletBadge(title: "NOT CHECKED", tone: .neutral, icon: "questionmark.circle")
          }
        }
        Text("\(WalletText.addressName(row.path)) · \(WalletText.short(row.address))")
          .font(.caption).foregroundStyle(WalletTheme.muted).lineLimit(1)
        ForEach(row.findings, id: \.text) { reason in
          Text(reason.text).font(.caption).foregroundStyle(WalletTheme.muted)
            .fixedSize(horizontal: false, vertical: true)
        }
        if let skipped = row.skipped, row.included {
          Text(PlanSkipped(path: row.path, address: row.address, reason: skipped).text)
            .font(.caption).foregroundStyle(WalletTheme.muted)
        }
        if row.decided {
          Button("Back to automatic") { options.reset(row) }
            .buttonStyle(.plain).font(.caption).foregroundStyle(WalletTheme.accent)
        }
      }
      Spacer(minLength: 0)
    }
    .padding(.horizontal, 8).padding(.vertical, 8)
    .opacity(row.included ? 1 : 0.7)
  }
}
