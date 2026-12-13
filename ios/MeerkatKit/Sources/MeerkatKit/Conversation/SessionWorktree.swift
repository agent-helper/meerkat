import Foundation

/// The git worktree a session runs in, as the Host's snapshot says: its state, branch, path and error.
public struct SessionWorktree: Equatable, Sendable {
    public enum State: String, Sendable { case creating, ready, failed }
    public let state: State
    public let branch: String?
    public let path: String?
    public let error: HostFailure?
    /// A state this build doesn't know reads as no worktree.
    init?(_ worktree: Meerkat_V1_Worktree) {
        switch worktree.state {
        case .creating: state = .creating
        case .ready: state = .ready
        case .failed: state = .failed
        case .unspecified, .UNRECOGNIZED: return nil
        }
        branch = worktree.hasBranch ? worktree.branch : nil; path = worktree.hasPath ? worktree.path : nil
        error = worktree.hasError ? HostFailure(worktree.error) : nil
    }
}
