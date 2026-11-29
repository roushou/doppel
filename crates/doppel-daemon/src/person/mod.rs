//! The person at this Mac's screen, as the daemon reaches them (see
//! `docs/host-mode.md`): the [`Person`] port shows them the [`Menu`] and
//! asks them [`Question`]s, and what they pick in the menu comes back as
//! [`MenuAction`]s. The shell implements the port with Doppel.app's menu
//! bar; without a login session there is [`NoPerson`], who answers nothing.
//!
//! [`Menu::of`] is pure: what the menu shows follows from the scheduler's
//! sessions alone.

mod shell;

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use doppel_machine::machine::{MachineKind, MachineName};

pub use crate::consent::Answer;
use crate::scheduler::SessionView;
use crate::scheduler::session::SessionState;
pub use doppel_machine::activity::SessionId;

/// The person at this Mac, behind Doppel.app's menu bar.
pub trait Person: Send + Sync + std::fmt::Debug {
    /// Shows `menu` from now on.
    fn show(&self, menu: &Menu);

    /// Asks `question`, and waits for the answer until its timeout:
    /// [`Answer::Unanswered`] then.
    fn ask(&self, question: &Question) -> Answer;
}

/// No one at the screen: a daemon started without a login session. Every
/// question goes unanswered, so nothing on this Mac is ever allowed.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoPerson;

impl Person for NoPerson {
    fn show(&self, _menu: &Menu) {}

    fn ask(&self, _question: &Question) -> Answer {
        Answer::Unanswered
    }
}

/// A question about what a session may do on this Mac.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    /// Who asks: the session's client, in its own words.
    pub client: String,
    /// What it would be allowed to do, in a few words ("see and use TextEdit").
    pub action: String,
    /// How long the question stays up.
    pub timeout: Duration,
}

/// What Doppel.app's menu bar shows: an icon, and the open sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Menu {
    pub icon: Icon,
    /// In the order they opened.
    pub sessions: Vec<MenuSession>,
}

/// The menu bar's icon, from the most telling session state down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    /// No session is open.
    Idle,
    /// Sessions are open, and none drives this Mac.
    Vms,
    /// A session drives this Mac, and isn't paused.
    ThisMac,
    /// Every session that drives this Mac is paused.
    Paused,
}

/// One open session, as the menu lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuSession {
    pub id: SessionId,
    pub client: String,
    /// In first-use order.
    pub machines: Vec<MachineName>,
    /// The caption of the call it runs now, if any.
    pub running: Option<String>,
    pub state: Run,
}

/// Whether a session's calls go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Run {
    Going,
    Paused,
}

impl Menu {
    /// What the menu shows for the scheduler's open `sessions`.
    pub(crate) fn of(sessions: &[SessionView]) -> Self {
        let sessions: Vec<MenuSession> = sessions
            .iter()
            .filter_map(|session| {
                let state = match session.state {
                    SessionState::Active => Run::Going,
                    SessionState::Paused => Run::Paused,
                    SessionState::Ended(_) => return None,
                };
                Some(MenuSession {
                    id: session.id,
                    client: session.client.clone(),
                    machines: session.machines.clone(),
                    running: session.running.first().cloned(),
                    state,
                })
            })
            .collect();
        let on_this_mac = |session: &&MenuSession| {
            session
                .machines
                .iter()
                .any(|machine| match MachineKind::of(machine) {
                    MachineKind::ThisMac => true,
                    MachineKind::Vm(_) => false,
                })
        };
        let mut driving = sessions.iter().filter(on_this_mac).peekable();
        let icon = if driving.peek().is_none() {
            if sessions.is_empty() {
                Icon::Idle
            } else {
                Icon::Vms
            }
        } else if driving.all(|session| session.state == Run::Paused) {
            Icon::Paused
        } else {
            Icon::ThisMac
        };
        Self { icon, sessions }
    }
}

/// What the person picked in the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    Pause(SessionId),
    Resume(SessionId),
}

/// Where the menu sends what the person picked: the shell's side of the
/// channel to the daemon.
#[derive(Debug, Clone)]
pub struct MenuActions(Sender<MenuAction>);

impl MenuActions {
    /// Sends `action` to the daemon; one sent after it stopped is dropped.
    pub fn send(&self, action: MenuAction) {
        let _ = self.0.send(action);
    }
}

/// The daemon's side of the channel from the menu.
#[derive(Debug)]
pub struct MenuInbox(Receiver<MenuAction>);

impl MenuInbox {
    /// A channel from the menu to the daemon.
    #[must_use]
    pub fn channel() -> (MenuActions, Self) {
        let (sender, receiver) = mpsc::channel();
        (MenuActions(sender), Self(receiver))
    }

    /// The next action, if one comes within `wait`.
    pub(crate) fn next(&self, wait: Duration) -> Inbox {
        match self.0.recv_timeout(wait) {
            Ok(action) => Inbox::Action(action),
            Err(RecvTimeoutError::Timeout) => Inbox::Nothing,
            Err(RecvTimeoutError::Disconnected) => Inbox::Closed,
        }
    }
}

/// What the inbox had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Inbox {
    Action(MenuAction),
    Nothing,
    /// The menu is gone: nothing more will come.
    Closed,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scheduler::session::SessionEnd;

    fn session(id: u64, machines: &[&str], state: SessionState) -> SessionView {
        SessionView {
            id: SessionId::from(id),
            client: format!("client {id}"),
            machines: machines.iter().map(|name| name.parse().unwrap()).collect(),
            answered: 0,
            running: vec!["click Save".into(), "type".into()],
            state,
        }
    }

    #[test]
    fn the_icon_says_what_drives_this_mac_and_ended_sessions_go() {
        assert_eq!(Menu::of(&[]).icon, Icon::Idle);
        let vm = session(1, &["dev"], SessionState::Active);
        assert_eq!(Menu::of(std::slice::from_ref(&vm)).icon, Icon::Vms);
        let driving = session(2, &["dev", "this-mac"], SessionState::Active);
        let paused = session(3, &["this-mac"], SessionState::Paused);
        assert_eq!(
            Menu::of(&[vm.clone(), driving.clone(), paused.clone()]).icon,
            Icon::ThisMac
        );
        assert_eq!(Menu::of(&[vm.clone(), paused.clone()]).icon, Icon::Paused);
        let ended = session(
            4,
            &["this-mac"],
            SessionState::Ended(SessionEnd::Disconnected),
        );
        let menu = Menu::of(&[vm, ended]);
        assert_eq!(menu.icon, Icon::Vms);
        assert_eq!(menu.sessions.len(), 1);
        assert_eq!(menu.sessions[0].running.as_deref(), Some("click Save"));
    }

    #[test]
    fn it_stays_pure() {
        let source = include_str!("mod.rs");
        let code = source.split("#[cfg(test)]").next().unwrap_or(source);
        for forbidden in [
            "std::fs",
            "std::io",
            "std::process",
            "std::thread",
            "std::net",
            "Instant::now",
            "SystemTime::now",
            "doppel_host",
            "doppel_protocol",
        ] {
            assert!(!code.contains(forbidden), "person uses {forbidden}");
        }
    }
}
