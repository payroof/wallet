import Foundation

/// A collection a view asks to start: from which project, and of what when known.
struct CollectIntent: Equatable, Sendable {
  var project: String
  var asset: AssetID?
}

/// What to collect from a project's deposit contracts.
struct SweepSelection: Equatable, Sendable {
  var project: String
  var chain: ChainID
  var asset: AssetID
  /// Addresses held back by screening that the owner takes anyway.
  var include: Set<UInt32> = []
  /// Addresses the owner leaves out.
  var exclude: Set<UInt32> = []

  /// The same collection with the address at `index` taken or left.
  func taking(_ index: UInt32, _ take: Bool) -> SweepSelection {
    var next = self
    next.include.remove(index)
    next.exclude.remove(index)
    if take { next.include.insert(index) } else { next.exclude.insert(index) }
    return next
  }
}

/// Why an address is left out of a collection.
enum SweepLeft: String, Decodable, Sendable {
  case excluded, risk, frozen
  case wouldFail = "would_fail"
  case feeOnly = "fee_only"
  case unreadable
  case noGas = "no_gas"
  var text: String {
    switch self {
    case .excluded: "Left out by you"
    case .risk: "Held back by screening"
    case .frozen: "Frozen by the token's issuer"
    case .wouldFail: "The network says it would fail"
    case .feeOnly: "Only a fee owed is on it"
    case .unreadable: "Its balance can't be read"
    case .noGas: "No coin left for its network fee"
    }
  }
}

struct SweepEntry: Decodable, Identifiable, Equatable, Sendable {
  var index: UInt32
  var address: String
  var amount: String
  var fee: String
  var payerChecked: Bool
  var risk: String
  var reasons: [SendReason]
  var left: SweepLeft?
  var id: UInt32 { index }
  /// What screening can say about who paid. Unknown payers are never "clean".
  var payerState: PayerState {
    if risk != "clean" { return .risk }
    return payerChecked ? .clean : .notChecked
  }
  enum CodingKeys: String, CodingKey {
    case index, address, amount, fee, risk, reasons, left
    case payerChecked = "payer_checked"
  }
}

enum PayerState: Equatable, Sendable {
  case clean, notChecked, risk
  var title: String {
    switch self {
    case .clean: "Clean"
    case .notChecked: "Not checked"
    case .risk: "Flagged"
    }
  }
}

struct SweepRate: Decodable, Equatable, Sendable {
  var feeRecipient: String?
  var feeBps: Int
  enum CodingKeys: String, CodingKey {
    case feeRecipient = "fee_recipient"
    case feeBps = "fee_bps"
  }
}

/// Basis points as a percentage: 250 is "2.5%".
enum FeeRate {
  static func text(_ bps: Int) -> String {
    let fraction = bps % 100
    if fraction == 0 { return "\(bps / 100)%" }
    var digits = String(format: "%02d", fraction)
    while digits.hasSuffix("0") { digits.removeLast() }
    return "\(bps / 100).\(digits)%"
  }
}

/// What collecting would do now, as the chain simulated it.
struct SweepPreview: Decodable, Equatable, Sendable {
  var chain: ChainID
  var asset: AssetID
  var recipient: String
  var rates: [SweepRate]
  var balance: String
  var fee: String
  var calculated: String
  /// What the simulation says arrives: the figure that counts.
  var received: String
  var differences: [String]
  var maximumGasFee: String
  var expectedGasFee: String
  var included: [SweepEntry]
  var excluded: [SweepEntry]
  var payerUnchecked: Int
  var more: Bool
  /// The coin missing to collect the addresses left out for lack of it, in atomic units.
  var missingGas: String?
  var plan: SendPlan
  /// Whether money stays behind that another collection can take.
  var leavesSome: Bool { more || missingGas != nil }
  enum CodingKeys: String, CodingKey {
    case chain, asset, recipient, rates, balance, fee, calculated, received, differences
    case included, excluded, more, plan
    case maximumGasFee = "maximum_gas_fee"
    case expectedGasFee = "expected_gas_fee"
    case payerUnchecked = "payer_unchecked"
    case missingGas = "missing_gas"
  }
  /// Why the amount that arrives differs from balance less fee, in words.
  var differenceReasons: [String] {
    differences.map { code in
      switch code {
      case "addresses_fail": "Some addresses fail and are left out."
      case "token_charges": "The token charges for transfers."
      default: "The network would move another amount."
      }
    }
  }
}

/// Why there is nothing to confirm.
struct SweepProblem: Decodable, Equatable, Sendable {
  var code: String
  var missing: String?
  var quoted: String?
  var cap: String?
}

/// `{"preview": …}` or `{"problem": …, "excluded": […]}`.
struct SweepResponse: Decodable, Sendable {
  var preview: SweepPreview?
  var problem: SweepProblem?
  var excluded: [SweepEntry]?
}

/// The collection on screen: what was chosen and what it would do.
struct SweepReview: Equatable, Sendable {
  var selection: SweepSelection
  var preview: SweepPreview
}

/// Why the chosen collection can't be made, with what was left out.
struct SweepRefusal: Equatable, Sendable {
  var selection: SweepSelection
  var message: String
  /// The address to add coin to, when that is what is missing.
  var fund: String?
  var excluded: [SweepEntry]
}
