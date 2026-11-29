//! The daemon's side of the [`Person`](super::Person) port: it keeps the
//! menu in step with the scheduler, and carries out what the person picks
//! in it. Each runs on a thread of its own while the daemon serves.

use std::time::Duration;

use doppel_host::capabilities::WallClock;
use doppel_host::files::Filesystem;

use super::{Inbox, Menu, MenuAction, MenuInbox};
use crate::Daemon;

/// How long each loop waits before checking whether the daemon is stopping.
const CHECK: Duration = Duration::from_secs(1);

impl<C, F> Daemon<C, F>
where
    C: WallClock + Clone + Send + Sync,
    F: Filesystem + Sync,
{
    /// Shows the person the menu whenever what it would show changes,
    /// until the daemon stops.
    pub(crate) fn show_menu(&self) {
        let mut seen = 0;
        let mut shown = None;
        while !self.serving.stopping() {
            let (generation, sessions) = self.scheduler.changes(seen, CHECK);
            seen = generation;
            let menu = Menu::of(&sessions);
            if shown.as_ref() != Some(&menu) {
                self.person.show(&menu);
                shown = Some(menu);
            }
        }
    }

    /// Carries out what the person picks in the menu, until the daemon
    /// stops or the menu goes.
    pub(crate) fn take_menu_actions(&self, inbox: &MenuInbox) {
        while !self.serving.stopping() {
            match inbox.next(CHECK) {
                Inbox::Action(action) => self.on_menu(action),
                Inbox::Nothing => {}
                Inbox::Closed => return,
            }
        }
    }

    fn on_menu(&self, action: MenuAction) {
        let (done, session, what) = match action {
            MenuAction::Pause(session) => (self.scheduler.pause(session.get()), session, "paused"),
            MenuAction::Resume(session) => {
                (self.scheduler.resume(session.get()), session, "resumed")
            }
        };
        match done {
            Ok(()) => eprintln!("doppeld: {session} {what} from the menu"),
            // The session may have ended, or changed, since the menu showed it.
            Err(error) => eprintln!("doppeld: {session} not {what} from the menu: {error}"),
        }
    }
}
