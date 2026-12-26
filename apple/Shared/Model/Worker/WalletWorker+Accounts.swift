import Foundation

/// Accounts and their receive addresses.
extension WalletWorker {
  // MARK: Accounts and addresses

  func addAccount(label: String, slot: UInt32?, accent: String) throws -> Outcome {
    let wallet = try unlockedWallet()
    let name = label.trimmingCharacters(in: .whitespacesAndNewlines)
    guard (1...100).contains(name.count), AccountAccent.isValid(accent) else {
      throw CocoaError(.coderInvalidValue)
    }
    let added = try wallet.addProject(label: name, slot: slot)
    _ = try wallet.address(slot: added, index: nil)
    snapshot.settings.accents[String(added)] = accent
    try save()
    return Outcome(
      notice: "Account created. It has its own receive addresses.", created: added)
  }

  /// The account's name (kept by the core) and accent color. The app follows the color
  /// while the account is current.
  func editAccount(slot: UInt32, label: String, _ accent: String) throws -> Outcome {
    let wallet = try unlockedWallet()
    let name = label.trimmingCharacters(in: .whitespacesAndNewlines)
    guard let project = snapshot.projects.first(where: { $0.slot == slot }),
      (1...100).contains(name.count), AccountAccent.isValid(accent)
    else { throw CocoaError(.coderInvalidValue) }
    if project.label != name { try wallet.renameProject(slot: slot, label: name) }
    snapshot.settings.accents[String(slot)] = accent
    try save()
    return Outcome()
  }

  /// Deletes an account from this device: its color, cached balances, stored activity,
  /// API connection (credential forgotten) and pending plan. Funds stay on-chain and
  /// the slot can be restored later.
  func removeAccount(slot: UInt32) throws -> Outcome {
    let wallet = try unlockedWallet()
    guard let project = snapshot.projects.first(where: { $0.slot == slot }),
      snapshot.projects.count > 1
    else { throw CocoaError(.coderInvalidValue) }
    for connected in snapshot.paymentProjects where connected.slot == slot && connected.connected {
      _ = try disconnect(connected.id)
    }
    try wallet.removeProject(slot: slot)
    snapshot.settings.accents.removeValue(forKey: String(slot))
    for key in snapshot.settings.balances.keys
    where project.paths.contains(where: { key.hasPrefix($0 + "#") }) {
      snapshot.settings.balances.removeValue(forKey: key)
    }
    for key in histories.keys where key.hasSuffix("#" + String(slot)) {
      histories.removeValue(forKey: key)
      historyRetry.removeValue(forKey: key)
    }
    try? storage?.write("history.json", encode(histories))
    snapshot.history = histories.values.flatMap(\.entries)
    if snapshot.values.removeValue(forKey: String(slot)) != nil {
      try? storage?.write("values.json", encode(snapshot.values))
    }
    if planSlot == slot {
      clearPlan()
    }
    try save()
    return Outcome(
      notice: "Deleted \(project.label). Funds stay on-chain. Add slot \(slot) to restore it.")
  }

  /// The account's next address, or the one at `index`.
  func newAddress(slot: UInt32, index: UInt32?) throws -> Outcome {
    let wallet = try unlockedWallet()
    snapshot.address = try decode(ReceiveAddress.self, wallet.address(slot: slot, index: index))
    try save()
    return Outcome()
  }

  /// The public addresses of these derivation paths. Derivation only: nothing is added.
  func deriveAddresses(_ paths: [String]) async -> [String: String] {
    guard let wallet else { return [:] }
    let found = try? await background {
      var found: [String: String] = [:]
      for path in paths {
        guard let json = try? wallet.exactPath(path: path),
          let address = try? JSONDecoder().decode(ReceiveAddress.self, from: Data(json.utf8))
        else { continue }
        found[path] = address.address
      }
      return found
    }
    return found ?? [:]
  }

  /// The address at an exact derivation path. It is remembered for the address picker.
  func exactAddress(_ path: String) throws -> Outcome {
    let wallet = try unlockedWallet()
    let address = try decode(ReceiveAddress.self, wallet.exactPath(path: path))
    snapshot.address = address
    var paths = try decode([String: String].self, try storage?.readChecked("paths.json") ?? "{}")
    paths[address.path] = address.address
    try storage?.write("paths.json", encode(paths))
    return Outcome()
  }
}
