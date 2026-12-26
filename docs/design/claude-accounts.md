# Claude account selection

`duolane accounts` selects a Claude Code login at launch. It never substitutes
credentials in a running process or falls back on a quota error.
[Switch in place](switch-in-place.md) can stop a supervised session and resume
it under another profile. Codex is unchanged.

## Commands

- `duolane accounts login [name]` takes `default` or a profile name, or asks for
  one. For a named profile it runs `claude auth login` with `CLAUDE_CONFIG_DIR`
  set to `<duolane config>/claude-accounts/<name>`. A named profile name is 1–32
  lowercase ASCII letters, digits, hyphens, or underscores, starts with a letter
  or digit, and is not `default`. Reusing a name signs in to that profile again.
  A new profile is selectable only after the login command succeeds. Close any
  Claude Code process using that profile before logging in again. It then prints
  the account that signed in and warns when another profile holds it, because
  the browser uses the claude.ai account already open. A stop signal sends
  `claude` `SIGTERM`, then `SIGKILL` after 5 seconds.
- `duolane accounts login default` signs in to the default login (first sign-in,
  or signing in again when it has expired or been signed out). It runs the same
  `claude auth login` with `CLAUDE_CONFIG_DIR` removed, so it targets
  `~/.claude`, the default login the `default` row of `list` reports. It creates
  no profile directory and takes the lock `.profile-default.lock` beside the
  profiles, inherited by the login child as for a named profile. With
  `--expect <identity>`, it checks the identity of `~/.claude` under that lock
  (using `absent` when `~/.claude` does not exist and `HOME` is non-empty) and
  refuses a mismatch or unknown identity; it always refuses `--expect-absent`.
- `duolane accounts use [name]` accepts `default` or a registered profile name,
  or offers them in a menu. On a terminal the menu shows each profile's account
  and moves with the arrow keys; Esc leaves the selection unchanged. Without a
  terminal it reads a number. An unknown or unsafe name is an error. It saves
  only the selected name, atomically, to
  `<duolane config>/claude-accounts/.selected`. Storing it beside the profiles
  scopes it to that config directory, whatever path alias or letter case reaches
  it. `default` restores the original behavior. This command never starts a
  login or changes an open session.
- `duolane accounts list` prints `default` and every registered profile with its
  account, plan, the time left on the stored login, and its
  [plan usage](#plan-usage). It marks the selected profile and notes a profile
  that holds the same account as an earlier row.
- `duolane accounts remove <name>` signs a named profile out with
  `claude auth logout`, then deletes its directory. It asks for confirmation on
  a terminal unless `--yes` is given, and refuses `default`. Before logout it
  walks the profile read-only and refuses, changing nothing, when a directory
  cannot be read, the tree is deeper than 128 directories, `~/.claude` fails the
  session-data path checks, or the resolved `~/.claude` lies inside the profile.
  If logout fails, the profile stays. If the profile is still selected after
  logout, removal resets the selection to `default`. Deleting removes
  profile-local metadata and configuration backups using recursive `O_NOFOLLOW`
  removal that unlinks symlinks at every depth without following their targets
  (including shared configuration links, session-data links, and legacy
  `<profile>/projects/<project>` links in an unmigrated profile). Close any
  Claude Code process using the profile first.
- `duolane claude` still uses the intercept wrapper. If a named account is
  selected, it sets `CLAUDE_CONFIG_DIR` for that child only. The
  [shared user configuration](shared-claude-config.md) supplies the default
  user's settings to the model picker and Claude Code, and
  [shared session data](shared-session-data.md) links session directories into
  `~/.claude`. Plain `claude` ignores the selection. An explicitly set
  `CLAUDE_CONFIG_DIR` takes precedence and bypasses account selection, shared
  configuration, and session-data preparation.
- `duolane accounts switch [name]` saves a new selection and resumes the current
  project's latest session under it in one step.
  [Switch and resume](#switch-and-resume) defines the manual launch.
  [`--here`](switch-in-place.md#switch-request) addresses an existing supervised
  session instead.

The `claude-accounts` directory must grant its owner read, write, and search,
even for read-only commands, because every lock file is created there. When it
does not, duolane names the directory and its mode and suggests
`chmod -- u+rwx <directory>` without changing it. Every error from the checked
directory walk names the path it concerns.

Managed login, selection, launch preparation, and removal take a per-profile
lock outside the profile directory (including `.profile-default.lock` for
`default` login, selection, and launch resolution when the accounts store
exists). Login, launch preparation, removal, and every use of the `default` lock
take it exclusively. Selection of a managed profile and the
[live usage](live-usage.md) checks only read the profile and take it shared, so
a profile can be selected while its usage is being read, and none of them runs
beside a login, a launch preparation, or a removal. The monitor ends its own
live usage attempt on a profile before it starts an action that takes that
profile's lock exclusively, as [when it runs](live-usage.md#when-it-runs)
defines. Login and logout inherit the lock. If duolane is killed, the lock lasts
until the child and any descendants still holding it exit. On normal completion
duolane releases it once the operation is complete. Removal and `use` serialize
changes to the selector, so removing one profile does not undo a choice of
another profile made during logout. Preparation for a launch using the saved
selection rechecks that name after taking its profile lock. A changed selection
stops that launch instead of opening a different login. Explicit target
preparation for a supervised switch follows the separate
[switch order](switch-in-place.md#switch-order).

With no selection, or with `default`, startup creates no profile or session-data
links. Removing the duolane config directory removes the profiles and the
selection together, so the next launch uses the default login. An invalid
selection or unsafe profile is an error, not a fallback to a different login.
The accounts commands are available on Unix; the existing launcher remains
unchanged on other platforms. Shared configuration and session-data migration
require an atomic no-replace rename, supported on the macOS and Linux builds.

The read-only [Usage reader](security.md#claude-usage-access) is exempt from the
credential-read prohibition below.

Claude Code owns login, storage, and refresh. duolane never reads, copies,
rewrites, or substitutes a Claude credential. Login and named launch refuse
explicit authentication overrides inherited from the shell, reporting only
variable names. A launch is a choice of config directory, not a guarantee of
billing: Claude Code still applies its own settings and managed policies. Check
`/status` before sending a prompt if those settings override authentication. The
picker reads the prepared profile `settings.json` as a regular, owned, bounded
file with a [safe mode](security.md#local-paths), without following a symlink.
When it cannot safely inspect that file, it skips adding the Codex lineup. The
[Claude Code authentication docs](https://code.claude.com/docs/en/authentication)
describe separation by configuration directory, including macOS Keychain
entries.

## Profile identity

A profile's identity is the device, inode, and birth time of its directory, so a
profile removed and created again under the same name gets a new one; for
`default`, an absent `~/.claude` with a non-empty `HOME` has the explicit
identity `absent` so first sign-in from the monitor succeeds. `accounts login`,
`remove`, and `switch` take a hidden `--expect <identity>`, and `login` takes
`--expect-absent`; each checks it under the profile's lock before changing
anything and refuses on a mismatch or when the file system reports no birth
time. In `login` and `remove` it needs `--expect-login`, the
[digest](codex-accounts.md#login-digest) of the organization ID and email from
`claude auth status`, `absent` when signed out or `unreadable` when it failed;
the command asks again under the lock, so it never replaces or signs out another
login. `--expect-absent` accepts a directory that never became ready and that
the monitor does not list. `switch` checks the identity again when the launcher
takes the lock before it prepares shared configuration or session data. The
[monitor](monitor-accounts.md#account-actions) passes them.

## Account details

`list`, the `use` menu, and the login report learn which account a profile holds
by running `claude auth status --json` with that profile's `CLAUDE_CONFIG_DIR`.
Claude Code reads its own login and prints no credential. The
[CLI reference](https://code.claude.com/docs/en/cli-reference) documents the
JSON output, the exit code, and the `loginExpiresAt` field. The `email`,
`orgId`, and `subscriptionType` fields were observed on Claude Code 2.1.330 and
`planTier` on Claude Code 2.1.339 on 2026-12-09: `max_20x` for a `max` account
and `other` for a `team` account. None is documented, so every field is optional
and a profile without them shows as signed in or unknown.

When `subscriptionType` is a non-empty string, the plan is `planTier` if
`planTier` is a string that starts with `subscriptionType` followed by `_`, such
as `max_20x` for `max`, and `subscriptionType` otherwise, so a `team` account
with `planTier` `other` shows `team` (owner, 2026-12-08). Without a non-empty
string `subscriptionType` the plan is unknown, whatever `planTier` holds. One
reader serves every command and view that shows a profile's plan, including the
`PLAN` column of `list` and of the monitor, so they all show the same plan,
through the display filter and bound below.

- The status and logout children run without the authentication override
  variables, so they describe the stored login, not the shell's override. They
  also run without `DUOLANE_OPENAI_API_KEY`, as the login and launch children
  do. Launch id removal for auth children follows the
  [intercept environment](intercept.md#environment) rules.
- Each status run has a 10 second limit and a 64 KiB output limit. The child
  must exit within the deadline with the expected status code for its JSON. A
  failed check shows the profile as unknown. On interruption, duolane
  [kills](antigravity.md#sessions-and-tasks) the active status process groups
  and waits for the children before returning an error. The Unix roster uses the
  locked `libc` version to restore the previous signal handlers when collection
  finishes.
- The monitor reads the same details for its
  [Usage view](monitor-accounts.md#account-details) on a background thread. That
  reader installs no signal handler, because a handler would swallow a signal
  meant to stop the proxy. A cancel flag stops its status process groups
  instead.
- Displayed fields drop control and bidirectional formatting characters and keep
  at most 64 characters, so status text cannot rewrite the terminal.
- Two signed-in profiles are the same account when their full email, compared
  without case, and organization both match. Display truncation does not affect
  that comparison.

## Shared session data

On every named launch, duolane shares Claude Code session data with `~/.claude`
automatically by directory link, with no confirmation prompt
([ADR 0007](../adr/0007-share-session-data.md)). Every project's sessions live
in the shared store and are resumable across profiles, and `/rewind` keeps
working after a switch. `--continue` and the default `--resume` picker still
scope to the current project directory
([sessions guide](https://code.claude.com/docs/en/sessions)).
[Shared session data](shared-session-data.md#shared-items) owns the item table,
excluded items (including the per-profile `history.jsonl` prompt-recall limit),
missing-target creation, automatic migration, path checks, and verification.
User configuration stays in [shared configuration](shared-claude-config.md), and
login and account state stay within the
[credential boundary](security.md#credentials).

Named launches require no confirmation prompt and compute no single project
folder name, so non-ASCII working directories, paths longer than 200 bytes,
`CLAUDE_CODE_PROJECT_DIR_NAME`, `--worktree`, and `-w` are allowed. Worktree
flags (`--worktree` and `-w`) still disable
[switch in place](switch-in-place.md#supervised-launch) so the launch runs
normally without switching, because an in-place replacement resumes in the
original launch directory without replaying worktree flags.

The launcher never reads transcripts. Resuming sends conversation history and
project auto memory under whichever account resumes the session. Close the
previous process before resuming the same session: Claude Code does not
guarantee concurrent writes to one session. The
[usage command fallback](claude-usage-command.md#project-folder-cleanup) removes
the empty project folder it creates so shared `projects/` does not accumulate
empty probe directories.

## Switch and resume

Without `--here`, `duolane accounts switch [name] [--next] [-- <claude args>]`
changes the selection and starts `duolane claude` under it. This manual path
never changes an open session or runs on its own. The
[`--here` path](switch-in-place.md) defines supervised switching separately. The
menu shows stored [plan usage](#plan-usage), but neither the menu nor `--next`
uses it to pick a profile. The command is available on Unix, like the other
accounts commands.

1. Refuse when `CLAUDE_CONFIG_DIR` is set, because the launch would ignore the
   selection. When `CLAUDECODE` is set, ask for confirmation on a terminal and
   refuse without one. Claude Code sets it to `1` in the processes it spawns and
   in IDE integrated terminals
   ([environment variables](https://code.claude.com/docs/en/env-vars)), so the
   previous session may still be open and writing its transcript.
2. Pick the target. A name accepts `default` or a registered profile, as `use`
   does. `--next` takes the profile after the current selection in `list` order,
   wrapping around and including `default`. It skips a profile that holds the
   same account as the current selection under the `list` comparison, and a
   profile whose status check reports it signed out. A failed status check
   neither matches nor skips. Without a name or `--next`, show the `use` menu
   with the current selection marked. A name and `--next` together are a usage
   error. A target equal to the current selection, or no candidate for `--next`,
   is an error that changes nothing.
3. Refuse `--environment` before saving the target. Save the target through the
   checked selector, locks, and atomic write that `use` uses. Print the profile
   name and its account.
4. Run the `duolane claude` launch path with the arguments after `--`. If they
   hold no session flag before their own `--`, prepend `--continue`. Session
   flags are `-c`, `--continue`, `-r`, `--resume`, `--session-id`, `--from-pr`,
   and `--teleport`, in separate and `=` forms. Launch checks and automatic
   preparation follow [Shared session data](#shared-session-data) and
   [Shared configuration](shared-claude-config.md). Refuse before preparing if
   the saved selection no longer matches the target.

The selection stays saved when the launch fails unless another selection
replaced it. If the target is still selected, retry `duolane claude` with the
same Claude arguments, adding `--continue` if `switch` added it. If the
selection changed or cannot be read, run `duolane accounts switch <target>`
again with the same Claude arguments, keeping `-- <claude args>` if present.

For interactive launches, `--continue` loads the most recent conversation in the
current directory and skips `claude -p`, Agent SDK, and `/loop` sessions
([CLI reference](https://code.claude.com/docs/en/cli-reference#cli-flags)).
duolane leaves that choice to Claude Code and never reads a transcript to find a
session. With several sessions in one project, the most recent may not be the
one that ran out; pass `-- --resume <session-id>` instead. duolane cannot see a
previous process in another terminal; close it first.

## Plan usage

`accounts list` and the `use` menu show how much of each account's five hour and
seven day allowance is used. duolane reads this from responses that already pass
through the proxy. It never asks Anthropic for usage and never reads a Claude
credential to do so.

- Anthropic answers a message request with
  `anthropic-ratelimit-unified-5h-utilization`,
  `anthropic-ratelimit-unified-5h-reset`, and the same pair for `7d`. The
  utilization is treated as a fraction of the window and the reset as epoch
  seconds. First-party documentation does not describe these headers. Their
  names were read from the Claude Code 2.1.330 and 2.1.332 programs. The units
  and a live response were not checked.
- The Claude route reads those headers from each upstream response and forwards
  the response unchanged. It ignores a value that is missing, repeated, not a
  finite number, negative, or above 100.
- A launch tells the proxy its profile through the proxy user name. The
  [intercept listener](intercept.md#listener) owns the accepted forms, including
  an optional launch suffix. `Proxy-Authorization` ends there, so neither tag
  reaches Anthropic. Every request on that `CONNECT` belongs to the tagged
  profile; the launch suffix does not change usage attribution.
- A connection without a named profile tag, and every request on the plain HTTP
  listener, counts as `default`. A session started with an explicit
  `CLAUDE_CONFIG_DIR` therefore also counts as `default`.
- The proxy keeps the newest values for at most 64 profiles and saves them to
  `claude-usage.json` in the state directory, an owner-only file of at most 64
  KiB, written off the request path. A process mutex and a file lock serialize
  each read, merge, and write. When two values carry the same second, the later
  one wins. `accounts list` ignores the file when it is not a regular owner-only
  file, and ignores an entry whose name is not a valid profile name or whose
  value is out of range.
- The same file keeps a separate `used` map from a profile name to the Unix
  second of the newest successful (2xx) response on the Claude route for that
  profile, with or without limit headers (owner, 2026-12-08). It holds no usage
  number: a response without a window changes no window and no observation time,
  so nothing is inferred from it. The map follows the name check, the 64-profile
  bound, the lock, and the merge of the values, keeping the later time. The
  proxy loads the map from the file when it starts, updates it in memory on
  every such response, and saves it when the profile with the newest use changes
  or that time advances by 60 seconds. A time later than now is ignored. When
  two profiles share the newest second, the response the proxy saw later in
  memory wins; among times loaded from the file, the earlier profile in roster
  order wins. `accounts list` and the `use` menu ignore the map, and an older
  duolane skips the unknown field and drops it when it rewrites the file. The
  in-process monitor reads the proxy's in-memory map on each tick, never the
  file, only to choose the profile its [Claude card](monitor.md#usage-cards)
  names.
- A value changes only when that account sends a request through the proxy.
  `SEEN` shows its age. Percentages round down, so 100% means full. A window
  shows 0% once its reset has passed, or, when it has no reset, once its full
  observation is one window length old. A response that omits a window drops its
  previous value if that value has no reset.
- `STATUS` summarizes the newest values. `limited` means a window is full and
  has not reset by the rule above; it shows the time until the latest such reset
  when every full window has one. `available` means at least one window was seen
  and none is limited. `unknown` means the proxy has no values for the account.
  On a color terminal, `available` is green, `limited` is bold red, and
  `unknown` is dim. `STATUS` is an observation, not a reason to change accounts
  automatically.
- Profiles that hold the same account share the newest values. The total line is
  the mean over the accounts the proxy has seen, counting each account once, so
  it assumes equal plans.

### Quota hook

`duolane accounts quota-hook` warns a supervised `duolane claude` session when
its profile is near its limit or limited, so the owner can
[switch in place](switch-in-place.md) before running out. The owner adds it as a
`Stop` or `UserPromptSubmit` command hook in Claude Code settings; duolane does
not install it.

1. Live launch: it resolves the session's profile from `DUOLANE_LAUNCH` and the
   live launch directory, and requires `CLAUDE_CONFIG_DIR` to match it (unset or
   empty for `default`, or that profile's checked directory for a named one).
   Otherwise it stays silent.
2. Warning: it reads recorded usage from `claude-usage.json` and checks the
   launch profile with the shared
   [profile state](monitor-accounts.md#profile-state) rule. It warns only when
   the profile's usage is not stale and reads `near limit` (`is near its limit`)
   or `limited` (`is limited`). A quiet turn stops here without reading standard
   input or running `claude auth status`.
3. Repeat check: it takes a non-blocking exclusive lock on `quota-notice.lock`
   in the launch directory and reads `quota-notice` (`warned` and `checked`) via
   checked store helpers, staying silent if the lock is held or a file is
   unsafe. It skips when `checked` matches the profile and exact raw reading and
   neither 20 minutes since `checked` nor `warned`'s 20 minute repeat passed;
   otherwise it repeats after 20 minutes, a 5 point rise, becoming `limited`, or
   a shown window change. A switch in place updates `profile` and then removes
   `quota-notice`; a notice it cannot remove never fails the switch. Launch exit
   removes it with the launch.
4. Standard input: unless standard input is a terminal, it reads at most 1 MiB
   within 2 seconds for `hook_event_name`. When standard input is a terminal,
   late, too long, or malformed, it treats the event as unknown and prints only
   `systemMessage`.
5. Account checks: it reads registered profiles without stderr warnings; when
   any exist, it runs `claude auth status` via `profile_state::Roster::check`,
   bounded at 8 seconds through its cancel flag and sharing the roster's
   `SIGINT`/`SIGTERM`/`SIGHUP` handler so children are killed and reaped. On a
   signal it exits 0 with no output and no state write. Otherwise it evaluates
   `states` with [profile state](monitor-accounts.md#profile-state) and rechecks
   the launch profile; if no longer near its limit it clears `warned` and saves
   `checked`, and if not yet due it keeps `warned` and saves `checked`, staying
   silent. It names the [`★`](monitor-switcher.md#targets-and-suggestion)
   profile only when `available`, not current, and both have known differing
   identities; else, also on timeout, it points to `! duolane accounts list`.
6. Output: only when the message text is ready to write, it saves `quota-notice`
   and prints `{"systemMessage": ...}`. For `UserPromptSubmit`,
   `hookSpecificOutput.additionalContext` repeats the notice for the model to
   mention and states that only the user may run the command and the model must
   not run it. It ignores a closed pipe or other write error and always exits 0.

## Alternatives and evidence

A one-shot `duolane claude --account <name>` would leave the exhausted login
selected for the next launch, so `switch` saves the choice. Switching on a quota
error inside the proxy would need duolane to hold or substitute Claude
credentials, which this design forbids.

PR [#73](https://github.com/dannyota/duolane/pull/73) proposed named profiles
and a persistent selector. Keep those ideas, not the server-side token pool or
quota rotation. Copying the login to the original config would replace the
original login and would not copy a macOS Keychain entry. Forking a transcript
would preserve the conversation but not its file or session ID.

Live checks on Claude Code 2.1.330 and 2.1.332 with two subscription logins
confirmed that a second login can resume a shared transcript by ID or with
`--continue`, recall the first turn, and append to the original file without
changing its inode or creating a second transcript.
[Shared session data](shared-session-data.md#live-check) defines the live check
for directory-level sharing and `/rewind`. Earlier checks do not establish
cross-account compatibility for every model or stored tool state.

`claude auth login` stores the login without completing Claude Code's first-run
setup. Observed on Claude Code 2.1.332, the first interactive launch of such a
profile runs that setup, including the login method screen, even though
`claude auth status` reports the profile as signed in. duolane does not edit
Claude Code's state to skip it.
