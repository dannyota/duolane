# Antigravity compatibility

These observations and compatibility rules supplement the
[bridge design](antigravity.md).

## Quota notices

Antigravity can send its quota error as assistant text followed by `end_turn`.
Two complete replies were observed on 2026-12-05:

- `⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 70h23m28s.`
- `⚠ Third-party quota reached. Please switch to Gemini models or upgrade your subscription to increase your limits. Resets in 1h50m38s.`

For either exact notice with a numeric hours/minutes/seconds duration, classify
an otherwise successful, text-only prompt as `failed` with
`stop_reason: quota_exhausted`. Preserve the reply for diagnosis. Match the
whole trimmed reply across chunks, within 1 KiB; quoted prose, tool activity,
non-text content, and oversized replies do not qualify. Cancellation and
existing errors take precedence. Never retry or switch models automatically.

This is a narrow compatibility rule, not authenticated error provenance: a model
reproducing the exact standalone notice is indistinguishable. Other quota
wording remains unclassified until verified.

## Antigravity 1.5.22 observations

A new session advertised a `thought_level` select option with category
`thought_level` and current value `high`, beside the `model` and `mode` options.
Setting the model to Gemini 4 Carbon narrowed its options to `low`, `medium`,
and `high`; setting `xhigh` then failed with JSON-RPC `-32602`
(`Thinking level "xhigh" is not offered for model "Gemini 4 Carbon"`). The CLI
`--effort` flag also offers `max`, but ACP does not.

## Antigravity 1.5.19 observations

On macOS, `agy acp --sandbox` negotiated ACP v1 and advertised list, load,
resume, and close. List returned ID, title, `cwd`, and `updatedAt`, and returned
other workspaces despite the `cwd` filter. Two processes ran separate file-read
turns concurrently. Saved resume preserved the earlier turn without replay. Load
replayed agent text. A cancel after the first turn activity returned
`cancelled`. A cancel sent immediately after the prompt was ignored.

The installed account reported Gemini 4 Hydrogen and omitted Gemini 4 Neon.
`session/set_config_option` accepted the model selector's current value. A shell
action produced an `allow_once` permission request. After the native sandbox
rejected the action, Antigravity requested a separate bypass, which DuoLane
rejected. With `--dangerously-skip-permissions`, with and without `--sandbox`,
Antigravity sent no permission request and completed a shell write and a
file-tool write in the workspace.

In a live DuoLane run, one `duolane agy serve` bridge, started outside any
project, served two project directories, and a second bridge was refused. Each
MCP adapter named its project in its instructions and listed and created
sessions only in that project. A task ID and a session ID from the other project
were not found. In the default mode a shell command wrote a file in the project
with no permission request, while a turn in the other project was cancelled, and
the next turn kept the session's history. Claude Code 2.1.332 sent a turn
through `claude-haiku-5-5`, which named the project from the server
instructions, and read the same task through `gpt-6.2-sol` after reopening the
same Claude Code conversation. With `--review`, the bridge screen showed a
permission request with its project, and `A` then `Enter` resolved it. `q` and a
terminate signal each stopped a bridge with exit status 0, removed its socket,
and left no `agy` process; an adapter then reported that no bridge was running.

Claude Code 2.1.332 started a stdio MCP server with `CLAUDE_PROJECT_DIR` and the
working directory both set to the directory Claude Code was launched in.
Launched from a subdirectory of a Git repository, both were that subdirectory,
not the repository root. On macOS, `realpath` returned the on-disk letter case
of a path typed in another case, so a bridge and a client agree on the canonical
path.
