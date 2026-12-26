import SwiftUI

/// Connects the current account to a project on a Payroof server. An account that
/// already has a project there (made on another device, or disconnected here) gets
/// access back to it, whatever is entered; otherwise a new one is registered with the
/// chosen mode. The core tells which. When the account can't be used, a new one is made.
struct ConnectProjectSheet: View {
  @Environment(WalletModel.self) private var model
  let close: () -> Void
  @State private var origin = ""
  @State private var name = ""
  @State private var mode = ProjectMode.bip32
  @State private var invite = ""
  private var cleanOrigin: String { origin.trimmingCharacters(in: .whitespacesAndNewlines) }
  private var cleanName: String { name.trimmingCharacters(in: .whitespacesAndNewlines) }
  private var cleanInvite: String { invite.trimmingCharacters(in: .whitespacesAndNewlines) }
  private var running: Bool { model.isRunning(.connecting) }
  private var needsInvite: Bool {
    model.refusedRegistration.map(Registration.needsInvite) == true || !invite.isEmpty
  }
  private var valid: Bool {
    model.canRun(.connecting) && !cleanOrigin.isEmpty && !cleanName.isEmpty
  }
  var body: some View {
    WalletSheet(
      "Connect project", subtitle: model.currentAccount?.label ?? "", icon: "link",
      closeDisabled: running,
      status: model.feedback?.status ?? .idle, dismissStatus: { model.feedback = nil },
      close: close
    ) {
      WalletField("Server") {
        TextField("Server", text: $origin, prompt: Text(verbatim: "https://…"))
          .autocorrectionDisabled()
          #if os(iOS)
            .textInputAutocapitalization(.never).keyboardType(.URL)
          #endif
      }
      WalletField("Project") {
        TextField("my-store", text: $name).autocorrectionDisabled()
          #if os(iOS)
            .textInputAutocapitalization(.never)
          #endif
      }
      VStack(alignment: .leading, spacing: 2) {
        ForEach(ProjectMode.allCases, id: \.self) { option in
          WalletOptionRow(
            option: WalletOption(
              value: option, title: option.title, subtitle: option.explanation),
            selected: mode == option
          ) { mode = option }
        }
      }
      .accessibilityElement(children: .contain)
      .accessibilityLabel("How payment addresses work")
      if needsInvite {
        WalletField("Invite code") {
          TextField("Invite code", text: $invite).autocorrectionDisabled()
            #if os(iOS)
              .textInputAutocapitalization(.never)
            #endif
        }
      }
    } footer: {
      WalletSheetActions(cancelDisabled: running, cancel: close) {
        WalletAction(title: "Connect", icon: "link", busy: running, busyTitle: "Connecting…") {
          connect()
        }
        .disabled(!valid).keyboardShortcut(.defaultAction)
      }
    }
    .walletModal(width: 520, busy: running)
    .onAppear {
      origin = model.state.settings.apiOrigin
      name = defaultName
      model.refusedRegistration = nil
    }
  }
  /// The account's name as a project name: lowercase letters, digits and dashes.
  private var defaultName: String {
    let slug = (model.currentAccount?.label ?? "").lowercased()
      .replacingOccurrences(of: "[^a-z0-9]+", with: "-", options: .regularExpression)
      .trimmingCharacters(in: CharacterSet(charactersIn: "-"))
    return slug.isEmpty
      ? "account-\(model.account)"
      : String(slug.prefix(63)).trimmingCharacters(in: CharacterSet(charactersIn: "-"))
  }
  private func connect() {
    guard valid else { return }
    model.run(
      .connect(
        ConnectRequest(
          origin: cleanOrigin, name: cleanName, slot: model.account, mode: mode,
          invite: cleanInvite.isEmpty ? nil : cleanInvite))
    ) { close() }
  }
}
