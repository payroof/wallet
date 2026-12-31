import XCTest

/// The wallet of a merchant with shops, driven as a person would on real networks: each
/// test is one step of a longer story (connect the shops, let their servers in, send,
/// collect), told what to do by the environment. Between the steps customers pay from
/// elsewhere. The steps move real funds, so each is skipped unless its variables are set
/// (see docs/apple.md).
@MainActor
final class LiveStoresUITests: XCTestCase {
  private var app: XCUIApplication!
  private let pin = "864200"

  override func setUp() async throws {
    continueAfterFailure = false
    app = XCUIApplication()
  }

  // MARK: Steps

  /// Connects account 0 to a project of regular addresses (`LIVE_CONNECT=xpub`), or makes
  /// account 1 and connects it to one of deposit contracts (`create2`).
  func testConnect() throws {
    let kind = try variable("LIVE_CONNECT")
    try open()
    if kind == "create2", !element("card.1").exists {
      element("card.0").swipeLeft()
      app.buttons["New account"].firstMatch.tap()
      XCTAssertTrue(element("card.1").waitForExistence(timeout: 60))
    }
    choose(account: kind == "create2" ? 1 : 0)
    openProject()
    let connect = app.buttons["Connect"].firstMatch
    XCTAssertTrue(connect.waitForExistence(timeout: 10), "The account has a project already")
    connect.tap()
    XCTAssertTrue(app.staticTexts["Connect project"].waitForExistence(timeout: 10))
    let mode = button(beginning: kind == "create2" ? "Deposit contracts" : "Regular addresses")
    XCTAssertTrue(mode.waitForExistence(timeout: 10))
    mode.tap()
    shot("connect")
    // The sheet's button, not the one it covers.
    let connects = app.buttons.matching(NSPredicate(format: "label == 'Connect'"))
    guard let confirm = connects.allElementsBoundByIndex.last(where: \.isHittable) else {
      return XCTFail("The sheet has no Connect")
    }
    confirm.tap()
    // iOS asks once whether the app may reach the server on the Mac.
    let system = XCUIApplication(bundleIdentifier: "com.apple.springboard")
    if system.buttons["Allow"].waitForExistence(timeout: 8) { system.buttons["Allow"].tap() }
    XCTAssertTrue(app.buttons["Pair"].waitForExistence(timeout: 120), "Not connected")
    shot("connected")
  }

  /// Lets the server of a shop in: `LIVE_ACCOUNT` approves the pairing link `LIVE_PAIRING`.
  func testPair() throws {
    let link = try variable("LIVE_PAIRING")
    try open()
    choose(account: try account())
    openProject()
    let pair = app.buttons["Pair"]
    XCTAssertTrue(pair.waitForExistence(timeout: 30))
    pair.tap()
    let field = app.textFields["Pairing link"]
    XCTAssertTrue(field.waitForExistence(timeout: 10))
    field.tap()
    field.typeText(link)
    press(app.buttons["Review"])
    let allow = app.buttons["Allow access"]
    XCTAssertTrue(allow.waitForExistence(timeout: 60), "No request to approve")
    shot("access")
    allow.tap()
    wait(60, "access is given") { !allow.exists }
    shot("paired")
  }

  /// Sends `LIVE_AMOUNT` (a decimal, or `max`) of `LIVE_TOKEN` on `LIVE_NETWORK` from
  /// `LIVE_ACCOUNT` to `LIVE_RECIPIENT`. `LIVE_PAYER` is the derivation path of the address
  /// that pays the gas, `LIVE_LEAVE_OUT` the address to leave out and with `LIVE_ANY_FEE`
  /// an address is used however large a share of it the fee takes. The transfer must be confirmed, or,
  /// with `LIVE_REFUSAL`, be refused in those words.
  func testSend() throws {
    let recipient = try variable("LIVE_RECIPIENT")
    let network = try variable("LIVE_NETWORK")
    let token = try variable("LIVE_TOKEN")
    let sent = try variable("LIVE_AMOUNT")
    try open()
    choose(account: try account())
    refresh()
    app.buttons["tab.Send"].tap()
    pick("Network: ", network)
    pick("Token: ", token)
    if ["LIVE_PAYER", "LIVE_LEAVE_OUT", "LIVE_ANY_FEE"].contains(where: { optional($0) != nil }) {
      advanced()
    }
    if sent == "max" {
      let maximum = app.buttons.matching(
        NSPredicate(
          format: "label BEGINSWITH 'Send the most' OR label BEGINSWITH 'Send everything'")
      ).firstMatch
      reach(maximum, up: false)
      maximum.tap()
    } else {
      let amount = app.textFields["Amount in \(token)"]
      reach(amount, up: false)
      // The token's menu covers the middle.
      for x in [0.1, 0.3, 0.02] where !app.keyboards.firstMatch.exists {
        amount.coordinate(withNormalizedOffset: CGVector(dx: x, dy: 0.5)).tap()
        wait(3, "the keyboard comes", required: false) { app.keyboards.firstMatch.exists }
      }
      app.typeText(sent)
    }
    if let refusal = optional("LIVE_REFUSAL"), sent == "max" { return refused(refusal) }
    let address = field("Recipient address")
    XCTAssertTrue(address.waitForExistence(timeout: 180), "Nothing to send")
    press(address)
    address.typeText(recipient)
    let review = app.buttons["Review"]
    reach(review)
    shot("form")
    press(review)
    if let refusal = optional("LIVE_REFUSAL") { return refused(refusal) }
    confirm("Transfer confirmed")
  }

  /// Collects `LIVE_TOKEN` on `LIVE_NETWORK` from the deposit contracts of `LIVE_ACCOUNT`,
  /// or is refused in the words of `LIVE_REFUSAL`.
  func testCollect() throws {
    let network = try variable("LIVE_NETWORK")
    let token = try variable("LIVE_TOKEN")
    try open()
    choose(account: try account())
    refresh()
    openProject()
    let collect = app.buttons["Collect payments"].firstMatch
    reach(collect)
    shot("payments")
    collect.tap()
    let option = app.buttons.matching(
      NSPredicate(format: "label CONTAINS %@ AND label CONTAINS %@", token, network)
    ).firstMatch
    if !option.waitForExistence(timeout: 5) {
      button(beginning: "Asset").tap()
      XCTAssertTrue(option.waitForExistence(timeout: 10), "\(token) on \(network) is not offered")
    }
    option.tap()
    let preview = app.buttons["Preview"]
    XCTAssertTrue(preview.waitForExistence(timeout: 10))
    preview.tap()
    if let refusal = optional("LIVE_REFUSAL") { return refused(refusal) }
    confirm(nil)
  }

  // MARK: Parts of the steps

  private func advanced() {
    let disclosure = button(beginning: "Advanced")
    reach(disclosure)
    disclosure.tap()
    if let path = optional("LIVE_PAYER") {
      let payer = app.switches["payer.\(path)"]
      wait(180, "the addresses are read") { !app.staticTexts["Reading your addresses…"].exists }
      reach(payer)
      if payer.value as? String != "1" { flip(payer) }
      wait(10, "the payer is chosen") { payer.value as? String == "1" }
      shot("payer")
    }
    if let address = optional("LIVE_LEAVE_OUT") {
      let search = app.textFields["Search an address"]
      reach(search, up: false)
      search.tap()
      search.typeText(address)
      let row = app.switches.matching(NSPredicate(format: "NOT identifier BEGINSWITH 'payer.'"))
        .firstMatch
      XCTAssertTrue(row.waitForExistence(timeout: 30))
      flip(row)
      shot("left-out")
    }
    if optional("LIVE_ANY_FEE") != nil {
      // The first stepper is the largest share a fee may take.
      let increment = app.buttons.matching(
        NSPredicate(format: "label ENDSWITH 'Increment'")
      ).firstMatch
      reach(increment)
      for _ in 0..<20 where increment.isEnabled { increment.tap() }
      XCTAssertFalse(increment.isEnabled, "The share is not at its most")
      shot("any-fee")
    }
  }

  private func confirm(_ done: String?) {
    let confirm = app.buttons["Confirm & sign locally"]
    XCTAssertTrue(confirm.waitForExistence(timeout: 240), "No review")
    shot("review")
    let details = button(beginning: "Details")
    if details.exists {
      details.tap()
      app.swipeUp()
      shot("review-details")
    }
    confirm.tap()
    let confirmed = app.staticTexts.matching(
      NSPredicate(format: "label == %@", done ?? "Transfer confirmed")
    ).firstMatch
    if done != nil {
      XCTAssertTrue(confirmed.waitForExistence(timeout: 300), "Not confirmed")
    } else {
      wait(300, "the collection is carried out") { !confirm.exists }
    }
    shot("confirmed")
    app.buttons["tab.Activity"].tap()
    XCTAssertTrue(app.staticTexts["Activity"].firstMatch.waitForExistence(timeout: 10))
    shot("activity")
  }

  private func refused(_ words: String) {
    let message = app.descendants(matching: .any).matching(
      NSPredicate(format: "label CONTAINS %@", words)
    ).firstMatch
    XCTAssertTrue(message.waitForExistence(timeout: 240), "Not refused with “\(words)”")
    shot("refused")
  }

  private func refresh() {
    let refresh = app.buttons["Refresh"].firstMatch
    XCTAssertTrue(refresh.waitForExistence(timeout: 30))
    refresh.tap()
    wait(5, "the refresh starts", required: false) { !refresh.exists || !refresh.isEnabled }
    wait(240, "balances are read") { refresh.exists && refresh.isEnabled }
    shot("home")
  }

  private func pick(_ kind: String, _ value: String) {
    let menu = button(beginning: kind)
    XCTAssertTrue(menu.waitForExistence(timeout: 10))
    guard menu.label != kind + value else { return }
    menu.tap()
    let option = app.buttons.matching(
      NSPredicate(format: "label == %@ OR label BEGINSWITH %@", value, value + ",")
    ).firstMatch
    XCTAssertTrue(option.waitForExistence(timeout: 10), "\(value) is not offered")
    option.tap()
    wait(10, "\(value) is chosen") { menu.label == kind + value }
  }

  private func openProject() {
    app.buttons["tab.Settings"].tap()
    let row = button(beginning: "Project")
    XCTAssertTrue(row.waitForExistence(timeout: 10))
    row.tap()
  }

  private func choose(account: Int) {
    let card = element("card.\(account)")
    for _ in 0..<6 where card.value as? String != "current" {
      let shown = element("account.dots").value as? String ?? ""
      let position = Int(shown.split(separator: " ").dropFirst().first ?? "") ?? 1
      let current = element("card.\(position - 1)")
      if position - 1 > account { current.swipeRight() } else { current.swipeLeft() }
      wait(3, "the account settles", required: false) { card.value as? String == "current" }
    }
    XCTAssertEqual(card.value as? String, "current", "account \(account) is not chosen")
  }

  private func open() throws {
    let words = try variable("LIVE_WORDS")
    app.launch()
    if app.buttons["Open"].waitForExistence(timeout: 15) {
      app.buttons["Open"].tap()
      let field = element("onboarding.words")
      XCTAssertTrue(field.waitForExistence(timeout: 10))
      field.tap()
      field.typeText(words)
      press(app.buttons["Continue"])
    }
    XCTAssertTrue(app.buttons["8"].waitForExistence(timeout: 30))
    for digit in pin { app.buttons[String(digit)].tap() }
    XCTAssertTrue(element("card.0").waitForExistence(timeout: 60), "Wallet home did not appear")
  }

  // MARK: Helpers

  private func optional(_ name: String) -> String? {
    ProcessInfo.processInfo.environment[name].flatMap { $0.isEmpty ? nil : $0 }
  }

  private func variable(_ name: String) throws -> String {
    guard let value = optional(name) else { throw XCTSkip("Set \(name) to run this step") }
    return value
  }

  private func account() throws -> Int { Int(try variable("LIVE_ACCOUNT")) ?? 0 }

  /// Scrolls until the element can be tapped.
  private func reach(_ element: XCUIElement, up: Bool = true) {
    // The tabs float over the page and would take the tap.
    let floor = app.buttons["tab.Wallet"].frame.minY - 20
    let covered = { floor > 0 && element.frame.maxY > floor && element.frame.minY < floor + 100 }
    for _ in 0..<12 where !(element.exists && element.isHittable) || (up && covered()) {
      if up { app.swipeUp(velocity: .slow) } else { app.swipeDown(velocity: .slow) }
    }
    XCTAssertTrue(element.exists, "\(element) was not found")
  }

  /// Taps an element once it stays in place: a keyboard that comes late moves the form.
  private func press(_ element: XCUIElement) {
    XCTAssertTrue(element.waitForExistence(timeout: 30), "\(element) was not found")
    var frame = CGRect.null
    wait(10, "the form stands still", required: false) {
      defer { frame = element.frame }
      usleep(700_000)
      return element.frame == frame
    }
    element.tap()
  }

  /// A switch is tapped at its knob: its middle is the label.
  private func flip(_ toggle: XCUIElement) {
    toggle.coordinate(withNormalizedOffset: CGVector(dx: 0.93, dy: 0.5)).tap()
  }

  private func button(beginning label: String) -> XCUIElement {
    app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", label)).firstMatch
  }

  private func field(_ label: String) -> XCUIElement {
    app.descendants(matching: .any).matching(
      NSPredicate(
        format: "label == %@ AND (elementType == %d OR elementType == %d)", label,
        XCUIElement.ElementType.textField.rawValue, XCUIElement.ElementType.textView.rawValue)
    ).firstMatch
  }

  private func element(_ id: String) -> XCUIElement {
    app.descendants(matching: .any).matching(identifier: id).firstMatch
  }

  private func wait(
    _ timeout: TimeInterval, _ what: String, required: Bool = true, until done: () -> Bool
  ) {
    let end = Date(timeIntervalSinceNow: timeout)
    while !done(), Date() < end { usleep(300_000) }
    if required { XCTAssertTrue(done(), "Waited in vain until \(what)") }
  }

  private func shot(_ name: String) {
    let attachment = XCTAttachment(screenshot: app.screenshot())
    attachment.name = name
    attachment.lifetime = .keepAlways
    add(attachment)
  }
}
