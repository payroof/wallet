import Foundation

/// The state behind the send options: the user's send settings, the sources the
/// core has read (to include or leave out), and the screening list. It decides nothing
/// about money: which sources are used, what is dust and who is risky all come from the
/// core.
@MainActor @Observable final class SendOptionsModel {
  private(set) var settings: SendSettings?
  private(set) var entries: [ScreeningEntry] = []
  private(set) var view: SendSourcesView?
  private(set) var payers: [SendPayer] = []
  private(set) var filter = SendFilter()
  private(set) var loading = false
  /// A failure to show.
  var message: String?

  @ObservationIgnored private let worker: WalletWorker
  @ObservationIgnored private var work: Task<Void, Never>?
  /// What the sources were read for, to read them again after the screening list changed.
  @ObservationIgnored private var context: (UInt32, AssetID, String, String)?

  init(worker: WalletWorker) { self.worker = worker }

  private static let failure = "Couldn't read your addresses. Check the network and try again."

  /// Reads the settings, the list and the account's sources for this send.
  func open(slot: UInt32, asset: AssetID, endpoint: String, recipient: String) {
    work?.cancel()
    context = (slot, asset, endpoint, recipient)
    loading = true
    message = nil
    work = Task {
      defer { loading = false }
      settings = try? await worker.sendSettings()
      entries = (try? await worker.screeningEntries()) ?? []
      do {
        try await worker.loadSources(
          slot: slot, assetID: asset, endpoint: endpoint, recipient: recipient)
        view = try await worker.sendSources(filter)
        payers = try await worker.sendPayers()
      } catch {
        if !(error is CancellationError) { message = Self.failure }
      }
    }
  }

  func apply(_ filter: SendFilter) {
    guard filter != self.filter else { return }
    self.filter = filter
    Task { await refresh() }
  }

  func refresh() async {
    do { view = try await worker.sendSources(filter) } catch { message = Self.failure }
  }

  /// Includes or leaves out one source. Screening's decision comes back by clearing it.
  func toggle(_ row: SendSource) {
    Task {
      do {
        try await worker.sendChoose(path: row.path, included: !row.included)
        await refresh()
      } catch { message = Self.failure }
    }
  }

  /// Returns a source to what screening decided.
  func reset(_ row: SendSource) {
    Task {
      do {
        try await worker.sendChoose(path: row.path, included: nil)
        await refresh()
      } catch { message = Self.failure }
    }
  }

  /// Includes or leaves out everything the current filter shows.
  func chooseShown(_ included: Bool) {
    var all = filter
    all.offset = 0
    all.limit = 0
    Task {
      do {
        _ = try await worker.sendChooseMatching(all, included: included)
        await refresh()
      } catch { message = Self.failure }
    }
  }

  /// Adds an address to those that pay the network fee on this network, or takes it out.
  func setPayer(_ path: String, pays: Bool, chain: ChainID, slot: UInt32) {
    var paths = (settings?.payers(chain: chain, slot: slot) ?? []).filter { $0 != path }
    if pays { paths.append(path) }
    edit([
      "op": .text("set_gas_payers"), "chain": .text(chain.rawValue), "slot": .number(Int(slot)),
      "paths": .list(paths),
    ])
  }

  func edit(_ change: [String: SendEditValue]) {
    Task {
      do { settings = try await worker.sendEdit(change) } catch {
        message = "That value isn't valid."
      }
    }
  }

  /// Both fee limits at once, in wei: the core keeps them together.
  func setFeeLimits(perGas: String?, total: String?) {
    edit([
      "op": .text("fee_limits"), "max_fee_per_gas": perGas.map { .text($0) } ?? .none,
      "max_total_fee": total.map { .text($0) } ?? .none,
    ])
  }

  /// Returns the settings to automatic. The screening list stays.
  func restore() { edit(["op": .text("reset")]) }

  func screening(_ change: [String: SendEditValue]) {
    Task {
      do {
        let report = try await worker.screeningEdit(change)
        entries = try await worker.screeningEntries()
        if report.report.invalid > 0 {
          message = "\(report.report.invalid) lines were not addresses and were skipped."
        }
        // Screening judges every source again with the new list.
        if let (slot, asset, endpoint, recipient) = context {
          open(slot: slot, asset: asset, endpoint: endpoint, recipient: recipient)
        }
      } catch { message = "That isn't a valid address." }
    }
  }

  /// Forgets what was read: the session ends with the screen.
  func close() {
    work?.cancel()
    view = nil
    payers = []
    message = nil
  }
}
