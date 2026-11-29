# MCP

`doppel mcp` serves Doppel's tools to an AI agent over MCP (stdio). Each tool's
arguments and their schema come from the server itself (`tools/list`); this
document is how the tools fit together.

## Setup

```bash
claude mcp add doppel -- /path/to/doppel mcp --from ready
```

- `--from GOLDEN` gives the session a temporary machine of its own: a fresh
  fork of the golden image's template, which calls target when they name
  none. It
  starts in the background as soon as `doppel mcp` does, and calls on it
  wait until its desktop is up. When the session ends, however `doppel mcp`
  ends, the daemon powers it off and deletes it; its recordings stay.
  `doppel mcp` refuses to start when the golden image doesn't exist, isn't
  one, or one more machine wouldn't fit beside the running ones (macOS runs
  two VMs at a time).
- `--machine` (or `DOPPEL_MACHINE`) instead names an existing machine that a
  call targets when it names none. Every tool takes `machine` to target
  another.
- `--record` (or `DOPPEL_RECORD=1`) records the session: videos, captions and
  a trace of every call. The format is in [doppeld.md](doppeld.md#recordings-and-traces).
- `doppel setup` makes a golden image from nothing: the daemon, the newest
  macOS, a machine with the agent granted, prepared. `--json` prints
  `ready`, then the `golden_image` and its `mcp_command`, or why setup is
  `blocked` (exit 1).
- `doppel doctor` checks, before any session, that `--from` can work: the
  VMM, the daemon, a golden image with its template, and room for one more
  VM. It exits 1 unless ready. A tool that sets Doppel up reads `doppel
  doctor --json`: `ready`, the `golden_images` to pass to `--from`, and each
  check's `status` (`pass`, `warn`, `fail`, `skipped`), `detail` and `fix`.
- A golden image's forks run the agent its template holds, which an
  upgrade doesn't change. `golden prepare` records that agent's build, and
  `doctor` warns (`golden-agent`) when it isn't the one beside `doppel`, or
  wasn't recorded. An older agent still works; forks miss what the newer
  one adds. To refresh: `doppel start NAME`, `doppel agent install NAME`,
  `doppel golden prepare NAME --checkpoint NEW-LABEL`. Grants follow the
  agent's signature, so a build signed by another identity also needs
  `doppel stop`, `doppel agent grant`, `doppel start` before preparing.
- Each `doppel mcp` process is one session in the daemon. People see it in
  the consoles and `doppel sessions`, by the name the client gives itself.
- `doppel host enable` lets sessions drive this Mac itself as the machine
  `this-mac` (below).

## This Mac

With host mode on (`doppel host enable`), `this-mac` names the Mac the daemon
runs on: `--machine this-mac`, or `machine: "this-mac"` on a call. Its agent
is `Doppel Agent.app`, kept running in the login session; give it
Accessibility and Screen Recording when macOS asks.

- The person at the screen allows each app, in a panel from Doppel's
  menu-bar item, the first time a session's call reaches it: to see it (`screenshot`, `snapshot`, `wait_for` on
  elements), or to see and use it (`act`, `click`, `type`, `key`). Allowed,
  the session may until it ends; denied, every later call there is refused
  without asking again, naming the app; unanswered after two minutes, the
  call fails and the next one asks again. Only calls in a session can be
  allowed, and never in Doppel's own apps. `status` and `mark` need no
  answer.
- Screenshots show only the windows of apps the session may see.
- Clicks on the menu bar are refused: `snapshot` with menus and `act` on a
  menu item instead.
- `exec`, the file tools, text recognition (`find_text`, `wait_for` on
  text) and `via: "host"` are refused as unsupported, with why. So are
  `start`, `stop`, `checkpoint`, `rollback` and `fork`: this Mac has no
  lifecycle and no checkpoints.
- `screenshot` goes through the agent by default here: this Mac has no
  host path.
- A recorded session traces this Mac's calls, with no video.
- The menu-bar item shows whether a session drives this Mac, and its menu
  pauses and resumes each session. A paused session's next call waits.
- Touching the Mac (mouse or keyboard) while a session drives it takes
  control: calls on `this-mac` wait, and typing under way stops at the
  next character, refused with an error that says whether some of it was
  sent. Hand Back in the menu lets them go on; the next result of each
  session that used this Mac notes that a person had control. It needs
  Input Monitoring for Doppel, asked for the first time a session drives
  this Mac.

Consent here guards against an agent's mistakes, not a hostile agent: for
that, use a VM. [host-mode.md](host-mode.md) has the design and what comes
next.

## Tools

| Group     | Tool         | What it does                                                                         |
| --------- | ------------ | ------------------------------------------------------------------------------------ |
| Look      | `status`     | Run state, and the guest agent's session, display, frontmost app and missing grants  |
|           | `screenshot` | The screen; one image pixel is one display point unless downscaled                   |
|           | `snapshot`   | The UI's accessibility elements as compact text, with refs to act on                 |
|           | `find_text`  | Text on screen by recognition, with a point to click for each line or match          |
| Act       | `act`        | Act on an element by ref: press, select, focus, set a value, open its menu, and more |
|           | `click`      | Click a point, in display points                                                     |
|           | `type`       | Type text into whatever has focus                                                    |
|           | `key`        | Press a key or chord (`cmd+space`, `ctrl+c`)                                         |
| Wait      | `wait_for`   | Poll until an element, a frontmost app or on-screen text appears or disappears       |
| Run       | `exec`       | Run a program in the guest as the logged-in user                                     |
|           | `read_file`  | Read a file in the guest                                                             |
|           | `write_file` | Write a file in the guest, atomically                                                |
| Show      | `mark`       | Point something out to the people watching; the guest never sees it                  |
| Lifecycle | `start`      | Start a stopped machine and wait for its desktop                                     |
|           | `stop`       | Power the machine off at once                                                        |
|           | `checkpoint` | Save memory and disk under a label, and keep running                                 |
|           | `rollback`   | Return to a checkpoint, discarding everything since                                  |
|           | `fork`       | Make a new, stopped machine from a checkpoint                                        |

## Snapshots and refs

`snapshot` lists what's on screen as text within a token budget (4000 by
default), leaving out what can't be read or acted on, unnamed wrappers, and
menus unless asked. Each element an agent can act on carries a ref like
`[s3e12]`: element 12 of the session's third snapshot.

- A new snapshot's refs replace the previous ones on that machine. A ref
  from an older snapshot, or to an element that has gone, is an error: snapshot again.
- `wait_for` with `appears` or `disappears` returns a fresh snapshot, so its
  refs are the current ones.
- After `rollback`, or a person's control (below), earlier refs don't apply.

### Changes only

With `show: "changes"`, `snapshot` and `wait_for` list only what differs
from the machine's previous listing: elements that appeared (`+`), changed
their value or states (`~`, with what they were) or went (`-`, the topmost
of what went, with how many went inside it). Elements are matched by their
place in the tree, role and name, so a renamed element went and another
appeared.

- What appeared or changed gets refs of the new listing. Everything else is
  as it was, and the refs the agent holds for it still resolve.
- It lists everything instead, saying why, when there's no previous listing
  of the machine, another app is frontmost, or most of the UI is new.
- The consoles light up what the agent was shown, so a listing of changes
  shows the people watching what the act did.

Accessibility covers native apps and Electron apps; Electron's first snapshot
after it starts can take a few seconds. Chrome shows page content only when
started with `--force-renderer-accessibility`, for example through `exec`:
`/usr/bin/open -a "Google Chrome" --args --force-renderer-accessibility URL`.
For apps with no useful tree, use `find_text` and `screenshot`.
`find_text` reads with Vision's accurate recognizer. When that fails, it
reads with the fast one and its result says so, with the reason: small or
dense text may then be misread.

## Two paths for input and screen

- **The guest agent** runs in the logged-in session. `snapshot`, `act`,
  `exec` and the file tools need it, and input goes through it by default.
- **The host** reaches the VM's own display and devices. `screenshot` and
  `find_text` use it by default, and input takes it with `via: "host"`. It
  works before login, while locked, and without the agent.

## Acting, then waiting

`act`, `click`, `type` and `key` through the agent look once, half a
second after the input, and their result lists what changed in the frontmost
app since the model's previous listing, with refs. Most effects show by
then, so the model acts on the result directly, with no `snapshot` in
between. Input through the host isn't followed by a look.

A slower effect (a page loading, an app opening) may not show yet. Don't
sleep; wait on evidence with `wait_for`, which polls until its condition
holds or its timeout (5 s by default, at most 60 s) runs out, and then says
what it last saw.

## Outcomes

- A call succeeds, or fails with an error the model can read.
- A failure can be **unknown**: a timeout or a lost connection, where the
  call may have taken effect. The result says so; check with `status`,
  `snapshot` or `screenshot` before retrying.
- Calls on one machine run one at a time, across every session; a call waits
  its turn.
- Cancelling a call (the client's `notifications/cancelled`) gives up its
  place, ends a wait, and stops an `exec`'s program.

## People

People watch sessions in the consoles, and can pause a session or take
control of a machine. While a person has control, calls on that machine
wait. When they hand back, the session's next result on that machine ends
with a note that a person had control, so the agent snapshots again before
using earlier refs.

`mark` is the other direction: it draws a box, dot or arrow with a short note
over the screen for the people watching, and recordings keep it.

Every tool also takes an optional `why`: one line, at most 120 characters, on
why the agent makes the call ("to check the signup form"). The consoles show
it under the pointer's caption, and the trace, the recording's captions and
exports keep it. It's the agent's own words, so it goes wherever the
recording goes: keep secrets out of it.

## Lifecycle

`stop` and `rollback` discard the running state: open apps and unsaved work
are lost. `checkpoint` first to keep it. A rollback starts the machine shown
in a window if it was (`doppel start --window`), hidden otherwise.

When a machine resumes from saved memory (a `start` that resumes, a
`rollback`, or the end of a `checkpoint`), the host's view of its screen
lags behind the guest for up to a few seconds while Virtualization.framework
rebuilds the guest's graphics. These calls return once it has caught up:
the guest agent draws a small square in the screen's top-left corner, the
host waits until its view shows it, then the agent removes it. Their result
says how long that took. When it can't be confirmed (an agent too old to
draw the square, or a step that failed), the result says so, and
screenshots, `find_text` and recordings may show the screen as it was for a
few seconds: `wait_for` on what you expect to see. A fork shares its source's identity,
so it can't run while its source or another fork of it runs, and Apple runs
at most two macOS machines at once. There's no tool to delete a checkpoint: they
are the person's to keep, and a deletion can't be undone. People use `doppel
forget-checkpoint`.

## What's never recorded

Captions, traces and the consoles name what a call did, but leave out typed
text, values set, `exec` arguments and file contents. Snapshots shown to
people keep no password field's value.
