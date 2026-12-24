# ADR 0007: Share Claude Code session data across profiles

Status: accepted 2026-12-07 by the owner.

## Context

Per-project transcript linking only shared `<profile>/projects/<project>` for
the current working directory after a typed `yes` confirmation. That model hid
sessions in other projects from named profiles, refused non-ASCII paths,
over-200-byte paths, `CLAUDE_CODE_PROJECT_DIR_NAME`, and worktree flags on named
launches, and left `file-history/`, `plans/`, `tasks/`, and `paste-cache/` per
profile so `/rewind` and session references broke after switching profiles.

On 2026-12-07 the owner decided that named Claude profiles share Claude Code
session data with `~/.claude` automatically, on every named launch, with no
confirmation prompt. Sharing uses links so there is one copy, always in sync,
never a copy. Every project's sessions become visible and resumable from every
profile, and `/rewind` keeps working after a switch. This is a personal tool
under the [single-user threat model](../design/security.md#trust-boundaries)
(owner, 2026-11-23), and the owner accepts that resuming sends history under
whichever account resumes it.

### Evidence

- First-party documentation: Claude Code's
  [directory reference](https://code.claude.com/docs/en/claude-directory)
  (sections "Application data", "Cleaned up automatically", and "Kept until you
  delete them"), [sessions guide](https://code.claude.com/docs/en/sessions), and
  [checkpointing guide](https://code.claude.com/docs/en/checkpointing) describe
  `projects/`, `file-history/`, `plans/`, `tasks/`, `paste-cache/`,
  `history.jsonl`, `sessions/`, `shell-snapshots/`, `session-env/`, `debug/`,
  `backups/`, `todos/`, and per-project session scoping.
- Claude Code 2.1.337 binary inspection: the binary contains the message
  "history.jsonl is a symlink or not a regular file, which the storage interface
  never reads or writes through", establishing that Claude Code refuses a
  symlinked `history.jsonl`.
- Local observation: running the fallback usage probe
  (`claude -p /usage --no-session-persistence`) from a temporary directory
  leaves an empty `<config>/projects/<temp-dir-name>/memory/` folder on every
  run; 227 such folders accumulated under `~/.claude/projects/` from the default
  login.

## Decision

Share five runtime session-data directories from `~/.claude` into every named
profile by directory link (`<profile>/<item>` -> `~/.claude/<item>`),
automatically on every named launch and switch-in-place replacement, with no
confirmation prompt:

| Directory       | Reason                                                                                   |
| --------------- | ---------------------------------------------------------------------------------------- |
| `projects/`     | Transcripts, subagent transcripts, tool results, MCP task state, and project auto memory |
| `file-history/` | Pre-edit file snapshots per session, required for `/rewind` checkpoint restore           |
| `plans/`        | Plan-mode files referenced by a session                                                  |
| `tasks/`        | Task lists written by the task tools                                                     |
| `paste-cache/`  | Large pastes referenced by prompts                                                       |

Keep all other session and runtime state per profile:

- `history.jsonl`: Claude Code 2.1.337 refuses a symlinked history file; prompt
  recall stays per profile as a known limit.
- `sessions/`: per-running-session registry with `.key` files, removed on exit.
- `shell-snapshots/`, `session-env/`, `debug/`, `backups/`, and legacy `todos/`:
  per-process, diagnostic, backup, or legacy state.
- Credentials, `.claude.json` account state, and everything
  [ADR 0006](0006-share-profile-config.md) owns remain governed by their own
  boundaries.

This decision replaces per-project transcript consent, per-project
`<profile>/projects/<project>` links, `.duolane-projects` metadata,
canonical-path reuse checks, and the named-launch refusals that existed only to
compute one project folder name (non-ASCII or over-200-byte working directories,
`CLAUDE_CODE_PROJECT_DIR_NAME`, and the named-launch refusal of `--worktree` and
`-w`). Worktree flags still disable switching in place because replacement does
not replay them. It amends [ADR 0005](0005-switch-in-place.md) by removing the
post-stop first-link confirmation and the per-project transcript refusal.

Create missing `~/.claude` and missing `~/.claude/<item>` directories as real
owner-only (`0700`) directories for these five runtime items before linking,
while keeping [ADR 0006](0006-share-profile-config.md)'s rule against creating
missing user-configuration sources unchanged. Migrate existing profile session
data into `~/.claude/<item>` automatically under the exclusive profile lock,
backing up collisions inside the profile without losing data.

[Shared session data](../design/shared-session-data.md) owns the item rules,
checked paths, migration, bounds, and verification. The
[usage command](../design/claude-usage-command.md#project-folder-cleanup) owns
cleanup of the empty project folder created by the fallback usage probe.

## Consequences

- Every project's sessions are visible and resumable from every profile, and
  `/rewind`, plans, tasks, and large pastes keep working after a switch.
- Prompt recall (`history.jsonl`) stays per profile.
- Accepted risk: resuming a session sends conversation history and project auto
  memory under whichever account resumes it.
- Accepted risk: concurrent writes can still occur if two profiles open the same
  session at once. Manual `duolane accounts switch` keeps its `CLAUDECODE`
  confirmation to guard against an open session, and switch in place still stops
  and reaps the old child before starting the replacement.
- Accepted risk: a future Claude Code version may reject symlinked session-data
  directories, as Claude Code 2.1.337 already rejects a symlinked
  `history.jsonl`.
- Creating missing session-data target directories writes empty `0700`
  directories under `~/.claude` on the first named launch if absent, preventing
  split state and dangling links.
- The fallback usage probe cleans up the empty project directory it creates so
  shared `~/.claude/projects/` stops accumulating empty probe folders.

## Unverified behavior

- Symlinked reads, writes, and `cleanupPeriodDays` sweeps are unverified for all
  five directories (`projects/`, `file-history/`, `plans/`, `tasks/`, and
  `paste-cache/`): no prior live check linked a top-level item.
- Live cross-profile `--resume`, `/rewind`, plan, task, and paste sharing with
  all five directories symlinked must be checked with a real Claude Code binary
  and two profiles, as
  [shared session data](../design/shared-session-data.md#live-check) defines.

## Alternatives rejected

- Keeping per-project links and typed confirmation: hides other projects'
  sessions, leaves `/rewind` and session artifacts broken across switches,
  blocks worktrees and long or non-ASCII paths, and adds friction the owner
  rejected.
- Copying session data at launch: splits active writes between profiles, risks
  stale state and large copies on startup, and violates the single-copy link
  requirement.
- Linking `history.jsonl`: rejected by Claude Code 2.1.337.
- Linking the entire `~/.claude` directory: joins credentials, `.claude.json`
  account state, `sessions/`, and account-synced skills and plugins.
- Skipping missing `~/.claude/<item>` directories instead of creating them: lets
  Claude Code create a real directory inside the profile during the session,
  splitting data and breaking `/rewind` on the first switch.

## History

- 2026-12-07: accepted by the owner; named profiles share Claude Code session
  data with `~/.claude` automatically by link without confirmation.
