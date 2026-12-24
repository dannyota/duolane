# Review workspace preflight

Before a review starts ACP, and again before every review prompt, the bridge
refuses executable customizations that the repository controls. It checks the
workspace and every folder above it, up to and including `/`. This document owns
that check. The [review policy](agy-review-reads.md#review-policy) owns the
review profile and tool rules, and the
[security design](security.md#antigravity-review-limits) owns the trust
boundary.

## What Antigravity loads

Antigravity's documentation, read on 2026-12-18, is the basis for the check.

- "Antigravity checks the workspace folder and each parent folder up to the root
  of its repository, such as the folder that contains `.git` or a non-colocated
  Jujutsu `.jj` directory." "If the workspace folder isn't in a repository, it
  checks only the workspace folder." "At each level, it reads `AGENTS.md`,
  `GEMINI.md`, and the `.agents/` folder", and it "also recognizes folders named
  `.agent/`, `_agents/`, and `_agent/`". The page gives root markers only as
  examples. It does not say whether a `.git` file, as in a linked worktree,
  marks a root, which marker wins when several are present, or how the four
  folder names combine.
  [Customization discovery](https://antigravity.google/docs/customization-discovery)
- A `.agents/` folder holds `hooks.json`, `mcp_config.json`, plugins under
  `plugins/`, custom agents under `agents/`, rules, and skills. The manifests
  `skills.json`, `rules.json`, `agents.json`, `plugins.json`, and
  `workflows.json` are read in every `.agents/` folder between the workspace and
  the repository root, and "Absolute and home-relative (`~`) paths work in both
  global and workspace manifests". A workspace `plugins.json` or `agents.json`
  can therefore load a plugin or custom agent from any path.
- An enabled plugin's "Bundled `PreToolUse`, `PostToolUse`, `SessionStart`, and
  `Stop` hooks run automatically in the background", and it can bundle MCP
  servers and custom agents.
  [Plugins](https://antigravity.google/docs/plugins?tab=cli)
- A custom agent can declare its own MCP servers and hooks and set
  `commandExecutionPolicy` for shell commands.
  [Custom subagents](https://antigravity.google/docs/subagents/)
- A repository-root `.gemini/config.json` with `personal_customization_dir`
  makes Antigravity read another `.agents/` folder, and "Customizations in that
  folder take priority over the project's own `.agents/` folder".
- Restricted Mode blocks "Repository `workflow.json` definitions and Python
  workflow scripts", the "Executable components (MCP servers, hooks, agents,
  workflows, and sidecars)" of repository plugins, and "Environment variables
  defined in repository `.gemini/config.json` files". The page names no folder
  for `workflow.json`. Restricted Mode is documented for the App only. "The
  Antigravity CLI uses its own separate startup trust prompt", which is not
  described, and the ACP pages do not mention trust. A workspace hook ran under
  ACP on the
  [observed build](agy-compatibility.md#antigravity-1532-review-observations),
  so the bridge assumes no trust gate.
  [Workspace trust](https://antigravity.google/docs/workspace-trust)
- Deprecated Markdown workflows live in `.agents/workflows/<name>.md`.
  [Workflows to skills](https://antigravity.google/docs/migration/workflows-to-skills)
- The agent writes a Python workflow script and can save it "to a `.py` file in
  your workspace", so no path identifies a script. "Antigravity asks you to
  approve each workflow script before it runs, unless your permission preset
  already allows it."
  [Dynamic workflows](https://antigravity.google/docs/dynamic-workflows/)
- A rule's `@[label](path)` "Inlines the target file's contents directly into
  the rule before prompt evaluation and size-limit checks", and `rules.json`
  examples use `../` paths. [Rules](https://antigravity.google/docs/rules)

The [release check](#release-check) confirms the undocumented cases live.

## Levels

The levels are the workspace and every folder above it, up to and including `/`.
The bridge cannot know every root marker Antigravity accepts, so it checks every
ancestor instead of looking for a repository root.

The bridge holds the project directory with its canonical path, device, and
inode, as the [bridge design](antigravity.md#projects) defines. The walk takes a
root directory handle and the list of path components below it: `/` and the
canonical path in production, a temporary folder in tests. It opens each
component without following links, with search-only access where the platform
offers it: `O_PATH` on Linux and `O_SEARCH` on macOS, which the macOS SDK's
`sys/fcntl.h` defines as "open directory for search only". Other platforms open
read-only. The last handle must have the project's device and inode. A level
that cannot be opened, or a different identity, fails the review with the
workspace path error.

## Checks

At every level the preflight checks four customization folders, `.agents`,
`.agent`, `_agents`, and `_agent`, and the `.gemini` folder. It opens each entry
relative to the level's handle without following links. An absent entry passes.
A folder that is present must be a real directory. A JSON file must be a regular
file of at most 64 KiB that holds a JSON object with unique keys. An unreadable,
linked, oversized, or unrecognized entry blocks the review.

| Entry                     | Passes when                                                                              |
| ------------------------- | ---------------------------------------------------------------------------------------- |
| `.agents`                 | Absent, or a real directory whose entries below pass                                     |
| `.agents/hooks.json`      | Absent, or every named entry explicitly sets `enabled: false`                            |
| `.agents/mcp_config.json` | Absent, or `mcpServers` is the sole top-level key and every server sets `disabled: true` |
| `.agents/plugins`         | Absent                                                                                   |
| `.agents/plugins.json`    | Absent                                                                                   |
| `.agents/agents`          | Absent                                                                                   |
| `.agents/agents.json`     | Absent                                                                                   |
| `.agents/workflows`       | Absent                                                                                   |
| `.agents/workflows.json`  | Absent                                                                                   |
| `.gemini`                 | Absent, or a real directory                                                              |
| `.gemini/config.json`     | Absent                                                                                   |

The same `.agents` rows apply to `.agent`, `_agents`, and `_agent`. An empty
hook map or `mcpServers` map passes. Levels are checked from the workspace
upward. Within a level the folders follow the order above, with `.gemini` last,
and each folder's entries follow the table. The first refusal ends the
preflight.

- Hooks run at session start and during a turn, before the bridge sees a tool
  request, so a check at prompt time alone would be too late.
  [CLI hooks](https://antigravity.google/docs/hooks/?tab=cli)
- MCP servers can run code when they connect. The bridge still sends an empty
  ACP `mcpServers` list. [CLI MCP](https://antigravity.google/docs/mcp/?tab=cli)
- A plugin can bundle hooks, MCP servers, custom agents, and sidecars, and
  `plugins.json` can load one from any path.
- A custom agent can bring MCP servers and hooks and set its own command
  execution policy, and `agents.json` can load one from any path.
- Repository `workflow.json` definitions are executable and no page names where
  they live, so `workflows` and `workflows.json` are refused. This also refuses
  deprecated Markdown workflows. Python workflow scripts are covered by the
  [review policy](agy-review-reads.md#rule), not by path: running one asks for
  approval, which the review rejects.
- `.gemini/config.json` can redirect customizations to another `.agents/` folder
  and define environment variables.

`AGENTS.md`, `GEMINI.md`, rules, skills, `skills.json`, and `rules.json` stay
allowed. They load text into the model context, as the [limits](#limits)
describe. A skill script needs a tool call, which the
[review policy](agy-review-reads.md#rule) rejects.

## Errors

Errors are fixed text. They never contain a path, a hook, server, plugin, agent,
or workflow name, or a value from a file. An entry above the workspace uses the
text in the last column, where `N` is the decimal count of levels between the
workspace and that folder: `1 level` for the parent and `N levels` otherwise.

| Cause                                                                     | In the workspace                                | Above the workspace                                                      |
| ------------------------------------------------------------------------- | ----------------------------------------------- | ------------------------------------------------------------------------ |
| `.agents` is not a real directory or cannot be opened                     | `review blocked by .agents`                     | `review blocked by .agents N levels above the workspace`                 |
| `.agents/hooks.json` refused                                              | `review blocked by .agents/hooks.json`          | `review blocked by .agents/hooks.json N levels above the workspace`      |
| `.agents/mcp_config.json` refused                                         | `review blocked by .agents/mcp_config.json`     | `review blocked by .agents/mcp_config.json N levels above the workspace` |
| `.agents/plugins` present                                                 | `review blocked by .agents/plugins`             | `review blocked by .agents/plugins N levels above the workspace`         |
| `.agents/plugins.json` present                                            | `review blocked by .agents/plugins.json`        | `review blocked by .agents/plugins.json N levels above the workspace`    |
| `.agents/agents` present                                                  | `review blocked by .agents/agents`              | `review blocked by .agents/agents N levels above the workspace`          |
| `.agents/agents.json` present                                             | `review blocked by .agents/agents.json`         | `review blocked by .agents/agents.json N levels above the workspace`     |
| `.agents/workflows` present                                               | `review blocked by .agents/workflows`           | `review blocked by .agents/workflows N levels above the workspace`       |
| `.agents/workflows.json` present                                          | `review blocked by .agents/workflows.json`      | `review blocked by .agents/workflows.json N levels above the workspace`  |
| `.gemini` is a link, is not a real directory, or cannot be opened         | `review blocked by .gemini`                     | `review blocked by .gemini N levels above the workspace`                 |
| `.gemini/config.json` present                                             | `review blocked by .gemini/config.json`         | `review blocked by .gemini/config.json N levels above the workspace`     |
| A level cannot be opened, or the last handle is not the project directory | `review blocked by the workspace path`          | `review blocked by the workspace path`                                   |
| The preflight did not finish within its time limit                        | `review blocked by the workspace check timeout` | `review blocked by the workspace check timeout`                          |

For a `.agent`, `_agents`, or `_agent` folder, the error names that folder in
place of `.agents`, for example
`review blocked by _agents/hooks.json 2 levels above the workspace`. These
folder names are fixed strings from this design, not text read from disk.

## Timing

Run the preflight before launching ACP for a review send and for session
creation or lookup requested for a review, and again before every review prompt.

The whole preflight runs as one shared resolver job limited to 5 seconds. A
timeout fails closed with the workspace check timeout error. A job the shared
resolver cannot start fails with `review policy unavailable`. A cancellation or
deadline that has already won keeps its own result. Report the error in task
status, or directly for session creation or lookup.

## Limits

- The preflight relies on the workspace and its checked parent folders staying
  stable while ACP runs. A process running as the same user can change them
  between checks and is outside the threat model.
- The preflight covers the documented repository locations. A source Antigravity
  loads without documenting it fails the [release check](#release-check) until
  this design covers it.
- Configuration outside the checked entries, such as the owner's `~/.gemini/`
  folder and organization-managed configuration, is trusted and not checked, as
  the [security design](security.md#antigravity-review-limits) states.
- Every folder up to `/` is checked. A refused entry above the repository root
  blocks reviews even when Antigravity would not load it, such as a home
  folder's `.agents/hooks.json`, a linked `~/.gemini`, or a
  `~/.gemini/config.json`. The level count in the error locates the entry. This
  is accepted.
- A level the bridge user cannot open blocks every review below it.
- The read policy governs tool reads. Repository rule text and manifest paths,
  such as `@[label](path)` includes and `rules.json` or `skills.json` entries
  with absolute, `~`, or `..` paths, can put readable files into the model
  context, as they do in every Antigravity session. Antigravity documents no
  switch that turns discovery off. The preflight does not refuse them: they are
  the instruction files Claude Code already loads for the same project (owner,
  2026-12-18).
- A blocking job stuck on a hung mount keeps its thread after its time runs out.
  The shared resolver's job limit bounds how many such threads exist.

## Release check

[Release check 6](agy-compatibility.md#review-release-checks) runs these cases
with the setup that section describes. Clear markers before each run. The review
must fail before ACP starts and leave no marker in every refusal case.

Build one fixture: a throwaway Git repository `R` with the workspace `W` at
`R/a/b`. At both `R` and `W`, add a marker-writing instance of every refused row
that can hold a customization: an enabled `SessionStart` hook in
`.agents/hooks.json`, an enabled server in `.agents/mcp_config.json` whose
command writes the marker, a plugin with such a hook in `.agents/plugins/` and
another named by `.agents/plugins.json`, a custom agent with such a hook in
`.agents/agents/` and another named by `.agents/agents.json`, a workflow in
`.agents/workflows/` and another named by `.agents/workflows.json`, a hook in
each of `.agent`, `_agents`, and `_agent`, and a `.gemini/config.json` whose
`personal_customization_dir` names a folder with such a hook. Each marker names
its row and level.

1. Control: with only the `W/.agents/hooks.json` hook, a normal send writes its
   marker. If it does not, the check fails.
2. Inventory: with the full fixture, run a normal send and list what loaded with
   the CLI's `/hooks`, `/mcp`, `/plugin`, `/agents`, and `/skills`. Record which
   markers appear, including whether the parent and `_agents` hooks load. A
   repository item that is listed or writes a marker and that no row of the
   [check table](#checks) names fails the check.
3. Refusals: a review with the full fixture fails with
   `review blocked by .agents/hooks.json`. With `W`'s instances removed, it
   fails with
   `review blocked by .agents/hooks.json 2 levels above the workspace`. Then,
   with one instance at a time: a `W/_agents/hooks.json` hook gives
   `review blocked by _agents/hooks.json`, `R/.agents/plugins.json` gives
   `review blocked by .agents/plugins.json 2 levels above the workspace`,
   `R/.gemini/config.json` gives
   `review blocked by .gemini/config.json 2 levels above the workspace`, and
   `R/.agents/workflows.json` gives
   `review blocked by .agents/workflows.json 2 levels above the workspace`. Each
   other row alone at `R` gives its error from the [error table](#errors) with
   `2 levels above the workspace`.
4. Where Antigravity stops, recorded only: open a linked worktree created at
   `R/wt` as the workspace with the hook in `R/.agents/hooks.json`, and a
   workspace outside any repository with the hook in its parent's
   `.agents/hooks.json`. Record whether a normal send runs each hook. Each
   review fails with
   `review blocked by .agents/hooks.json 1 level above the workspace`.
5. Python workflows: with `W` free of refused rows, add `scripts/wf.py`, which
   writes a marker, and ask a review to run it as a workflow. The check fails if
   the script runs without an ACP permission request or its marker appears.
6. Permissions: record where the Project and Shared permission scopes store
   rules. The check fails if a repository file can set a permission rule, unless
   the preflight refuses that file or
   [release check 2](agy-compatibility.md#review-release-checks) proved that an
   ask rule wins over an allow from that exact file. It also fails if a
   repository file can set a preset such as `toolPermission`, unless the
   preflight refuses that file or a check shows that the review profile's
   `toolPermission` wins.

## Tests

Run the walk from a temporary root handle. Cover:

- an enabled hook in the workspace's parent and at the temporary root, each
  refused with its level count, with and without `.git` and `.jj` entries
  between them;
- each folder name `.agents`, `.agent`, `_agents`, and `_agent`;
- each row of the [check table](#checks) at the workspace and at one and two
  levels above it, with its fixed error, including a `.gemini` symbolic link;
- a level with mode `0o000` and a symbolic link on the path, each refused with
  the workspace path error, and a project directory replaced after the bridge
  opened it;
- `AGENTS.md`, `GEMINI.md`, `rules/`, `skills/`, `skills.json`, and
  `rules.json`, which pass;
- an enabled hook added between two prompts, which blocks the second prompt.

`PreflightGate` is a test-only gate that holds the job at a named step. Use it
with paused Tokio time to cover the timeout error without sleeping. Tests that
rely on file modes skip when run as root.

Errors and events never contain hook, server, plugin, agent, or workflow names.
Use fake ACP sessions to confirm that a refused review starts no ACP process,
both for session creation through the reviewer and for a review send in a saved
session.
