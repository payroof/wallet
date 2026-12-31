import Foundation

/// Sending: opening a send session on the core, planning, the sources and the user's
/// choices on them, carrying a confirmed plan out in rounds, and picking an interrupted
/// send up again. The core decides which of the account's addresses fund a send and who
/// pays the gas. This only asks, shows and carries out. Every request runs in the
/// background.
extension WalletWorker {
  /// How the core keeps a run safe to resume: it hands the state here before anything is
  /// broadcast, and this keeps it in the wallet's own storage.
  final class JournalFile: SendJournal, @unchecked Sendable {
    private let storage: VaultStorage
    init(storage: VaultStorage) { self.storage = storage }
    func record(stateJson: String) -> Bool {
      (try? storage.write(WalletWorker.journalName, stateJson)) != nil
    }
  }
  static let journalName = "send-run.json"

  /// What a session is open for: the core keeps the sources it read for exactly this.
  struct SendKey: Equatable {
    var slot: UInt32
    var asset: AssetID
    var endpoint: String
  }

  private struct OpenRequest: Encodable {
    struct Prices: Encodable {
      var coin: String
      var asset: String
    }
    var chain: ChainID
    var asset: AssetID
    var decimals: Int
    var slot: UInt32
    var prices: Prices?
  }

  private struct PlanRequest: Encodable {
    var to: String
    var amount: String?
    var all: Bool
    var prefer: String?
  }

  /// Opens the core's session for this send unless it is open already. Anything the user
  /// chose on the sources lasts as long as the session.
  private func openSend(slot: UInt32, assetID: AssetID, endpoint: String) async throws
    -> WalletAsset
  {
    let wallet = try unlockedWallet()
    guard let asset = snapshot.assets.first(where: { $0.id == assetID }),
      let network = snapshot.networks.first(where: { $0.id == asset.chain }),
      snapshot.projects.contains(where: { $0.slot == slot })
    else { throw CocoaError(.coderInvalidValue) }
    let key = SendKey(slot: slot, asset: asset.id, endpoint: endpoint)
    if sendKey == key { return asset }
    // Look for who paid the payment addresses before screening them.
    await checkPayers(slot: slot, asset: asset, endpoint: endpoint)
    let coin = snapshot.nativeAsset(asset.chain).flatMap { snapshot.settings.prices[$0.id]?.usd }
    let price = snapshot.settings.prices[asset.id]?.usd
    let request = try encode(
      OpenRequest(
        chain: asset.chain, asset: asset.id, decimals: asset.decimals, slot: slot,
        prices: coin.flatMap { coin in price.map { .init(coin: coin, asset: $0) } }))
    let legacy = network.transactionMode.isLegacy
    sendKey = nil
    _ = try await background {
      try wallet.sendOpen(endpoint: endpoint, requestJson: request, legacy: legacy)
    }
    sendKey = key
    return asset
  }

  /// Opens the session on the endpoint selected and shown and does `work` with it. When that
  /// endpoint does not answer now, or fails (a public one that limits the rate does), the next
  /// one that serves the network takes over: the answer says which was used.
  private func withSend<T: Sendable>(
    slot: UInt32, assetID: AssetID, endpoint: String,
    _ work: @escaping @Sendable (Wallet) throws -> T
  ) async throws -> (T, WalletAsset, endpoint: String) {
    let wallet = try unlockedWallet()
    // Never start from an endpoint other than the one currently selected and shown.
    guard snapshot.endpoint(for: assetID.chain) == endpoint else {
      throw WalletUserError(
        "The \(snapshot.networkName(assetID.chain)) endpoint changed. Check the details and review the transfer again."
      )
    }
    var failure: (any Error)?
    for url in candidates(assetID.chain) where await verify(chain: assetID.chain, url: url) {
      do {
        let asset = try await openSend(slot: slot, assetID: assetID, endpoint: url)
        return (try await background { try work(wallet) }, asset, url)
      } catch {
        if error is WalletUserError || error is CancellationError { throw error }
        failure = failure ?? error
      }
    }
    throw failure
      ?? WalletUserError(
        "No endpoint of \(snapshot.networkName(assetID.chain)) answers now. Try again shortly, or add one in Networks & tokens."
      )
  }

  /// A few bounded parts of the payer search of the account's payment addresses. What is
  /// left stays "Not checked".
  private func checkPayers(slot: UInt32, asset: WalletAsset, endpoint: String) async {
    struct Request: Encodable {
      var chain: ChainID
      var endpoint: String
      var asset: AssetID
    }
    struct Scan: Decodable { var finished: Bool }
    guard let wallet, let project = snapshot.project(slot: slot), project.mode == .bip32,
      project.known > 0,
      let request = try? encode(Request(chain: asset.chain, endpoint: endpoint, asset: asset.id))
    else { return }
    for _ in 0..<5 {
      let json = try? await background {
        try wallet.payersStep(origin: project.origin, id: project.projectID, requestJson: request)
      }
      guard let json, (try? decode(Scan.self, json))?.finished == false else { break }
    }
    try? savePayments()
  }

  private func planJSON(
    recipient: String, amount: SendAmount, prefer: String?
  ) throws -> String {
    let exact: String? = if case .atomic(let units) = amount { units } else { nil }
    return try SendCoding.encode(
      PlanRequest(to: recipient, amount: exact, all: amount == .everything, prefer: prefer))
  }

  /// A plain sentence for a problem, with the amount that can be sent when there is one.
  private func userError(_ problem: SendProblem, asset: WalletAsset, slot: UInt32)
    -> WalletUserError
  {
    var limit: SendLimit?
    if case .insufficientFunds(let held, _, _) = problem, AtomicText.compare(held, "0") == 1 {
      limit = SendLimit(slot: slot, asset: asset.id, atomic: held)
    }
    return WalletUserError(
      problem.message(asset: asset, native: snapshot.nativeAsset(asset.chain)), limit: limit)
  }

  /// The most the account can send of an asset, as Review would plan it: the core reads
  /// the account's addresses and, for a network's coin, the fee of each transfer. The
  /// recipient may still be empty. Nothing is kept for review.
  func sendMaximum(
    slot: UInt32, assetID: AssetID, recipient: String, endpoint: String, prefer: String?
  ) async throws -> Outcome {
    let wallet = try unlockedWallet()
    let request = try planJSON(recipient: recipient, amount: .everything, prefer: prefer)
    let (json, asset, _) = try await withSend(slot: slot, assetID: assetID, endpoint: endpoint) {
      try $0.sendPlan(requestJson: request)
    }
    switch try decode(SendPlanResponse.self, json) {
    case .problem(let problem): throw userError(problem, asset: asset, slot: slot)
    case .plan(let plan, let more, _):
      _ = try? wallet.sendConfirm(allow: false)
      return Outcome(
        maximum: SendLimit(slot: slot, asset: asset.id, atomic: plan.amount, more: more))
    }
  }

  /// Plans a send from the account for review: an exact amount, or everything. Nothing is
  /// signed: the core keeps the plan until the user confirms
  /// or cancels it.
  func plan(
    slot: UInt32, assetID: AssetID, recipient: String, amount: SendAmount, endpoint: String,
    prefer: String?
  ) async throws -> Outcome {
    clearPlan()
    let request = try planJSON(recipient: recipient, amount: amount, prefer: prefer)
    // Execution and receipts use the endpoint that planned, which the review shows.
    let (json, asset, used) = try await withSend(
      slot: slot, assetID: assetID, endpoint: endpoint
    ) { try $0.sendPlan(requestJson: request) }
    switch try decode(SendPlanResponse.self, json) {
    case .problem(let problem): throw userError(problem, asset: asset, slot: slot)
    case .plan(let plan, let more, let payerUnchecked):
      snapshot.plan = plan
      snapshot.planPayerUnchecked = payerUnchecked
      snapshot.planMore = more
      snapshot.planEndpoint = used
      snapshot.planAsset = asset
      planSlot = slot
      return Outcome()
    }
  }
  func firstReachable(_ urls: ArraySlice<String>, chain: ChainID) async -> String? {
    for url in urls where await verify(chain: chain, url: url) { return url }
    return nil
  }

  /// The user's decision on the reviewed plan: `false` drops it, `true` lets it be signed
  /// (round by round, `sendRound`).
  func confirmPlan(allow: Bool) throws -> Outcome {
    guard allow else {
      clearPlan()
      _ = try? wallet?.sendConfirm(allow: false)
      return Outcome()
    }
    guard snapshot.plan != nil else { throw CocoaError(.coderInvalidValue) }
    try unlockedWallet().sendConfirm(allow: true)
    return Outcome()
  }

  /// One round of the confirmed plan: the core signs the transfers that are ready, keeps
  /// its state in the journal, sends them and follows the receipts. A failure leaves the
  /// plan and the journal in place, so the same call tries again.
  func sendRound() async throws -> Outcome {
    let wallet = try unlockedWallet()
    guard let storage, let plan = snapshot.plan, let asset = snapshot.planAsset,
      let endpoint = snapshot.planEndpoint
    else { throw CocoaError(.coderInvalidValue) }
    let journal = JournalFile(storage: storage)
    let run: SendRun
    do {
      let json = try await background { try wallet.sendRound(journal: journal) }
      run = try SendCoding.decode(SendRun.self, json)
    } catch {
      if error is WalletUserError { throw error }
      throw WalletUserError(
        "The send stopped. What already went out is on its way, nothing was sent twice. Check your connection and continue."
      )
    }
    record(run, plan: plan, asset: asset, endpoint: endpoint)
    if run.finished {
      try? storage.remove(Self.journalName)
      clearPlan()
      _ = try? wallet.sendConfirm(allow: false)
    }
    try save()
    return Outcome(run: run)
  }

  /// Notes every transaction the core has sent, once, in Activity.
  private func record(_ run: SendRun, plan: SendPlan, asset: WalletAsset, endpoint: String) {
    let slot = planSlot
    for (index, state) in run.steps.enumerated() where plan.steps.indices.contains(index) {
      guard let hash = state.hash else { continue }
      let status = state.state.transferStatus
      let step = plan.steps[index]
      if let at = snapshot.settings.transfers.firstIndex(where: { $0.id == hash }) {
        snapshot.settings.transfers[at].status = status
        continue
      }
      let moved = step.kind == .topUp ? (snapshot.nativeAsset(plan.network) ?? asset) : asset
      snapshot.settings.transfers.insert(
        LocalTransfer(
          id: hash, endpoint: endpoint, chain: plan.network, asset: moved.id,
          // A collection's transaction goes to the factory; the money to the account.
          recipient: step.kind == .sweep ? plan.recipient : step.to, amount: step.amount,
          status: status, date: Date(),
          source: step.owner, slot: slot, assetSnapshot: moved, kind: step.kind),
        at: 0)
    }
  }

  /// Changes one step of the reviewed plan where the core allows it (its gas limit, or
  /// who pays for it) and shows the plan as it is now.
  func editStep(index: Int, gasLimit: UInt32?, payerPath: String?) async throws -> Outcome {
    let wallet = try unlockedWallet()
    struct Edit: Encodable {
      var gasLimit: UInt32?
      var payerPath: String?
    }
    let request = try SendCoding.encode(Edit(gasLimit: gasLimit, payerPath: payerPath))
    do {
      let json = try await background {
        try wallet.sendEditStep(index: UInt32(index), editJson: request)
      }
      struct Edited: Decodable { var plan: SendPlan }
      snapshot.plan = try decode(Edited.self, json).plan
      return Outcome()
    } catch {
      throw WalletUserError("That change isn't possible for this step.")
    }
  }

  /// A sent transfer's status from the first of `urls` that answers. Nil when none
  /// does. Blocking: call it in the background.
  nonisolated static func receipt(
    _ wallet: Wallet, _ transfer: LocalTransfer, urls: [String], report: ((String) -> Void)?
  ) -> String? {
    for url in urls {
      report?(url)
      if let status = try? wallet.transactionStatus(
        endpoint: url, chain: transfer.chain.rawValue, transaction: transfer.id)
      {
        return status
      }
    }
    return nil
  }
  func setStatus(_ status: String, of id: String) {
    if let index = snapshot.settings.transfers.firstIndex(where: { $0.id == id }) {
      snapshot.settings.transfers[index].status = status
    }
  }

  func clearPlan() {
    snapshot.sweep = nil
    snapshot.sweepRefusal = nil
    snapshot.planPayerUnchecked = 0
    snapshot.plan = nil
    snapshot.planMore = false
    snapshot.planEndpoint = nil
    snapshot.planAsset = nil
    planSlot = nil
  }

  // MARK: Picking an interrupted send up again

  /// The send the journal holds, if a run was interrupted.
  func pendingSend() -> PendingSend? {
    struct Saved: Decodable {
      struct State: Decodable { var state: String }
      var plan: SendPlan
      var states: [State]
    }
    guard let text = try? storage?.readChecked(Self.journalName), !text.isEmpty,
      let saved = try? decode(Saved.self, text)
    else { return nil }
    let done = zip(saved.plan.steps, saved.states).filter {
      $0.0.kind != .topUp && $0.0.kind != .permit && $0.1.state == "confirmed"
    }.count
    return PendingSend(plan: saved.plan, done: done, state: text)
  }

  /// Shows an interrupted send for review. Nothing is sent until the user confirms it.
  func resumeSend() async throws -> Outcome {
    let wallet = try unlockedWallet()
    guard let pending = pendingSend(),
      let endpoint = snapshot.endpoint(for: pending.plan.network),
      let asset = snapshot.assets.first(where: { $0.id == pending.plan.asset })
    else { throw WalletUserError("The network this send used isn't set up any more.") }
    let state = pending.state
    do {
      _ = try await background { try wallet.sendResume(endpoint: endpoint, stateJson: state) }
    } catch {
      throw WalletUserError("This unfinished send can't be continued. Check Activity first.")
    }
    sendKey = nil
    snapshot.plan = pending.plan
    snapshot.planMore = false
    snapshot.planEndpoint = endpoint
    snapshot.planAsset = asset
    planSlot = pending.plan.steps.first.flatMap { Self.slot(ofPath: $0.payerPath) }
    return Outcome()
  }

  /// Forgets an interrupted send. What it already sent stays sent.
  func discardPendingSend() {
    try? storage?.remove(Self.journalName)
    clearPlan()
    _ = try? wallet?.sendConfirm(allow: false)
  }

  /// The account slot in a derivation path `m/44'/60'/<slot>'/…`.
  static func slot(ofPath path: String) -> UInt32? {
    let parts = path.split(separator: "/")
    guard parts.count > 3 else { return nil }
    return UInt32(parts[3].dropLast())
  }

  // MARK: Sources, settings and the screening list

  /// Reads the account's sources (everything it can send of the asset) into the session,
  /// so the user can look through them. Nothing is planned for review.
  func loadSources(slot: UInt32, assetID: AssetID, endpoint: String, recipient: String)
    async throws
  {
    let request = try planJSON(recipient: recipient, amount: .everything, prefer: nil)
    _ = try await withSend(slot: slot, assetID: assetID, endpoint: endpoint) {
      try $0.sendPlan(requestJson: request)
    }
  }

  func sendSources(_ filter: SendFilter) async throws -> SendSourcesView {
    let wallet = try unlockedWallet()
    let request = try SendCoding.encode(filter)
    return try SendCoding.decode(
      SendSourcesView.self, try await background { try wallet.sendSources(filterJson: request) })
  }

  /// The addresses that can pay gas for the others, payment addresses included.
  func sendPayers() async throws -> [SendPayer] {
    let wallet = try unlockedWallet()
    return try SendCoding.decode(
      [SendPayer].self, try await background { try wallet.sendPayers() })
  }

  /// Includes or excludes one source. Nil returns it to what screening decided.
  func sendChoose(path: String, included: Bool?) async throws {
    let wallet = try unlockedWallet()
    try await background { try wallet.sendChoose(path: path, included: included) }
    clearPlan()
  }

  /// Includes or excludes every source the filter matches. Returns how many.
  func sendChooseMatching(_ filter: SendFilter, included: Bool) async throws -> Int {
    let wallet = try unlockedWallet()
    let request = try SendCoding.encode(filter)
    clearPlan()
    return Int(
      try await background {
        try wallet.sendChooseMatching(filterJson: request, included: included)
      })
  }

  func sendSettings() throws -> SendSettings {
    try SendCoding.decode(SendSettings.self, try unlockedWallet().sendSettings())
  }

  /// Applies one settings edit (a JSON object the core defines) and keeps the result.
  func sendEdit(_ edit: [String: SendEditValue]) throws -> SendSettings {
    let wallet = try unlockedWallet()
    let json = try wallet.sendEdit(
      editJson: String(decoding: try JSONEncoder().encode(edit), as: UTF8.self))
    clearPlan()
    try saveSend()
    return try SendCoding.decode(SendSettings.self, json)
  }

  struct ScreeningReport: Decodable, Sendable {
    struct Report: Decodable, Sendable {
      var added: Int
      var invalid: Int
      var dropped: Int
    }
    var report: Report
    var count: Int
  }

  func screeningEdit(_ edit: [String: SendEditValue]) throws -> ScreeningReport {
    let wallet = try unlockedWallet()
    let json = try wallet.screeningEdit(
      editJson: String(decoding: try JSONEncoder().encode(edit), as: UTF8.self))
    // The list is part of a session's screening: read it again.
    sendKey = nil
    clearPlan()
    try saveSend()
    return try SendCoding.decode(ScreeningReport.self, json)
  }

  func screeningEntries() throws -> [ScreeningEntry] {
    try SendCoding.decode([ScreeningEntry].self, try unlockedWallet().screeningEntries())
  }

  /// What the on-chain checks cover on a network, as text for the settings page.
  func screeningCoverage(chain: ChainID) throws -> [String] {
    struct Label: Decodable { var label: String }
    struct Coverage: Decodable {
      var oracle: Label?
      var issuers: [Label]
    }
    let coverage = try SendCoding.decode(
      Coverage.self, try unlockedWallet().screeningCoverage(chain: chain.rawValue))
    let oracle = coverage.oracle.map { [$0.label] } ?? []
    return oracle + coverage.issuers.map { $0.label }
  }

  func saveSend() throws {
    guard let wallet, let storage else { throw CocoaError(.fileWriteNoPermission) }
    try storage.write("send.json", wallet.sendDocuments())
  }

  func endSend() {
    sendKey = nil
    wallet?.sendCancel()
  }
}

/// A value in a settings or list edit.
enum SendEditValue: Encodable, Sendable {
  case text(String)
  case flag(Bool)
  case number(Int)
  case list([String])
  case none
  func encode(to encoder: Encoder) throws {
    var container = encoder.singleValueContainer()
    switch self {
    case .text(let value): try container.encode(value)
    case .flag(let value): try container.encode(value)
    case .number(let value): try container.encode(value)
    case .list(let value): try container.encode(value)
    case .none: try container.encodeNil()
    }
  }
}
