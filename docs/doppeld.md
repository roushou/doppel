# doppeld: the control plane

One long-lived process per user owns the machines, and every client (the CLI,
MCP clients, the desktop console, the web console) goes through it, locally
or from another computer.

## Glossary

| Term                   | Meaning                                                                                                                                                                                                                                                       |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Machine**            | A Mac Doppel can drive: a macOS VM on this Mac, with its bundle (disk, firmware, spec, lineage, checkpoints) under `machines/NAME/`, which exists whether or not it runs; or, in host mode, this Mac itself, named `this-mac` ([host-mode.md](host-mode.md)). |
| **VM**                 | A machine while it runs, as Virtualization.framework runs it in one `doppel-vmm` process. Starting a machine boots its VM; stopping it ends the VM, and the machine remains.                                                                                  |
| **Restore image**      | Apple's macOS installer (an IPSW). `doppel create` and `setup` install it into a new machine.                                                                                                                                                                 |
| **Checkpoint**         | One instant of a machine: its memory and a clone of its disk, under a label. It belongs to that machine and never runs by itself. One missing its memory or disk is incomplete: status marks it, and only deleting it works.                                  |
| **Fork**               | A new machine made from a checkpoint, which stays as it was. `fork` resumes the checkpoint's memory; a fresh fork (`fork-run`, `--from`, a console's new copy) cold-boots from its disk instead.                                                              |
| **Restore** / rollback | The same machine taken back to one of its checkpoints, discarding everything since: `doppel restore`, or the agent's `rollback`.                                                                                                                              |
| **Role**               | What a machine is for: _golden_, _working_ or _temporary_ ([Roles and lineage](#roles-and-lineage)).                                                                                                                                                          |
| **Golden image**       | A machine with the golden role: a template to fork from, never driven itself. `golden prepare` makes one.                                                                                                                                                     |
| **Template**           | The checkpoint of a golden image that its new machines start from, such as `ready`.                                                                                                                                                                           |
| **Working machine**    | A machine of your own, kept until you delete it: one you installed or imported, and every fork that isn't temporary.                                                                                                                                          |
| **Temporary machine**  | A fresh fork made for one connection (`doppel mcp --from`) and deleted when it closes ([Temporary machines](#temporary-machines)).                                                                                                                            |
| **Lineage**            | Where a machine came from, written when it is made: installed, imported, or forked from a machine's checkpoint.                                                                                                                                               |
| **Session**            | One client's connection to the daemon: the machines it drives, its calls, and what it records ([Sessions and takeover](#sessions-and-takeover)).                                                                                                              |
| **Agent** (AI)         | The model driving machines over MCP, such as Claude Code.                                                                                                                                                                                                     |
| **Guest agent**        | `Doppel Agent.app` inside each machine: what runs the AI agent's calls there (accessibility, input, `exec`, files). Its grants are the machine's permissions: Accessibility and Screen Recording, plus the folders and apps an agent works with.              |
| **Snapshot**           | The accessibility elements on screen as text with refs (`[s3e12]`): a way of looking, not a saved state. See [MCP](mcp.md#snapshots-and-refs).                                                                                                                |
| **Recording**          | A session's videos, one per run of each machine its calls touch, with a trace of the calls ([Recordings and traces](#recordings-and-traces)).                                                                                                                 |

## What it builds on

- **One VMM process per VM, detached.** VMMs outlive whoever started them.
  The daemon restarting, crashing or upgrading never stops a VM. On start it
  finds running VMMs by their sockets in the runtime directory and
  reattaches. On SIGTERM (launchd's stop) or Ctrl-C it stops accepting and
  closes its connections: their sessions end as stopped by the daemon, and
  their recordings are completed before it exits. A second signal exits at
  once.
- **The store and claims.** Bundles on disk are the source of truth, and the
  flock claim is the cross-process lock. The daemon takes claims like any
  other process, so the commands that open the store themselves (`create`,
  `import`, `exec`, `cp`, `record`, `view`, the password and golden commands)
  can't race it.
- **The VMM and agent protocols** (`doppel.vmm.v1`, `doppel.agent.v1`) and
  the fd passing for the agent channel. The daemon is a client of the VMMs.
- **The pure core.** Lifecycle, checkpoint, login and screen probe state
  machines and captions live in `doppel-machine`; waits, AX compaction and
  refs in `doppel-desktop`; the tool surface in `doppel-mcp`. The daemon is
  a shell around them.

## Shape

```
CLI · doppel mcp (stdio relay) · desktop console · web console   local or remote
                    │  doppel.daemon.v1 (protobuf frames)
                    │  unix socket locally · WebSocket over TLS remotely
┌───────────────────▼────────────────────────────────────────────┐
│ doppeld                                                        │
│  machines: lifecycle, claims, per-machine call queues          │
│  sessions: who drives what, takeover, traces, recordings       │
│  streams: display (shared memory locally, H.264 remotely)      │
│  MCP: tool calls run here; `doppel mcp` only relays            │
└──────┬─────────────────────────────────────────────────────────┘
       │ doppel.vmm.v1 over unix sockets
   doppel-vmm × N ──vsock── doppel-agent
```

### Process model

- One daemon per user, kept running by launchd as a LaunchAgent: it
  starts at login, holds its socket, and starts again whenever it stops
  (`doppel daemon stop` restarts it). `doppel daemon install` sets it up
  once; `status`, `stop`, `logs` and `uninstall` manage it, and `doppel
  daemon run` runs it in the foreground.
- The binary lives in `Doppel.app` (`Contents/MacOS/doppel`); `doppel` on
  the `PATH` links to it, and the VMM and the agent ship beside the app.
  The app gives the daemon a stable identity for its Input Monitoring
  grant.
- In a login session it is also in the menu bar: AppKit has the process's
  main thread, and serving runs beside it. The item shows what sessions
  drive, its menu pauses and resumes them, touching the Mac while a
  session drives it takes control (Hand Back gives it back), and the
  daemon asks the person at this Mac its consent questions there (the `Person` port, implemented
  by `doppel-cli`'s `menu_bar`; see [host-mode.md](host-mode.md)). Without
  a login session it has no one to ask, and allows nothing on this Mac.
- It follows upgrades. Started by launchd, it looks at the file it was
  started from (Homebrew's `bin/doppel` link, say) whenever a client
  connects and every 5 s. Once that path leads to another file, or none,
  it stops as soon as no connection is open, without accepting the client
  that woke it; launchd starts the new `doppel` again. A
  connection open across the upgrade, such as an MCP session, keeps the old
  daemon until it closes. A rebuild in place counts too.
- Its socket is `doppeld.socket` in the data root, mode 0600: the user's own
  processes only.
- It holds no state that can't be rebuilt from disk and the running VMMs,
  except live sessions (below), which end when it does.
- It is a library run by the `doppel` binary (`doppel daemon run`, which
  launchd invokes), not a second executable: one binary to sign and ship,
  and the version handshake can't skew between them.

### API: `doppel.daemon.v1`

The same framing as the other channels (`[u32 length][protobuf]`, `Hello`
first, unknown messages kept). Its own package, since the VMM speaks for one
VM and the daemon for the host.

Each channel has its own protocol version in `Hello` (`Protocol::VERSION`
in doppel-protocol, `WireVersion` in Swift), and a peer refuses another:

| Channel         | Ends                 | When it changes                                                                                                     |
| --------------- | -------------------- | ------------------------------------------------------------------------------------------------------------------- |
| `doppel.vmm`    | host and VMM         | Any incompatible change: both ship together. A VM started before an upgrade is refused until restarted.             |
| `doppel.daemon` | clients and daemon   | Any incompatible change. A daemon started before an upgrade makes way for the new one once idle.                    |
| `doppel.agent`  | host and guest agent | Never if it can help it: golden images keep the agent they were prepared with. It grows by fields and capabilities. |

| Group      | Requests                                                                                                                     | Events                                           |
| ---------- | ---------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------ |
| Machines   | list, status, create, import, start, stop, pause, resume, checkpoint, delete checkpoint, fork, restore, delete, set password | machine state changed                            |
| Calls      | run a typed tool call, cancel it                                                                                             | call started, call finished (outcome, certainty) |
| Sessions   | open, list, attach, pause, take control, hand back, close                                                                    | session state changed                            |
| Display    | open a stream (shared memory or encoded), host input                                                                         | frames                                           |
| Recordings | start, stop, list, open a recording and its trace                                                                            | recording started, finished                      |

It is protobuf over a sans-IO codec that Rust and Swift produce
byte-identically, pinned by golden fixtures. A browser needs only a transport
it can open, and WebSocket carries binary frames unchanged, so there is no
second framing (gRPC) or second schema (JSON-RPC).

### MCP

The tool runner lives in the daemon: the queues, agent connections and refs.
`doppel mcp` is the command MCP clients launch (`claude mcp add doppel --
doppel mcp --machine dev`); it serves rmcp over stdio and forwards each typed
`ToolCall` to the daemon. Parsing stays in `doppel-mcp`, at the edge, so the
daemon never sees JSON.

[mcp.md](mcp.md) describes the tools. Each `doppel mcp` process is one
**session** in the daemon, which is what
makes agents visible, recordable and interruptible from elsewhere.

### Sessions and takeover

A session is one client driving machines: an agent through `doppel mcp`, or a
person through a console. Other clients observe it, so it is an enum state
machine with pure transitions:

```
Active ──pause──▶ Paused ──resume──▶ Active
  │                 │
  │      take control (console)
  │                 ▼
  │            HumanControl ──hand back──▶ Active
  ▼
Ended { Closed | Disconnected | DaemonStopped }
```

- **Paused:** the session's next call waits in its machine's queue; a call
  already running finishes, or is cancelled.
- **HumanControl:** the console's input goes to the machine, and the agents'
  calls wait. On hand back, the agent's next result notes that a person had
  control, so it knows to look again before relying on an earlier snapshot.
- **Ended:** recordings complete, and the trace is closed. A daemon that
  stops ends its sessions as `DaemonStopped`, never silently as `Closed`.

### Temporary machines

A connection can ask for a machine of its own (`MakeTemporaryMachine`, which
`doppel mcp --from GOLDEN` sends): a fresh fork of a golden image's
template, made under the golden image's turn and named
`{golden}-{template}-{n}`, like `fork-run`'s. Its lineage gives it the role
`temporary`, written with the fork, so it never appears without it. It is
refused before anything is made when one more wouldn't fit beside the
running machines.

When the connection closes, however it closes, the daemon powers the machine
off and deletes it; its recordings stay. One whose role was changed since
(`doppel golden mark`, say) is kept. A daemon that stops or crashes first
leaves temporary machines no connection holds, so the next daemon deletes
every one it finds when it starts. One that can't be deleted stays, and is
tried again then.

### Display streams

- **Local:** the daemon opens the VMM's display and passes the shared-memory
  fd and the slot events to the console. No copy and no encode.
- **Remote:** the VMM encodes with a low-latency `VTCompressionSession` (no
  B-frames, real-time, a key frame whenever a console joins or falls behind),
  and the daemon forwards the frames. The desktop console decodes with
  `VTDecompressionSession`, the browser with WebCodecs. One encoder per VMM
  feeds remote consoles and recordings alike.

Input from a remote console is `doppel.daemon.v1` host input; console
positions are fractions of the screen.

### Recordings and traces

`doppel mcp --record` (or `fork-run --record`) records its session. Both
consoles replay a recording beside its trace, the call under the playhead
highlighted. `doppel record start NAME FILE.mp4` records one machine's
display to a file, outside any session.

`doppel record export RECORDING OUT.mp4` writes one machine's run in a
recording (the first video's machine, or `--video NAME`'s) with what its
agent did burned in. A rollback or a restart splits a run into several
videos; the export plays them one after another on the session's clock.
Across the gap the next video's first frame shows, as the machine is
already in that state. As each
snapshot lands, the screen dims but for the elements its model was given
refs for, which light top to bottom with their refs; when the agent goes
for one, the rest let go and brackets close in on it. Then the pointer
glides there with a glyph for what it does (a fingertip for a press, a
text cursor for typing, an hourglass with a slow breath around the pointer
while it waits, a terminal for a command), a press dents in where it lands
and, if it worked, the badge turns into a check. The marks its calls
leave go as the screen changes, and its marks for the people watching
show. A checkpoint plants a flag on the pointer; a rollback dims the
screen behind a rewind sign until the machine is back. A film knows what comes next, so each
call starts up to a glide early: the pointer arrives as the call lands.

The film plays to its own clock (`doppel_scene::film::pacing`): pauses
where the agent thinks go by four times fast, with the speed in a corner, and the
agent's own moves play slower as they land and as the screen answers; a
call that keeps working in between (an app slow to open) plays that part
as a pause, and a short gap between moves plays as it happened, so a
burst of moves reads as one gesture. A call on the machine itself (a
start, a checkpoint, a rollback) plays in about a second, or four times
fast if it took longer. Nothing plays faster than four times: the film
shows the agent's pace, not a flattering one. What moves on its own (a
wait's breath) moves at the film's pace. The speed eases from one stretch into the next over a fraction of a
second rather than jumping. `doppel_scene::film` decides what is drawn at
each frame, as shapes in display points (`doppel_scene::attention` decides
what was taken in, from the snapshots the recording kept); `doppel-vmm
export` paints them on the frames and encodes the result, at `--fps` (30
by default). The console draws the same shapes over the live screen and in
replay, with the agent's reason for its call beside its pointer
(`film::Caption`); an agent that does nothing next lets go of what it took
in after a few seconds. In a browser it is the same window, built for
WebAssembly.

A recorded session is a folder in the data directory's `recordings/`, named
for when it started and its session: `2026-11-13T21-04-05Z-s3/`. It holds:

| File                  | What                                                                                                                                                                                                                           |
| --------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `{machine}-{NNN}.mp4` | One video per run of each machine the session's calls touch: `dev-001.mp4`, then `dev-002.mp4` after a stop and start or a rollback. H.264 in fragmented MP4, so a file cut short by a crash plays up to its last 2 s fragment |
| `{machine}-{NNN}.vtt` | WebVTT captions beside each video: a cue per call while it ran, and per stretch a person had control                                                                                                                           |
| `trace.jsonl`         | A line per call, in the order they ended                                                                                                                                                                                       |
| `segments.jsonl`      | A line per video as it starts, to line the videos up with the trace                                                                                                                                                            |
| `refs.jsonl`          | What the session named the elements of each snapshot the trace kept                                                                                                                                                            |

Times are milliseconds from the session's start. Readers must allow
`segments.jsonl` and `refs.jsonl` to be missing, any optional field to be
absent, and names they don't know.

**`trace.jsonl`:**

```text
{"start_ms":1500,"end_ms":2250,"machine":"dev","call":"clicked (120, 40)","outcome":"done","gesture":"click","target":{"point":{"x":120.0,"y":40.0}}}
```

- `start_ms`, `end_ms`: when the call ran on its machine.
- `machine`: the machine it named, or `null`.
- `call`: its caption, as the consoles show it.
- `outcome`: `done`, `failed`, `timed_out` (a wait that ran out of time) or
  `refused` (a request that was wrong); `error` says why, when there's a
  reason.
- `waited_ms`: how long it waited while a person had the machine.
- `queued_ms`: how long it waited behind other calls on the machine.
- `by`: `"person"` for a stretch a person had control (`call` is `"a person
  had control"`); absent for the session's own calls.
- `gesture`: `click`, `double_click`, `secondary_click`, `move`, `drag`,
  `scroll`, `key`, `type`, `act`, `look`, `wait`, `run`, `lifecycle`,
  `mark` or `other`.
- `target`: where it acted, in display points, with one key naming the
  kind: `{"point":{"x","y"}}`, `{"element":{"x","y","width","height","label"}}`
  or `{"drag":{"from":{…},"to":{…}}}`.
- `seen`, `read`, `mark`: what it saw, read or marked, as base64 of the
  protobuf message: `doppel.agent.v1.AxSnapshot`, `doppel.daemon.v1.TextRead`
  and `doppel.daemon.v1.ScreenMark`. A snapshot keeps no password field's value.
- `why`: why the session's client made the call, in its own words, when it
  said (the MCP tools' `why`).

Captions and the trace name what a call did but leave out what may be
secret: typed text, values set, `exec` arguments and file contents.

**`segments.jsonl`:**
`{"file":"dev-001.mp4","machine":"dev","start_ms":0,"points":{"width":1280.0,"height":800.0}}`,
where `points` is the display's size, to place targets on the video.

**`refs.jsonl`:**
`{"line":4,"snapshot":12,"generation":3,"nodes":[3,7,9]}`: the names the
agent's model was given for the snapshot kept by trace line `line` (from 0).
Ref `s3e2` is element 2 of generation 3: node `nodes[1]` of the snapshot, in
its pre-order. These are the fields of `doppel.daemon.v1.ElementRefs`.

## Remote access

- **SSH:** `ssh -L` forwards the daemon's socket from another Mac, and the
  CLI and the desktop console take `--host` to use it. SSH authenticates and
  encrypts. Shared memory can't cross the link, so remote clients get the
  encoded display.
- **The web console:** `doppel daemon web on` serves it over HTTPS and a
  WebSocket, with a self-signed certificate (`doppel daemon web status`
  prints its fingerprint). Only holders of a token get in: `doppel daemon
  token` issues one, short-lived and revocable, printed once; the daemon
  keeps only its digest. It never listens without authentication.

## Roles and lineage

A machine records what it is for and where it came from, in `lineage.pb` in
its bundle: one `doppel.bundle.v1.Lineage` message, pinned as
`fixtures/bundle/lineage.v1.bin`. The machine list carries the same fields in
its own message (`doppel.daemon.v1.Lineage`, in `MachineEntry.lineage`), so
the protocol can change without changing bundles. The pure types are
`doppel-machine::lineage`: `Role::{Working, Golden { template }, Temporary}`,
`Origin::{Unrecorded, Installed, Imported, Forked { from, checkpoint }}`, and
`RecordedLineage::{Known, Unreadable}` for what a read found.

- **Role.** A golden image is a template: new machines start from its
  `template` checkpoint. `doppel golden prepare` records it when its
  checkpoint completes synced; `doppel golden mark NAME [--checkpoint
  ready]` records it for an existing machine, refusing a checkpoint that
  doesn't exist; `doppel golden unmark NAME` makes it a working machine
  again. Both take the machine's claim and rewrite the file whole (a
  temporary file, then a rename), keeping the origin. They open the store
  themselves; the daemon reads the file on each list. A temporary machine
  is one made for a connection, deleted when it closes
  ([Temporary machines](#temporary-machines)); `golden mark` or `unmark`
  keeps it.
- **Origin.** Written once, by what made the machine: `create` writes
  `Installed` as it makes the bundle; `import`, `fork` and fresh forks
  (`fork-run`, a console's new copy) write `Imported` or `Forked { from,
  checkpoint }` into the staging directory before the rename that makes the
  bundle appear, so a machine never appears without it. A fork is a working
  machine whatever its source's role, except a temporary machine, whose
  role is written with its origin. `from` names the source as it was; it
  may since have been deleted.
- **Unrecorded.** A bundle without the file reads as a working machine whose
  origin is `Unrecorded`: unknown, never guessed from its name or its spec.
  `ls` and the consoles show nothing extra for it.
- **Unreadable.** A file that can't be read or decoded, or holds a role or
  origin this build doesn't know, doesn't hide the machine or pass for a
  working one: the list carries `lineage_unreadable` with why, `ls` prints
  it, the consoles say "Lineage unreadable", and `golden mark`/`unmark`
  refuse to overwrite it.
- **Deleting a checkpoint.** `doppel forget-checkpoint NAME LABEL`
  (`DeleteCheckpoint`) removes one, running or not, after the calls on the
  machine before it. It refuses an unknown label, the template of a golden
  image (unmark it or mark another first), and any checkpoint while the
  lineage is unreadable, since that may be the template. Nothing else keeps
  one: restores and forks clone its files, and a fork's `Forked { from,
  checkpoint }` may name one that has gone. The checkpoint leaves the
  listing in one rename to `checkpoints/.deleting`, which the next claim
  removes if a crash left it. It is not an MCP tool: an agent checkpoints to
  undo its own steps, while a machine's checkpoints are the person's to keep,
  and a deletion can't be undone.
- **The consoles** list golden images in a group of their own, whatever their
  state. A stopped golden image's main action is "New machine from it" (a
  fresh fork, the new-copy dialog with its template chosen); Start is in its
  menu and asks first, since a started golden image drifts from its
  template. The status bar says `Golden image · template ready` or
  `From golden-27 · ready`.

## Decisions

1. **One daemon per user**, not per host. It runs as the user, in their
   login session, with their own store. A per-host daemon would run outside
   any login session, where the VMM's display (drawn by a
   `VZVirtualMachineView`) can't work, and it would be a privileged boundary.
   A fleet Mac runs one service account that logs in automatically, with one
   daemon. The cost: on a Mac where several users run VMs, the daemons don't
   coordinate Apple's two-VM limit, so a third start fails with
   Virtualization's error instead of queueing.
2. **Sessions don't survive a daemon restart.** They end as `DaemonStopped`,
   and clients reconnect into a new session. Resuming one would need
   persisted refs and queues.
3. **One console, two places.** The same window runs in a browser, on any
   device, which makes sharing a run a link, and on the desktop, the
   fastest view on the Mac itself, from shared memory.
4. **Tokens, not client certificates,** for the browser: pinned client
   certificates would need installing on every device, which phones make
   awkward. The cost: a browser warns about the self-signed certificate
   once per device.
5. **The daemon is blocking,** one thread per connection, with no async
   runtime. Cancellation stops only where a call checks for it, so what it
   leaves behind is written down there; at a handful of clients per Mac,
   threads cost nothing. Serving MCP over HTTP to remote agents would be an
   async edge of its own.
