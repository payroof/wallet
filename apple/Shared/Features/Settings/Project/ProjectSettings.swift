import SwiftUI
import UniformTypeIdentifiers

/// The Project page, for the current account. An account has one project: its addresses
/// are numbered from the same root on every server, so a second project would hand out
/// the same addresses again. The page shows the project and what stands in its way, what
/// its payment addresses hold, its stores, every credential of the project (pairings,
/// stores' keys and created tokens) in one list, and its public details folded away.
struct ProjectSettings: View {
  @Environment(WalletModel.self) private var model
  @State private var connecting = false
  @State private var pairing = false
  @State private var creatingToken = false
  @State private var creatingStore = false
  @State private var connectingStore = false
  @State private var detailsShown = false
  @State private var revoking: AccessGrant?
  @State private var disconnecting: ProjectSummary?
  @State private var importing = false
  /// Which icon started the command running on the project, so only it spins.
  @State private var started: Started?
  private enum Started { case sync, refresh }
  private var project: ProjectSummary? { model.project }
  /// The server no longer accepts this device's credential for the project.
  private var revoked: Bool {
    project.map { model.state.revokedConnections.contains($0.id) } ?? false
  }
  /// Connected, and nothing keeps the project from being used.
  private var usable: Bool {
    project.map { $0.connected && $0.blocked == nil && !$0.unverified && !revoked } ?? false
  }
  private var grantsLoaded: Bool {
    project.map { model.state.grantsConnection == $0.id } ?? false
  }
  /// Commands on one project run one at a time. The rest of the wallet stays usable.
  private func canRun(_ project: ProjectSummary) -> Bool {
    model.canRun(.connection(project.id))
  }
  private func running(_ action: Started) -> Bool {
    started == action && project.map { model.isRunning(.connection($0.id)) } == true
  }
  private func start(_ action: Started, _ command: WalletCommand) {
    started = action
    model.run(command)
  }

  var body: some View {
    Group {
      if let project {
        VStack(alignment: .leading, spacing: 20) {
          header(project)
          ProjectStatus(project: project, revoked: revoked)
          ProjectBalances(project: project, importData: { importing = true })
          if usable {
            stores(project)
            access(project)
          }
          details(project)
        }
      } else {
        // Nothing to manage yet: one centred invitation to connect.
        WalletEmptyState(
          icon: "link", title: "No project", detail: "Accept payments to this account."
        ) {
          VStack(spacing: 10) {
            WalletAction(title: "Connect", icon: "link", expand: false) {
              model.feedback = nil
              connecting = true
            }
            WalletAction(
              title: "Import payment data", icon: "square.and.arrow.down", role: .tertiary,
              expand: false
            ) { importing = true }
            .disabled(!model.canRun(.connecting))
          }
          .disabled(model.busy)
        }
        .frame(maxHeight: .infinity)
      }
    }
    // The project's credentials are listed as soon as the page opens.
    .task(id: usable ? project?.id : nil) { await loadGrants() }
    .paymentFiles(importing: $importing)
    .walletSheet(isPresented: $connecting) {
      ConnectProjectSheet { connecting = false }
    }
    .walletSheet(isPresented: $pairing) {
      PairSheet(project: project?.id ?? "") { pairing = false }
    }
    .walletSheet(isPresented: $creatingToken) {
      if let project {
        NewTokenSheet(project: project) { creatingToken = false }
      }
    }
    .walletSheet(isPresented: $creatingStore) {
      if let project {
        NewStoreSheet(project: project) { creatingStore = false }
      }
    }
    .walletSheet(isPresented: $connectingStore) {
      if let project {
        ConnectStoreSheet(project: project) { connectingStore = false }
      }
    }
    .walletDismissOnLock {
      revoking = nil
      disconnecting = nil
      connecting = false
      pairing = false
      creatingToken = false
      creatingStore = false
      connectingStore = false
      importing = false
    }
    .alert(
      "Disconnect \(disconnecting?.name ?? "project")?",
      isPresented: Binding(get: { disconnecting != nil }, set: { if !$0 { disconnecting = nil } })
    ) {
      Button("Cancel", role: .cancel) { disconnecting = nil }
      Button("Disconnect", role: .destructive) {
        if let item = disconnecting { model.run(.disconnect(item.id)) }
        disconnecting = nil
      }
    } message: {
      Text(
        "This device forgets its access. The project and your addresses stay. Connect again anytime."
      )
    }
    .alert(
      "Revoke access?",
      isPresented: Binding(get: { revoking != nil }, set: { if !$0 { revoking = nil } })
    ) {
      Button("Cancel", role: .cancel) { revoking = nil }
      Button("Revoke", role: .destructive) {
        if let grant = revoking, let project {
          model.run(.revokeGrant(project.id, grant.id))
        }
        revoking = nil
      }
    } message: {
      Text(
        "\(revoking?.name ?? "This credential") loses access to the project. If it's this device's access, connect again afterwards."
      )
    }
  }

  // MARK: Header

  private func header(_ project: ProjectSummary) -> some View {
    let connected = project.connected && !revoked
    return WalletCard(padding: 12) {
      HStack(spacing: 10) {
        projectLabel(project)
        Spacer(minLength: 8)
        if !connected {
          WalletAction(
            title: revoked ? "Reconnect" : "Connect", icon: "arrow.clockwise", expand: false,
            busy: model.isRunning(.connecting), busyTitle: "Connecting…"
          ) {
            model.run(
              .connect(
                ConnectRequest(
                  origin: project.origin, name: project.name, slot: project.slot,
                  mode: project.mode ?? .bip32)))
          }
          .fixedSize()
          .disabled(!model.canRun(.connecting))
        } else {
          WalletIconButton(
            title: "Refresh project", icon: "arrow.down.circle",
            busy: running(.sync), quiet: true
          ) {
            start(.sync, .refreshProject(project.id))
          }
          .help(Self.discovery)
          .disabled(!canRun(project))
        }
        if project.connected {
          WalletIconButton(
            title: "Disconnect", icon: "minus.circle", quiet: true,
            tint: AnyShapeStyle(WalletTheme.danger)
          ) { disconnecting = project }
          .disabled(!canRun(project))
        }
      }
    }
  }

  private func projectLabel(_ item: ProjectSummary) -> some View {
    let trouble = revoked || !item.connected || item.blocked != nil || item.unverified
    let state =
      revoked
      ? "Access revoked"
      : !item.connected
        ? "Not connected"
        : item.unverified
          ? "Not verified yet" : item.blocked != nil ? "Blocked" : item.host
    return HStack(spacing: 8) {
      Circle().fill(trouble ? WalletTheme.warning : WalletTheme.success).frame(width: 8, height: 8)
        .accessibilityHidden(true)
      VStack(alignment: .leading, spacing: 0) {
        Text(item.name).font(.callout.weight(.semibold)).lineLimit(1)
        Text(state)
          .font(.caption).foregroundStyle(trouble ? WalletTheme.warning : WalletTheme.muted)
          .lineLimit(1).truncationMode(.middle)
      }
    }
    .accessibilityElement(children: .combine)
  }

  // MARK: Access

  func access(_ project: ProjectSummary) -> some View {
    VStack(alignment: .leading, spacing: 8) {
      WalletSectionHeader("Access") {
        HStack(spacing: 2) {
          WalletIconButton(title: "New token", icon: "key", quiet: true) {
            creatingToken = true
          }
          WalletIconButton(title: "Pair", icon: "qrcode", quiet: true) { pairing = true }
            .disabled(!model.canRun(.access))
          WalletIconButton(
            title: "Refresh access", icon: "arrow.clockwise",
            busy: running(.refresh), quiet: true
          ) {
            start(.refresh, .grants(project.id))
          }
          .disabled(!canRun(project))
        }
      }
      WalletCard(padding: 12) {
        VStack(alignment: .leading, spacing: 12) {
          if !grantsLoaded {
            Text("…").font(.callout).foregroundStyle(WalletTheme.muted)
          } else if model.state.grants.isEmpty {
            Text("No credentials").font(.callout).foregroundStyle(WalletTheme.muted)
          } else {
            ForEach(model.state.grants) { grant in
              grantRow(grant, project)
              if grant.id != model.state.grants.last?.id { Divider() }
            }
          }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
      }
    }
  }

  func grantRow(_ grant: AccessGrant, _ project: ProjectSummary) -> some View {
    HStack(alignment: .center, spacing: 10) {
      VStack(alignment: .leading, spacing: 6) {
        HStack(spacing: 8) {
          Text(grant.name).font(.callout.weight(.medium)).lineLimit(1)
          if let created = WalletDate.parse(grant.createdAt) {
            Text(WalletFreshness.relative(created)).font(.caption)
              .foregroundStyle(WalletTheme.muted).lineLimit(1)
          }
        }
        WalletFlowLayout(spacing: 6) {
          ForEach(grant.permissions, id: \.self) { raw in
            let permission = APIPermission(rawValue: raw)
            WalletBadge(
              title: permission?.title ?? raw.capitalized, tone: permission?.tone ?? .neutral,
              icon: permission?.icon)
          }
        }
      }
      Spacer(minLength: 8)
      WalletIconButton(
        title: "Revoke \(grant.name)", icon: "xmark.circle", quiet: true,
        tint: AnyShapeStyle(WalletTheme.danger)
      ) { revoking = grant }
      .disabled(!canRun(project))
    }
  }

  // MARK: Details

  /// The project's public facts, folded away.
  private func details(_ project: ProjectSummary) -> some View {
    WalletDisclosure("Details", expanded: $detailsShown) {
      VStack(alignment: .leading, spacing: 8) {
        WalletCard(padding: 0) {
          VStack(alignment: .leading, spacing: 0) {
            PublicValue(label: "Server", value: project.origin)
            Divider()
            PublicValue(label: "Project ID", value: project.projectID)
            Divider()
            PublicValue(label: "Your first address", value: project.merchant)
          }
          .padding(.horizontal, 14).padding(.vertical, 4)
        }
        Text(Self.discovery)
          .font(.caption).foregroundStyle(WalletTheme.muted)
          .fixedSize(horizontal: false, vertical: true)
          .padding(.horizontal, 4)
      }
    }
  }
  /// When the project's payments are looked for. Nothing polls the server in the
  /// background: it only hears from this device when asked.
  static let discovery =
    "Payments are looked for when you connect, with every refresh of this account, and with Refresh project. Nothing checks in the background."

  // MARK: Stores

  /// The project's Stor stores, each a link to its storefront. New store opens the
  /// sheet that creates one, Connect store gives a store made elsewhere (on Stor's page,
  /// or from another device) its URL and KEY. A project can back several stores: each has
  /// its own key and webhook, and its own orders' payment addresses.
  func stores(_ project: ProjectSummary) -> some View {
    let urls = model.state.settings.storeLinks[project.id, default: []]
    return VStack(alignment: .leading, spacing: 8) {
      WalletSectionHeader("Stores", detail: urls.isEmpty ? "" : "\(urls.count)") {
        HStack(spacing: 2) {
          WalletIconButton(title: "Connect store", icon: "link", quiet: true) {
            model.feedback = nil
            connectingStore = true
          }
          .disabled(!canRun(project))
          WalletIconButton(title: "New store", icon: "plus", quiet: true) {
            model.feedback = nil
            creatingStore = true
          }
          .disabled(!canRun(project))
        }
      }
      WalletCard(padding: urls.isEmpty ? 12 : 6) {
        if urls.isEmpty {
          Text("No stores").font(.callout).foregroundStyle(WalletTheme.muted)
            .frame(maxWidth: .infinity, alignment: .leading)
        } else {
          VStack(spacing: 0) {
            ForEach(urls, id: \.self) { url in storeRow(url) }
          }
        }
      }
    }
  }
  func storeRow(_ url: String) -> some View {
    Link(destination: URL(string: url) ?? URL(fileURLWithPath: "/")) {
      HStack(spacing: 10) {
        Image(systemName: "storefront").foregroundStyle(WalletTheme.accent)
          .accessibilityHidden(true)
        Text(StoreLinks.display(url))
          .font(.callout.weight(.medium)).lineLimit(1).truncationMode(.middle)
        Spacer(minLength: 8)
        Image(systemName: "arrow.up.right").font(.caption.weight(.semibold))
          .foregroundStyle(WalletTheme.muted).accessibilityHidden(true)
      }
      .padding(.horizontal, 10).frame(minHeight: WalletMetrics.control + 4)
      .contentShape(Rectangle())
    }
    .buttonStyle(WalletRowButtonStyle())
    .help(url)
  }

  /// Lists the project's credentials. Waits briefly for a command running on the same
  /// project.
  private func loadGrants() async {
    guard let project, usable, !grantsLoaded else { return }
    for _ in 0..<40 where !canRun(project) {
      try? await Task.sleep(for: .milliseconds(150))
      if Task.isCancelled { return }
    }
    guard canRun(project) else { return }
    model.run(.grants(project.id))
  }
}
