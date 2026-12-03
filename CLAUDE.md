@AGENTS.md

## Claude Code specifics

- Discuss with the owner in Vietnamese. Write documents, code, and commits in English.
- Dispatch the implementer and reviewer through the duolane plugin tools `mcp__plugin_duolane_agy__*` (owner, 2026-12-02), as the [roles](AGENTS.md#roles) table says. A session is bound to the project where `duolane agy serve` registered it.
- When the bridge is down, call GPT directly with the Agent tool: `subagent_type` `terra`, `sol`, `astra`, or `luna` from the user-level `~/.claude/agents`, with no `model` override. Those agents have every tool, so a reviewer brief forbids edits and Git. Confirm the family from the model the duolane monitor shows for the child's requests, not from the child's own report.
- Fall back to the [Codex CLI](instructions/workflow.md#codex-cli-fallback) when direct dispatch fails or the monitor shows a model from another family. When GPT is unavailable, start the Claude stand-in from the roles table with the Agent tool model alias `sonnet`, `opus`, or `fable`.
