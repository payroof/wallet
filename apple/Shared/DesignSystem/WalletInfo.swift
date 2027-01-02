import SwiftUI

/// An explanation that stays out of the way: a small "i" that opens it in a popover.
struct WalletInfo: View {
  let title: String
  let text: String
  @State private var shown = false
  init(_ title: String, _ text: String) {
    self.title = title
    self.text = text
  }
  var body: some View {
    Button {
      shown = true
    } label: {
      Image(systemName: "info.circle").font(.footnote).foregroundStyle(WalletTheme.muted)
        .frame(width: 28, height: 28).contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .help(title)
    .accessibilityLabel("About: \(title)")
    .popover(isPresented: $shown) {
      VStack(alignment: .leading, spacing: 6) {
        Text(title).font(.callout.weight(.semibold))
        Text(text).font(.footnote).foregroundStyle(WalletTheme.muted)
          .fixedSize(horizontal: false, vertical: true)
      }
      .padding(16).frame(width: 290, alignment: .leading)
      .foregroundStyle(WalletTheme.text)
      .presentationCompactAdaptation(.popover)
    }
    .walletDismissOnLock { shown = false }
  }
}
