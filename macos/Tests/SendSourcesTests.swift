import XCTest

@testable import PayroofWallet

/// The core's reports about the sources of a send and a running send decode as the screens
/// expect, and the words shown for findings stay in step with the core's codes.
final class SendSourcesTests: XCTestCase {
  func testRowsCarryRiskAndWhyInWords() throws {
    let json = """
      {"rows":[{"path":"m/44'/60'/0'/1/7","address":"0x00000000000000000000000000000000000000aa",
        "own":false,"balance":"5000000","native":"0","risk":"blocked",
        "reasons":[{"code":"receiver_frozen","level":"blocked","address":"0x1","source":"Circle"},
                   {"code":"payer_unknown","level":"clean","address":"0x1","source":"n"}],
        "overridable":false,"included":false,"decided":false,"planned":false,"skipped":"risk"}],
       "matching":1,
       "summary":{"sources":1,"included":0,"by_risk":{"blocked":1},"selected":"0","total":"5000000"}}
      """
    let view = try SendCoding.decode(SendSourcesView.self, json)
    let row = try XCTUnwrap(view.rows.first)
    XCTAssertEqual(row.risk, .blocked)
    XCTAssertFalse(row.overridable)
    XCTAssertEqual(row.skipped, "risk")
    // Notes about checks that did not apply are not findings.
    XCTAssertEqual(row.findings.count, 1)
    XCTAssertTrue(row.findings[0].text.contains("cannot be sent from"))
    XCTAssertEqual(view.summary.byRisk["blocked"], 1)
    XCTAssertEqual(view.summary.total, "5000000")
  }

  func testTheFilterEncodesWhatTheCoreExpects() throws {
    var filter = SendFilter()
    filter.risk = .flagged
    filter.own = true
    filter.search = ""
    let text = try SendCoding.encode(filter)
    let object = try XCTUnwrap(
      JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any])
    XCTAssertEqual(object["risk"] as? String, "flagged")
    XCTAssertEqual(object["own"] as? Bool, true)
    XCTAssertEqual(object["largest_first"] as? Bool, true)
    XCTAssertNil(object["search"])
    XCTAssertNil(object["included"])
  }

  func testARunningSendDecodes() throws {
    let json = """
      {"total":4,"waiting":1,"sent":1,"confirmed":1,"failed":1,"finished":false,
       "transfers_done":1,"transfers":2,
       "steps":[{"state":"confirmed","detail":"0xaa","nonce":null},
                {"state":"sent","detail":"0xbb","nonce":7},
                {"state":"failed","detail":"the node refused the transaction","nonce":null},
                {"state":"waiting","detail":null,"nonce":null}]}
      """
    let run = try SendCoding.decode(SendRun.self, json)
    XCTAssertEqual(run.transfersDone, 1)
    XCTAssertEqual(run.steps.map(\.hash), ["0xaa", "0xbb", nil, nil])
    XCTAssertEqual(run.steps[1].nonce, 7)
    XCTAssertFalse(run.finished)
  }

  func testSettingsRoundTrip() throws {
    let json = """
      {"min_amounts":{},"gap_limit":500,"scan_batch":50,"max_sources":200,"run_batch":25,
       "max_fee_percent":25,"max_fee_per_gas":null,"max_total_fee":null,"gas_help":true,
       "gas_payers":["m/44'/60'/0'/0/1"]}
      """
    let settings = try SendCoding.decode(SendSettings.self, json)
    XCTAssertEqual(settings.maxSources, 200)
    XCTAssertTrue(settings.gasHelp)
    XCTAssertEqual(settings.gasPayers, ["m/44'/60'/0'/0/1"])
    XCTAssertNil(settings.maxFeePerGas)
  }

  func testTheIndexTotalsDecode() throws {
    let json = """
      [{"chain":"eip155:1","asset":"eip155:1/slip44:60","total":"123450000","addresses":"1532",
        "height":"21000000"}]
      """
    let totals = try SendCoding.decode([HoldingTotal].self, json)
    XCTAssertEqual(totals[0].total, "123450000")
    XCTAssertEqual(totals[0].addresses, "1532")
  }

  func testAPaymentBranchIsNamedAsAllPaymentAddresses() {
    XCTAssertEqual(WalletText.addressName("m/44'/60'/0'/1"), "All payment addresses")
    XCTAssertEqual(WalletText.addressName("m/44'/60'/0'/1/7"), "Payment 7")
    XCTAssertEqual(WalletText.addressName("m/44'/60'/0'/0/2"), "Address 2")
    let card = ProjectCard(slot: 3, label: "A", paths: [])
    XCTAssertEqual(card.paymentRoot, "m/44'/60'/3'/1")
  }

  func testTheSlotOfAPathComesFromItsAccountLevel() {
    XCTAssertEqual(WalletWorker.slot(ofPath: "m/44'/60'/5'/0/1"), 5)
    XCTAssertNil(WalletWorker.slot(ofPath: "m/44'"))
  }
}
