import Foundation

struct AccessReview: Codable, Sendable {
  var id: String
  var name: String
  var permissions: [String]
  var status: String
  var expiresAt: String
  enum CodingKeys: String, CodingKey {
    case id, name, permissions, status
    case expiresAt = "expires_at"
  }
}

/// A live credential of a project, as the API lists it.
struct AccessGrant: Codable, Identifiable, Sendable {
  var id: String
  var name: String
  var permissions: [String]
  var createdAt: String
  enum CodingKeys: String, CodingKey {
    case id, name, permissions
    case createdAt = "created_at"
  }
}

/// How a project's payment addresses work.
enum ProjectMode: String, Codable, Sendable, CaseIterable {
  case bip32, create2
  var title: String { self == .bip32 ? "Regular addresses" : "Deposit contracts" }
  /// The one sentence a user chooses by.
  var explanation: String {
    switch self {
    case .bip32:
      "Each payment gets its own address of this account, which you send from directly."
    case .create2:
      "Each payment goes to a deposit contract that you collect into this account."
    }
  }
}

/// The core's summary of one project (public data only).
struct ProjectSummary: Decodable, Identifiable, Equatable, Sendable {
  struct Blocked: Decodable, Equatable, Sendable {
    var code: String
    var reason: String
  }
  struct Quota: Decodable, Equatable, Sendable {
    var unpaid: UInt64
    var unpaidLimit: UInt64
    var permanent: UInt64
    enum CodingKeys: String, CodingKey {
      case unpaid, permanent
      case unpaidLimit = "unpaid_limit"
    }
  }
  struct Asset: Decodable, Equatable, Sendable {
    var id: String
    var symbol: String
    var decimals: Int
  }
  struct Chain: Decodable, Equatable, Sendable {
    var id: String
    var name: String
    var assets: [Asset]
  }
  /// The fee terms of the deposit contracts from one address on.
  struct Terms: Decodable, Equatable, Sendable {
    var chain: String
    var fromIndex: UInt32
    var feeBps: Int
    var feeRecipient: String?
    var acknowledged: Bool
    enum CodingKeys: String, CodingKey {
      case chain, acknowledged
      case fromIndex = "from_index"
      case feeBps = "fee_bps"
      case feeRecipient = "fee_recipient"
    }
  }
  /// A new fee the owner has not acknowledged.
  struct FeeWarning: Decodable, Equatable, Sendable {
    var chain: String
    var fromIndex: UInt32
    var oldFeeBps: Int
    var feeBps: Int
    var feeRecipient: String?
    enum CodingKeys: String, CodingKey {
      case chain
      case fromIndex = "from_index"
      case oldFeeBps = "old_fee_bps"
      case feeBps = "fee_bps"
      case feeRecipient = "fee_recipient"
    }
  }

  var slot: UInt32
  var origin: String
  /// The server's ID of the project. Empty until a view of it was read.
  var projectID: String
  var name: String
  var mode: ProjectMode?
  var blocked: Blocked?
  var unverified: Bool
  var merchant: String
  var nextAddressIndex: UInt32
  var known: UInt64
  var quota: Quota?
  var chains: [Chain]
  var terms: [Terms]
  var feeWarnings: [FeeWarning]
  /// The full check, if one was started.
  var check: CheckProgress?
  /// This device holds a credential for it.
  var connected: Bool
  /// The connection's identity: the server and the project's ID there.
  var id: String { origin + "#" + projectID }
  var host: String { URL(string: origin)?.host ?? origin }
  enum CodingKeys: String, CodingKey {
    case slot, origin, name, mode, blocked, unverified, merchant, known, quota, chains, terms
    case check, connected
    case projectID = "id"
    case nextAddressIndex = "next_address_index"
    case feeWarnings = "fee_warnings"
  }
}

/// Where a pass over a project's addresses stands.
struct CheckProgress: Decodable, Equatable, Sendable {
  struct ChainError: Decodable, Equatable, Sendable {
    var chain: String
    var error: String
  }
  /// Balances the chain answers, but not with a number. They are never zero.
  struct Unreadable: Decodable, Equatable, Sendable {
    var chain: String
    var asset: String
    var addresses: UInt64
  }
  var total: UInt64
  var done: UInt64
  var found: UInt64
  var finished: Bool
  var limit: UInt32
  var errors: [ChainError]
  var unreadable: [Unreadable]
  var fraction: Double { total == 0 ? 1 : Double(min(done, total)) / Double(total) }
}

/// What a project's payment addresses hold of one asset, from the last reads.
struct ProjectTotal: Decodable, Equatable, Sendable {
  var chain: String
  var asset: String
  var total: String
  var addresses: UInt64
  /// Unix seconds of the oldest part, if anything was read.
  var checkedAt: UInt64?
  /// The total may lack money or be outdated.
  var missing: Bool
  var stale: UInt64
  var unreadable: UInt64
  var checked: Date? { checkedAt.map { Date(timeIntervalSince1970: TimeInterval($0)) } }
  enum CodingKeys: String, CodingKey {
    case chain, asset, total, addresses, missing, stale, unreadable
    case checkedAt = "checked_at"
  }
  /// Why the total is not the whole, current truth; nil when it is.
  var caveat: String? {
    if unreadable > 0 {
      return "\(unreadable) \(unreadable == 1 ? "address" : "addresses") can't be read"
    }
    if stale > 0 {
      return "\(stale) \(stale == 1 ? "address" : "addresses") not updated"
    }
    return missing ? "Not all addresses checked" : nil
  }
}

/// What connecting an account to a project is asked with.
struct ConnectRequest: Equatable, Sendable {
  var origin: String
  /// The name of a new project; the account's project on the server is recovered whatever
  /// its name.
  var name: String
  var slot: UInt32
  var mode: ProjectMode
  /// Needed by servers that don't register anyone.
  var invite: String?
}

/// What the core answered to a connect.
struct ConnectResult: Decodable, Equatable, Sendable {
  /// `connected`, `blocked`, `new_account_needed`, `refused` or `probe_failed`.
  var outcome: String
  var recovered: Bool?
  var project: ProjectSummary?
  var reason: String?
  var code: String?
}

/// Why a server does not register a project, in words.
enum Registration {
  static func message(_ code: String) -> String {
    switch code {
    case "invite_required": "This server needs an invite code to create a project."
    case "invalid_invite": "The server doesn't accept this invite code."
    case "invite_used": "This invite code was already used."
    case "registration_closed": "This server doesn't accept new projects."
    default: "The server refused to create the project."
    }
  }
  static func needsInvite(_ code: String) -> Bool { code != "registration_closed" }
}
