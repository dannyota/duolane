# Antigravity collaboration

DuoLane can delegate a turn to a local Antigravity CLI session. Antigravity owns
the model, login, history, settings, tools, and execution. Claude Code uses the
same MCP tools whether a Claude or Codex model handles the turn.

## Approach

A bridge process owns one workspace and serves it on a local Unix socket. The
bridge needs no proxy, intercept listener, or model route.

- `duolane agy serve` runs the bridge as its own process. It binds no TCP port
  and reads no proxy configuration. `duolane serve` never starts a bridge and
  does not change when one runs.
- The other `duolane agy` commands and the MCP stdio adapter are clients of the
  bridge for their workspace and share its task state.

The socket accepts one request per connection. The HTTP proxy and intercept
listener do not expose collaboration commands. Use `agy acp --sandbox` with ACP
v1 over stdin/stdout. Headless print mode lacks the ACP lifecycle and permission
protocol. An MCP process per client would fragment ownership and cancellation.

## Workspace selection

Each workspace has its own socket and lock in a private directory under the
DuoLane state directory, so bridges for several projects run at once without
separate state directories or ports. The file names are the first 32 hexadecimal
characters of the SHA-256 of the canonical workspace path, followed by `.sock`
and `.lock`. A bridge and a client both refuse a socket path longer than the
platform allows and name `DUOLANE_STATE_DIR` as the setting to shorten.

A bridge takes its lock before it removes a stale socket and binds. It keeps the
lock until its `agy` processes are reaped and its socket is removed, and it
never deletes the lock file. It opens the state directory once and uses that
open directory for its lock, its socket checks and removal, and its session
file, so a state directory that is moved or replaced cannot mix two bridges'
files. Binding needs a path, so after it binds the bridge checks that its socket
exists in the opened directory and fails startup otherwise. A second bridge for
the same workspace in the same state directory therefore fails on the lock, and
a stopping bridge cannot remove its successor's socket.

A bridge and its clients resolve the workspace the same way, in this order:

1. `duolane agy --workspace PATH`.
2. For the MCP adapter only, `CLAUDE_PROJECT_DIR`, which Claude Code sets for
   stdio MCP servers
   ([MCP docs](https://code.claude.com/docs/en/mcp#option-3-add-a-local-stdio-server)).
3. The current directory.

The result is canonicalized and must be a directory. A process resolves it once
at startup, opens the directory, and keeps it open until it exits. It reads the
device and inode from that open directory, so neither can be reused while the
process runs. Every request carries that path, device, and inode, and a bridge
answers only when all three equal those of the directory it opened at startup. A
path that later points at another directory therefore cannot move a running MCP
adapter to another workspace, even when a bridge is started for the new
directory. A client reaches only the bridge whose workspace is exactly that
directory. It does not search parent directories, because Antigravity scopes
conversations to the exact directory
([conversations](https://antigravity.google/docs/cli/conversations/)). Without a
bridge, the client reports the directory and the command that starts one, and it
never resends a request. One MCP registration therefore serves every project:
each Claude Code session reaches the bridge of its own project directory and
sees only that workspace's sessions.

## Sessions and tasks

- Resolve and open one existing workspace directory at startup. Launch the child
  from that descriptor and recheck the workspace identity before setup calls.
  Advertise and accept only session records whose resolved `cwd` equals that
  workspace. Filter the response locally even when passing `cwd` to
  `session/list`. Agents cannot set the workspace, add roots, or supply ACP MCP
  servers or launch arguments.
- `list` exposes paginated ID, title, workspace, last activity, and model or
  status when known. Saved sessions without observed model or activity have
  unknown values. DuoLane status describes work the bridge owns.
- Antigravity 1.5.19 can resume an empty saved session that it omits from
  `session/list`. Remember bridge-created IDs in a private, bounded file keyed
  by workspace. Merge those IDs into the first list page. Never store text,
  history, or credentials in the file.
- Use `session/new` only for explicit creation. Verify any existing ID against
  the workspace-filtered inventory; an empty page can still have a cursor. Use
  advertised `session/resume` or `session/load` with the same ID and workspace.
  An explicit `load` uses the replaying method and discards replayed content. To
  switch models, select one of the ACP session's advertised model options before
  a turn and let Antigravity validate and apply it. Resume restores a saved
  conversation. ACP does not promise a connection to an already running
  Antigravity terminal or IDE. Close any other client running the conversation
  before opening it here.
- One operation per selected session and at most four simultaneous `agy`
  processes, including management operations. Each operation owns and reaps its
  process and holds its slot through cleanup. Give each task a unique ID. `send`
  returns the task ID immediately. `status` reads a bounded event stream using a
  cursor, and `send --wait` displays those events as they arrive. Cancel targets
  the task ID. Recover the saved conversation on the next explicit prompt and
  never retry an uncertain prompt.
- Stop before sending the prompt if cancellation arrives during setup. During a
  prompt, answer each outstanding or new permission request once with a
  `cancelled` outcome. Send `session/cancel` and retry the notification during
  the cancellation grace period. Antigravity 1.5.19 can ignore a cancel received
  just before its turn starts. Preserve a result received before the deadline.
  After the grace period, kill and reap the owned process group and report the
  turn outcome as unconfirmed. On the normal path, close the session when
  supported, close stdin, and reap the process.
- Forward selected text and tool status updates as untrusted MCP data. The
  bridge's own screen shows task counts. Only its approval dialog displays tool
  arguments or permission details, and only while a decision is pending. The
  proxy's HTTP surface and monitor carry no collaboration data or controls.
- A bridge stops on its quit key or on an interrupt, terminate, or hangup
  signal. It stops accepting requests, cancels its tasks, and exits only after
  every `agy` process it started is reaped. Cancellation starts before the
  bridge restores its terminal and does not wait for it: a signal starts it
  directly, and a bridge whose terminal stops accepting output still reaps its
  processes and then exits. Every exit after a successful bind waits for that
  cleanup, including a terminal error on the review screen and a repeated
  signal. If a process cannot be confirmed dead, the bridge stops accepting work
  and keeps its socket and lock until the process is reaped. A failed `accept`
  is retried after a pause and never ends the bridge.

## Permissions and limits

Only the review screen of `duolane agy serve`, in the terminal of the process
that runs the bridge, can approve an ACP permission request. The screen shows
the workspace, the task counts, and the pending request. A bridge reviews
requests only when its standard input and output are the same terminal and the
process has no other controlling terminal; otherwise it rejects every request.
The dialog displays the complete bounded action from the current request and
matching tool updates, escapes control characters, and uses an `allow_once` or
`reject_once` option offered by Antigravity. An approval is bound to one live
task and permission request. An approval takes two different keys, `A` then
`Enter`, so a held or repeating key cannot approve. When a request first
appears, the screen discards keys typed before it. It accepts `A` only after the
whole request has been drawn for 750 milliseconds, and `Enter` only after the
screen has shown the first step and 300 milliseconds have passed. The screen
turns on bracketed paste; a paste the terminal marks that way is ignored and
clears the first step. A terminal without bracketed paste sends pasted text as
keys, and the timing rules above apply to them. A new request, a request that no
longer fits, or any other key also clears the first step. Rejecting is always
immediate. The socket, MCP, and the proxy monitor cannot approve. Missing
details, unavailable review, or expiry reject the request. DuoLane rejects
requests to bypass the terminal sandbox and does not advertise ACP filesystem or
terminal capabilities. Antigravity runs its tools under its settings and
terminal sandbox. Existing rule exceptions and sandbox availability are governed
by Antigravity. Use a trusted workspace and review Antigravity's configured
allow rules and tools.

Bounds for this interface are four active tasks, 32 retained tasks, 64 KiB per
prompt, 1 MiB per ACP/MCP frame, 256 KiB of events per task, ten minutes per
default turn with a 30-minute ceiling, 30 seconds for lifecycle calls, 60
seconds for an approval, and five seconds of cancellation grace. Report a
truncated event window and its next cursor when old events are dropped. DuoLane
never reads Antigravity credentials. It inherits only launch variables needed
for local execution and cached login. Use `agy acp --login` to sign in. Model
availability, quota, and credit settings come from the Antigravity plan.

## Antigravity 1.5.19 observations

On macOS, `agy acp --sandbox` negotiated ACP v1 and advertised list, load,
resume, and close. List returned ID, title, `cwd`, and `updatedAt`, and returned
other workspaces despite the `cwd` filter. Two processes ran separate file-read
turns concurrently. Saved resume preserved the earlier turn without replay. Load
replayed agent text. A cancel after the first turn activity returned
`cancelled`. A cancel sent immediately after the prompt was ignored.

The installed account reported Gemini 4 Hydrogen and omitted Gemini 4 Neon.
`session/set_config_option` accepted the model selector's current value. A shell
action produced an `allow_once` permission request. After the native sandbox
rejected the action, Antigravity requested a separate bypass, which DuoLane
rejected.

In a live DuoLane run, two `duolane agy serve` bridges served two workspaces
from one state directory, and a second bridge for the same workspace was
refused. Each MCP adapter listed and created sessions only in its own workspace.
An adapter for a directory without a bridge was told to start one, and a session
ID from the other workspace failed as not found. One turn read a file and
returned its contents while a turn in the other workspace was cancelled, and the
next turn kept the session's history. Claude Code 2.1.332 sent a turn through
`claude-haiku-5-5` and read the same task through `gpt-6.2-sol` after reopening
the same Claude Code conversation. The bridge screen showed an Antigravity
permission request; an early `A` and `Enter` and a repeated `A` did not approve
it, and `A` then `Enter` did. `q` and a terminate signal each stopped a bridge
with exit status 0, removed its socket, and left no `agy` process.

Claude Code 2.1.332 started a stdio MCP server with `CLAUDE_PROJECT_DIR` and the
working directory both set to the directory Claude Code was launched in.
Launched from a subdirectory of a Git repository, both were that subdirectory,
not the repository root. On macOS, `realpath` returned the on-disk letter case
of a path typed in another case, so both sides derive the same socket name.

## References

- [Antigravity CLI ACP](https://antigravity.google/docs/cli/acp/)
- [Antigravity ACP permissions](https://antigravity.google/docs/ide/extensions/acp/#permissions)
- [Antigravity terminal sandbox](https://antigravity.google/docs/sandbox/)
- [Antigravity plans](https://antigravity.google/docs/plans/)
- [ACP v1 setup](https://agentclientprotocol.com/protocol/v1/session-setup)
- [ACP v1 prompt turns](https://agentclientprotocol.com/protocol/v1/prompt-turn)
