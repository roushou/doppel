//! `host`: host mode, where agents drive this Mac itself as the machine
//! `this-mac` (docs/host-mode.md). `enable` keeps `Doppel Agent.app`
//! running in the login session on a socket only this user reaches;
//! `disable` stops it.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, bail};
use clap::Subcommand;
use doppel_machine::bundle::ThisMacDir;
use doppel_machine::machine::MachineName;

use crate::context::{Context, InstallDir};
use crate::launchd::{JobState, Launchctl, ThisMacAgentJob};
use crate::report::Report;

#[derive(Debug, Subcommand)]
pub(crate) enum HostCommand {
    /// Let agents drive this Mac as the machine `this-mac`, through an MCP
    /// session (`doppel mcp --machine this-mac`). Each session asks the
    /// person at the screen, from Doppel's menu-bar item, before it may see
    /// or use each app. Installs `Doppel Agent.app` in the data directory and keeps it
    /// running at login. Give it Accessibility and Screen Recording in
    /// System Settings when macOS asks.
    Enable {
        /// The zipped app from scripts/build.sh. Defaults to the one next to `doppel`.
        #[arg(long)]
        archive: Option<PathBuf>,
    },
    /// Stop driving this Mac: unload the agent. Its app stays, with the
    /// grants macOS gave it, for the next `enable`.
    Disable,
    /// Whether host mode is on, and where its agent listens.
    Status,
}

impl HostCommand {
    pub(crate) fn run(self, ctx: &Context) -> Result<Report> {
        let host = Host::of(ctx)?;
        Ok(Report::Service(match self {
            Self::Enable { archive } => {
                let archive = match archive {
                    Some(path) => path,
                    None => InstallDir::current()?.agent_archive(),
                };
                host.enable(&archive)?;
                format!(
                    "{}\n\nAgents reach this Mac as `{}`. If macOS asks, allow Doppel Agent \
                     Accessibility and Screen Recording (System Settings > Privacy & Security).",
                    host.status()?,
                    MachineName::THIS_MAC
                )
            }
            Self::Disable => {
                host.disable()?;
                host.status()?
            }
            Self::Status => host.status()?,
        }))
    }
}

/// This Mac's agent: its files in the data root and its launchd job.
struct Host {
    dir: ThisMacDir,
    job: ThisMacAgentJob,
    plist: PathBuf,
    launchctl: Launchctl,
}

impl Host {
    fn of(ctx: &Context) -> Result<Self> {
        let dir = ctx.machines().store().root().this_mac();
        let socket = dir.agent_socket()?.path().to_path_buf();
        let job = ThisMacAgentJob {
            program: dir.agent_program(),
            socket,
            log: dir.path().join("agent.log"),
        };
        let user_home = std::env::home_dir().context("no home directory")?;
        Ok(Self {
            dir,
            job,
            plist: ThisMacAgentJob::plist_path(&user_home),
            launchctl: Launchctl::for_user(nix::unistd::getuid().as_raw(), ThisMacAgentJob::LABEL),
        })
    }

    /// Stops a running agent, puts the app from `archive` in place, and
    /// loads the job, which starts it.
    fn enable(&self, archive: &Path) -> Result<()> {
        if !archive.is_file() {
            bail!(
                "no agent app at {}: build it with scripts/build.sh, or pass --archive",
                archive.display()
            );
        }
        self.launchctl.bootout()?;
        self.unpack(archive)?;
        if let Some(dir) = self.plist.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        std::fs::write(&self.plist, self.job.plist())
            .with_context(|| format!("writing {}", self.plist.display()))?;
        self.launchctl.bootstrap(&self.plist)
    }

    /// Unpacks the app beside where it goes, then swaps it in, so a failed
    /// unpack leaves the app that was there.
    fn unpack(&self, archive: &Path) -> Result<()> {
        let dir = self.dir.path();
        let staging = dir.join(".staging");
        Self::remove_dir_if_present(&staging)?;
        std::fs::create_dir_all(&staging)
            .with_context(|| format!("creating {}", staging.display()))?;
        let status = Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .arg(archive)
            .arg(&staging)
            .status()
            .context("running ditto")?;
        if !status.success() {
            bail!("unpacking {} failed ({status})", archive.display());
        }
        let unpacked = staging.join("Doppel Agent.app");
        if !unpacked.is_dir() {
            bail!("{} doesn't hold Doppel Agent.app", archive.display());
        }
        let app = self.dir.agent_app();
        Self::remove_dir_if_present(&app)?;
        std::fs::rename(&unpacked, &app)
            .with_context(|| format!("moving the app to {}", app.display()))?;
        Self::remove_dir_if_present(&staging)
    }

    /// Unloads the job, stopping the agent, and removes its plist. The
    /// app stays, so macOS keeps its grants for the next `enable`.
    fn disable(&self) -> Result<()> {
        self.launchctl.bootout()?;
        match std::fs::remove_file(&self.plist) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error).with_context(|| format!("removing {}", self.plist.display())),
        }
    }

    fn status(&self) -> Result<String> {
        let on = if self.plist.exists() {
            format!("host mode: on ({})", self.plist.display())
        } else {
            "host mode: off (run `doppel host enable`)".to_owned()
        };
        let agent = match self.launchctl.state()? {
            JobState::Running { pid } => format!("running (pid {pid})"),
            JobState::Waiting => "loaded, not running; see its log".to_owned(),
            JobState::NotLoaded => "not loaded".to_owned(),
        };
        Ok(format!(
            "{on}\nagent: {agent}\nsocket: {}\nlog: {}",
            self.job.socket.display(),
            self.job.log.display()
        ))
    }

    fn remove_dir_if_present(path: &Path) -> Result<()> {
        match std::fs::remove_dir_all(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error).with_context(|| format!("removing {}", path.display())),
        }
    }
}
