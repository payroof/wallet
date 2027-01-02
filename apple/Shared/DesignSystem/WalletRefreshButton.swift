import SwiftUI

/// Reads the account again, from the header. While it runs, the roof's turbine vent takes the
/// icon's place inside the same button, so the button keeps its size. On iOS only Wallet has
/// it: everywhere else the page is pulled down.
struct WalletRefreshButton: View {
  @Environment(WalletModel.self) private var model
  private var enabled: Bool {
    !model.refreshing && !model.state.usableAssets.isEmpty
      && model.currentAccount?.paths.isEmpty == false
  }
  var body: some View {
    let refreshing = model.refreshingCurrent
    let step = model.refreshStep?.text ?? "Refresh"
    Button {
      guard !refreshing else { return }
      WalletHaptics.tap()
      model.refresh()
    } label: {
      Image(systemName: "arrow.clockwise")
        .opacity(refreshing ? 0 : 1)
        .overlay {
          if refreshing { WalletSpinner(size: 18).foregroundStyle(WalletTheme.accent) }
        }
    }
    .disabled(!enabled && !refreshing)
    .help(refreshing ? step : "Read balances and activity for this account")
    .accessibilityLabel(refreshing ? step : "Refresh")
  }
}
