# Host mode (design)

How an agent drives the user's own Mac with the same tools it uses on a VM.
Steps 1 to 3 below are built: an MCP session can see and use this Mac's
apps, each app once the person allows it in the daemon's own panel, and the
daemon shows its sessions in the menu bar, where they can be paused. The
rest is a proposal. What is built is described in [doppeld.md](doppeld.md) and
[mcp.md](mcp.md) too; this file keeps the whole design until the steps are
done.

## What it is for, and what it isn't

A VM is the safe way to let an agent loose: it can be rolled back, and what
it does stays inside. Some work has to happen on the real Mac: the user's
own accounts, files, apps and data. Host mode is for that work, done with a
person present.

**Consent guards against mistakes. It doesn't contain a hostile agent.** On
the real Mac, the agent runs as the user. A program it runs with `exec` can
do anything the user can: open the daemon's socket (mode 0600, owned by the
same user), rewrite Doppel's files, or grant itself more. The same goes for
driving Terminal, Script Editor, System Settings or any app that runs
programs. Host mode keeps a well-meaning agent inside the apps and actions
a person allowed, and makes every call visible and interruptible. To contain
an agent you don't trust, use a VM. The docs and the consent prompts say this
plainly.

## The real Mac as a machine

The glossary already defines a machine as "a Mac Doppel can drive". Host
mode keeps that definition and stops assuming every machine is a VM:

| Kind         | What it is                                                                                                                                             |
| ------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------ |
| **VM**       | A bundle under `machines/NAME/`, run by a `doppel-vmm`. Everything that exists today.                                                                  |
| **This Mac** | The Mac the daemon runs on, reached through `doppel-agent` on a unix socket. It has no bundle, checkpoints, lineage, VMM or display stream of its own. |

- **Name:** the machine is called `this-mac`. Tools, `--machine` and
  recordings name it like any other machine, so sessions, queues and traces
  work unchanged. Every change to a VM bundle goes through a claim, and a
  claim refuses `this-mac`, so no VM can be made, imported, forked or
  changed under that name.
- **Resolution:** `MachineKind::of(name)` resolves a name to
  `MachineKind::{Vm(MachineName), ThisMac}`. Code that differs by kind
  matches on it; nothing compares names past that point.
- **Off by default:** `doppel host enable` unpacks `Doppel Agent.app` into
  `this-mac/` in the data root and installs a LaunchAgent
  (`dev.doppel.this-mac-agent`) that keeps it running in the login session
  on `this-mac/agent.socket`. `doppel host disable` unloads it, keeping the
  app so macOS keeps its grants. While host mode is off, a call on
  `this-mac` fails with a hint to run `doppel host enable`.
- **Grants:** on the real Mac, only the person can grant Accessibility and
  Screen Recording, through System Settings. `doppel agent grant` writes
  a VM's TCC database offline and never touches the host's. The agent asks
  macOS for both when it starts, and `status` reports the grants still
  missing, as it does in a guest.

### Which tools work where

Each kind of request says what it does on this Mac (`Handle::on_this_mac`):
it needs a class of grant, it is free (a mark for the people watching), or
it is unsupported, with why. The default is unsupported, so a new kind of
request never reaches this Mac by accident. `requests::arrival` reads it
once: a request that can't work on `this-mac` is refused before it queues,
with a typed `Unsupported` reason the model can read. It is never skipped
silently.

The table is the whole design. Built so far: `status` and `mark` need no
grant; `screenshot` through the agent, `snapshot` and `wait_for` on elements
need Look; `act`, `click`, `type` and `key` need Act. Everything else is
refused as unsupported.

| Tool                               | VM                 | This Mac                                                                       |
| ---------------------------------- | ------------------ | ------------------------------------------------------------------------------ |
| `status`                           | yes                | yes, without a grant: the agent's report, with no run state of its own         |
| `screenshot`                       | agent or host      | agent only, cropped to the windows of allowed apps                             |
| `find_text`, `wait_for` on text    | on the VMM's frame | on the agent's screenshot (a new agent request, `RecognizeText`)               |
| `snapshot`, `wait_for` on elements | yes                | yes, when the frontmost app is allowed                                         |
| `act`, `click`, `type`, `key`      | agent or host      | agent only, and only into an allowed app                                       |
| `exec`, `read_file`, `write_file`  | yes                | only with their own grant, which the prompt says gives the agent the whole Mac |
| `mark`                             | yes                | yes                                                                            |
| `start`, `stop`                    | yes                | refused: Doppel never powers the real Mac on or off                            |
| `checkpoint`, `rollback`, `fork`   | yes                | refused: the real Mac has no checkpoints                                       |

`via: "host"` means the VMM's own display and devices. The real Mac has
neither, so `via: "host"` on `this-mac` is refused as `Unsupported`. It is
never quietly redirected to the agent.

## Consent

The roadmap asks for consent scoped by app and by action. The design takes
that literally:

- **Actions** fall into classes, each with its own grant:
  - **Look:** `screenshot`, `snapshot`, `find_text`, `wait_for`.
  - **Act:** `act`, `click`, `type`, `key`.
  - **Run:** `exec`.
  - **Files:** `read_file`, `write_file`.
  - `status` and `mark` need no grant: one reports the agent, not an app;
    the other draws only for the people watching.
- **Apps** are bundle identifiers. Look and Act grants name the apps they
  cover. Run and Files are whole-Mac grants: they don't pretend an app scope
  could hold them.
- **A grant** belongs to one session and lasts until that session ends.
  Standing grants, such as "always allow Look in Safari for Claude Code",
  are an open question (see below), not part of the first version.

The decision is pure and lives in the daemon's `consent` module, which keeps
a source test that forbids I/O. A session holds its `Grants`;
`Grants::decide(class, app)` is `Decision::{Allowed, Ask, Refused, Never}`.
Allowing an app to be used allows it to be seen; denying it to be seen
denies it to be used. `Never` is Doppel's own apps (`dev.doppel.*`), which
no answer can allow. An app the agent can't name by a bundle identifier
can't be allowed either.

`Ask` holds the call in this Mac's turn while Doppel.app asks (see
[The person's side](#the-persons-side-doppelapp)), so
one question shows at a time, and the decision is taken again once the turn
comes. The person's answer (allow for this session, or deny) or a timeout
(two minutes) settles it. A denial is kept for the session: later calls are
refused without asking again. No answer records nothing, and the next call
asks again. A refusal fails the call as certainly not done, naming what was
not allowed, so the model can ask the person rather than try again. Only a
session's calls can be allowed: a request on this Mac outside a session is
refused.

Look and Act are built; Run and Files are not.

### Where it is enforced

Not all of the rule can be checked in the daemon. The daemon decides on what
the request names, and the agent checks against the screen at the moment it
acts:

- **The daemon** knows the request's action class and the session's
  grants, not which app it will reach. It sends the agent the call with its
  **scope**: the bundle identifiers the session is allowed for that class.
- **The agent** checks that scope against the real screen right before it
  acts: the frontmost app for keys, typing, snapshots and an unfiltered
  screenshot; the window under the point for clicks, both ends of a drag,
  and scrolls; the element's process for `act`. It refuses, having done
  nothing, with a typed `OutOfScope` naming the app. A click on the menu
  bar is refused as unsupported: the window server draws every app's menus
  there, so nothing ties the point to one app. Menus are reached through
  their elements instead.
- **The daemon asks** about the app an `OutOfScope` names, in this Mac's
  turn, and runs the call again with the wider scope once it is allowed, up
  to three attempts in all. A `wait_for` asks the same way when the app it
  watches comes to the front. Checking at the last moment closes the gap a daemon-side
  check would leave. A `cmd+tab` or a window that pops up between snapshot
  and click can't carry the agent's input into an app nobody allowed.
- **Screenshots** of `this-mac` are taken with a ScreenCaptureKit content
  filter that includes only the allowed apps' windows (and the desktop). An
  app the agent isn't allowed to see never appears in a screenshot, so
  nothing has to blur or redact it afterwards.

The scope travels on the agent's request envelope (`AgentRequest.scope`),
under `CAPABILITY_APP_SCOPE`; an agent given a scope refuses `exec` and the
file requests outright.

## The person's side: Doppel.app

Everything the person at this Mac sees and touches belongs to the process
that owns the state it shows: the daemon. doppeld becomes **Doppel.app**, a
menu-bar app (no Dock icon) whose program is the `doppel` binary. There is
one owner of sessions, grants and control, and no copy of them anywhere
else: the menu shows the scheduler's state, and every button is a call into
it.

The agent stays what it is in a VM: eyes and hands. It captures, snapshots,
acts and checks the app scope right before it acts, and draws nothing for
the person. On this Mac it gains one request, to hold input (below).

### The app and its process

`doppel daemon run` started in a login session shows the menu-bar item and
asks there; started without one (over SSH alone) it has `NoPerson`, who
answers nothing, so nothing on this Mac is allowed.

- **Bundle:** `Doppel.app` holds the signed `doppel` binary
  (`Contents/MacOS/doppel`); the CLI on the `PATH` is a link to it, so there
  is still one binary to sign and ship. The bundle gives macOS a stable
  identity for its permission grants (Input Monitoring, below), which a bare
  binary loses on every upgrade.
- **Always running:** the LaunchAgent (`dev.doppel.doppeld`, in the login
  session's launchd domain) keeps its socket and adds `RunAtLoad` and
  `KeepAlive`: the daemon starts at login and again whenever it stops,
  including when it stops for an upgrade or `doppel daemon stop`.
- **Main thread:** AppKit runs on the process's main thread; serving runs
  on threads of its own, as now. The menu-bar code is a port the daemon
  declares (`Person`) and the shell implements, so the daemon's logic
  stays testable without AppKit, with a fake person.

### The menu-bar item

The item is the indicator. It shows by its icon, not by text:

| Icon                    | When                                     |
| ----------------------- | ---------------------------------------- |
| two squares, outlined   | no session is open                       |
| two squares, filled     | sessions drive VMs only                  |
| a desktop computer, red | a session drives this Mac                |
| a pause sign, orange    | every session driving this Mac is paused |
| a raised hand, blue     | the person at this Mac has control       |

Its menu lists the open sessions: each one's client, its machines and the
call it is running. Each session has Pause or Resume. While the person has
control, the menu's first item is Hand Back. This is the same control the consoles
have, for VMs and this Mac alike.

### Consent questions

Doppel.app asks, in a panel of its own that floats above other windows
without activating anything. The daemon decides, asks and records the
answer in one process; nothing travels to the agent and back.

Three layers keep an agent from answering for the person:

1. **Hardware input only.** The panel takes events whose source process
   is 0, the window server's for a person's own mouse and keyboard, and
   drops any a process posted: the agent's input, or anything an agent ran.
2. **Never in scope.** Doppel's own apps (`dev.doppel.*`) can't be
   granted, so the agent never snapshots, clicks or types into the panel or
   the menu.
3. **Only at the Mac.** A remote console can watch and pause a session but
   can't grant anything.

### Taking control

- **Touching the Mac takes control.** While a session drives this Mac and
  isn't paused, Doppel.app watches input with a listen-only event tap (it
  needs Input Monitoring, asked for the first time a session drives this
  Mac). An event from the hardware (source process 0) takes control,
  unless a consent question shows: the scheduler's control of `this-mac`
  goes to the person, the same state a console's Take Control sets, and
  the agents' calls wait. After Hand Back, touches take control again only
  once the person left the Mac alone for a second, so moving the mouse
  away from the menu doesn't take it straight back.
- **The agent stops at once.** Taking control also sends the agent
  `HoldInput`. Until it is released, the agent refuses input and element
  actions with `PersonHasControl`, and typing already under way stops at
  the next character (the error says it stopped part way). The daemon
  releases it when the person hands back; it holds the only state, and the
  agent's hold follows it.
- **Handing back** is the menu's Hand Back. The next result of each session
  that used this Mac notes that a person had control, so it looks again
  before relying on an earlier snapshot.
- **Holders.** Control is held by a console's connection or by the person
  at this Mac (`Holder::{Connection, ThisMacPerson}`); a console can't take
  `this-mac`.

### Traces

Each consent question and its answer, and each stretch a person had
control, is a trace line by `person`, so a replay shows why a call waited
or was refused.

## Live view and video

Video of the real Mac is left out of the first version. A VM's frames come
from its VMM's display and encoder, and the real Mac has no VMM. A later
step can add a stream to the agent: ScreenCaptureKit with the same
allowed-app filter, encoded by the VMM's encoder moved into a Swift module
both can use. That stream would feed recordings and remote consoles. Until
then, `this-mac` recordings hold the trace and the screenshots the agent
took, and remote consoles show the timeline without a live screen.

## Where the code goes

| Part                                                 | Home                                                                                                 |
| ---------------------------------------------------- | ---------------------------------------------------------------------------------------------------- |
| `MachineKind::{Vm, ThisMac}`, the reserved name      | `doppel-machine::machine`, beside `MachineName`                                                      |
| Where this Mac's agent lives (`ThisMacDir`)          | `doppel-machine::bundle`, beside the daemon's socket                                                 |
| Which request works on which kind (`OnThisMac`)      | `doppel-daemon::requests::handle`, read on arrival; unsupported unless a kind says otherwise         |
| Action classes, grants, `Grants::decide`             | `doppel-daemon::consent`, a pure module with its source test; each session's grants in the scheduler |
| Who holds control (`Holder`)                         | `doppel-daemon::scheduler::control`                                                                  |
| The `Person` port: ask, show state, report touches   | declared in `doppel-daemon`; a fake in its tests                                                     |
| Menu-bar item, consent panel, event tap              | `doppel-cli::menu_bar` (AppKit through `objc2`), implementing `Person`                               |
| Wiring the daemon to the menu bar on the main thread | `doppel-cli` (`doppel daemon run`), the composition root                                             |
| `Doppel.app` bundle, LaunchAgent at login            | `scripts/build.sh`, `doppel-cli` (`launchd`)                                                         |
| Connecting to the agent's socket                     | `doppel-host::machines::ThisMac`: a peer check (`getpeereid`), then `AgentClient::connect`           |
| Scope, `OutOfScope`, `HoldInput`, `PersonHasControl` | `doppel.agent.v1` and `doppel.common.v1`, under their capabilities; the agent's handlers             |
| `doppel host enable/disable/status`                  | `doppel-cli` (`commands::host`, the job in `launchd`)                                                |

The menu bar is a module of the shell, not of the daemon: it brings AppKit,
which the daemon must not depend on. The daemon stays testable headless,
and its only view of the person is the port. A crate of its own would
enforce nothing more, since only the shell uses it.

## Steps

Each step ends in something that works and has its own "done when". They
land on one branch, `host-mode`.

1. **Reach, look only (built).** `doppel host enable`, `MachineKind`, the
   socket connection, the tool table enforced with `Unsupported`.
2. **Consent by app and action (built).** Look and Act grants per app, the
   scope checked in the agent, screenshots filtered to allowed apps.
3. **The menu bar (built).** The `Person` port, the menu-bar item and its
   session menu (Pause, Resume), and the consent panel, all in the
   daemon's process; the agent no longer asks. Done when: a session on
   this Mac is asked in the daemon's panel, the icon shows it driving, and
   Pause from the menu holds its next call, for a session on a VM as well.
4. **Taking control (built).** `Doppel.app` and its LaunchAgent at login, for a
   stable Input Monitoring grant; the event tap, `Holder::ThisMacPerson`,
   `HoldInput`, and consent and control in traces. Done when: moving the
   mouse during a session holds its calls and stops typing under way, Hand
   Back lets them go on with the note, and the trace shows both.
5. **Run and files.** `exec`, `read_file` and `write_file` behind their
   whole-Mac grant, and `find_text` over `RecognizeText`.
6. **A live view and video.** The agent-side stream, for recordings and
   remote consoles.

## Open questions

- **Standing grants.** Session-only grants are the safe default, but
  approving the same app in every session gets tiresome. If grants persist,
  they would be keyed by the MCP client's name, which the client chooses for
  itself, so any client could claim to be one the person trusts.
- **Whether to offer `exec` at all on the real Mac,** or to leave command
  execution to the user's own agent tooling, which already has its own
  permission prompts.
- **Remote watching.** Should a web console see the real Mac's screen, even
  filtered to allowed apps, or should host mode stay local to the Mac until
  the person opts in?
- **Stop from the menu.** Ending a session from the menu would refuse its
  later calls; whether its MCP client is also disconnected, or told why,
  is open, so the menu has Pause and Resume only.
