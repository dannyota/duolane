---
name: agy-review
description:
  Get an independent review or a second opinion from Antigravity (Gemini,
  Claude, and other models it offers) on a design, an architecture, code, or a
  UI, through the duolane bridge. Use only when the user asks for a review, an
  audit, or a second opinion from another model, not for other Antigravity work
  such as writing code or tests.
---

# Review with Antigravity

Hand the review to the `duolane:agy-reviewer` subagent with the Agent tool, so
the long reply stays out of this conversation. Give it a self-contained brief:

- what to review, as file paths in this project; the subagent expands a
  directory into files, and a review reads only the files the brief names;
- what to judge, for example correctness risks, security, simplicity, product
  gaps, documentation gaps, or UI and UX;
- the model, when the user named one;
- the reasoning effort, when the user named one;
- the output wanted: ranked findings with severity, file and section, problem,
  scenario, and one concrete fix.

For several independent reviews, start one subagent per review in the same
message; each uses its own Antigravity session.

## Models

- `gemini-4-carbon`: deep design and code review; slower, often 5 to 10 minutes.
- `gemini-4-neon`: the hardest reasoning, UI and UX, readable reviews; a few
  minutes.
- `gemini-helium`: quick checks and small, focused reviews; offered on every
  plan. `gemini-4-hydrogen` is the older alternative.
- `claude-opus-5-5` or `claude-sonnet-5-5`: an opinion from another model
  family; needs a paid Google AI Pro, Ultra, or Enterprise plan.

The models a session offers are its `model_options`; the subagent uses only
those. Antigravity's [models](https://antigravity.google/docs/models) page lists
which plan offers which model. When the brief names an effort, the subagent
passes that request. The bridge uses it if offered, otherwise lowers it within
`low < medium < high < xhigh < max`, never raising it. Report actual `effort`
and any `requested_effort` from status. Unknown unoffered levels or no eligible
lower level still fail as `effort not offered`. When the brief names no effort,
it passes `effort: high` only if the session's `effort_options` include `high`
and the turn keeps the session's current model; otherwise it omits `effort`.

## Before acting on a review

Check every finding against the code or the live system before changing
anything. A quota notice is not a review, including when an older bridge calls
it `completed`. A `quota_exhausted` failure carries the reset in
`quota.reset_time`; `quota_unconfirmed` means the warning could not be confirmed
against account usage. Report either without automatically retrying or switching
models. Reviewers can be wrong about behaviour they did not observe. Report
which findings you confirmed and which you could not.

## Limits

- Needs duolane 0.27.0 or later for both the adapter and the running
  `duolane agy serve`. If a tool is missing, or a review fails with a version
  restart message (`restart duolane agy serve`,
  `restart this client, or run /mcp in Claude Code to reconnect`, or
  `restart duolane agy serve and this client`), `agy request failed`, or a
  rejected `wait_secs`, follow the restart message or tell the user to check
  `duolane --version`, upgrade, and restart `duolane agy serve`.
- The subagent sends review turns with `review_policy: "read_only"`. A review
  turn reads named files only: the bridge rejects searches, commands, edits and
  every other request. It refuses to start while the workspace or any folder
  above it holds enabled hooks or MCP servers, plugins, custom agents,
  workflows, or a `.gemini/config.json`. An error that ends with
  `1 level above the workspace` or `N levels above the workspace` names an entry
  in the folder that many levels above the workspace: tell the user to look
  there. This is not a sandbox: global extensions and Antigravity itself operate
  outside the bridge's tool checks. If the user needs a guarantee that nothing
  in the workspace changes, say so and do not start the review.
- A fixed setup error (`review policy unavailable`,
  `review profile cleanup failed`, or `review blocked by ...`) or `stop_reason`
  `review_policy_violation` means an incomplete review. Report it without
  retrying and without using ordinary session tools. After an upgrade, restart
  `duolane agy serve` and reconnect the adapter.
- Only the project this Claude Code session was started in is reachable. To
  review another directory, the user runs `duolane agy` there or passes
  `--workspace PATH`.
