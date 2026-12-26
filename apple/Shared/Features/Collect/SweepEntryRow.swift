import SwiftUI

/// One deposit address of a collection: what is on it, what is known of who paid, why it
/// is left out, and the choice to take or leave it.
struct SweepEntryRow: View {
  let entry: SweepEntry
  let amount: String
  /// Nil where nothing can be chosen.
  var choose: (title: String, icon: String, run: () -> Void)?

  var body: some View {
    HStack(alignment: .center, spacing: 10) {
      VStack(alignment: .leading, spacing: 4) {
        HStack(spacing: 8) {
          Text(WalletText.short(entry.address)).font(.system(.callout, design: .monospaced))
          Text(amount).font(.callout.weight(.medium)).monospacedDigit().lineLimit(1)
            .minimumScaleFactor(0.6)
        }
        WalletBadge(title: entry.payerState.title.uppercased(), tone: tone, icon: icon)
        ForEach(Array(details.enumerated()), id: \.offset) { _, detail in
          Text(detail).font(.caption).foregroundStyle(WalletTheme.muted)
            .fixedSize(horizontal: false, vertical: true)
        }
      }
      .accessibilityElement(children: .combine)
      Spacer(minLength: 8)
      if let choose {
        WalletIconButton(
          title: "\(choose.title) \(WalletText.short(entry.address))", icon: choose.icon,
          quiet: true, action: choose.run)
      }
    }
    .padding(.vertical, 6)
  }

  private var details: [String] {
    (entry.left.map { [$0.text] } ?? []) + entry.reasons.map(\.text)
  }
  private var tone: WalletTone {
    switch entry.payerState {
    case .clean: .success
    case .notChecked: .neutral
    case .risk: .warning
    }
  }
  private var icon: String {
    switch entry.payerState {
    case .clean: "checkmark.shield"
    case .notChecked: "questionmark.circle"
    case .risk: "exclamationmark.shield"
    }
  }
}

extension SweepLeft {
  /// Whether the owner may take the address anyway.
  var overridable: Bool { self == .excluded || self == .risk }
}
