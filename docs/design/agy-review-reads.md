# Review worktree reads

A review turn rejects Antigravity permission requests except for the reads
specified here ([Antigravity design](antigravity.md)). Antigravity asks
permission to read a file outside the session workspace, so a reviewer could not
read a sibling Git worktree of the same repository, such as
`/src/app-worktrees/feat/x` beside `/src/app`, and the turn ended empty. The
owner allowed those reads only (owner, 2026-12-03). This document owns the rule;
the Antigravity design owns review turns.

## Approaches

- Allow reads of the repository's own worktrees, chosen. Reviews read the
  changed tree directly, and nothing else becomes readable.
- Allow every read request, rejected: a review turn could then read any file the
  user can, including credentials.
- Keep rejecting and ask callers to copy inputs into the workspace, rejected: it
  works but every caller has to do it, and a forgotten copy ends the turn empty.

The bridge finds the worktrees by reading Git's own link files, not by running
`git`. Running `git` would load repository configuration, needs one process per
candidate to confirm it, and leaves the answer to output that has to be parsed
and bounded; the link files are small and can be checked in both directions.

## Rule

The bridge answers a review turn's permission request with its `allow_once`
option, and records `permission_resolved` with outcome `allowed` and reason
`review_read`, only when all of these hold. Any other request is rejected with
reason `review_turn`, as before.

1. The request passes the same tool checks as a request in review mode: the tool
   call is known, none of its updates was lost or too large, it does not ask to
   bypass the terminal sandbox, and its options contain exactly one `allow_once`
   and one `reject_once`.
2. The tool call has no conflict. In its cache entry for each tool call ID,
   within the cache's existing bounds, the bridge keeps the first value it saw
   for `kind`, `rawInput`, `args`, and `locations`, across all updates and
   permission requests, including requests it rejected. A later different value
   is a conflict for the rest of the turn, and an ID that was evicted or lost
   counts as lost under check 1.
3. `kind` is `read`. An update that omits `kind` is fine; one that gives another
   kind is a conflict.
4. `rawInput` is a JSON object, at most 8 levels deep with at most 256 values,
   and `args` is absent or equal to it. Its string values, not its keys, number
   1 to 16. `locations` is absent or a list of at most 16 objects, each with a
   string `path`.
5. Every string value in `rawInput` and every `locations[].path` passes the path
   check below. A string that is not an absolute path fails, so a URL or a
   search query is never allowed.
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

The roots are loaded on the first request that passes checks 1 to 4 and the raw
path check in a review task, and reused for the follow-up prompts of that task.
Loading is one blocking job per task, counted in the shared resolver's 1024
jobs, with 2 seconds, capped by the turn deadline and dropped on cancel; until
it ends the request waits, and a load that does not end in time leaves the task
with no roots.

A link file is opened with `O_NOFOLLOW` and `O_NONBLOCK`, must be a regular file
of at most 4 KiB by `fstat`, and its value is its content with one trailing `\n`
or `\r\n` removed. A relative path in it is resolved against the folder named
below. A folder that must be real is checked with `lstat` and must be a
directory, not a symbolic link.

1. `HOME` must be set, absolute, and resolvable; without it there are no roots.
2. The workspace `W`, resolved, must hold `.git` itself, so a workspace inside a
   repository's subfolder, or inside a dotfiles repository at `$HOME`, has no
   roots. `W/.git` must not be a symbolic link.
3. The common directory `C`, resolved: when `W/.git` is a directory, `C` is it.
   When it is a link file of the form `gitdir: <path>`, the path, resolved
   against `W`, is the worktree's Git directory `G`; `C` is the link file
   `G/commondir` resolved against `G`, `G` must be `C/worktrees/<name>`, and the
   link file `G/gitdir`, resolved against `G`, must resolve to `W/.git`.
4. `C/worktrees` must be real and hold at most 64 entries; reading stops at the
   65th, and the task then has no roots. Each entry `E = C/worktrees/<name>`
   must have `<name>` as one normal path component and be real.
5. For an entry `E`, the link file `E/commondir`, resolved against `E`, must
   resolve to `C`, and the link file `E/gitdir`, resolved against `E`, names
   `R/.git`. `R/.git` must be a link file, not a symbolic link, whose `gitdir:`
   path, resolved against `R`, resolves to `E`. Then `R` is a root. An entry
   whose folder was removed fails to resolve and is skipped.
6. A root that is `W`, that is `/`, that is `$HOME`, or that contains `$HOME` is
   skipped; `W` already follows Antigravity's own rules.

Only linked worktrees become roots. The main worktree is not one, because a
repository stored as a bare `.git` folder looks the same as a main worktree
without reading Git configuration; a review run from a linked worktree therefore
cannot read the main one. Worktrees that Git links some other way, such as
through `core.worktree`, are not found either, and their reads are rejected.

## Prompts

The review notice and the follow-up prompt in the
[Antigravity design](antigravity.md) say that reads and searches under the
workspace and file reads under the repository's other worktrees are allowed.
They tell the agent to avoid other reads or searches, commands, and file
changes. The bridge rejects requests for those actions.

## What the screen and status show

`status`, `send --wait`, and the bridge screen show the event as allowed with
reason `review_read`; the screen labels it `worktree read`. A read that is
allowed does not count as a rejection for the follow-up prompts.

## Limits

- The resolved path can change before Antigravity opens it. A same-user process
  can replace the file with a symbolic link, and a review action allowed by
  saved rules can also write without asking the bridge. The path check cannot
  detect changes after approval. Enforcement is a separate decision after
  [live checks](security.md#antigravity-review-limits).
- A blocking job stuck on a hung mount keeps its thread after its time runs out;
  the shared resolver's job limit bounds how many such threads exist.
- Case-insensitive file systems are handled by resolving both sides, which
  returns the stored case.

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
link files from `git worktree add --relative-paths` are allowed. A non-review
turn is unchanged. A live check before the release confirms the shape of a real
Antigravity 1.5.22 read request outside the workspace.
