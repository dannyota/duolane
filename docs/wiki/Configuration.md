# Configuration

Environment variables override corresponding settings in `config.json`. The
usual Unix locations are `~/.config/duolane/config.json` for configuration and
`~/.local/state/duolane/` for logs and runtime state; `XDG_CONFIG_HOME` and
`XDG_STATE_HOME` replace the `~/.config` and `~/.local/state` parts. On Windows,
use `%APPDATA%\duolane` and `%LOCALAPPDATA%\duolane`. `DUOLANE_CONFIG_DIR` and
`DUOLANE_STATE_DIR` select other paths.

## Listening addresses

| Environment variable     | Config key      | Default or effect                                                                                       |
| ------------------------ | --------------- | ------------------------------------------------------------------------------------------------------- |
| `PORT`                   | `port`          | Gateway and monitor port: `18765`; `duolane serve --port` wins                                          |
| `DUOLANE_BIND_ADDRESS`   | `bindAddress`   | Gateway bind address: `127.0.0.1`                                                                       |
| `DUOLANE_INTERCEPT`      | `intercept`     | `1`, `true`, or `yes` (file: `true`) starts the intercept listener, as `duolane serve --intercept` does |
| `DUOLANE_INTERCEPT_PORT` | `interceptPort` | Loopback intercept port: `18766`                                                                        |
| `DUOLANE_AUTH_TOKEN`     | `authToken`     | Proxy key, at least 32 characters                                                                       |
| `DUOLANE_ALLOWED_HOSTS`  | `allowedHosts`  | Additional allowed Host names: comma-separated in the variable, an array in the file                    |

Binding beyond loopback or configuring `DUOLANE_ALLOWED_HOSTS` requires
`DUOLANE_AUTH_TOKEN`. Use an encrypted path for remote access; the gateway
itself is HTTP. Set `env.ANTHROPIC_CUSTOM_HEADERS` in Claude Code to
`x-duolane-key: <token>` with your proxy token in place of `<token>`.
`duolane monitor` only sends the configured token to a loopback or HTTPS URL. Do
not put the token in a URL, screenshot, or bug report.

## Gemini route

The Gemini route is off by default. Google's
[Antigravity FAQ](https://antigravity.google/docs/faq/) forbids using
Antigravity credentials outside the official runtime and using it as a raw model
proxy; a violation may suspend your Antigravity access. Enable the route only if
you accept that risk. Sign in with `duolane gemini auth login` first; it runs
`agy login` with file token storage forced. `duolane gemini auth status` checks
the file and `duolane gemini auth logout` runs `agy logout` the same way.
`duolane gemini auth device` uses `agy login --no-browser` for a pasted code.
The route reads the `~/.gemini/antigravity-cli/` token files that `agy` writes,
preferring the 1.5.30+ unified file; it never reads the system keychain.

| Environment variable      | Config key       | Default or effect                                                                                  |
| ------------------------- | ---------------- | -------------------------------------------------------------------------------------------------- |
| `DUOLANE_GEMINI`          | `gemini.enabled` | Off by default; `1`, `true`, `yes`, or `on` enables, `0`, `false`, `no`, or `off` disables         |
| `DUOLANE_GEMINI_BASE_URL` | `gemini.baseUrl` | Gemini endpoint base URL: `https://cloudcode-pa.googleapis.com`; rule: https or loopback http only |

Models are `gemini-4-carbon`, `gemini-4-neon`, `gemini-4-hydrogen`, and
`gemini-helium`, with shorts `carbon`, `neon`, `hydrogen`, `helium` and their
`claude-` forms. Restart `duolane serve` after changing the setting. With
`duolane claude` or intercept setup, `/model` lists the four short aliases as
Gemini rows when the route is on; `/model <alias>` also selects one. A tier
suffix such as `carbon-fast` answers HTTP 400. Hosted web search is not
available through this route. See the
[Gemini route design](https://github.com/dannyota/duolane/blob/HEAD/docs/design/gemini.md).

## Codex transport and effort

| Environment variable                 | Config key                    | Values or effect                                                                                                                                                                                               |
| ------------------------------------ | ----------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `DUOLANE_CODEX_TRANSPORT`            | `codex.transport`             | `auto` (default), `http`, or `websocket`                                                                                                                                                                       |
| `DUOLANE_CODEX_REQUEST_COMPRESSION`  | `codex.requestCompression`    | `off` (default) or `gzip` for HTTP Responses and search requests                                                                                                                                               |
| `DUOLANE_CODEX_AUTO_WS_MAX_BYTES`    | `codex.autoWebSocketMaxBytes` | Route eligible full-context requests above this byte limit to HTTP in Auto mode; `4194304` by default, `0` to disable                                                                                          |
| `DUOLANE_CODEX_PREVIOUS_RESPONSE_ID` | `codex.previousResponseId`    | `on` (default) or `off`: send only the new items of a conversation with `previous_response_id` over WebSocket; `1`, `true`, `yes`, `0`, `false`, and `no` also work                                            |
| `DUOLANE_CODEX_BASE_INSTRUCTIONS`    | `codex.baseInstructions`      | `on` (default) or `off`: send the Codex catalog's base instructions before Claude Code's system prompt on agent turns; the same alternate values work                                                          |
| `DUOLANE_CODEX_ACCESS_PROGRAM`       | `codex.accessProgram`         | `standard` (default), `daybreak_blue`, or `server-default` for translated ChatGPT Messages                                                                                                                     |
| `DUOLANE_CODEX_PIN_VERSION`          | `codex.pinVersion`            | Pin Codex family aliases to a version prefix such as `6.1`, or per family with `{"*": "6.1", "astra": "6.0", "luna": ""}` (env: `6.1,astra=6.0,luna=`; env replaces the file setting, and empty env clears it) |
| `DUOLANE_AUTO_REVIEW_MODEL`          | `autoReviewModel`             | Override Claude Code's classifier model                                                                                                                                                                        |
| `DUOLANE_AUTO_REVIEW_EFFORT`         | `autoReviewEffort`            | `none`, `low`, `medium`, `high`, `xhigh`, or `max` for classifiers routed to Codex                                                                                                                             |

The Auto byte limit applies independently of HTTP request compression. See the
[Codex route design](https://github.com/dannyota/duolane/blob/HEAD/docs/design/codex.md)
for routing, retry, and compaction behavior.

## Advanced Codex settings

These change rarely. A URL must use https, or http on a loopback host, and carry
no user information, query, or fragment; otherwise `duolane serve` refuses to
start. A boolean takes `1`, `true`, `yes`, or `on` for on and `0`, `false`,
`no`, or `off` for off; the API switches below read only `1`, `true`, and `yes`
from the environment, and any other value turns them off.

| Environment variable               | Config key                | Default or effect                                                                                                                                                                                                                                     |
| ---------------------------------- | ------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `DUOLANE_CODEX_BASE_URL`           | `codex.baseUrl`           | Codex responses endpoint: `https://chatgpt.com/backend-api/codex/responses`                                                                                                                                                                           |
| `DUOLANE_OPENAI_BASE_URL`          | `codex.apiBaseUrl`        | Base URL of the OpenAI API key source: `https://api.openai.com/v1`                                                                                                                                                                                    |
| `DUOLANE_CODEX_IMAGES_BASE_URL`    | `codex.imagesBaseUrl`     | Base URL for the images routes: `https://chatgpt.com/backend-api/codex`                                                                                                                                                                               |
| `DUOLANE_ANTHROPIC_BASE_URL`       | none                      | Claude upstream: `https://api.anthropic.com`                                                                                                                                                                                                          |
| `DUOLANE_CODEX_ORIGINATOR`         | `codex.originator`        | `originator` header sent to Codex: `duolane`                                                                                                                                                                                                          |
| `DUOLANE_CODEX_USER_AGENT`         | `codex.userAgent`         | `User-Agent` sent to Codex: `duolane/<version>`; `DUOLANE_USER_AGENT` is an alias that `DUOLANE_CODEX_USER_AGENT` overrides                                                                                                                           |
| `DUOLANE_CODEX_FULL_LANE`          | `codex.fullLane`          | `on` runs the built-in Sol, Terra, and Astra models on the full Responses lane, which allows parallel tool calls; `off` keeps them on Responses Lite. Unset: Messages requests use the full lane, and Chat Completions and native Responses keep Lite |
| `DUOLANE_CODEX_SERVER_COMPACTION`  | `codex.serverCompaction`  | Boolean, off by default: answer Claude Code's conversation summary requests with Codex native server compaction                                                                                                                                       |
| `DUOLANE_CODEX_RESPONSES_API`      | `codex.responsesApi`      | Off by default: serve `POST /v1/responses` and `POST /v1/chat/completions`                                                                                                                                                                            |
| `DUOLANE_CODEX_IMAGES_API`         | `codex.imagesApi`         | Off by default: serve `POST /v1/images/generations` and `POST /v1/images/edits`                                                                                                                                                                       |
| `DUOLANE_CODEX_TRANSCRIPTIONS_API` | `codex.transcriptionsApi` | Off by default: serve `POST /v1/audio/transcriptions`                                                                                                                                                                                                 |
| `DUOLANE_CODEX_REASONING_SUMMARY`  | `codex.reasoningSummary`  | `off` or `none` stops asking Codex for reasoning summaries; any other non-empty value keeps the default                                                                                                                                               |
| `DUOLANE_CODEX_EFFORT`             | `codex.effort`            | `none`, `low`, `medium`, `high`, `xhigh`, or `max` replaces the effort Claude Code sends; any other value fails the request                                                                                                                           |
| `DUOLANE_CODEX_MODEL`              | `codex.model`             | Run every Codex request on this family alias or model ID in place of the requested one; a tier suffix on it wins over one on the request                                                                                                              |
| `DUOLANE_CODEX_HEADER_TIMEOUT_MS`  | `codex.headerTimeoutMs`   | Wait for Codex response headers: `300000` (5 minutes); a value below `1000` is ignored                                                                                                                                                                |
| `DUOLANE_COMPACT_EFFORT`           | none                      | Effort cap for Claude Code's conversation summary requests: `low` by default, `off` to disable, or any effort level                                                                                                                                   |

## Codex access program

Translated ChatGPT Messages send `access_programs.cyber: standard` by default.
Set `codex.accessProgram` in `config.json`, or use
`DUOLANE_CODEX_ACCESS_PROGRAM`, to select `standard`, `daybreak_blue`, or
`server-default`. Values ignore surrounding whitespace and ASCII case. A valid
environment value wins over a valid file value; invalid values are ignored.

Blue requires the final model's Codex catalog entry to advertise `daybreak_blue`
and the auth order to be exactly `chatgpt`. Otherwise Messages fail locally
before sending. A valid advertised list excluding the chosen program also
rejects it; unknown capability permits standard but not Blue. `server-default`
omits the field and deliberately restores server selection, which may choose
Daybreak automatically.

API-key Messages keep their existing omission for standard/server-default.
Native `/v1/responses` keeps the caller's field or its absence. Other routes,
including Claude, are unchanged. Policy or access failures do not trigger a
program downgrade, credential refresh, or fallback to another credential.
Selecting Blue never grants model access or hardware-key verification.

## Codex service tiers

A Codex request runs on the standard tier unless a tier is chosen for it. Tiers
are `fast` (also written `priority`), `ultrafast`, `flex`, and `default` for the
standard tier.

Set `codex.serviceTiers` in `config.json` to always run chosen models on a tier:

```json
{ "codex": { "serviceTiers": { "sol": "ultrafast", "terra": "fast" } } }
```

A key is a family (`terra`, `sol`, `astra`, `luna`) or an exact model id such as
`gpt-6.1-sol`; an exact id wins over its family. `codex.serviceTier`, or
`DUOLANE_CODEX_SERVICE_TIER`, sets one tier for every Codex model that has no
entry. A suffix on the requested model, as in `sol-fast`, wins over both
settings.

A model that does not offer `ultrafast` runs on `fast` instead; the OpenAI API
key source never offers it. `default` in `codex.serviceTiers` keeps a model or
family on the standard tier even when `codex.serviceTier` is set, and JSON
`null` leaves a setting unset. A tier suffix on `codex.model` wins over one on
the request. The settings apply to translated Messages and token counting
requests only; native Responses and Chat Completions take a tier only from a
suffix. A wrong JSON type, such as a `codex.serviceTiers` that is not an object,
stops `duolane serve` at startup. An unknown tier or a malformed key fails Codex
Messages requests locally. See the
[service tier design](https://github.com/dannyota/duolane/blob/HEAD/docs/design/codex-service-tiers.md)
for the full rules.

## Monitor

| Environment variable                      | Config key                      | Default or effect                                                                                                                                                                                                 |
| ----------------------------------------- | ------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `DUOLANE_MONITOR_SESSION_SWITCH_REMINDER` | `monitor.sessionSwitchReminder` | `true` by default: remind in the local Unix monitor when switchable sessions remain on the previous profile; `1`/`true`/`yes`/`on` or `0`/`false`/`no`/`off`, read once at start, never disables the limit notice |

## Logging and capture

`duolane.log` in the state directory holds the log. `DUOLANE_LOG_VERBOSE`
(`log.verbose`) lifts the limit on logged string length. `DUOLANE_LOG_STDERR`
(`log.stderr`) also writes every log line to standard error; warnings and errors
always go there. Setting either variable to any value, even `0`, turns it on.

`DUOLANE_TRAFFIC_LOG` set to `1`, `true`, or `yes` saves each request and
response under `traffic/` in the state directory, including conversation text.
Turn it on only while debugging, never share the files, and delete them
afterward.

## Model selection

`DUOLANE_ALIAS_PROVIDER` (`aliasProvider`) changes the backend used for the
Claude aliases: `anthropic` (default) or `codex`. `ANTHROPIC_DEFAULT_OPUS_MODEL`
and `ANTHROPIC_DEFAULT_SONNET_MODEL` choose Claude Code's models for those
aliases. `ANTHROPIC_DEFAULT_HAIKU_MODEL` sets its small background model. Set
`ENABLE_TOOL_SEARCH=true` in Claude Code to defer MCP tool schemas when
supported by the selected model.

## Claude Code agents

Run `duolane agents setup` to create `terra.md`, `sol.md`, `astra.md`, and
`luna.md`. They live under `$CLAUDE_CONFIG_DIR/agents` or `~/.claude/agents`.
Setup leaves custom files alone unless you give `--force`; removal leaves
customized files intact. The agents reach Codex only in a Claude Code session
configured to use duolane. Set effort per Agent call or add an `effort:` field
to the agent definition. See [Connections](Connections.md) for launcher setup.

## Sign-ins

Claude Code manages the Claude login. Do not set `ANTHROPIC_AUTH_TOKEN` or
`ANTHROPIC_API_KEY`: either replaces your Claude login and the Claude route then
fails. See [Claude Accounts](Claude-Accounts.md) for several logins.

duolane uses the first Codex login of these: `DUOLANE_CODEX_AUTH_FILE`,
`$CODEX_HOME/auth.json`, the account that `duolane codex accounts use <name>`
selected, and `~/.codex/auth.json`. Use `duolane codex accounts login <name>` to
create a named account and `codex login` for the others. Do not open or share
credential files for troubleshooting.

## Codex API key

`duolane codex auth key set` reads a key from a hidden prompt or standard input
and verifies it before saving (`--no-verify` for offline setup), and
`duolane codex auth key remove` removes it. `DUOLANE_OPENAI_API_KEY` overrides
the stored key. Stored keys work on macOS and Linux; Windows uses the variable
only. A key does not opt in to API use by itself. API use is billed at OpenAI
API rates: opt in with `duolane codex auth order api-key` or
`duolane codex auth order chatgpt api-key`.

`DUOLANE_CODEX_AUTH_ORDER` overrides `codex.authOrder` in `config.json` and
accepts a comma-separated list of `chatgpt` and `api-key`. The default is
`chatgpt`. Use `duolane codex auth order --reset` to remove the saved order (the
variable still applies). Restart the proxy after changing credentials or order;
`duolane codex auth status` shows the result.
