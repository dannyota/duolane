# Claude Code plugin

The `duolane` Claude Code plugin gives every Claude Code session on a machine
the Antigravity tools, a hook that reports when a task ends, and the know-how to
use them, from one install. It replaces the manual `claude mcp add` step and the
usage notes that otherwise travel by hand. The
[Antigravity design](antigravity.md) owns the bridge and its tools; this
document owns what the plugin ships and how it stays in step with the `duolane`
binary.

## Approaches

The owner chose a plugin in this repository (owner, 2026-11-30).

- Plugin in this repository, chosen: the repository is its own marketplace, so
  one repository, one review, and one version cover the binary and the plugin.
- Separate plugin repository, rejected: a second place to review and release,
  and versions drift apart.
- Instructions only, replaced: the MCP server instructions and the wiki stay,
  but they cannot register the server, give a reusable review flow, or keep a
  long review out of the main conversation.

## Contents

The plugin lives in `plugin/`, and `.claude-plugin/marketplace.json` at the
repository root lists it with the source `./plugin`. Both the marketplace and
the plugin are named `duolane`. The plugin holds:

- `.claude-plugin/plugin.json`: name, description, author, and a `version` equal
  to the crate version in `Cargo.toml`.
- `.mcp.json`: one stdio server, `agy`, that runs `duolane agy mcp` with `env`
  `{"DUOLANE_AGY_TASK_HOOK": "1"}`, which tells the adapter that the task-end
  hook is installed ([instructions](agy-notify.md#instructions)). It takes the
  project from `CLAUDE_PROJECT_DIR` as the adapter already does. Its tools
  appear as `mcp__plugin_duolane_agy__<tool>`.
- `hooks/hooks.json`: one `PostToolUse` hook that runs `duolane agy notify`
  after `agy_send_message` and `agy_send_review` and wakes the session when the
  task ends. The [reporting design](agy-notify.md#task-end-hook) owns why each
  value is set and what happens when Claude Code settings disable hooks. The
  file is exactly the object shown after this list.
- `skills/agy-review/SKILL.md`: how to get an independent review or a second
  opinion from Antigravity. Claude loads it when a request asks for one, and
  `/duolane:agy-review` runs it on demand. The skill hands the review to the
  `duolane:agy-reviewer` subagent, so a long reply stays out of the main
  conversation. It covers which model fits which review, a prompt template, one
  session per parallel review, and checking every finding against the code
  before acting on it. It describes the
  [read-only review policy](agy-review-reads.md#review-policy) for model tools
  and the [limits on enforcement](security.md#antigravity-review-limits).
- `agents/agy-reviewer.md`: a subagent that runs one review and returns a short
  ranked summary with what it checked. Its tools are exactly `Read`, `Grep`,
  `Glob`, and the plugin's `agy_create_review_session`,
  `agy_get_review_session`, `agy_send_review`, `agy_get_status`, and
  `agy_cancel`. Use the review session tools to create or open a session, then
  send with `review_policy: "read_only"`. Its brief directs native file reads by
  absolute path in the workspace and verified linked worktrees, and forbids
  searches, shell commands, edits and credential access. The reviewer expands
  any directory in a brief into files with `Glob` and names each file by its
  absolute resolved path. If the brief needs filesystem containment, the
  reviewer stops before sending and explains that global extensions and
  Antigravity itself operate outside the bridge's tool checks. It picks the
  model from `model_options` and passes it on every turn. If the brief names an
  effort, it passes that request; the bridge may lower it to a supported level
  and reports actual `effort` alongside `requested_effort`. The reviewer reports
  a downgrade. Otherwise it passes `effort: high` only when the session's
  `effort_options` include `high` and the turn keeps the session's current
  model, and omits `effort` otherwise. It waits with `wait_secs` and
  `include_events: false`. A truncated result or a terminal status other than
  `completed` is an incomplete review. Report fixed review setup errors and
  `review_policy_violation` as incomplete reviews. On `quota_exhausted`, report
  the reset when present. On `quota_unconfirmed`, report that the quota warning
  could not be confirmed. The reviewer never retries or switches models
  automatically. The subagent spot-checks findings and summarizes with its own
  `model: sonnet` default. Antigravity uses the selected review model.
  `make plugin` checks the subagent model field. The hook skips the reviewer's
  sends, so its waits stay its own.

```json
{
  "hooks": {
    "PostToolUse": [
      {
        "matcher": "^mcp__plugin_duolane_agy__agy_send_(message|review)$",
        "hooks": [
          {
            "type": "command",
            "command": "duolane agy notify --help >/dev/null 2>&1 || exit 0; exec duolane agy notify --timeout-secs 86340",
            "asyncRewake": true,
            "timeout": 86400
          }
        ]
      }
    ]
  }
}
```

The plugin needs a `duolane` adapter and running bridge on macOS or Linux.
Review tools first shipped in 0.15.0. The read-only policy, event-free wait, and
busy session metadata need an adapter and bridge of 0.27.0 or later. The hook
needs `duolane` 0.25.0 or later on Claude Code's `PATH` to report. An older
binary keeps the wait advice and the hook stays silent
([version skew](agy-notify.md#version-skew)). The hook also needs Claude Code
with `asyncRewake`, observed in 2.1.341. Update the binary separately from the
plugin and start the bridge separately.

### Mixed versions

The adapter maps `agy_create_review_session` to wire op `create_review` and
`agy_get_review_session` to `resume_review`. The two tools use the same inputs
and return the same metadata as their ordinary session counterparts. The bridge
uses the [review preflight](agy-review-preflight.md) and
[profile](agy-review-reads.md#review-process) for both. An older adapter rejects
the new tool names. An older bridge rejects the new op values before starting
ACP. The legacy `create` op is a unit variant and can accept extra fields, so
adding a field cannot protect session creation.

The adapter accepts `review_policy: "read_only"` on `agy_send_review`. The
adapter and CLI include it in every wire review send. Older adapters and bridges
reject the unknown field for the `send_review` struct variant. New bridges
enforce the policy on legacy review sends that omit the field. On any rejection
due to version skew, tell the user which component to upgrade and restart. The
skill and reviewer do not fall back to ordinary session tools or retry a send
without the policy field.

The adapter advertises `agy_get_quota` and describes `include_events: false` for
a terminal result and `include_prompt: true` for manual takeover. It explains
`quota_exhausted` and `quota_unconfirmed`. If a status field is rejected, read
the task again with `agy_get_status` and the full UUID, omitting the new fields,
and pass each reply's `next_cursor` as `cursor` on the next wait so a wait
returns only new events. A status retry never resends the task. This applies in
the main session and in the reviewer. The hook matches the two send tools and
its report requires only the UUID.

For other unsupported requests, or to use the new status fields, upgrade
`duolane`, reconnect the adapter through `/mcp` or restart its Claude Code
session, and restart `duolane agy serve`. Read retained tasks through the
compatibility path before restarting the bridge, which drops their state.

## Install and update

```text
/plugin marketplace add dannyota/duolane
/plugin install duolane@duolane
```

Claude Code treats a server registered in any scope that runs the same command
as a duplicate and keeps the registered one, whatever its name. After installing
the plugin, find the hand-made registration's scope with `claude mcp get <name>`
and remove it from that scope, for example `claude mcp remove agy --scope user`,
open a new session, and check that `/mcp` lists `plugin:duolane:agy`; the
plugin's subagent names only the plugin's tools. Install the plugin once,
through the default configuration: named Claude profiles
[use the same plugins](shared-claude-config.md#plugins). A `CLAUDE_CONFIG_DIR`
you set yourself keeps its own. Updates follow the plugin version: a release
bumps it with the crate version, and `/plugin` or
`claude plugin update duolane@duolane` fetches it; an open session takes it
after `/reload-plugins` or a restart.

## Checks

An offline check runs in `make check` and in the CI `gates` job. It fails unless
the marketplace is named `duolane`, has `owner.name`, and lists one plugin named
`duolane` with `source` `./plugin`; the plugin manifest is named `duolane` and
has `description`, `author.name`, and a `version` present and equal to the crate
version; `.mcp.json` declares exactly the `agy` server with `command` `duolane`,
`args` `agy`, `mcp`, and `env` exactly `{"DUOLANE_AGY_TASK_HOOK": "1"}`;
`hooks/hooks.json` parses, with no duplicate key, to exactly the object above,
and `agy_send_message` and `agy_send_review` are adapter tools; the skill and
the subagent exist at their default paths with valid front matter; and the
subagent's `tools` are exactly the set above, each MCP name one of the adapter's
tools. Test a new plugin against a 0.26.0 adapter and a new adapter against a
0.26.0 bridge. Assert that they reject protected session creation and lookup
before any ACP child starts, using a fake `agy` launch marker. Test the send
field against both old components too. Verify the new pair uses preflight and
the review profile and that ordinary session creation still works. The release
checklist bumps the plugin version with the crate version.

## Unverified

Claude Code's documentation does not say whether a plugin's MCP `command` is
resolved on `PATH` or which directory the server starts in; the adapter takes
its project from `CLAUDE_PROJECT_DIR`, not from its working directory. The hook
command has no such gap: the
[hooks reference](https://code.claude.com/docs/en/hooks) runs a command without
`args` through `sh -c` with Claude Code's environment. A live install before the
release that first ships the plugin checks that `/mcp` shows the server
connected; that the reviewer, run in a known project, creates a session there
and asks Antigravity to return the content of a marker file only that project
has, and the result matches the file, so the adapter serves the right project;
and that a review turn whose request to change a file is refused leaves the
files unchanged. A live install before the release that first ships the hook
checks that an idle session that started a task with `agy_send_message` wakes
with the report line when the task ends, and that a review through the
`agy-review` skill wakes nothing.
