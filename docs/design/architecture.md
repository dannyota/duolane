# Architecture

duolane is a local HTTP proxy for Claude Code. Claude Code speaks the Anthropic
Messages API, so duolane accepts that API and picks a backend for each request
from the model name. One session can use a Claude subscription, a ChatGPT
subscription, and a Google plan, and switch between them mid-conversation.

## Routes

| Route                                                  | Purpose                     | Availability   |
| ------------------------------------------------------ | --------------------------- | -------------- |
| `POST /v1/messages`, `POST /v1/messages/count_tokens`  | Claude Code traffic         | Always         |
| `GET /v1/models`                                       | Model discovery             | Always         |
| `GET /healthz`                                         | Liveness                    | Always         |
| `GET /monitor`                                         | Local dashboard snapshot    | Always         |
| `POST /v1/responses`, `POST /v1/chat/completions`      | OpenAI-compatible, Codex    | Off by default |
| `POST /v1/images/generations`, `POST /v1/images/edits` | Images through Codex        | Off by default |
| `POST /v1/audio/transcriptions`                        | Transcription through Codex | Off by default |

The off-by-default routes serve Codex models only and answer HTTP 400 for any
other model.

## Routing

| Requested model                   | Backend   | Behavior                                              |
| --------------------------------- | --------- | ----------------------------------------------------- |
| `claude-*` and the Claude aliases | Anthropic | Transparent passthrough                               |
| Codex model ids                   | Codex     | Translate to the OpenAI Responses API                 |
| Gemini model ids and aliases      | Gemini    | Translate to Gemini `generateContent`, off by default |
| Anything else                     | None      | HTTP 400 that lists the supported models              |

- [Codex](codex.md#model-catalog) accepts hidden API-capable models and unlisted
  `gpt-<version>-<family>` models by exact id without advertising them.
- `terra`, `sol`, `astra`, and `luna`, and their `claude-` forms such as
  `claude-terra`, select Codex before the `claude-*` rule and before any
  auto-review override. Each of the eight names also takes a
  [tier suffix](codex-service-tiers.md), as in `sol-fast`. The eight names and
  their `-fast` forms are advertised. The
  [Codex catalog](codex.md#model-catalog) determines their targets, without
  changing how explicit ids resolve.
- `carbon`, `neon`, `hydrogen`, and `helium`, and their `claude-` forms, select
  Gemini before the `claude-*` rule. The [Gemini route](gemini.md#models) owns
  the ids, and [turning it on](gemini.md#turning-it-on) decides whether they are
  advertised.
- A `[1m]` suffix on a model id is ignored.
- A setting can send `claude-*` and the Claude aliases to Codex instead.
- A setting can override the model of Claude Code's auto-review requests. Those
  requests use the Codex small model when they would go to Codex and no override
  is set.
- A request that continues a message thread is rejected on the Codex and Gemini
  routes, because only Anthropic supports threads.
- Session history never moves a Claude model to another backend. A Codex or
  Gemini request earlier in a session cannot pull the Claude aliases off the
  Anthropic backend.
- Routing ignores login state, so signing in later needs no restart. A backend
  without a login is shown differently on each surface:
  - `duolane models` and the unknown-model error show a hint on how to sign in
    instead of its models.
  - `GET /v1/models` lists its models without a hint.
- `GET /v1/models` answers in Anthropic's format for Claude Code's gateway model
  discovery, which `CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY=1` turns on
  ([gateway protocol](https://code.claude.com/docs/en/llm-gateway-protocol)).
  Claude Code adds only ids that contain `claude` or `anthropic`, so the Claude
  aliases and the `claude-` Codex and Gemini aliases can reach its `/model`
  picker. Discovery needs a gateway credential, so with a claude.ai login it
  does not run: Claude Code 2.1.328 logged
  `[gatewayDiscovery] skipped: no credential` on 2026-11-19.
- Codex models reach the `/model` picker through a
  [`modelPicker`](https://code.claude.com/docs/en/settings-reference#modelpicker)
  lineup, which takes any model id and was seen listing `gpt-6.2-sol` on
  2026-11-19. The four short Codex family aliases come first so they always fit.
  When the Gemini route is on, its four short aliases follow, labeled with the
  model name and `(Gemini)`. The remaining rows are Codex catalog entries with
  `visibility` `list` that duolane advertises, in catalog `priority` order,
  without tier variants such as `-fast`. A row is `model` and `label` only: the
  catalog display name followed by `(Codex)`, or the id when the display name
  holds a control character or is longer than 64 characters. The catalog is
  untrusted: ids must pass the catalog's slug check, the lineup holds at most 20
  rows, and duolane drops it when its JSON exceeds 16 KiB. Without a catalog,
  the remaining rows come from the built-in Codex list, labeled with the id.
  duolane never writes an empty lineup, never sets `behavesAs`, and never edits
  `availableModels`, which can still hide these rows. Intercept mode supplies
  the lineup, as the [intercept design](intercept.md#model-picker) describes.
  With `ANTHROPIC_BASE_URL`, the owner adds it to the user settings.
- Every response a `POST` handler produces carries a `request-id` header, which
  Claude Code records as the transcript `requestId`. duolane keeps an upstream
  value and otherwise sets its own, before the body streams.
- `/monitor` returns wall-clock timestamps, elapsed durations, and computed
  rates, never monotonic clock readings.

## Claude Code agents

`duolane agents setup` writes one Claude Code subagent per Codex family and,
when the [Gemini route](gemini.md#turning-it-on) is on, one per Gemini model, so
a session can hand work to them by agent name. It runs only when the owner runs
it; `serve` and intercept setup never write agents.

- It writes `terra.md`, `sol.md`, `astra.md`, and `luna.md`, and for Gemini
  `carbon.md`, `neon.md`, `hydrogen.md`, and `helium.md`, to the Claude Code
  user agents directory: `$CLAUDE_CONFIG_DIR/agents`, or `~/.claude/agents`.
  Each sets `model:` to the alias, so it follows the model the alias selects,
  and sets no effort. Effort comes from the Agent call or from an `effort:` line
  the owner adds.
- It never replaces a file whose content differs from what it writes, unless
  `--force` is given. It never follows a symlink at an agent file, but follows a
  symlinked `agents` directory or Claude config directory, as dotfile setups
  use. A new file is created only if none exists by then; replacements are
  written to a temporary file and renamed. `--force` and `remove` assume nothing
  else edits the agent files at the same time.
- `duolane agents remove` deletes only files whose content is still exactly what
  setup wrote. It checks all eight names, also when the Gemini route is off.
- The agents reach their model only when Claude Code routes through duolane, by
  `ANTHROPIC_BASE_URL` or intercept mode.

## Antigravity collaboration

[Antigravity collaboration](antigravity.md) is an opt-in MCP connection from
Claude Code to saved sessions in the Antigravity CLI. The connection uses ACP
locally and does not add a model to the HTTP routes or model catalog. Its bridge
is one separate process for all projects, `duolane agy serve`, and the proxy is
unchanged by it. The [Gemini route](#gemini-route) is separate and does not use
the bridge.

## Claude route

duolane relays the original body and headers to `api.anthropic.com` and streams
the reply back. It stores no Anthropic credential. Claude Code keeps using its
subscription login when only `ANTHROPIC_BASE_URL` is set. An
`ANTHROPIC_AUTH_TOKEN` or approved `ANTHROPIC_API_KEY` replaces that login
([gateway docs](https://code.claude.com/docs/en/llm-gateway),
[connection docs](https://code.claude.com/docs/en/llm-gateway-connect.md)).

The relay keeps the original path, query, and body bytes. It removes these
request headers:

- `host`, hop-by-hop headers, and `content-length`, which the client recomputes;
- `accept-encoding`, so Anthropic answers without compression, because duolane
  never decompresses and must not relay a body under a stale encoding; and
- the inbound token header.

It removes hop-by-hop headers, `content-length`, and `content-encoding` from the
response. `anthropic-*`, `request-id`, and rate limit headers reach Claude Code.

## Codex route

duolane translates Messages requests into Responses API requests and translates
the stream back. It uses a login that the Codex CLI stored, in the default Codex
home or in one of several that [Codex accounts](codex-accounts.md) keeps. Every
Codex route resolves that login once per request and keeps it until the response
ends, so a new selection applies to the next request without a restart. A token
refresh writes the rotated tokens back so the Codex CLI keeps working. The
[security design](security.md#credentials) owns the credential rules, and the
[Codex route design](codex.md) owns translation, lanes, retries, and errors.

## Gemini route

duolane translates Messages requests into Gemini `generateContent` requests and
translates the stream back, with the login the Antigravity CLI keeps. The
[Gemini route design](gemini.md) owns the login, translation, and errors.

## Reasoning across backends

Three formats live in Claude Code transcripts, outside duolane:

| Format           | Value                                                                    |
| ---------------- | ------------------------------------------------------------------------ |
| Codex signature  | `duolane:codex:v1:<account tag>:<base64url item id>:<encrypted content>` |
| Gemini signature | `duolane:gemini:v1:<account tag>:<thought signature>`                    |
| Reasoning text   | `<previous_reasoning>\n<text>\n</previous_reasoning>`                    |

The account tag is the first 16 hexadecimal characters of a SHA-256. For the
ChatGPT login it hashes the ChatGPT account id, unchanged since the first
release. For an [OpenAI API key](openai-api-key.md) it hashes `openai-api-key:`
followed by the key, so each key is its own account. Without a known account id
or key, duolane issues no Codex signature. For Gemini it hashes
`gemini-project:` followed by the plan's [project id](gemini.md#login), because
Google ties a thought signature to its project. Each format is frozen from its
first release. A new version adds a new prefix, and duolane keeps recognizing
every released one.

An Anthropic signature is any non-empty signature without a released duolane
prefix.

| Thinking block                  | Sent to Anthropic | Sent to Codex            | Sent to Gemini                          |
| ------------------------------- | ----------------- | ------------------------ | --------------------------------------- |
| Anthropic signature             | Unchanged         | Reasoning text           | Reasoning text                          |
| Codex signature, same account   | Reasoning text    | Encrypted reasoning item | Reasoning text                          |
| Codex signature, other account  | Reasoning text    | Reasoning text           | Reasoning text                          |
| Gemini signature, same account  | Reasoning text    | Reasoning text           | Thought signature on the next tool call |
| Gemini signature, other account | Reasoning text    | Reasoning text           | Reasoning text                          |
| No signature                    | Reasoning text    | Reasoning text           | Reasoning text                          |

A tool call that reaches Gemini without its signature follows the
[thought signature rules](gemini.md#thought-signatures).

An empty block that would become reasoning text is removed. On the Claude route,
if that empties an assistant message, the message keeps one reasoning text block
with empty text, so the conversation stays valid.

## Invariants

1. **The Claude route is byte-exact.** A body with no block to convert is
   forwarded unchanged. A conversion replaces only the bytes of the affected
   blocks. Anthropic binds thinking signatures to earlier content, and rewriting
   earlier messages can cause a rejection, after which Claude Code removes
   earlier thinking from the session
   ([gateway protocol](https://code.claude.com/docs/en/llm-gateway-protocol)).
2. **Conversions are deterministic.** The same history produces the same bytes
   on every turn, so the prompt cache and Anthropic's prefix check keep working.
3. **Encrypted Codex or Gemini reasoning in a duolane signature never reaches
   the Anthropic Messages API.** The Claude route refuses a body it cannot
   parse, a body with duplicate keys in a message or block, and any block that
   still carries a duolane signature after conversion. The transcript that
   Remote Control mirrors in
   [intercept mode](intercept.md#requests-on-the-intercepted-host) is outside
   this rule.
4. **Encrypted reasoning returns only to the account that produced it.**
5. **Stream failures are visible.** An interrupted or incomplete upstream stream
   is never reported as a successful turn, and a tool call with incomplete
   arguments is never reported as complete. A stop at `max_tokens` is reported
   as that stop.
6. **Unsupported content is never dropped silently.** A message content block
   the backend cannot carry produces an explicit marker or an error. Removing
   empty thinking is the only exception. Tool definitions follow the
   [Codex](codex.md#request-translation) and [Gemini](gemini.md#tools) route
   rules instead.

## Live results

Checked on 2026-11-20 with Claude Code 2.1.328 against the owner's accounts:

- A Codex model (`gpt-6.2-sol`) answers through `ANTHROPIC_BASE_URL` and through
  intercept mode.
- One conversation switched from Opus to Sol and back, with a `Read` tool call
  on each turn. Each model saw the other's turns and tool results.
- Prompt caches hit on both sides: the Sol turn read 21,632 cached tokens from
  Codex, and the return to Opus read 34,393 from Anthropic.
- Claude Code sends effort for a Codex model: `--effort low` and `high` reached
  the Codex route.
- A `modelPicker` lineup lists the Codex models in `/model` in the terminal. The
  Remote Control model list on a phone does not show them; `/model <id>` from
  the phone works.
- Not checked: a token refresh, the `originator` and `User-Agent` values, a
  context window overflow, and a switch while a tool call is pending.

Checked on 2026-11-21 with duolane 0.3.0 and Claude Code 2.1.330 through
`ANTHROPIC_BASE_URL`:

- The monitor shows rate, input, and output tokens for Claude requests.
- `luna` resolved to `gpt-6-luna`, the newest Luna in the Codex catalog.
- `sol` ran a `Read` tool call, and `luna` ran a `WebSearch`, both without
  retries.
- Codex accepted gzip request bodies: with `DUOLANE_CODEX_TRANSPORT=http` and
  `DUOLANE_CODEX_REQUEST_COMPRESSION=gzip`, three requests returned 200. With
  `Auto` and `DUOLANE_CODEX_AUTO_WS_MAX_BYTES=1024`, four full-context requests
  went over gzipped HTTP and returned 200.

Checked on 2026-11-22 with duolane 0.4.1 and Claude Code 2.1.330 through
intercept mode and `ANTHROPIC_BASE_URL`:

- Codex accepted the default `originator: duolane` and
  `User-Agent: duolane/<version>`: `sol` and `luna` requests returned 200.
- A streaming request over the context window returned 400 with
  `prompt is too long` in under 3 seconds, for both a 2.6 MB and a 4.7 MB body.
- A non-streaming request over the context window went through Responses Lite.
  Codex answered HTTP 500, duolane retried three times, and returned 503
  `Codex completed without producing output` after about 25 seconds.
- A switch while a tool call is pending works both ways. A `--max-turns 1` turn
  stopped after one model's `Read` call and its result; resuming the session
  with the other model (Sol to Opus, Opus to Sol) answered from that result.
- Not checked: a token refresh. See [unverified behavior](#unverified-behavior).

## Unverified behavior

These inherited assumptions need a live check:

- A live Codex token refresh. duolane refreshes only near expiry and logs no
  refresh event, and forcing one would mean editing the Codex login file.
  Hermetic tests cover the refresh paths.
- Claude Code recording `request-id` as `requestId`.
- Claude Code running web search through a client-side `WebSearch` tool and an
  isolated inner request, which would keep hosted search blocks out of the outer
  transcript. The Claude route logs `hosted_web_search_in_history` if such
  blocks appear.
