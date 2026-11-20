// The apps a request may see or touch (AgentRequest.scope): this Mac's agent
// gets one with every request, a VM's guest none. Each check runs right
// before the agent acts, against the screen as it is then, and throws
// OutOfScope, having done nothing, for an app outside the scope. The agent's
// own windows (a consent question) are never in scope.

import AppKit
import CoreGraphics
import DoppelWire

struct AppScope {
    let bundleIDs: Set<String>

    init(_ wire: Doppel_Agent_V1_AppScope) {
        bundleIDs = Set(wire.bundleIds.filter { !$0.isEmpty })
    }

    /// The scope a request carries, if any.
    static func of(_ request: Doppel_Agent_V1_AgentRequest) -> AppScope? {
        request.hasScope ? AppScope(request.scope) : nil
    }

    /// Throws unless `pid`'s app is in scope.
    func check(pid: pid_t) throws {
        guard pid != getpid() else {
            throw AgentError.invalidArgument(field: "scope", reason: "Doppel's own windows can't be seen or touched")
        }
        let app = NSRunningApplication(processIdentifier: pid)
        let bundleID = app?.bundleIdentifier ?? ""
        guard bundleIDs.contains(bundleID) else {
            throw AgentError.outOfScope(.with {
                $0.pid = pid
                $0.bundleID = bundleID
                $0.name = app?.localizedName ?? "process \(pid)"
            })
        }
    }

    /// Throws unless the frontmost app, which keys and typing reach, is in scope.
    func checkFrontmost() throws {
        guard let front = NSWorkspace.shared.frontmostApplication else {
            throw AgentError.invalidState("no frontmost app")
        }
        try check(pid: front.processIdentifier)
    }

    /// Throws unless the window under `point` belongs to an app in scope.
    /// The window server draws the menu bar, both the frontmost app's menus
    /// and system items such as the clock, and nothing tells them apart by
    /// point: a click there is refused, and a menu is reached through its
    /// elements instead.
    func check(point: CGPoint) throws {
        switch Self.owner(at: point) {
        case .process(let pid): try check(pid: pid)
        case .windowServer, nil:
            throw AgentError.unsupported(
                "on this Mac, a click on the menu bar can't be kept to one app; snapshot with menus and act on a menu item instead")
        }
    }

    /// Throws unless everything `input` reaches is in scope: the points a
    /// pointer goes to, or the frontmost app for keys and typing (checked as
    /// typing starts).
    func check(input: Doppel_Common_V1_Input) throws {
        switch input.action {
        case .click(let click): try check(point: Self.point(click.at))
        case .moveTo(let to): try check(point: Self.point(to))
        case .pointer(let pointer): try check(point: Self.point(pointer.at))
        case .drag(let drag):
            try check(point: Self.point(drag.from))
            try check(point: Self.point(drag.to))
        case .scroll(let scroll): try check(point: Self.point(scroll.at))
        case .key, .typeText: try checkFrontmost()
        case nil: throw AgentError.invalidArgument(field: "input.action", reason: "missing or unknown to this agent")
        }
    }

    /// The apps in scope that are running, for a capture of their windows.
    func runningApps() -> [NSRunningApplication] {
        NSWorkspace.shared.runningApplications.filter { app in
            app.bundleIdentifier.map(bundleIDs.contains) ?? false
        }
    }

    private enum Owner {
        case windowServer
        case process(pid_t)
    }

    /// The owner of the frontmost visible window under `point`, in global
    /// display points (top-left origin, as CGEvent and the window list use).
    private static func owner(at point: CGPoint) -> Owner? {
        guard let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] else {
            return nil
        }
        for window in windows {
            guard let bounds = window[kCGWindowBounds as String] as? [String: CGFloat],
                  let rect = CGRect(dictionaryRepresentation: bounds as CFDictionary),
                  rect.contains(point),
                  (window[kCGWindowAlpha as String] as? CGFloat ?? 1) > 0,
                  let pid = window[kCGWindowOwnerPID as String] as? pid_t else { continue }
            // The window list names the window server this way; it has no bundle.
            if window[kCGWindowOwnerName as String] as? String == "Window Server" { return .windowServer }
            return .process(pid)
        }
        return nil
    }

    private static func point(_ point: Doppel_Common_V1_Point) -> CGPoint {
        CGPoint(x: point.x, y: point.y)
    }
}
