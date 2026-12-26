import SwiftUI

/// What stands in a project's way (blocked, not verified, a new fee) and its standing:
/// mode, next address, quota and the fee terms of each network.
struct ProjectStatus: View {
  @Environment(WalletModel.self) private var model
  let project: ProjectSummary
  let revoked: Bool
  @State private var termsShown = false
  private var busy: Bool { model.isRunning(.connection(project.id)) }
  private var canRun: Bool { model.canRun(.connection(project.id)) }

  var body: some View {
    VStack(alignment: .leading, spacing: 12) {
      if let blocked = project.blocked { blockedNote(blocked) }
      if !project.feeWarnings.isEmpty { feeWarnings }
      overview
    }
  }

  private func blockedNote(_ blocked: ProjectSummary.Blocked) -> some View {
    let pending = blocked.code == "not_verified"
    return WalletNote(
      (pending ? "Not verified yet. " : "This project can't be used. ") + blocked.reason,
      tone: pending ? .warning : .danger,
      icon: pending ? "clock.badge.questionmark" : "xmark.octagon.fill",
      action: project.connected && !revoked && canRun
        ? .init(title: "Check again", icon: "arrow.clockwise", busy: busy) {
          model.run(.refreshProject(project.id))
        } : nil)
  }

  private var feeWarnings: some View {
    VStack(alignment: .leading, spacing: 8) {
      ForEach(Array(project.feeWarnings.enumerated()), id: \.offset) { _, warning in
        WalletNote(
          "The server changed its fee on \(network(warning.chain)) from "
            + "\(FeeRate.text(warning.oldFeeBps)) to \(FeeRate.text(warning.feeBps)) "
            + "for addresses from number \(warning.fromIndex) on."
            + (warning.feeRecipient.map { " It goes to \($0)." } ?? ""),
          tone: .warning, icon: "percent")
      }
      WalletAction(title: "Acknowledge", icon: "checkmark", expand: false) {
        model.run(.acknowledgeFees(project.id))
      }
      .disabled(!canRun)
    }
  }

  private var overview: some View {
    WalletCard(padding: 0) {
      VStack(alignment: .leading, spacing: 0) {
        if let mode = project.mode {
          WalletDetailRow(label: "Mode", value: mode.title)
          Divider()
        }
        WalletDetailRow(label: "Next address number", value: "\(project.nextAddressIndex)")
        Divider()
        WalletDetailRow(label: "Paid addresses known", value: "\(project.known)")
        if let quota = project.quota {
          Divider()
          WalletDetailRow(
            label: "Unpaid addresses", value: "\(quota.unpaid) of \(quota.unpaidLimit) allowed")
        }
        if !project.terms.isEmpty {
          Divider()
          terms
        }
      }
      .padding(.horizontal, 14).padding(.vertical, 4)
    }
  }

  private var terms: some View {
    WalletDisclosure("Fee terms", expanded: $termsShown) {
      VStack(alignment: .leading, spacing: 8) {
        ForEach(Array(project.terms.enumerated()), id: \.offset) { _, term in
          VStack(alignment: .leading, spacing: 0) {
            WalletDetailRow(
              label: network(term.chain),
              value: "\(FeeRate.text(term.feeBps)) from address \(term.fromIndex)")
            if let recipient = term.feeRecipient, term.feeBps > 0 {
              PublicValue(label: "Fee recipient", value: recipient)
            }
          }
        }
      }
    }
  }

  private func network(_ chain: String) -> String {
    model.state.networkName(raw: chain)
  }
}
