//! Doppel.app's menu bar (see `docs/host-mode.md`): the shell's
//! [`Person`]. A status item whose icon says what sessions drive, a menu
//! that lists them with Pause and Resume, and the consent question in a
//! panel that only a person's own mouse and keyboard can answer.
//!
//! AppKit runs on the process's main thread ([`MenuBar::run`]); the daemon
//! reaches it from its threads through [`OnMainThread`], which hops each
//! change onto the main queue and waits for answers on a channel.

#![expect(
    unsafe_code,
    reason = "AppKit's bindings: defining a panel subclass and a target, and setting targets and actions"
)]

mod panel;

use std::cell::RefCell;
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};

use dispatch2::DispatchQueue;
use doppel_daemon::person::{Answer, Icon, Menu, MenuAction, MenuActions, Person, Question, Run};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSColor, NSEvent, NSEventModifierFlags,
    NSEventType, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength,
};
use objc2_foundation::{NSInteger, NSPoint, NSString};

use panel::QuestionPanel;

/// Doppel.app's menu bar, on the main thread.
#[derive(Debug)]
pub(crate) struct MenuBar {
    mtm: MainThreadMarker,
}

impl MenuBar {
    /// Puts Doppel in the menu bar, if this process can reach the login
    /// session's window server; `None` without one (a daemon over SSH).
    /// What the person picks goes to `actions`.
    pub(crate) fn start(actions: MenuActions) -> Option<(Self, OnMainThread)> {
        let mtm = MainThreadMarker::new()?;
        // Without a login session, AppKit has no window server to talk to.
        objc2_core_graphics::CGSessionCopyCurrentDictionary()?;
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        let shown = Shown {
            item,
            target: Target::new(mtm),
            actions,
            picks: Vec::new(),
            question: None,
        };
        shown.draw(&Menu {
            icon: Icon::Idle,
            sessions: Vec::new(),
        });
        SHOWN.with(|cell| *cell.borrow_mut() = Some(shown));
        Some((Self { mtm }, OnMainThread))
    }

    /// Runs AppKit until [`OnMainThread::stop`].
    pub(crate) fn run(self) {
        NSApplication::sharedApplication(self.mtm).run();
    }
}

thread_local! {
    /// What the menu bar shows, on the main thread only.
    static SHOWN: RefCell<Option<Shown>> = const { RefCell::new(None) };
}

/// The menu bar's state, owned by the main thread.
#[derive(Debug)]
struct Shown {
    item: Retained<NSStatusItem>,
    target: Retained<Target>,
    actions: MenuActions,
    /// What each menu item's tag picks.
    picks: Vec<MenuAction>,
    /// The question showing, and where its answer goes.
    question: Option<(Retained<QuestionPanel>, SyncSender<Answer>)>,
}

impl Shown {
    fn mtm(&self) -> MainThreadMarker {
        self.target.mtm()
    }

    fn draw(&self, menu: &Menu) {
        let mtm = self.mtm();
        if let Some(button) = self.item.button(mtm) {
            let (symbol, tint) = match menu.icon {
                Icon::Idle => ("square.on.square", None),
                Icon::Vms => ("square.on.square.fill", None),
                Icon::ThisMac => ("desktopcomputer", Some(NSColor::systemRedColor())),
                Icon::Paused => ("pause.circle.fill", Some(NSColor::systemOrangeColor())),
            };
            let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str(symbol),
                Some(&NSString::from_str("Doppel")),
            );
            button.setImage(image.as_deref());
            button.setContentTintColor(tint.as_deref());
        }
        self.item.setMenu(Some(&self.menu(menu)));
    }

    /// The menu for `menu`; each pickable item's tag indexes `picks`, set
    /// alongside by [`Self::show`].
    fn menu(&self, menu: &Menu) -> Retained<NSMenu> {
        let mtm = self.mtm();
        let list = NSMenu::new(mtm);
        list.setAutoenablesItems(false);
        let label = |title: &str| {
            let item = self.item_titled(title, None);
            item.setEnabled(false);
            list.addItem(&item);
        };
        if menu.sessions.is_empty() {
            label("No sessions");
        }
        for (tag, session) in (0..).zip(&menu.sessions) {
            let machines: Vec<String> = session.machines.iter().map(ToString::to_string).collect();
            label(&format!("{} · {}", session.client, machines.join(", ")));
            if let Some(running) = &session.running {
                label(&format!("    {running}"));
            }
            let pick = match session.state {
                Run::Going => "Pause",
                Run::Paused => "Resume",
            };
            let item = self.item_titled(pick, Some(tag));
            list.addItem(&item);
            list.addItem(&NSMenuItem::separatorItem(mtm));
        }
        list
    }

    fn item_titled(&self, title: &str, tag: Option<NSInteger>) -> Retained<NSMenuItem> {
        let mtm = self.mtm();
        let action = tag.map(|_| sel!(picked:));
        // SAFETY: `picked:` is the target's method, taking the item.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(title),
                action,
                &NSString::from_str(""),
            )
        };
        if let Some(tag) = tag {
            item.setTag(tag);
            // SAFETY: the target lives as long as the menu bar, which
            // outlives its menus.
            unsafe { item.setTarget(Some(&self.target)) };
        }
        item
    }

    fn show(&mut self, menu: &Menu) {
        self.picks = menu
            .sessions
            .iter()
            .map(|session| match session.state {
                Run::Going => MenuAction::Pause(session.id),
                Run::Paused => MenuAction::Resume(session.id),
            })
            .collect();
        self.draw(menu);
    }

    fn picked(&self, tag: NSInteger) {
        let pick = usize::try_from(tag)
            .ok()
            .and_then(|tag| self.picks.get(tag));
        if let Some(action) = pick {
            self.actions.send(*action);
        }
    }

    fn ask(&mut self, question: &Question, answer: SyncSender<Answer>) {
        self.settle(Answer::Unanswered);
        let panel = QuestionPanel::new(self.mtm(), question, &self.target);
        panel.show();
        self.question = Some((panel, answer));
    }

    /// Closes the question showing, answering it `answer`.
    fn settle(&mut self, answer: Answer) {
        if let Some((panel, sender)) = self.question.take() {
            panel.orderOut(None);
            // A daemon that stopped waiting no longer needs it.
            let _ = sender.try_send(answer);
        }
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and `Target`
    // doesn't implement `Drop`.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "DoppelMenuTarget"]
    #[derive(Debug)]
    struct Target;

    impl Target {
        /// A session's Pause or Resume.
        // SAFETY: an action method's signature.
        #[unsafe(method(picked:))]
        fn picked(&self, item: &NSMenuItem) {
            let tag = item.tag();
            SHOWN.with(|cell| {
                if let Some(shown) = cell.borrow().as_ref() {
                    shown.picked(tag);
                }
            });
        }

        /// A button of the question panel; its tag is the answer.
        // SAFETY: an action method's signature.
        #[unsafe(method(answered:))]
        fn answered(&self, button: &AnyObject) {
            // SAFETY: the panel's buttons are NSButtons, which have a tag.
            let tag: NSInteger = unsafe { msg_send![button, tag] };
            let answer = panel::answer_of(tag);
            SHOWN.with(|cell| {
                if let Some(shown) = cell.borrow_mut().as_mut() {
                    shown.settle(answer);
                }
            });
        }
    }
);

impl Target {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: NSObject's `init`.
        unsafe { msg_send![super(this), init] }
    }
}

/// The menu bar as the daemon reaches it from its threads.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OnMainThread;

impl OnMainThread {
    fn on_main(work: impl FnOnce(&mut Shown) + Send + 'static) {
        DispatchQueue::main().exec_async(move || {
            SHOWN.with(|cell| {
                if let Some(shown) = cell.borrow_mut().as_mut() {
                    work(shown);
                }
            });
        });
    }

    /// Ends [`MenuBar::run`], once the daemon stopped.
    pub(crate) fn stop(self) {
        DispatchQueue::main().exec_async(|| {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let app = NSApplication::sharedApplication(mtm);
            app.stop(None);
            // `stop` takes effect after the next event: post one.
            let wake = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
                NSEventType::ApplicationDefined,
                NSPoint::new(0.0, 0.0),
                NSEventModifierFlags::empty(),
                0.0,
                0,
                None,
                0,
                0,
                0,
            );
            if let Some(wake) = wake {
                app.postEvent_atStart(&wake, true);
            }
        });
    }
}

impl Person for OnMainThread {
    fn show(&self, menu: &Menu) {
        let menu = menu.clone();
        Self::on_main(move |shown| shown.show(&menu));
    }

    fn ask(&self, question: &Question) -> Answer {
        let (sender, answer) = mpsc::sync_channel(1);
        let asked = question.clone();
        Self::on_main(move |shown| shown.ask(&asked, sender));
        match answer.recv_timeout(question.timeout) {
            Ok(answer) => answer,
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                Self::on_main(|shown| shown.settle(Answer::Unanswered));
                Answer::Unanswered
            }
        }
    }
}
