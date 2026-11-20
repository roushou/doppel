// Asks the person at this Mac's screen whether a session may do something
// (AskConsent in agent.proto, docs/host-mode.md). A floating panel that
// never activates the agent, answered only by a person: events this
// process posted itself, as an AI's input through this agent would be,
// are dropped before they reach its buttons. One question at a time; no
// answer by its timeout is "unanswered", and the panel goes.

import AppKit
import DoppelWire

@MainActor
final class ConsentPanel {
    private var asking: (panel: QuestionPanel, answer: CheckedContinuation<Doppel_Agent_V1_Consent, Never>)?

    func ask(_ request: Doppel_Agent_V1_AskConsent) async throws -> Doppel_Agent_V1_Consent {
        guard asking == nil else { throw AgentError.invalidState("another question is showing") }
        guard request.timeoutMs > 0 else {
            throw AgentError.invalidArgument(field: "timeout_ms", reason: "a question needs time to be answered")
        }
        let client = request.client.trimmingCharacters(in: .whitespacesAndNewlines)
        let action = request.action.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !client.isEmpty, !action.isEmpty else {
            throw AgentError.invalidArgument(field: client.isEmpty ? "client" : "action", reason: "is empty")
        }
        let panel = QuestionPanel(client: client, action: action) { [weak self] consent in
            self?.finish(consent)
        }
        let timeout = Duration.milliseconds(Int64(request.timeoutMs))
        return await withCheckedContinuation { answer in
            asking = (panel, answer)
            panel.show()
            Task { @MainActor [weak self] in
                try? await Task.sleep(for: timeout)
                self?.finish(.unanswered, from: panel)
            }
        }
    }

    /// Ends the question showing, if `from` is it (a timeout outlives its
    /// question when the person answered first).
    private func finish(_ consent: Doppel_Agent_V1_Consent, from panel: QuestionPanel? = nil) {
        guard let (showing, answer) = asking, panel.map({ $0 === showing }) ?? true else { return }
        asking = nil
        showing.orderOut(nil)
        answer.resume(returning: consent)
    }
}

/// The question's window: above other windows on every space, never
/// activating the agent, and deaf to events this process posted.
private final class QuestionPanel: NSPanel {
    private let answered: (Doppel_Agent_V1_Consent) -> Void

    init(client: String, action: String, answered: @escaping (Doppel_Agent_V1_Consent) -> Void) {
        self.answered = answered
        super.init(contentRect: NSRect(x: 0, y: 0, width: 380, height: 150),
                   styleMask: [.titled, .nonactivatingPanel, .utilityWindow],
                   backing: .buffered, defer: false)
        title = "Doppel"
        level = .modalPanel
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        isReleasedWhenClosed = false
        hidesOnDeactivate = false
        becomesKeyOnlyIfNeeded = true

        let heading = NSTextField(wrappingLabelWithString: "Allow \(client) to \(action)?")
        heading.font = .boldSystemFont(ofSize: NSFont.systemFontSize)
        let detail = NSTextField(wrappingLabelWithString: "Until its session ends. It can only look: it can't click, type or run anything.")
        detail.textColor = .secondaryLabelColor
        let deny = HumanButton(title: "Deny") { [answered] in answered(.deny) }
        let allow = HumanButton(title: "Allow for This Session") { [answered] in answered(.allowForSession) }
        let buttons = NSStackView(views: [deny, allow])
        buttons.spacing = 8
        let stack = NSStackView(views: [heading, detail, buttons])
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 10
        stack.edgeInsets = NSEdgeInsets(top: 16, left: 16, bottom: 16, right: 16)
        contentView = stack
    }

    func show() {
        if let screen = NSScreen.main {
            let visible = screen.visibleFrame
            setFrameTopLeftPoint(NSPoint(x: visible.maxX - frame.width - 16, y: visible.maxY - 16))
        }
        orderFrontRegardless()
    }

    override var canBecomeKey: Bool { true }

    /// A person's events only: one this process posted never gets in.
    override func sendEvent(_ event: NSEvent) {
        if let posted = event.cgEvent,
           posted.getIntegerValueField(.eventSourceUnixProcessID) == Int64(getpid()) {
            return
        }
        super.sendEvent(event)
    }
}

/// A button that answers on the first click, without the panel becoming
/// key first.
private final class HumanButton: NSButton {
    private let pressed: () -> Void

    init(title: String, pressed: @escaping () -> Void) {
        self.pressed = pressed
        super.init(frame: .zero)
        self.title = title
        bezelStyle = .rounded
        target = self
        action = #selector(press)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    @objc private func press() { pressed() }
}
