import Foundation

/// Presentation of cached balance age. Values are never recomputed here.
enum WalletFreshness {
  static let staleAfter: TimeInterval = 15 * 60
  static func isStale(_ date: Date, now: Date = Date()) -> Bool {
    now.timeIntervalSince(date) > staleAfter
  }
  static func relative(_ date: Date) -> String {
    date.formatted(.relative(presentation: .named))
  }
}

/// The API's timestamps: ISO 8601 with or without fractional seconds.
enum WalletDate {
  static func parse(_ raw: String) -> Date? {
    (try? Date(raw, strategy: .iso8601)) ?? (try? Date(raw, strategy: fractional))
  }
  private static let fractional = Date.ISO8601FormatStyle(includingFractionalSeconds: true)
}

enum WalletText {
  /// Shortened only for scanning lists. Full values are always one tap away.
  static func short(_ address: String) -> String {
    address.count > 14 ? "\(address.prefix(6))…\(address.suffix(4))" : address
  }
  /// "Address 3" for the account's own addresses (`…'/0/3`), "Payment 3" for those a
  /// Payroof project handed out (`…'/1/3`).
  static func addressName(_ path: String) -> String {
    let parts = path.split(separator: "/")
    // The branch itself stands for all payment addresses together.
    if parts.count == 5, parts.last == "1" { return "All payment addresses" }
    let index = parts.last ?? ""
    return parts.dropLast().last == "1" ? "Payment \(index)" : "Address \(index)"
  }
}

/// Comparison and sums of exact atomic decimal strings, done by the core (no floating
/// point). Nil when a value is not a plain digit string.
enum AtomicText {
  /// -1, 0 or 1.
  static func compare(_ lhs: String, _ rhs: String) -> Int? {
    amountCompare(a: lhs, b: rhs).map(Int.init)
  }
  static func add(_ lhs: String, _ rhs: String) -> String? { amountAdd(a: lhs, b: rhs) }
  static func multiply(_ lhs: String, _ rhs: String) -> String? {
    amountMultiply(a: lhs, b: rhs)
  }
}
