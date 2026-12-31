import Foundation

/// What a plan step does on chain (the core's `kind`).
enum PlanStepKind: String, Codable, Sendable {
  case transfer
  case topUp = "top_up"
  case authorization
  case permit
  case transferFrom = "transfer_from"
  /// The factory moving deposits to the account.
  case sweep
  /// Fee plumbing, not a payment to the recipient: shown small in Activity.
  var isInternal: Bool { self == .topUp || self == .permit }
}

struct PlanParty: Codable, Equatable, Sendable {
  var path: String
  var address: String
}

/// One leg: an address that sends part of the amount to the recipient.
struct PlanSource: Codable, Equatable, Sendable {
  var path: String
  var address: String
  var amount: String
}

struct PlanStep: Codable, Equatable, Sendable {
  var kind: PlanStepKind
  /// Who signs the transaction and pays its gas.
  var payerPath: String
  var payer: String
  /// Whose funds move. The payer for `transfer` and `top_up`.
  var ownerPath: String
  var owner: String
  var to: String
  var amount: String
  var gasLimit: String
  var maximumFee: String
  /// Indexes of the steps that must be confirmed first.
  var after: [Int]
  /// Whether the chain already simulated this call while planning. Otherwise it is
  /// simulated right before it is signed.
  var simulated: Bool
  enum CodingKeys: String, CodingKey {
    case kind, payer, owner, to, amount, after, simulated
    case payerPath = "payer_path"
    case ownerPath = "owner_path"
    case gasLimit = "gas_limit"
    case maximumFee = "maximum_fee"
  }
  /// Someone other than the owner pays this step's gas.
  var sponsored: Bool { payerPath != ownerPath }
}

/// A source the plan leaves out, and why.
struct PlanSkipped: Codable, Equatable, Sendable {
  var path: String
  var address: String
  var reason: String
  /// The reason in words for the user.
  var text: String {
    switch reason {
    case "excluded": "Left out by you"
    case "risk": "Held back by screening"
    case "below_minimum": "Too small to move"
    case "fee_too_high": "The fee would cost too much of it"
    case "no_gas": "No address can pay its network fee"
    case "over_budget": "Over your fee budget"
    case "would_revert": "The network says it would fail"
    case "is_recipient": "This is the recipient"
    default: reason
    }
  }
}

/// The core's reviewed plan for a send (see "Send plan" in docs/architecture.md).
struct SendPlan: Codable, Equatable, Sendable {
  var network: ChainID
  var asset: AssetID
  var recipient: String
  var amount: String
  var mode: TransactionMode
  var maxFeePerGas: String
  var maximumFee: String
  var expectedFee: String
  /// The addresses paying gas for others.
  var gasPayers: [PlanParty]
  var sources: [PlanSource]
  var steps: [PlanStep]
  var skipped: [PlanSkipped]
  enum CodingKeys: String, CodingKey {
    case network, asset, recipient, amount, mode, sources, steps, skipped
    case maxFeePerGas = "max_fee_per_gas"
    case maximumFee = "maximum_fee"
    case expectedFee = "expected_fee"
    case gasPayers = "gas_payers"
  }
  /// Collects from deposit contracts instead of sending.
  var isSweep: Bool { steps.contains { $0.kind == .sweep } }
  /// More than a plain transfer: several legs, a gas payer, or any extra step.
  var needsFlow: Bool {
    steps.count > 1 || steps.contains { $0.sponsored } || sources.count > 1
  }
  /// Transfers to the recipient: what the user counts as "transfers".
  var transfers: Int { sources.count }
  /// Sources held back by screening.
  var heldBack: Int { skipped.filter { $0.reason == "risk" }.count }
}

/// The most an account can send of one asset (atomic units), as the core plans it: for
/// a network's coin, what is left after each address's transfer fee.
struct SendLimit: Equatable, Sendable {
  var slot: UInt32
  var asset: AssetID
  var atomic: String
  /// More payment addresses hold some than one send draws on: send again for the rest.
  var more = false
}

/// How much to send. Typed text never gets past the form: only exact atomic units do.
enum SendAmount: Equatable, Sendable {
  case everything
  case atomic(String)
}

/// Why the core could not make a plan.
enum SendProblem: Decodable, Equatable, Sendable {
  /// `gas`: the account holds enough, but nobody can pay the gas of the rest. The coin the
  /// first of those addresses lacks.
  case insufficientFunds(held: String, needed: String, gas: String? = nil)
  case noGasPayer(held: String, needed: String)
  case feeBudget(budget: String, needed: String)
  /// There is some, but moving any of it costs too large a share of it.
  case notWorthFee(held: String)
  case feeAboveCap(quoted: String, cap: String)
  case noAddresses
  private enum Keys: String, CodingKey { case code, held, needed, gas, budget, quoted, cap }
  init(from decoder: Decoder) throws {
    let values = try decoder.container(keyedBy: Keys.self)
    func text(_ key: Keys) throws -> String { try values.decode(String.self, forKey: key) }
    switch try values.decode(String.self, forKey: .code) {
    case "insufficient_funds":
      self = .insufficientFunds(
        held: try text(.held), needed: try text(.needed),
        gas: try values.decodeIfPresent(String.self, forKey: .gas))
    case "no_gas_payer": self = .noGasPayer(held: try text(.held), needed: try text(.needed))
    case "fee_budget": self = .feeBudget(budget: try text(.budget), needed: try text(.needed))
    case "not_worth_fee": self = .notWorthFee(held: try text(.held))
    case "fee_above_cap": self = .feeAboveCap(quoted: try text(.quoted), cap: try text(.cap))
    case "no_addresses": self = .noAddresses
    default:
      throw DecodingError.dataCorruptedError(
        forKey: .code, in: values, debugDescription: "unknown problem")
    }
  }
}

/// `{"plan": …, "more": …}` or `{"problem": …}`. Exactly one.
enum SendPlanResponse: Decodable, Sendable {
  /// `more`: sending everything left payment addresses unread: send again for the rest.
  /// `payerUnchecked`: addresses it draws on whose payers are not all known.
  case plan(SendPlan, more: Bool, payerUnchecked: Int)
  case problem(SendProblem)
  private enum Keys: String, CodingKey {
    case plan, problem, more
    case payerUnchecked = "payer_unchecked"
  }
  init(from decoder: Decoder) throws {
    let values = try decoder.container(keyedBy: Keys.self)
    if let plan = try values.decodeIfPresent(SendPlan.self, forKey: .plan) {
      self = .plan(
        plan, more: try values.decodeIfPresent(Bool.self, forKey: .more) ?? false,
        payerUnchecked: try values.decodeIfPresent(Int.self, forKey: .payerUnchecked) ?? 0)
    } else {
      self = .problem(try values.decode(SendProblem.self, forKey: .problem))
    }
  }
}

/// Why a step of a running send failed (the core's `reason`).
enum SendFailure: String, Decodable, Sendable {
  case wouldFail = "would_fail"
  case paysLess = "pays_less"
  case noCoin = "no_coin"
  case refused, replaced, reverted
  var text: String {
    switch self {
    case .wouldFail: "the network says it would fail"
    case .paysLess: "less would arrive than you reviewed"
    case .noCoin: "not enough coin for the network fee"
    case .refused: "the network didn't take it"
    case .replaced: "another transaction took its place"
    case .reverted: "it failed on the network"
    }
  }
}

/// Where one step of a running send stands.
struct SendStepState: Decodable, Equatable, Sendable {
  enum Stage: String, Decodable, Sendable {
    case waiting, sent, confirmed, failed, skipped
    /// How Activity lists the step's transaction.
    var transferStatus: String {
      switch self {
      case .confirmed: "confirmed"
      case .failed: "failed"
      case .waiting, .sent, .skipped: "pending"
      }
    }
  }
  var state: Stage
  /// Its transaction, once one is signed.
  var hash: String?
  /// The payer's nonce the transaction uses.
  var nonce: UInt64?
  var reason: SendFailure?
}

/// The standing of a running send.
struct SendRun: Decodable, Equatable, Sendable {
  var total: Int
  var waiting: Int
  var sent: Int
  var confirmed: Int
  var failed: Int
  var finished: Bool
  var transfersDone: Int
  var transfers: Int
  var steps: [SendStepState]
}

extension SendRun {
  /// The standing of a send that is about to start: nothing done yet.
  static func starting(_ plan: SendPlan) -> SendRun {
    SendRun(
      total: plan.steps.count, waiting: plan.steps.count, sent: 0, confirmed: 0, failed: 0,
      finished: false, transfersDone: 0, transfers: plan.transfers, steps: [])
  }
}
