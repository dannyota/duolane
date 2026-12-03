# Review worktree reads

A review turn rejects every Antigravity permission request
([Antigravity design](antigravity.md)). Antigravity asks permission to read a
file outside the session workspace, so a reviewer could not read a sibling Git
worktree of the same repository, such as `/src/app-worktrees/feat/x` beside
`/src/app`, and the turn ended empty. The owner allowed those reads only (owner,
2026-12-03). This document owns the rule; the Antigravity design owns review
turns.

## Approaches

- Allow reads of the repository's own worktrees, chosen. Reviews read the
  changed tree directly, and nothing else becomes readable.
- Allow every read request, rejected: a review turn could then read any file the
  user can, including credentials.
- Keep rejecting and ask callers to copy inputs into the workspace, rejected: it
  works but every caller has to do it, and a forgotten copy ends the turn empty.

## Rule

The bridge answers a review turn's permission request with its `allow_once`
option, and records `permission_resolved` with outcome `allowed` and reason
`review_read`, only when all of these hold. Any other request is rejected with
reason `review_turn`, as before.

1. The request passes the same tool checks as a request in review mode: the tool
   call is known and consistent across its updates, none of its updates was lost
   or too large, it does not ask to bypass the terminal sandbox, and its options
   contain exactly one `allow_once` and one `reject_once`.
2. `toolCall.kind` is `read`, in the request and in every update of that tool
   call.
3. `toolCall.rawInput` is a JSON object, `args` is absent or equal to it, and it
   holds 1 to 16 strings at any depth and nothing but strings, numbers,
   booleans, and null besides. `toolCall.locations` has 1 to 16 entries.
4. Every string in `rawInput` and every `locations[].path` is a path that passes
   the path check below. A string that is not an absolute path fails, so a URL
   or a search query is never allowed.
5. The turn is not cancelled and its deadline has not passed when the answer is
   sent; otherwise the request is cancelled, as for any request.

### Path check

- The path is absolute, has at most 4096 bytes, and has no `.` or `..` component
  and no empty component, checked before anything is resolved.
- The path is resolved with symbolic links followed, on a blocking thread, with
  1 second for all paths of the request and within the turn deadline. A path
  that does not resolve, or that takes longer, fails.
- The resolved path lies inside one of the allowed roots, compared by whole path
  components after both are resolved, so `/src/app-2` is not inside `/src/app`.

### Allowed roots

The roots are loaded on the first request that passes checks 1 to 3 in a review
task, and reused for the follow-up prompts of that task.

- The bridge resolves `git` once at start from the absolute entries of the
  `PATH` it was started with; without one, no read is ever allowed.
- It runs
  `git --no-pager --no-optional-locks -c core.fsmonitor=false -c core.hooksPath=/dev/null worktree list --porcelain -z`
  in the workspace, with an environment of only `PATH`, `HOME`,
  `GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=/dev/null`, and
  `GIT_TERMINAL_PROMPT=0`, standard input and error closed, its own process
  group, and 5 seconds. Standard output must end within 256 KiB. The group is
  killed and reaped at the deadline, on the cap, when the task is cancelled, and
  when the bridge stops. A failure, a non-zero exit, or output that does not
  parse leaves the task with no roots.
- From the NUL-separated stanzas, an entry marked `bare` or `prunable` is
  skipped. Each other `worktree` path is resolved; a root that is `/`, that is
  `$HOME`, or that contains `$HOME` is skipped. A root is kept only when its
  `.git` is not a symbolic link and points to the same Git common directory as
  the workspace, as `git rev-parse --git-common-dir` reports in each, run the
  same way.
- The workspace itself stays readable as Antigravity already allows; it needs no
  root.

## What the screen and status show

`status`, `send --wait`, and the bridge screen show the event as allowed with
reason `review_read`; the screen labels it `worktree read`. A read that is
allowed does not count as a rejection for the
[follow-up prompts](antigravity.md).

## Limits

- A check passes before Antigravity opens the file. A file swapped for a
  symbolic link after the check is not detected; the threat model accepts this,
  because only the same user can change the worktree and a review turn cannot
  write.
- Case-insensitive file systems are handled by resolving both sides, which
  returns the stored case.

## Tests

A fake `agy` sends read requests and a fake `git` prints porcelain output. Tests
cover an allowed sibling worktree read, each rejected case above (other kind,
URL or query string, `..`, symbolic link out of the root, `/` or `$HOME` root,
`bare` and `prunable` entries, a `.git` that points to another repository, a
`git` failure or timeout, conflicting updates, cancel and deadline), and that a
non-review turn is unchanged. A live check before the release confirms the shape
of a real Antigravity 1.5.22 read request outside the workspace.
