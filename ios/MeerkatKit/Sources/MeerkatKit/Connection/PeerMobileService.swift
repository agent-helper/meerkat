import Foundation
import MeerkatIroh
import SwiftProtobuf

/// Sequential handoff: authentication finishes first, one MOBILE welcome is
/// consumed here, then ConnectionController.serve owns the only receive loop.
enum PeerMobileService {
    static let protocolRevision: UInt32 = 3
    struct Welcome: Sendable {
        let hostID: String
        let epoch: String
        let hostName: String
        let role: HostRole
        let relayQadPorts: [String: UInt16]
        let managed: ManagedConnection?
        let managedRelays: [String]?
        let github: Bool
        let managedRelayReady: Bool?
    }
    enum Error: Swift.Error, Equatable { case incompatibleService, identityMismatch, roleMismatch }
    static func open(over transport: any Transport, hostID: String, expectedRole: HostRole?,
                     requestID: String = UUID().uuidString, relays: [String] = []) async throws -> Welcome {
        var message = Meerkat_V1_ClientMessage()
        message.serviceHello.requestID = requestID
        message.serviceHello.protocolRevision = protocolRevision
        message.serviceHello.profile = .mobile
        let received: PeerBufferedFrame
        if let peer = transport as? PeerTransport {
            try await peer.sendWire(message)
            received = try await peer.receiveBuffered(timeout: .seconds(10))
        } else {
            var frame = Meerkat_V1_Frame(); frame.body = try message.serializedData()
            try await transport.send(frame.serializedData())
            received = PeerBufferedFrame(data: try await transport.receive(timeout: .seconds(10)), lease: nil)
        }
        defer { withExtendedLifetime(received.lease) {} }
        let response = try Meerkat_V1_Frame(serializedBytes: received.data)
        guard response.compression == .none else { throw Error.incompatibleService }
        let envelope = try Meerkat_V1_HostMessage(serializedBytes: response.body)
        guard case let .serviceWelcome(welcome) = envelope.kind,
              welcome.requestID == requestID, welcome.profile == .mobile, welcome.hasIdentity,
              welcome.identity.protocolRevision == protocolRevision, !welcome.identity.epoch.isEmpty else { throw Error.incompatibleService }
        guard welcome.identity.hostID == hostID else { throw Error.identityMismatch }
        guard let role = try? HostRole(wire: welcome.role), expectedRole == nil || expectedRole == role else { throw Error.roleMismatch }
        var ports: [String: UInt16] = [:]
        if welcome.hasRelayQad && welcome.relayQad.ports.count <= 4 {
            let hints = welcome.relayQad.ports
            for relay in relays {
                let matches = hints.filter { $0.relayURL == relay }
                if matches.count == 1, let port = UInt16(exactly: matches[0].udpPort), port != 0 {
                    ports[relay] = port
                }
            }
        }
        var managed: ManagedConnection?
        var managedRelays: [String]?
        if welcome.hasManagedConnection {
            let hint = welcome.managedConnection
            if let configuration = try? ManagedConnection(origin: hint.controlOrigin, deploymentID: hint.deploymentID),
               let urls = try? PeerHostRecord.relays(.array(hint.relayUrls.map { .string($0) })) {
                managed = configuration
                managedRelays = urls
            }
        }
        return Welcome(hostID: hostID, epoch: welcome.identity.epoch, hostName: welcome.hostName, role: role,
                       relayQadPorts: ports, managed: managed, managedRelays: managedRelays,
                       github: welcome.capabilities.github, managedRelayReady: managed.map { _ in welcome.managedConnection.relayReady })
    }
}

enum PeerSessionTarget: Sendable {
    case reconnect(PeerHostRecord, deviceID: String)
    case pair(PeerPairingLink, pinned: [PeerBinding])

    var hostID: String? {
        switch self {
        case let .reconnect(record, _): record.binding.hostID
        case .pair: nil
        }
    }
    var createsCredentials: Bool {
        if case .pair = self { return true }
        return false
    }
}

public struct PeerSessionRequest: Sendable {
    let target: PeerSessionTarget
    public let networkSecret: Data
    public let signer: any DeviceSigner
    public let device: DeviceInfo
}
public struct PeerEstablishedSession: Sendable {
    public let transport: any Transport
    public let hostID: String
    public let epoch: String
    public let host: PairedHost
    let pairedRecord: PeerHostRecord?
    var activateRelayQad: @Sendable () -> Void = {}
    var refreshedRecord: PeerHostRecord? = nil
    var managedRelayReady: Bool? = nil
    var github = false
}
public protocol PeerConnecting: Sendable {
    func establish(_ request: PeerSessionRequest, onPath: @escaping @Sendable (PeerPath) -> Void) async throws -> PeerEstablishedSession
}

public struct PeerConnector: PeerConnecting {
    private let pool: PeerEndpointPool
    private let resolver: any PeerAddressResolving
    private let timeout: Duration
    private let dial: PeerDial
    private let capabilities: PeerFraming.Capabilities
    private let control: ManagedControl

    public init(pool: PeerEndpointPool = .shared, resolver: any PeerAddressResolving = PeerDNSResolver()) {
        self.init(pool: pool, resolver: resolver, timeout: .seconds(20))
    }

    init(pool: PeerEndpointPool, resolver: any PeerAddressResolving, timeout: Duration,
         dial: @escaping PeerDial = PeerTransport.dialEndpoint, capabilities: PeerFraming.Capabilities = PeerHandshake.capabilities,
         control: ManagedControl = ManagedControl()) {
        self.pool = pool; self.resolver = resolver; self.timeout = timeout; self.dial = dial
        self.capabilities = capabilities; self.control = control
    }

    public static func endpointID(secret: Data) throws -> String {
        guard secret.count == 32 else { throw CredentialError.corruptNetworkKey }
        return try SecretKey.fromBytes(bytes: secret).public().description
    }
    public func establish(_ request: PeerSessionRequest, onPath: @escaping @Sendable (PeerPath) -> Void) async throws -> PeerEstablishedSession {
        let deadline = ContinuousClock.now.advanced(by: timeout)
        let pending = PeerSessionPending()
        return try await withTaskCancellationHandler {
            try await withThrowingTaskGroup(of: PeerEstablishedSession.self) { group in
                group.addTask {
                    let trust: PeerHandshake.Trust
                    let deviceID: String?, invitation: Data?
                    let candidate: Candidate
                    let saved: PeerHostRecord?
                    switch request.target {
                    case let .reconnect(record, id):
                        trust = .pinned(try record.binding.trusted)
                        deviceID = id
                        invitation = nil
                        saved = record
                        candidate = try await reconnect(record, secret: request.networkSecret, deadline: deadline)
                    case let .pair(link, pinned):
                        trust = .invitation(link, pinned: pinned)
                        deviceID = nil
                        invitation = link.invitation
                        saved = nil
                        candidate = try await pair(link, secret: request.networkSecret, deadline: deadline)
                    }
                    let (transport, authentication) = try await PeerTransport.authenticateRoute(candidate.dialed,
                        trust: trust, signer: request.signer, deviceID: deviceID, invitation: invitation,
                        name: request.device.name, persistBeforePair: { @Sendable in /* durable keys supplied by the controller */ },
                        onPath: onPath, capabilities: capabilities)
                    pending.set(transport)
                    do {
                        try Task.checkCancellation()
                        let welcome = try await PeerMobileService.open(over: transport, hostID: authentication.hostID,
                            expectedRole: nil, relays: candidate.relays)
                        try Task.checkCancellation()
                        let paired = try authentication.pairedRecord.map { try authenticatedRecord($0, welcome: welcome, route: nil) }
                        let refreshed = try saved.map { try authenticatedRecord($0, welcome: welcome, route: candidate.record) }
                        return PeerEstablishedSession(transport: transport, hostID: welcome.hostID, epoch: welcome.epoch,
                            host: PairedHost(deviceID: authentication.deviceID, hostName: welcome.hostName, role: welcome.role),
                            pairedRecord: paired,
                            activateRelayQad: { [weak transport] in transport?.activateRelayQad(welcome.relayQadPorts) },
                            refreshedRecord: refreshed, managedRelayReady: welcome.managedRelayReady, github: welcome.github)
                    } catch { transport.close(); throw error }
                }
                group.addTask { try await Task.sleep(until: deadline, clock: .continuous); pending.close(); throw TransportError.timedOut }
                defer { group.cancelAll() }
                do {
                    guard let value = try await group.next() else { throw TransportError.closed }
                    return value
                } catch { pending.close(); throw error }
            }
        } onCancel: { pending.close() }
    }
    private struct Candidate: Sendable {
        let dialed: PeerDialedRoute
        let relays: [String]
        var record: ManagedRoute? = nil
    }

    private func open(endpointID: Data, addresses: [HostAddress], relays: [String], secret: Data,
                      deadline: ContinuousClock.Instant, isolated: Bool = false, dynamic: Bool = false) async throws -> Candidate {
        let resolved: [String]
        do { resolved = try await resolver.resolve(addresses, hasRelay: !relays.isEmpty, deadline: deadline) }
        catch is PeerResolutionError { throw PeerRouteFailure.unreachable }
        guard ContinuousClock.now < deadline else { throw PeerRouteFailure.unreachable }
        let configuration = try PeerEndpointConfiguration(networkSecret: secret, relayURLs: relays)
        // A fresh minimal endpoint has no cached WSS path to this Host.
        let lease = isolated ? nil : try await pool.acquire(secret: secret, relays: relays, dynamic: dynamic)
        let dialed = try await PeerTransport.openRoute(configuration: configuration, endpointID: endpointID,
            addresses: resolved, relays: relays, lease: lease, dial: dial, deadline: deadline)
        return Candidate(dialed: dialed, relays: relays)
    }

    private func pair(_ link: PeerPairingLink, secret: Data, deadline: ContinuousClock.Instant) async throws -> Candidate {
        guard let managed = link.managed else {
            return try await open(endpointID: link.endpointID, addresses: link.addresses, relays: link.relays,
                                  secret: secret, deadline: deadline)
        }
        do {
            return try await open(endpointID: link.endpointID, addresses: link.addresses, relays: [],
                secret: secret, deadline: min(deadline, ContinuousClock.now.advanced(by: .seconds(3))), isolated: true)
        } catch PeerRouteFailure.unreachable {
            try Task.checkCancellation()
            guard let ticket = managed.ticket, !link.relays.isEmpty, ContinuousClock.now < deadline else {
                throw PeerRouteFailure.unreachable
            }
            try await control.redeem(ticket, configuration: managed.configuration, endpoint: link.endpointID, secret: secret)
            return try await open(endpointID: link.endpointID, addresses: [], relays: link.relays,
                                  secret: secret, deadline: deadline, dynamic: true)
        }
    }

    private func reconnect(_ record: PeerHostRecord, secret: Data, deadline: ContinuousClock.Instant) async throws -> Candidate {
        let endpointID = record.binding.endpointID
        guard let managed = record.managed else {
            return try await open(endpointID: endpointID, addresses: record.addresses, relays: record.relays,
                                  secret: secret, deadline: deadline)
        }
        // Race network routes only. The first established QUIC route carries the
        // one business authentication and the one ServiceHello.
        return try await withTaskGroup(of: Result<Candidate?, any Error>.self, returning: Result<Candidate, any Error>.self) { group in
            group.addTask {
                do {
                    return .success(try await open(endpointID: endpointID, addresses: record.addresses, relays: record.relays,
                                                   secret: secret, deadline: deadline, dynamic: true))
                } catch { return .failure(error) }
            }
            group.addTask {
                do {
                    let route = try await control.lookup(managed, endpoint: endpointID,
                        minimumRevision: record.routeRevision, secret: secret)
                    if route.addresses == record.addresses && route.relays == record.relays { return .success(nil) }
                    var candidate = try await open(endpointID: endpointID, addresses: route.addresses, relays: route.relays,
                                                   secret: secret, deadline: deadline, dynamic: true)
                    candidate.record = route
                    return .success(candidate)
                } catch { return .success(nil) }
            }
            var failure: any Error = PeerRouteFailure.unreachable
            while let result = await group.next() {
                switch result {
                case let .success(candidate?):
                    group.cancelAll()
                    return .success(candidate)
                case .success(nil): break
                case let .failure(error): failure = error
                }
            }
            return .failure(failure)
        }.get()
    }

    private func authenticatedRecord(_ record: PeerHostRecord, welcome: PeerMobileService.Welcome,
                                     route: ManagedRoute?) throws -> PeerHostRecord {
        guard let managed = welcome.managed, let relays = welcome.managedRelays else { return record }
        // A lookup is valid only in the previously authenticated authorization
        // domain. A Welcome can explicitly update that domain.
        if managed == record.managed, let route {
            return try PeerHostRecord(binding: record.binding, addresses: route.addresses, relays: route.relays,
                                      managed: managed, routeRevision: route.revision)
        }
        return try PeerHostRecord(binding: record.binding, addresses: record.addresses, relays: relays,
                                  managed: managed, routeRevision: managed == record.managed ? record.routeRevision : 0)
    }

}

private final class PeerSessionPending: @unchecked Sendable {
    private let lock = NSLock()
    private var transport: (any Transport)?
    private var closed = false
    func set(_ transport: any Transport) { lock.withLock { if closed { transport.close() } else { self.transport = transport } } }
    func close() { let transport = lock.withLock { closed = true; defer { self.transport = nil }; return self.transport }; transport?.close() }
}
