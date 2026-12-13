import Foundation

/// Serializes store reads with user operations without dropping a pushed refresh.
/// Waiting page tasks can cancel immediately; there is no timer or retry task.
@MainActor
final class RefreshGate {
    private var locked = false
    private var operations = 0
    private var waiters: [(UUID, CheckedContinuation<Void, Error>)] = []

    func acquire() async throws {
        try Task.checkCancellation()
        if !locked && operations == 0 {
            locked = true
            return
        }
        let id = UUID()
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
                if Task.isCancelled { continuation.resume(throwing: CancellationError()) }
                else { waiters.append((id, continuation)) }
            }
        } onCancel: {
            Task { @MainActor in
                guard let index = self.waiters.firstIndex(where: { $0.0 == id }) else { return }
                self.waiters.remove(at: index).1.resume(throwing: CancellationError())
            }
        }
        // Ownership may have transferred just as cancellation arrived.
        if Task.isCancelled {
            release()
            throw CancellationError()
        }
    }

    func release() {
        locked = false
        resumeNext()
    }

    /// Mutations can overtake a slow read; its generation check rejects stale
    /// results. New reads wait for the mutation's authoritative response.
    func beginOperation() { operations += 1 }
    func endOperation() {
        operations -= 1
        resumeNext()
    }

    private func resumeNext() {
        guard !locked, operations == 0, !waiters.isEmpty else { return }
        locked = true
        waiters.removeFirst().1.resume()
    }
}
