# Review permissions and worktree reads

Review turns use bridge-owned permissions and allow native workspace reads and
searches plus verified file reads from the repository's linked worktrees (owner,
2026-12-03 and 2026-12-18). This document owns the policy. The
[bridge design](antigravity.md#permissions-and-limits) owns turn lifecycle.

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

`toolPermission` was verified in the isolated directory. Antigravity documents
`permissions.ask` and these namespaces. Ask takes precedence over an allow from
another scope. The read rule asks even for native workspace file reads so
another scope cannot preapprove an outside read. Terminal sandbox bypass is
always rejected, including on accounts that ignore `unsandboxed` rules. The
combined file, wildcard behavior in ACP, and native search shape still need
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
model/effort selection stops the operation. Report `review policy unavailable`
in task status or directly for session creation or lookup. Preserve a
cancellation or timeout that has already won. ACP mode confirmation is
independent of settings-file loading.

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
ID and its observed action. Recheck any later contradiction even if the update
omits `status`. Keep decision and outcome history across continuations. Use the
existing 1024-ID tracking limit, and fail if the bridge loses information needed
to classify a call.

- `pending` leaves the action unresolved. A sent `reject_once` or `cancelled`
  decision settles it as denied if there is no evidence it ran.
- `in_progress` and `completed` require a matching grant or a native search that
  passes the workspace search rule below. The search exception applies only to
  calls first seen during a prompt that never asked for permission.
- `failed` requires a matching denial sent before the failure and no reported
  execution, or a valid read or search under the same checks as `completed`. An
  unauthorized action can have effects before reporting failure.

An omitted status leaves the call's state intact. An unrecognized status makes
the call unclassifiable. Use the programmatic tool identity and structured input
to distinguish native reads and searches from extensions. Confirm their
identities and input shapes from live ACP frames. The ACP `kind` and title
describe the action for display. Once setup confirms `default`, a reported mode
change away from it fails immediately.
[ACP tool calls](https://agentclientprotocol.com/protocol/v1/tool-calls)

Treat `end_turn` as provisional. Use the same tracker for frames interleaved
with `session/close`, after stdin closes, and for stdout buffered at process
exit. Decode through the existing frame reader until EOF, within the bounded
shutdown path, and reap the child. If EOF cannot be reached in time, a frame is
malformed, or an observed action is still unresolved, fail the review. An
authorized action observed running must reach `completed` or `failed`. Send a
continuation only if the tracker has settled every observed call at that prompt
boundary. Publish a successful result or start quota confirmation only after
validating the full stream and reaping the ACP child.

On a violation, record `review_policy_violation` with the bounded tool call ID
when available and the known ACP kind, or `unknown` for an unrecognized kind.
Use `mode` for a mode change. Omit input, output, and title. Latch the first
violation, terminate and reap the child, and report `status: failed` and
`stop_reason: review_policy_violation`. Skip quota confirmation and every
remaining continuation. Preserve a cancellation or timeout that has already won.
Tool observations detect reported policy violations, including after an action
took effect. ACP may omit activity altogether.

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
   ID, the bridge keeps the first value it saw for the programmatic tool name,
   `kind`, `rawInput`, `args`, and `locations` across all updates and permission
   requests, including rejected requests. A later different value is a conflict
   until the ACP child is reaped. An evicted ID counts as lost under check 1.
3. The programmatic name and input shape identify a known native file read
   (`kind: read`) or a native workspace search (`kind: search`). The first
   observed values apply when a later update omits them.
4. `rawInput` is a JSON object, at most 8 levels deep with at most 256 values,
   and `args` is absent or equal to it. For file reads, its string values number
   1 to 16. `locations` is absent or a list of at most 16 objects, each with a
   string `path`.
5. For file reads, every string in `rawInput` and every `locations[].path`
   passes the path check. For native searches, validate the known fields for
   that tool and apply the path check to its targets and locations with the
   workspace as the sole root. A query field is text. An omitted search root is
   allowed only for a tool verified to default to the workspace. Reject
   traversal options and tools that can follow symlinks outside the workspace.
6. The turn is not cancelled and its deadline has not passed when the answer is
   sent; otherwise the request is cancelled, as for any request.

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

> This is a read-only review turn. Use only native file reads and searches in
> the workspace and file reads in verified linked worktrees. The bridge rejects
> other permission requests. Base your answer on the files you can read.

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

## Tests

A fake `agy` sends read requests against temporary repositories with linked
worktrees. Tests cover an allowed sibling worktree read from both a main and a
linked workspace, and a rejection for: another kind, a kind changed by an
update, a `rawInput` or `locations` change after a rejected request, a URL or
query string, `..`, `.`, or `//`, a symbolic link out of the root, a `/` or
`$HOME` root, a workspace that is a subfolder or has no `.git`, a removed
worktree, a `gitdir` entry pointing to another repository, a symbolic link at
`C/worktrees` or an entry, a main worktree, more than 64 entries, a link file
over 4 KiB or not a regular file, a slow load, cancel, and deadline. Relative
link files from `git worktree add --relative-paths` are allowed. Cover a native
workspace read without Git metadata, a search with a verified workspace root,
and a permission request for an outside read that has no linked root.

Use fake ACP sessions and temporary homes to cover profile setup and cleanup,
refusal of a writable ancestor above an otherwise private `HOME`, tampered
settings, enabled workspace extensions, and the normal launch arguments. Use
fake owner IDs for safe root-owned ancestors and the sticky exception.

Test a granted read and a denied write followed by `failed`. Reject a write that
reports only `failed` without permission, and an unresolved call at shutdown.
Send an unauthorized tool update after `end_turn`, once during `session/close`
and once after it, with the frame split across buffered and unread stdout. A
quota candidate must cause no lookup in either case. Confirm that a valid read
completing during the drain can still yield `completed`, and that cancellation
still reaps the child. See the
[release checks](agy-compatibility.md#review-release-checks) for the live cases.
