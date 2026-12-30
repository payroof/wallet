import XCTest

/// Sends everything an account holds of a network's coin, as a person would, on a real
/// network: opens the wallet, reads its balances, asks for Max, reviews, confirms and
/// follows the transfer to its receipt. Moves real funds, so it only runs when told which
/// wallet, network and recipient to use (see docs/apple.md).
@MainActor
final class LiveSendUITests: XCTestCase {
  private var app: XCUIApplication!
  private let pin = "864200"

  override func setUp() async throws {
    continueAfterFailure = false
    app = XCUIApplication()
  }

  func testEverythingIsSentAndConfirmed() throws {
    let environment = ProcessInfo.processInfo.environment
    guard let words = environment["LIVE_WORDS"], let network = environment["LIVE_NETWORK"],
      let recipient = environment["LIVE_RECIPIENT"]
    else { throw XCTSkip("Set LIVE_WORDS, LIVE_NETWORK and LIVE_RECIPIENT to move real funds") }

    app.launch()
    open(words)
    let card = element("card.0")
    XCTAssertTrue(card.waitForExistence(timeout: 60), "Wallet home did not appear")
    shot("home")
    let update = app.buttons["Update"].firstMatch
    if update.exists {
      update.tap()
      wait(120, "balances are read") { !card.label.contains("Not updated yet") }
    }
    shot("home-updated")

    app.buttons["tab.Send"].tap()
    let networks = button(beginning: "Network: ")
    XCTAssertTrue(networks.waitForExistence(timeout: 10))
    if networks.label != "Network: \(network)" {
      networks.tap()
      let option = button(beginning: network)
      XCTAssertTrue(option.waitForExistence(timeout: 10), "\(network) is not offered")
      shot("networks")
      option.tap()
      wait(10, "\(network) is chosen") { networks.label == "Network: \(network)" }
    }

    let maximum = app.buttons["Send the most possible after network fees"]
    XCTAssertTrue(maximum.waitForExistence(timeout: 60), "The account holds nothing here")
    maximum.tap()
    let address = field("Recipient address")
    XCTAssertTrue(address.waitForExistence(timeout: 180), "Max found nothing to send")
    shot("maximum")
    address.tap()
    address.typeText(recipient)
    let review = app.buttons["Review"]
    XCTAssertTrue(review.waitForExistence(timeout: 10))
    shot("recipient")
    review.tap()

    let confirm = app.buttons["Confirm & sign locally"]
    XCTAssertTrue(confirm.waitForExistence(timeout: 180), "No review")
    shot("review")
    let details = button(beginning: "Details")
    if details.exists {
      details.tap()
      app.swipeUp()
      shot("review-details")
    }
    confirm.tap()
    shot("sending")
    let confirmed = app.staticTexts.matching(NSPredicate(format: "label == 'Transfer confirmed'"))
      .firstMatch
    XCTAssertTrue(confirmed.waitForExistence(timeout: 240), "The transfer was not confirmed")
    shot("confirmed")
    app.buttons["tab.Activity"].tap()
    XCTAssertTrue(app.staticTexts["Activity"].firstMatch.waitForExistence(timeout: 10))
    shot("activity")
  }

  private func open(_ words: String) {
    if app.buttons["Open"].waitForExistence(timeout: 30) {
      app.buttons["Open"].tap()
      let field = element("onboarding.words")
      XCTAssertTrue(field.waitForExistence(timeout: 10))
      field.tap()
      field.typeText(words)
      app.buttons["Continue"].tap()
    }
    XCTAssertTrue(app.buttons["8"].waitForExistence(timeout: 30))
    for digit in pin { app.buttons[String(digit)].tap() }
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

  private func wait(_ timeout: TimeInterval, _ what: String, until done: () -> Bool) {
    let end = Date(timeIntervalSinceNow: timeout)
    while !done(), Date() < end { usleep(500_000) }
    XCTAssertTrue(done(), "Waited in vain until \(what)")
  }

  private func shot(_ name: String) {
    let attachment = XCTAttachment(screenshot: app.screenshot())
    attachment.name = name
    attachment.lifetime = .keepAlways
    add(attachment)
  }
}
