//! A request as it arrives: who may ask it, the machine it names (parsed
//! once, so a bad name is refused before it joins a session or a line),
//! whether it waits its turn, what it may do to the guest, and, when it
//! names this Mac, whether it can run there and the grant it needs.

use doppel_machine::machine::{MachineKind, MachineName};
use doppel_protocol::pb::daemon::v1::daemon_request::Operation;

use crate::call_events::Guest;
use crate::consent::Class;
use crate::requests::Refusal;
use crate::requests::handle::{Askers, OnThisMac, Traits, Turn};

/// What a request is, settled before it runs.
#[derive(Debug, Clone)]
pub(crate) struct Arrival {
    pub(crate) askers: Askers,
    pub(crate) turn: Turn,
    pub(crate) guest: Guest,
    /// The machine it names; a name that isn't one never gets here.
    pub(crate) machine: Option<MachineName>,
    pub(crate) looked_for: Option<String>,
    /// The grant it needs from the person: only on this Mac, and only for
    /// a request that can run there.
    pub(crate) needs: Option<Class>,
}

impl Arrival {
    /// # Errors
    /// The machine it names isn't a machine name, or is this Mac, where
    /// the request can't run.
    pub(crate) fn of(operation: Option<&Operation>) -> Result<Self, Refusal> {
        let Some(traits) = operation.map(Traits::of) else {
            return Ok(Self {
                askers: Askers::Anyone,
                turn: Turn::Skips,
                guest: Guest::Kept,
                machine: None,
                looked_for: None,
                needs: None,
            });
        };
        let machine = traits.machine?;
        let needs = match machine.as_ref().map(MachineKind::of) {
            None | Some(MachineKind::Vm(_)) => None,
            Some(MachineKind::ThisMac) => match traits.on_this_mac {
                OnThisMac::Needs(class) => Some(class),
                OnThisMac::Free => None,
                OnThisMac::Unsupported(why) => return Err(Refusal::Unsupported(why)),
            },
        };
        Ok(Self {
            askers: traits.askers,
            turn: traits.turn,
            guest: traits.guest,
            machine,
            looked_for: traits.looked_for.map(str::to_owned),
            needs,
        })
    }

    /// The machine whose line it takes its place in, in the order requests
    /// arrived (see [`crate::scheduler`]): only one that waits its turn.
    pub(crate) fn reserves(&self) -> Option<MachineName> {
        match self.turn {
            Turn::Waits => self.machine.clone(),
            Turn::Skips => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use doppel_protocol::pb::daemon::v1 as daemon;
    use doppel_protocol::rpc::Rpc;

    use super::*;

    #[test]
    fn a_bad_machine_name_is_refused_on_arrival_by_its_own_field() {
        let fork = daemon::ForkMachine {
            source: "Not A Name".into(),
            ..Default::default()
        };
        let refused = Arrival::of(Some(&fork.into_operation())).unwrap_err();
        assert!(
            matches!(
                refused,
                Refusal::Argument {
                    field: "source",
                    ..
                }
            ),
            "{refused:?}"
        );
    }

    #[test]
    fn only_a_request_that_waits_takes_a_place_in_its_machine_s_line() {
        let start = daemon::StartMachine {
            name: "dev".into(),
            ..Default::default()
        };
        let arrival = Arrival::of(Some(&start.into_operation())).unwrap();
        assert_eq!(arrival.reserves(), Some("dev".parse().unwrap()));
        let control = daemon::TakeControl { name: "dev".into() };
        let arrival = Arrival::of(Some(&control.into_operation())).unwrap();
        assert_eq!(
            (arrival.machine.is_some(), arrival.reserves()),
            (true, None)
        );
        assert!(Arrival::of(None).unwrap().machine.is_none());
    }

    #[test]
    fn on_this_mac_a_look_or_an_act_needs_a_grant_and_what_only_a_vm_can_do_is_refused() {
        let snapshot = daemon::TakeSnapshot {
            name: "this-mac".into(),
            ..Default::default()
        };
        let arrival = Arrival::of(Some(&snapshot.into_operation())).unwrap();
        assert_eq!(arrival.needs, Some(Class::Look));
        let on_vm = daemon::TakeSnapshot {
            name: "dev".into(),
            ..Default::default()
        };
        assert_eq!(
            Arrival::of(Some(&on_vm.into_operation())).unwrap().needs,
            None
        );
        for refused in [
            daemon::StopMachine {
                name: "this-mac".into(),
                ..Default::default()
            }
            .into_operation(),
            daemon::RollBack {
                name: "this-mac".into(),
                ..Default::default()
            }
            .into_operation(),
            daemon::RunProgram {
                name: "this-mac".into(),
                ..Default::default()
            }
            .into_operation(),
            daemon::TakeScreenshot {
                name: "this-mac".into(),
                via: daemon::Via::Host as i32,
                ..Default::default()
            }
            .into_operation(),
        ] {
            let refused = Arrival::of(Some(&refused)).unwrap_err();
            assert!(matches!(refused, Refusal::Unsupported(_)), "{refused:?}");
        }
        let input = daemon::SendInput {
            name: "this-mac".into(),
            ..Default::default()
        };
        assert_eq!(
            Arrival::of(Some(&input.into_operation())).unwrap().needs,
            Some(Class::Act)
        );
        let shot = daemon::TakeScreenshot {
            name: "this-mac".into(),
            via: daemon::Via::Agent as i32,
            ..Default::default()
        };
        assert_eq!(
            Arrival::of(Some(&shot.into_operation())).unwrap().needs,
            Some(Class::Look)
        );
    }
}
