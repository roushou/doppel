//! `daemon`: doppeld itself, its LaunchAgent, its browser listener and the
//! tokens that let browsers in.

use anyhow::{Result, bail};
use clap::Subcommand;
use doppel_host::capabilities::{OsEntropy, SystemClock, WallClock as _};

use doppel_daemon::person::PersonInbox;

use crate::context::Context;
use crate::menu_bar::MenuBar;
use crate::program_file::ProgramFile;
use crate::report::Report;
use crate::{launchd, signals, tokens};

/// doppeld, the daemon that owns your machines (docs/doppeld.md): `ls`,
/// `status`, `start`, `login`, `stop`, `pause`, `resume`, `checkpoint`,
/// `forget-checkpoint`, `fork`, `fork-run`, `restore`, `sessions` and
/// `mcp` go through it. `install` has
/// launchd start it when they need it.
#[derive(Debug, Subcommand)]
pub(crate) enum DaemonCommand {
    /// Run the daemon in the foreground until it's stopped (Ctrl-C).
    Run {
        /// Serve the socket launchd bound, as the installed LaunchAgent does.
        #[arg(long)]
        launchd: bool,
    },
    /// Install doppeld as a LaunchAgent: launchd runs it from login on, with
    /// its menu-bar item, and starts it again whenever it stops.
    Install,
    /// Unload and remove the LaunchAgent. Machines it started keep running.
    Uninstall,
    /// Whether the LaunchAgent is installed and the daemon runs.
    Status,
    /// Stop the running daemon; launchd starts it again, so it picks up a
    /// new build.
    Stop,
    /// The end of the daemon's log.
    Logs {
        #[arg(long, default_value_t = 100)]
        lines: usize,
    },
    /// Issue a token for the web console. It's printed once, on stdout;
    /// the daemon keeps only its digest.
    Token {
        /// How long it lasts: `90m`, `12h`, `7d` (at most 30 days).
        #[arg(long, default_value = "12h")]
        ttl: doppel_gateway::Ttl,
        /// What to call it, to tell tokens apart ("phone").
        #[arg(long)]
        label: Option<doppel_gateway::TokenLabel>,
    },
    /// The tokens that let their holders in now.
    Tokens,
    /// Revoke a token: it lets no one in from now on.
    Revoke {
        /// Its id, as `doppel daemon tokens` lists it.
        id: doppel_gateway::TokenId,
    },
    /// The web console's listener: HTTPS and its WebSocket, for holders
    /// of a token.
    #[command(subcommand)]
    Web(WebCommand),
}

impl DaemonCommand {
    /// Takes the context: `run` keeps its machines.
    pub(crate) fn run(self, ctx: Context) -> Result<Report> {
        Ok(match self {
            Self::Run { launchd } => {
                let source = if launchd {
                    SocketSource::Launchd
                } else {
                    SocketSource::Bind
                };
                serve(ctx, source)?
            }
            Self::Install => {
                let service = ctx.service()?;
                service.install()?;
                Report::Service(service.status()?)
            }
            Self::Uninstall => {
                ctx.service()?.uninstall()?;
                Report::DaemonUninstalled
            }
            Self::Status => Report::Service(ctx.service()?.status()?),
            Self::Stop => match ctx.service()?.stop()? {
                Some(pid) => Report::DaemonStopped(pid),
                None => Report::DaemonNotRunning,
            },
            Self::Logs { lines } => Report::Verbatim(ctx.service()?.log_tail(lines)?),
            Self::Token { ttl, label } => {
                tokens::issue(
                    &ctx.daemon()?,
                    ttl,
                    label.as_ref(),
                    &SystemClock,
                    ctx.machines().deadline(),
                )?;
                // Printed by `issue`: a secret never sits in a report.
                Report::Nothing
            }
            Self::Tokens => Report::Tokens {
                tokens: ctx.daemon()?.connect()?.tokens(ctx.machines().deadline())?,
                now: SystemClock.wall(),
            },
            Self::Revoke { id } => Report::Revoked(
                ctx.daemon()?
                    .connect()?
                    .revoke_token(&id, ctx.machines().deadline())?,
            ),
            Self::Web(command) => command.run(&ctx)?,
        })
    }
}

/// Where the daemon's listening socket comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SocketSource {
    /// The daemon binds it.
    Bind,
    /// launchd bound it and passes it in.
    Launchd,
}

/// Runs the daemon until a stop signal.
fn serve(ctx: Context, source: SocketSource) -> Result<Report> {
    let signals = signals::StopSignals::block()?;
    let daemon = doppel_daemon::Daemon::new(
        ctx.into_machines(),
        Box::new(doppel_daemon::EntropyMacs::new(OsEntropy)),
    );
    // In a login session, Doppel shows in the menu bar and asks there;
    // without one (over SSH), no one is asked and nothing is allowed.
    let (actions, inbox) = PersonInbox::channel();
    let (daemon, menu_bar) = match MenuBar::start(actions) {
        Some((menu_bar, person)) => (
            daemon.with_person(Box::new(person), inbox),
            Some((menu_bar, person)),
        ),
        None => (daemon, None),
    };
    let (listener, program) = match source {
        SocketSource::Bind => (daemon.listen()?, None),
        // launchd starts the program anew for the next client, so a daemon
        // whose program an upgrade replaced makes way once idle.
        SocketSource::Launchd => (
            daemon.adopt(launchd::activated_socket()?)?,
            Some(ProgramFile::current()?),
        ),
    };
    eprintln!("doppeld: listening on {}", listener.path().display());
    signals.stop(daemon.stopper())?;
    let replaced = match &program {
        Some(program) => doppel_daemon::WhenReplaced::StopWhenIdle(program),
        None => doppel_daemon::WhenReplaced::KeepServing,
    };
    match menu_bar {
        // AppKit has the main thread; the daemon serves beside it.
        Some((menu_bar, person)) => std::thread::scope(|scope| {
            let served = scope.spawn(|| {
                let served = daemon.serve_until(&listener, replaced);
                person.stop();
                served
            });
            menu_bar.run();
            served
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        })?,
        None => daemon.serve_until(&listener, replaced)?,
    }
    eprintln!("doppeld: stopped");
    Ok(Report::Nothing)
}

#[derive(Debug, Subcommand)]
pub(crate) enum WebCommand {
    /// Listen on every address, now and whenever the daemon runs.
    On {
        #[arg(long, default_value_t = 7443)]
        port: u16,
    },
    /// Stop listening, and close every browser's connection.
    Off,
    /// Whether it listens, where, and its certificate's fingerprint.
    Status,
}

impl WebCommand {
    fn run(self, ctx: &Context) -> Result<Report> {
        let client = ctx.daemon()?.connect()?;
        let by = ctx.machines().deadline();
        let status = match self {
            Self::On { port } => client.configure_web(Some(port), by)?,
            Self::Off => client.configure_web(None, by)?,
            Self::Status => client.web_status(by)?,
        };
        match status {
            doppel_client::WebStatus::Off => Ok(Report::WebOff),
            doppel_client::WebStatus::Listening {
                port,
                fingerprint,
                names,
            } => Ok(Report::WebListening {
                port,
                fingerprint,
                names,
            }),
            doppel_client::WebStatus::Failed { port, reason } => {
                bail!("doppeld: web: not listening on port {port}: {reason}")
            }
        }
    }
}
