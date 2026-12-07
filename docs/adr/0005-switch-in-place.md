# ADR 0005: Switch a session to another profile in place

Status: accepted 2026-12-04 by the owner, amended 2026-12-07.

## Context

A Claude session that runs out of usage stops until its plan resets.
[Switch and resume](../design/claude-accounts.md#switch-and-resume) starts a new
`duolane claude` under another profile, but the user has to leave the session,
find its id, and run the command in the right directory. The owner asked for one
action that moves the session that ran out to another profile and resumes the
same conversation in the same terminal (owner, 2026-12-02; issue #152).

On Unix, `duolane claude` replaces itself with Claude Code through `exec`, so
once Claude Code runs nothing of duolane is left in that terminal to restart it.
The [credential rules](../design/security.md#credentials) forbid duolane from
reading a login, and the [Claude route](../design/architecture.md#claude-route)
keeps the client's `Authorization` header and is byte-exact outside converted
thinking blocks ([invariants](../design/architecture.md#invariants)), so the
proxy cannot move a session to another login by rewriting its requests.

Claude Code resumes a conversation by id with `claude --resume <session-id>`,
and a session id is a UUID
([CLI reference](https://code.claude.com/docs/en/cli-reference)). It names the
current session in the `x-claude-code-session-id` request header and a subagent
in `x-claude-code-agent-id`
([gateway compatibility](https://code.claude.com/docs/en/llm-gateway-protocol)).
Intercept mode terminates TLS for `api.anthropic.com`
([ADR 0004](0004-intercept-mode.md)), so the proxy can read those headers.

## Decision

- On Unix, `duolane claude` supervises Claude Code as a child instead of
  replacing itself with it. Without a switch, the launch keeps its arguments,
  environment, terminal, signals, and exit status. Other platforms keep the
  existing launcher and have no switch in place.
- Each interactive launch has a random 128-bit id. It travels in the proxy user
  name, which ends at the listener, and in `DUOLANE_LAUNCH` for commands run
  inside the session.
- On every intercepted message request with a launch id, before it is sent to
  the Claude or Codex route, the proxy reads `x-claude-code-session-id` and
  records the latest value for that launch. It ignores a value that is not a
  UUID and a request that carries `x-claude-code-agent-id`. It reads the header
  only and never changes the request.
- The control channel is an owner-only launch directory in the state directory.
  `duolane claude` creates it and removes it on exit; a launch directory whose
  supervisor is no longer running is removed by the next launch. Neither the
  proxy nor `duolane accounts switch --here` creates a launch directory: the
  proxy ignores an unknown launch id, and `--here` fails when the launch
  directory does not exist. The proxy, `duolane accounts switch --here`, and
  `duolane claude` check the launch id, use only a launch directory that is
  owner only and not a symbolic link, and read or write only regular, owner-only
  files of bounded size without following symbolic links. A switch request names
  only `default` or a registered profile; it never carries arguments, paths, or
  a command.
- A switch is started by the in-process monitor's `s` on a session row or by
  `duolane accounts switch --here` inside the session. The owner accepts that a
  command Claude Code runs on the model's behalf can also send `--here` (owner,
  2026-12-04).
- On a switch, `duolane claude` first runs every check that needs no answer: a
  recorded session id that is a UUID, a target that is `default` or a registered
  profile other than the one in use, and the target's launch checks that ask
  nothing. When one fails, it refuses the switch and Claude Code keeps running.
  Otherwise it stops Claude Code and waits for it to exit, restores the
  terminal, prepares shared configuration and shared session data with no
  confirmation prompt, checks the session id is a UUID again, saves the target
  as the selection, and starts `claude --resume <session-id>` in the same
  directory with a fixed list of the original flags. When a check or preparation
  fails after Claude Code stopped, the selection is unchanged, the launch exits,
  and it prints the command that resumes the session by the id checked before
  the stop.
- A design, `docs/design/switch-in-place.md`, will own the rules. It lands with
  the code, together with the changes to the Claude accounts, intercept,
  security, and monitor designs.

## Consequences

- A session that ran out continues on another profile in the same terminal with
  its conversation, and no credential is read or moved.
- Anything that runs as the owner inside or beside the session can switch it:
  Claude Code's Bash tool, hooks, and MCP servers through `--here`, and any
  unsandboxed process through the launch directory. A switch request can stop
  the session, change the selection, and resume under `default` or another
  registered profile, and gives no way to add a profile, pass arguments, or run
  a command. This fits the [single-user threat model](../design/security.md).
- A sandboxed subprocess that can reach the proxy holds the launch id through
  `HTTPS_PROXY`, so it can change the session id the launch records and make a
  later switch resume another conversation of the same user.
- `duolane claude` stays running for the life of the session, so a supervisor
  bug can affect every interactive launch. It must survive the terminal's
  `Ctrl-C` and `Ctrl-\`, stop and reap Claude Code when it receives `SIGTERM` or
  `SIGHUP`, never run two Claude Code processes on one transcript, and leave the
  terminal usable after a stop. Each of these needs a test.
- The conversation continues under another account, with session data shared
  automatically by directory link as [ADR 0007](0007-share-session-data.md) and
  [shared session data](../design/shared-session-data.md) define.
- A session is not switchable when duolane did not start it (gateway mode or
  `duolane intercept setup`), when it runs a Claude Code subcommand, without a
  terminal, with `-p` or `--print`, with an explicit `CLAUDE_CONFIG_DIR`, or
  when [shared session data](../design/shared-session-data.md) or
  [shared configuration](../design/shared-claude-config.md) refuses the launch.

## Unverified behavior

A spike with a disposable profile checks these before the code merges:

- Claude Code sends `x-claude-code-session-id`, and `x-claude-code-agent-id` on
  subagent requests, on intercepted `api.anthropic.com` requests, where
  `ANTHROPIC_BASE_URL` is unset.
- The header changes after `/resume` or `/clear` inside the session.
- Auxiliary requests without `x-claude-code-agent-id` carry the session's own
  id.
- `DUOLANE_LAUNCH` reaches a `!` command and the Bash tool.
- Claude Code flushes its transcript and exits on `SIGTERM`, both at the end of
  a turn and while it waits on the `!` command or Bash tool call that sent
  `--here`.

## Alternatives rejected

- Rewriting the session's login in the proxy. It reads another profile's
  credential and changes the Claude route's `Authorization` header.
- Resuming with `--continue`. With several sessions in one project it can pick
  another conversation.
- Passing `--session-id` at launch so duolane knows the id without reading a
  header. The id names only the first conversation; after the user resumes
  another conversation inside the session, a switch would resume the wrong one.
- A Unix socket per launch. It authenticates only the user id, which an
  owner-only directory already enforces, and macOS limits socket paths to 104
  bytes.
- Starting a switch only from the monitor. It is safer against commands the
  model runs, but the owner chose to keep the command inside the session, which
  works without the monitor open.

## History

- 2026-12-04: proposed with contributor pull request #153. Review added the
  session id rules, the launch directory rules, the switch order, `default` as a
  target, and the spike; the owner accepted that commands run in the session can
  switch it.
- 2026-12-04: accepted by the owner.
- 2026-12-07: [ADR 0007](0007-share-session-data.md) replaced per-project
  transcript consent and linking with automatic directory links for session
  data, removing the post-stop first-link confirmation and per-project refusal.
