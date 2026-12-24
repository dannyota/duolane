# Shared Claude session data

Named Claude profiles share Claude Code session data with `~/.claude`
automatically on every named launch by directory link, with no confirmation
prompt. [ADR 0007](../adr/0007-share-session-data.md) records the decision and
accepted risks. [Shared configuration](shared-claude-config.md) owns user
configuration, [Claude accounts](claude-accounts.md) owns selection and launch
restrictions, the
[usage command](claude-usage-command.md#project-folder-cleanup) owns fallback
usage probe cleanup, and [security](security.md#credentials) owns what stays
private.

## Shared items

Prepare these five items before each named launch, including a switch-in-place
replacement. Path terms shared with
[shared configuration](shared-claude-config.md#checked-paths-and-migration) and
the [usage command](claude-usage-command.md#project-folder-cleanup):

- `<canonical-home>`: the checked canonical `HOME` path (aliases resolved
  through checked traversal).
- `<raw-checked-home>`: the checked but not canonicalized `HOME` path (checked
  without replacing aliases in `HOME`).
- `<resolved-default>`: the checked canonical directory that `~/.claude`
  resolves to (following an owner-owned `~/.claude` symlink when present).

Build every new link target the same way as
[shared configuration](shared-claude-config.md#checked-paths-and-migration):
`<profile>/<item>` points to `<canonical-home>/.claude/<item>`, retaining the
`.claude` component even when `~/.claude` is an owner-owned symlink.

| Directory under `~/.claude/` | Method         | Reason                                                                                   |
| ---------------------------- | -------------- | ---------------------------------------------------------------------------------------- |
| `projects/`                  | Link directory | Transcripts, subagent transcripts, tool results, MCP task state, and project auto memory |
| `file-history/`              | Link directory | Pre-edit snapshots per session, required for `/rewind` checkpoint restore                |
| `plans/`                     | Link directory | Plan-mode files a session refers to                                                      |
| `tasks/`                     | Link directory | Task lists written by the task tools                                                     |
| `paste-cache/`               | Link directory | Large pastes referenced by prompts                                                       |

First-party Claude Code documentation defines these directories and session
scoping:
[directory reference](https://code.claude.com/docs/en/claude-directory),
[sessions guide](https://code.claude.com/docs/en/sessions), and
[checkpointing guide](https://code.claude.com/docs/en/checkpointing).

Do not share:

- `history.jsonl`: Claude Code 2.1.337 binary inspection found the refusal
  message "history.jsonl is a symlink or not a regular file, which the storage
  interface never reads or writes through". Prompt recall stays per profile as a
  known limit.
- `sessions/`: per-running-session registry with `.key` files, removed on exit
  (first-party directory reference).
- `shell-snapshots/`, `session-env/`, `debug/`, `backups/`, and legacy `todos/`
  (first-party directory reference).
- Credentials, `.claude.json` account state, and everything
  [shared configuration](shared-claude-config.md) owns.

Unlike [shared configuration](shared-claude-config.md#shared-items), which never
creates user-authored sources under `~/.claude`, session-data preparation
creates missing `~/.claude` (when absent, never through a dangling symlink) and
any missing `~/.claude/<item>` as real owner-only directories (mode `0700`)
before creating the profile link. These five paths are runtime directories that
Claude Code creates on demand. Skipping a missing target would let Claude Code
create a real directory inside the profile during the session, splitting session
data and breaking `/rewind` or `--resume` after a switch, while a dangling
symlink fails `mkdir` with `EEXIST`. Existing `~/.claude` and `~/.claude/<item>`
directories keep their current modes when they pass the path checks below. Valid
session-data links are never unlinked as stale if a target is later removed; the
next named launch recreates the missing target (`0700`).

## Scope

- `default`: do nothing. Startup creates no directories, creates no links, and
  runs no migration.
- Explicit `CLAUDE_CONFIG_DIR`: bypass account selection, shared configuration,
  and session-data preparation, as before.
- Named launch (`duolane claude` and manual `duolane accounts switch`): run
  Phase 1 read-only validation under the exclusive profile lock before any
  interactive [shared configuration](shared-claude-config.md) migration prompt,
  then run session-data preparation (Phase 1 recheck and Phase 2) after shared
  configuration succeeds and before starting Claude Code.
- [Switch in place](switch-in-place.md#switch-order) replacement: runs the same
  preparation with no confirmation prompt. Step 1 runs Phase 1 read-only
  validation while the current child still runs and changes nothing. Step 3 runs
  preparation under the retained exclusive profile lock after the old child
  exits and is reaped.
- `duolane accounts remove`: removes the profile with recursive `O_NOFOLLOW`
  traversal that unlinks symlinks at every depth without following their
  targets, including the five session-data links and any legacy
  `<profile>/projects/<project>` links in an unmigrated profile, and deletes
  profile-local metadata and collision backups. Shared session data under
  `~/.claude` stays intact: removal refuses before logout when the resolved
  `~/.claude` lies inside the profile.

## Path safety and bounds

Reuse the checked-path rules of
[shared configuration](shared-claude-config.md#checked-paths-and-migration) and
the account store:

- Resolve `<home>` and `<duolane config>` through checked traversal (root-owned
  ancestors, sticky-directory exception, safe owner-owned or root-owned aliases,
  bounded symlink chain).
- Profile roots must be real `0700` owner-only directories, never symlinks, with
  no unsafe ACLs.
- `<profile>/.duolane-config` and `<profile>/.duolane-config/backups`, when
  present, must be real `0700` owner-only directories opened with `O_NOFOLLOW`
  and no unsafe ACLs.
- `~/.claude` may be a checked real directory or an owner-owned symlink to an
  existing checked real directory, rejecting dangling symlinks and cycles.
- Each `~/.claude/<item>` source must be a real directory opened with
  `O_NOFOLLOW`, never a symlink, owned by the current user, with a
  [safe mode](security.md#local-paths) and no unsafe ACLs.
- Every directory and regular file inspected or moved inside `<profile>/<item>`
  or `~/.claude/<item>` is opened with `O_NOFOLLOW` through checked directory
  handles, owned by the current user, with a safe mode and no unsafe ACLs.
  Owner-owned session regular files do not require `st_nlink == 1`. Entries
  inside `<profile>/.duolane-projects` must be checked private regular files
  (`O_NOFOLLOW`, owner-owned, `st_nlink == 1`, safe mode, no unsafe ACLs).
- Symlinks are rejected everywhere inside `<profile>/<item>`,
  `~/.claude/<item>`, and `<profile>/.duolane-projects`, with two exact
  exceptions:
  1. `<profile>/<item>` itself when it is an owner-owned symlink whose literal
     target exactly equals `<canonical-home>/.claude/<item>`.
  2. A legacy per-project symlink at depth 1 inside a real `<profile>/projects/`
     that is owned by the current user and whose literal target exactly equals
     `<raw-checked-home>/.claude/projects/<name>`,
     `<canonical-home>/.claude/projects/<name>`, or
     `<resolved-default>/projects/<name>` for the same single-component entry
     `<name>`.
- Any other symlink, unexpected file type (such as a regular file at
  `<profile>/<item>`, a FIFO, a socket, or a device), wrong owner, unsafe mode,
  unsafe ACL, or bound violation refuses the launch with a clear message and
  changes nothing. Every printed path in refusals, collision warnings, and
  type-mismatch warnings passes through the
  [terminal-safe filter](security.md#terminal-output), and never includes file
  contents.
- Bounds follow [security limits](security.md#limits): directory depth of 16
  within a migrated item, 50,000 total entries per launch across the five items
  and `.duolane-projects`, and 256 MiB per migrated regular file. Streaming byte
  comparison and cross-filesystem copies use a fixed 64 KiB buffer.
- Atomic no-replace rename (`NOREPLACE`) is required, supported on macOS and
  Linux builds.
- Refuse when `~/.claude` is the same directory as `<profile>` (equal
  `(dev, ino)`), or when any `~/.claude/<item>` is the same directory as a real
  `<profile>/<item>`. Check the `~/.claude` pair in Phase 1 and again as soon as
  Phase 2 opens `~/.claude`, before it creates any item; check the item pairs in
  Phase 1 and again after Phase 2 (a refusal there can leave empty item
  directories that Phase 2 creates anyway). Migration never merges a directory
  into itself: every source and target directory pair is checked for distinct
  `(dev, ino)` before entries move. Otherwise an owner symlink such as
  `~/.claude -> <profile>` makes every file collide with itself and the
  identical-content dedup would delete the only copy.
- Refuse when the resolved `~/.claude` equals or lies inside the duolane account
  store (`<duolane config>/claude-accounts/`, which holds every profile), or
  when `<profile>` lies inside a `~/.claude/<item>`. Otherwise a link such as
  `~/.claude -> <profile>/projects` makes migration move a directory into its
  own subtree, and `~/.claude -> <other profile>` puts the shared data where
  `duolane accounts remove` deletes it. Compare canonical paths from the checked
  traversal, confirm each path still names the open directory's `(dev, ino)`,
  and never open ancestor directories, which may grant search but not read
  permission. Check `~/.claude` in Phase 1 and as soon as Phase 2 opens it, and
  the items in Phase 1 and after Phase 2.

## Migration

Migration runs under the exclusive profile lock before the child starts, is
idempotent across retries and crashes, and never loses data. From the moment
Phase 2 opens `~/.claude` until Step 5 ends, migration also holds an exclusive
lock on `<duolane config>/claude-accounts/.session-migration.lock`, taken like
the [profile locks](claude-accounts.md) on a regular file opened for writing (so
it also works where `flock` is emulated with POSIX locks, as on Linux NFS) and
never inherited by the child. Launches of profiles in one account store
therefore never migrate at the same time; two account stores (through
`DUOLANE_CONFIG_DIR`) sharing one `~/.claude` are not serialized. It waits up to
30 seconds for the lock and then refuses the launch. Claude Code does not take
this lock, so concurrent writes by active Claude Code sessions must still be
handled safely. Close any Claude Code session using the target profile before
migration.

1. **Phase 1 (validate, read-only).** Validate `<profile>`, `<home>`,
   `<profile>/.duolane-config` and `<profile>/.duolane-config/backups` (when
   present), `~/.claude` (if present), all five `~/.claude/<item>` directories
   (if present), all five `<profile>/<item>` entries (recursively validating any
   real directory and any colliding path under `~/.claude/<item>`), and
   `<profile>/.duolane-projects` (if present). Enforce every path rule and bound
   above. If any check fails, stop and change nothing.
2. **Phase 2 (ensure targets).** Create missing `~/.claude` under `<home>` and
   each missing `~/.claude/<item>` under `~/.claude` with `mkdirat` mode `0700`.
   On `EEXIST`, open with `O_NOFOLLOW | O_DIRECTORY` and validate (owner,
   [safe mode](security.md#local-paths), no unsafe ACLs); never delete a path
   that failed validation. For a directory this call created, open with
   `O_NOFOLLOW | O_DIRECTORY`, `fchmod` to `0700`, and validate. Record
   `(dev, ino)` for `<profile>`, `~/.claude`, and each `~/.claude/<item>`.
3. **Install or migrate each item in fixed order.**
   - **Already the expected link:** verify the target `(dev, ino)` still matches
     and keep the link.
   - **Absent in profile:** create `<profile>/<item>` ->
     `<canonical-home>/.claude/<item>` with `symlinkat` and verify both target
     `(dev, ino)` and the created link.
   - **Real directory in profile:** process entries in sorted order:
     - _Legacy per-project symlink at depth 1 in `<profile>/projects/`_: recheck
       owner and accepted literal target, then unlink only the symlink
       (`unlinkat`).
     - _Regular file, target name absent in `~/.claude`_: first open the profile
       file through an `O_NOFOLLOW` descriptor while it is still inside the
       `0700` profile and tighten it to `0600` (keeping an owner execute bit if
       set), then try atomic no-replace rename (`NOREPLACE`). Nothing is ever
       readable by others during the walk or after a crash. On `EEXIST`, inspect
       the existing `~/.claude` entry with `O_NOFOLLOW`, apply Phase 1 checks,
       and dispatch by its actual type below. On `EXDEV` (different
       filesystems), open the profile file with `O_NOFOLLOW`, record
       `(dev, ino, size, mtime)` before reading, stream-copy in 64 KiB chunks
       into a new `O_CREAT | O_EXCL | O_NOFOLLOW` temporary file
       `.duolane-migrate-<uuid>` in the target directory (mode `0600`, keeping
       an owner execute bit if set), verify `(dev, ino, size, mtime)` on the
       open source with `fstat` after reading, `fsync` the temporary file, and
       publish with `NOREPLACE` rename. On any read mismatch or pre-publish
       error, unlink the temporary file, stop the migration, and refuse the
       launch, leaving the profile file intact (a retry resumes idempotently).
       On `EEXIST` at publish, unlink the temporary file, inspect the existing
       `~/.claude` entry with `O_NOFOLLOW`, apply Phase 1 checks, and dispatch
       by its actual type below. Do not unlink the source file yet; record its
       `(name, dev, ino, size, mtime)` for this directory's post-`fsync` unlink
       pass below.
     - _Regular file colliding with a regular file in `~/.claude`_: open both
       with `O_NOFOLLOW`, record the profile file's `(dev, ino, size, mtime)`
       before reading, compare sizes and stream-compare bytes in 64 KiB chunks,
       and verify the profile file's `(dev, ino, size, mtime)` with `fstat`
       after reading; on mismatch, stop the migration and refuse the launch,
       leaving the profile file intact (a retry resumes idempotently). If
       identical, keep the `~/.claude` file, re-verify `(dev, ino, size, mtime)`
       with `fstatat(..., AT_SYMLINK_NOFOLLOW)` right before `unlinkat`; on
       mismatch, stop the migration and refuse the launch, leaving the profile
       file intact (a retry resumes idempotently); otherwise unlink the profile
       duplicate. If different, keep the `~/.claude` file, tighten the profile
       file through an `O_NOFOLLOW` descriptor to `0600` (keeping any owner
       execute bit) while still inside the `0700` profile, lazily create
       `<profile>/.duolane-config` and `<profile>/.duolane-config/backups` if
       missing (each with `mkdirat` `0700`, `O_NOFOLLOW | O_DIRECTORY` open, and
       `0700` owner-only validation; on `EEXIST` validate without deleting on
       failure) and a unique `0700` backup run directory
       `session-migration-<uuid>`, move the profile file with `NOREPLACE` rename
       to `<item>/<relpath>` inside it, and warn on stderr naming only filtered
       paths (never file contents).
     - _Real directory, target name absent in `~/.claude`_: first walk the
       profile subtree through `O_NOFOLLOW` descriptors while it is still inside
       the `0700` profile and tighten every directory to `0700` and every
       regular file to `0600` (keeping any owner execute bit), then try
       `NOREPLACE` rename. On `EEXIST`, inspect the existing `~/.claude` entry
       with `O_NOFOLLOW`, apply Phase 1 checks, and dispatch by its actual type.
       On `EXDEV`, create the target directory with `mkdirat` `0700` (handling
       `EEXIST` by inspecting with `O_NOFOLLOW`, applying Phase 1 checks, and
       dispatching by actual type), migrate its children recursively, and remove
       the emptied profile directory with `unlinkat(..., REMOVEDIR)`.
     - _Real directory colliding with a real directory in `~/.claude`_: merge
       recursively, then remove the emptied profile directory with `REMOVEDIR`.
     - _Type mismatch collision (file versus directory in either direction)_:
       keep the `~/.claude` entry untouched, tighten the profile file (`0600`
       keeping any owner execute bit) or whole directory tree (`0700` for
       directories, `0600` keeping any owner execute bit for regular files)
       through `O_NOFOLLOW` descriptors while still inside the `0700` profile,
       move the profile entry with `NOREPLACE` rename into
       `<profile>/.duolane-config/backups/` under
       `session-migration-<uuid>/<item>/<relpath>`, and warn on stderr naming
       only filtered paths.
     - _Per-directory `EXDEV` finish_: after publishing all `EXDEV` files in a
       directory, `fsync` that target directory once; only then re-verify
       `(dev, ino, size, mtime)` with `fstatat(..., AT_SYMLINK_NOFOLLOW)` and
       `unlinkat` each published source file (on any mismatch, stop the
       migration and refuse the launch, leaving the profile file intact; a retry
       resumes idempotently), followed by one `fsync` of the source directory.
     - Once `<profile>/<item>` is empty, remove it with `REMOVEDIR`, create the
       symlink `<profile>/<item>` -> `<canonical-home>/.claude/<item>`, and
       verify target `(dev, ino)` and the created link.
4. **Remove leftover temporaries (within Step 3).** Before migrating entries
   into a target directory, unlink owner-owned regular files in it whose names
   are exactly `.duolane-migrate-<uuid>` with a lowercase hyphenated UUID. Under
   the `~/.claude` lock they can only be unpublished copies from an interrupted
   `EXDEV` move; their sources are still in the profile. Symlinks, directories,
   and other entries with such a name stay, and an entry already gone counts as
   removed. The scan reads at most 50,000 entries of the target directory and
   leaves the rest.
5. **Remove obsolete `.duolane-projects`.** After all five items are linked, if
   `<profile>/.duolane-projects` exists, recheck it, unlink each verified
   regular file inside it with `O_NOFOLLOW`, and remove the empty directory with
   `REMOVEDIR`.
6. **Directory durability.** `fsync` the parent directory right after creating
   any directory that will receive data (an `EXDEV` target directory,
   `<profile>/.duolane-config`, and every backup directory) before moving data
   under it or unlinking a source. `fsync` each `EXDEV` temporary file before
   publish, follow the per-directory `EXDEV` target-`fsync`-before-unlink order
   above, and `fsync` every other touched source, target, backup, and profile
   directory once per directory after finishing updates in that directory,
   rather than per entry.

If a crash or error interrupts Phase 2 after moving some entries, after an
`EXDEV` publish before source unlink, or after removing an empty item before
`symlinkat`, the next launch retries idempotently: moved entries remain in
`~/.claude`, identical `EXDEV` duplicates are dropped without spurious backups,
and absent items receive their links.

## Required tests

Use hermetic temporary directories and a fake `claude` binary, never touching
the real `~/.claude`. Bound tests may inject reduced limits so they stay fast,
while one test asserts the production constants (depth `16`, `50,000` entries,
`256 MiB`). Write one focused test per rule (valid and hostile cases):

- Fresh named launch with absent `~/.claude` and absent `~/.claude/<item>`:
  creates `~/.claude` and all five targets (`0700`), links all five items to
  `<canonical-home>/.claude/<item>`, leaves `history.jsonl` and `sessions/`
  unlinked, and succeeds idempotently on a second launch.
- `default` launch creates no directories or links; explicit `CLAUDE_CONFIG_DIR`
  bypasses preparation.
- Legacy `<profile>/projects/<name>` symlinks matching
  `<raw-checked-home>/.claude/projects/<name>`,
  `<canonical-home>/.claude/projects/<name>`, or
  `<resolved-default>/projects/<name>` are dropped, `.duolane-projects/` is
  removed, and `<profile>/projects` becomes a link.
- Migration tightens regular files (`0600` preserving owner execute bits) and
  whole directory trees (`0700` dirs, `0600` files) inside the `0700` profile
  before the `NOREPLACE` rename into `~/.claude` or backup (verified even when
  rename is aborted or fails), moves unique files and subdirectories, merges
  colliding directories recursively, deduplicates identical colliding files
  without creating a backup, and backs up differing colliding files and
  file/directory type mismatches under
  `<profile>/.duolane-config/backups/session-migration-<uuid>/` while keeping
  `~/.claude` intact and printing only terminal-filtered paths on stderr.
- Cross-filesystem (`EXDEV`) move ordering and concurrent appends: publishes all
  `EXDEV` files in a directory first (with temp-file `fsync` before publish),
  `fsync`s the target directory once before any source `unlinkat`, then
  re-verifies `(dev, ino, size, mtime)` with `fstatat(..., AT_SYMLINK_NOFOLLOW)`
  and unlinks each source file followed by one source-directory `fsync`; leaves
  source intact on copy or publish failure; handles `EEXIST` on Step 3 renames,
  publishes, and `mkdirat` by inspecting with `O_NOFOLLOW` and dispatching by
  actual type; stops migration and refuses the launch while leaving the profile
  file intact when `(dev, ino, size, mtime)` changes during read or before
  `unlinkat` on both `EXDEV` copy and identical-content dedup, and recovers
  idempotently on retry.
- `~/.claude` race handling: `mkdirat` `EEXIST` opens with
  `O_NOFOLLOW | O_DIRECTORY` and validates without deleting a path that failed
  validation; owner-owned hard-linked session files (`st_nlink > 1`) migrate
  normally.
- Path safety and zero-mutation refusal: foreign symlink at `<profile>/<item>`,
  foreign symlink inside `<profile>/projects/` or another item, symlink at
  `~/.claude/<item>`, symlink at a colliding path in `~/.claude/<item>`,
  dangling `~/.claude` symlink, symlink or non-`0700` `.duolane-config` or
  `.duolane-config/backups`, symlink or subdirectory inside `.duolane-projects`,
  regular file at `<profile>/<item>`, directory or file writable by others,
  `~/.claude` resolving to `<profile>`, `~/.claude` resolving inside `<profile>`
  or another profile, and reduced-limit depth, entry count, and file size bound
  violations all refuse with filtered paths. Each refusal test compares a
  snapshot of the whole test root (paths, types, modes, link targets, and file
  bytes, including directories reached through `~/.claude` and other links)
  before and after the call.
- The checks after Phase 2 and in each `migrate_dir` call refuse a directory
  pair with equal `(dev, ino)`.
- A leftover `.duolane-migrate-<uuid>` file in a target directory is removed; a
  file with a similar but different name, and a symlink or directory with the
  exact name, stay.
- A second migration waits while another holds the `~/.claude` lock and refuses
  after the wait limit, which tests shorten.
- Named launch accepts non-ASCII working directories, over-200-byte working
  directories, `CLAUDE_CODE_PROJECT_DIR_NAME`, `--worktree`, and `-w`;
  `--worktree` and `-w` still disable switch in place.
- Switch in place: Step 1 refuses unsafe target session-data paths before
  stopping the child and changes nothing; Step 3 migrates and links an
  unmigrated target automatically after stop with no confirmation prompt; manual
  `duolane accounts switch` still asks for `CLAUDECODE` confirmation.
- `duolane accounts remove` uses recursive `O_NOFOLLOW` removal to unlink both
  the five top-level session-data links in a migrated profile and legacy
  `<profile>/projects/<project>` links in an unmigrated profile without
  following targets, removing collision backups while leaving `~/.claude` data
  intact.

## Live check

Symlinked reads, writes, and `cleanupPeriodDays` sweeps are unverified for all
five directories (`projects/`, `file-history/`, `plans/`, `tasks/`, and
`paste-cache/`) because no prior check linked a top-level item. Run after
implementation on a real profile with a real Claude Code binary:

1. Start a session under `default`, have Claude edit a disposable file so a
   checkpoint exists in `file-history/`, create a plan-mode file (`plans/`),
   write a task list (`tasks/`), and send a large paste (`paste-cache/`). Note
   the session UUID and exit. Select a named profile and run
   `duolane claude --resume <uuid>`: confirm no consent prompt appears, the
   session resumes, and Claude recalls the prior turn, plan, tasks, and paste.
2. Start a supervised `duolane claude` session under `default`, have Claude edit
   a disposable file, and run `! duolane accounts switch --here <profile>` (or
   switch with `s` from the monitor). Confirm the replacement starts without a
   prompt, then run `/rewind` and verify checkpoint restore reverts the file.
3. Verify `cleanupPeriodDays` startup cleanup leaves all five top-level symlinks
   in place (or record that a live retention sweep remains unverified if startup
   cleanup did not expire any entry during the check).
4. Run a fallback usage probe and verify no empty `*-duolane-usage-*` folder
   remains in `~/.claude/projects/`.
