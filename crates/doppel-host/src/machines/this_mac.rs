//! The Mac the daemon runs on, as a machine: no bundle and no VMM, only the
//! agent `doppel host enable` keeps running in the user's session, on a
//! unix socket in the data root.

use std::os::unix::net::UnixStream;
use std::path::PathBuf;

use doppel_desktop::deadline::Deadline;
use doppel_machine::bundle::ThisMacDir;
use doppel_machine::machine::MachineName;

use super::MachineError;
use crate::agent::AgentClient;
use crate::capabilities::Clock;
use crate::store::StoreError;

/// This Mac's agent, to connect to.
#[derive(Debug)]
pub struct ThisMac<'m, C> {
    dir: ThisMacDir,
    clock: &'m C,
}

impl<'m, C: Clock> ThisMac<'m, C> {
    pub(super) const fn new(dir: ThisMacDir, clock: &'m C) -> Self {
        Self { dir, clock }
    }

    /// A fresh connection to the agent, made by `by`.
    ///
    /// # Errors
    /// Nothing listening (host mode is off, or the agent isn't running),
    /// a listener that isn't this user's, or a failed handshake.
    pub fn agent(&self, by: Deadline) -> Result<AgentClient<&'m C>, MachineError> {
        self.open(self.clock, by)
    }

    /// A connection to keep between calls (it owns a copy of the clock),
    /// subscribed to the agent's events when it can push them.
    ///
    /// # Errors
    /// As [`Self::agent`], or a failed subscription.
    pub fn connect_agent(&self, by: Deadline) -> Result<AgentClient<C>, MachineError>
    where
        C: Clone,
    {
        let mut client = self.open(self.clock.clone(), by)?;
        client.subscribe(by)?;
        Ok(client)
    }

    fn open<K: Clock>(&self, clock: K, by: Deadline) -> Result<AgentClient<K>, MachineError> {
        let socket = self.dir.agent_socket().map_err(StoreError::from)?;
        let path = socket.path().to_path_buf();
        let stream =
            UnixStream::connect(&path).map_err(|source| MachineError::ThisMacUnreachable {
                socket: path.clone(),
                source,
            })?;
        Self::check_peer(&stream, path)?;
        AgentClient::connect(stream, clock, by).map_err(|source| MachineError::AgentHandshake {
            machine: MachineName::this_mac(),
            source,
        })
    }

    /// The agent must run as this user: the socket's directory says so,
    /// and this holds even if its mode was changed since.
    fn check_peer(stream: &UnixStream, socket: PathBuf) -> Result<(), MachineError> {
        let (uid, _gid) =
            nix::unistd::getpeereid(stream).map_err(|errno| MachineError::ThisMacUnreachable {
                socket: socket.clone(),
                source: errno.into(),
            })?;
        let ours = nix::unistd::geteuid();
        if uid == ours {
            Ok(())
        } else {
            Err(MachineError::ThisMacStranger {
                socket,
                uid: uid.as_raw(),
            })
        }
    }
}
