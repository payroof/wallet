import XCTest

@testable import PayroofWallet

final class SendDraftTests: XCTestCase {
  private let chain: ChainID = "eip155:1"
  private var coin: WalletAsset {
    WalletAsset(id: .native(on: chain), symbol: "ETH", decimals: 18, color: "ocean")
  }
  private var token: WalletAsset {
    WalletAsset(
      id: "eip155:1/erc20:0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48", symbol: "USDC",
      decimals: 6, color: "teal")
  }

  private func draft(
    asset: WalletAsset? = nil, amount: String = "", recipient: String = "",
    hidden: [AssetID] = [], limit: SendLimit? = nil
  ) -> SendDraft {
    var state = WalletSnapshot()
    state.settings.assets = [coin, token]
    state.settings.hiddenAssets = hidden
    let account = ProjectCard(slot: 0, label: "Main", paths: ["m/44'/60'/0'/0/0"])
    return SendDraft(
      state: state, account: account, addresses: [:], sendLimit: limit,
      assetID: (asset ?? coin).id, amount: amount, recipient: recipient, recentPick: nil)
  }

  func testRecipientChecks() {
    XCTAssertNil(draft(recipient: "0xabc").recipientError, "Still being typed")
    XCTAssertNotNil(draft(recipient: "hello").recipientError)
    XCTAssertNotNil(draft(recipient: "0x" + String(repeating: "0", count: 40)).recipientError)
    let valid = draft(recipient: " 0x" + String(repeating: "a", count: 40) + " ")
    XCTAssertTrue(valid.recipientValid)
    XCTAssertNil(valid.recipientError)
  }

  func testTheTokensOwnContractIsNoRecipient() {
    let contract = "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48"
    let lost = draft(asset: token, amount: "1", recipient: contract)
    XCTAssertFalse(lost.recipientValid)
    XCTAssertFalse(lost.valid)
    XCTAssertEqual(lost.recipientError, "This is the USDC contract. Tokens sent to it are lost.")
    XCTAssertTrue(draft(recipient: contract).recipientValid, "Coin can be sent to a contract")
  }

  func testAFeeAboveWhatArrivesIsToldFromPricesOrTheCoinItself() {
    var state = WalletSnapshot()
    state.settings.assets = [coin, token]
    XCTAssertTrue(state.feeOutweighs("5", amount: "5", asset: coin))
    XCTAssertFalse(state.feeOutweighs("5", amount: "6", asset: coin))
    XCTAssertFalse(state.feeOutweighs("5", amount: "1", asset: token), "No prices")
    state.settings.prices[coin.id] = CachedPrice(usd: "3000", date: Date())
    state.settings.prices[token.id] = CachedPrice(usd: "1", date: Date())
    // 0.001 ETH is 3 USD.
    XCTAssertTrue(state.feeOutweighs("1000000000000000", amount: "2900000", asset: token))
    XCTAssertFalse(state.feeOutweighs("1000000000000000", amount: "3100000", asset: token))
  }

  func testReviewAsksForAtomicUnitsOrEverything() {
    XCTAssertEqual(draft(amount: "0.8").sendAmount, .atomic("800000000000000000"))
    XCTAssertEqual(draft(asset: token, amount: "5").sendAmount, .atomic("5000000"))
    for text in ["", "0", "1.2.3"] { XCTAssertNil(draft(amount: text).sendAmount) }
    XCTAssertNil(draft(asset: token, amount: "0.0000001").sendAmount, "More decimals than it has")
    let limit = SendLimit(slot: 0, asset: token.id, atomic: "5000000")
    XCTAssertEqual(draft(asset: token, amount: "5", limit: limit).sendAmount, .everything)
    XCTAssertNil(draft(asset: token, amount: "6", limit: limit).sendAmount)
  }

  func testAmountChecks() {
    XCTAssertFalse(draft(amount: "").amountInvalid)
    XCTAssertTrue(draft(amount: "1.2.3").amountInvalid)
    XCTAssertTrue(draft(asset: token, amount: "0.0000001").amountInvalid, "More decimals than USDC")
    XCTAssertFalse(draft(asset: token, amount: "0.000001").amountInvalid)
    XCTAssertEqual(draft(asset: token, amount: "1.5").atomicAmount, "1500000")
  }

  func testLimitCapsTheAmount() {
    let limit = SendLimit(slot: 0, asset: coin.id, atomic: "1000000000000000000")
    XCTAssertTrue(draft(amount: "2", limit: limit).exceedsAvailable)
    XCTAssertFalse(draft(amount: "1", limit: limit).exceedsAvailable)
    let other = SendLimit(slot: 1, asset: coin.id, atomic: "1")
    XCTAssertFalse(draft(amount: "2", limit: other).exceedsAvailable, "Another account's limit")
  }

  func testTheLimitCountsMoreThanTheLastBalanceRead() {
    var state = WalletSnapshot()
    state.settings.assets = [coin]
    state.settings.networks = [
      WalletNetwork(
        id: chain, name: "Ethereum", transactionMode: .eip1559,
        endpoints: [RPCEndpoint(name: "A", url: "https://a.example")],
        endpoint: "https://a.example", enabled: true, color: "ocean")
    ]
    let path = "m/44'/60'/0'/0/0"
    state.settings.balances[LocalSettings.balanceKey(path: path, asset: coin.id)] = CachedBalance(
      atomic: "5", date: Date())
    let account = ProjectCard(slot: 0, label: "Main", paths: [path])
    func draft(_ limit: SendLimit?) -> SendDraft {
      SendDraft(
        state: state, account: account, addresses: [:], sendLimit: limit, assetID: coin.id,
        amount: "0.000000000000000008", recipient: "", recentPick: nil)
    }
    XCTAssertTrue(draft(nil).exceedsAvailable)
    XCTAssertFalse(draft(SendLimit(slot: 0, asset: coin.id, atomic: "9")).exceedsAvailable)
  }

  func testHiddenTokensAreNotOfferedUnlessSelected() {
    XCTAssertEqual(draft(hidden: [token.id]).sendTokens.map(\.id), [coin.id])
    XCTAssertEqual(
      draft(asset: token, hidden: [token.id]).sendTokens.map(\.id), [coin.id, token.id])
  }
}
