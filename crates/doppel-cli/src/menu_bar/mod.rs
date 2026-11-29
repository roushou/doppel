//! Doppel.app's menu bar (see `docs/host-mode.md`): the shell's
//! [`Person`]. A status item whose icon says what sessions drive, a menu
//! that lists them with Pause and Resume, the consent question in a panel
//! that only a person's own mouse and keyboard can answer, and an event tap
//! through which touching the Mac takes control (Hand Back gives it back).
//!
//! AppKit runs on the process's main thread ([`MenuBar::run`]); the daemon
//! reaches it from its threads through [`OnMainThread`], which hops each
//! change onto the main queue and waits for answers on a channel.

#![expect(
    unsafe_code,
    reason = "AppKit's bindings: defining a panel subclass and a target, setting targets and actions, and an event tap's callback"
)]

mod panel;
mod touch;

use std::cell::RefCell;
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};

use dispatch2::DispatchQueue;
use doppel_daemon::person::{
    Answer, Icon, Menu, Person, PersonAction, PersonActions, Question, Run, ThisMacControl,
};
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
use touch::{Settle, Tap};

/// Doppel.app's menu bar, on the main thread.
#[derive(Debug)]
pub(crate) struct MenuBar {
    mtm: MainThreadMarker,
}

impl MenuBar {
    /// Puts Doppel in the menu bar, if this process can reach the login
    /// session's window server; `None` without one (a daemon over SSH).
    /// What the person picks goes to `actions`.
    pub(crate) fn start(actions: PersonActions) -> Option<(Self, OnMainThread)> {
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
            tap: None,
            asked_to_watch: false,
            touch_takes_control: false,
            settle: Settle::Settled,
        };
        shown.draw(&Menu {
            icon: Icon::Idle,
            this_mac: ThisMacControl::Agents,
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
    actions: PersonActions,
    /// What each menu item's tag picks.
    picks: Vec<PersonAction>,
    /// The question showing, and where its answer goes.
    question: Option<(Retained<QuestionPanel>, SyncSender<Answer>)>,
    /// Watching the person's input, once a session drove this Mac and they
    /// allowed Input Monitoring.
    tap: Option<Tap>,
    /// Whether Input Monitoring was asked for.
    asked_to_watch: bool,
    /// Whether touching the Mac takes control now, as the menu last shown
    /// says; off once a touch took it, until the daemon says again.
    touch_takes_control: bool,
    settle: Settle,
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
                Icon::Hand => ("hand.raised.fill", Some(NSColor::systemBlueColor())),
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
    /// alongside by [`Self::show`] in the same order.
    fn menu(&self, menu: &Menu) -> Retained<NSMenu> {
        let mtm = self.mtm();
        let list = NSMenu::new(mtm);
        list.setAutoenablesItems(false);
        let label = |title: &str| {
            let item = self.item_titled(title, None);
            item.setEnabled(false);
            list.addItem(&item);
        };
        let mut tags = 0..;
        match menu.this_mac {
            ThisMacControl::Person => {
                list.addItem(&self.item_titled("Hand Back", tags.next()));
                list.addItem(&NSMenuItem::separatorItem(mtm));
            }
            ThisMacControl::Agents => {}
        }
        if menu.sessions.is_empty() {
            label("No sessions");
        }
        for (tag, session) in tags.zip(&menu.sessions) {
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
        let hand_back = match menu.this_mac {
            ThisMacControl::Person => Some(PersonAction::HandBack),
            ThisMacControl::Agents => None,
        };
        self.picks = hand_back
            .into_iter()
            .chain(menu.sessions.iter().map(|session| match session.state {
                Run::Going => PersonAction::Pause(session.id),
                Run::Paused => PersonAction::Resume(session.id),
            }))
            .collect();
        self.touch_takes_control = menu.icon.touch_takes_control();
        if self.touch_takes_control && self.tap.is_none() {
            self.tap = Tap::start(&mut self.asked_to_watch);
        }
        self.draw(menu);
    }

    fn picked(&mut self, tag: NSInteger) {
        let pick = usize::try_from(tag)
            .ok()
            .and_then(|tag| self.picks.get(tag))
            .copied();
        if let Some(action) = pick {
            if action == PersonAction::HandBack {
                self.settle = Settle::from_now();
            }
            self.actions.send(action);
        }
    }

    /// The person touched the Mac at `at` (the event's time).
    fn touched(&mut self, at: u64) {
        // A question showing is answered by touching: it takes nothing.
        if !self.touch_takes_control || self.question.is_some() {
            return;
        }
        let (taken, settle) = self.settle.touched(at);
        self.settle = settle;
        if taken {
            self.touch_takes_control = false;
            self.actions.send(PersonAction::TakeControl);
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
        /// Hand Back, or a session's Pause or Resume.
        // SAFETY: an action method's signature.
        #[unsafe(method(picked:))]
        fn picked(&self, item: &NSMenuItem) {
            let tag = item.tag();
            SHOWN.with(|cell| {
                if let Some(shown) = cell.borrow_mut().as_mut() {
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
