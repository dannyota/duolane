# Claude quota hook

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
