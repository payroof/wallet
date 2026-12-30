import SwiftUI

/// The whole flow of a send, step by step: what each transaction does, from which address
/// to which, how much, its gas, whether the chain already simulated it, and (once signed)
/// its nonce. Before the send is confirmed a step can be changed where that is safe: its
/// gas limit, and who pays for it. The addresses left out and why come last.
struct SendDetails: View {
  @Environment(WalletModel.self) private var model
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  let plan: SendPlan
  /// The plan is still being reviewed: steps may be edited.
  let editable: Bool
  @State private var open: Int?
  @State private var gas = ""

  var body: some View {
    VStack(alignment: .leading, spacing: 0) {
      ForEach(Array(plan.steps.enumerated()), id: \.offset) { index, step in
        row(index, step)
        if index < plan.steps.count - 1 { Divider() }
      }
      if !plan.skipped.isEmpty { skipped }
    }
  }

  private func row(_ index: Int, _ step: PlanStep) -> some View {
    VStack(alignment: .leading, spacing: 4) {
      Button {
        guard editable else { return }
        gas = step.gasLimit
        open = open == index ? nil : index
      } label: {
        HStack(alignment: .top, spacing: 10) {
          Text("\(index + 1)").font(.caption.weight(.semibold)).monospacedDigit()
            .foregroundStyle(WalletTheme.muted).frame(width: 22, alignment: .trailing)
          Image(systemName: Self.icon(step.kind)).font(.callout)
            .foregroundStyle(WalletTheme.accent).frame(width: 22).accessibilityHidden(true)
          VStack(alignment: .leading, spacing: 2) {
            Text(Self.title(step.kind)).font(.callout.weight(.medium))
            Text(route(index, step)).font(.caption).foregroundStyle(WalletTheme.muted)
              .fixedSize(horizontal: false, vertical: true)
            Text(facts(index, step)).font(.caption).foregroundStyle(WalletTheme.muted)
              .fixedSize(horizontal: false, vertical: true)
          }
          Spacer(minLength: 8)
          status(index)
        }
        .padding(.vertical, 8).contentShape(Rectangle())
      }
      .buttonStyle(.plain)
      .accessibilityHint(editable ? "Edit this step" : "")
      if open == index && editable { editor(index, step) }
    }
  }

  /// From whom to whom, in the words of this wallet.
  private func route(_ index: Int, _ step: PlanStep) -> String {
    switch step.kind {
    case .topUp:
      let target = plan.steps.first { $0.after.contains(index) }?.ownerPath
      return "\(WalletText.addressName(step.payerPath)) sends fee coin to "
        + (target.map(WalletText.addressName) ?? WalletText.short(step.to))
    case .permit:
      return
        "\(WalletText.addressName(step.ownerPath)) allows \(WalletText.addressName(step.payerPath)) to move it"
    case .sweep:
      return "Deposit contracts → \(WalletText.short(plan.recipient)) · \(amountText(step.amount))"
    default:
      return
        "\(WalletText.addressName(step.ownerPath)) → \(WalletText.short(plan.recipient)) · \(amountText(step.amount))"
    }
  }

  private func facts(_ index: Int, _ step: PlanStep) -> String {
    var parts = [
      "gas \(ExactAmount.short(step.gasLimit, decimals: 0))",
      "up to \(model.state.feeAmount(step.maximumFee, chain: plan.network))",
    ]
    parts.append(step.simulated ? "checked by the network" : "checked right before signing")
    if step.sponsored { parts.append("paid by \(WalletText.addressName(step.payerPath))") }
    let state = state(at: index)
    if let nonce = state?.nonce { parts.append("nonce \(nonce)") }
    if let reason = state?.reason { parts.append(reason.text) }
    if !step.after.isEmpty {
      parts.append("after step \(step.after.map { String($0 + 1) }.joined(separator: ", "))")
    }
    return parts.joined(separator: " · ")
  }

  private func state(at index: Int) -> SendStepState? {
    guard let steps = model.progress?.steps, steps.indices.contains(index) else { return nil }
    return steps[index]
  }

  private func amountText(_ atomic: String) -> String {
    guard let asset = model.state.planAsset, asset.id == plan.asset else { return atomic }
    return ExactAmount.rounded(atomic, decimals: asset.decimals) + " " + asset.symbol
  }

  @ViewBuilder private func status(_ index: Int) -> some View {
    if let progress = model.progress, progress.steps.indices.contains(index) {
      switch progress.steps[index].state {
      case .confirmed:
        Image(systemName: "checkmark.circle.fill").foregroundStyle(WalletTheme.success)
          .accessibilityLabel("Confirmed")
      case .sent:
        Image(systemName: "paperplane.fill").foregroundStyle(WalletTheme.accent)
          .accessibilityLabel("Sent")
      case .failed, .skipped:
        Image(systemName: "xmark.circle.fill").foregroundStyle(WalletTheme.danger)
          .accessibilityLabel("Not sent")
      case .waiting:
        Image(systemName: "clock").foregroundStyle(WalletTheme.muted)
          .accessibilityLabel("Waiting")
      }
    }
  }

  private func editor(_ index: Int, _ step: PlanStep) -> some View {
    VStack(alignment: .leading, spacing: 10) {
      WalletField("Gas limit") {
        TextField("e.g. 65000", text: $gas)
          #if os(iOS)
            .keyboardType(.numberPad)
          #endif
      } accessory: {
        EmptyView()
      }
      if step.sponsored || step.kind == .topUp {
        Menu {
          ForEach(model.currentAccount?.orderedPaths ?? [], id: \.self) { path in
            Button(WalletText.addressName(path)) {
              model.run(.editStep(index, nil, path))
            }
          }
        } label: {
          Label("Paid by \(WalletText.addressName(step.payerPath))", systemImage: "fuelpump")
            .font(.callout)
        }
      }
      WalletAction(title: "Apply", icon: "checkmark", secondary: true) {
        if let limit = UInt32(gas.trimmingCharacters(in: .whitespaces)) {
          model.run(.editStep(index, limit, nil))
        }
      }
      .disabled(UInt32(gas.trimmingCharacters(in: .whitespaces)) == nil)
      Text(
        "A gas limit the network finds too low only fails this step: it is checked again before it is signed."
      )
      .font(.caption).foregroundStyle(WalletTheme.muted)
      .fixedSize(horizontal: false, vertical: true)
    }
    .padding(.leading, 54).padding(.bottom, 10)
  }

  private var skipped: some View {
    VStack(alignment: .leading, spacing: 4) {
      Divider()
      WalletEyebrow("Left out")
        .padding(.top, 8)
      ForEach(Array(plan.skipped.prefix(20).enumerated()), id: \.offset) { _, item in
        WalletDetailRow(
          label: WalletText.addressName(item.path) + " · " + WalletText.short(item.address),
          value: item.text)
      }
      if plan.skipped.count > 20 {
        Text("\(plan.skipped.count - 20) more left out.").font(.caption)
          .foregroundStyle(WalletTheme.muted)
      }
    }
  }

  nonisolated static func title(_ kind: PlanStepKind) -> String {
    switch kind {
    case .transfer, .transferFrom: "Send"
    case .topUp: "Add coin for the fee"
    case .authorization: "Send with a signed permission"
    case .permit: "Permission to send"
    case .sweep: "Collect"
    }
  }
  nonisolated static func icon(_ kind: PlanStepKind) -> String {
    switch kind {
    case .transfer, .transferFrom: "arrow.up.right"
    case .topUp: "fuelpump"
    case .authorization: "signature"
    case .permit: "checkmark.seal"
    case .sweep: "tray.and.arrow.down"
    }
  }
}
