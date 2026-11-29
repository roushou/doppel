//! Doppel's launchd agents. doppeld: launchd binds the daemon's socket and
//! starts `doppel daemon run --launchd` at login, keeping it running so its
//! menu-bar item is there; it starts again after it stops, for an upgrade
//! or `doppel daemon stop`. This Mac's agent
//! (`doppel host enable`): launchd keeps it running in the login session.
//!
//! [`LaunchAgent`] and [`ThisMacAgentJob`] are the jobs' descriptions and
//! render their plists (pure); [`Launchctl`] runs `launchctl`, and
//! [`activated_socket`] takes the socket launchd bound.

use std::ffi::{CString, OsStr, OsString};
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::net::UnixListener;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

/// The job: what launchd runs, the socket it binds for it, and its log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LaunchAgent {
    /// `doppel`, then the arguments that make it run the daemon.
    pub(crate) program: Vec<OsString>,
    pub(crate) socket: PathBuf,
    pub(crate) log: PathBuf,
}

impl LaunchAgent {
    pub(crate) const LABEL: &'static str = "dev.doppel.doppeld";
    /// The name launchd and the daemon agree on for the socket.
    const SOCKETS: &'static str = "Listeners";

    /// Where a user's launch agents live.
    pub(crate) fn plist_path(home: &Path) -> PathBuf {
        home.join("Library/LaunchAgents")
            .join(format!("{}.plist", Self::LABEL))
    }

    /// The property list. `RunAtLoad` and `KeepAlive`: the daemon runs from
    /// login on, and again whenever it stops. The socket is the user's own
    /// (mode 0600, written in decimal as plists take it).
    pub(crate) fn plist(&self) -> String {
        let arguments: String = self
            .program
            .iter()
            .map(|argument| format!("\t\t<string>{}</string>\n", Self::escaped(argument)))
            .collect();
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{label}</string>
	<key>ProgramArguments</key>
	<array>
{arguments}	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<true/>
	<key>Sockets</key>
	<dict>
		<key>{sockets}</key>
		<dict>
			<key>SockPathName</key>
			<string>{socket}</string>
			<key>SockPathMode</key>
			<integer>384</integer>
		</dict>
	</dict>
	<key>StandardErrorPath</key>
	<string>{log}</string>
	<key>StandardOutPath</key>
	<string>{log}</string>
	<key>ProcessType</key>
	<string>Interactive</string>
</dict>
</plist>
"#,
            label = Self::LABEL,
            sockets = Self::SOCKETS,
            socket = Self::escaped(self.socket.as_os_str()),
            log = Self::escaped(self.log.as_os_str()),
        )
    }

    /// XML text: the five characters that markup reserves, escaped.
    fn escaped(text: &OsStr) -> String {
        text.to_string_lossy()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
    }
}

/// This Mac's agent as a launchd job: `Doppel Agent.app`'s program on a
/// unix socket, started at login and again whenever it exits, in the GUI
/// session it needs to see and drive the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ThisMacAgentJob {
    pub(crate) program: PathBuf,
    pub(crate) socket: PathBuf,
    pub(crate) log: PathBuf,
}

impl ThisMacAgentJob {
    pub(crate) const LABEL: &'static str = "dev.doppel.this-mac-agent";

    pub(crate) fn plist_path(home: &Path) -> PathBuf {
        home.join("Library/LaunchAgents")
            .join(format!("{}.plist", Self::LABEL))
    }

    pub(crate) fn plist(&self) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{label}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{program}</string>
		<string>--socket</string>
		<string>{socket}</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<true/>
	<key>LimitLoadToSessionType</key>
	<string>Aqua</string>
	<key>StandardErrorPath</key>
	<string>{log}</string>
	<key>StandardOutPath</key>
	<string>{log}</string>
	<key>ProcessType</key>
	<string>Interactive</string>
</dict>
</plist>
"#,
            label = Self::LABEL,
            program = LaunchAgent::escaped(self.program.as_os_str()),
            socket = LaunchAgent::escaped(self.socket.as_os_str()),
            log = LaunchAgent::escaped(self.log.as_os_str()),
        )
    }
}

/// `launchctl`, on the user's GUI domain, for one job.
#[derive(Debug)]
pub(crate) struct Launchctl {
    domain: String,
    label: &'static str,
}

/// What launchd says of the job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JobState {
    NotLoaded,
    /// Loaded, waiting for a connection.
    Waiting,
    Running {
        pid: u32,
    },
}

impl Launchctl {
    /// The job `label` of `uid`'s GUI domain.
    pub(crate) fn for_user(uid: u32, label: &'static str) -> Self {
        Self {
            domain: format!("gui/{uid}"),
            label,
        }
    }

    fn service(&self) -> String {
        format!("{}/{}", self.domain, self.label)
    }

    /// Loads the job from its plist.
    /// Loads the job. launchd finishes unloading a job of the same label
    /// after `bootout` returns, even after `print` stops listing it, and
    /// refuses to load it meanwhile (exit status 5, "Input/output error"),
    /// so that is retried for up to 10 s.
    pub(crate) fn bootstrap(&self, plist: &Path) -> Result<()> {
        const STILL_UNLOADING: i32 = 5;
        const TRIES: u32 = 20;
        const BETWEEN: std::time::Duration = std::time::Duration::from_millis(500);
        let mut command = Command::new("launchctl");
        command.arg("bootstrap").arg(&self.domain).arg(plist);
        for _ in 1..TRIES {
            let output = command.output().context("running launchctl")?;
            if output.status.code() != Some(STILL_UNLOADING) {
                return Self::check(&command, &output);
            }
            std::thread::sleep(BETWEEN);
        }
        Self::run(&mut command)
    }

    /// Unloads the job, stopping the daemon if it runs. Not an error when
    /// it isn't loaded.
    pub(crate) fn bootout(&self) -> Result<()> {
        match self.state()? {
            JobState::NotLoaded => Ok(()),
            JobState::Waiting | JobState::Running { .. } => {
                Self::run(Command::new("launchctl").arg("bootout").arg(self.service()))
            }
        }
    }

    /// Stops the running job: the daemon starts again on the next
    /// connection, and a job kept alive at once.
    pub(crate) fn stop(&self) -> Result<()> {
        Self::run(
            Command::new("launchctl")
                .args(["kill", "SIGTERM"])
                .arg(self.service()),
        )
    }

    pub(crate) fn state(&self) -> Result<JobState> {
        let output = Command::new("launchctl")
            .arg("print")
            .arg(self.service())
            .output()
            .context("running launchctl")?;
        if !output.status.success() {
            return Ok(JobState::NotLoaded);
        }
        Ok(JobState::parse(&String::from_utf8_lossy(&output.stdout)))
    }

    fn run(command: &mut Command) -> Result<()> {
        let output = command.output().context("running launchctl")?;
        Self::check(command, &output)
    }

    fn check(command: &Command, output: &std::process::Output) -> Result<()> {
        if !output.status.success() {
            bail!(
                "{:?} failed: {}",
                command,
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(())
    }
}

impl JobState {
    /// From `launchctl print`: the job runs when it reports a pid.
    fn parse(printed: &str) -> Self {
        printed
            .lines()
            .filter_map(|line| line.trim().strip_prefix("pid = "))
            .find_map(|pid| pid.trim().parse().ok())
            .map_or(Self::Waiting, |pid| Self::Running { pid })
    }
}

/// Which daemon launchd starts on demand, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Installation {
    /// This store's, run by this `doppel`.
    This,
    /// Another store's or another build's: installing this one replaces it.
    Another,
    None,
}

/// The installed job: its plist on disk, and launchd's view of it.
#[derive(Debug)]
pub(crate) struct Service {
    agent: LaunchAgent,
    plist: PathBuf,
    launchctl: Launchctl,
}

impl Service {
    pub(crate) fn new(agent: LaunchAgent, user_home: &Path, uid: u32) -> Self {
        Self {
            agent,
            plist: LaunchAgent::plist_path(user_home),
            launchctl: Launchctl::for_user(uid, LaunchAgent::LABEL),
        }
    }

    /// Writes the plist and loads it, replacing a job loaded before. A
    /// daemon run by hand on the socket must stop first.
    pub(crate) fn install(&self) -> Result<()> {
        if self.launchctl.state()? == JobState::NotLoaded
            && UnixStream::connect(&self.agent.socket).is_ok()
        {
            bail!(
                "a daemon is already answering on {}: stop it (the `doppel daemon run` process) first",
                self.agent.socket.display()
            );
        }
        self.launchctl.bootout()?;
        for dir in [self.plist.parent(), self.agent.socket.parent()]
            .into_iter()
            .flatten()
        {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        Self::remove_if_present(&self.agent.socket)?;
        std::fs::write(&self.plist, self.agent.plist())
            .with_context(|| format!("writing {}", self.plist.display()))?;
        self.launchctl.bootstrap(&self.plist)?;
        self.await_socket()
    }

    /// launchd makes the socket a moment after `bootstrap` returns; a
    /// command right after the install must find it.
    fn await_socket(&self) -> Result<()> {
        const TRIES: u32 = 100;
        const BETWEEN: std::time::Duration = std::time::Duration::from_millis(100);
        for _ in 0..TRIES {
            if self.agent.socket.exists() {
                return Ok(());
            }
            std::thread::sleep(BETWEEN);
        }
        bail!(
            "launchd loaded the daemon but never made its socket {}; see `doppel daemon status`",
            self.agent.socket.display()
        )
    }

    /// Unloads the job, stopping the daemon, and removes its plist and
    /// socket. Machines it started keep running.
    pub(crate) fn uninstall(&self) -> Result<()> {
        self.launchctl.bootout()?;
        Self::remove_if_present(&self.plist)?;
        Self::remove_if_present(&self.agent.socket)
    }

    /// Stops the running daemon, if one runs; launchd starts it again.
    pub(crate) fn stop(&self) -> Result<Option<u32>> {
        match self.launchctl.state()? {
            JobState::Running { pid } => {
                self.launchctl.stop()?;
                Ok(Some(pid))
            }
            JobState::NotLoaded | JobState::Waiting => Ok(None),
        }
    }

    /// Whether launchd has this job's plist, to start this daemon on
    /// demand: one per user, so another store's or build's replaces it.
    pub(crate) fn installation(&self) -> Installation {
        match std::fs::read_to_string(&self.plist) {
            Ok(installed) if installed == self.agent.plist() => Installation::This,
            Ok(_) => Installation::Another,
            Err(_) => Installation::None,
        }
    }

    /// What is installed and running, without starting the daemon:
    /// connecting to launchd's socket would.
    pub(crate) fn status(&self) -> Result<String> {
        let installed = if self.plist.exists() {
            format!("installed: {}", self.plist.display())
        } else {
            "not installed (run `doppel daemon install`)".to_owned()
        };
        let running = match self.launchctl.state()? {
            JobState::Running { pid } => format!("running (pid {pid})"),
            JobState::Waiting => "loaded; starts on the first connection".to_owned(),
            JobState::NotLoaded => {
                if UnixStream::connect(&self.agent.socket).is_ok() {
                    "not loaded; a daemon run by hand answers on the socket".to_owned()
                } else {
                    "not loaded".to_owned()
                }
            }
        };
        Ok(format!(
            "{installed}\nlaunchd: {running}\nsocket: {}\nlog: {}",
            self.agent.socket.display(),
            self.agent.log.display()
        ))
    }

    /// The last `lines` lines of the daemon's log.
    pub(crate) fn log_tail(&self, lines: usize) -> Result<String> {
        let text = match std::fs::read_to_string(&self.agent.log) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => {
                return Err(error).with_context(|| format!("reading {}", self.agent.log.display()));
            }
        };
        let all: Vec<&str> = text.lines().collect();
        let from = all.len().saturating_sub(lines);
        Ok(all
            .iter()
            .skip(from)
            .map(|line| format!("{line}\n"))
            .collect())
    }

    fn remove_if_present(path: &Path) -> Result<()> {
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error).with_context(|| format!("removing {}", path.display())),
        }
    }
}

mod ffi {
    use std::ffi::{c_char, c_int};

    #[expect(unsafe_code, reason = "declaring launchd's C API")]
    unsafe extern "C" {
        /// libSystem: the descriptors launchd bound for the socket `name`
        /// of the calling job, in a buffer the caller frees.
        pub(super) fn launch_activate_socket(
            name: *const c_char,
            fds: *mut *mut c_int,
            count: *mut usize,
        ) -> c_int;
    }
}

/// The socket launchd bound for this job, which runs the daemon.
pub(crate) fn activated_socket() -> Result<UnixListener> {
    let name = CString::new(LaunchAgent::SOCKETS).context("socket name")?;
    let mut fds: *mut std::ffi::c_int = std::ptr::null_mut();
    let mut count: usize = 0;
    #[expect(unsafe_code, reason = "calling launchd's C API")]
    // SAFETY: `name` is a valid C string; `fds` and `count` are valid
    // out-pointers for the call.
    let status =
        unsafe { ffi::launch_activate_socket(name.as_ptr(), &raw mut fds, &raw mut count) };
    if status != 0 {
        bail!(
            "launchd has no socket for this process ({}): run `doppel daemon install`, or `doppel daemon run` without --launchd",
            std::io::Error::from_raw_os_error(status)
        );
    }
    #[expect(unsafe_code, reason = "reading and freeing launchd's buffer")]
    // SAFETY: on success launchd allocated `count` descriptors at `fds`,
    // fresh in this process and owned by no one else; the buffer is
    // ours to free with `free`.
    let owned: Vec<OwnedFd> = unsafe {
        let raw = std::slice::from_raw_parts(fds, count).to_vec();
        nix::libc::free(fds.cast());
        raw.into_iter().map(|fd| OwnedFd::from_raw_fd(fd)).collect()
    };
    let mut owned = owned.into_iter();
    match (owned.next(), owned.next()) {
        (Some(fd), None) => Ok(UnixListener::from(fd)),
        (None, _) => bail!("launchd passed no socket"),
        (Some(_), Some(_)) => bail!("launchd passed more than one socket"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plist_keeps_the_daemon_running_on_a_private_socket() {
        let agent = LaunchAgent {
            program: [
                "/opt/doppel/doppel",
                "--home",
                "/Users/a & b/Doppel",
                "daemon",
                "run",
                "--launchd",
            ]
            .into_iter()
            .map(OsString::from)
            .collect(),
            socket: "/Users/a & b/Doppel/doppeld.socket".into(),
            log: "/Users/a & b/Doppel/doppeld.log".into(),
        };
        let plist = agent.plist();
        assert!(plist.contains("<string>dev.doppel.doppeld</string>"));
        assert!(plist.contains("<string>/Users/a &amp; b/Doppel</string>"));
        assert!(plist.contains("<string>--launchd</string>"));
        assert!(plist.contains("<key>SockPathMode</key>\n\t\t\t<integer>384</integer>"));
        assert!(plist.contains("<key>RunAtLoad</key>\n\t<true/>"));
        assert!(plist.contains("<key>KeepAlive</key>\n\t<true/>"));
    }

    #[test]
    fn this_mac_s_agent_runs_at_login_in_the_gui_session_and_is_kept_alive() {
        let job = ThisMacAgentJob {
            program: "/Users/a & b/Doppel/this-mac/Doppel Agent.app/Contents/MacOS/doppel-agent"
                .into(),
            socket: "/Users/a & b/Doppel/this-mac/agent.socket".into(),
            log: "/Users/a & b/Doppel/this-mac/agent.log".into(),
        };
        let plist = job.plist();
        assert!(plist.contains("<string>dev.doppel.this-mac-agent</string>"));
        assert!(plist.contains(
            "<string>--socket</string>\n\t\t<string>/Users/a &amp; b/Doppel/this-mac/agent.socket</string>"
        ));
        assert!(plist.contains("<key>RunAtLoad</key>\n\t<true/>"));
        assert!(plist.contains("<key>KeepAlive</key>\n\t<true/>"));
        assert!(plist.contains("<string>Aqua</string>"));
        assert!(!plist.contains("Sockets"));
    }

    #[test]
    fn a_running_job_reports_its_pid() {
        let printed = "gui/501/dev.doppel.doppeld = {\n\tactive count = 1\n\tstate = running\n\tpid = 4242\n}";
        assert_eq!(JobState::parse(printed), JobState::Running { pid: 4242 });
        let waiting = "gui/501/dev.doppel.doppeld = {\n\tstate = not running\n}";
        assert_eq!(JobState::parse(waiting), JobState::Waiting);
    }
}
