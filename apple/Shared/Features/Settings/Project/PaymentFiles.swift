import SwiftUI
import UniformTypeIdentifiers

/// The payment data of a project as a file: public data, no token.
struct PaymentDocument: FileDocument {
  static let readableContentTypes: [UTType] = [.json]
  /// More than any export: a file beyond it is not one.
  static let limit = 20_000_000
  var text: String

  init(text: String) { self.text = text }
  init(configuration: ReadConfiguration) throws {
    guard let data = configuration.file.regularFileContents else {
      throw CocoaError(.fileReadCorruptFile)
    }
    text = String(decoding: data, as: UTF8.self)
  }
  func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
    FileWrapper(regularFileWithContents: Data(text.utf8))
  }

  /// The text of a chosen file.
  static func read(_ url: URL) throws -> String {
    let scoped = url.startAccessingSecurityScopedResource()
    defer { if scoped { url.stopAccessingSecurityScopedResource() } }
    let size = try url.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0
    guard size <= limit else { throw CocoaError(.fileReadTooLarge) }
    return try String(contentsOf: url, encoding: .utf8)
  }
}

/// The system's save and open panels for payment data.
private struct PaymentFiles: ViewModifier {
  @Environment(WalletModel.self) private var model
  @Binding var importing: Bool

  func body(content: Content) -> some View {
    content
      .fileExporter(
        isPresented: Binding(
          get: { model.exportedPayments != nil },
          set: { if !$0 { model.exportedPayments = nil } }),
        document: PaymentDocument(text: model.exportedPayments ?? ""), contentType: .json,
        defaultFilename: "payroof-payments"
      ) { result in
        if case .failure = result {
          model.feedback = WalletFeedback(message: "The file could not be saved.", isError: true)
        }
      }
      .fileImporter(isPresented: $importing, allowedContentTypes: [.json]) { result in
        guard case .success(let url) = result else { return }
        do {
          model.run(.importPayments(try PaymentDocument.read(url)))
        } catch {
          model.feedback = WalletFeedback(message: "The file could not be read.", isError: true)
        }
      }
  }
}

extension View {
  func paymentFiles(importing: Binding<Bool>) -> some View {
    modifier(PaymentFiles(importing: importing))
  }
}
