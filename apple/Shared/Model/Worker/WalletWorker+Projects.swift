import Foundation

/// Projects: connecting an account, the paid addresses and their balances, the full
/// check, and export and import of a project's public data. Requests run in the
/// background. What a project is, and whether it may be used, the core decides.
extension WalletWorker {
  /// Stores `projects.json` when the core asks for it in the middle of a connect.
  final class AccountFile: AccountStore, @unchecked Sendable {
    private let storage: VaultStorage
    init(storage: VaultStorage) { self.storage = storage }
    func record(publicJson: String) -> Bool {
      (try? storage.write("projects.json", publicJson)) != nil
    }
  }

  /// A network the core reads, with the assets watched on it.
  struct CoreNetwork: Encodable {
    var chain: ChainID
    var endpoint: String
    var assets: [AssetID]
  }

  func paymentProject(_ id: String) throws -> ProjectSummary {
    guard let project = snapshot.project(id: id) else { throw CocoaError(.coderInvalidValue) }
    return project
  }

  /// Every enabled network with the first of its endpoints that answers. One where none
  /// does keeps its selected endpoint, so the core fails the look rather than skip it.
  func coreNetworks() async -> [CoreNetwork] {
    var networks: [CoreNetwork] = []
    for network in snapshot.networks where network.enabled {
      var chosen: String?
      for url in candidates(network.id) where await verify(chain: network.id, url: url) {
        chosen = url
        break
      }
      guard let chosen = chosen ?? snapshot.endpoint(for: network.id) else { continue }
      networks.append(
        CoreNetwork(chain: network.id, endpoint: chosen, assets: watchedAssets(network.id)))
    }
    return networks
  }

  private func watchedAssets(_ chain: ChainID) -> [AssetID] {
    snapshot.usableAssets.filter { $0.chain == chain }.map(\.id)
  }

  /// Writes what the core holds about projects.
  func savePayments() throws {
    guard let wallet, let storage else { throw CocoaError(.fileWriteNoPermission) }
    try storage.write("payments.json", wallet.paymentsJson())
  }

  // MARK: Connecting

  /// Recovers the account's project on the server, or registers a new one. When the
  /// account can't be used for it, a new account is made and connected instead.
  func connect(_ request: ConnectRequest) async throws -> Outcome {
    struct Body: Encodable {
      var origin: String
      var name: String
      var slot: UInt32
      var mode: ProjectMode
      var invite: String?
      var chains: [CoreNetwork]
    }
    let wallet = try unlockedWallet()
    guard let storage else { throw CocoaError(.fileWriteNoPermission) }
    let chains = await coreNetworks()
    let store = AccountFile(storage: storage)
    var slot = request.slot
    for _ in 0..<4 {
      let body = try encode(
        Body(
          origin: request.origin, name: request.name, slot: slot, mode: request.mode,
          invite: request.invite, chains: chains))
      let json = try await background {
        try wallet.connectProject(requestJson: body, store: store)
      }
      let result = try decode(ConnectResult.self, json)
      switch result.outcome {
      case "new_account_needed":
        slot = try spareAccount(wallet, not: slot)
      case "refused":
        let code = result.code ?? ""
        return Outcome(notice: Registration.message(code), warning: true, refusal: code)
      case "connected", "blocked":
        guard let project = result.project else { throw CocoaError(.coderInvalidValue) }
        return try await connected(
          project, recovered: result.recovered == true,
          created: slot == request.slot ? nil : slot)
      default:
        throw WalletUserError(
          "Couldn't check the networks for earlier payments, so nothing was registered. Check your RPC endpoints and try again."
        )
      }
    }
    throw WalletUserError("No account could be used for this project. Try again.")
  }

  /// A fresh account for a project the chosen one can't take. The same one serves a retry.
  private func spareAccount(_ wallet: Wallet, not used: UInt32) throws -> UInt32 {
    if let spare = spareAccount, spare != used,
      snapshot.projects.contains(where: { $0.slot == spare }), snapshot.project(slot: spare) == nil
    {
      return spare
    }
    let next = try wallet.nextUnusedAccount()
    let slot = try wallet.addProject(
      label: AccountNames.random(avoiding: snapshot.projects.map(\.label)), slot: next)
    _ = try wallet.address(slot: slot, index: nil)
    snapshot.settings.accents[String(slot)] = AccountAccent.random(
      avoiding: Array(snapshot.settings.accents.values))
    spareAccount = slot
    try save()
    try refreshProjects(wallet)
    return slot
  }

  private func connected(_ project: ProjectSummary, recovered: Bool, created: UInt32?)
    async throws -> Outcome
  {
    let wallet = try unlockedWallet()
    if spareAccount == project.slot { spareAccount = nil }
    snapshot.revokedConnections.remove(project.id)
    snapshot.settings.apiOrigin = project.origin
    // Store links of 0.4.1 are kept by the project's name.
    if let links = snapshot.settings.storeLinks.removeValue(
      forKey: project.origin + "#" + project.name)
    {
      snapshot.settings.storeLinks[project.id, default: []] += links
    }
    try save()
    try refreshProjects(wallet)
    let account =
      created.flatMap { slot in snapshot.projects.first { $0.slot == slot }?.label }
    let added = account.map { " It uses the new account “\($0)”." } ?? ""
    if let blocked = project.blocked {
      return Outcome(
        notice: "Connected, but the project can't be used: \(blocked.reason)" + added,
        warning: true, created: created)
    }
    // The list is a shortcut: a failed read is made up by the next refresh.
    _ = try? await syncProject(project, pages: 10)
    return Outcome(
      notice: (recovered
        ? "Access to \(project.name) recovered." : "\(project.name) is connected.") + added,
      created: created)
  }

  // MARK: Addresses

  /// Reads the server's view again, then the addresses paid since the last look.
  func refreshProject(_ id: String) async throws -> Outcome {
    let wallet = try unlockedWallet()
    let project = try paymentProject(id)
    let chains = try encode(await coreNetworks())
    let json = try await withAPIAccess(wallet, project) {
      try wallet.projectRefresh(origin: project.origin, id: project.projectID, chainsJson: chains)
    }
    try savePayments()
    let summary = try decode(ProjectSummary.self, json)
    if let blocked = summary.blocked {
      return Outcome(notice: blocked.reason, warning: true)
    }
    let added = try await syncProject(summary, pages: 10)
    return Outcome(
      notice: added == 0
        ? "No new payments." : "\(added) new paid \(added == 1 ? "address" : "addresses").")
  }

  /// Reads pages of paid addresses until there are no more. Returns how many were new.
  @discardableResult
  func syncProject(_ project: ProjectSummary, pages: Int) async throws -> Int {
    struct Page: Decodable {
      var added: Int
      var more: Bool
    }
    let wallet = try unlockedWallet()
    var added = 0
    for _ in 0..<pages {
      let json = try await withAPIAccess(wallet, project) {
        try wallet.projectSync(origin: project.origin, id: project.projectID)
      }
      try savePayments()
      let page = try decode(Page.self, json)
      added += page.added
      if !page.more { break }
    }
    return added
  }

  func acknowledgeFees(_ id: String) throws -> Outcome {
    let wallet = try unlockedWallet()
    let project = try paymentProject(id)
    try wallet.acknowledgeFees(origin: project.origin, id: project.projectID)
    try savePayments()
    return Outcome()
  }

  // MARK: Balances

  private struct CheckRequest: Encodable {
    struct Watched: Encodable {
      var chain: ChainID
      var assets: [AssetID]
    }
    var kind: String
    var limit: UInt32?
    var chains: [Watched]
  }

  private func startPass(_ project: ProjectSummary, kind: String, limit: UInt32?) async throws {
    let wallet = try unlockedWallet()
    let chains = snapshot.networks.filter(\.enabled).map(\.id).map {
      CheckRequest.Watched(chain: $0, assets: watchedAssets($0))
    }.filter { !$0.assets.isEmpty }
    let request = try encode(CheckRequest(kind: kind, limit: limit, chains: chains))
    _ = try await background {
      try wallet.checkStart(
        origin: project.origin, id: project.projectID, requestJson: request)
    }
    try savePayments()
  }

  /// One bounded portion of a pass. A network that did not answer is asked through its
  /// next endpoint the next time.
  private func stepPass(_ project: ProjectSummary, kind: String) async throws -> CheckProgress? {
    let wallet = try unlockedWallet()
    var endpoints: [String: String] = [:]
    for network in snapshot.networks where network.enabled {
      let urls = candidates(network.id)
      guard !urls.isEmpty else { continue }
      endpoints[network.id.rawValue] =
        urls[endpointTurn[network.id.rawValue, default: 0] % urls.count]
    }
    let map = try encode(endpoints)
    let json = try await background {
      try wallet.checkStep(
        origin: project.origin, id: project.projectID, kind: kind, endpointsJson: map)
    }
    try savePayments()
    let progress = try decode(CheckProgress?.self, json)
    for failed in progress?.errors ?? [] {
      endpointTurn[failed.chain, default: 0] += 1
    }
    return progress
  }

  /// Starts the full check over every address below the project's next one, or below a
  /// higher `limit`, and reads its first portion.
  func startCheck(_ id: String, limit: UInt32?) async throws -> Outcome {
    let project = try paymentProject(id)
    try await startPass(project, kind: "all", limit: limit)
    _ = try await stepPass(project, kind: "all")
    return Outcome()
  }

  func checkStep(_ id: String) async throws -> Outcome {
    _ = try await stepPass(try paymentProject(id), kind: "all")
    return Outcome()
  }

  /// Reads the balances of the addresses known to be paid. False when some could not be
  /// read; their last values stay, marked as outdated.
  func readKnownBalances(_ project: ProjectSummary) async -> Bool {
    guard project.known > 0 else { return true }
    guard (try? await startPass(project, kind: "known", limit: nil)) != nil else { return false }
    var failures = 0
    // Bounded: a portion is 400 balance reads.
    for _ in 0..<200 {
      guard let progress = try? await stepPass(project, kind: "known") else { return false }
      if progress.finished { return progress.unreadable.isEmpty }
      failures = progress.errors.isEmpty ? 0 : failures + 1
      if failures > 2 { return false }
    }
    return false
  }

  // MARK: Export, import and disconnect

  func exportPayments(_ id: String) throws -> Outcome {
    let project = try paymentProject(id)
    return Outcome(
      export: try unlockedWallet().exportProject(origin: project.origin, id: project.projectID))
  }

  func importPayments(_ document: String) throws -> Outcome {
    let wallet = try unlockedWallet()
    let summary: ProjectSummary
    do {
      summary = try decode(
        ProjectSummary.self, wallet.importProject(documentJson: document))
    } catch {
      throw WalletUserError(
        "This file can't be imported. It must be an export made by a wallet with the same recovery words."
      )
    }
    if snapshot.settings.accents[String(summary.slot)] == nil {
      snapshot.settings.accents[String(summary.slot)] = AccountAccent.random(
        avoiding: Array(snapshot.settings.accents.values))
    }
    try save()
    return Outcome(notice: "Imported \(summary.name).")
  }

  /// Forgets this device's credential for a project. The project stays on the server,
  /// and what the wallet read of it stays here.
  func disconnect(_ id: String) throws -> Outcome {
    let wallet = try unlockedWallet()
    let project = try paymentProject(id)
    try wallet.disconnect(origin: project.origin, id: project.projectID)
    try save()
    snapshot.revokedConnections.remove(id)
    if snapshot.grantsConnection == id {
      snapshot.grants = []
      snapshot.grantsConnection = ""
    }
    try refreshProjects(wallet)
    return Outcome(
      notice:
        "Disconnected \(project.name). It stays on the server, so you can connect again anytime."
    )
  }

  /// Runs an authenticated API call in the background. If it fails because the API no
  /// longer accepts this device's credential, says so plainly and how to recover,
  /// instead of a generic failure the user cannot act on.
  func withAPIAccess<T: Sendable>(
    _ wallet: Wallet, _ project: ProjectSummary,
    _ body: @escaping @Sendable () throws -> T
  ) async throws -> T {
    do {
      return try await background(body)
    } catch {
      let status = try? await background {
        try wallet.connectionStatus(origin: project.origin, id: project.projectID)
      }
      if status == "revoked" {
        snapshot.revokedConnections.insert(project.id)
        throw WalletUserError(
          "This device's access to \(project.name) was revoked. Reconnect or disconnect it.",
          revokedConnection: project.id)
      }
      throw error
    }
  }
}
