// Whether the person at this Mac holds the agent's input. Doppel's daemon
// holds it when the person touches the Mac (HoldInput) and releases it when
// they hand back (ReleaseInput); the agent only follows. Shared by the
// connection threads, which set it at once even while the main thread
// types, and the handlers, which check it before acting and between typed
// characters.

import Foundation

public final class ControlGate: @unchecked Sendable {
    public enum Holder: Sendable { case agents, person }

    private let lock = NSLock()
    private var holder = Holder.agents

    public init() {}

    public var current: Holder { lock.withLock { holder } }

    /// Sets the holder; whether it changed.
    @discardableResult
    public func set(_ next: Holder) -> Bool {
        lock.withLock {
            defer { holder = next }
            return holder != next
        }
    }

    /// Throws unless agents may act. `partway`: some of the request's input
    /// was already sent.
    func check(partway: Bool = false) throws {
        switch current {
        case .agents: return
        case .person: throw AgentError.personHasControl(partway: partway)
        }
    }
}
