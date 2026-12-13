import CryptoKit
import Foundation
import XCTest
@testable import MeerkatKit

/// A device key in memory, standing in for the Secure Enclave.
struct SoftwareDeviceSigner: DeviceSigner {
    let key: P256.Signing.PrivateKey

    init(key: P256.Signing.PrivateKey = .init()) {
        self.key = key
    }

    var publicKeySPKI: Data { key.publicKey.derRepresentation }

    func signature(for data: Data) throws -> Data {
        try key.signature(for: data).derRepresentation
    }
}

/// A transport that replays scripted Host frames. Once the script runs out,
/// `receive` waits for `push`, `drop` or `close`.
final class FakeTransport: Transport, @unchecked Sendable {
    private let lock = NSLock()
    private var queue: [Result<Data, TransportError>]
    private var waiter: CheckedContinuation<Data, Error>?
    private var _sent: [Data] = []
    private var _receiveTimeouts: [Duration?] = []
    private var _isClosed = false
    let remoteAddress: String?

    init(replies: [Data] = [], remoteAddress: String? = nil) {
        queue = replies.map { .success($0) }
        self.remoteAddress = remoteAddress
    }

    var sent: [Data] { lock.withLock { _sent } }
    var receiveTimeouts: [Duration?] { lock.withLock { _receiveTimeouts } }
    var isClosed: Bool { lock.withLock { _isClosed } }

    func push(_ data: Data) { deliver(.success(data)) }

    func drop(_ error: TransportError = .closed) { deliver(.failure(error)) }

    func send(_ data: Data) async throws {
        try lock.withLock {
            if _isClosed { throw TransportError.closed }
            _sent.append(data)
        }
    }

    func receive(timeout: Duration?) async throws -> Data {
        try await withCheckedThrowingContinuation { continuation in
            let next: Result<Data, TransportError>? = lock.withLock {
                _receiveTimeouts.append(timeout)
                if _isClosed { return .failure(.closed) }
                if !queue.isEmpty { return queue.removeFirst() }
                waiter = continuation
                return nil
            }
            if let next { continuation.resume(with: next.mapError { $0 }) }
        }
    }

    func close() {
        let waiter = lock.withLock {
            _isClosed = true
            defer { self.waiter = nil }
            return self.waiter
        }
        waiter?.resume(throwing: TransportError.closed)
    }

    private func deliver(_ result: Result<Data, TransportError>) {
        let waiter = lock.withLock {
            guard let waiter = self.waiter else {
                queue.append(result)
                return nil as CheckedContinuation<Data, Error>?
            }
            self.waiter = nil
            return waiter
        }
        waiter?.resume(with: result.mapError { $0 })
    }
}

/// Host frames in the `/v1` wire format.
enum Frames {
    static func error(_ code: String) -> Data {
        var error = Meerkat_V1_ConnectionError()
        error.code = code
        return frame(.error(error))
    }

    static func bye(_ reason: String) -> Data {
        var bye = Meerkat_V1_Bye()
        bye.reason = reason
        return frame(.bye(bye))
    }

    static func updates(_ id: String) -> Data {
        var updates = Meerkat_V1_Updates()
        updates.id = id
        return frame(.updates(updates))
    }

    /// A reply to `id`, stamped with the Host's clock at `hostNowMS`.
    static func reply(_ id: String, _ result: Meerkat_V1_Reply.OneOf_Result?, hostNowMS: Int64 = 1_761_350_400_123) -> Data {
        var reply = Meerkat_V1_Reply()
        reply.id = id
        reply.hostNowMs = hostNowMS
        reply.result = result
        return frame(.reply(reply))
    }

    static func subscribed(_ id: String) -> Data {
        var result = Meerkat_V1_SubscribeResult()
        result.updatesVersion = 1
        return reply(id, .updatesSubscribe(result))
    }

    static func frame(_ kind: Meerkat_V1_HostMessage.OneOf_Kind?) -> Data {
        var message = Meerkat_V1_HostMessage()
        message.kind = kind
        var frame = Meerkat_V1_Frame()
        frame.body = try! message.serializedBytes()
        return try! frame.serializedBytes()
    }
}

/// Decodes a frame the phone sent.
func clientMessage(_ data: Data) throws -> Meerkat_V1_ClientMessage {
    let frame = try Meerkat_V1_Frame(serializedBytes: data)
    XCTAssertEqual(frame.compression, .none)
    return try Meerkat_V1_ClientMessage(serializedBytes: frame.body)
}

/// A frame the phone sent, as `/v1` wrote it: `type`, `id`, and the request's fields; binary
/// fields base64url.
func sentValue(_ data: Data) throws -> JSONValue {
    let message = try clientMessage(data)
    var fields: [String: JSONValue]
    switch message.kind {
    case let .updatesUnsubscribe(unsubscribe)?:
        fields = ["type": .string("updates_unsubscribe"), "id": .string(unsubscribe.id)]
    case let .request(request)?:
        switch request.kind {
        case let .updatesSubscribe(subscribe)?:
            let scope: JSONValue = switch subscribe.scope {
            case .catalog?: .object(["type": .string("catalog")])
            case let .conversation(conversation)?:
                .object(["type": .string("conversation"), "provider": .string(CatalogSession.provider(conversation.provider) ?? "unknown"),
                         "session_id": .string(conversation.sessionID)])
            case nil: .null
            }
            fields = ["type": .string("updates_subscribe"), "scope": scope]
        case .attention?: fields = ["type": .string("attention")]
        case let .catalog(catalog)?:
            let read: JSONValue = switch catalog.kind {
            case let .projects(r)?: .object(["type": .string("projects"), "offset": .number(r.offset)])
            case let .projectSessions(r)?:
                .object(["type": .string("project_sessions"), "project": .string(r.project), "offset": .number(r.offset)])
            case let .sessions(r)?: .object(["type": .string("sessions"), "offset": .number(r.offset)])
            case let .detail(r)?: .object(["type": .string("detail"), "session_id": .string(r.sessionID)])
            case let .image(r)?:
                .object(["type": .string("image"), "image_id": .string(r.imageID), "offset": .number(r.offset)])
            case nil: .null
            }
            fields = ["type": .string("catalog"), "request": read]
        case let .control(control)?:
            let body: JSONValue = switch control.kind {
            case .options?: .object(["type": .string("options")])
            case let .attachment(request)?:
                .object(["type": .string("attachment"), "epoch": .string(request.epoch),
                         "offset": request.kind.flatMap { if case let .put(put) = $0 { .number(put.offset) } else { nil } } ?? .null])
            case let .conversation(read)?:
                .object(["type": .string("conversation"), "session_id": .string(read.sessionID)])
            case let .message(read)?:
                .object(["type": .string("message"), "session_id": .string(read.sessionID), "message_id": .string(read.messageID)])
            case let .pendingDetail(read)?:
                .object(["type": .string("pending_detail"), "pending_id": .string(read.pendingID), "offset": .number(read.offset)])
            case let change?: .object(ControlJSON.body(change))
            case nil: .null
            }
            fields = ["type": .string("control"), "request": body]
        case nil: throw MessageDecodingError()
        }
        fields["id"] = .string(request.id)
    case .serviceHello?, .desktopRequest?, nil: throw MessageDecodingError()
    }
    return .object(fields)
}

/// What the phone sent, one dictionary of its text fields per frame.
func sentJSON(_ transport: FakeTransport) -> [[String: String]] {
    transport.sent.map { data in
        guard case let .object(fields)? = try? sentValue(data) else { return [:] }
        return fields.compactMapValues(\.string)
    }
}

/// The handshake frames `transport` carried, without what the connection sends once
/// it is up (its catalog subscription).
func handshakeJSON(_ transport: FakeTransport) -> [[String: String]] {
    sentJSON(transport).filter { ["hello", "auth", "pair"].contains($0["type"] ?? "") }
}

struct FakeFailure: Error {}

/// Network paths the test reports; each watch starts with the current one.
final class FakePathMonitor: NetworkPathMonitoring, @unchecked Sendable {
    private let lock = NSLock()
    private var current: NetworkPath
    private var watchers: [UUID: AsyncStream<NetworkPath>.Continuation] = [:]

    init(_ path: NetworkPath = NetworkPath(isSatisfied: true, reachesLocalNetwork: true)) {
        current = path
    }

    func report(_ path: NetworkPath) {
        lock.withLock { current = path; return Array(watchers.values) }.forEach { $0.yield(path) }
    }

    func paths() -> AsyncStream<NetworkPath> {
        AsyncStream { continuation in
            let id = UUID()
            continuation.yield(lock.withLock { self.watchers[id] = continuation; return self.current })
            continuation.onTermination = { [weak self] _ in
                guard let self else { return }
                _ = lock.withLock { self.watchers.removeValue(forKey: id) }
            }
        }
    }
}

/// Records each retry delay and returns at once. The wait between automatic
/// tries while disconnected and the resume grace aren't recorded; they last until `elapse()`.
final class SleepRecorder: @unchecked Sendable {
    private let lock = NSLock()
    private var _delays: [Duration] = []
    private var waiters: [UUID: CheckedContinuation<Void, Error>] = [:]

    var delays: [Duration] { lock.withLock { _delays } }
    /// Waits in progress.
    var waiting: Int { lock.withLock { waiters.count } }

    func elapse() {
        lock.withLock { () -> [CheckedContinuation<Void, Error>] in
            defer { waiters = [:] }
            return Array(waiters.values)
        }.forEach { $0.resume() }
    }

    func sleep(_ delay: Duration) async throws {
        guard delay == ConnectionController.waitInterval || delay == ConnectionController.resumeGrace else {
            lock.withLock { _delays.append(delay) }
            return await Task.yield()
        }
        let id = UUID()
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                let cancelled = lock.withLock {
                    if Task.isCancelled { return true }
                    waiters[id] = continuation
                    return false
                }
                if cancelled { continuation.resume(throwing: CancellationError()) }
            }
        } onCancel: {
            lock.withLock { waiters.removeValue(forKey: id) }?.resume(throwing: CancellationError())
        }
    }
}

/// Polls until `condition` holds, failing after two seconds.
@MainActor
func eventually(file: StaticString = #filePath, line: UInt = #line, _ condition: () -> Bool) async {
    let deadline = ContinuousClock.now + .seconds(2)
    while !condition() {
        if ContinuousClock.now > deadline {
            XCTFail("condition not met within 2 s", file: file, line: line)
            return
        }
        try? await Task.sleep(for: .milliseconds(5))
    }
}
