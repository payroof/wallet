import SwiftUI

/// What a plain send never needs, in a sheet of its own: the addresses it draws on, who pays
/// the network fee, limits, screening, and how much is read and sent at once. Every section is
/// folded and says what is chosen now, so the sheet reads as a summary; explanations wait
/// behind an "i". Each control edits the core's settings or its choices on the sources: the
/// core decides and checks everything.
struct SendOptions: View {
  @Environment(WalletModel.self) private var model
  let options: SendOptionsModel
  let asset: WalletAsset
  let close: () -> Void
  @State private var open: Section?
  private enum Section { case addresses, payer, limits, screening, pace }

  private var coin: WalletAsset? { model.state.nativeAsset(asset.chain) }
  private var coinName: String { coin?.symbol ?? "the coin" }
  private var slot: UInt32 { model.currentAccount?.slot ?? 0 }

  var body: some View {
    WalletSheet(
      "Send options", subtitle: "\(asset.symbol) on \(model.state.networkName(asset.chain))",
      icon: "slider.horizontal.3", close: close
    ) {
      if let message = options.message { WalletNote(message, tone: .warning) }
      section(.addresses, "Addresses", addressesSummary) {
        SendAddresses(options: options, asset: asset)
      }
      if let settings = options.settings {
        // Every address pays for its own transfer of the coin.
        if !asset.isNative {
          section(.payer, "Network fee", payerSummary(settings)) { payer(settings) }
        }
        section(.limits, "Limits", limitsSummary(settings)) { limits(settings) }
        section(.screening, "Screening", screeningSummary) { SendScreening(options: options) }
        section(.pace, "Large accounts", "Up to \(settings.maxSources) addresses at a time") {
          pace(settings)
        }
      }
    } footer: {
      WalletSheetActions(
        cancelTitle: "Reset", cancelIcon: "arrow.counterclockwise",
        cancelDisabled: options.settings == nil, cancel: options.restore
      ) {
        WalletAction(title: "Done", icon: "checkmark", action: close)
          .keyboardShortcut(.defaultAction)
      }
    }
    .walletModal(width: 560)
  }

  /// One section is open at a time.
  private func section(
    _ section: Section, _ title: String, _ summary: String,
    @ViewBuilder content: () -> some View
  ) -> some View {
    WalletCard(padding: 12) {
      WalletDisclosure(
        title, detail: summary,
        expanded: Binding(get: { open == section }, set: { open = $0 ? section : nil }),
        content: content)
    }
  }

  // MARK: Summaries

  private var addressesSummary: String {
    guard let summary = options.view?.summary, !options.loading else { return "Reading…" }
    if summary.sources == 0 { return "None holds \(asset.symbol)" }
    return "\(summary.included) of \(summary.sources) in use"
  }
  private func payerSummary(_ settings: SendSettings) -> String {
    let chosen = settings.payers(chain: asset.chain, slot: slot)
    return switch chosen.count {
    case 0: "Paid by the address with the most \(coinName)"
    case 1: "Paid by \(WalletText.addressName(chosen[0]))"
    default: "Paid by \(chosen.count) addresses"
    }
  }
  private func limitsSummary(_ settings: SendSettings) -> String {
    var parts = ["Fee up to \(settings.maxFeePercent)% of a balance"]
    if let cap = settings.maxFeePerGas {
      parts.append("\(ExactAmount.display(cap, decimals: 9)) gwei")
    }
    if let total = settings.maxTotalFee, let coin {
      parts.append("\(ExactAmount.short(total, decimals: coin.decimals)) \(coin.symbol)")
    }
    return parts.joined(separator: " · ")
  }
  private var screeningSummary: String {
    switch options.entries.count {
    case 0: "On"
    case 1: "On · 1 address in your list"
    default: "On · \(options.entries.count) addresses in your list"
    }
  }

  // MARK: Who pays

  /// What can pay, and what was chosen but holds no coin any more, so it can be turned off.
  private func payers(_ chosen: [String]) -> [SendPayer] {
    options.payers
      + chosen.filter { path in !options.payers.contains { $0.path == path } }
      .map { SendPayer(path: $0, address: "", own: false, native: "0") }
  }

  @ViewBuilder private func payer(_ settings: SendSettings) -> some View {
    let chosen = settings.payers(chain: asset.chain, slot: slot)
    VStack(alignment: .leading, spacing: 10) {
      caption(
        chosen.isEmpty ? "Chosen for you. Turn on addresses to decide." : "In the order you chose.",
        info: WalletInfo(
          "Who pays",
          "A token needs some \(coinName) at its address to be sent. Any address of yours that holds \(coinName) can pay for the others, one that a customer paid included."
        ))
      if options.loading {
        reading
      } else if payers(chosen).isEmpty {
        WalletNote("No address holds \(coinName) on this network.", tone: .warning)
      }
      ForEach(payers(chosen)) { payer in
        Toggle(
          isOn: Binding(
            get: { chosen.contains(payer.path) },
            set: { options.setPayer(payer.path, pays: $0, chain: asset.chain, slot: slot) })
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
          .frame(maxWidth: .infinity, alignment: .leading)
        }
        .toggleStyle(.switch)
        .accessibilityIdentifier("payer.\(payer.path)")
      }
      Divider()
      HStack(spacing: 2) {
        Toggle(
          isOn: Binding(
            get: { settings.gasHelp },
            set: { options.edit(["op": .text("set_gas_help"), "enabled": .flag($0)]) })
        ) {
          Text("Pay for addresses without \(coinName)").font(.callout)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .toggleStyle(.switch)
        WalletInfo(
          "Addresses without \(coinName)",
          "The paying address sends them the coin first, or the wallet signs a permission when the token allows it. Off: only addresses that hold \(coinName) send."
        )
      }
    }
  }

  // MARK: Limits

  private func limits(_ settings: SendSettings) -> some View {
    VStack(alignment: .leading, spacing: 14) {
      stepper(
        "Largest fee", "\(settings.maxFeePercent)%", settings.maxFeePercent, in: 1...100, step: 5,
        info: WalletInfo(
          "Largest fee",
          "An address stays out when moving its balance would cost more than this share of it."
        )
      ) { options.edit(["op": .text("limits"), "max_fee_percent": .number($0)]) }
      SendLimitField(
        label: "Smallest balance to move", unit: asset.symbol, decimals: asset.decimals,
        value: settings.minAmounts[asset.id]
      ) {
        options.edit([
          "op": .text("set_minimum"), "asset": .text(asset.id.description),
          "amount": $0.map { .text($0) } ?? .none,
        ])
      }
      SendLimitField(
        label: "Highest fee per gas", unit: "gwei", decimals: 9, value: settings.maxFeePerGas
      ) { options.setFeeLimits(perGas: $0, total: options.settings?.maxTotalFee) }
      if let coin {
        SendLimitField(
          label: "Most to spend on fees", unit: coin.symbol, decimals: coin.decimals,
          value: settings.maxTotalFee
        ) { options.setFeeLimits(perGas: options.settings?.maxFeePerGas, total: $0) }
      }
    }
  }

  // MARK: Large accounts

  private func pace(_ settings: SendSettings) -> some View {
    VStack(alignment: .leading, spacing: 14) {
      stepper(
        "Addresses per send", "\(settings.maxSources)", settings.maxSources, in: 50...1000,
        step: 50,
        info: WalletInfo(
          "Addresses per send", "When more hold money, send again afterwards for the rest.")
      ) { options.edit(["op": .text("limits"), "max_sources": .number($0)]) }
      stepper(
        "Transfers at once", "\(settings.runBatch)", settings.runBatch, in: 1...100, step: 5,
        info: WalletInfo("Transfers at once", "How many go out before the next are signed.")
      ) { options.edit(["op": .text("limits"), "run_batch": .number($0)]) }
      stepper(
        "Addresses per request", "\(settings.scanBatch)", settings.scanBatch, in: 10...200,
        step: 10,
        info: WalletInfo(
          "Addresses per request", "Lower it when a network's node refuses requests.")
      ) { options.edit(["op": .text("limits"), "scan_batch": .number($0)]) }
      stepper(
        "Stop after empty", "\(settings.gapLimit)", settings.gapLimit, in: 20...5000, step: 100,
        info: WalletInfo(
          "Stop after empty",
          "Without a project, payment addresses are read in order until this many in a row are empty."
        )
      ) { options.edit(["op": .text("limits"), "gap_limit": .number($0)]) }
    }
  }

  // MARK: Parts

  private var reading: some View {
    HStack(spacing: 10) {
      WalletSpinner(size: 16).foregroundStyle(WalletTheme.accent)
      Text("Reading your addresses…").font(.callout).foregroundStyle(WalletTheme.muted)
    }
  }

  private func caption(_ text: String, info: WalletInfo) -> some View {
    HStack(spacing: 2) {
      Text(text).font(.footnote).foregroundStyle(WalletTheme.muted)
      info
    }
  }

  private func stepper(
    _ title: String, _ shown: String, _ value: Int, in range: ClosedRange<Int>, step: Int,
    info: WalletInfo, set: @escaping (Int) -> Void
  ) -> some View {
    HStack(spacing: 2) {
      Text(title).font(.callout)
      info
      Spacer(minLength: 8)
      Stepper(value: Binding(get: { value }, set: set), in: range, step: step) {
        Text(shown).font(.callout.weight(.semibold)).monospacedDigit()
          .foregroundStyle(WalletTheme.accent)
      }
      .fixedSize().accessibilityLabel(title).accessibilityValue(shown)
    }
  }
}

/// The addresses a send draws on. Filters and search appear once there are many.
private struct SendAddresses: View {
  let options: SendOptionsModel
  let asset: WalletAsset
  @State private var search = ""
  private var sources: Int { options.view?.summary.sources ?? 0 }
  private var many: Bool { sources > 8 }

  var body: some View {
    VStack(alignment: .leading, spacing: 10) {
      HStack(spacing: 2) {
        Text("Largest first, only as many as needed.").font(.footnote)
          .foregroundStyle(WalletTheme.muted)
        WalletInfo(
          "Addresses",
          "Turn an address off to leave it out. One that screening flagged stays out unless you turn it on."
        )
        Spacer(minLength: 8)
        if sources > 1 { menu }
      }
      if many {
        WalletSearchField(prompt: "Search \(sources) addresses", text: $search)
          .onChange(of: search) { _, value in update { $0.search = value } }
      }
      if options.loading {
        HStack(spacing: 10) {
          WalletSpinner(size: 16).foregroundStyle(WalletTheme.accent)
          Text("Reading your addresses…").font(.callout).foregroundStyle(WalletTheme.muted)
        }
      } else if let view = options.view {
        if view.rows.isEmpty {
          Text(
            view.summary.sources == 0
              ? "No address of this account holds \(asset.symbol)."
              : "No address matches the filter."
          )
          .font(.callout).foregroundStyle(WalletTheme.muted)
        }
        VStack(spacing: 0) {
          ForEach(view.rows) { row in
            SendSourceRow(row: row, asset: asset, options: options)
            if row.id != view.rows.last?.id { Divider().padding(.leading, 40) }
          }
        }
        if view.matching > view.rows.count {
          Text("\(view.rows.count) of \(view.matching) shown").font(.footnote)
            .foregroundStyle(WalletTheme.muted)
        }
      }
    }
  }

  /// What to show, and what to do with everything shown.
  private var menu: some View {
    let filter = options.filter
    let on = filter.risk != nil || filter.included == true || filter.own == true
    return Menu {
      Picker(
        "Risk", selection: Binding(get: { filter.risk }, set: { risk in update { $0.risk = risk } })
      ) {
        Text("Any risk").tag(SendRisk?.none)
        ForEach(SendRisk.allCases, id: \.self) { risk in
          let count = options.view?.summary.byRisk[risk.rawValue] ?? 0
          Text("\(risk.title) (\(count))").tag(SendRisk?.some(risk))
        }
      }
      Toggle(
        "In use only",
        isOn: Binding(
          get: { filter.included == true }, set: { on in update { $0.included = on ? true : nil } }
        ))
      Toggle(
        "My own addresses only",
        isOn: Binding(
          get: { filter.own == true }, set: { on in update { $0.own = on ? true : nil } }))
      Divider()
      Button("Use all shown", systemImage: "checkmark.circle") { options.chooseShown(true) }
      Button("Leave out all shown", systemImage: "minus.circle") { options.chooseShown(false) }
    } label: {
      Image(
        systemName: on
          ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease.circle"
      )
      .font(.body).frame(width: 32, height: 32).contentShape(Rectangle())
    }
    .menuIndicator(.hidden).buttonStyle(.plain).foregroundStyle(WalletTheme.accent)
    .accessibilityLabel("Filter and choose several")
  }

  private func update(_ change: (inout SendFilter) -> Void) {
    var next = options.filter
    change(&next)
    options.apply(next)
  }
}

/// The user's own deny and allow list. The form to add to it stays folded.
private struct SendScreening: View {
  let options: SendOptionsModel
  @State private var adding = false
  @State private var text = ""
  @State private var kind = "deny"
  @State private var note = ""

  var body: some View {
    VStack(alignment: .leading, spacing: 10) {
      HStack(spacing: 2) {
        Text("Issuer freezes, sanctions and your list.").font(.footnote)
          .foregroundStyle(WalletTheme.muted)
        WalletInfo(
          "What is checked",
          "Your own node is asked whether a payer or address is frozen by the issuer of USDT or USDC, or listed by the sanctions oracle where one exists. There is no complete public blacklist: anything else is not checked."
        )
      }
      ForEach(options.entries.prefix(50)) { entry in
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
          WalletIconButton(title: "Remove", icon: "minus.circle") {
            options.screening(["op": .text("remove"), "address": .text(entry.address)])
          }
        }
      }
      if options.entries.count > 50 {
        Text("\(options.entries.count - 50) more in the list").font(.caption)
          .foregroundStyle(WalletTheme.muted)
      }
      if adding {
        Picker("List", selection: $kind) {
          Text("Deny").tag("deny")
          Text("Allow").tag("allow")
        }
        .pickerStyle(.segmented).labelsHidden()
        WalletField("Addresses, one per line") {
          TextField("0x…", text: $text, axis: .vertical).lineLimit(1...6).monospaced()
            .autocorrectionDisabled()
            #if os(iOS)
              .textInputAutocapitalization(.never)
            #endif
        }
        WalletField("Note") { TextField("Optional", text: $note) }
        WalletAction(title: "Add to list", icon: "plus") {
          options.screening([
            "op": .text("import"), "text": .text(text), "kind": .text(kind), "note": .text(note),
          ])
          text = ""
          note = ""
          adding = false
        }
        .disabled(text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
      } else {
        WalletAction(title: "Add addresses", icon: "plus", secondary: true) { adding = true }
      }
    }
  }
}

/// An optional limit: an amount in a unit, empty for none. It is kept a moment after typing
/// ends (a number pad has no Return), and when the field goes.
private struct SendLimitField: View {
  let label: String
  let unit: String
  let decimals: Int
  /// Smallest units. Nil without a limit.
  let value: String?
  let set: (String?) -> Void
  @State private var text = ""

  /// What is typed, in smallest units. Nil when it is no amount.
  private var typed: String?? {
    let clean = ExactAmount.userInput(text)
    if clean.isEmpty { return .some(nil) }
    return (try? ExactAmount.atomic(clean, decimals: decimals)).map { .some($0) }
  }
  private func keep() {
    if let typed, typed != value { set(typed) }
  }

  var body: some View {
    WalletField(label, error: typed == nil ? "Not an amount" : nil) {
      HStack(spacing: 8) {
        TextField("None", text: $text).onSubmit(keep)
          #if os(iOS)
            .keyboardType(.decimalPad)
          #endif
        Text(unit).foregroundStyle(WalletTheme.muted)
      }
    }
    .onChange(of: value, initial: true) { _, value in
      guard typed != .some(value) || text.isEmpty else { return }
      text = value.map { ExactAmount.display($0, decimals: decimals) } ?? ""
    }
    .task(id: text) {
      guard (try? await Task.sleep(for: .milliseconds(600))) != nil else { return }
      keep()
    }
    .onDisappear(perform: keep)
  }
}
