@AGENTS.md

## Claude Code specifics

- Discuss with the owner in Vietnamese. Write documents, code, and commits in English.
- Start Claude roles with the Agent tool and the `model` alias `opus`, `sonnet`, or `fable`. Those agents have every tool, so a reviewer brief forbids edits and Git.
- When the owner asks for Gemini, use the duolane plugin tools `mcp__plugin_duolane_agy__*`. A session is bound to the project where `duolane agy serve` registered it.
- Check once whether the session runs through duolane: it does when `HTTPS_PROXY` or `https_proxy` is set to the duolane proxy. When neither is set, add no proxy variables and no `env -u` prefixes, and run commands and Claude models directly.
