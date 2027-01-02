import SwiftUI

/// Who a screen is for, in the header's leading corner: the current account as its color and
/// initial. It opens the list of accounts, so another one is a tap away on every screen.
struct WalletHeaderAccount: ToolbarContent {
  /// A Settings page has Back in the leading corner: the account takes the other one.
  var trailing = false
  var body: some ToolbarContent {
    #if os(macOS)
      ToolbarItem(placement: .navigation) { WalletAccountMenu() }
    #else
      ToolbarItem(placement: trailing ? .topBarTrailing : .topBarLeading) { WalletAccountMenu() }
    #endif
  }
}

private struct WalletAccountMenu: View {
  @Environment(WalletModel.self) private var model
  var body: some View {
    @Bindable var model = model
    let name = model.currentAccount?.label ?? "Account"
    Menu {
      Picker("Account", selection: $model.account) {
        ForEach(model.state.projects) { Text($0.label).tag($0.slot) }
      }
      .pickerStyle(.inline)
    } label: {
      Text(name.prefix(1).uppercased())
        .font(.footnote.weight(.bold)).foregroundStyle(WalletTheme.onAccent)
        .frame(width: 26, height: 26)
        .background(model.accent(for: model.account).accent, in: Circle())
    }
    .menuIndicator(.hidden).buttonBorderShape(.circle)
    .help("Account: \(name)")
    .accessibilityLabel("Account: \(name)")
    .accessibilityHint("Shows your accounts")
  }
}

/// Lock, in the header: the roof's hatch closes behind you.
struct WalletLockButton: View {
  @Environment(WalletModel.self) private var model
  var body: some View {
    Button {
      WalletHaptics.tap()
      model.lockByHand()
    } label: {
      RoofIcon(.lock, size: 21, weight: 1.8).foregroundStyle(WalletTheme.accent)
        .frame(width: 30, height: 30)
    }
    .buttonBorderShape(.circle)
    .accessibilityLabel("Lock")
    .accessibilityHint("Hides your wallet until you unlock it again")
  }
}
