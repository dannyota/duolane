# Switch in place

When a Claude session runs out of usage, one action restarts it under another
profile in the same terminal and resumes the same conversation by its session id
(owner, 2026-12-02). [Switch and resume](claude-accounts.md#switch-and-resume)
remains for a session that `duolane claude` did not start.

## Approaches

- Supervise the launch, chosen. `duolane claude` keeps running as the parent of
  Claude Code, so it can stop it and start it again under another profile.
- Rewrite the session's login in the proxy, rejected. It would read another
  profile's credential and change the Claude route's `Authorization` header,
  which the [credential rules](security.md#credentials) and the byte-exact
  [Claude route](architecture.md#invariants) forbid.
- Resume with `--continue`, rejected. With several sessions in one project it
  can pick another conversation than the one that ran out.

## Supervised launch

On Unix, `duolane claude` starts `claude` as a child instead of replacing itself
with it.

- The child shares the terminal and the process group of `duolane claude`, so
  the terminal delivers `Ctrl-C`, `Ctrl-\`, `Ctrl-Z`, and window size changes to
  it directly. `duolane claude` catches `SIGINT` and `SIGQUIT` and ignores them,
  and passes `SIGTERM` and `SIGHUP` on to the child.
- The profile lock and directory handles of the launch close before the child
  starts, as they did at `exec`.
- When the child exits, `duolane claude` exits with its status. A child ended by
  a signal ends `duolane claude` by the same signal.
- On Windows the launch keeps its current behavior and has no switch in place.

## Launch identity

Each launch has a random 128-bit id, 32 lowercase hexadecimal characters.

- The proxy user name carries it after a `+`: `duolane+<id>` for the default
  login and `duolane.<profile>+<id>` for a named one. A user name with a `+` and
  anything other than a valid id is refused as a wrong password would be.
  `Proxy-Authorization` ends at the listener, so the id never reaches Anthropic.
- The child gets the id in `DUOLANE_LAUNCH`, so a command run inside Claude Code
  can name its own launch.
- An interactive launch creates `launches/<id>/` in the state directory, owner
  only, and removes it when `duolane claude` exits. A launch is interactive when
  its standard input is a terminal, `-p` and `--print` are absent, and
  `CLAUDE_CONFIG_DIR` is not set.
- For a message request on a connection with a launch id, the Claude route reads
  `x-claude-code-session-id` and writes it to `launches/<id>/session` when it
  changed, off the request path. It writes only into a launch directory that
  already exists and creates nothing. A session id is 1 to 64 ASCII letters,
  digits, or hyphens; another value is ignored. The proxy remembers the last
  session of at most 64 launches.

## Switch request

`duolane accounts switch --here <name>` or `--here --next` asks the launch named
by `DUOLANE_LAUNCH` to switch. In the monitor, `s` on a session row sends the
same request; see
[monitor accounts](monitor-accounts.md#switch-a-session-in-place). Typed as
`! duolane accounts switch --here --next` in Claude Code, it runs without a
model turn, so it works after the account ran out.

1. The command writes the target to `launches/<id>/request` and waits up to 10
   seconds for `launches/<id>/result`.
2. `duolane claude` checks the request every 100 milliseconds. It refuses when
   no session id was recorded yet, when the target is not `default` or a
   registered profile, or when it is the profile in use. `--next` follows the
   `accounts switch --next` rules from the profile in use.
3. On acceptance it answers, waits 300 milliseconds so the answer is read, and
   sends `SIGTERM` to Claude Code. After 5 seconds it kills it.
4. It restores the terminal attributes saved at start and shows the cursor,
   saves the target as the selection, and runs the launch checks again for the
   target, including the first-link confirmation of
   [one transcript per session](claude-accounts.md#one-transcript-per-session).
5. It starts `claude --resume <session-id>` in the same directory. Of the
   original arguments it keeps only `--model`, `--permission-mode`, `--add-dir`,
   and `--dangerously-skip-permissions`; a prompt or session flag is not sent
   again.

When saving the selection or the launch checks fail, `duolane claude` exits with
the error and names `duolane claude --resume <session-id>` to retry.

## Trust

The launch directory is the control channel. It is owner only, like the profiles
whose logins it switches between, so a process that can write a request can
already run `duolane accounts switch`. A request names only a profile, which is
checked against the registry; it never carries arguments, paths, or a command.
Request and result files are bounded to 512 bytes and the session file to 64.

## Unverified behavior

- Claude Code 2.1.333 was not checked to flush its transcript on `SIGTERM` in
  the middle of a turn. A session that ran out has ended its turn, so the
  transcript is complete before the switch.
- `--resume` under another profile was checked through the transcript link with
  a fake `claude`, not with a live account.
