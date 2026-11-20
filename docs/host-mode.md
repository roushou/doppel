# Host mode (design)

How an agent drives the user's own Mac with the same tools it uses on a VM.
This is a proposal: nothing below is built yet. The agent can already listen
on a unix socket (`doppel-agent --socket PATH`), but nothing else exists.
When a part lands, its text moves into [doppeld.md](doppeld.md) and
[mcp.md](mcp.md), and this file shrinks to what is still open.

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

- **Name:** the machine is called `this-mac`. Tools, `--machine`, the
  consoles and recordings name it like any other machine, so sessions,
  queues, takeover and traces work unchanged. `create`, `import` and `fork`
  refuse `this-mac` as a new machine's name. An existing VM bundle with that
  name is listed as needing a rename instead of being silently shadowed.
- **Resolution:** `requests::arrival` already parses the machine a request
  names, once. It resolves that name to a target, `Target::{Vm(MachineName),
  ThisMac}`, so handlers receive the kind as well as the name and match on
  it exhaustively. The name alone never decides behaviour again further down.
- **Off by default:** `this-mac` exists only after `doppel host enable`.
  That command installs a LaunchAgent (`dev.doppel.agent`) that runs
  `Doppel Agent.app --socket <runtime>/agent.socket` in the user's session.
  `doppel host disable` removes it. While host mode is off, a request
  naming `this-mac` is refused with a hint to run `doppel host enable`.
- **Grants:** on the real Mac, only the person can grant Accessibility and
  Screen Recording, through System Settings. `doppel agent grant` writes
  a VM's TCC database offline and never touches the host's. `doppel host
  enable` opens the right panes, and `status` reports the grants still
  missing, as it does in a guest.

### Which tools work where

The rule is decided once, on arrival, as a pure function of the target kind
and the request (beside the `Traits` each request already has). A call that can't work on `this-mac` is refused before it
queues, with a typed `Unsupported` reason the model can read. It is never
skipped silently.

| Tool                               | VM                 | This Mac                                                                       |
| ---------------------------------- | ------------------ | ------------------------------------------------------------------------------ |
| `status`                           | yes                | yes: the agent's report, with no run state of its own                          |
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
  - **Look:** `status`, `screenshot`, `snapshot`, `find_text`, `wait_for`.
  - **Act:** `act`, `click`, `type`, `key`.
  - **Run:** `exec`.
  - **Files:** `read_file`, `write_file`.
  - `mark` needs no grant: it draws only for the people watching.
- **Apps** are bundle identifiers. Look and Act grants name the apps they
  cover. Run and Files are whole-Mac grants: they don't pretend an app scope
  could hold them.
- **A grant** belongs to one session and lasts until that session ends.
  Standing grants, such as "always allow Look in Safari for Claude Code",
  are an open question (see below), not part of the first version.

The decision is pure and lives in the daemon, in a new `consent` module.
Like `scheduler`, it keeps a source test that forbids I/O:

```
Consent::decide(&grants, &request) -> Decision
Decision::{ Allowed, Ask(Question), Refused(Why) }
```

`Ask` holds the call in its machine's queue, the same way `HumanControl`
holds calls today, while a prompt is on screen. The person's answer (allow
once, allow for this session, or deny) or a timeout settles it. A denial
fails the call as certainly not done, with the app and the action named, so
the model can ask the person rather than try again.

### Where it is enforced

Not all of the rule can be checked in the daemon. The daemon decides on what
the request names, and the agent checks against the screen at the moment it
acts:

- **The daemon** decides from the request: its action class, the app of the
  snapshot a ref came from, and the session's grants. It sends the agent the
  call together with its **scope**, the bundle identifiers allowed for this
  call.
- **The agent** checks that scope against the real screen right before each
  event: the frontmost app for keys and typing, and the window under the
  point for clicks. It refuses with a typed `OutOfScope { app }` when they
  don't match. Checking at the last moment closes the gap a daemon-side
  check would leave. A `cmd+tab` or a window that pops up between snapshot
  and click can't carry the agent's input into an app nobody allowed.
- **Screenshots** of `this-mac` are taken with a ScreenCaptureKit content
  filter that includes only the allowed apps' windows (and the desktop). An
  app the agent isn't allowed to see never appears in a screenshot, so
  nothing has to blur or redact it afterwards.

The scope travels as a new field on the agent's input, action and capture
requests, under a new capability. Golden images keep their older agent and
never see the field. The host's agent always comes from the current install,
so it supports it.

### Prompts the agent can't answer

A consent prompt drawn on the real screen sits within reach of the agent's
own input. Three layers keep the agent from approving itself:

1. **Prompts come from a process the agent doesn't drive:** the desktop
   console, as a panel that floats above other windows.
2. **The prompt ignores synthetic events.** Every event the agent posts
   carries its process ID (`kCGEventSourceUnixProcessID`). The prompt
   accepts a click or key only when it comes from hardware.
3. **The agent refuses to target Doppel's own windows.** Doppel's own apps
   are never in scope and can't be granted.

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

| Part                                                   | Home                                                                                                                    |
| ------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------- |
| `Target::{Vm, ThisMac}`, the reserved name             | `doppel-machine::machine`, beside `MachineName`                                                                         |
| Which request works on which kind (`Unsupported`)      | `doppel-daemon::requests::handle::Traits`, decided on arrival, tested over every operation × kind                       |
| Action classes, grants, `Consent::decide`              | `doppel-daemon::consent`, a pure module with its source test                                                            |
| Connecting to the agent's socket                       | `doppel-host::this_mac`: a peer check (`getpeereid`), then `AgentClient::connect`, which already takes any `UnixStream` |
| The agent connection for either kind                   | `AgentConnection::client` matches on the target, not only `running(by)?.connect_agent`                                  |
| Scope, `OutOfScope`, `RecognizeText`, filtered capture | `doppel.agent.v1`, under new capabilities; the agent's `Listener` and handlers                                          |
| Consent requests and events, `MachineEntry.kind`       | `doppel.daemon.v1`                                                                                                      |
| Prompts, indicator, event tap                          | `doppel-console` (`macos` platform only)                                                                                |
| `doppel host enable/disable`                           | `doppel-cli`                                                                                                            |

Every handler in `requests/operations.rs` goes through
`self.machines.machine(name).running(by)?` today. With the target, each one
matches on `Target` and states what it does for `ThisMac`, either running
through the agent or refusing. Because the match is exhaustive, a new tool
can't skip that decision.

## Steps

Each step ends in something that works and has its own "done when". Each is
a branch of its own.

1. **Reach, look only.** `doppel host enable`, `Target`, the socket
   connection, the tool table enforced with `Unsupported`, and the Look grant
   at the scope of the whole session (one prompt, any app). Done when:
   `doppel mcp --machine this-mac` can `status` and `snapshot` the real Mac
   after one approval, and `stop`, `rollback` and `via: "host"` are refused
   with a reason.
2. **Consent by app and action.** Action classes, per-app grants, `Ask`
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

- **The name.** `this-mac` reads plainly in tools and traces. `host`
  conflicts with `via: "host"`, which means something else.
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
