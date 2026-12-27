# Troubleshooting

| Symptom                                                         | Check                                                                                                                                                                                  |
| --------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `duolane` is not found, or the version is old                   | Run `command -v duolane` and `duolane --version`. Make sure your new binary is first on `PATH`, then restart the running proxy.                                                        |
| Codex does not have a login                                     | Run `duolane codex auth status`, then `codex login`, or `duolane codex accounts login <name>` for a selected account. Check `CODEX_HOME` and `DUOLANE_CODEX_AUTH_FILE` in the proxy.   |
| `duolane claude` cannot reach intercept                         | Start `duolane serve --intercept`. The wrapper rejects an incompatible proxy or extra CA environment. Clear the conflicting setting for this launch rather than changing system trust. |
| The Codex alias is absent from `/model`                         | Start with `duolane claude --model sol`. Automatic picker injection is skipped when `--settings` or a user or managed lineup takes precedence.                                         |
| Remote Control is unavailable                                   | Don't set a gateway `ANTHROPIC_BASE_URL`. Start with intercept mode instead.                                                                                                           |
| A tool call cannot continue after a backend switch              | Finish or restart the pending step before switching providers.                                                                                                                         |
| The intercept certificate is expired                            | Stop the proxy, run `duolane intercept renew`, then restart the proxy and Claude Code.                                                                                                 |
| `not inside a session started by duolane claude`                | Run `! duolane accounts switch --here ...` inside an interactive `duolane claude` session. For other sessions, quit Claude Code and run `duolane accounts switch <name>`.              |
| `duolane claude did not answer the switch`                      | Look at the session's terminal for a prompt or a `duolane claude --resume <id>` recovery command. If the session is still open, retry once.                                            |
| `note: switching in place disabled:` at launch                  | The reason follows. Remove the unrecognized option, or run `duolane intercept cleanup` if saved setup settings caused it, or switch manually after quitting.                           |
| Gemini answers 400 naming `gemini.enabled`                      | The Gemini route is off. Run `duolane gemini auth login`, then set `gemini.enabled` or `DUOLANE_GEMINI=1`. A keyring-only `agy` login has no file duolane can read.                    |
| Gemini answers 401 `Run duolane gemini auth login, then retry.` | The token file is missing or expired. Run `duolane gemini auth login`, then retry.                                                                                                     |
| Gemini answers 429 without a quota reset time                   | Google refused the request without a quota reset time. duolane reports it once and does not retry; check the message and your account terms.                                           |

## Unsafe directory permissions

On Unix, `duolane serve --intercept` and `duolane claude` reject config paths
that another group or other users can write to, except safe sticky parents such
as `/tmp`. A directory that version 0.6.1 created with mode `0775` under
`umask 0002` now fails only where mode `0700` is required.

Group write is accepted when you own the path and its group is your own primary
group, so the `0775` and `0664` paths that Ubuntu's default `umask 0002` creates
are fine. The `go-w` advice below applies only to write access by another group
or by others.

Remove group and other write permissions from the reported directory only if you
own it and it is meant to be private: `chmod -- go-w <directory>`. If the error
requires mode `0700`, use `chmod -- 700 <directory>` instead. If the directory
is shared, set `DUOLANE_CONFIG_DIR` to a private location with safe parents and
use that same setting for the server and launcher. Do not change permissions
recursively. On Linux, `namei -l` shows each component's permissions if an older
release does not name the rejected path.

If an error says a directory you own lacks owner access, for example mode `0555`
on `~/.config/duolane`, and it is meant to be private, restore it with
`chmod -- u+rwx <directory>`. duolane does not change the mode itself. Older
releases reported this only as `Permission denied (os error 13)`.

See [Connections](Connections.md) for mode setup and
[Configuration](Configuration.md) for paths and ports. Attach the monitor with
`duolane monitor`; logs live in duolane's state directory.

When reporting a problem, include the duolane and Claude Code versions, the
mode, requested model alias, and error code. Remove credentials, prompts,
transcripts, and personal paths. Report suspected vulnerabilities privately
through the
[security policy](https://github.com/dannyota/duolane/blob/HEAD/SECURITY.md).
