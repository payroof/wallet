import Foundation

/// Collecting from deposit contracts: the preview the chain simulates. It is confirmed
/// and carried out like a send.
extension WalletWorker {
  /// Looks for who paid the addresses, then asks what collecting would do now.
  func collect(_ selection: SweepSelection) async throws -> Outcome {
    struct Payers: Encodable {
      var chain: ChainID
      var endpoint: String
      var asset: AssetID
    }
    struct Request: Encodable {
      var origin: String
      var id: String
      var endpoint: String
      var chain: ChainID
      var asset: AssetID
      var include: [UInt32]
      var exclude: [UInt32]
    }
    struct Scan: Decodable { var finished: Bool }
    let wallet = try unlockedWallet()
    let project = try paymentProject(selection.project)
    guard let asset = snapshot.assets.first(where: { $0.id == selection.asset }),
      let network = snapshot.network(selection.chain),
      let endpoint = await firstReachable(candidates(selection.chain)[...], chain: selection.chain)
    else { throw WalletUserError("No endpoint of this network answers.") }
    // The review on screen stays until the new preview is there.
    snapshot.sweepRefusal = nil
    sendKey = nil
    // Payers not found stay "Not checked": that never stops the owner from collecting.
    let payers = try encode(
      Payers(chain: selection.chain, endpoint: endpoint, asset: selection.asset))
    for _ in 0..<40 {
      let json = try? await background {
        try wallet.payersStep(origin: project.origin, id: project.projectID, requestJson: payers)
      }
      try savePayments()
      guard let json, (try? decode(Scan.self, json))?.finished == false else { break }
    }
    let request = try encode(
      Request(
        origin: project.origin, id: project.projectID, endpoint: endpoint,
        chain: selection.chain, asset: selection.asset, include: selection.include.sorted(),
        exclude: selection.exclude.sorted()))
    let legacy = network.transactionMode.isLegacy
    let response: SweepResponse
    do {
      let json = try await background {
        try wallet.sweepPreview(requestJson: request, legacy: legacy)
      }
      response = try decode(SweepResponse.self, json)
    } catch {
      clearPlan()
      _ = try? wallet.sendConfirm(allow: false)
      throw error
    }
    clearPlan()
    if let preview = response.preview {
      snapshot.plan = preview.plan
      snapshot.planAsset = asset
      snapshot.planEndpoint = endpoint
      planSlot = project.slot
      snapshot.sweep = SweepReview(selection: selection, preview: preview)
    } else if let problem = response.problem {
      snapshot.sweepRefusal = SweepRefusal(
        selection: selection,
        message: problem.message(native: snapshot.nativeAsset(selection.chain)),
        fund: problem.code == "insufficient_gas" ? project.merchant : nil,
        excluded: response.excluded ?? [])
    } else {
      throw CocoaError(.coderInvalidValue)
    }
    return Outcome()
  }
}

extension SweepProblem {
  /// What keeps a collection from being made, in words.
  func message(native: WalletAsset?) -> String {
    func coin(_ atomic: String?) -> String {
      guard let atomic else { return "" }
      guard let native else { return atomic + " atomic units" }
      return ExactAmount.rounded(atomic, decimals: native.decimals, rounding: .up) + " "
        + native.symbol
    }
    return switch code {
    case "factory_missing":
      "The deposit factory isn't deployed on this network, so nothing can be collected here."
    case "factory_mismatch":
      "The contract on this network doesn't match the one this wallet knows. Nothing is signed."
    case "nothing_to_collect": "Nothing to collect."
    case "insufficient_gas":
      "The account's first address needs \(coin(missing)) more to pay the network fee. Add it to the address below."
    case "fee_above_cap": "The network fee is above your fee cap."
    case "fee_budget": "The network fee is above your fee budget."
    default: "Collecting isn't possible right now."
    }
  }
}
