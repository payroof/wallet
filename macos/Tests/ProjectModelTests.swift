import XCTest

@testable import PayroofWallet

final class ProjectModelTests: XCTestCase {
  private let asset: AssetID = "eip155:1/slip44:60"

  func testAProjectSummaryDecodes() throws {
    let json = """
      {"slot":2,"origin":"https://api.example","id":"prj_1","name":"shop","mode":"create2",
       "blocked":{"code":"not_verified","reason":"Not looked at yet"},"unverified":true,
       "merchant":"0x1111111111111111111111111111111111111111","next_address_index":7,"known":2,
       "quota":{"unpaid":1,"unpaid_limit":100,"permanent":0},"chains":[],
       "terms":[{"chain":"eip155:1","from_index":0,"factory":"0x22","fee_bps":100,
                 "fee_recipient":"0x33","acknowledged":true}],
       "fee_warnings":[{"chain":"eip155:1","from_index":5,"old_fee_bps":100,"fee_bps":250,
                        "fee_recipient":null}],
       "check":{"kind":"all","total":10,"done":4,"found":1,"finished":false,"limit":10,
                "started_at":1,"errors":[],"unreadable":[]},
       "connected":true}
      """
    let project = try JSONDecoder().decode(ProjectSummary.self, from: Data(json.utf8))
    XCTAssertEqual(project.id, "https://api.example#prj_1")
    XCTAssertEqual(project.mode, .create2)
    XCTAssertEqual(project.blocked?.code, "not_verified")
    XCTAssertEqual(project.feeWarnings.first?.feeBps, 250)
    XCTAssertEqual(project.check?.fraction, 0.4)
  }

  func testATotalSaysWhatItMayLack() {
    var total = ProjectTotal(
      chain: "eip155:1", asset: asset.rawValue, total: "0", addresses: 0, checkedAt: 10,
      missing: false, stale: 0, unreadable: 0)
    XCTAssertNil(total.caveat)
    total.missing = true
    XCTAssertEqual(total.caveat, "Not all addresses checked")
    total.stale = 1
    XCTAssertEqual(total.caveat, "1 address not updated")
    total.unreadable = 2
    XCTAssertEqual(total.caveat, "2 addresses can't be read")
  }

  func testAnUnknownPayerIsNeverClean() throws {
    func state(checked: Bool, risk: String) throws -> PayerState {
      let json = """
        {"index":1,"address":"0x1","amount":"5","fee":"0","payer_checked":\(checked),
         "risk":"\(risk)","reasons":[],"left":null}
        """
      return try JSONDecoder().decode(SweepEntry.self, from: Data(json.utf8)).payerState
    }
    XCTAssertEqual(try state(checked: false, risk: "clean"), .notChecked)
    XCTAssertEqual(try state(checked: true, risk: "clean"), .clean)
    XCTAssertEqual(try state(checked: false, risk: "flagged"), .risk)
    XCTAssertEqual(PayerState.notChecked.title, "Not checked")
  }

  func testFeeRatesReadAsPercentages() {
    XCTAssertEqual(FeeRate.text(0), "0%")
    XCTAssertEqual(FeeRate.text(100), "1%")
    XCTAssertEqual(FeeRate.text(250), "2.5%")
    XCTAssertEqual(FeeRate.text(5), "0.05%")
  }

  func testAChoiceAboutAnAddressReplacesTheEarlierOne() {
    var selection = SweepSelection(project: "p", chain: "eip155:1", asset: asset)
    selection = selection.taking(3, false)
    XCTAssertEqual(selection.exclude, [3])
    selection = selection.taking(3, true)
    XCTAssertEqual(selection.include, [3])
    XCTAssertTrue(selection.exclude.isEmpty)
  }

  private func state(mode: ProjectMode, checkedAt: UInt64?) throws -> WalletSnapshot {
    let json = """
      {"slot":0,"origin":"https://api.example","id":"p","name":"shop","mode":"\(mode.rawValue)",
       "unverified":false,"merchant":"0x1","next_address_index":1,"known":1,"chains":[],
       "terms":[],"fee_warnings":[],"connected":true}
      """
    var state = WalletSnapshot()
    state.settings.assets = [
      WalletAsset(id: asset, symbol: "ETH", decimals: 18, color: "ocean")
    ]
    state.settings.networks = [
      WalletNetwork(
        id: "eip155:1", name: "Ethereum", transactionMode: .eip1559,
        endpoints: [RPCEndpoint(name: "A", url: "https://a.example")],
        endpoint: "https://a.example", enabled: true, color: "ocean")
    ]
    state.settings.balances[
      LocalSettings.balanceKey(path: "m/44'/60'/0'/0/0", asset: asset)] = CachedBalance(
        atomic: "3", date: .now)
    let project = try JSONDecoder().decode(ProjectSummary.self, from: Data(json.utf8))
    state.paymentProjects = [project]
    state.projectTotals[project.id] = [
      ProjectTotal(
        chain: "eip155:1", asset: asset.rawValue, total: "10", addresses: 1,
        checkedAt: checkedAt, missing: false, stale: 0, unreadable: 0)
    ]
    return state
  }

  private let account = ProjectCard(slot: 0, label: "A", paths: ["m/44'/60'/0'/0/0"])

  func testPaymentAddressesCountInTheBalanceButDepositsCannotBeSent() throws {
    for (mode, spendable) in [(ProjectMode.bip32, "13"), (.create2, "3")] {
      let holding = try XCTUnwrap(
        WalletPortfolio.holdings(state(mode: mode, checkedAt: 100), account: account).first)
      XCTAssertEqual(holding.total, "13")
      XCTAssertEqual(holding.spendable, spendable)
      XCTAssertEqual(holding.checked, Date(timeIntervalSince1970: 100))
    }
  }

  func testATotalThatWasNeverReadIsNotCounted() throws {
    let holding = try XCTUnwrap(
      WalletPortfolio.holdings(state(mode: .bip32, checkedAt: nil), account: account).first)
    XCTAssertEqual(holding.total, "3")
    XCTAssertNil(holding.payments)
  }
}
