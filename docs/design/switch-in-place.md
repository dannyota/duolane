# Switch in place

On Unix, one action restarts a session under another Claude profile in the same
terminal and resumes its conversation by UUID.
[ADR 0005](../adr/0005-switch-in-place.md) records the decision and accepted
risks. [Switch and resume](claude-accounts.md#switch-and-resume) remains the
manual path for other sessions.

## Supervised launch

`duolane claude` keeps running as the parent of Claude Code instead of replacing
itself with `exec`. This applies to all Unix launches, including ones that
cannot switch. Without a switch, it preserves the launch arguments, environment,
terminal, signals, and child exit status.

- The child shares the terminal and process group of the supervisor. Terminal
  signals, including `Ctrl-C`, `Ctrl-\`, `Ctrl-Z`, and window size changes,
  reach the child directly. The supervisor catches `SIGINT` and `SIGQUIT` and
  survives them without forwarding a second copy.
- On `SIGTERM` or `SIGHUP`, the supervisor sends the signal to the child and
  waits for it to exit. After 5 seconds it kills and reaps a child that remains.
  It exits instead of accepting a switch or starting a replacement.
- A switch also stops and reaps the old child before starting another. Errors
  after spawn stop and reap the child before returning. The supervisor never
  overlaps two Claude Code children on one transcript.
- Before the first child starts, save terminal attributes only if standard input
  is the controlling terminal and a writable descriptor to that same terminal is
  available. After a stop, including an error or signal, restore those
  attributes and show the cursor through that descriptor before a prompt,
  replacement, or exit. Never write cursor sequences to redirected output.
  Without a verified terminal, perform no terminal reads or writes for restore.
- Profile locks and launch preparation directory handles close before the child
  starts. The child inherits no control-channel lock or directory handle.
- When the child exits without a switch, the supervisor exits with its status.
  If a signal ended the child, the same signal ends the supervisor after
  cleanup. Other platforms keep their existing launcher and have no switch in
  place.

A launch is switchable only when duolane starts an interactive Claude Code
session through the intercept wrapper. Standard input and output must both refer
to the verified controlling terminal above. Gateway mode,
`duolane intercept setup`, Claude Code subcommands, `-p` or `--print`, and an
explicit `CLAUDE_CONFIG_DIR` in the launch environment are excluded. Valid saved
setup values in the
[effective user settings](shared-claude-config.md#wrapper-environment) also
disable switching without refusing the launch. Worktree flags are excluded:
resuming without them could change the transcript directory. A launch that
[shared session data](shared-session-data.md) or
[shared configuration](shared-claude-config.md) refuses does not become
switchable. Non-switchable launches create no launch files. Their environment
follows [intercept mode](intercept.md#environment).

### Argument classification

Classify the owner's arguments before adding wrapper flags. Scan options only
before `--`, consuming option values according to the explicit arity table from
Claude Code's [CLI reference](https://code.claude.com/docs/en/cli-reference) and
tested `claude --help` output. Required values consume one token; optional
values consume a following non-option; a space-separated variadic option
consumes consecutive non-options. An `=` form is self-contained and consumes no
following token. Never inspect a consumed value for a print flag or command
name. An unknown option or ambiguous parse disables switching while passing the
original arguments to Claude Code unchanged. Report the reason on stderr only
when the launch otherwise passes the terminal and non-print checks.

The first unconsumed positional token before `--` names a subcommand only when
it exactly matches one of these command names or aliases: `agents`, `attach`,
`auth`, `auto-mode`, `doctor`, `gateway`, `import`, `install`, `logs`, `mcp`,
`plugin`, `plugins`, `purge`, `remote-control`, `respawn`, `rm`, `setup-token`,
`stop`, `kill`, `ultrareview`, `update`, or `upgrade`. Other positional text is
a prompt. Command names come from Claude Code 2.1.336's help; `remote-control`
is also established by the [intercept spike](intercept.md#spike-results). Words
after `--` are prompt text, even when they match a command name.

A parsed `-p`, `--print`, or `--print=<value>` disables switching. A short
option group containing `p` also disables it, including attached short forms;
`--permission-mode` and a prompt containing `-p` do not. A parsed `-w`,
`-w<name>`, `--worktree`, or `--worktree=<name>` disables switching. Do not
mistake an option value or text after `--` for any of these flags.

## Launch identity and session

Each switchable launch has a random 128-bit id, represented by 32 lowercase
hexadecimal characters. The wrapper passes it through the proxy user name as
[listener authentication](intercept.md#listener) defines, and in
`DUOLANE_LAUNCH` for commands run inside the session. The id stays the same
across replacements that remain switchable.

On every intercepted message request with a launch id, before dispatch to either
the Claude or Codex route, the proxy reads `x-claude-code-session-id`. This
covers both `POST /v1/messages` and `POST /v1/messages/count_tokens`. The header
must appear exactly once and parse as a UUID. Store its canonical lowercase
8-4-4-4-12 form; do not require the header's spelling to already be canonical.
Ignore a missing, repeated, or invalid value, and any request carrying
`x-claude-code-agent-id` or `x-claude-code-parent-agent-id`. The
[gateway header reference](https://code.claude.com/docs/en/llm-gateway-protocol#request-headers)
identifies these as subagent and nested-agent headers. A main or auxiliary
request without either agent header can update the recorded UUID.

This observation reads only headers and changes no request header or body. It
never reads a transcript or infers a session from request content. The proxy
writes the latest valid UUID to the launch's `session` file when the value
changes, off the request path. Updates for one launch stay in observation order,
so a delayed write cannot replace a newer UUID. Update the bounded
remembered-session cache only after a successful write to an existing checked
launch directory. An unknown launch id or failed write cannot occupy a cache
entry or evict a real launch. Keep the recorded UUID through a handoff until
another valid header replaces it. Bounds follow the
[security limits](security.md#limits).

## Control channel

The control channel is `launches/<id>/` under the duolane state directory. Only
`duolane claude` creates a launch directory, and it removes the directory on
exit or after a replacement disables switching. The next launch removes
directories whose supervisors are no longer running, while leaving live launches
alone. Registration and stale cleanup serialize under a registration lock. A
supervisor holds its launch's exclusive liveness lock until cleanup; the child
never inherits it. Probe with a separate non-blocking shared lock: would-block
means live; acquisition means dead, and the probe closes at once. Other probe
failures mean unavailable. Shared probes cannot make a dead launch appear live
to each other. Never infer liveness from an unchecked PID or the directory's
existence alone.

The proxy, `--here`, monitor, and supervisor validate the launch id before
opening the directory. They accept only a directory owned by the current user,
with mode `0700`, and never a symlink. Every control file is a regular file
owned by that user with mode `0600`, opened without following symlinks and read
or written within the [security limits](security.md#limits). Publish complete
files atomically through checked directory handles.

- `session` holds the latest canonical session UUID.
- `profile` holds the profile in use, independent of the saved selection. It is
  initialized at launch and updated before a replacement starts.
- `request` is a JSON object with a fresh random 128-bit `id`, encoded as 32
  lowercase hexadecimal characters, and a concrete profile name in `target`.
  Optional `session` and `identity` fields bind a monitor confirmation to its
  session UUID and target
  [profile identity](claude-accounts.md#profile-identity).
- `result` is a JSON object with the same `id`, a `status` of `accepted` or
  `refused`, and a bounded terminal-safe `message`.
- `quota-notice` holds the last [quota hook](claude-accounts.md#quota-hook)
  notice for the launch.
- Liveness, registration, mailbox, and quota-notice lock files follow the same
  file checks.

Only `default` or a registered profile may be the target. Other record fields
are correlation metadata, never commands or Claude arguments. Reject unknown
fields, invalid field types, malformed ids, and oversized records. Neither the
proxy nor `--here` creates a launch directory. The proxy ignores an unknown
launch id; `--here` fails when its directory is missing or its supervisor is
dead. An unsafe path is refused, never repaired or made less private.

### One active request

A short mailbox lock serializes publication, result consumption, and cleanup.
Acquire it with non-blocking retries at most 50 milliseconds apart for at most 1
second, or the enclosing deadline if earlier, honoring cancellation and
supervisor shutdown on every retry. The supervisor also checks for child exit.
Never wait in a blocking lock call or hold the lock while checking a provider,
prompting, stopping, or spawning. A lock timeout fails the operation without
changing another request's records.

1. Before sending, check liveness under the mailbox lock. An existing `request`
   means busy, including while a child is stopping or preparing a replacement.
   Leave that request and result untouched. Otherwise remove any stale result
   and publish the complete new `request` with atomic no-replace semantics.
2. The supervisor polls every 100 milliseconds. When no valid switch is
   reserved, remove a checked regular `request` whose record is invalid or
   oversized under the mailbox lock and continue. For a valid request, leave its
   file in place and remember its id as active, so it is never processed twice.
3. The requester polls at most 50 milliseconds apart for up to 10 seconds. On
   every poll it checks liveness, then reads `result` and `request` together in
   one mailbox lock hold. It accepts only a result with its own id. Under that
   lock it reads and removes that matching result; removal acknowledges
   delivery. Never consume another request's result. If no matching result
   remains and its reservation disappeared or changed, report that the result is
   unavailable and return.
4. After publishing acceptance, wait at least 300 milliseconds and require
   acknowledgement before stopping. Cap this delivery phase at 1 second from
   publication, checking at most 50 milliseconds apart. Abort on `SIGTERM`,
   `SIGHUP`, or child exit. On timeout or abort after publication, first remove
   the result under the mailbox lock, so that it can no longer be acknowledged;
   a timeout that finds it already taken counts as acknowledged, while an abort
   stands. Then release the target profile lock and all preparation handles,
   remove this request under the mailbox lock, and finish the attempt without
   another refusal reservation. A delivery timeout leaves the child running and
   selection unchanged; shutdown or child exit follows the normal supervisor
   exit path.
5. On refusal, publish its result and remove the request immediately under the
   same mailbox lock, releasing all preparation locks. A later request may clear
   that result. An accepted request stays reserved through stop, preparation,
   and restart; remove it only after the replacement spawns, or during launch
   exit cleanup.

Timeout or cancellation stops the requester from waiting; it never deletes an
active request or permits a second one. A switch already acknowledged can
continue after its requester exits. Liveness loss ends the wait immediately.
Every cleanup checks the id again under the mailbox lock, so old cleanup cannot
remove a later request. If bounded cleanup cannot take that lock, release the
profile lock anyway and keep the old id marked finished until cleanup succeeds;
never process it as a new request.

## Switch request

`duolane accounts switch --here <name>` or `--here --next` addresses the launch
in `DUOLANE_LAUNCH`. It requires exactly one name or `--next` and accepts no
Claude arguments or hidden `--expect` option. `--next` uses the
[manual switch target rules](claude-accounts.md#switch-and-resume), starting
from the launch's `profile`, rather than the saved selection. It resolves to a
concrete target before publication; `--next` never appears in the record. A
request carries no arguments, paths, or command.

The in-process monitor's `s` on a session row sends the same request; see
[monitor accounts](monitor-accounts.md#switch-a-session-in-place). In Claude
Code, `! duolane accounts switch --here --next` runs as a local command without
a model turn, including after the account runs out. The
[interactive command docs](https://code.claude.com/docs/en/interactive-mode)
describe the `!` prefix; the [spike](#spike-results) checked launch id
inheritance.

## Switch order

1. Run every check that needs no answer while Claude Code still runs. Require a
   recorded UUID and a target that is registered or `default` and differs from
   the profile in use. Check any session and target identity from the request.
   Run the target's non-interactive launch checks, including intercept files,
   environment, listener, working directory,
   [shared session-data](shared-session-data.md) paths and bounds (read-only),
   and [shared configuration](shared-claude-config.md) sources and conflicts.
   Acquire the target profile lock exclusively and retain it through
   preparation. This must not require the target to be saved as the selection. A
   failure follows the refusal protocol and keeps Claude Code running with
   selection unchanged.
2. Keep the checked UUID for recovery. Publish acceptance and wait for delivery
   as [one active request](#one-active-request) defines. Then send `SIGTERM` to
   Claude Code, wait up to 5 seconds, kill it if needed, and reap it.
3. Restore the terminal. Prepare the target's
   [shared configuration](shared-claude-config.md) and
   [shared session data](shared-session-data.md) (including automatic
   session-data migration, with no confirmation prompt) before building the
   replacement. Do not migrate configuration here: step 1 refuses configuration
   conflicts, and an ordinary target launch owns configuration migration.
   Recheck state that may have changed while stopping or preparing, including
   target identity under the retained profile lock.
4. Read the session again and require a UUID. Finish building the command,
   wrapper environment, and model picker for the target, and atomically update
   the launch's `profile`. Then take only the selector lock and save the target
   with the profile lock already held. Do not call a selector helper that opens
   the same profile lock again. Use the same selector validation and atomic
   write as `accounts use`. Release both profile and selector locks before
   spawning `claude --resume <session-id>` in the original working directory.
   Only after spawn succeeds release the active request reservation.

A target that permits launch but disables switching remains valid, including
`default` with saved intercept-setup settings. Start its replacement with the
non-switchable environment, then remove the control registration after spawn
succeeds and supervise the child without accepting more switch requests.

If a check or preparation fails after the stop, leave the selection unchanged,
exit the launch, and print `duolane claude --resume <id>` using the UUID checked
before the stop. A selector write failure also exits with that recovery command.
A failure to spawn after a successful save reports that the target is now
selected and prints the recovery command. No failure starts another child while
the old one remains unreaped.

The replacement keeps only these original flags, before the original `--`:

- `--model <value>` or `--model=<value>`.
- `--permission-mode <value>` or `--permission-mode=<value>`.
- Each `--add-dir <directories...>` or `--add-dir=<value>` occurrence, keeping
  every directory it consumed, in order.
- `--dangerously-skip-permissions`.

It then appends `--resume <session-id>`. Original prompts, session flags,
subcommands, and arguments after `--` are not replayed. The CLI reference above
documents these flags and resuming by UUID. Never use `--continue` to choose the
conversation.

## Required tests

Use a fake `claude`, temporary state and config directories, and a pseudo
terminal. Each supervisor duty needs its own test:

- Terminal `Ctrl-C` and `Ctrl-\` reach the child and leave the supervisor alive.
- `SIGTERM` and `SIGHUP` stop and reap the child, including one that ignores the
  signal, without starting a replacement.
- A replacement starts only after the previous child exits and is reaped.
- A stopped child that changed terminal modes leaves usable terminal attributes
  and a visible cursor on success, refusal after stop, and exit. Redirected
  output receives no terminal sequences.

Test each control rule with a valid case and a refusal: UUID observation before
both routes, repeated and agent headers, ordered updates, failed writes and
unknown ids that cannot occupy the cache, private paths, and stale cleanup that
preserves live launches. Cover stale result ids, concurrent requesters,
malformed and oversized request cleanup, busy stop and preparation phases,
acceptance expiry that releases preparation locks, shutdown during delivery,
shared liveness probes, and bounded cancellable mailbox waits. Cover a
supervisor killed without removing its directory. Test a refusal before stop, a
failure after stop, the second UUID check, selection under the already held
profile lock, profile metadata before spawn, and complete variadic resume
arguments. Cover subcommands versus prompts, option values and `--`, print and
worktree forms, suppressed classifier notices for non-terminal and print
launches, and launch environment removal for excluded and auth children. Use one
test per rule, without exhaustive input variants.

## Spike results

Checked on 2026-12-04 with Claude Code 2.1.336 in intercept mode, with
`ANTHROPIC_BASE_URL` unset:

- Every observed request carried `x-claude-code-session-id` as a UUID. Main and
  auxiliary requests, marked by `x-claude-code-request-class: main` or
  `auxiliary`, carried it without an agent id. Subagent requests carried
  `x-claude-code-agent-id` with the same session UUID.
- `/clear` changed the session id. `/resume <id>` inside the session changed the
  header back to that id.
- `DUOLANE_LAUNCH` reached both the Bash tool and a `!` command.
- `SIGTERM` at the end of a turn caused a graceful exit that printed the resume
  command. During a running Bash tool call, Claude Code exited with status 143
  after about 1.3 seconds and the tool's child process was gone. The transcript
  ended with a `tool_use` without a `tool_result`; a later
  `claude --resume <id>` worked. A stop during a tool call does not guarantee a
  complete tool exchange in the transcript.

Still unverified: this supervised `--resume` flow under another profile with a
live second account. The earlier manual cross-account checks remain in
[Claude accounts](claude-accounts.md#alternatives-and-evidence).
