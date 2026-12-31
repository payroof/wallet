import Foundation

/// What the core reports about the places a send draws from: the sources it read, how
/// risky each looks and why, and the user's settings. Everything here is decoded from the
/// core's JSON and only shown. Which source is used, what is dust and who is risky is
/// decided there.
enum SendCoding {
  static let decoder: JSONDecoder = {
    let decoder = JSONDecoder()
    decoder.keyDecodingStrategy = .convertFromSnakeCase
    return decoder
  }()
  static let encoder: JSONEncoder = {
    let encoder = JSONEncoder()
    encoder.keyEncodingStrategy = .convertToSnakeCase
    return encoder
  }()
  static func decode<T: Decodable>(_ type: T.Type, _ json: String) throws -> T {
    try decoder.decode(type, from: Data(json.utf8))
  }
  static func encode<T: Encodable>(_ value: T) throws -> String {
    String(decoding: try encoder.encode(value), as: UTF8.self)
  }
}

enum SendRisk: String, Codable, Sendable, CaseIterable {
  case clean, flagged, blocked
  var title: String {
    switch self {
    case .clean: "Clean"
    case .flagged: "Flagged"
    case .blocked: "Blocked"
    }
  }
}

struct SendReason: Decodable, Sendable, Equatable {
  var code: String
  var level: SendRisk
  var address: String
  var source: String
  /// A sentence for the user.
  var text: String {
    switch code {
    case "sanctioned": "Listed by the sanctions oracle (\(source))"
    case "issuer_blacklisted": "Payer frozen by the token issuer (\(source))"
    case "other_issuer_blacklisted": "Frozen by another token issuer (\(source))"
    case "receiver_frozen": "This address is frozen for the token: it cannot be sent from"
    case "local_deny": "On your deny list"
    case "local_allow": "On your allow list"
    case "unchecked": "Not checked: \(source)"
    case "payer_unknown": "Payer unknown: only this address was checked"
    default: source
    }
  }
}

/// One address a send may draw on, as the list shows it.
struct SendSource: Decodable, Sendable, Identifiable, Equatable {
  var path: String
  var address: String
  var own: Bool
  var balance: String
  var native: String
  var risk: SendRisk
  var reasons: [SendReason]
  var overridable: Bool
  var included: Bool
  var decided: Bool
  var planned: Bool
  var skipped: String?
  /// Whether its payers are known. Nil for the account's own addresses.
  var payerChecked: Bool?
  var id: String { path }
  /// Reasons that matter: findings, not notes on checks that could not run.
  var findings: [SendReason] {
    reasons.filter { $0.level != .clean || $0.code == "receiver_frozen" }
  }
}

struct SendSourcesSummary: Decodable, Sendable, Equatable {
  var sources: Int
  var included: Int
  var byRisk: [String: Int]
  /// Atomic units in the sources that may be used.
  var selected: String
  var total: String
}

struct SendSourcesView: Decodable, Sendable, Equatable {
  var rows: [SendSource]
  var matching: Int
  var summary: SendSourcesSummary
}

/// Which sources the list shows. The core filters and pages.
struct SendFilter: Encodable, Sendable, Equatable {
  var risk: SendRisk?
  var minAmount: String?
  var maxAmount: String?
  var included: Bool?
  var own: Bool?
  var search: String?
  var largestFirst = true
  var offset = 0
  var limit = 100
  enum CodingKeys: String, CodingKey {
    case risk, minAmount, maxAmount, included, own, search, largestFirst, offset, limit
  }
  func encode(to encoder: Encoder) throws {
    var c = encoder.container(keyedBy: CodingKeys.self)
    try c.encodeIfPresent(risk, forKey: .risk)
    try c.encodeIfPresent(minAmount, forKey: .minAmount)
    try c.encodeIfPresent(maxAmount, forKey: .maxAmount)
    try c.encodeIfPresent(included, forKey: .included)
    try c.encodeIfPresent(own, forKey: .own)
    try c.encodeIfPresent(search?.isEmpty == false ? search : nil, forKey: .search)
    try c.encode(largestFirst, forKey: .largestFirst)
    try c.encode(offset, forKey: .offset)
    try c.encode(limit, forKey: .limit)
  }
}

/// The user's send limits, as the core keeps them.
struct SendSettings: Codable, Sendable, Equatable {
  var minAmounts: [AssetID: String]
  var gapLimit: Int
  var scanBatch: Int
  var maxSources: Int
  var runBatch: Int
  var maxFeePercent: Int
  var maxFeePerGas: String?
  var maxTotalFee: String?
  var gasHelp: Bool
  /// The addresses the user chose to pay gas, in order, each for one network.
  var gasPayers: [GasPayerChoice]

  /// The paths chosen for an account on a network. Empty: the wallet chooses.
  func payers(chain: ChainID, slot: UInt32) -> [String] {
    gasPayers.filter { $0.chain == chain && $0.path.hasPrefix("m/44'/60'/\(slot)'/") }
      .map(\.path)
  }
}

struct GasPayerChoice: Codable, Sendable, Equatable {
  var chain: ChainID
  var path: String
}

/// An address that holds a network's coin and can pay gas for others.
struct SendPayer: Decodable, Sendable, Equatable, Identifiable {
  var path: String
  var address: String
  var own: Bool
  /// Atomic units of the coin.
  var native: String
  var id: String { path }
}

/// An address on the user's own deny or allow list.
struct ScreeningEntry: Decodable, Sendable, Equatable, Identifiable {
  var address: String
  var kind: String
  var note: String
  var id: String { address }
}

/// An interrupted send found in the journal.
struct PendingSend: Equatable, Sendable {
  var plan: SendPlan
  /// Transfers that went out before the interruption.
  var done: Int
  var state: String
}
