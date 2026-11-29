//! The consent question's window: it floats above other windows on every
//! space without activating anything, and takes only the person's own
//! input. An event a process posted (the agent's input, or anything an
//! agent ran) carries that process's id; the window server's, for the
//! hardware, carries 0. Only those reach its buttons.

use doppel_daemon::person::{Answer, Question};
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSBackingStoreType, NSButton, NSEvent, NSFont, NSPanel, NSScreen, NSStackView, NSTextField,
    NSUserInterfaceLayoutOrientation, NSView, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_graphics::{CGEvent, CGEventField};
use objc2_foundation::{NSEdgeInsets, NSInteger, NSPoint, NSRect, NSSize, NSString};

use super::Target;

/// The buttons' tags.
const DENY: NSInteger = 1;
const ALLOW: NSInteger = 2;

/// The answer a button's tag gives.
pub(super) fn answer_of(tag: NSInteger) -> Answer {
    match tag {
        ALLOW => Answer::AllowForSession,
        DENY => Answer::Deny,
        // No other button exists: nothing is allowed.
        _ => Answer::Unanswered,
    }
}

/// The level of modal panels (`NSModalPanelWindowLevel`).
const MODAL_PANEL_LEVEL: isize = 8;

define_class!(
    // SAFETY: NSPanel may be subclassed, and `QuestionPanel` doesn't
    // implement `Drop`.
    #[unsafe(super = NSPanel)]
    #[thread_kind = MainThreadOnly]
    #[name = "DoppelQuestionPanel"]
    #[derive(Debug)]
    pub(super) struct QuestionPanel;

    impl QuestionPanel {
        /// The person's own events only.
        // SAFETY: NSWindow's `sendEvent:` signature.
        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            if Self::from_the_hardware(event) {
                // SAFETY: the superclass's own `sendEvent:`.
                let _: () = unsafe { msg_send![super(self), sendEvent: event] };
            }
        }

        // SAFETY: NSWindow's `canBecomeKeyWindow` signature.
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            true
        }
    }
);

impl QuestionPanel {
    pub(super) fn new(
        mtm: MainThreadMarker,
        question: &Question,
        target: &Target,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(380.0, 150.0));
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::UtilityWindow
            | NSWindowStyleMask::NonactivatingPanel;
        // SAFETY: NSPanel's designated initializer.
        let panel: Retained<Self> = unsafe {
            msg_send![super(this),
                initWithContentRect: frame,
                styleMask: style,
                backing: NSBackingStoreType::Buffered,
                defer: false]
        };
        // SAFETY: the menu bar keeps the panel until it closes it.
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setTitle(&NSString::from_str("Doppel"));
        panel.setLevel(MODAL_PANEL_LEVEL);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        panel.setFloatingPanel(true);
        panel.setHidesOnDeactivate(false);
        panel.setBecomesKeyOnlyIfNeeded(true);
        panel.setContentView(Some(&Self::content(mtm, question, target)));
        panel
    }

    fn content(mtm: MainThreadMarker, question: &Question, target: &Target) -> Retained<NSView> {
        let heading = NSTextField::wrappingLabelWithString(
            &NSString::from_str(&format!(
                "Allow {} to {}?",
                question.client, question.action
            )),
            mtm,
        );
        heading.setFont(Some(
            &NSFont::boldSystemFontOfSize(NSFont::systemFontSize()),
        ));
        let detail = NSTextField::wrappingLabelWithString(
            &NSString::from_str(
                "Until its session ends, in this app only. It can't run programs or open files.",
            ),
            mtm,
        );
        let button = |title: &str, tag| {
            // SAFETY: `answered:` is the target's method, taking the button;
            // the target outlives the panel.
            let button = unsafe {
                NSButton::buttonWithTitle_target_action(
                    &NSString::from_str(title),
                    Some(target),
                    Some(sel!(answered:)),
                    mtm,
                )
            };
            button.setTag(tag);
            button
        };
        let buttons = NSStackView::stackViewWithViews(
            &objc2_foundation::NSArray::from_retained_slice(&[
                Retained::into_super(Retained::into_super(button("Deny", DENY))),
                Retained::into_super(Retained::into_super(button(
                    "Allow for This Session",
                    ALLOW,
                ))),
            ]),
            mtm,
        );
        let stack = NSStackView::stackViewWithViews(
            &objc2_foundation::NSArray::from_retained_slice(&[
                Retained::into_super(Retained::into_super(heading)),
                Retained::into_super(Retained::into_super(detail)),
                Retained::into_super(buttons),
            ]),
            mtm,
        );
        stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        stack.setAlignment(objc2_app_kit::NSLayoutAttribute::Leading);
        stack.setSpacing(10.0);
        stack.setEdgeInsets(NSEdgeInsets {
            top: 16.0,
            left: 16.0,
            bottom: 16.0,
            right: 16.0,
        });
        Retained::into_super(stack)
    }

    /// Top right of the main screen, above other windows.
    pub(super) fn show(&self) {
        if let Some(screen) = NSScreen::mainScreen(self.mtm()) {
            let visible = screen.visibleFrame();
            let size = self.frame().size;
            self.setFrameTopLeftPoint(NSPoint::new(
                visible.origin.x + visible.size.width - size.width - 16.0,
                visible.origin.y + visible.size.height - 16.0,
            ));
        }
        self.orderFrontRegardless();
    }

    fn from_the_hardware(event: &NSEvent) -> bool {
        match event.CGEvent() {
            Some(posted) => {
                CGEvent::integer_value_field(Some(&posted), CGEventField::EventSourceUnixProcessID)
                    == 0
            }
            // AppKit's own events (window moves, redraws) carry none.
            None => true,
        }
    }
}
