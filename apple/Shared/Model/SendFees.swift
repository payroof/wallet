import Foundation

extension SendRun {
  /// What the recipient got so far: the plan's confirmed transfers. Nil when none is.
  func arrived(_ plan: SendPlan) -> String? {
    zip(plan.steps, steps).reduce(nil) { sum, item in
      guard !item.0.kind.isInternal, item.1.state == .confirmed else { return sum }
      return AtomicText.add(sum ?? "0", item.0.amount)
    }
  }
}

extension SendProblem {
  /// A short message for the user. `asset` is what is being sent, `native` the coin
  /// that pays fees on its network.
  func message(asset: WalletAsset, native: WalletAsset?) -> String {
    let coin = native ?? asset
    switch self {
    case .insufficientFunds(let held, _):
      let most = ExactAmount.short(held, decimals: asset.decimals)
      guard AtomicText.compare(held, "0") == 1 else {
        return asset.isNative
          ? "Not enough \(asset.symbol) to cover the network fee."
          : "No \(asset.symbol) to send in this account."
      }
      // A network's coin pays its own transfer fees, so less than it holds can be sent.
      return asset.isNative
        ? "You can send up to \(most) \(asset.symbol): the network fee is paid from the same balance."
        : "You can send up to \(most) \(asset.symbol): that's all this account holds."
    case .noGasPayer(_, let needed):
      return
        "No address holds enough \(coin.symbol) to pay the network fee for these transfers (about \(ExactAmount.rounded(needed, decimals: coin.decimals, rounding: .up)) needed). Add some \(coin.symbol) to one of your addresses."
    case .feeBudget(_, let needed):
      return
        "Your fee budget is too small: one transfer alone needs up to \(ExactAmount.rounded(needed, decimals: coin.decimals, rounding: .up)) \(coin.symbol). Raise it under Advanced."
    case .feeAboveCap:
      return
        "The network fee is above your limit right now. Try again later or raise the limit under Advanced."
    case .noAddresses:
      return "This account has no addresses yet."
    }
  }
}
