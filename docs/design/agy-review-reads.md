# Review permissions and worktree reads

Review turns use bridge-owned permissions and allow verified native file reads
in the workspace and in the repository's linked worktrees (owner, 2026-12-03 and
2026-12-18). Antigravity 1.5.32 offered `gemini-4-hydrogen` and `gemini-4-neon`
no native search tool, so a review reads named files. This document owns the
policy. The [bridge design](antigravity.md#permissions-and-limits) owns turn
lifecycle.

## Approaches

A private CLI settings directory gives each review its own permission rules
while keeping the same login and conversation store. The default settings allow
actions without ACP requests, and `agy acp` rejects `--settings` on the
[observed build](agy-compatibility.md#antigravity-1532-review-observations).
Refusing executable workspace configuration keeps hooks and server startup out
of review turns. Owner-installed extensions remain trusted under the
[security design](security.md#antigravity-review-limits).

The bridge checks Git's link files directly. Invoking Git would load repository
configuration and require a separate process for each candidate worktree.

## Review policy

### Review process

Use `agy acp --sandbox --cli_dir_name duolane-review-<id>` for each review
process. `<id>` is a fresh random 32-character lowercase hexadecimal UUID. The
value is one relative path component below `$HOME/.gemini/antigravity-cli`. Pass
the same `HOME` used for validation to the child and keep the existing child
environment allowlist. The user settings, login and conversation files stay in
their existing locations. The bridge never reads credentials or copies, links,
or edits user settings. Use the same profile and preflight for session creation
or lookup explicitly requested for a review. Other lifecycle calls, normal
sends, and interactive approvals keep their existing process arguments.

Write `settings.json` as the following UTF-8 bytes with a final newline.

```json
{
  "toolPermission": "request-review",
  "permissions": {
    "ask": [
      "read_file(*)",
      "write_file(*)",
      "read_url(*)",
      "execute_url(*)",
      "command(*)",
      "unsandboxed(*)",
      "mcp(*)"
    ]
  }
}
```

`toolPermission` was verified in the isolated directory. With this exact file,
`read_file`, `write_file`, and `run_command` calls asked through ACP on the
[observed build](agy-compatibility.md#review-tool-frames). Antigravity documents
`permissions.ask` and these namespaces. Ask takes precedence over an allow from
another scope. The read rule asks even for native workspace file reads so
another scope cannot preapprove an outside read. Terminal sandbox bypass is
always rejected, including on accounts that ignore `unsandboxed` rules. The URL
and MCP rules and precedence over allow rules from another scope still need
[release checks](agy-compatibility.md#review-release-checks).
[CLI permissions](https://antigravity.google/docs/permissions/?tab=cli)

On the bounded, cancellable setup path, require an absolute `HOME` with no `.`
or `..` components. Walk from `/` through `HOME` and the existing CLI parent
using directory handles without following symlinks. Check owner, mode, and ACL
at every component under the [local path rules](security.md#local-paths).
Ancestors above `HOME` may belong to root or the bridge user. `HOME`, `.gemini`,
and `antigravity-cli` must belong to the bridge's effective UID. Use the shared
safe-mode predicate, including its primary-group exception (owner, 2026-12-07).
The sticky ancestor exception applies above `HOME` when the next entry is owned
by root or the bridge user, so another user cannot replace it. A process running
with the same UID is outside the threat model.

Exclusively create the review directory with mode `0700`. A pre-existing entry
causes failure. Inside that directory, create a temporary regular file with mode
`0600`, write and sync the exact bytes, and publish it atomically as
`settings.json` without replacing an entry. Reopen without following symlinks
and verify ownership, modes, effective access, a single link on the file,
identity, and exact bytes. Before spawning and before each prompt, retraverse
the full path. Compare identities and permissions with the checked handles and
read back the exact settings bytes. A missing or unsafe path, tampering, a
rejected launch flag, or failure to confirm `default` mode after resume and
model/effort selection stops the operation. An `initialize` that fails with no
JSON-RPC reply (child exit, EOF, or an I/O or decode failure, as a rejected
launch flag produces) stops it the same way, but a JSON-RPC error reply keeps
its own error and the sign-in hint. A session that offers no mode option with a
`default` choice fails the same way. Report `review policy unavailable` in task
status or directly for session creation or lookup. Preserve a cancellation or
timeout that has already won. ACP mode confirmation is independent of
settings-file loading.

The launch owns the profile from creation through child reaping, including after
an abandoned launch, cancellation or bridge shutdown. Clean up failed setup
without a child. After reaping, delete the generated `cache/`, `log/`, and
settings and remove the profile directory. Use descriptor-relative cleanup
within the recorded directory identity, without following links or crossing
mounts. Only remove a directory entry that matches the recorded profile. Leave
private remnants after a failed cleanup or unclean bridge exit. Emit a fixed
`review_profile_cleanup_failed` task event when a task can report it. For
session setup outside a task, return the fixed error
`review profile cleanup failed` if cleanup is the only failure. Other operations
never reuse or scavenge these directories.

### Workspace preflight

Before launching ACP, inspect `.agents` through the held workspace directory and
check it again before every prompt. An absent `.agents` passes. If the bridge
cannot inspect it as a real directory, fail with `review blocked by .agents`.
Open each configuration relative to that directory with no symlink following.
Treat missing files as absent. Require regular files with a 64 KiB read limit
and valid JSON objects with unique keys. An unreadable, linked, oversized or
unrecognized file blocks the review, including if a check times out before it
can determine the file is safe. Use the fixed errors below.

| Path                      | When present                                                                            | Fixed error                                 |
| ------------------------- | --------------------------------------------------------------------------------------- | ------------------------------------------- |
| `.agents/hooks.json`      | Every named entry must explicitly set `enabled: false`.                                 | `review blocked by .agents/hooks.json`      |
| `.agents/mcp_config.json` | Require `mcpServers` as the sole top-level key. Every server must set `disabled: true`. | `review blocked by .agents/mcp_config.json` |
| `.agents/plugins`         | Refuse any entry at this path.                                                          | `review blocked by .agents/plugins`         |

An empty hook map or `mcpServers` map passes. Hook and server names and values
never enter errors or events. Hooks run at session start and during a turn, so
checking only at prompt time would be too late. The bridge still sends an empty
ACP `mcpServers` list. The preflight covers the documented workspace locations
and relies on the workspace remaining stable while ACP runs.
[CLI hooks](https://antigravity.google/docs/hooks/?tab=cli),
[CLI MCP](https://antigravity.google/docs/mcp/?tab=cli),
[CLI settings](https://antigravity.google/docs/settings/?tab=cli)

### Tool activity check

Use one review tool tracker for the ACP child, including setup, prompts,
continuations, and teardown. Check raw permission requests, `tool_call`, and
`tool_call_update` frames before events are shortened or evicted. Merge updates
for the review session by `toolCallId` and ignore unrelated sessions. A tool
call during setup of a new session, before its ID is known, fails review setup.
Grant permissions only during an active prompt. Outside a prompt, answer a
permission request with `cancelled`. A request that arrives after stdin closed
cannot be answered: it fails the review and records no decision. Record grants
or denials only after sending the ACP response. Bind each decision to the call
ID and its observed action. Keep decision and outcome history across
continuations. Use the existing 1024-ID tracking limit, and fail if the bridge
loses information needed to classify a call.

Read a call's `name`, `kind`, `status`, `rawInput`, `args`, `locations`, and
`rawOutput` from `params.update` in `session/update` and from `params.toolCall`
in `session/request_permission`. Compare values as parsed JSON.

Antigravity reports `in_progress` before it asks and again after a denial. A
command that runs reports `completed`, with an `exit_code`, even when it exits
nonzero ([observed](agy-compatibility.md#review-tool-frames)). Only a terminal
status settles a call.

- `pending` and `in_progress` leave the call unresolved and never count as
  execution.
- `completed` requires a matching grant.
- `failed` requires a matching grant, or a matching `reject_once` or `cancelled`
  answer sent before the failure. An unauthorized action can have effects before
  it reports failure, so any other `failed` call without a decision is a
  violation unless one of the two cases below applies.

A call with `name` `read_file` and kind `read` that ends `failed` without a
decision settles as a failed read, whatever its input. A failed read returns no
content and changes nothing. Antigravity fails a relative `Path` this way before
asking.

A call whose first frame is a `tool_call` with status `failed` and that never
asks settles as refused before it started when all of these hold. Otherwise it
is a violation.

1. The frame arrives during an active prompt.
2. Its `name` is `run_command` and its kind `execute`, and earlier in that
   prompt the bridge sent `reject_once` or `cancelled` to such a call.
3. Its `rawOutput` equals the JSON value `{"output": ""}`.

The call settles when that frame arrives, so a continuation may follow. A later
frame or permission request for its ID is a violation when it arrives. After a
denied `run_command`, Antigravity failed the agent's next `run_command` calls
with this single frame and no request. Commands that ran under the normal
profile reported `in_progress` first and ended `completed`. The conditions limit
the exception to that refusal. An action that ran without asking would already
break Antigravity's permission enforcement, a dependency the
[security design](security.md#antigravity-review-limits) names.

Keep the first observed values of each call as check 2 of the [rule](#rule)
defines. A later different value is a conflict even when the update omits
`status`. The title is display text and may change.

- Before a decision, a conflict is not a violation, but the bridge rejects any
  later permission request for the call.
- After a grant, a conflict is a violation, because the action may no longer be
  the one approved.
- After a denial, a conflict is harmless, and the call must still end `failed`.
  A read through a symbolic link reported the resolved target while asking and
  the link path before and after.

An omitted status leaves the call's state intact. An unrecognized status makes
the call unclassifiable. The programmatic `name` and input shape identify a
tool, and its ACP `kind` must also match. Once setup confirms `default`, a
reported mode change away from it fails immediately, whether it arrives as a
mode update, as a config update for the confirmed mode option, or for any option
in the `mode` category.
[ACP tool calls](https://agentclientprotocol.com/protocol/v1/tool-calls)

Treat `end_turn` as provisional. Use the same tracker for frames interleaved
with `session/close`, after stdin closes, and for stdout buffered at process
exit. Decode through the existing frame reader until EOF, within the bounded
shutdown path, and reap the child. If EOF cannot be reached in time, a frame is
malformed, or an observed call has not settled with `completed` or `failed`,
fail the review. Send a continuation only if the tracker has settled every
observed call at that prompt boundary. Publish a successful result or start
quota confirmation only after validating the full stream and reaping the ACP
child.

On a violation, record `review_policy_violation` with the bounded tool call ID
when available and the known ACP kind from the call or the frame, or `unknown`
for an unrecognized kind. Use `mode` for a mode change. Omit input, output, and
title. Latch the first violation, terminate and reap the child, and report
`status: failed` and `stop_reason: review_policy_violation`. Skip quota
confirmation and every remaining continuation. Preserve a cancellation or
timeout that has already won; otherwise a violation latched during task setup
also ends the task with this status and stop reason, whatever setup error
followed. Tool observations detect reported policy violations, including after
an action took effect. ACP may omit activity altogether.

## Rule

The bridge answers a review turn's permission request with its `allow_once`
option, and records `permission_resolved` with outcome `allowed` and reason
`review_read`, only when all of these hold. Reject other requests with
`reject_once` or `cancelled` and reason `review_turn`.

1. The request passes the same tool checks as a request in review mode: the tool
   call is known, none of its updates was lost or too large, it does not ask to
   bypass the terminal sandbox, and its options contain exactly one `allow_once`
   and one `reject_once`.
2. The tool call has no conflict. In its bounded cache entry for each tool call
   ID, the bridge keeps the first value it saw for `name`, `kind`, `rawInput`,
   `args`, and `locations` across all updates and permission requests, including
   rejected requests. A later different value is a conflict until the ACP child
   is reaped. An evicted ID counts as lost under check 1.
3. The call is the verified native file read: `name` `read_file`, `kind` `read`,
   and a `rawInput` JSON object with a string `Path`, optional `StartLine`,
   `EndLine`, and `ByteOffset` as JSON integers from 0 to 2^63 - 1, and no other
   keys. The first observed values apply when a later update omits them.
4. `args` is absent or equal to `rawInput`. `locations` is absent or a list of
   at most 16 objects, each with a string `path`.
5. `rawInput.Path` and every `locations[].path` pass the path check. Line and
   offset fields are not paths.
6. The turn is not cancelled and its deadline has not passed when the answer is
   sent; otherwise the request is cancelled, as for any request.

Captures with `gemini-4-hydrogen`, `gemini-4-neon`, and `gemini-4-carbon`
verified this identity. The first two were offered no native search, listing, or
find tool ([observed](agy-compatibility.md#review-tool-frames)). Any such tool
stays rejected until a live check records its name, kind, input shape, and
search roots, and this design adds a rule for it.

### Path check

- The raw string is absolute, has at most 4096 bytes, and has no `.`, `..`, or
  empty segment between `/` separators, checked on the string before anything is
  parsed or resolved. A request that fails here never loads the roots.
- The paths are resolved with symbolic links followed through the bridge's
  shared resolver, which runs one blocking job per distinct path, holds at most
  1024 jobs, and gives the request 1 second within the turn deadline. A path
  that does not resolve in time fails.
- The resolved path lies inside one of the allowed roots, compared by whole path
  components after both are resolved, so `/src/app-2` is not inside `/src/app`.

### Allowed roots

The canonical workspace is always a root. A read wholly within it needs no Git
metadata. Load additional roots on the first request with a resolved path
outside the workspace that passes the tool and path checks. Reuse them for the
review task, including follow-up prompts. Loading uses one shared resolver job
with at most 2 seconds within the turn deadline. The request waits for the load,
and a timeout leaves no additional roots. Cancellation ends the check.

A link file is opened with `O_NOFOLLOW` and `O_NONBLOCK`, must be a regular file
of at most 4 KiB by `fstat`, and its value is its content with one trailing `\n`
or `\r\n` removed. A relative path in it is resolved against the folder named
below. A folder that must be real is checked with `lstat` and must be a
directory, not a symbolic link.

The following checks affect only additional roots.

1. `HOME` must be set, absolute, and resolvable to load additional roots.
2. Resolve the workspace `W` and inspect only its own `.git`. A missing or
   symlinked `W/.git` leaves the workspace as the sole root. This includes a
   workspace inside a repository or dotfiles repository that lacks its own
   `.git`.
3. When `W/.git` is a directory, use it as the common directory `C`. When it is
   a link file of the form `gitdir: <path>`, resolve the path against `W` to
   find the worktree's Git directory `G`. Resolve `G/commondir` against `G` to
   find `C`. Require `G` to be `C/worktrees/<name>` and `G/gitdir` to resolve
   against `G` to `W/.git`.
4. Require a real `C/worktrees` directory. Stop at the 65th entry and discard
   all additional roots. Each entry `E = C/worktrees/<name>` must be a real
   directory with `<name>` as one normal path component.
5. For each entry `E`, require `E/commondir` to resolve against `E` to `C` and
   `E/gitdir` to name `R/.git`. Open `R/.git` as a link file and require its
   `gitdir:` path to resolve against `R` to `E`. Skip a removed worktree.
6. Add each verified `R` except `W`, `/`, `$HOME`, or an ancestor of `$HOME`.

The bridge discovers only linked worktrees as additional roots. A bare `.git`
folder and a main worktree's Git directory look alike without reading Git
configuration. A main worktree outside `W` and worktrees linked through
`core.worktree` are therefore outside the detected roots.

## Prompts

Begin the prompt with this notice, followed by a blank line and the brief.

> This is a read-only review turn. Read named files with the native file read
> tool, in the workspace and in verified linked worktrees. Use resolved absolute
> paths with no symbolic link components. Directory reads fail. The bridge
> rejects commands, searches, and every other request. Base your answer on the
> files you can read.

Begin a follow-up with `The review policy rejected the previous request.` and
repeat the notice.

## What the screen and status show

`status`, `send --wait`, and the bridge screen show allowed reads with reason
`review_read`. The screen labels them `review read`. These grants do not count
as rejections for follow-up prompts. A policy violation makes the result an
incomplete review even if ACP later sends `end_turn`.

## Limits

- The resolved path can change before Antigravity opens it. The path check
  cannot prevent a same-user process replacing a file with a symbolic link after
  approval. The [security design](security.md#antigravity-review-limits) defines
  the review policy's boundary.
- A blocking job stuck on a hung mount keeps its thread after its time runs out.
  The shared resolver's job limit bounds how many such threads exist.
- Resolution on a case-insensitive file system returns the stored case for both
  the candidate and root.
- A read through a symbolic link, even inside the workspace, reports the
  resolved target in its permission request and the link path in its first
  frame, so the bridge rejects it as a conflict. The notice asks for resolved
  paths. A missing file fails the path check, so the model sees a denial.

## Tests

A fake `agy` sends read requests against temporary repositories with linked
worktrees. Tests cover an allowed sibling worktree read from both a main and a
linked workspace, a read with `StartLine` and `EndLine`, and a rejection for:
another name or kind, a kind changed by an update, another `rawInput` key, a
non-string `Path`, a negative, fractional, or oversized line or offset, `args`
that differ from `rawInput`, a `rawInput` or `locations` change after a rejected
request, a URL or query string, `..`, `.`, or `//`, a symbolic link out of the
root, a `/` or `$HOME` root, a workspace that is a subfolder or has no `.git`, a
removed worktree, a `gitdir` entry pointing to another repository, a symbolic
link at `C/worktrees` or an entry, a main worktree, more than 64 entries, a link
file over 4 KiB or not a regular file, a slow load, cancel, and deadline.
Relative link files from `git worktree add --relative-paths` are allowed. Cover
a native workspace read without Git metadata and a permission request for an
outside read that has no linked root.

Use fake ACP sessions and temporary homes to cover profile setup and cleanup,
refusal of a writable ancestor above an otherwise private `HOME`, tampered
settings, enabled workspace extensions, and the normal launch arguments. Use
fake owner IDs for safe root-owned ancestors and the sticky exception.

Replay the [observed frame sequences](agy-compatibility.md#review-tool-frames)
with their recorded names and input shapes. Each of these reviews succeeds:

- a granted read whose `in_progress` precedes its permission request and that
  ends `completed`, and a denied read of a missing file that ends `failed`;
- a denied read, `write_file`, and `run_command`, and a read answered
  `cancelled`, each reporting `in_progress` after the answer and then `failed`;
- a relative-path read whose location changes and that ends `failed` unasked;
- after a denied `run_command`, two lone `failed` `run_command` frames with
  `{"output": ""}`, then a continuation;
- an outside read of `/etc/hosts` and a read through a workspace symlink, whose
  requests carry the resolved path, are rejected as conflicts, and end `failed`.

Report a violation for that lone frame without a denial earlier in its prompt,
after a denial of another tool, with absent or other `rawOutput`, after an
earlier status, or followed by another frame or request, also after the
continuation starts. Also report one for `completed` without a grant, including
the recorded executed `false` command, `run_command` reporting `in_progress`
then `failed` without a decision, a value change after a grant, and an
unresolved call at shutdown, including a denied call that never reports
`failed`.

Send an unauthorized tool update after `end_turn`, once during `session/close`
and once after it, with the frame split across buffered and unread stdout. A
quota candidate must cause no lookup in either case. Confirm that a valid read
completing during the drain can still yield `completed`, and that cancellation
still reaps the child. See the
[release checks](agy-compatibility.md#review-release-checks) for the live cases.
