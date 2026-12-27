# Security

A web page or a network host must not be able to use the owner's logins through
duolane. duolane attaches the Codex or Google login to requests it accepts, so
reaching its port from a browser or the network must not be enough.

## Trust boundaries

| Actor                                   | Treatment                                         |
| --------------------------------------- | ------------------------------------------------- |
| Claude Code on the same machine         | Trusted client                                    |
| A web page in the owner's browser       | Untrusted, and able to send requests to loopback  |
| A process running as the owner          | Accepted risk: it can already read the Codex file |
| Another OS user or a sandboxed process  | Blocked only when an inbound token is set         |
| A host on the network                   | Untrusted, and reaches duolane only on a set bind |
| Anthropic, OpenAI, and Google endpoints | Trusted for auth, not for response size or shape  |
| Model output and tool results           | Untrusted text                                    |

## Inbound requests

A bind address is loopback when its canonical IP is a loopback address. This
includes `127.0.0.0/8`, `::1`, and `::ffff:127.0.0.1`.

1. The default bind address is `127.0.0.1`.
2. Any configured inbound token has at least 32 characters. A configuration file
   that exists but is not valid JSON of the expected shape stops startup, so a
   syntax or type error cannot silently drop the token. duolane refuses to start
   on a non-loopback address without a token. Inbound traffic is plain HTTP,
   including the token and the Claude login, so such a bind is supported only on
   an encrypted path such as an SSH tunnel, WireGuard, or a TLS-terminating
   proxy. duolane prints this warning at startup.
3. On a loopback bind, the `Host` header must be present once and its host must
   exactly match `localhost`, `127.0.0.1`, `[::1]`, or the literal bind address,
   ignoring case. Any port is allowed. Prefix and suffix matches are forbidden.
4. Additional exact hosts can be configured for a local tunnel or reverse proxy,
   through `DUOLANE_ALLOWED_HOSTS` or `allowedHosts`. Each entry is a bare host
   name or a bracketed IPv6 address, with no port, scheme, path, or trailing
   dot. Configuring one requires an inbound token. A reverse proxy that rewrites
   `Host` to a loopback name looks local to these rules, so it must sit behind
   the token too.
5. Any request with an `Origin` header is rejected. duolane sends no CORS
   headers and answers no preflight.
6. `POST` routes that take JSON require the media type `application/json`, and
   reject a missing type. Parameters such as `charset` are allowed.
   `/v1/audio/transcriptions` accepts only `multipart/form-data`, and
   `/v1/images/edits` accepts either type. Multipart is a type browsers can send
   cross-site, so rule 5 is its defense. `GET` and `HEAD` are exempt.
7. When a token is set, every route except `/healthz` requires it. The token
   travels in the `x-duolane-key` header, because `Authorization` carries the
   Claude login. A bearer token is also accepted for OpenAI-compatible clients;
   when the token arrives in `x-duolane-key`, a bearer value is the Claude login
   and is forwarded. `duolane monitor` sends the configured token.
8. `/monitor` also accepts only loopback peers, and only the loopback `Host`
   names or the literal bind address, never a configured extra host. Remote
   monitoring is unsupported. `duolane monitor` sends the token only to a
   loopback or HTTPS URL.
9. Token comparison reveals neither the token length nor the position of a
   mismatch. The inbound token is removed before a request goes upstream.
10. These checks run before the body is read, on every route except `/healthz`.
    `/healthz` returns no account or request data.

Rejections use the Anthropic error shape and never echo request values:

| Condition                                      | Status |
| ---------------------------------------------- | ------ |
| Bad, missing, or repeated `Host`; any `Origin` | 403    |
| Repeated `Authorization` or `x-duolane-key`    | 400    |
| Missing or wrong token                         | 401    |
| Wrong content type                             | 415    |

## Antigravity collaboration

The opt-in [Antigravity bridge](antigravity.md) has one socket, local to the OS
account, and serves every project directory the owner's clients name. By default
it lets Antigravity act without permission requests (owner, 2026-11-30), so
model output and tool results can drive shell commands and file edits in those
projects; `duolane agy serve --review` brings the permission requests that
Antigravity sends over ACP to the bridge's own terminal. The bridge bounds its
processes, projects, messages, and retained events. Antigravity manages its own
login, tool rules, and terminal sandbox. The bridge rejects every request to
bypass that sandbox in both modes.

### Antigravity review limits

Review turns use [bridge-owned permissions](agy-review-reads.md#review-policy)
independent of the owner's CLI settings. The bridge refuses a review if it
cannot establish that policy before prompting. It approves only verified native
file reads in the workspace and in its repository's linked worktrees. It refuses
other permission requests and fails a review when ACP reports a tool call that
could have run outside that policy.

Repository hooks can execute before the bridge sees a tool request. Repository
MCP servers, plugins, and custom agents can run code or set their own execution
policy when they load. Repository-controlled files are not trusted. Before
starting ACP and before every prompt, the
[workspace preflight](agy-review-preflight.md) refuses a review when the
workspace or any folder above it holds enabled or unreadable hook or MCP
configuration, a plugin, a custom agent, a workflow, or a `.gemini/config.json`.
Configuration outside the checked entries is trusted and out of scope: the
owner's `~/.gemini/` folder, including `AGENTS.md`, `GEMINI.md`, `config/` with
its hooks, MCP servers, plugins, manifests, and plugin sidecars, skills, and
`antigravity-cli/`, and organization-managed configuration. When the home folder
is above the workspace, it is checked like any level, so its `.agents/` and
similar folders, the `.gemini` entry itself, and `.gemini/config.json` are
checked. The bridge rejects model requests to use MCP tools, while Antigravity
can still load and start the trusted extensions. Antigravity evaluates
conflicting rules in the order `Deny > Ask > Allow`
([CLI permissions](https://antigravity.google/docs/permissions?tab=cli)), so the
review profile's ask rules should win over allow rules in other scopes;
[release check 2](agy-release-checks.md#checks) confirms this. These
restrictions apply to review turns in either bridge mode.

The read-only policy governs tool reads. Repository rule text and manifest
paths, such as `@[label](path)` includes and `rules.json` or `skills.json`
entries with absolute, `~`, or `..` paths, can put readable files into the model
context, as they do in every Antigravity session. Antigravity documents no
switch that turns discovery off, and the preflight does not refuse them
([accepted limit](agy-review-preflight.md#limits)). The adapter serves the
Claude Code project, so these are the instruction files Claude Code already
loads for the same repository (owner, 2026-12-18).

The read-only policy governs model tools through Antigravity. It depends on
Antigravity loading the review settings, enforcing permission checks, and
reporting tool activity. It trusts four such reports: a lone `failed` frame
after a denial in the same prompt counts as not run, a native read that fails
without a decision counts as harmless, a native plan update that completes or
fails without a decision counts as harmless, and a denied call that ends
`failed` passes whatever its `rawOutput` says. ACP provides no attestation of
the effective policy. The bridge cannot undo actions already taken, prevent
writes by trusted global extensions or other local processes, or detect
unreported actions. Run the
[review release checks](agy-release-checks.md#checks) before shipping this
policy.

## Session switching

[Switch in place](switch-in-place.md) owns the launch directory, file checks,
and stop-and-resume order. The owner accepts that a command run by Claude Code
on the model's behalf can send `duolane accounts switch --here` (2026-12-04).
Bash tools, hooks, MCP servers, and other owner processes can therefore request
a stop, selection change, and resume under another registered profile or
`default`. The control channel grants no ability to add a profile or supply a
command, path, or Claude argument.

A sandboxed subprocess that receives `HTTPS_PROXY` and can reach the listener
also holds the launch id. It can forge a session header for that launch, causing
a later switch to resume another conversation of the same user. A launch id
correlates requests; it is not a separate credential or proof of which
conversation Claude Code has open. The proxy password still authenticates the
connection as [intercept mode](intercept.md#listener) defines. These risks are
accepted under the single-user threat model in
[ADR 0005](../adr/0005-switch-in-place.md#consequences).

## Credentials

- The Claude login passes through in transit and is never stored or logged.
  [Claude usage access](#claude-usage-access) permits one read-only exception.
- Named Claude profiles share only the items in the
  [shared configuration design](shared-claude-config.md) and the five
  directories in [shared session data](shared-session-data.md). Keychain
  entries, `.credentials.json`, MCP OAuth state, sensitive plugin options, and
  all `.claude.json` members except top-level `mcpServers` stay per profile.
  This includes `oauthAccount`, other account keys, onboarding, project trust,
  local MCP state under `projects`, telemetry identifiers, and unknown fields.
  duolane preserves these members as opaque JSON without interpreting them.
- Prompt recall (`history.jsonl`), running session registries (`sessions/`),
  `shell-snapshots/`, `session-env/`, `debug/`, logs, `backups/`, legacy
  `todos/`, runtime caches, statsig and telemetry state, `agent-memory/`, and
  remote policy caches stay private. Account-synced `skills/synced/`,
  `skills/.trash/`, and the entire profile `plugins/` directory stay private,
  including code caches, native records, runtime data, sensitive options, and
  account-backed downloads. Only the session-data directories in
  [shared session data](shared-session-data.md#shared-items) are shared
  automatically by directory link across profiles.
- Sharing owner-authored executable configuration fits the single-user boundary
  above: each owner uses their own laptop. It creates no isolation from commands
  running as that owner and grants no account access to another OS user.
- An OpenAI API key follows [its storage rules](openai-api-key.md#key-storage).
- The Google login is [borrowed read-only](gemini.md#login) from `agy`.
- The default Codex login, `$CODEX_HOME/auth.json` or `~/.codex/auth.json`, and
  an override file are never deleted, even after a rejected refresh.
- `codex accounts login` and `remove` delete a named account's login, only from
  a terminal and under its locks ([commands](codex-accounts.md#commands)).
- Writes to a Codex login file are atomic, flushed to disk, readable only by the
  user, and write only the token fields and `last_refresh`, which Codex CLI
  defines. They keep every other field, so each re-reads the file.
- `codex accounts list` and `use`, `codex auth status`, `serve` startup, and the
  account reader and `use` of the slice 6d monitor read homes with the
  [store checks](codex-accounts.md#store), print no token, and write at most
  `.selected` and lock files. Live usage may refresh the login in use.
- duolane takes the access token's expiry from its JWT `exp` claim. Without a
  readable claim it assumes one hour, so a stale token ends in a forced refresh.
- duolane processes serialize a refresh with an exclusive lock on
  `auth.json.duolane.lock` beside the auth file, with a 10 second timeout. Under
  the lock, duolane re-reads the file before spending a refresh token.
- duolane writes rotated tokens only if the file still holds the refresh token
  it spent, so a login the Codex CLI changed during the exchange wins, and never
  tokens for another known account ID. The exchange and the write finish even if
  the request is cancelled. A failed write is tried up to three times.
- If the lock cannot be taken, duolane keeps using an unexpired token. After a
  rejected refresh, duolane re-reads the file and uses a token that changed.
  Otherwise it reports that a new `codex login` is needed.
- Compaction state is bound to its account, connection reuse and continuation to
  their account and Codex home, and a change is a cache miss. A request is sent
  only with [the login](codex-accounts-requests.md#account-changes) it was
  translated for. A changed login gets one new translation where the route
  allows it; otherwise, or on a further change, the answer is HTTP 409.

### Claude usage access

Only the [live usage refresh](live-usage.md#claude-profiles) of the interactive
in-process proxy monitor on Unix, whichever trigger in
[when it runs](live-usage.md#when-it-runs) starts it, including the start of the
monitor and the 5 minute card timer, may extract `claudeAiOauth.accessToken` and
non-secret `expiresAt` (Unix milliseconds) and `scopes` from native storage.
`duolane serve` without its monitor (`--no-monitor`, or output that is not a
terminal), `duolane monitor`, `duolane demo`, and `duolane agy serve` never run
it. Transient raw JSON bytes contain unused secrets; selective deserialization
skips them without retaining a JSON tree. Never extract, use, rotate, log, or
persist refresh tokens. Use `zeroize` for compiler-resistant overwrites of owned
input and temporary credential buffers; drop tokens and headers after
completion, fallback, or cancellation. No credential enters captures, snapshots,
or proxy request authentication.

- Resolve the same checked directory used by the profile's status command:
  `default` means `<HOME>/.claude` with `CLAUDE_CONFIG_DIR` removed; a named
  profile uses exactly its checked absolute path. Never search another profile.
  Refuse refresh when `CLAUDE_SECURESTORAGE_CONFIG_DIR`,
  `CLAUDE_CODE_CUSTOM_OAUTH_URL`, or `CLAUDE_CODE_OAUTH_CLIENT_ID` is set,
  including empty values; these can change the source or OAuth namespace.
- On macOS execute `/usr/bin/security` without a shell:
  `find-generic-password -a <account> -w -s <service>`. `default` uses
  `Claude Code-credentials`; named profiles append `-` and the first eight
  lowercase SHA-256 hex characters of the exact config path's UTF-8 bytes.
  Native code NFC-normalizes paths; direct mode supports ASCII paths only.
  `<account>` is nonempty `USER`, else the OS username; lookup failure or a
  value outside `[A-Za-z0-9._-]+` means `claude-code-user`. Never enumerate
  entries or read overflow slots.
- Linux reads `<profile>/.credentials.json`; macOS tries that file only on
  Keychain exit 44 (no item). Other Keychain errors delegate to Claude Code. Use
  checked directory handles without symlink following. Require a regular,
  single-link, owner-owned `0600` file and existing ACL checks; recheck file and
  directory identity around reads. Never repair native state.
- Keychain uses cancellable process groups, closed stderr, and
  [limits](#limits). Reject malformed JSON or duplicate selected keys. Unknown,
  sealed/overflow formats, non-ASCII paths, and other Unix systems use the
  command; Windows Usage stays unsupported.

Storage helpers `zX`/`VX`/`uW` (byte 325919407), `I` (325937784), and `ij`
(327158874) in the [cited binary](live-usage.md#evidence) verify this schema.
[Anthropic documents Linux selection](https://code.claude.com/docs/en/authentication#credential-management).
Linux execution and newer formats remain unverified.

## Upstream connections

- Every client that sends a credential disables redirects and sets a connect
  timeout.
- Requests to a loopback host never go through a proxy.
- Upstream URLs use HTTPS, and WebSocket URLs use WSS. Plain HTTP and WS are
  allowed only for a loopback host, for tests and local development. The Codex,
  Codex images, Anthropic, and Gemini base URL settings are checked at startup
  and may not carry user info, a query, or a fragment.
- TLS uses rustls with the ring provider. HTTP clients verify certificates
  through the operating system: the Keychain on macOS, and the system CA bundle
  on Linux, where `SSL_CERT_FILE` and `SSL_CERT_DIR` apply and a missing bundle
  stops startup. The WebSocket client uses the system roots, honoring those
  variables, plus the bundled Mozilla roots. A private CA for a TLS-inspecting
  proxy therefore belongs in the Keychain on macOS.
- duolane never decompresses upstream data.

## Limits

| Resource                            | Limit                     |
| ----------------------------------- | ------------------------- |
| Anthropic Messages request body     | 64 MiB                    |
| `/v1/responses` and chat request    | 16 MiB                    |
| Image generation request            | 256 KiB                   |
| Image edit request                  | 64 MiB                    |
| Transcription request               | 26 MiB                    |
| Inbound header read timeout         | 30 seconds                |
| Open inbound connections            | 128                       |
| Buffered upstream response          | 64 MiB                    |
| Image response                      | 128 MiB                   |
| Transcription response              | 1 MiB                     |
| One upstream SSE or WebSocket frame | 8 MiB                     |
| Pending Codex HTTP function calls   | 64 calls, 8 MiB total     |
| Committed Codex HTTP call IDs       | 1,024 IDs, 1 MiB total    |
| Codex HTTP arguments per function   | 5,000,000 bytes           |
| Upstream connect timeout            | 15 seconds                |
| Wait for Claude response headers    | 15 minutes                |
| Wait for Codex or Gemini headers    | 5 minutes                 |
| Idle time between streamed bytes    | 5 minutes                 |
| Monitor text per field              | 1 KiB                     |
| Monitor recent requests             | 200                       |
| Monitor per-session usage entries   | 1,000, for 24 hours       |
| Session state entries               | 10,000                    |
| Idle Codex WebSockets               | 2,048                     |
| Codex base instructions template    | 256 KiB                   |
| Codex token exchanges remembered    | Newest 64 per Codex home  |
| Idle Codex homes kept open          | 4 most recently used      |
| Logged string                       | 4,000 bytes               |
| Log file before rotation            | 20 MiB, keeping 5 rotated |
| Error capture                       | 256 KiB per file          |
| Error captures kept                 | Newest 200, up to 7 days  |
| Claude plan usage profiles          | 64                        |
| Claude plan usage file              | 64 KiB                    |
| Claude credential input / HTTP body | 64 KiB each               |
| Claude credential lookup            | 5 seconds each            |
| Claude usage HTTP connect / total   | 5 / 10 seconds            |
| Claude usage fallback child         | 60 seconds                |
| Shared `settings.json`              | 1 MiB                     |
| Other shared file copy              | 1 MiB each                |
| Native `.claude.json` input/output  | 8 MiB each                |
| Copied-file hash metadata           | 64 KiB                    |
| Session-data migration depth        | 16 directories            |
| Session-data migration entries      | 50,000 per launch         |
| Session-data migrated file size     | 256 MiB                   |
| Session-data migration lock wait    | 30 seconds                |
| Profile removal depth               | 128 directories           |
| Launch session file                 | 64 bytes                  |
| Other launch control files          | 512 bytes each            |
| Launches with a remembered session  | 64                        |
| Quota hook standard input           | 1 MiB, 2 seconds          |
| Quota hook account checks           | 8 seconds total           |

An error capture larger than its limit keeps valid JSON: an oversized field
becomes its byte count and a prefix. `DUOLANE_LOG_VERBOSE` lifts the logged
string limit, and opt-in traffic captures have no total size limit, because the
owner turns both on for debugging. A streamed Claude response has no total size
limit, because duolane forwards it without buffering. The limit on idle time
between bytes still applies. Text is truncated on a character boundary.

The idle Codex WebSocket limit is lower when descriptors are short: at most half
of what the soft open-file limit leaves after the
[intercept listener](intercept.md#listener) deducts its 192 descriptors and two
per slot of its pools. Sockets in use are not counted.

## Local paths

These rules apply to every directory on a path that the account store's checked
traversal resolves, and to each file that a design linking here names. Other
reads keep the checks that their own design states.

- Owner: the current user. Ancestor directories, the ones above the last
  directory duolane opens such as `/` and `/Users`, may also belong to root.
- Safe mode: no group or other write bit, with two exceptions. A path owned by
  the current user may have the group write bit when its group is the process's
  real group ID (`getgid()`), normally the user's primary group (owner,
  2026-12-07); a path owned by root never gets this exception. An ancestor
  directory with the sticky bit that belongs to root or the current user may
  have any write bits, as `/tmp` does. A regular file has no setuid, setgid, or
  sticky bit. Special bits on directories are not checked, so setgid ones pass.
- Symlinks: a symlink that a design allows is judged by its owner only, as that
  design states. The safe mode applies to the directory or regular file that
  duolane opens.
- ACL: on macOS, an extended ACL may hold only deny entries. Linux ACLs are not
  read. When a Linux path has an access ACL, its group bits show the ACL mask
  ([acl(5)](https://man7.org/linux/man-pages/man5/acl.5.html)), so a named entry
  that grants write passes when the group write exception above applies. Only
  the owner or root can add one, so this is accepted under the single-user
  threat model.

One predicate decides the safe mode from the path's type, owner, group, and
mode, whether it is an ancestor, and the process's real user and group IDs.
Tests pass fake IDs to it, because a hermetic test cannot rely on creating a
path whose group is not the process's group. A design that requires a stricter
mode for a path, such as `0700` for a profile root or `0600` for a credential
file, keeps that rule.

Ubuntu gives each user a private primary group, and `pam_umask` then copies the
owner bits of the umask to the group bits, so `022` becomes `002`
([pam_umask(8)](https://manpages.ubuntu.com/manpages/noble/man8/pam_umask.8.html)).
Paths that the owner or Claude Code creates there are `0775` or `0664`, and only
the owner is in their group. On macOS the primary group is usually `staff`,
which every local user shares. Group write by `staff` is accepted under the
[single-user threat model](#trust-boundaries).

## Stored data

- Traffic capture is off by default and warns when enabled, because it stores
  conversation content. It stores only redacted JSON events, never raw upstream
  bodies.
- Logs and captures are readable only by the user.
- Traffic captures replace image payloads, `encrypted_content`, and duolane
  signatures with a length marker, and keep Anthropic signatures. An image
  source without a `media_type` is still redacted, because capture runs before
  validation. An image field keeps its object shape, with each data URL inside
  it replaced.
- Under a credential key name, the whole value is replaced whatever its type.
  Header names, body keys, and query parameters share one matcher, which also
  covers names ending in `token`, `secret`, or `password`.

Launch session ids, current profiles, and switch requests live only in the
[launch control channel](switch-in-place.md#control-channel). That design owns
their checks and lifetime.

## Terminal output

Text from requests, models, and upstream errors has control characters removed
before it reaches the terminal.
