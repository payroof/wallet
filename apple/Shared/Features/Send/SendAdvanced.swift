import SwiftUI

/// Everything that is not needed for a plain send: which addresses it draws on (with
/// the risk screening found and why), who pays the network fee, fee limits, the smallest
/// amount worth moving, how much is read and sent at once, and the user's own deny and
/// allow list. Each control edits the core's settings or its choices on the sources: the
/// core decides and checks everything.
struct SendAdvanced: View {
  @Environment(WalletModel.self) private var model
  let advanced: SendAdvancedModel
  let asset: WalletAsset
  @State private var listText = ""
  @State private var listKind = "deny"
  @State private var listNote = ""
  @State private var feeCap = ""
  @State private var budget = ""
  @State private var search = ""

  private var coin: WalletAsset? { model.state.nativeAsset(asset.chain) }

  var body: some View {
    VStack(alignment: .leading, spacing: 18) {
      if let message = advanced.message { WalletNote(message, tone: .warning) }
      sources
      if let settings = advanced.settings {
        // Every address pays for its own transfer of the coin.
        if !asset.isNative { gasPayers(settings) }
        fees(settings)
        minimum(settings)
        limits(settings)
      }
      screening
    }
    .padding(.top, 10)
  }

  // MARK: Sources

  private var sources: some View {
    VStack(alignment: .leading, spacing: 10) {
      WalletSectionHeader(
        "Addresses it draws on",
        detail: advanced.view.map { "\($0.summary.included) of \($0.summary.sources) in use" }
          ?? ""
      ) {
        Menu {
          Button("Use all shown") { advanced.chooseShown(true) }
          Button("Leave out all shown") { advanced.chooseShown(false) }
        } label: {
          Image(systemName: "checklist")
        }
        .accessibilityLabel("Choose several")
      }
      Text(
        "Largest balances go first, and only as many as the amount needs. Turn an address off to leave it out. Addresses screening flagged are left out unless you turn them on."
      )
      .font(.footnote).foregroundStyle(WalletTheme.muted)
      .fixedSize(horizontal: false, vertical: true)
      filters
      if advanced.loading {
        HStack(spacing: 10) {
          WalletSpinner(size: 16).foregroundStyle(WalletTheme.accent)
          Text("Reading your addresses…").foregroundStyle(WalletTheme.muted)
        }
      } else if advanced.view?.summary.sources == 0 {
        WalletEmptyState(
          icon: "tray", title: "Nothing to send",
          detail: "No address of this account holds \(asset.symbol).")
      } else {
        WalletCard(padding: 8) {
          VStack(spacing: 0) {
            ForEach(advanced.view?.rows ?? []) { row in
              SendSourceRow(row: row, asset: asset, advanced: advanced)
              if row.id != advanced.view?.rows.last?.id { Divider().padding(.leading, 40) }
            }
            if let view = advanced.view, view.matching > view.rows.count {
              Text(
                "Showing \(view.rows.count) of \(view.matching). Narrow the filters to see others."
              )
              .font(.footnote).foregroundStyle(WalletTheme.muted).padding(10)
            }
          }
        }
      }
    }
  }

  private var filters: some View {
    let filter = advanced.filter
    return VStack(alignment: .leading, spacing: 8) {
      WalletFlowLayout(spacing: 6) {
        WalletChip(
          option: WalletOption(value: "any", title: "Any risk"), selected: filter.risk == nil
        ) { update { $0.risk = nil } }
        ForEach(SendRisk.allCases, id: \.self) { risk in
          WalletChip(
            option: WalletOption(
              value: risk.rawValue, title: risk.title,
              badge: advanced.view?.summary.byRisk[risk.rawValue].map(String.init)),
            selected: filter.risk == risk
          ) { update { $0.risk = risk } }
        }
        WalletChip(
          option: WalletOption(value: "used", title: "In use only"),
          selected: filter.included == true
        ) { update { $0.included = $0.included == true ? nil : true } }
        WalletChip(
          option: WalletOption(value: "own", title: "My addresses"), selected: filter.own == true
        ) { update { $0.own = $0.own == true ? nil : true } }
      }
      WalletSearchField(prompt: "Search an address", text: $search)
        .onChange(of: search) { _, value in update { $0.search = value } }
    }
  }

  private func update(_ change: (inout SendFilter) -> Void) {
    var next = advanced.filter
    change(&next)
    advanced.apply(next)
  }

  // MARK: Who pays

  /// What can pay, and what was chosen but holds no coin any more, so it can be turned off.
  private func payerRows(_ chosen: [String]) -> [SendPayer] {
    advanced.payers
      + chosen.filter { path in !advanced.payers.contains { $0.path == path } }
      .map { SendPayer(path: $0, address: "", own: false, native: "0") }
  }

  private func gasPayers(_ settings: SendSettings) -> some View {
    let slot = model.currentAccount?.slot ?? 0
    let chosen = settings.payers(chain: asset.chain, slot: slot)
    return VStack(alignment: .leading, spacing: 8) {
      WalletEyebrow("Who pays the network fee")
      Text(
        chosen.isEmpty
          ? "Chosen for you: an address of yours that holds \(coin?.symbol ?? "the coin"), one a customer paid in it included. Pick addresses to decide yourself."
          : "Only the addresses you turned on pay, in the order you chose them."
      )
      .font(.footnote).foregroundStyle(WalletTheme.muted)
      .fixedSize(horizontal: false, vertical: true)
      ForEach(payerRows(chosen)) { payer in
        Toggle(
          isOn: Binding(
            get: { chosen.contains(payer.path) },
            set: { advanced.setPayer(payer.path, pays: $0, chain: asset.chain, slot: slot) })
        ) {
          VStack(alignment: .leading, spacing: 1) {
            Text(WalletText.addressName(payer.path)).font(.callout)
            Text(
              [
                payer.address.isEmpty ? nil : WalletText.short(payer.address),
                coin.map {
                  ExactAmount.short(payer.native, decimals: $0.decimals) + " " + $0.symbol
                },
              ].compactMap { $0 }.joined(separator: " · ")
            )
            .font(.caption).foregroundStyle(WalletTheme.muted)
          }
        }
        .accessibilityIdentifier("payer.\(payer.path)")
      }
      if payerRows(chosen).isEmpty, !advanced.loading {
        WalletNote(
          "No address of this account holds \(coin?.symbol ?? "the coin") on this network.",
          tone: .warning)
      }
      Toggle(
        "Pay the fee for addresses that hold none",
        isOn: Binding(
          get: { settings.gasHelp },
          set: { advanced.edit(["op": .text("set_gas_help"), "enabled": .flag($0)]) }))
      Text(
        "A token needs a little coin at its address to be sent. Wallet sends that coin from the paying address first, or signs a permission when the token allows it."
      )
      .font(.footnote).foregroundStyle(WalletTheme.muted)
      .fixedSize(horizontal: false, vertical: true)
    }
  }

  // MARK: Fees

  private func fees(_ settings: SendSettings) -> some View {
    VStack(alignment: .leading, spacing: 8) {
      WalletEyebrow("Fee limits")
      Stepper(
        "Skip an address when its fee would be over \(settings.maxFeePercent)% of it",
        value: Binding(
          get: { settings.maxFeePercent },
          set: { advanced.edit(["op": .text("limits"), "max_fee_percent": .number($0)]) }),
        in: 1...100, step: 5)
      WalletField("Highest fee per gas (gwei), empty for none") {
        TextField(
          settings.maxFeePerGas.map { ExactAmount.display($0, decimals: 9) } ?? "e.g. 30",
          text: $feeCap
        )
        .onSubmit { setFees() }
        #if os(iOS)
          .keyboardType(.decimalPad)
        #endif
      } accessory: {
        EmptyView()
      }
      WalletField(
        "Most to spend on fees in total, in \(coin?.symbol ?? "the coin"), empty for none"
      ) {
        TextField("e.g. 0.01", text: $budget).onSubmit { setFees() }
          #if os(iOS)
            .keyboardType(.decimalPad)
          #endif
      } accessory: {
        EmptyView()
      }
    }
  }

  /// Fee limits typed in gwei and in the coin, converted to exact wei by the core.
  private func setFees() {
    let cap =
      feeCap.isEmpty ? nil : try? ExactAmount.atomic(ExactAmount.userInput(feeCap), decimals: 9)
    let total =
      budget.isEmpty
      ? nil
      : coin.flatMap {
        try? ExactAmount.atomic(ExactAmount.userInput(budget), decimals: $0.decimals)
      }
    advanced.edit([
      "op": .text("fee_limits"), "max_fee_per_gas": cap.map { .text($0) } ?? .none,
      "max_total_fee": total.map { .text($0) } ?? .none,
    ])
  }

  // MARK: Minimum and limits

  private func minimum(_ settings: SendSettings) -> some View {
    VStack(alignment: .leading, spacing: 8) {
      WalletEyebrow("Smallest balance worth moving")
      Text("Addresses holding less than this are left alone. Empty: only the fee rule decides.")
        .font(.footnote).foregroundStyle(WalletTheme.muted)
      SendMinimumField(asset: asset, settings: settings, advanced: advanced)
    }
  }

  private func limits(_ settings: SendSettings) -> some View {
    VStack(alignment: .leading, spacing: 8) {
      WalletEyebrow("Looking and sending")
      Stepper(
        "Draw on at most \(settings.maxSources) payment addresses at a time",
        value: Binding(
          get: { settings.maxSources },
          set: { advanced.edit(["op": .text("limits"), "max_sources": .number($0)]) }),
        in: 50...1000, step: 50)
      Stepper(
        "Without an index, stop after \(settings.gapLimit) empty addresses in a row",
        value: Binding(
          get: { settings.gapLimit },
          set: { advanced.edit(["op": .text("limits"), "gap_limit": .number($0)]) }),
        in: 20...5000, step: 100)
      Stepper(
        "Read \(settings.scanBatch) addresses per request",
        value: Binding(
          get: { settings.scanBatch },
          set: { advanced.edit(["op": .text("limits"), "scan_batch": .number($0)]) }),
        in: 10...200, step: 10)
      Stepper(
        "Send \(settings.runBatch) transfers per round",
        value: Binding(
          get: { settings.runBatch },
          set: { advanced.edit(["op": .text("limits"), "run_batch": .number($0)]) }),
        in: 1...100, step: 5)
    }
  }

  // MARK: Screening list

  private var screening: some View {
    VStack(alignment: .leading, spacing: 8) {
      WalletEyebrow("Your deny and allow list")
      WalletNote(
        "There is no complete public blacklist. Wallet asks your own RPC node whether a payer or address is frozen by a stablecoin issuer (USDT, USDC) or listed by the sanctions oracle, where one exists, and applies this list. Anything else is not checked.",
        icon: "shield")
      WalletField("Addresses, one per line (or paste a list)", hint: "Optionally: address, note") {
        TextField("0x…", text: $listText, axis: .vertical).lineLimit(1...6).monospaced()
          .autocorrectionDisabled()
      } accessory: {
        EmptyView()
      }
      Picker("List", selection: $listKind) {
        Text("Deny").tag("deny")
        Text("Allow").tag("allow")
      }.pickerStyle(.segmented)
      WalletField("Note for these addresses") {
        TextField("Why", text: $listNote)
      } accessory: {
        EmptyView()
      }
      WalletAction(title: "Add to list", icon: "plus", secondary: true) {
        advanced.screening([
          "op": .text("import"), "text": .text(listText), "kind": .text(listKind),
          "note": .text(listNote),
        ])
        listText = ""
      }
      .disabled(listText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
      ForEach(advanced.entries.prefix(50)) { entry in
        HStack {
          WalletBadge(
            title: entry.kind.uppercased(), tone: entry.kind == "deny" ? .danger : .success)
          VStack(alignment: .leading) {
            Text(WalletText.short(entry.address)).font(.caption).monospaced()
            if !entry.note.isEmpty {
              Text(entry.note).font(.caption2).foregroundStyle(WalletTheme.muted)
            }
          }
          Spacer()
          Button("Remove") {
            advanced.screening(["op": .text("remove"), "address": .text(entry.address)])
          }.buttonStyle(.plain).font(.caption).foregroundStyle(WalletTheme.accent)
        }
      }
      if advanced.entries.count > 50 {
        Text("\(advanced.entries.count - 50) more in the list.").font(.caption)
          .foregroundStyle(WalletTheme.muted)
      }
    }
  }
}

/// One address: a switch, its balance, its risk and why, and a way back to what screening
/// decided once the user decided otherwise.
struct SendSourceRow: View {
  @Environment(WalletModel.self) private var model
  let row: SendSource
  let asset: WalletAsset
  let advanced: SendAdvancedModel

  var body: some View {
    HStack(alignment: .top, spacing: 10) {
      Toggle(isOn: Binding(get: { row.included }, set: { _ in advanced.toggle(row) })) {
        EmptyView()
      }
      .labelsHidden().toggleStyle(.switch).controlSize(.small)
      .disabled(!row.overridable)
      .accessibilityLabel("Send from \(WalletText.short(row.address))")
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
          Button("Back to automatic") { advanced.reset(row) }
            .buttonStyle(.plain).font(.caption).foregroundStyle(WalletTheme.accent)
        }
      }
      Spacer(minLength: 0)
    }
    .padding(.horizontal, 8).padding(.vertical, 8)
    .opacity(row.included ? 1 : 0.7)
  }
}

/// The smallest balance of the asset worth moving.
private struct SendMinimumField: View {
  let asset: WalletAsset
  let settings: SendSettings
  let advanced: SendAdvancedModel
  @State private var text = ""
  var body: some View {
    WalletField(asset.symbol, hint: settings.minAmounts[asset.id] == nil ? "None" : "") {
      TextField(
        settings.minAmounts[asset.id].map { ExactAmount.display($0, decimals: asset.decimals) }
          ?? "None", text: $text
      )
      .onSubmit {
        let typed = ExactAmount.userInput(text)
        let atomic = typed.isEmpty ? nil : try? ExactAmount.atomic(typed, decimals: asset.decimals)
        advanced.edit([
          "op": .text("set_minimum"), "asset": .text(asset.id.description),
          "amount": atomic.map { .text($0) } ?? .none,
        ])
      }
      #if os(iOS)
        .keyboardType(.decimalPad)
      #endif
    } accessory: {
      EmptyView()
    }
  }
}
