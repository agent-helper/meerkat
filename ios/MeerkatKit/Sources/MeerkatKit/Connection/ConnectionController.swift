import Foundation
import Observation

/// The phone's one connection to its paired computer: pairing from a scanned
/// code, reconnecting, and what the screen shows meanwhile.
@MainActor
@Observable
public final class ConnectionController {
    public private(set) var phase: ConnectionPhase
    public private(set) var currentRoute: HostRoute = .unknown
    /// Public Ed25519 identity, suitable for a private relay operator allowlist.
    public private(set) var localEndpointID: String?
    public var activeHostID: String? { record?.id }
    public private(set) var supportsGithub = false
    public private(set) var authenticatedRole: HostRole?
    /// The connected Host's last authenticated report about this device's relay grant.
    public private(set) var managedRelayReady: Bool?
    public var canManageHost: Bool {
        if case .connected = phase { return authenticatedRole == .owner }
        return false
    }
    public private(set) var pairingFailure: PairingFailure?
    public private(set) var savedHosts: [PairingRecord]
    /// A read failure is not first launch. Keep it visible and fence provisioning.
    public private(set) var credentialStorageFailed = false
    public let notifications = AttentionToasts()
    public let conversationDrafts = ConversationDraftStore()
    public let bridge: BridgeClient
    /// Each Agent's plan usage on the connected computer, asked for while it shows.
    public let accountUsage: AccountUsage
    public private(set) var showExternalSessions: Bool
    public private(set) var hiddenSessionSources: SessionSourceFilter
    public var sessionSourceFilter: SessionSourceFilter { showExternalSessions ? hiddenSessionSources : .all }
    @ObservationIgnored private let visibilityDefaults: UserDefaults?
    private static let showExternalSessionsKey = "showExternalSessions"
    private static let hiddenSessionSourcesKey = "hiddenSessionSources"
    public private(set) var catalog: CatalogProjects
    @ObservationIgnored public private(set) var catalogCache: CatalogCache
    /// Why the catalog subscription ended, shown with a retry; nil while it holds.
    public private(set) var catalogUpdateError: String?
    /// The catalog subscription of the current connection; see `watchCatalog()`.
    @ObservationIgnored private var catalogUpdates: Task<Void, Never>?

    public static let retryDelays: [Duration] = [.seconds(1), .seconds(2), .seconds(5)]
    /// Between automatic tries while disconnected, after the retries above.
    nonisolated public static let waitInterval: Duration = .seconds(3)
    /// How long resuming after the background goes unshown before it reads as connecting.
    nonisolated public static let resumeGrace: Duration = .milliseconds(1500)

    @ObservationIgnored private let store: CredentialStore
    @ObservationIgnored private let cacheForHost: @MainActor (String) -> CatalogCache
    @ObservationIgnored private let peerConnector: any PeerConnecting
    @ObservationIgnored private var peerEpoch: String?
    @ObservationIgnored private var peerRouteToken: UUID?
    @ObservationIgnored private let pathMonitor: NetworkPathMonitoring
    @ObservationIgnored private var device: DeviceInfo
    @ObservationIgnored private let sleep: @Sendable (Duration) async throws -> Void

    @ObservationIgnored private var record: PairingRecord?
    @ObservationIgnored private var transport: Transport?
    @ObservationIgnored var work: Task<Void, Never>?
    /// Bumped whenever the current operation is abandoned; late results from
    /// an older generation are dropped.
    @ObservationIgnored private var generation = 0
    /// Where a failed or cancelled pairing goes back to.
    @ObservationIgnored private var phaseBeforePairing: ConnectionPhase?
    @ObservationIgnored private var endedByBye = false
    /// Set by `deactivate()`: the next `activate()` is a return to the foreground.
    @ObservationIgnored private var wasInBackground = false
    private var isResuming: Bool {
        if case .resuming = phase { return true }
        return false
    }

    public init(store: CredentialStore, device: DeviceInfo,
                pathMonitor: NetworkPathMonitoring = SystemPathMonitor(), peerConnector: any PeerConnecting = PeerConnector(),
                cacheForHost: @escaping @MainActor (String) -> CatalogCache = { CatalogCache.forHost($0) },
                visibilityDefaults: UserDefaults? = nil,
                sleep: @escaping @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) }) {
        let client = BridgeClient()
        bridge = client
        accountUsage = AccountUsage(send: { try await client.send($0) })
        self.store = store
        self.cacheForHost = cacheForHost
        self.peerConnector = peerConnector
        self.pathMonitor = pathMonitor
        self.device = device
        self.sleep = sleep
        self.visibilityDefaults = visibilityDefaults
        let showExternal = visibilityDefaults?.object(forKey: Self.showExternalSessionsKey) as? Bool ?? true
        let hiddenSources = SessionSourceFilter(rawValue: visibilityDefaults?.integer(forKey: Self.hiddenSessionSourcesKey) ?? 0)
            .intersection(.all)
        showExternalSessions = showExternal
        hiddenSessionSources = hiddenSources
        do {
            let configuration = try store.loadConfiguration()
            let hosts = Self.disconnectedRecords(configuration.records)
            savedHosts = hosts
            record = hosts.first { $0.id == configuration.selectedHostID }
        } catch {
            Log.connection.error("Couldn't read the pairing record: \(String(describing: error), privacy: .public)")
            savedHosts = []
            credentialStorageFailed = true
        }
        phase = record.map { .connecting(hostName: $0.displayName) } ?? .unpaired(nil)
        let filter = showExternal ? hiddenSources : .all
        let cache = (record.map { cacheForHost($0.id) } ?? CatalogCache()).scoped(to: filter)
        catalogCache = cache
        catalog = CatalogProjects(cache: cache, sourceFilter: filter, send: { try await client.send($0) })
    }

    public func setShowExternalSessions(_ show: Bool) {
        let previous = sessionSourceFilter
        showExternalSessions = show
        visibilityDefaults?.set(show, forKey: Self.showExternalSessionsKey)
        updateCatalogFilter(previous: previous)
    }

    public func setSessionSources(_ sources: SessionSourceFilter, visible: Bool) {
        let previous = sessionSourceFilter
        let sources = sources.intersection(.all)
        if visible { hiddenSessionSources.subtract(sources) }
        else { hiddenSessionSources.formUnion(sources) }
        visibilityDefaults?.set(hiddenSessionSources.rawValue, forKey: Self.hiddenSessionSourcesKey)
        updateCatalogFilter(previous: previous)
    }

    private func updateCatalogFilter(previous: SessionSourceFilter) {
        guard previous != sessionSourceFilter else { return }
        catalogUpdates?.cancel()
        catalogUpdates = nil
        catalogUpdateError = nil
        notifications.reset()
        notifications.setViewedSession(nil)
        replaceCatalog(for: record)
        if case .connected = phase { watchCatalog() }
    }

    private static func disconnectedRecords(_ records: [PairingRecord]) -> [PairingRecord] {
        records.map { record in
            var record = record
            record.lastRoute = .unknown
            return record
        }
    }

    public func retryCredentialStorage() {
        do {
            apply(try store.loadConfiguration())
        } catch {
            credentialStorageFailed = true
            Log.connection.error("Couldn't read the pairing configuration: \(String(describing: error), privacy: .public)")
        }
    }

    private func apply(_ configuration: PairingConfiguration) {
        savedHosts = Self.disconnectedRecords(configuration.records)
        credentialStorageFailed = false
        activate(savedHosts.first { $0.id == configuration.selectedHostID })
    }

    /// Refreshes the system device information when the app returns to the foreground.
    /// A changed name is sent immediately by a new authenticated connection.
    public func updateDeviceInfo(_ device: DeviceInfo) {
        guard device != self.device else { return }
        self.device = device
        guard record != nil else { return }
        switch phase {
        case .connected, .connecting, .disconnected:
            startConnecting()
        case .resuming:
            startConnecting(resuming: true)
        case .unpaired, .pairing: break
        }
    }

    // MARK: Pairing

    /// Pairs with the computer in a scanned code. Ignored unless the screen
    /// offers scanning, so a scanner reporting the same code twice pairs once.
    public func pair(with link: PeerPairingLink) {
        guard !credentialStorageFailed else { pairingFailure = .storageFailed; return }
        if case .pairing = phase { return }
        let known = savedHosts.first { $0.peer.binding.endpointID == link.endpointID }
        switch phase {
        case .unpaired: phaseBeforePairing = .unpaired(nil)
        case .disconnected, .connecting, .resuming, .connected:
            phaseBeforePairing = record.map { .connecting(hostName: $0.displayName) } ?? phase
        case .pairing: return
        }
        let generation = abandonCurrent()
        // Paired again: the computer keeps the name it has here.
        phase = .pairing(hostName: known?.displayName ?? "主机")
        pairingFailure = nil
        Log.pairing.info("Pairing started")
        work = Task {
            await self.runPairing(link, generation)
            self.finished(generation)
        }
    }

    /// Prepare the stable endpoint identity before the scanner opens.
    public func prepareForPairing() {
        guard !credentialStorageFailed else { pairingFailure = .storageFailed; return }
        // Persist first so the operator can authorize this stable public identity
        // before a relay-only invitation is consumed.
        do {
            guard let secret = try store.networkSecret(create: true) else { throw CredentialError.missingNetworkKey }
            localEndpointID = try PeerConnector.endpointID(secret: secret)
        } catch { pairingFailure = .storageFailed }
    }

    public func cancelPairing() {
        guard case .pairing = phase else { return }
        abandonCurrent()
        phase = phaseBeforePairing ?? .unpaired(nil)
        phaseBeforePairing = nil
        if record != nil { startConnecting() }
        Log.pairing.info("Pairing cancelled")
    }

    public func dismissPairingFailure() {
        pairingFailure = nil
    }

    public func dismissNotice() {
        if case .unpaired(.some) = phase { phase = .unpaired(nil) }
    }

    // MARK: Reconnecting

    /// The app became active: reconnect if paired and nothing is under way.
    /// A screen showing why it's disconnected is retried only on a return from
    /// the background, not after Control Center or a permission prompt.
    public func activate() {
        defer { wasInBackground = false }
        guard record != nil, work == nil else { return }
        switch phase {
        case .connecting: startConnecting()
        case .resuming: startConnecting(resuming: true)
        case .disconnected where wasInBackground: startConnecting()
        case .unpaired, .pairing, .connected, .disconnected: return
        }
    }

    /// The app went to the background: drop the connection; the computer keeps working.
    /// A connected screen stays as it is until the next `activate()` resumes it.
    public func deactivate() {
        wasInBackground = true
        switch phase {
        case .pairing:
            cancelPairing()
            abandonCurrent()
        case let .connected(hostName), let .resuming(hostName):
            abandonCurrent()
            phase = .resuming(hostName: hostName)
        case .connecting:
            abandonCurrent()
        case .unpaired, .disconnected:
            abandonCurrent()
        }
    }

    /// Tries now instead of at the next automatic attempt.
    public func retry() {
        guard case .disconnected = phase, record != nil else { return }
        startConnecting()
    }

    /// Forgets the computer on this phone. The device key stays, so pairing
    /// with the same computer again keeps its `device_id`.
    public func forget() {
        guard let id = record?.id else { return }
        do { try forgetHost(id: id) }
        catch { Log.connection.error("Couldn't forget the paired computer: \(String(describing: error), privacy: .public)") }
    }

    /// Removes a saved host without disturbing another host's active connection.
    /// Persist first so a storage failure keeps both the list and connection intact.
    public func forgetHost(id: String) throws {
        if case .pairing = phase { return }
        guard savedHosts.contains(where: { $0.id == id }) else { return }
        let remaining = savedHosts.filter { $0.id != id }
        let configuration = PairingConfiguration(records: remaining, selectedHostID: record?.id)
        try store.saveConfiguration(configuration)
        savedHosts = remaining
        cacheForHost(id).clearAllFilters()
        guard record?.id == id else { return }
        abandonCurrent()
        record = nil
        endedByBye = false
        if let next = savedHosts.first(where: { $0.id == configuration.selectedHostID }) {
            activate(next)
        } else {
            resetCatalog()
            phase = .unpaired(.forgotten)
            Log.connection.info("Forgot the paired computer")
        }
    }

    /// Names a paired computer on this phone only; nil or blank goes back to the name the
    /// computer reports. Nothing is sent to it.
    public func renameHost(id: String, alias: String?) throws {
        guard let index = savedHosts.firstIndex(where: { $0.id == id }) else { return }
        var records = savedHosts
        records[index].alias = PairingRecord.alias(alias)
        guard records != savedHosts else { return }
        try store.saveConfiguration(.init(records: records, selectedHostID: record?.id))
        savedHosts = records
        guard record?.id == id else { return }
        record?.alias = records[index].alias
        phase = phase.named(records[index].displayName)
    }

    public func relayTrustChanged(origin: String) {
        guard let record,
              record.peer.managed?.origin == origin ||
                record.peer.relays.contains(where: { (try? normalizeRelay($0)) == origin + "/" }) else { return }
        endedByBye = false
        startConnecting()
    }

    /// Updates the addresses used to reach an already authenticated Host.
    public func updateHostRoutes(id: String, direct: String, relays: String) throws {
        if case .pairing = phase { throw CancellationError() }
        guard let index = savedHosts.firstIndex(where: { $0.id == id }) else { throw CancellationError() }
        var records = savedHosts
        let peer = try records[index].peer.updatingRoutes(direct: direct, relays: relays)
        guard peer != records[index].peer else { return }
        records[index].peer = peer
        records[index].lastRoute = .unknown
        try store.saveConfiguration(.init(records: records, selectedHostID: record?.id))
        savedHosts = records
        guard record?.id == id else { return }
        record = records[index]
        endedByBye = false
        startConnecting()
    }

    /// Switches the single active connection to a previously paired computer.
    public func switchHost(id: String) {
        guard let host = savedHosts.first(where: { $0.id == id }), record?.id != id else { return }
        do { try store.saveConfiguration(.init(records: savedHosts, selectedHostID: id)) }
        catch { Log.connection.error("Couldn't save the selected host: \(String(describing: error), privacy: .public)") }
        activate(host)
    }

    // MARK: Running

    private func peerRequest(_ target: PeerSessionTarget) throws -> PeerSessionRequest {
        let creating = target.createsCredentials
        guard let signer = try store.deviceSigner(create: creating) else { throw CredentialError.missingDeviceKey }
        guard let secret = try store.networkSecret(create: creating) else { throw CredentialError.missingNetworkKey }
        guard secret.count == 32 else { throw CredentialError.corruptNetworkKey }
        localEndpointID = try PeerConnector.endpointID(secret: secret)
        return PeerSessionRequest(target: target, networkSecret: secret, signer: signer, device: device)
    }

    private func peerPath(_ path: PeerPath, hostID: String?, generation: Int, token: UUID) {
        guard generation == self.generation, peerRouteToken == token else { return }
        let route: HostRoute = switch path { case .unknown: .unknown; case let .direct(address): .direct(address: address); case let .relay(url): .relay(host: url) }
        currentRoute = route
        guard var current = record else { return }
        if let hostID {
            guard current.id == hostID else { return }
        } else {
            // A pairing watcher starts before we know the Host ID. Its token
            // belongs to the newly saved record only after pairing succeeds.
            guard case .connected = phase else { return }
        }
        current.lastRoute = route; record = current
        if let index = savedHosts.firstIndex(where: { $0.id == current.id }) { savedHosts[index].lastRoute = route }
    }

    private func establishPeer(_ request: PeerSessionRequest, _ generation: Int) async throws -> PeerEstablishedSession {
        let hostID = request.target.hostID
        let token = UUID(); peerRouteToken = token
        let session = try await peerConnector.establish(request) { [weak self] path in
            Task { @MainActor in self?.peerPath(path, hostID: hostID, generation: generation, token: token) }
        }
        guard isCurrent(generation) else { session.transport.close(); throw CancellationError() }
        guard !session.hostID.isEmpty, !session.epoch.isEmpty, hostID == nil || session.hostID == hostID else {
            session.transport.close(); throw PeerHandshake.Error.untrustedIdentity
        }
        return session
    }

    private func runPairing(_ link: PeerPairingLink, _ generation: Int) async {
        let request: PeerSessionRequest
        do { request = try peerRequest(.pair(link, pinned: savedHosts.map { $0.peer.binding })) }
        catch { return failPairing(.storageFailed, generation) }
        let session: PeerEstablishedSession
        do { session = try await establishPeer(request, generation) }
        catch is CancellationError { return }
        catch {
            if error as? PeerHandshake.Error == .authenticationRejected { return failPairing(.codeRejected, generation) }
            if Self.peerIncompatible(error) { return failPairing(.incompatibleHost, generation) }
            let identity = Self.peerIdentityFailure(error)
            return failPairing(identity ? .identityMismatch : (link.relays.isEmpty ? .unreachable : .relayUnavailable), generation)
        }
        // Save before installing the record, entering connected, or starting the
        // sole business reader. A failed save keeps the prior selected Host.
        guard let peer = session.pairedRecord, peer.binding.hostID == session.hostID else {
            session.transport.close()
            return failPairing(.identityMismatch, generation)
        }
        let known = savedHosts.first { $0.id == session.hostID }
        let paired = PairingRecord(peer: peer, deviceID: session.host.deviceID,
            hostName: session.host.hostName.isEmpty ? "主机" : session.host.hostName,
            alias: known?.alias, lastRoute: currentRoute)
        var records = savedHosts
        if let index = records.firstIndex(where: { $0.id == paired.id }) {
            records[index] = paired
        } else {
            records.append(paired)
        }
        do { try store.saveConfiguration(.init(records: records, selectedHostID: paired.id)) }
        catch { session.transport.close(); return failPairing(.storageFailed, generation) }
        guard isCurrent(generation) else { return session.transport.close() }
        session.activateRelayQad()
        savedHosts = records; record = paired; transport = session.transport
        bindCatalog(to: paired); peerEpoch = session.epoch; authenticatedRole = session.host.role
        supportsGithub = session.github
        managedRelayReady = session.managedRelayReady
        endedByBye = false; phaseBeforePairing = nil; phase = .connected(hostName: paired.displayName)
        await run(generation, from: session.transport)
    }

    private static func peerIncompatible(_ error: any Error) -> Bool {
        if let framing = error as? PeerFraming.Error {
            switch framing { case .incompatibleVersion, .invalidCapabilities: return true; default: return false }
        }
        if let service = error as? PeerMobileService.Error { return service == .incompatibleService }
        return error as? PeerHandshake.Error == .incompatibleProtocol || error as? PeerHandshake.Error == .incompatibleCapabilities
    }

    private static func peerIdentityFailure(_ error: any Error) -> Bool {
        if let error = error as? PeerHandshake.Error { return error == .untrustedIdentity || error == .invalidProof || error == .authenticationRejected }
        if let error = error as? PeerMobileService.Error { return error == .identityMismatch || error == .roleMismatch }
        return false
    }

    private func attempt(_ generation: Int, quietly: Bool = false) async -> Attempt {
        guard let current = record else { return .stopped }
        let peer = current.peer
        if !quietly && !isResuming { phase = .connecting(hostName: current.displayName) }
        let request: PeerSessionRequest
        do { request = try peerRequest(.reconnect(peer, deviceID: current.deviceID)) }
        catch CredentialError.missingDeviceKey, CredentialError.missingNetworkKey {
            settle(.credentialsMissing, generation); return .stopped
        }
        catch { settle(.credentialsUnavailable, generation); return .stopped }
        do {
            let session = try await establishPeer(request, generation)
            session.activateRelayQad()
            var refreshed = current
            if let peer = session.refreshedRecord { refreshed.peer = peer }
            refreshed.alias = savedHosts.first { $0.id == current.id }?.alias
            if !session.host.hostName.isEmpty { refreshed.hostName = session.host.hostName }
            refreshed.lastRoute = currentRoute
            // Existing subscriptions re-snapshot on every BridgeClient connect.
            // No grants survive this checkpoint (bulk is zero).
            if peerEpoch != session.epoch { bridge.forgetHostClock() }
            peerEpoch = session.epoch
            transport = session.transport; record = refreshed; authenticatedRole = session.host.role
            supportsGithub = session.github
            managedRelayReady = session.managedRelayReady
            if let index = savedHosts.firstIndex(where: { $0.id == current.id }) {
                savedHosts[index] = refreshed
            }
            do { try store.saveConfiguration(.init(records: savedHosts, selectedHostID: current.id)) }
            catch { Log.connection.error("Couldn't update saved Host metadata") }
            endedByBye = false; phase = .connected(hostName: refreshed.displayName)
            return .connected(session.transport)
        } catch {
            guard isCurrent(generation) else { return .stopped }
            if Self.peerIdentityFailure(error) { settle(.identityMismatch, generation); return .stopped }
            if Self.peerIncompatible(error) { settle(.incompatibleHost, generation); return .stopped }
            return .failed(peer.relays.isEmpty ? .hostNotFound : .relayUnavailable)
        }
    }

    private enum Attempt {
        case connected(Transport)
        case failed(DisconnectReason)
        /// The phase is already final (unpaired, no local network), or the attempt was abandoned.
        case stopped
    }

    private func startConnecting(resuming: Bool = false) {
        let generation = abandonCurrent()
        if let record {
            phase = resuming ? .resuming(hostName: record.displayName) : .connecting(hostName: record.displayName)
        }
        work = Task {
            await self.run(generation, from: nil)
            self.finished(generation)
        }
    }

    /// Connects if `opened` is nil, then serves the session, retrying with
    /// backoff whenever an established connection drops. Once disconnected,
    /// waits for the computer to come back.
    private func run(_ generation: Int, from opened: Transport?) async {
        var current = opened
        if current == nil {
            let reveal = isResuming ? Task { await self.revealResuming(after: Self.resumeGrace, generation) } : nil
            let outcome = await attempt(generation)
            reveal?.cancel()
            switch outcome {
            case let .connected(transport): current = transport
            case let .failed(reason): settle(reason, generation)
            case .stopped: break
            }
        }
        while true {
            if let transport = current {
                current = await serve(transport, generation) ? await reconnectAfterDrop(generation) : nil
            } else if let transport = await waitForHost(generation) {
                current = transport
            } else {
                return
            }
        }
    }

    /// Resuming that outlasts `grace` shows as connecting.
    private func revealResuming(after grace: Duration, _ generation: Int) async {
        guard (try? await sleep(grace)) != nil, isCurrent(generation),
              case let .resuming(hostName) = phase else { return }
        phase = .connecting(hostName: hostName)
    }

    /// Reads frames until the session ends. True when the connection dropped
    /// and should be retried.
    private func serve(_ transport: Transport, _ generation: Int) async -> Bool {
        guard let hostID = record?.id, let peerEpoch else { return false }
        let context = BridgeClient.PeerContext(hostID: hostID, epoch: peerEpoch, generation: generation)
        bridge.connect(transport, peer: context)
        watchCatalog()
        while true {
            let received: PeerBufferedFrame
            do {
                if let peer = transport as? PeerTransport { received = try await peer.receiveBuffered(timeout: nil) }
                else { received = PeerBufferedFrame(data: try await transport.receive(timeout: nil), lease: nil) }
            } catch {
                guard isCurrent(generation) else { return false }
                Log.connection.info("Connection dropped: \(String(describing: error), privacy: .public)")
                closeTransport()
                return true
            }
            guard isCurrent(generation) else { return false }
            switch try? HostMessage(frame: received.data, peerMobile: true) {
            case let .reply(id, result, hostNow):
                bridge.receive(id: id, result: result, hostNow: hostNow, lease: received.lease)
            case let .resourceReply(reply):
                bridge.receiveResource(reply.reply, generation: generation, lease: received.lease)
            case let .updates(id):
                bridge.receiveUpdate(id: id)
            case .error(.unsupported):
                bridge.unsupported()
            case .bye:
                Log.connection.info("The computer closed remote control")
                closeTransport()
                endedByBye = true
                phase = .disconnected(hostName: record?.displayName ?? "", reason: .remoteDisabled)
                return false
            case .error(.deviceRevoked):
                revoked()
                return false
            case let message:
                Log.connection.info("Ignored a frame: \(Self.logKind(of: message), privacy: .public)")
            }
        }
    }

    private func reconnectAfterDrop(_ generation: Int) async -> Transport? {
        var reason = DisconnectReason.hostNotFound
        for delay in Self.retryDelays {
            guard let record else { return nil }
            phase = .connecting(hostName: record.displayName)
            do {
                try await sleep(delay)
            } catch {
                return nil
            }
            guard isCurrent(generation) else { return nil }
            switch await attempt(generation) {
            case let .connected(transport): return transport
            case let .failed(failure): reason = failure
            case .stopped: return nil
            }
        }
        settle(reason, generation)
        return nil
    }

    /// Disconnected for a reason that clears by itself: tries again, without
    /// showing each attempt, whenever the network changes or `waitInterval`
    /// passes after a failed try. Ends when
    /// connected, or when abandoned (background, retry, another host).
    private func waitForHost(_ generation: Int) async -> Transport? {
        guard isCurrent(generation), record != nil,
              let reason = disconnectReason, !reason.needsUserAction else { return nil }
        let (wakes, wake) = AsyncStream.makeStream(of: Void.self, bufferingPolicy: .bufferingNewest(1))
        let watchers = Task { [pathMonitor] in
            await withTaskGroup(of: Void.self) { group in
                group.addTask {
                    var last: NetworkPath?
                    for await path in pathMonitor.paths() {
                        if let last, last != path { wake.yield() }
                        last = path
                    }
                }
            }
        }
        var timer: Task<Void, Never>?
        defer {
            watchers.cancel()
            timer?.cancel()
            wake.finish()
        }
        let arm = { [sleep] in
            timer = Task {
                if (try? await sleep(Self.waitInterval)) != nil { wake.yield() }
            }
        }
        arm()
        for await _ in wakes {
            timer?.cancel()
            guard isCurrent(generation) else { return nil }
            switch await attempt(generation, quietly: true) {
            case let .connected(transport): return transport
            case let .failed(failure): if failure != disconnectReason { settle(failure, generation) }
            case .stopped: return nil
            }
            arm()
        }
        return nil
    }

    private var disconnectReason: DisconnectReason? {
        if case let .disconnected(_, reason) = phase { return reason }
        return nil
    }

    private func settle(_ reason: DisconnectReason, _ generation: Int) {
        guard isCurrent(generation), let record else { return }
        phase = .disconnected(hostName: record.displayName, reason: reason)
        Log.connection.info("Disconnected: \(String(describing: reason), privacy: .public)")
    }

    /// The computer removed this phone's grant. The signing key identifies
    /// this installation to all Hosts and is independent of their grants.
    private func revoked() {
        Log.connection.info("This phone was removed by the computer")
        let hostName = record?.displayName ?? ""
        closeTransport()
        removeActiveRecord()
        activateNextHost(or: .revoked(hostName: hostName))
    }

    private func removeActiveRecord() {
        guard let record else { return }
        let remaining = savedHosts.filter { $0.id != record.id }
        do {
            try store.saveConfiguration(.init(records: remaining, selectedHostID: nil))
        } catch {
            Log.connection.error("Couldn't delete the pairing record: \(String(describing: error), privacy: .public)")
        }
        savedHosts = remaining
        self.record = nil
        cacheForHost(record.id).clearAllFilters()
        endedByBye = false
    }

    private func activate(_ host: PairingRecord?) {
        guard let host else {
            abandonCurrent()
            record = nil
            endedByBye = false
            resetCatalog()
            phase = .unpaired(nil)
            return
        }
        record = host
        bindCatalog(to: host)
        endedByBye = false
        startConnecting()
    }

    private func bindCatalog(to host: PairingRecord) {
        bridge.forgetHostClock()
        replaceCatalog(for: host)
    }

    private func resetCatalog() {
        bridge.forgetHostClock()
        replaceCatalog(for: nil)
    }

    private func replaceCatalog(for host: PairingRecord?) {
        catalog.retire()
        let filter = sessionSourceFilter
        let cache = (host.map { cacheForHost($0.id) } ?? CatalogCache()).scoped(to: filter)
        catalogCache = cache
        catalog = CatalogProjects(cache: cache, sourceFilter: filter, send: { [bridge] in try await bridge.send($0) })
    }

    private func activateNextHost(or notice: UnpairedNotice) {
        if let next = savedHosts.last { activate(next) }
        else {
            resetCatalog()
            phase = .unpaired(notice)
        }
    }

    /// A frame's type for the log, without its values (device ids, names).
    static func logKind(of message: HostMessage?) -> String {
        switch message {
        case .reply: "reply"
        case .resourceReply: "resource reply"
        case .updates: "updates"
        case .bye: "bye"
        case let .error(code):
            switch code {
            case .pairingRejected: "error pairing_rejected"
            case .deviceRevoked: "error device_revoked"
            case .authFailed: "error auth_failed"
            case .unsupported: "error unsupported"
            case .internal: "error internal"
            case .other: "error other"
            }
        case nil: "undecodable"
        }
    }

    private func finished(_ generation: Int) {
        if generation == self.generation { work = nil }
    }

    private func failPairing(_ failure: PairingFailure, _ generation: Int) {
        guard isCurrent(generation) else { return }
        closeTransport()
        phase = phaseBeforePairing ?? .unpaired(nil)
        phaseBeforePairing = nil
        pairingFailure = failure
        if record != nil { startConnecting() }
        Log.pairing.info("Pairing failed: \(String(describing: failure), privacy: .public)")
    }

    /// Cancels whatever is running and closes its connection.
    @discardableResult
    private func abandonCurrent() -> Int {
        generation += 1
        work?.cancel()
        work = nil
        closeTransport()
        return generation
    }

    private func isCurrent(_ generation: Int) -> Bool {
        generation == self.generation && !Task.isCancelled
    }

    /// Holds one catalog subscription for the whole connection, whichever page is
    /// shown, so the list is current when the user comes back to it.
    private func watchCatalog() {
        catalogUpdates?.cancel()
        catalogUpdateError = nil
        let filter = sessionSourceFilter
        catalogUpdates = Task { [weak self, bridge, catalog] in
            do {
                try await bridge.observeUpdates(scope: .catalog(sourceFilter: filter)) {
                    guard let self, self.catalog === catalog else { return }
                    await catalog.refresh()
                    guard !Task.isCancelled, self.catalog === catalog else { return }
                    await self.notifications.refresh(bridge: bridge, sessions: catalog.projects.flatMap(\.sessions),
                                                     sourceFilter: filter)
                }
            } catch {
                guard !Task.isCancelled else { return }
                self?.catalogUpdateError = error.localizedDescription
            }
        }
    }

    /// Subscribes to the catalog again after `catalogUpdateError`.
    public func retryCatalogUpdates() {
        guard case .connected = phase else { return }
        watchCatalog()
    }

    private func closeTransport() {
        peerRouteToken = nil
        notifications.reset()
        // Leaving is not a subscription failure: end it before the bridge does.
        catalogUpdates?.cancel()
        catalogUpdates = nil
        catalogUpdateError = nil
        bridge.disconnect()
        transport?.close()
        transport = nil
        currentRoute = .unknown
        if var current = record {
            current.lastRoute = .unknown; record = current
            if let index = savedHosts.firstIndex(where: { $0.id == current.id }) { savedHosts[index].lastRoute = .unknown }
        }
        supportsGithub = false
        authenticatedRole = nil
        managedRelayReady = nil
    }
}
