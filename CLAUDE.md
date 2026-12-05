@AGENTS.md

## Claude Code specifics

- Discuss with the owner in Vietnamese. Write documents, code, and commits in English.
- Dispatch GPT roles with the Agent tool: `subagent_type` `terra`, `sol`, `astra`, or `luna` from the user-level `~/.claude/agents`, with no `model` override. Those agents have every tool, so a reviewer brief forbids edits and Git. Confirm the family from the model the duolane monitor or log shows for the child's requests, not from the child's own report.
- Dispatch Gemini roles and the Opus and Sonnet stand-ins through the duolane plugin tools `mcp__plugin_duolane_agy__*`. A session is bound to the project where `duolane agy serve` registered it.
- Fall back to the [Codex CLI](instructions/workflow.md#codex-cli-fallback) when direct GPT dispatch fails or the monitor shows a model from another family. Start Fable, or an Opus or Sonnet stand-in the bridge cannot run, from the [routing table](AGENTS.md#roles) with the Agent tool model alias `fable`, `opus`, or `sonnet`.
