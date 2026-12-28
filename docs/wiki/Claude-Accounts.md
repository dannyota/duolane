# Claude Accounts

On macOS and Linux, duolane can keep more than one Claude Code login and choose
which one the next `duolane claude` launch uses. Each named profile is a
separate Claude Code configuration directory, signed in with Claude Code's own
login. duolane never copies, rewrites, or rotates a Claude credential; only the
monitor's Usage view reads a supported login token to check plan usage.

```bash
duolane accounts login backup
duolane accounts use backup
duolane claude
```

`login` runs `claude auth login` for `default` or a named profile. A named
profile is registered only after the login succeeds; signing in again with the
same name replaces that profile's login. `duolane accounts login default` signs
in to the default login in `~/.claude` without creating a profile directory.
`use` saves the choice for the next launch; it does not change an open session.
`duolane accounts use default` returns to your original login. Without a name,
`login` asks for one (`default` or a profile name) and `use` shows a menu.

After a login, duolane prints the account that signed in. The browser signs in
whichever claude.ai account is already open, so `login` warns when the new
profile holds the same account as another. To add a different account, sign out
of claude.ai or open the sign-in link in a private window, then log in to the
same profile name again.

## See your profiles

`duolane accounts list` shows the account, plan, remaining login time, and plan
usage of each profile and marks the selected one:

```text
   PROFILE   ACCOUNT              PLAN   LOGIN      STATUS          5H           7D         SEEN
 ● default   first@example.com    team   26d left   limited 1h20m   100% 1h20m   64% 3d5h   5m ago
   backup    second@example.com   max    29d left   unknown         -            -

   all accounts: 5H 100% used, 7D 64% used (1 of 2 seen by the proxy)
```

`5H` and `7D` show how much of each plan window is used and the time until it
resets. duolane reads them from Anthropic's responses as they pass through
`duolane serve`, so a profile shows values only after a session used it through
the proxy, and `SEEN` shows how old they are. Sessions not started by
`duolane claude` count as `default`.

`STATUS` shows `available` in green when the newest values are under the limit,
`limited` in red with the time until reset when a window is full, and `unknown`
when the proxy has not seen the account yet. When the selected login is limited,
[switch the running session](#switch-a-running-session) or choose another
profile for the next launch with `duolane accounts use <name>`.

On a terminal, `duolane accounts use` shows the same details in a menu. Move
with the arrow keys, press Enter to select, or press Esc to keep the current
selection.

Plain `claude`, and any launch with `CLAUDE_CONFIG_DIR` set, ignores the
selection. A named launch refuses shell variables that would override the login,
such as `ANTHROPIC_API_KEY` or `CLAUDE_CODE_OAUTH_TOKEN`. Claude Code settings
and managed policies can still change authentication; check `/status` if you use
them.

## When Anthropic refuses the usage check

Anthropic's usage service sometimes answers HTTP 429 while the account still
works. duolane asks once more when the wait is at most 5 seconds. Otherwise the
row shows the numbers the proxy last saw, marked `proxy <age>`, or
`unknown · check throttled` without any.

If you pressed `r` or a refresh button, duolane then sends one very small Haiku
message, about 650 tokens, with that account through `claude -p`, and reads the
current limits from the answer. This needs `duolane serve --intercept`. It is
skipped when the proxy saw the account's numbers in the last 60 seconds, when
your configuration sends Claude model names to Codex, or when managed settings
set a proxy or base URL. The message starts the account's five hour window if
none is open, and its weekly window if the last one has reset. Opening Usage and
the 5 minute checks never send it. If Anthropic answers that the organization
may not use Claude Code, the row reads `access disabled`.

## Switch a running session

On macOS and Linux, a session started by `duolane claude` can move to another
profile without leaving it. Type this at the Claude Code prompt, including when
the current login has run out:

```text
! duolane accounts switch --here --next
```

The `!` prefix runs the command in your shell without a model turn. `--next`
picks the profile after the one this session uses, in `list` order, skipping
profiles that hold the same account or are signed out. Give a name instead to
choose one: `! duolane accounts switch --here backup`. `--here` takes exactly
one of the two and no Claude Code arguments.

duolane checks the target while Claude Code keeps running. If a check fails,
nothing changes and the session continues. Otherwise duolane stops Claude Code,
prepares the profile and its [shared sessions](#shared-sessions), saves the
target as the selection, and starts `claude --resume <session-id>` in the same
terminal and folder. The conversation continues in the same transcript. The
restart keeps `--model`, `--permission-mode`, `--add-dir`, and
`--dangerously-skip-permissions` from the original launch; other flags and the
first prompt are not repeated. If a step fails after Claude Code stopped, the
selection stays as it was unless duolane says the target is now selected, and it
prints `duolane claude --resume <session-id>` to continue by hand.

The session must have sent at least one request through the proxy, so duolane
knows its session ID. These launches cannot switch in place: `-p` or `--print`,
Claude Code subcommands, `--worktree` or `-w`, an option duolane does not
recognize, an explicit `CLAUDE_CONFIG_DIR`, input or output that is not the
terminal, and any launch while `duolane intercept setup` values are saved in the
Claude Code user settings. Plain `claude` in gateway mode or through intercept
setup is not a `duolane claude` session. An unrecognized option on an
interactive launch, or saved setup values, make the launch print
`note: switching in place disabled:` with the reason. A session can still switch
into a profile whose settings hold setup values; the new session then cannot
switch again. Use the manual switch below for sessions that cannot switch in
place.

In the monitor of `duolane serve`, select a session row in Overview and press
`s` to switch that session. The confirmation opens in Usage and names the
project, session ID, and target profile. It proposes the suggested (`★`) profile
when it qualifies, or else the next one after the session's profile, skipping
profiles with the same account and signed-out or expired logins. Press `n` for
another target, Enter to switch, or Esc to cancel. Any prompt or recovery
command after the stop appears in the session's own terminal. An attached
`duolane monitor` cannot switch sessions.

### Warn before the limit

On macOS and Linux, a hook can tell you when the session's profile reaches 80%
of a plan window. Add it to the Claude Code user settings:

```json
{
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {
            "type": "command",
            "command": "duolane accounts quota-hook",
            "timeout": 15
          }
        ]
      }
    ]
  }
}
```

It names the command that switches to a profile with room, when it finds one. It
repeats after 20 minutes, a 5 point rise, or a new limit, and stays silent
outside a session started by `duolane claude`. It only warns; you run the
switch. Register it for `UserPromptSubmit` instead to have Claude mention the
warning too.

## Resume a session under another account

To switch a session that cannot switch in place, quit Claude Code and switch
from a plain terminal in the same project:

```bash
duolane accounts switch backup
```

`switch` saves the new selection and runs `duolane claude --continue`, which
loads the most recent session in the current directory. `--next` picks the next
profile in `list` order that holds a different account, and no name shows the
menu. If several sessions share the project, resume one by ID instead:

```bash
duolane accounts switch backup -- --resume <session-id>
```

Arguments after `--` go to Claude Code. If the launch fails and the target is
still selected, retry `duolane claude` with the same arguments, adding
`--continue` if `switch` added it. If the selection changed or cannot be read,
run `duolane accounts switch <target>` again with the same Claude arguments,
keeping `-- <claude args>` if present. `switch` refuses when `CLAUDE_CONFIG_DIR`
is set, and asks first when run inside a Claude Code session or an IDE terminal
that sets `CLAUDECODE`.

The first interactive launch of a new profile runs Claude Code's first-run
setup, which can ask you to choose a login method even though the profile is
signed in. Choose the Claude subscription and sign in to the same account, in a
private window if the browser holds another one. This happens once per profile.

## Shared sessions

Every named launch, including an in-place switch, links five session folders of
the profile to the same folders in `~/.claude`, without asking: `projects/`
(transcripts and project auto memory), `file-history/` (`/rewind` checkpoints),
`plans/`, `tasks/`, and `paste-cache/`. A session started under `default` or any
profile can be resumed under any other, with the same session ID, and `/rewind`
keeps working after a switch. A resumed session sends its history under the
account it continues on, so add only accounts that may see all your projects.

The first launch of a profile with this version moves its existing session data
into `~/.claude`. Identical files merge. When both sides hold a different file
at the same path, `~/.claude` keeps its copy, and the profile's copy moves to
`<profile>/.duolane-config/backups/session-migration-<id>/` with a warning. An
unsafe path, such as a foreign symlink, a world-writable folder, or `~/.claude`
pointing into the profile, stops the launch before anything changes.

Prompt recall (the up-arrow history in `history.jsonl`) stays per profile,
because Claude Code does not read that file through a link. Close the previous
Claude Code process before you resume the same session elsewhere. Named launches
accept `--worktree`, `-w`, and `CLAUDE_CODE_PROJECT_DIR_NAME`; a `--worktree` or
`-w` launch cannot switch in place. The
[shared session design](https://github.com/dannyota/duolane/blob/HEAD/docs/design/shared-session-data.md)
lists the checks and the migration.

## Shared user configuration

Before each named launch, including an in-place switch, duolane brings your
configuration from `~/.claude` into the profile. It copies `settings.json`,
`CLAUDE.md`, `keybindings.json`, `statusline.sh`, and the top-level `mcpServers`
of `~/.claude.json`. It links `agents/`, `commands/`, `rules/`,
`output-styles/`, `themes/`, `workflows/`, `hooks/`, `local-marketplace/`, and
each entry of `skills/` except `synced` and names starting with `.`. Nothing is
shared when `CLAUDE_CONFIG_DIR` is set.

Every named profile uses the plugins in `~/.claude/plugins`. Install and remove
plugins once, with `duolane accounts use default` or plain `claude`. Removing
one in any profile removes its files for all. Sign in to a plugin's MCP server
once per profile. Set `CLAUDE_CODE_PLUGIN_CACHE_DIR` to use another folder.

Make global edits in `~/.claude` and `~/.claude.json`. A copied file changed
inside a profile session is replaced at the next launch, with a warning and a
backup; edits in a linked directory reach `~/.claude` directly. The
[shared configuration design](https://github.com/dannyota/duolane/blob/HEAD/docs/design/shared-claude-config.md)
lists the checks and the one-time migration.

## Files

| Path                                          | Holds                                    |
| --------------------------------------------- | ---------------------------------------- |
| `~/.config/duolane/claude-accounts/<name>/`   | The profile's Claude Code config         |
| `~/.config/duolane/claude-accounts/.selected` | The selected name, or `default`          |
| `<profile>/projects` and the other four       | Links to the same folders in `~/.claude` |
| `<profile>/.duolane-config/backups/`          | Files set aside by migrations            |

To delete a profile, run `duolane accounts remove <name>`. It asks for
confirmation, signs the profile out with `claude auth logout`, deletes its
directory, and returns the selection to `default` if that profile is still
selected. It removes the profile's links without following them, so the shared
folders in `~/.claude` stay in place. Close any Claude Code session that uses
the profile first. The effect of logout on another profile signed in to the same
account has not been verified. The
[account selection design](https://github.com/dannyota/duolane/blob/HEAD/docs/design/claude-accounts.md)
describes the checks and limits.
