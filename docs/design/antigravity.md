# Antigravity collaboration

DuoLane can delegate a turn to a local Antigravity CLI session. Antigravity owns
the model, login, history, settings, tools, and execution. Claude Code uses the
same MCP tools whether a Claude or Codex model handles the turn.

## Approach

One bridge process serves every project of the OS user on one local Unix socket.
The bridge needs no proxy, intercept listener, or model route.

- `duolane agy serve` runs the bridge as its own process. It binds no TCP port
  and reads no proxy configuration. `duolane serve` never starts a bridge and
  does not change when one runs.
- The other `duolane agy` commands and the MCP stdio adapter are clients. Each
  client works in one project directory, and the bridge keeps the sessions and
  tasks of each project apart.

The socket accepts one request per connection, up to 256 connections at once.
Beyond that it still answers `status` and `cancel` on 64 more and tells every
other client that the bridge is busy; it never drops a connection silently. The
HTTP proxy and intercept listener do not expose collaboration commands. Use
`agy acp --sandbox` with ACP v1 over stdin/stdout. Headless print mode lacks the
ACP lifecycle and permission protocol. An MCP process per client would fragment
ownership and cancellation.

## Projects

The bridge has one socket and one lock, `bridge.sock` and `bridge.lock`, in a
private directory under the DuoLane state directory. A bridge and a client both
refuse a relative state directory, because they run in different directories and
must find the same socket, and a socket path longer than the platform allows;
both errors name `DUOLANE_STATE_DIR`.

The bridge takes its lock before it removes a stale socket and binds. It keeps
the lock until its `agy` processes are reaped and its socket is removed, and it
never deletes the lock file. It opens the state directory once and uses that
open directory for its lock and its socket checks and removal, so a state
directory that is moved or replaced cannot mix two bridges' files. Binding needs
a path, so after it binds the bridge checks that its socket exists in the opened
directory and fails startup otherwise. A second bridge in the same state
directory therefore fails on the lock (a bridge and its limits are per state
directory), and a stopping bridge cannot remove its successor's socket.

A client resolves its project directory in this order:

1. `duolane agy --workspace PATH`.
2. For the MCP adapter only, `CLAUDE_PROJECT_DIR`, which Claude Code sets for
   stdio MCP servers
   ([MCP docs](https://code.claude.com/docs/en/mcp#option-3-add-a-local-stdio-server)).
3. The current directory.

The result is canonicalized and must be a directory. A client resolves it once
at startup, opens the directory, and keeps it open until it exits. It reads the
device and inode from that open directory, so neither can be reused while the
client runs. Every request carries that path, device, and inode.

The bridge serves any project directory a client names (owner, 2026-11-30):
running the bridge allows Antigravity in every project where one of the owner's
clients asks for it. On the first request for a project, the bridge opens the
directory at that path and requires its device and inode to equal the request's.
It opens the directory without holding up other projects or shutdown. A project
or state directory that stops responding, such as a lost network mount, fails
the operation at its deadline and never keeps the bridge from stopping. It keeps
that directory open and keeps the project's sessions and tasks under that path,
device, and inode. The bridge keeps at most one open project for a path. A
request for a path whose open project has another device or inode replaces that
project once it has no running task and no operation in progress, and is refused
until then. So a path that later points at another directory never reaches the
earlier directory's tasks, and two directories never run turns for one path at
the same time. The bridge keeps state for at most 64 projects. When that is
full, it drops the least recently used project that has no running task and no
operation in progress, and it refuses a new project when none qualifies. A
project stays in the table from the moment the bridge accepts an operation for
it until that operation's cleanup ends.

Saved sessions belong to the path, as they do in Antigravity: a new directory at
the same path, such as a recreated worktree, lists the sessions saved for that
path. The device and inode keep running clients and tasks apart; they do not
hide a path's saved history.

A client sees only its own project: the bridge looks up sessions and task IDs
within the project the request names. A client does not search parent
directories, because Antigravity scopes conversations to the exact directory
([conversations](https://antigravity.google/docs/cli/conversations/)). Without a
bridge, the client reports the command that starts one, and it never resends a
request. One MCP registration serves every project: each Claude Code session
works in the directory it was launched in. Agents cannot choose the project
through tool arguments.

The MCP adapter names its project directory in the `instructions` of its
`initialize` result, which Claude Code loads when a session starts
([MCP docs](https://code.claude.com/docs/en/mcp#scale-with-mcp-tool-search)), so
an agent knows which project's Antigravity sessions it is using.

## Sessions and tasks

- For each project, launch the child from the project's open directory and
  recheck the directory's identity before setup calls. Advertise and accept only
  session records whose resolved `cwd` equals that project directory. Filter the
  response locally even when passing `cwd` to `session/list`. A record whose
  `cwd` equals the project path as text needs no filesystem call. The other
  distinct paths of one operation are resolved together within one second, and a
  path that does not resolve in time belongs to another project. An operation
  that meets a path whose resolution is still running waits for that result
  within its own second and starts no second resolution. Agents cannot set the
  workspace, add roots, or supply ACP MCP servers or launch arguments.
- `list` exposes paginated ID, title, workspace, last activity, and model or
  status when known. Saved sessions without observed model or activity have
  unknown values. DuoLane status describes work the bridge owns.
- Antigravity 1.5.19 can resume an empty saved session that it omits from
  `session/list`. Remember bridge-created IDs in memory for the life of the
  bridge, bounded and kept per workspace path across project entries for that
  path, and merge them into the first list page (owner, 2026-11-30). At most 256
  workspace paths keep remembered IDs; past that, the least recently used path
  with no open project entry forgets its IDs, the same outcome as a restart.
  Nothing is written to disk, so a session created empty is no longer listed
  after the bridge restarts; a session with any message is listed by Antigravity
  itself. An ID is forgotten once a `session/list` page reports it, in this
  workspace or another. When a remembered ID that the inventory does not report
  cannot be opened, ask Antigravity to load it once; if Antigravity answers that
  the session does not exist, for example after `agy conversations clean`,
  forget the ID and tell the client that the session no longer exists in
  Antigravity and may have been deleted. Client messages never carry upstream
  error codes or text. Whether a remembered ID may be opened is checked under
  the same lock that forgets it, immediately before the request is sent.
- Use `session/new` only for explicit creation. Verify any existing ID against
  the workspace-filtered inventory; an empty page can still have a cursor. Use
  advertised `session/resume` or `session/load` with the same ID and workspace.
  An explicit `load` uses the replaying method and discards replayed content. To
  switch models, select one of the ACP session's advertised model options before
  a turn and let Antigravity validate and apply it. The MCP schema and startup
  instructions point to `model_options` from `agy_create_session` for a new
  session and `agy_get_session` for a saved session. Review callers use
  [`agy_create_review_session` and `agy_get_review_session`](claude-code-plugin.md#mixed-versions).
  An idle lookup resumes the session. An explicit model selection applies to
  that turn and is confirmed from the returned `currentValue` of the model
  option; a response that does not confirm it fails the turn before the prompt
  as `requested model is unavailable`. Otherwise use the model selected on open.
  Task status reports the `model` and `effort` Antigravity confirmed before the
  prompt.
- Effort is the ACP session's `thought_level` select option. Sessions report
  `effort` and `effort_options` beside the model. The offered levels depend on
  the model: Antigravity 1.6.3 offered `low`, `medium`, `high`, and `xhigh` for
  Gemini Neon, Helium, and Hydrogen, and only up to `high` for Gemini Carbon and
  the Claude models. `effort_options` describes the current model. Apply the
  model first, then negotiate the requested effort against its returned options
  (owner, 2026-12-05). Use an advertised exact value or the highest offered
  level no greater than the request in `low < medium < high < xhigh < max`. An
  unknown unoffered value or no eligible level fails as `effort not offered`.
  Confirm the choice from `currentValue` and again after setting review mode.
  Status adds `requested_effort` only on downgrade. Without a request, use the
  effort reported after model selection. Resume restores a saved conversation.
  ACP does not promise attachment to a live terminal or IDE. Close any other
  client running the conversation before opening it here.
- One operation per selected session and at most 50 simultaneous `agy` processes
  across all projects (owner, 2026-11-30), including management operations. Each
  operation owns and reaps its process and holds its slot through cleanup. A
  process whose start outlives its request keeps its slot, its session busy, and
  its project in use until it is reaped. The task releases the session before
  publishing terminal status. Recover the conversation only on an explicit new
  prompt and never retry an uncertain prompt.
- Stop before sending the prompt if cancellation arrives during setup. During a
  prompt, answer each outstanding or new permission request once with a
  `cancelled` outcome. Send `session/cancel` and retry the notification during
  the cancellation grace period. Antigravity 1.5.19 can ignore a cancel received
  just before its turn starts. Preserve a result received before the deadline.
  After the grace period, kill and reap the owned process group and report the
  turn outcome as unconfirmed. On the normal path, close the session when
  supported, close stdin, and reap the process.
- Forward selected text and tool status updates as untrusted MCP data. The
  bridge's own [screen](agy-screen.md) shows the permission mode, each project's
  counts, and each retained task with its events as plain text. Only its
  approval dialog displays a pending request's tool arguments and permission
  details, and only while the decision is pending. The proxy's HTTP surface and
  monitor carry no collaboration data or controls.
- A bridge stops on its quit key, on an interrupt, terminate, or hangup signal,
  or when the terminal of its screen closes, and then exits with 0. It first
  stops accepting requests and signals cancellation to every project, including
  operations that are still setting up, and only then waits; it exits only after
  every `agy` process it started is reaped. Cancellation starts before the
  bridge restores its terminal and does not wait for it: a signal starts it
  directly, and a bridge whose terminal stops accepting output still reaps its
  processes and then exits. Every exit after a successful bind waits for that
  cleanup, including a terminal error on the review screen and a repeated
  signal. If a process cannot be confirmed dead, the bridge stops accepting work
  for that project and keeps the project's slot, and its own socket and lock,
  until the process is reaped. A failed `accept` is retried after a pause and
  never ends the bridge. Shutdown has a hard bound: if the bridge is still
  running 30 seconds after shutdown began, for example because a filesystem call
  never returns, it sends a kill signal to every `agy` process group it started
  and exits with a failure status without waiting further. The bound and a
  completed shutdown are decided once, so a bridge that finished in time never
  exits with a failure. The kill pass excludes reaping, so it never reaches a
  reused process group ID, and waits at most 1 second for a process being
  started. Every duolane group kill, of `agy` or of a Codex or Claude CLI run,
  keeps the leader unreaped and repeats until two kills in a row find no live
  member or 100 ms pass, always at least two (Linux stops at two), because macOS
  [signals a snapshot of the group](https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/kern/kern_proc.c#L4442-L4526)
  that misses a child still being forked. The forced exit tries to restore the
  terminal for at most half a second and never waits for it. Every terminal
  restore blocks the terminal-output stop signal on its own thread, so a bridge
  moved to the background still exits. The next bridge removes the socket that
  such an exit leaves. A child that is still starting in a directory that does
  not respond has no process ID yet and cannot be signalled; when the directory
  responds, it finds its input closed and exits.

## Permissions and limits

By default the bridge does not ask before Antigravity acts (owner, 2026-11-30).
It starts `agy acp` with `--dangerously-skip-permissions`, the flag Antigravity
documents for ACP clients
([permissions](https://antigravity.google/docs/ide/extensions/acp/#permissions)),
so Antigravity runs shell commands and edits files in a project without a
permission request. If a request still arrives, the bridge selects its
`allow_once` option, or answers `cancelled` when none is offered. A request to
bypass the terminal sandbox is never allowed. For each turn the bridge remembers
every tool call whose input, in any update, carries a `BypassSandbox` field with
a value other than `false`, at any depth. A permission request is allowed only
when it names a tool call, its input or the input received earlier for that call
is present, and that call was never marked; every other request is answered with
its `reject_once` option, or `cancelled` when the options are malformed or offer
none. Hostile text in a repository, a web page, or a tool result can steer those
actions, so run the bridge only for projects and content the owner trusts. The
terminal sandbox flag stays on in both modes.

`agy_send_review` and `duolane agy send --review-turn` run with the
[read-only review policy](agy-review-reads.md#review-policy) in either bridge
mode. The policy owns the separate ACP launch, automatic permission decisions,
and failure handling. Review permission requests never enter the approval queue.
The [security design](security.md#antigravity-review-limits) defines the scope
of enforcement.

Antigravity 1.5.22 can end with `end_turn` and no reply after a rejection. A
review starts with the [review notice](agy-review-reads.md#prompts). After
`end_turn`, the bridge may send the fixed follow-up in the same session if it
recorded a `review_turn` rejection, saw no text since the last rejection, and
settled every observed tool call under the
[activity check](agy-review-reads.md#tool-activity-check). It does this at most
twice within the task's deadline. Each follow-up records `review_continue`.
`result` contains the agent text of the whole task.

`duolane agy serve --review` asks instead. In that mode the bridge starts
`agy acp` without that flag, and only the review screen of `duolane agy serve`,
in the terminal of the process that runs the bridge, can approve an ACP
permission request. Pending requests from all projects form one queue in arrival
order. The dialog shows the project's whole path and the oldest request, and
keeps showing it until it is decided, cancelled, or expired; a newer request
never replaces it. A request expires 60 seconds after the bridge received it,
measured on a monotonic clock and including its time in the queue, and an
expired request is rejected. A bridge reviews requests only when its standard
input and output are the same terminal, the process has no other controlling
terminal, and the process is in that terminal's foreground process group when
the screen starts; otherwise it rejects every request. The dialog displays the
whole project path and the complete action from the current request and matching
tool updates, escapes control characters, and uses an `allow_once` or
`reject_once` option offered by Antigravity. The action is the tool call merged
with matching tool updates, as compact JSON. It is bounded at 65,536 bytes of
UTF-8, measured after `args` is left out and before terminal escaping; a larger
action is rejected, and a smaller one that does not fit the terminal waits for a
resize, a rejection, or expiry. The bridge keeps tool updates for a bounded
number of calls in each turn. A call whose cached update was dropped for size or
evicted can never be approved, because the bridge can no longer show its whole
action: its request is rejected as `too_large` when the dropped data held input
and as `missing_details` otherwise. If the bridge can no longer track which
calls lost data, it rejects every later request in that turn as
`missing_details`. Antigravity repeats the input as `args` and `rawInput`, so
`args` is left out only when it equals `rawInput`, and the dialog then shows
`args: same as rawInput` so the omission is visible. The code is bound to the
full tool call, not to the shortened display. An approval is bound to one live
task and permission request. An approval requires typing a code that the screen
shows with the request (owner, 2026-12-01): four characters drawn at random from
an alphabet without look-alike characters, then `Enter`. Input typed before a
code is drawn matches it only by chance, one in 234,256 per code, so no timing
rule is needed. The code is drawn only in a frame that shows the whole request,
and it allows only that request with the content it was drawn with; requests
behind it in the queue do not change what it allows. Keys read before the frame
that draws a code was written are discarded; bytes still waiting in the terminal
at that moment look like new keys and match only by chance. At confirmation the
terminal size must still be the size the code was drawn at. The code is
cancelled and the input cleared when a different request is shown, the shown
request's content changes, the terminal size changes or cannot be read, a frame
cannot show the whole request, or a wrong or overlong code is entered; the next
frame that shows the whole request draws a new code. The screen turns on
bracketed paste; a paste the terminal marks is ignored and clears what was
typed. Rejecting is always immediate. The socket, MCP, and the proxy monitor
cannot approve. Missing details, unavailable review, or expiry reject the
request. In both modes DuoLane rejects requests to bypass the terminal sandbox.

Each permission request for the session of a running turn, including during its
cancellation grace, adds exactly one `permission_resolved` event to that task.
The event has an `outcome` of `allowed`, `rejected`, or `cancelled` and a
`reason`. The reason is `user` when the person decided, `automatic` when bypass
mode allowed the request, `review_read` when a review turn allowed a worktree
read, and otherwise the first check that failed, in this order: `review_turn`,
`unknown_tool`, `invalid_options`, `no_allow_option`, `missing_details`,
`sandbox_bypass`, `too_large`, `no_reject_option`, `busy`, `review_unavailable`.
A request that was waiting ends with `user`, `expired`, `cancelled`, or
`action_changed` when a tool update changed it. Requests outside a turn or for
another session are cancelled without a task event. The bridge screen, `status`,
and `send --wait` show outcome and reason, so a rejection is never silent; the
code, typed input, and action stay in the dialog.

In both modes DuoLane does not advertise ACP filesystem or terminal
capabilities. Antigravity runs its tools under its settings and terminal
sandbox. Existing rule exceptions and sandbox availability are governed by
Antigravity.

Bounds for this interface are 50 simultaneous `agy` processes, 64 projects, 32
retained tasks for each project, 64 KiB per prompt, 1 MiB per ACP/MCP frame, 256
KiB of events per task, the turn limits below, 30 seconds for lifecycle calls,
60 seconds for an approval, and five seconds of cancellation grace. Report a
truncated event window and its next cursor. DuoLane never reads Antigravity
credentials; `agy acp --login` signs in. A process inherits only launch
variables it needs. Each start looks up `agy` on the bridge's `PATH`, so
upgrades need no restart. If none is found, the request fails as
`agy executable not found in PATH`. The plan sets models, quota, and credits.

Turns run without a deadline by default. `--turn-timeout-secs N` on
`duolane agy serve` (or `DUOLANE_AGY_TURN_TIMEOUT_SECS`) sets the timeout for a
turn sent without `timeout_secs`. `--max-turn-timeout-secs N` (or
`DUOLANE_AGY_MAX_TURN_TIMEOUT_SECS`) caps client requests and supplies the
default when only the ceiling is set. Both settings accept 0 to 86400 seconds.
Zero means unlimited. A configured default must fit a finite ceiling. A client
`timeout_secs` of 0 asks for no limit and needs a cap of 0; a value above the
cap is refused with a message naming the cap. A turn without a limit holds its
`agy` slot until it finishes, `agy_cancel`, or the bridge stops.

## Busy session metadata

MCP `agy_get_session` sends wire op `get_session` with `session_id`. While idle,
it uses the verified resume path and returns `busy: false`. While reserved, it
reads the snapshot under the reservation lock and returns `busy: true` without
starting ACP. The snapshot includes the usual fields, nullable `model` and
`effort`, and their option arrays. Replace it atomically after verified create,
restore, or configuration changes. Keep 128 per project, evicting the least
recently used idle entry first. Invalidate on project eviction, verified session
deletion, or foreign inventory. A busy session without a snapshot gives
`session metadata not ready; try again`. CLI `resume` keeps wire op `resume`.
Resume, load, and send on a reserved session still give `session is busy`.

## Task status and takeover

Send returns a canonical lowercase UUID immediately. MCP `agy_get_status` and
`agy_cancel`, and CLI `status`, `cancel`, and `wait`, also accept a prefix of at
least 8 characters of that spelling, counting hyphens. Resolve under the
project's task lock and return the full `task_id`. A malformed or shorter ID
fails as `invalid task ID; use a UUID or a prefix of at least 8 characters`.
Zero matches, including evicted or foreign IDs, give
`task not found in this workspace`. Multiple matches give
`ambiguous task ID; use a longer prefix`. Pin a resolved ID for the entire call,
and for later requests in a CLI wait.

`agy_get_status` accepts `task_id`, optional nonnegative integer `cursor`
(default 0), `wait_secs` (integer, 0 to 60, default 0), `include_events`
(boolean, default true), and `include_prompt` (boolean, default false). CLI
`status` offers `--no-events` and `--include-prompt`. With events enabled,
return `events` from the cursor and wait for a newer event or terminal status.
With events omitted, wait for terminal status. Both return `next_cursor` and
`truncated` (the cursor precedes the retained event window), and reject a cursor
past `next_cursor` as `invalid cursor; use next_cursor from the last status`.
Omit the new flags on the local wire when callers leave them unset. Surface
semantic errors verbatim through the local error allowlist and MCP `isError`.
Waits use no process slot. The MCP adapter answers immediately beyond eight
waits. Reserved status and cancel connections never wait. Disconnect ends the
wait. `send --wait` streams events. Terminal status returns `result` (up to 64
KiB of agent text) and `result_truncated`, including on quota failure.

`include_prompt` works with either event setting. Once sent, `prompt` holds the
exact initial ACP prompt (64 KiB plus up to 1 KiB of review notice). Retain it
only in task memory and omit it from the hook, screen, and logs. For takeover,
inspect the result and prior edits and send the brief to a fresh session. Defer
`session/fork`; there is no scheduled resume.

Before writing the socket reply, the bridge bounds the serialized envelope at 1
MiB. The adapter repeats the check after wrapping the inner JSON as MCP text. At
each layer, omit the oldest events until the reply fits and mark
`truncated: true`. Preserve `next_cursor`, prompt, and result. If the envelope
still exceeds the cap without events, return `Response exceeds limit`.

## Quota notices

See [quota reporting and confirmation](agy-compatibility.md#quota-notices).

## Antigravity 1.5.22 observations

See [1.5.22 observations](agy-compatibility.md#antigravity-1522-observations).

## Antigravity 1.5.19 observations

See [1.5.19 observations](agy-compatibility.md#antigravity-1519-observations).

## References

- [Antigravity CLI ACP](https://antigravity.google/docs/cli/acp/)
- [Antigravity ACP permissions](https://antigravity.google/docs/ide/extensions/acp/#permissions)
- [Antigravity terminal sandbox](https://antigravity.google/docs/sandbox/)
- [Antigravity plans](https://antigravity.google/docs/plans/)
- [ACP v1 setup](https://agentclientprotocol.com/protocol/v1/session-setup)
- [ACP v1 prompt turns](https://agentclientprotocol.com/protocol/v1/prompt-turn)
