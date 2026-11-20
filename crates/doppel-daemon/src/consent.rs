//! What a person allowed a session to do on this Mac, app by app (see
//! `docs/host-mode.md`). Pure: the shell asks the person through this Mac's
//! agent and records the answer here.
//!
//! A grant belongs to one session and lasts until the session ends. Each
//! class of action in each app is asked about once: allowed, it runs from
//! then on; denied, it is refused from then on without asking again;
//! unanswered, the next call asks again. Allowing an app to be used allows
//! it to be seen; denying it to be seen denies it to be used.

use std::collections::HashMap;

use doppel_desktop::agent::{AppScope, BundleId};

/// A class of action, each with its own grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Class {
    /// Seeing an app: its windows in screenshots, its accessibility elements.
    Look,
    /// Using an app: clicks, keys, typing and actions on its elements.
    Act,
}

impl Class {
    /// What it lets an agent do in `app`, as the person is asked about it.
    pub(crate) fn described(self, app: &str) -> String {
        match self {
            Self::Look => format!("see {app}"),
            Self::Act => format!("see and use {app}"),
        }
    }
}

/// How a person answered a question about a class in an app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Answer {
    /// Allowed until the session ends.
    AllowForSession,
    /// Denied until the session ends.
    Deny,
    /// No answer came: nothing is recorded, and the next call asks again.
    Unanswered,
}

/// What to do with a call that needs a class in an app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decision {
    Allowed,
    /// Ask the person first.
    Ask,
    /// The person denied it earlier in the session.
    Refused,
    /// No one can allow it: Doppel's own apps.
    Never,
}

/// What a person gave a session, by class and app.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Grants(HashMap<(Class, BundleId), Given>);

/// A class's grant in an app, once the person answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Given {
    Allowed,
    Denied,
}

impl Grants {
    /// Bundle identifiers of Doppel's own apps start with this: what asks
    /// the person, and what shows them the agents, is never an agent's.
    const DOPPEL: &str = "dev.doppel.";

    pub(crate) fn decide(&self, class: Class, app: &BundleId) -> Decision {
        if app.starts_with(Self::DOPPEL) {
            return Decision::Never;
        }
        let given = |class| self.0.get(&(class, app.clone())).copied();
        let decided = match class {
            Class::Look => match (given(Class::Look), given(Class::Act)) {
                (Some(Given::Allowed), _) | (_, Some(Given::Allowed)) => Some(Given::Allowed),
                (Some(Given::Denied), _) => Some(Given::Denied),
                (None, Some(Given::Denied) | None) => None,
            },
            Class::Act => match (given(Class::Act), given(Class::Look)) {
                (Some(Given::Allowed), _) => Some(Given::Allowed),
                (Some(Given::Denied), _) | (None, Some(Given::Denied)) => Some(Given::Denied),
                (None, Some(Given::Allowed) | None) => None,
            },
        };
        match decided {
            None => Decision::Ask,
            Some(Given::Allowed) => Decision::Allowed,
            Some(Given::Denied) => Decision::Refused,
        }
    }

    /// The apps `class` is allowed in: what a request of that class may
    /// see or touch.
    pub(crate) fn scope(&self, class: Class) -> AppScope {
        AppScope::new(
            self.0
                .keys()
                .map(|(_, app)| app)
                .filter(|app| self.decide(class, app) == Decision::Allowed)
                .cloned(),
        )
    }

    /// Records the person's answer about `class` in `app`. An answer to one
    /// already answered replaces it: the person had the last word.
    pub(crate) fn answer(&mut self, class: Class, app: BundleId, answer: Answer) {
        match answer {
            Answer::AllowForSession => {
                self.0.insert((class, app), Given::Allowed);
            }
            Answer::Deny => {
                self.0.insert((class, app), Given::Denied);
            }
            Answer::Unanswered => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str) -> BundleId {
        BundleId::new(id).unwrap()
    }

    #[test]
    fn a_class_in_an_app_is_asked_about_until_the_person_answers() {
        let mut grants = Grants::default();
        let text_edit = app("com.apple.TextEdit");
        assert_eq!(grants.decide(Class::Look, &text_edit), Decision::Ask);
        grants.answer(Class::Look, text_edit.clone(), Answer::Unanswered);
        assert_eq!(grants.decide(Class::Look, &text_edit), Decision::Ask);
        grants.answer(Class::Look, text_edit.clone(), Answer::AllowForSession);
        assert_eq!(grants.decide(Class::Look, &text_edit), Decision::Allowed);
        // Another app is asked about on its own.
        assert_eq!(
            grants.decide(Class::Look, &app("com.apple.Safari")),
            Decision::Ask
        );
    }

    #[test]
    fn using_an_app_lets_it_be_seen_but_seeing_it_doesn_t_let_it_be_used() {
        let mut grants = Grants::default();
        let text_edit = app("com.apple.TextEdit");
        grants.answer(Class::Look, text_edit.clone(), Answer::AllowForSession);
        assert_eq!(grants.decide(Class::Act, &text_edit), Decision::Ask);
        let notes = app("com.apple.Notes");
        grants.answer(Class::Act, notes.clone(), Answer::AllowForSession);
        assert_eq!(grants.decide(Class::Look, &notes), Decision::Allowed);
        assert_eq!(
            grants.scope(Class::Look),
            AppScope::new([text_edit.clone(), notes.clone()])
        );
        assert_eq!(grants.scope(Class::Act), AppScope::new([notes]));
    }

    #[test]
    fn a_denial_is_kept_without_asking_again_and_a_hidden_app_can_t_be_used() {
        let mut grants = Grants::default();
        let safari = app("com.apple.Safari");
        grants.answer(Class::Look, safari.clone(), Answer::Deny);
        assert_eq!(grants.decide(Class::Look, &safari), Decision::Refused);
        assert_eq!(grants.decide(Class::Act, &safari), Decision::Refused);
        grants.answer(Class::Look, safari.clone(), Answer::Unanswered);
        assert_eq!(grants.decide(Class::Look, &safari), Decision::Refused);
        // Denied use leaves an allowed look alone.
        let mail = app("com.apple.mail");
        grants.answer(Class::Look, mail.clone(), Answer::AllowForSession);
        grants.answer(Class::Act, mail.clone(), Answer::Deny);
        assert_eq!(grants.decide(Class::Look, &mail), Decision::Allowed);
        assert_eq!(grants.decide(Class::Act, &mail), Decision::Refused);
        assert!(grants.scope(Class::Act).apps().next().is_none());
    }

    #[test]
    fn doppel_s_own_apps_can_never_be_allowed() {
        let mut grants = Grants::default();
        let agent = app("dev.doppel.agent");
        grants.answer(Class::Act, agent.clone(), Answer::AllowForSession);
        assert_eq!(grants.decide(Class::Look, &agent), Decision::Never);
        assert!(grants.scope(Class::Look).apps().next().is_none());
    }

    #[test]
    fn it_stays_pure() {
        let source = include_str!("consent.rs");
        let code = source.split("#[cfg(test)]").next().unwrap_or(source);
        for forbidden in [
            "std::fs",
            "std::io",
            "std::os",
            "std::process",
            "std::thread",
            "std::sync",
            "std::net",
            "Instant::now",
            "SystemTime::now",
            "doppel_host",
            "doppel_protocol",
        ] {
            assert!(!code.contains(forbidden), "consent uses {forbidden}");
        }
    }
}
