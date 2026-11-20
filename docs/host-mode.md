# Host mode (design)

How an agent drives the user's own Mac with the same tools it uses on a VM.
Steps 1 and 2 below are built: an MCP session can see and use this Mac's
apps, each app once the person allows it. The rest is a proposal. What is built is described in
[doppeld.md](doppeld.md) and [mcp.md](mcp.md) too; this file keeps the
whole design until the steps are done.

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

`Ask` holds the call in this Mac's turn while the question is on screen, so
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
file requests outright. Golden images keep their older agent and
never see the field. The host's agent always comes from the current install,
so it supports it.

### Prompts the agent can't answer

A consent prompt drawn on the real screen sits within reach of the agent's
own input. Three layers keep the agent from approving itself:

1. **The agent asks** (`AskConsent`), in a panel of its own that floats
   above other windows without activating the agent. The agent is the one
   process always running in host mode; the desktop console often isn't.
2. **The panel ignores this process's events.** Every event the agent posts
   carries its process ID (`kCGEventSourceUnixProcessID`), and the panel
   drops those before they reach its buttons.
3. **The agent never hands out refs to its own windows:** a snapshot of its
   own process is refused, so no `act` can press the panel's buttons.
   Doppel's own apps are never in scope and can't be granted.

Consent is given only at the Mac itself. A remote console, whether over SSH
or the web console, can watch and pause a session but can't grant anything.

## Visible and interruptible

A person driving a VM watches it in a console. For the real Mac, the person
is usually at the Mac itself, so the screen they are looking at is the
place to show what's happening:

- **An on-screen indicator** while a session drives `this-mac`. It is a
  small floating panel from the desktop console showing the session's name,
  the current call's caption and its `why`, plus Pause and Stop. The
  agent's screenshots and snapshots leave it out, the same way they leave
  out the screen probe.
- **Touching the Mac takes control.** An event tap in the console sees
  hardware input, telling it apart from the agent's events by source PID.
  When the person moves the mouse or presses a key while a session is
  acting, the console sends `TakeControl`. That uses the existing
  `HumanControl` state: the agent's calls wait, and its next result notes
  that a person had control. The person hands back from the indicator. The
  person never has to fight the agent for the pointer.
- **A pause key** that the agent can't press, checked the same way by
  source PID, pauses every session on `this-mac`.
- **Traces** record each consent question and its answer as lines
  (`by: "person"`). The trace already records person-driven stretches the
  same way, so replay shows why a call waited or was refused.

Video of the real Mac is left out of the first version. A VM's frames come
from its VMM's display and encoder, and the real Mac has no VMM. A later
step can add a stream to the agent: ScreenCaptureKit with the same
allowed-app filter, encoded by the VMM's encoder moved into a Swift module
both can use. That stream would feed recordings and remote consoles. Until
then, `this-mac` recordings hold the trace and the screenshots the agent
took, and remote consoles show the timeline without a live screen.

## Where the code goes

No new crate. Each part has an owner already:

| Part                                                   | Home                                                                                                 |
| ------------------------------------------------------ | ---------------------------------------------------------------------------------------------------- |
| `MachineKind::{Vm, ThisMac}`, the reserved name        | `doppel-machine::machine`, beside `MachineName`                                                      |
| Where this Mac's agent lives (`ThisMacDir`)            | `doppel-machine::bundle`, beside the daemon's socket                                                 |
| Which request works on which kind (`OnThisMac`)        | `doppel-daemon::requests::handle`, read on arrival; unsupported unless a kind says otherwise         |
| Action classes, grants, `Grants::decide`               | `doppel-daemon::consent`, a pure module with its source test; each session's grants in the scheduler |
| Connecting to the agent's socket                       | `doppel-host::machines::ThisMac`: a peer check (`getpeereid`), then `AgentClient::connect`           |
| The agent connection for either kind                   | `AgentConnection::client` matches on `MachineKind`                                                   |
| A report of either kind                                | `ReportedStatus::{Vm(Status), ThisMac}` in `MachineReport`; `Status` stays a VM's                    |
| `AskConsent`, `ConsentAnswer`                          | `doppel.agent.v1`, under `CAPABILITY_CONSENT`; the agent's `ConsentPanel`                            |
| Scope, `OutOfScope`, `RecognizeText`, filtered capture | `doppel.agent.v1`, under new capabilities; the agent's handlers                                      |
| Indicator, event tap                                   | `doppel-console` (`macos` platform only)                                                             |
| `doppel host enable/disable/status`                    | `doppel-cli` (`commands::host`, the job in `launchd`)                                                |

## Steps

Each step ends in something that works and has its own "done when". They
land on one branch, `host-mode`.

1. **Reach, look only (built).** `doppel host enable`, `MachineKind`, the socket
   connection, the tool table enforced with `Unsupported`, and the Look grant
   at the scope of the whole session (one prompt, any app). Done when:
   `doppel mcp --machine this-mac` can `status` and `snapshot` the real Mac
   after one approval, and `stop`, `rollback` and `via: "host"` are refused
   with a reason.
2. **Consent by app and action (built).** Action classes, per-app grants, `Ask`
   holding the queue, prompts that ignore synthetic input, scope enforced in
   the agent, and filtered screenshots. Done when: an agent allowed only
   Look and Act in TextEdit can type there, and is refused, with the app
   named, when it clicks into or switches to any other app. Its screenshots
   show no other app's windows.
3. **Watching and taking over.** The indicator, touch-to-take-control, the
   pause key, and consent in traces. Done when: moving the mouse during a
   session pauses its calls until the person hands back, and the trace shows
   that stretch and each consent answer.
4. **Run and files.** `exec`, `read_file` and `write_file` behind their
   whole-Mac grant, and `find_text` over `RecognizeText`.
5. **A live view and video.** The agent-side stream, for recordings and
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
