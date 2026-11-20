//! What a person allowed a session to do on this Mac (see
//! `docs/host-mode.md`). Pure: the shell asks the person through this Mac's
//! agent and records the answer here.
//!
//! A grant belongs to one session and lasts until the session ends. Each
//! class of action is asked about once: allowed, it runs from then on;
//! denied, it is refused from then on without asking again; unanswered,
//! the next call asks again.

use std::collections::HashMap;

/// A class of action, each with its own grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Class {
    /// Seeing this Mac: its status, screen and accessibility elements.
    Look,
}

impl Class {
    /// What it lets an agent do, as the person is asked about it.
    pub(crate) const fn described(self) -> &'static str {
        match self {
            Self::Look => "see this Mac's screen and the apps on it",
        }
    }
}

/// How a person answered a question about a class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Answer {
    /// Allowed until the session ends.
    AllowForSession,
    /// Denied until the session ends.
    Deny,
    /// No answer came: nothing is recorded, and the next call asks again.
    Unanswered,
}

/// What to do with a call that needs a class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decision {
    Allowed,
    /// Ask the person first.
    Ask,
    /// The person denied it earlier in the session.
    Refused,
}

/// What a person gave a session, by class.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Grants(HashMap<Class, Given>);

/// A class's grant, once the person answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Given {
    Allowed,
    Denied,
}

impl Grants {
    pub(crate) fn decide(&self, class: Class) -> Decision {
        match self.0.get(&class) {
            None => Decision::Ask,
            Some(Given::Allowed) => Decision::Allowed,
            Some(Given::Denied) => Decision::Refused,
        }
    }

    /// Records the person's answer about `class`. An answer to a class
    /// already answered replaces it: the person had the last word.
    pub(crate) fn answer(&mut self, class: Class, answer: Answer) {
        match answer {
            Answer::AllowForSession => {
                self.0.insert(class, Given::Allowed);
            }
            Answer::Deny => {
                self.0.insert(class, Given::Denied);
            }
            Answer::Unanswered => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_class_is_asked_about_until_the_person_answers() {
        let mut grants = Grants::default();
        assert_eq!(grants.decide(Class::Look), Decision::Ask);
        grants.answer(Class::Look, Answer::Unanswered);
        assert_eq!(grants.decide(Class::Look), Decision::Ask);
        grants.answer(Class::Look, Answer::AllowForSession);
        assert_eq!(grants.decide(Class::Look), Decision::Allowed);
    }

    #[test]
    fn a_denial_is_kept_without_asking_again() {
        let mut grants = Grants::default();
        grants.answer(Class::Look, Answer::Deny);
        assert_eq!(grants.decide(Class::Look), Decision::Refused);
        // A later non-answer doesn't undo it.
        grants.answer(Class::Look, Answer::Unanswered);
        assert_eq!(grants.decide(Class::Look), Decision::Refused);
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
