import SwiftUI
import UIKit

/// Hides the keyboard when the user taps anywhere outside a text field, on a screen or
/// in a sheet. Sheets can be presented in a window of their own, so whenever the
/// keyboard appears every window of the scene gets the recognizer. The tap still
/// reaches whatever was tapped. It is only observed.
struct KeyboardDismissal: UIViewRepresentable {
  func makeUIView(context: Context) -> HostView {
    let view = HostView()
    view.isUserInteractionEnabled = false
    return view
  }
  func updateUIView(_ view: HostView, context: Context) {}

  final class HostView: UIView, UIGestureRecognizerDelegate {
    private var observer: NSObjectProtocol?
    private var recognizers: [ObjectIdentifier: UITapGestureRecognizer] = [:]
    override func didMoveToWindow() {
      super.didMoveToWindow()
      if let observer { NotificationCenter.default.removeObserver(observer) }
      observer = nil
      guard window != nil else { return }
      observer = NotificationCenter.default.addObserver(
        forName: UIResponder.keyboardWillShowNotification, object: nil, queue: .main
      ) { [weak self] _ in MainActor.assumeIsolated { self?.watchWindows() } }
    }
    private func watchWindows() {
      // Forget the recognizers of windows that have gone (closed sheets).
      recognizers = recognizers.filter { $0.value.view != nil }
      for window in window?.windowScene?.windows ?? []
      where recognizers[ObjectIdentifier(window)]?.view !== window {
        let recognizer = UITapGestureRecognizer(target: self, action: #selector(tapped(_:)))
        recognizer.cancelsTouchesInView = false
        recognizer.delegate = self
        window.addGestureRecognizer(recognizer)
        recognizers[ObjectIdentifier(window)] = recognizer
      }
    }
    /// Gives up the focus once the touch is delivered: done while it is still handled, that
    /// cancels the gesture of a SwiftUI button under it, and the first tap would do nothing.
    /// A tap that moved the focus to another field leaves it there.
    @objc private func tapped(_ recognizer: UITapGestureRecognizer) {
      let windows = window?.windowScene?.windows ?? []
      guard let focused = windows.lazy.compactMap(\.firstResponder).first else { return }
      Task { @MainActor in _ = focused.resignFirstResponder() }
    }
    /// A tap on a text field moves the focus there instead, also on one that lets touches
    /// through to what is drawn over it.
    func gestureRecognizer(_ recognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool
    {
      // The screen or sheet that was touched, not what lies under it.
      var layer = touch.view
      while let above = layer?.superview, !(above is UIWindow) { layer = above }
      return layer?.textInputs.contains { $0.bounds.contains(touch.location(in: $0)) } != true
    }
    func gestureRecognizer(
      _ recognizer: UIGestureRecognizer,
      shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer
    ) -> Bool { true }
  }
}

extension UIView {
  fileprivate var firstResponder: UIView? {
    isFirstResponder ? self : subviews.lazy.compactMap(\.firstResponder).first
  }
  /// The text fields in this view that can be seen.
  fileprivate var textInputs: [UIView] {
    if isHidden { return [] }
    if self is UITextField || self is UITextView { return [self] }
    return subviews.flatMap(\.textInputs)
  }
}
