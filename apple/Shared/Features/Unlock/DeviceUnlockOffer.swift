import SwiftUI

/// Offers Face ID or Touch ID once, when the wallet is first open. Security has it later.
struct DeviceUnlockOffer: View {
  @Environment(WalletModel.self) private var model
  let close: () -> Void
  private let capability = DeviceUnlock.capability()
  var body: some View {
    WalletSheet(
      "Unlock with \(capability.biometryName)", icon: capability.biometryIcon,
      closeDisabled: model.busy, status: model.feedback?.status ?? .idle,
      dismissStatus: { model.feedback = nil }, close: close
    ) {
      Text("Open Payroof without typing your PIN. The PIN keeps working.")
        .font(.callout).fixedSize(horizontal: false, vertical: true)
    } footer: {
      WalletSheetActions(cancelTitle: "Not now", cancelDisabled: model.busy, cancel: close) {
        WalletAction(
          title: "Turn on", icon: capability.biometryIcon, busy: model.busy,
          busyTitle: "Turning on…"
        ) { model.run(.enableDeviceUnlock(.biometrics)) { close() } }
        .keyboardShortcut(.defaultAction)
      }
    }
    .walletModal(width: 420, busy: model.busy)
  }
}
