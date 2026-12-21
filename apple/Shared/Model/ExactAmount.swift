import Foundation

/// Exact amounts, as the wallet shows and reads them. The arithmetic and the formats live
/// in the Rust core (`amount`), where they are tested once for every platform: this is the
/// Swift face of it, so views keep their familiar calls and never do money math.
enum ExactAmount {
  /// The most a uint256 holds.
  static let maximum =
    "115792089237316195423570985008687907853269984665640564039457584007913129639935"

  /// What the user typed, read with the device's decimal separator.
  static func userInput(
    _ value: String, decimalSeparator: String = Locale.current.decimalSeparator ?? "."
  ) -> String {
    amountUserInput(value: value, decimalSeparator: decimalSeparator)
  }

  /// A positive typed amount as atomic units. Throws when it is not exact.
  static func atomic(_ value: String, decimals: Int) throws -> String {
    guard let places = UInt8(exactly: decimals) else { throw CocoaError(.coderInvalidValue) }
    return try amountParse(value: value, decimals: places)
  }

  /// The exact decimal text of an atomic amount.
  static func display(_ atomic: String, decimals: Int) -> String {
    guard let places = UInt8(exactly: decimals) else { return atomic }
    return amountDisplay(atomic: atomic, decimals: places)
  }

  /// The same atomic value expressed with more decimals. Exact.
  static func scaled(_ atomic: String, from decimals: Int, to target: Int) -> String {
    guard let from = UInt8(exactly: decimals), let to = UInt8(exactly: target) else {
      return atomic
    }
    return amountScaled(atomic: atomic, from: from, to: to)
  }

  /// Presentation only: rounded toward zero, so a balance or an amount available is
  /// never overstated. `fraction` fixes the number of decimals instead of the policy.
  static func short(_ atomic: String, decimals: Int, fraction: Int? = nil) -> String {
    rounded(atomic, decimals: decimals, rounding: .down, fraction: fraction)
  }

  /// How a presented amount is rounded: toward zero for what is held or available,
  /// away from zero for a maximum such as a fee limit, to the nearest for the rest.
  enum Rounding: String, Sendable {
    case down, up, nearest
  }

  /// The wallet's one way of showing an amount: grouped, with as many decimals as its
  /// size deserves (see the core's `amount::rounded`). "." is the decimal point and a
  /// narrow space separates thousands, whatever the device language.
  static func rounded(
    _ atomic: String, decimals: Int, rounding: Rounding = .nearest, fraction: Int? = nil
  ) -> String {
    guard let places = UInt8(exactly: decimals) else { return atomic }
    return
      (try? amountRounded(
        atomic: atomic, decimals: places, rounding: rounding.rawValue,
        fraction: fraction.flatMap { UInt8(exactly: $0) })) ?? atomic
  }
}
