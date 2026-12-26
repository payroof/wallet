import AppKit
import XCTest

@testable import PayroofWallet

/// An app updated from 0.4.1 keeps what it stored.
final class UpgradeTests: XCTestCase {
  private let words =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about"

  func testSettingsOf041MarkConnectedAccountsBeforeTheyAreRewritten() async throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(
      UUID().uuidString, isDirectory: true)
    defer { try? FileManager.default.removeItem(at: directory) }
    let storage = try VaultStorage(directory: directory)

    let wallet = try Wallet.create(words: words, pin: "123456")
    try wallet.unlock(pin: "123456")
    let slot = try wallet.addProject(label: "Shop", slot: nil)
    // 0.4.1 didn't record which accounts were registered.
    var accounts = try object(wallet.publicJson())
    accounts.removeValue(forKey: "payment_used")
    try storage.write("vault.json", wallet.vaultJson())
    try storage.write("projects.json", text(accounts))

    var old = LocalSettings()
    old.accents = [String(slot): "teal"]
    old.apiOrigin = "https://api.example"
    let root = LocalSettings.balanceKey(
      path: "m/44'/60'/\(slot)'/1", asset: "eip155:1/slip44:60")
    let own = LocalSettings.balanceKey(
      path: "m/44'/60'/\(slot)'/0/0", asset: "eip155:1/slip44:60")
    old.balances = [
      root: CachedBalance(atomic: "5", date: .now), own: CachedBalance(atomic: "7", date: .now),
    ]
    var settings = try object(String(decoding: JSONEncoder().encode(old), as: UTF8.self))
    settings["connections"] = [
      ["origin": "https://api.example", "project": "shop", "slot": Int(slot)]
    ]
    try storage.write("settings.json", text(settings))

    let worker = WalletWorker()
    _ = try await worker.load(from: directory)

    let stored = try object(XCTUnwrap(storage.readChecked("projects.json")))
    XCTAssertEqual(stored["payment_used"] as? [Int], [Int(slot)])
    let rewritten = try object(XCTUnwrap(storage.readChecked("settings.json")))
    XCTAssertNil(rewritten["connections"])
    let snapshot = await worker.snapshot
    XCTAssertEqual(snapshot.settings.accents, [String(slot): "teal"])
    XCTAssertEqual(snapshot.settings.apiOrigin, "https://api.example")
    XCTAssertEqual(Array(snapshot.settings.balances.keys), [own])
  }

  private func object(_ json: String) throws -> [String: Any] {
    try XCTUnwrap(JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any])
  }
  private func text(_ object: [String: Any]) throws -> String {
    String(decoding: try JSONSerialization.data(withJSONObject: object), as: UTF8.self)
  }
}

/// The tests run inside an app with the installed app's bundle ID.
final class TestHostStorageTests: XCTestCase {
  func testTheTestHostNeverOpensTheRealWalletDirectory() {
    XCTAssertThrowsError(try VaultStorage())
  }
  @MainActor func testTheTestHostStaysInTheBackground() {
    XCTAssertEqual(NSApplication.shared.activationPolicy(), .prohibited)
    XCTAssertTrue(NSApplication.shared.windows.isEmpty)
  }
}
