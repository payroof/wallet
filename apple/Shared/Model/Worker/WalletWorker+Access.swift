import Foundation

/// Who may use a project's API: access requests, tokens and Stor stores.
extension WalletWorker {
  /// What this device's permissions can be handed on as.
  private static let permissions: Set = ["references", "addresses", "webhooks", "access"]

  // MARK: Access requests

  /// Reviews a pairing request (`allow` false) or approves the reviewed one.
  func pairing(link: String, id: String, allow: Bool) async throws -> Outcome {
    let wallet = try unlockedWallet()
    let project = try paymentProject(id)
    guard allow else {
      let metadata = try await background {
        try wallet.pairing(link: link, id: project.projectID, allow: false)
      }
      let access = try decode(AccessReview.self, metadata)
      guard access.status == "pending", !access.permissions.isEmpty,
        Set(access.permissions).isSubset(of: Self.permissions)
      else { throw CocoaError(.coderInvalidValue) }
      snapshot.access = access
      snapshot.accessLink = link
      snapshot.accessProject = id
      return Outcome()
    }
    guard LocalDevelopment.origin(link) == project.origin, project.connected else {
      throw CocoaError(.coderInvalidValue)
    }
    _ = try await withAPIAccess(wallet, project) {
      try wallet.pairing(link: link, id: project.projectID, allow: true)
    }
    snapshot.access = nil
    return Outcome(notice: "Access approved for the permissions you reviewed.")
  }

  func dismissAccess() -> Outcome {
    snapshot.access = nil
    snapshot.accessLink = ""
    snapshot.accessProject = ""
    return Outcome()
  }

  // MARK: Tokens

  func grants(_ id: String) async throws -> Outcome {
    let wallet = try unlockedWallet()
    try await readGrants(wallet, try paymentProject(id))
    return Outcome()
  }

  private func readGrants(_ wallet: Wallet, _ project: ProjectSummary) async throws {
    let json = try await withAPIAccess(wallet, project) {
      try wallet.grants(origin: project.origin, id: project.projectID)
    }
    snapshot.grants = try decode([AccessGrant].self, json)
    snapshot.grantsConnection = project.id
  }

  /// Creates a credential with a subset of this device's permissions. The token goes
  /// back only in the outcome. It is neither stored nor logged.
  func createGrant(_ id: String, name: String, permissions: [String]) async throws -> Outcome {
    struct Created: Decodable { var token: String }
    let wallet = try unlockedWallet()
    let project = try paymentProject(id)
    let label = name.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !label.isEmpty, !permissions.isEmpty,
      Set(permissions).isSubset(of: Self.permissions)
    else { throw CocoaError(.coderInvalidValue) }
    let json = try await withAPIAccess(wallet, project) {
      try wallet.createGrant(
        origin: project.origin, id: project.projectID, name: label, permissions: permissions)
    }
    let token = try decode(Created.self, json).token
    try? await readGrants(wallet, project)
    return Outcome(token: token)
  }

  func revokeGrant(_ id: String, grant: String) async throws -> Outcome {
    let wallet = try unlockedWallet()
    let project = try paymentProject(id)
    try await withAPIAccess(wallet, project) {
      try wallet.revokeGrant(origin: project.origin, id: project.projectID, grant: grant)
    }
    snapshot.grants.removeAll { $0.id == grant }
    snapshot.grantsConnection = id
    // The credential may have been the one this device itself uses.
    let status = try? await background {
      try wallet.connectionStatus(origin: project.origin, id: project.projectID)
    }
    guard status == "revoked" else { return Outcome(notice: "Access revoked.") }
    snapshot.revokedConnections.insert(id)
    return Outcome(
      notice:
        "Access revoked. It was this device's own access, so reconnect \(project.name) to keep using it.",
      warning: true)
  }

  // MARK: Stor stores

  /// Creates a Stor store for the project: the core makes a key that can only create
  /// payment addresses and hands it to Stor with the sheet. Stor's refusals become
  /// what to fix.
  func createStore(
    _ id: String, stor: String, subdomain: String, source: String, link: String
  ) async throws -> Outcome {
    struct Created: Decodable {
      var url: String?
      var error: String?
    }
    let wallet = try unlockedWallet()
    let project = try paymentProject(id)
    let json = try await withAPIAccess(wallet, project) {
      try wallet.createStore(
        origin: project.origin, id: project.projectID, stor: stor, subdomain: subdomain,
        source: source)
    }
    let created = try decode(Created.self, json)
    if let error = created.error { throw WalletUserError(Stor.message(error)) }
    let kept = (try? keepStoreLink(link, project: id)) != nil
    // The store's key now shows under Access.
    try? await readGrants(wallet, project)
    guard kept else {
      return Outcome(
        notice:
          "Store created, but its link could not be saved on this device. Edit it in your Google Sheet.",
        warning: true)
    }
    return Outcome(notice: "Store created. Edit it in your Google Sheet.")
  }

  /// The URL and a new key for a store that already exists, to paste into its sheet's
  /// Payments tab. The key goes back only in the outcome. It is neither stored nor logged.
  func storeKey(_ id: String, subdomain: String, link: String?) async throws -> Outcome {
    struct Issued: Decodable {
      var url: String
      var key: String
    }
    guard Stor.validSubdomain(subdomain) else {
      throw WalletUserError(Stor.message("invalid_subdomain"))
    }
    let wallet = try unlockedWallet()
    let project = try paymentProject(id)
    let json = try await withAPIAccess(wallet, project) {
      try wallet.createStoreKey(
        origin: project.origin, id: project.projectID, subdomain: subdomain)
    }
    let issued = try decode(Issued.self, json)
    let kept = link.map { (try? keepStoreLink($0, project: id)) != nil } ?? true
    try? await readGrants(wallet, project)
    return Outcome(
      notice: kept ? "" : "The store's link could not be saved on this device.", warning: !kept,
      token: issued.key, storeURL: issued.url)
  }

  /// What the Stor server at `origin` asks of a new store. Nil when none answers there.
  func stor(_ origin: String) async -> Stor.Info? {
    guard let json = try? await background({ try storInfo(stor: origin) }) else {
      return nil
    }
    return try? decode(Stor.Info.self, json)
  }
  /// Remembers the Stor server stores are created on, once it has answered.
  func setStorServer(_ origin: String) throws -> Outcome {
    guard RPCText.validURL(origin) else { throw CocoaError(.coderInvalidValue) }
    snapshot.settings.storServer = origin
    try save()
    return Outcome()
  }
  /// Keeps a store's public link with its project.
  private func keepStoreLink(_ link: String, project: String) throws {
    guard !(snapshot.settings.storeLinks[project]?.contains(link) ?? false) else { return }
    snapshot.settings.storeLinks[project, default: []].append(link)
    try save()
  }
}
