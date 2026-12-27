# Gemini route

The Gemini route translates Messages requests for Gemini models on the owner's
Google plan login, the one the Antigravity CLI (`agy`) uses.
[ADR 0002](../adr/0002-claude-and-codex-only.md) records the decision and its
risk. [Architecture](architecture.md#routing) owns routing and the reasoning
formats, and [Security](security.md) owns the shared credential and network
rules.

Statements marked (T) come from third-party source code, documentation, or issue
reports read on 2026-12-27, not from Google, and stay unverified until a
[live check](#unverified-behavior). No live check against the owner's plan login
was run by duolane on that date.

## Gate

The route ships only if a live probe with duolane's own identity gets an answer
for Claude Code's real system prompt.

Third-party reports describe HTTP 429 `RESOURCE_EXHAUSTED` with quota left when
`systemInstruction` contains Claude Code's system prompt. The reports cover
`gemini-4-neon`, `gemini-4-carbon`, and `gemini-4-hydrogen` (T).
[CLIProxyAPI #7627](https://github.com/router-for-me/CLIProxyAPI/issues/7627),
[CLIProxyAPI #7904](https://github.com/router-for-me/CLIProxyAPI/issues/7904),
[CLIProxyAPI #8973](https://github.com/router-for-me/CLIProxyAPI/issues/8973),
[antigravity-claude-proxy #408](https://github.com/badrisnarayanan/antigravity-claude-proxy/issues/408).

The reports also record account suspensions. One user of CLIProxyAPI applied a
workaround that removed the refused system-prompt lines, made about 50 requests
in 25 minutes, and received `403 TOS_VIOLATION` about 20 minutes later
([#7904 comment](https://github.com/router-for-me/CLIProxyAPI/issues/7904)). An
operational report of six Antigravity account blocks correlated four with bare
429 storms and also listed new-credential bursts, shared proxy addresses, and
automatic credential rotation as risks (T)
([#7768](https://github.com/router-for-me/CLIProxyAPI/issues/7768)). Google's
[FAQ](https://antigravity.google/docs/faq/) states that third-party use of
Antigravity credentials or using the runtime as a raw model proxy is prohibited
and may suspend Antigravity access. These observations are why duolane keeps the
route off by default, never rewrites or hides the prompt, never rotates
accounts, stops on a bare 429, and latches a terms-violation 403.

## Identity

- Every request sends `User-Agent: duolane/<version>`. The JSON envelope has no
  `userAgent`, `requestType`, or credit field, and duolane sends no
  `X-Client-Name`, `X-Client-Version`, `X-Goog-Api-Client`, or machine header.
- Where the API asks for client metadata, duolane sends the `UNSPECIFIED` value
  of each enum.
- The system prompt goes to `systemInstruction` with its wording unchanged.
  duolane never rewrites, hides, or moves it because Google refused it.
- duolane uses one login and one host. It never tries another account, host, or
  model after a refusal.
- A refusal reaches the user as the [errors](#errors) table says.

## Turning it on

The route is off by default, because it can cost a user their Antigravity
access. `gemini.enabled` is a JSON boolean, and `DUOLANE_GEMINI` overrides it
with `1`, `true`, `yes`, or `on`, and `0`, `false`, `no`, or `off`. Any other
value falls through. `duolane serve` prints one warning with the FAQ link when
the route is on.

While it is off, every name in the [catalog](#models) answers HTTP 400 that
names the setting, no list shows the models, and no Google file is read.

## Login

`agy` owns the OAuth flow, the login, and its rotation. duolane borrows the
access token and can run the Antigravity CLI's login commands with file storage
forced.

- `agy` keeps its login in the OS keyring by default (`gemini` service; account
  `antigravity-unified` from 1.5.30 and `antigravity` earlier) and can use JSON
  files in `~/.gemini/antigravity-cli/`: `antigravity-oauth-token-unified` from
  1.5.30 or `antigravity-oauth-token` earlier (T)
  ([credential observations](https://docs.rs/ai-usagebar/latest/ai_usagebar/antigravity/credential/index.html)).
  duolane never reads the system keychain. It reads the token files only, so a
  keyring-only login has no file and is reported as no login.
- duolane prefers `antigravity-oauth-token-unified` when present and falls back
  to `antigravity-oauth-token`. `AGY_UNIFIED_LOGIN` set to `0`, `false`, `no`,
  or `off` reverses that order, matching the legacy opt-out observed in `agy`
  (T). Both generations can remain after an upgrade without a fresh sign-in (T).
- The file passes the [local path rules](security.md#local-paths) and is a
  regular, single-link `0600` file of at most 64 KiB, opened without following a
  link. The observed shape is
  `{"token":{"access_token","token_type","refresh_token","expiry",...},"auth_method":...}`
  with an RFC 3339 expiry whose fractional seconds may use nanoseconds (T); flat
  older shapes with `access_token` and `expiry` or `expires_at` are also
  accepted. duolane extracts only the access token and its expiry, skips every
  other field, zeroizes the transient file buffer, and never keeps, uses, or
  logs a refresh token. It never writes the file.
- `duolane gemini auth login` (`duolane gemini auth device` adds `--no-browser`)
  runs `agy login` as an interactive child with
  `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=true`, then requires a readable, unexpired
  token file. `duolane gemini auth status` reports whether duolane can read that
  file, and `duolane gemini auth logout` runs `agy logout` with the same
  environment. duolane sends no OAuth request itself.
  `AGY_CLI_FORCE_FILE_TOKEN_STORAGE` is the setting that forces `agy` to use the
  file store (T); `GEMINI_FORCE_FILE_STORAGE` is a Gemini CLI variable that
  `agy` ignores, so duolane does not set it (T).
- duolane sends no refresh request itself. A refresh through Google's OAuth
  endpoints needs the client id and secret of Google's app, and a second process
  that rotates the login could sign `agy` out or race its file writes.
- `agy` refreshes an access token before its expiry and writes the rotated token
  back, and retries a pre-stream 401 (T)
  ([refresh observations](https://github.com/chrisflav/orchestra/blob/master/docs/agy-auth.md)).
  `agy models` and `agy usage --json` refresh and persist an expired file token;
  `agy login --status` performs a refresh grant but does not write the result
  back (T), so duolane does not use it. duolane reads the token file for each
  request and keeps the token only for that request. When a token expires within
  2 minutes before a request, or Google answers 401, duolane reads the file
  again. If the token is still old, the proxy runs `agy usage --json` with its
  own instance of the [quota runner](live-usage.md#antigravity-plan), which
  starts no model turn, applies its 10 second timeout to the child group, and
  reads the file once more even when the child fails, so a token it rewrote is
  still used. Overlapping renewals and usage reads share one child. One renewal
  runs at a time, at most one per minute.
- A missing file or a token that stays expired is a missing login: HTTP 401
  `authentication_error` with `Run duolane gemini auth login, then retry.`

`POST /v1internal:loadCodeAssist` returns the plan's project id, which every
model request names (T). duolane asks once per access token. Without a project
it answers HTTP 403 and tells the user to open `agy` once; it never enrolls an
account itself.

A request keeps its token and project until it ends. After a 401, a new token
for the same project is tried once. A different project is another account, and
the request ends with HTTP 409.

## Endpoint

| Setting  | Value                                                                     |
| -------- | ------------------------------------------------------------------------- |
| Base URL | `https://cloudcode-pa.googleapis.com`, or `gemini.baseUrl`                |
| Request  | `POST /v1internal:streamGenerateContent?alt=sse`                          |
| Body     | `{"model", "project", "request"}`, with a `generateContent` request in it |
| Event    | `{"response": {…}}`, with a `generateContent` response in it              |

The host, version, and wrapping come from Google's open-source
[Gemini CLI](https://github.com/google-gemini/gemini-cli/blob/main/packages/core/src/code_assist/server.ts),
which no longer serves personal plans. `agy` and third-party proxies may use
`daily-cloudcode-pa.googleapis.com` (T)
([antigravity-claude-proxy](https://github.com/badrisnarayanan/antigravity-claude-proxy/blob/main/src/constants.js));
the default here is the Gemini CLI host. `gemini.baseUrl` follows the
[upstream URL rules](security.md#upstream-connections). duolane always streams
from Google and collects the stream for a client that did not ask for one.

## Models

The catalog is built in. duolane does not ask Google for a list.

| Exact id            | Aliases                       | Levels                   | Default |
| ------------------- | ----------------------------- | ------------------------ | ------- |
| `gemini-4-carbon`   | `carbon`, `claude-carbon`     | low, medium, high        | medium  |
| `gemini-4-neon`     | `neon`, `claude-neon`         | low, medium, high, xhigh | high    |
| `gemini-4-hydrogen` | `hydrogen`, `claude-hydrogen` | low, medium, high, xhigh | high    |
| `gemini-helium`     | `helium`, `claude-helium`     | low, medium, high, xhigh | high    |

Levels and defaults are Google's
([Carbon](https://aistudio.google.com/docs/whats-new-gemini-4-carbon),
[Neon](https://aistudio.google.com/docs/whats-new-gemini-4-neon),
[Helium](https://docs.cloud.google.com/gemini/platform/models/guides/gemini-helium)).

- None of the eight aliases equals a Claude alias, a Codex family alias, or a
  Codex id form. They are matched before the `claude-*` rule, as the Codex ones
  are. The setting that sends Claude aliases to Codex does not move them.
- An alias takes no tier suffix. `carbon-fast` and `claude-carbon-fast` answer
  HTTP 400 instead of falling through to Anthropic.
- Any other `gemini-*` id answers HTTP 400 with the supported list.
- The endpoint names one model per level, such as `gemini-4-neon-xhigh`, and
  answers 404 for a bare id (T). duolane appends the level it resolved. A client
  cannot send the suffixed form.
- No id carries `[1m]`: Antigravity gives these models up to 512K tokens
  ([models](https://antigravity.google/docs/models/)), not the API's 1M.
- An auto-review request on this route keeps its model unless the auto-review
  override names another.

## Effort

| Claude Code effort            | Level sent                       |
| ----------------------------- | -------------------------------- |
| none given                    | The model's default              |
| `low`, `medium`, `high`       | The same                         |
| `xhigh`                       | `xhigh`, or `high` on Carbon     |
| `max`                         | The model's highest level        |
| `thinking.type` is `disabled` | `low`, without thought summaries |

`thinkingConfig` carries `thinkingLevel` and `includeThoughts: true`. Gemini 3
and later cannot turn thinking off. The monitor shows the level sent. The
[compaction cap](codex.md#compaction-requests) applies here too.

## Request translation

- System text joins into one `systemInstruction`. The shared translator already
  drops the `x-anthropic-billing-header` line for every translated backend.
- Messages become `contents` with roles `user` and `model`, and neighbors with
  one role merge. A `system` message inside the history becomes user text at its
  place, between `<system_message>` tags.
- A history that ends with an assistant message answers HTTP 400, because Gemini
  4 accepts no prefilled turn
  ([Neon guide](https://docs.cloud.google.com/gemini/platform/models/guides/gemini-4-neon)).
- `max_tokens` becomes `maxOutputTokens`, at most 65,536. `stop_sequences`
  becomes `stopSequences`. Sampling parameters are left out, because Gemini 4
  ignores them. `cache_control` is left out, because caching is implicit.
- A content block that cannot be carried becomes the text
  `[unsupported content block omitted: <type>]`.

### Images and documents

| Block                                         | Sent as                      |
| --------------------------------------------- | ---------------------------- |
| Base64 PNG, JPEG, or WebP image               | `inlineData`                 |
| Base64 PDF document                           | `inlineData`                 |
| Plain text document                           | Text                         |
| Any other image type, a URL, or a file source | The unsupported block marker |

Inside a tool result, `inlineData` goes in the `parts` of its `functionResponse`
([function calling](https://docs.cloud.google.com/gemini/platform/models/tools/function-calling)).

### Tools

- Each tool becomes a `functionDeclarations` entry with its name, description,
  and `parametersJsonSchema`. Claude Code's `DeferredToolPlaceholder` is
  dropped. Deferred tools are declared from the first request, so a later load
  changes no earlier byte.
- `tool_choice` maps `auto` to `AUTO`, `none` to `NONE`, `any` to `ANY`, and a
  named tool to `ANY` with `allowedFunctionNames`. Gemini has no switch for
  `disable_parallel_tool_use`.
- A hosted `web_search` tool answers HTTP 400
  `web search is not available on Gemini models`, so Claude Code's `WebSearch`
  reports an error to the model.

These schema keywords pass unchanged: `type`, `title`, `description`, `enum`,
`format`, `properties`, `required`, `additionalProperties`, `items`,
`prefixItems`, `minItems`, `maxItems`, `minimum`, `maximum`, `anyOf`, `oneOf`,
`$ref`, `$defs`, and `$id`
([supported subset](https://aistudio.google.com/docs/structured-output)).

- `const` becomes an `enum` with one value.
- `$schema`, `$comment`, `default`, and `examples` are removed. `default` and
  `examples` first join the description.
- Every other keyword, such as `pattern`, `allOf`, `not`, or `minLength`, is
  removed, and `Constraint: <keyword> <compact JSON>` joins the description of
  the same schema node, at most 512 bytes each. The model still sees the rule,
  and Claude Code still validates the arguments.
- Only schema positions are visited, so property names stay intact.
- A schema that Google rejects for depth or size is reported as its 400.

### Tool calls and results

- `tool_use` becomes `functionCall` with `id`, `name`, and `args`. `tool_result`
  becomes `functionResponse` with the same `id`, the name of its call, and
  `{"output": …}` or, for an error, `{"error": …}`.
- All calls of one assistant message stay together, and their responses follow
  in call order, before any other user content. Gemini rejects interleaving. A
  result without its call becomes user text with the unsupported block marker.
- A call keeps the id Google gave it when that id is 1 to 64 letters, digits,
  `_`, or `-` and new in the message. Otherwise duolane makes `toolu_` plus 24
  hexadecimal characters from a SHA-256 of the response id and the call's index.
  Both halves of a pair always carry the id in the transcript.

## Thought signatures

Gemini puts a `thoughtSignature` on the first `functionCall` of each step and
rejects a request whose current turn lacks it
([thought signatures](https://docs.cloud.google.com/gemini/platform/models/capabilities/thinking/thought-signatures)).
Claude Code keeps no unknown field on a `tool_use` block (T), but it stores and
returns the `signature` of a thinking block.

- duolane writes the signature into the thinking block directly before the
  `tool_use` block, as the
  [Gemini signature](architecture.md#reasoning-across-backends). If text came in
  between, or there was no thought summary, duolane opens a thinking block with
  empty text there.
- On the next request, a Gemini signature of the same account goes back on the
  `functionCall` that directly follows its block, byte for byte. The summary
  text is not sent, because the signature holds that state. After a switch
  between Gemini models Google accepts the signature and may ignore it. A
  signature with no call after it becomes reasoning text.
- The first call of an assistant message without a usable signature came from
  another model or account. It gets `skip_thought_signature_validator`, the
  value Google documents for such history. Google warns that it lowers quality.
  It is sent whichever turn the call is in, so the bytes do not change when the
  turn ends.
- A signature on a text part is not kept. It is optional, and a thinking block
  after the final text could hide that text from a client that reads the last
  block.
- A signature over 8 MiB fails the stream before the call is sent.

## Streaming

| Gemini                                       | Sent to Claude Code                      |
| -------------------------------------------- | ---------------------------------------- |
| Text part with `thought: true`               | `thinking` block                         |
| Text part                                    | `text` block                             |
| `functionCall` part                          | One whole `tool_use` block               |
| Any other part                               | Text with the unsupported block marker   |
| `STOP`                                       | `tool_use` after a call, else `end_turn` |
| `MAX_TOKENS`                                 | `max_tokens`                             |
| Any other finish reason, or `promptFeedback` | Error that names the reason              |
| End of stream without a finish reason        | Error                                    |

- duolane does not ask for streamed arguments, so a call arrives whole or not at
  all.
- Nothing is sent before the first part with content. Until then a failure can
  still be retried or answered with an HTTP status. Later it becomes an SSE
  `error` event.
- A `STOP` without content is an empty completion and follows the
  [Codex rule](codex.md#empty-completions).

## Tokens

- `input_tokens` is `promptTokenCount` minus `cachedContentTokenCount`, which
  becomes `cache_read_input_tokens`. `output_tokens` is `candidatesTokenCount`
  plus `thoughtsTokenCount`, and `thinking_tokens` is the latter. The last
  `usageMetadata` of the stream wins.
- `count_tokens` and the first count of a stream use the
  [Codex estimate](codex.md#token-counting). duolane does not call Google's
  counter.

## Errors

| Google                                          | Answer                                                | Retried       |
| ----------------------------------------------- | ----------------------------------------------------- | ------------- |
| 400 for too many input tokens                   | 400, starting with `prompt is too long`               | No            |
| Other 400                                       | 400 `invalid_request_error`                           | No            |
| 401                                             | 401 `authentication_error` after one [reread](#login) | Once          |
| 403                                             | 403 `permission_error`                                | No            |
| 404                                             | 404 `not_found_error`                                 | No            |
| 429 with a quota reset time                     | 429 with that time                                    | No            |
| 429 without one                                 | 429 that names a possible refusal                     | No            |
| 500, 502, 503, 504, or a transport failure      | 529 `overloaded_error` when retries end               | Before output |
| `MALFORMED_FUNCTION_CALL`, `MALFORMED_RESPONSE` | 502 `api_error`                                       | Before output |

- Each answer carries Google's message, cut to the logged string limit, and
  `x-should-retry: false`.
- Retries use the Codex [recovery budget](codex.md#transport-and-retries): three
  retries in 60 seconds, and none after output.
- A 429 with a reset time also carries the Anthropic headers of
  [usage limits](codex.md#usage-limits). The time comes from `RetryInfo` or
  `quotaResetTimeStamp` in the error details (T).
- A 429 without a reset time reads
  `Google refused this request without a quota reset time. It can refuse a client or a system prompt this way.`
  duolane does not call it a spent quota.
- After a 403 that reports a terms violation or a disabled account, duolane
  answers Gemini requests itself with that 403 until the login file changes or
  duolane restarts, so it does not keep calling a suspended account.

## Limits

The [shared limits](security.md#limits) apply, including the 64 MiB request
body, 8 MiB frame, 64 MiB buffered response, 5 minute header wait, and 5 minute
idle time. This route adds:

| Resource                   | Limit                  |
| -------------------------- | ---------------------- |
| Login file                 | 64 KiB                 |
| `loadCodeAssist` response  | 1 MiB, 10 seconds      |
| Login renewal by `agy`     | 10 seconds, 1 a minute |
| Tool calls in one response | 128                    |
| Arguments of one call      | 5,000,000 bytes        |
| Thought signature          | 8 MiB                  |

## Code

| Reused                                            | Codex only                              |
| ------------------------------------------------- | --------------------------------------- |
| `Provider`, routing order, and the monitor handle | WebSocket pool, lanes, and continuation |
| `translate_shared.rs`: content blocks and markers | Responses items and the reducer         |
| `recovery.rs`: the retry budget                   | Base instructions and service tiers     |
| `count_tokens.rs`: the tokenizer                  | `auth/`: refresh and token writes       |
| `agy/live_usage.rs`: the bounded `agy` child      | Model cache of the Codex CLI            |

New code lives in `src/providers/gemini/`. The parts of the reasoning signature
that all backends share move from `src/providers/codex/translate/` to
`src/providers/`.

## Unverified behavior

None of these was checked live by duolane on 2026-12-27; items marked (T) rest
on third-party code or observations.

- Whether the endpoint accepts Claude Code's system prompt under duolane's
  identity, as the [gate](#gate) requires. This is the first live check and
  blocks shipping.
- Whether the production host for this account is `cloudcode-pa.googleapis.com`
  or `daily-cloudcode-pa.googleapis.com` (T), the exact project lookup response
  for an Antigravity plan, the per-level model ids, and the error details. The
  wrapper, metadata enums, and request shape come from Gemini CLI's open-source
  code; model ids and error details are reported by third-party clients (T). A
  2026-12-13 issue report against a personal plan names
  `daily-cloudcode-pa.googleapis.com` for `retrieveUserQuotaSummary` and
  `fetchAvailableModels` (T).
- The login file field names and unified/legacy preference, that `agy` keeps the
  login in that file on every setup, that `AGY_CLI_FORCE_FILE_TOKEN_STORAGE`
  forces `agy login` and `agy logout` to use that file, and that
  `agy usage --json` renews and writes an expired token back. These are
  third-party observations (T); the hermetic tests only prove duolane's parsing
  and child handling. A keyring-only macOS or Linux desktop login cannot be read
  by duolane.
- That this endpoint accepts `parametersJsonSchema`, `functionCall.id`, nested
  `functionResponse` parts, and `skip_thought_signature_validator` as the public
  API documents (T).
- That Claude Code returns a thinking block with empty text and a signature.
- Whether implicit caching hits without a session id in the request.
