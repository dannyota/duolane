# Shared Claude configuration

Named profiles use the owner's configuration in `~/.claude` and user MCP servers
in `~/.claude.json`. [ADR 0006](../adr/0006-share-profile-config.md) records the
choice. [Security](security.md#credentials) owns what stays private;
[Claude accounts](claude-accounts.md) owns selection;
[shared session data](shared-session-data.md) owns session-data directory links
and their automatic migration.

## Shared items

Prepare these items before each named launch, including a switch replacement.
Use only sources that exist; never create or edit a user-configuration source
under `~/.claude`. Runtime session-data directories follow
[shared session data](shared-session-data.md#shared-items), which creates
missing target directories under `~/.claude` (mode `0700`) so links always have
real targets and session state never splits across profiles. An explicit
owner-supplied `CLAUDE_CONFIG_DIR` bypasses account selection and this
preparation.

| Source under `~/.claude/`                           | Method                                        | Reason                                                        |
| --------------------------------------------------- | --------------------------------------------- | ------------------------------------------------------------- |
| `settings.json`, `CLAUDE.md`                        | Copy at launch                                | Native file writers need not preserve file symlinks           |
| `agents/`, `commands/`                              | Link directories                              | These are owner-authored definitions                          |
| Entries in `skills/` except `synced` and dot-names  | Link each entry into a real profile `skills/` | Account-synced entries stay separate                          |
| `plugins/`                                          | Use in place through one environment variable | Claude Code keeps writing its own records in one folder       |
| `rules/`, `output-styles/`, `themes/`, `workflows/` | Link directories                              | These add instructions, presentation, and saved workflows     |
| `keybindings.json`, `statusline.sh`                 | Copy at launch                                | These add keyboard bindings and the owner's statusline script |
| `hooks/`, `local-marketplace/`                      | Link whenever present                         | These support the owner's hooks and local plugins             |
| Top-level `mcpServers` in `~/.claude.json`          | Copy that map into `<profile>/.claude.json`   | User MCP definitions share a file with private account state  |

Enumerate every direct child of `~/.claude/skills/`, excluding names starting
with `.` and the reserved name `synced`, compared without ASCII case. Validate
each remaining source with the path checks below, then link it. Do not infer
ownership or purpose from a skill's contents.

## Plugins

Every `claude` process duolane starts for a named profile, including a switch
replacement, a login, and a usage check, gets
[`CLAUDE_CODE_PLUGIN_CACHE_DIR`](https://code.claude.com/docs/en/env-vars) set
to `<HOME>/.claude/plugins`, so every profile loads the plugin files the default
configuration installed, and an update in any of them reaches all. Which plugins
are enabled still comes from the copied `settings.json`, so install and remove
plugins through the [default configuration](#edits).

- `HOME` keeps its own spelling instead of the canonical one. Claude Code
  records absolute paths in the folder, and default sessions use this spelling.
- An inherited nonempty value wins: the owner chose another folder. A value in
  the settings `env` is copied like any other setting and is not interpreted.
  Processes without a named profile get no value.
- Check the folder with the path rules below, unless an inherited value replaces
  it. An unsafe folder or a dangling symlink refuses a launch, and a switch
  before it stops its child. A login, account details, or usage process then
  runs without the variable. A missing folder is allowed and is not created.
- duolane never links, copies, edits, moves, or deletes anything inside either
  `plugins/` folder. Installs a profile made earlier in its own `plugins/` stay
  there unused until `accounts remove` deletes the profile.
- Installed code, marketplaces, install records, and each plugin's `data/` are
  shared, and so are Claude Code's state for its built-in plugins, `store/`, and
  its records of marketplaces hosted on claude.ai. Uninstalling a plugin in any
  profile removes its files and data for all. Plugins synced from a claude.ai
  account
  [ignore the variable](https://code.claude.com/docs/en/plugins/loading#find-plugins-on-disk)
  and stay in `<profile>/plugins/synced/`. Sign-ins to a plugin's MCP server and
  sensitive plugin options are in secure storage, which Claude Code separates by
  configuration directory, so each profile signs in once.

## Checked paths and migration

Use the existing exclusive profile preparation lock. Resolve paths with the
account store's checked traversal: allow root-owned ancestors such as `/` and
`/Users`, the store's sticky-directory exception, and safe owner-owned aliases.
Profile roots remain real `0700` directories. Reject unsafe ACLs and any mode
that is not [safe](security.md#local-paths); accept ordinary `0644` source files
and `0755` source directories without changing their modes.

Allow owner-owned source symlinks for dotfile setups. Resolve each link through
checked directory handles, validate its ownership and target, limit the chain as
the account store does, and open the final regular file or directory without
following an unchecked link. Reject cycles, unsafe targets, and an identity that
changes during preparation. Write link targets as absolute
`<canonical-home>/.claude/<relative-item>` paths (checked canonical `HOME`,
matching [shared session data](shared-session-data.md#shared-items)), retaining
the `.claude` component even when it is a symlink; validate the resolved target
separately. Reuse a profile link only when its literal target matches that exact
creation form and the source passes these checks. Publish new links with atomic
no-replace semantics.

Also scan `<profile>/skills/` for stale managed links; enumerating current
source entries alone misses deleted skills. Compare targets with the exact path
form written at creation, without canonicalizing the literal comparison. When a
source disappears, check the profile parent and link ownership, read the link
without following it, and require its literal target to exactly equal an
approved absolute `~/.claude` source path. This means a fixed path from the item
matrix or `~/.claude/skills/<name>` for the same profile entry name, excluding
`synced` and dot-names even after the source entry disappears. If checked source
resolution returns `ENOENT`, unlink only that profile link and continue. Recheck
the link identity before unlinking. Never delete its target. A different target,
permission failure, or unsafe source is an error, not stale-link cleanup.

Ordinary launch provides the only migration path. The owner must close every
session using that profile and reconcile authored changes into `~/.claude`
first. Collect conflicts and ask once in the launch terminal to move them to a
unique backup under `<profile>/.duolane-config/backups/`. Name paths, never
contents. Without confirmation, refuse the launch. A supervised switch refuses
migration conflicts before stopping its current child; first launch the target
normally to migrate it.

Move and install one item at a time, using no-replace moves and links. Existing
correct links need no work; an absent destination after a move can be installed
on retry. Never move a mixed `skills/` root or any `plugins/` state as
configuration. Keep native entries and migrate only the skill entries selected
above.

`accounts remove` deletes configuration metadata and backups inside the profile.
It removes links recursively with `O_NOFOLLOW` at every depth without following
them and leaves shared sources intact.

## Copy at launch

The default source is authoritative. Refresh a managed file only when its
desired contents or owner execute bit differ. Missing sources remain absent;
remove a prior managed copy when its source disappears. Preserve an unrelated
existing profile file until migration authorizes replacement. Validate source
and destination types, ownership, permissions, and the
[security limits](security.md#limits). Reject malformed JSON, duplicate keys, or
wrong field types without printing contents. Read the model picker from the
prepared regular profile `settings.json`.

Record each written copy's path, SHA-256 of the published bytes, and owner
execute bit in private metadata under `<profile>/.duolane-config/`. Before
replacing or removing a managed copy, compare its current bytes and execute bit
with that record. If the copy changed, warn on stderr naming only the file and
save a unique backup inside the profile before changing it. A missing hash for
an existing managed copy counts as changed. If backup fails, refuse the update.
Record the new hash only after a successful publication; a crash can cause an
extra backup on retry.

For MCP, a missing source file or `mcpServers` key means an empty map. A missing
profile `.claude.json` is valid and starts as an empty object. Track the hash of
only the managed MCP map using key-sorted JSON, not the whole native file. Apply
the same warning and backup rule to a changed map, backing up only that map.
With no recorded MCP hash, warn and back up only when the profile has a nonempty
`mcpServers` map that differs from the source. An absent, empty, or already
equal map needs no warning or backup. Re-read the latest profile file
immediately before an update, replace only top-level `mcpServers`, and preserve
all other members as opaque JSON.

Accept existing native files with a [safe mode](security.md#local-paths); do not
require `0600`. Publish changed files atomically through checked profile handles
and flush the file and directory. Set copied files to `0600` plus the source's
owner execute bit, so an executable `statusline.sh` remains executable. New
native JSON, metadata, and backup files are `0600`; preserve the owner execute
bit on a backed-up script too. Metadata and backup directories are `0700`.

The preparation lock serializes duolane writers only. The owner must close
sessions using the target profile first. A native writer left running can
overwrite the imported map or race another state update; the next launch copies
the authoritative map again. Atomic publication does not provide live
consistency. Never use MCP removal or logout commands to copy configuration.

## Wrapper environment

These checks apply to every wrapper launch, including `default`. Read the
child's user settings from `$CLAUDE_CONFIG_DIR/settings.json` when that variable
is set, otherwise from `~/.claude/settings.json`. Inspect only the top-level
`env` object in each settings input, not nested MCP or plugin `env` objects.
Claude Code's
[`env` precedence](https://code.claude.com/docs/en/env-vars#precedence) lets
settings replace inherited process values.

Reject `ANTHROPIC_BASE_URL` in every settings scope, even when empty: it
bypasses intercept. The other wrapper-owned routing keys are `HTTP_PROXY`,
`HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`, their lowercase forms, `DUOLANE_LAUNCH`,
and `CLAUDE_CONFIG_DIR`.

For a named launch, validate the default user settings before making its copy.
Apply the existing [intercept checks](intercept.md#environment) to proxy values:
every nonempty proxy must name this intercept listener, and no `NO_PROXY` entry
may bypass `api.anthropic.com`. Reject a conflict without printing its value.
Merge allowed bypass hosts from both case forms and the inherited shell into the
child's `NO_PROXY` and `no_proxy`, keeping required loopback entries. Only then
remove the wrapper-owned keys from the profile copy and supply the wrapper's
resolved directory, profile proxy, and launch id through the child environment.
Leave the canonical source unchanged.

When valid intercept-setup listener URLs and safe `NO_PROXY` values remain in
the effective user settings, allow the launch, including `default` and `-p`
runs. Disable switching in place because the saved proxy can replace its launch
id. Print a stderr note naming `duolane intercept cleanup`, run with the same
`CLAUDE_CONFIG_DIR` when set, as the command that removes setup's settings. Do
not request hand edits. Refuse conflicting routing values and other
wrapper-owned controls in the effective user file. A
[switch target](switch-in-place.md#switch-order) with valid saved setup settings
is also allowed; its replacement runs without switching in place.

Also refuse wrapper-owned routing keys in project, local, managed, or owner
`--settings` inputs, including explicitly empty values. Label an inline JSON
argument only as `inline --settings`; never echo the argument or a value.
File-based diagnostics name the variable and source path only.

Resolve the files Claude Code actually reads, not just two paths under the
starting directory. Shared project settings use the primary working directory.
Local settings normally use the repository root, or the main checkout root for a
worktree, alongside any legacy starting-directory local file. Honor the
[documented exceptions](https://code.claude.com/docs/en/settings#where-claude-code-keeps-the-local-file-in-a-git-repository).
Inspect applicable managed settings and every owner `--settings` input too.
Project or managed edits during an open session can still change the
environment; the owner must keep routing keys out of those inputs.

## Edits

Make global file and MCP edits in `~/.claude` and `~/.claude.json`, with
`CLAUDE_CONFIG_DIR` unset. Files are copied, not linked; edits inside a profile
session are overwritten at the next launch with a warning and backup. duolane
performs no write-back. Edits within linked directories reach the shared source.
Add authored skills or install plugins through the default configuration;
profile-only entries in real containers stay local. Native reload timing still
applies.
