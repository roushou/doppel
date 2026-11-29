//! The daemon's side of the [`Person`](super::Person) port: it keeps the
//! menu in step with the scheduler, and carries out what the person does:
//! what they pick in the menu, and touching this Mac while a session
//! drives it. Each runs on a thread of its own while the daemon serves.

use std::time::Duration;

use doppel_host::agent::AgentError;
use doppel_host::capabilities::WallClock;
use doppel_host::files::Filesystem;
use doppel_host::machines::MachineError;
use doppel_machine::machine::MachineName;

use super::{Inbox, Menu, PersonAction, PersonInbox};
use crate::Daemon;
use crate::scheduler::Holder;

/// How long each loop waits before checking whether the daemon is stopping.
const CHECK: Duration = Duration::from_secs(1);

/// How long this Mac's agent has to hold or release input: it answers at
/// once, even mid-request.
const HOLD_TIMEOUT: Duration = Duration::from_secs(5);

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
            let (generation, overview) = self.scheduler.changes(seen, CHECK);
            seen = generation;
            let menu = Menu::of(&overview);
            if shown.as_ref() != Some(&menu) {
                self.person.show(&menu);
                shown = Some(menu);
            }
        }
    }

    /// Carries out what the person does, until the daemon stops or the
    /// menu bar goes.
    pub(crate) fn take_person_actions(&self, inbox: &PersonInbox) {
        while !self.serving.stopping() {
            match inbox.next(CHECK) {
                Inbox::Action(action) => self.on_person(action),
                Inbox::Nothing => {}
                Inbox::Closed => return,
            }
        }
    }

    fn on_person(&self, action: PersonAction) {
        let (done, session, what) = match action {
            PersonAction::Pause(session) => {
                (self.scheduler.pause(session.get()), session, "paused")
            }
            PersonAction::Resume(session) => {
                (self.scheduler.resume(session.get()), session, "resumed")
            }
            PersonAction::TakeControl => return self.person_takes_this_mac(),
            PersonAction::HandBack => return self.person_hands_back_this_mac(),
        };
        match done {
            Ok(()) => eprintln!("doppeld: {session} {what} from the menu"),
            // The session may have ended, or changed, since the menu showed it.
            Err(error) => eprintln!("doppeld: {session} not {what} from the menu: {error}"),
        }
    }

    /// The person touched this Mac: the sessions' calls on it wait, and
    /// the agent stops what it's sending.
    fn person_takes_this_mac(&self) {
        let this_mac = MachineName::this_mac();
        let now = self.machines.clock().now();
        if let Err(error) = self
            .scheduler
            .take_control(Holder::ThisMacPerson, &this_mac, now)
        {
            // Touching it again while they have it changes nothing.
            eprintln!("doppeld: {this_mac}: not taken by touch: {error}");
            return;
        }
        eprintln!("doppeld: {this_mac}: the person at it took control");
        if let Err(error) = self.hold_input(Hold::Held) {
            // Its calls still wait; only one already under way goes on.
            eprintln!("doppeld: {this_mac}: the agent didn't hold its input: {error}");
        }
    }

    /// Hand Back: the agent may send input again, and the sessions' calls go
    /// on, each noting that a person had this Mac.
    fn person_hands_back_this_mac(&self) {
        let this_mac = MachineName::this_mac();
        if let Err(error) = self.hold_input(Hold::Released) {
            // An agent that restarted holds nothing.
            eprintln!("doppeld: {this_mac}: the agent didn't release its input: {error}");
        }
        let now = self.machines.clock().now();
        match self
            .scheduler
            .hand_back(Holder::ThisMacPerson, &this_mac, now)
        {
            Ok(()) => eprintln!("doppeld: {this_mac}: handed back to the agents"),
            Err(error) => eprintln!("doppeld: {this_mac}: not handed back: {error}"),
        }
    }

    /// Tells this Mac's agent whether the person holds its input.
    fn hold_input(&self, hold: Hold) -> Result<(), MachineError> {
        let by = self.machines.within(HOLD_TIMEOUT);
        let mut agent = self.machines.this_mac().agent(by)?;
        let sent: Result<(), AgentError> = match hold {
            Hold::Held => agent.hold_input(by),
            Hold::Released => agent.release_input(by),
        };
        Ok(sent?)
    }
}

/// Whether the person at this Mac holds the agent's input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hold {
    Held,
    Released,
}
