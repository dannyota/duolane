# Configuration

Environment variables override corresponding settings in `config.json`. The
usual Unix locations are `~/.config/duolane/config.json` for configuration and
`~/.local/state/duolane/` for logs and runtime state. On Windows, use
`%APPDATA%\duolane` and `%LOCALAPPDATA%\duolane`. `DUOLANE_CONFIG_DIR` and
`DUOLANE_STATE_DIR` select other paths.

## Listening addresses

| Setting                  | Default or effect                              |
| ------------------------ | ---------------------------------------------- |
| `PORT`                   | Gateway and monitor port: `18765`              |
| `DUOLANE_BIND_ADDRESS`   | Gateway bind address: `127.0.0.1`              |
| `DUOLANE_INTERCEPT`      | Set to `true` to start the intercept listener  |
| `DUOLANE_INTERCEPT_PORT` | Loopback intercept port: `18766`               |
| `DUOLANE_AUTH_TOKEN`     | Proxy key, at least 32 characters              |
| `DUOLANE_ALLOWED_HOSTS`  | Additional allowed Host names, comma-separated |

Binding beyond loopback or configuring `DUOLANE_ALLOWED_HOSTS` requires
`DUOLANE_AUTH_TOKEN`. Use an encrypted path for remote access; the gateway
itself is HTTP. Set `env.ANTHROPIC_CUSTOM_HEADERS` in Claude Code to
`x-duolane-key: <token>` with your proxy token in place of `<token>`.
`duolane monitor` only sends the configured token to a loopback or HTTPS URL. Do
not put the token in a URL, screenshot, or bug report.

## Codex transport and effort

| Environment variable                 | Config key                    | Values or effect                                                                                                                                                                                               |
| ------------------------------------ | ----------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `DUOLANE_CODEX_TRANSPORT`            | `codex.transport`             | `auto`, `http`, or `websocket`                                                                                                                                                                                 |
| `DUOLANE_CODEX_REQUEST_COMPRESSION`  | `codex.requestCompression`    | `off` (default) or `gzip` for HTTP Responses and search requests                                                                                                                                               |
| `DUOLANE_CODEX_AUTO_WS_MAX_BYTES`    | `codex.autoWebSocketMaxBytes` | Route eligible full-context requests above this byte limit to HTTP in Auto mode; `4194304` by default, `0` to disable                                                                                          |
| `DUOLANE_CODEX_PREVIOUS_RESPONSE_ID` | `codex.previousResponseId`    | `on` (default) or `off`: send only the new items of a conversation with `previous_response_id` over WebSocket                                                                                                  |
| `DUOLANE_CODEX_BASE_INSTRUCTIONS`    | `codex.baseInstructions`      | `on` (default) or `off`: send the Codex catalog's base instructions before Claude Code's system prompt on agent turns                                                                                          |
| `DUOLANE_CODEX_ACCESS_PROGRAM`       | `codex.accessProgram`         | `standard` (default), `daybreak_blue`, or `server-default` for translated ChatGPT Messages                                                                                                                     |
| `DUOLANE_CODEX_PIN_VERSION`          | `codex.pinVersion`            | Pin Codex family aliases to a version prefix such as `6.1`, or per family with `{"*": "6.1", "astra": "6.0", "luna": ""}` (env: `6.1,astra=6.0,luna=`; env replaces the file setting, and empty env clears it) |
| `DUOLANE_AUTO_REVIEW_MODEL`          | `autoReviewModel`             | Override Claude Code's classifier model                                                                                                                                                                        |
| `DUOLANE_AUTO_REVIEW_EFFORT`         | `autoReviewEffort`            | `none`, `low`, `medium`, `high`, `xhigh`, or `max` for classifiers routed to Codex                                                                                                                             |

The Auto byte limit applies independently of HTTP request compression. See the
[Codex route design](https://github.com/dannyota/duolane/blob/HEAD/docs/design/codex.md)
for routing, retry, and compaction behavior.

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

A model that does not offer `ultrafast` runs on `fast` instead. An unknown tier
or a malformed key fails Codex Messages requests locally. See the
[service tier design](https://github.com/dannyota/duolane/blob/HEAD/docs/design/codex-service-tiers.md)
for the full rules.

## Model selection

`DUOLANE_ALIAS_PROVIDER` changes the backend used for the Claude aliases.
`ANTHROPIC_DEFAULT_OPUS_MODEL` and `ANTHROPIC_DEFAULT_SONNET_MODEL` choose
Claude Code's models for those aliases. `ANTHROPIC_DEFAULT_HAIKU_MODEL` sets its
small background model. Set `ENABLE_TOOL_SEARCH=true` in Claude Code to defer
MCP tool schemas when supported by the selected model.

## Sign-ins

Claude Code manages the Claude login. Do not set `ANTHROPIC_AUTH_TOKEN` or
`ANTHROPIC_API_KEY`: either replaces your Claude login and the Claude route then
fails. See [Claude Accounts](Claude-Accounts.md) for several logins. duolane
uses the Codex CLI's login selected by `DUOLANE_CODEX_AUTH_FILE`, then
`$CODEX_HOME/auth.json`, then `~/.codex/auth.json`. Use `codex login` to create
it. Do not open or share credential files for troubleshooting.

## Codex API key

`DUOLANE_OPENAI_API_KEY` overrides the stored key. Stored keys are available on
macOS and Linux only. `DUOLANE_CODEX_AUTH_ORDER` overrides `codex.authOrder` in
`config.json` and accepts a comma-separated list of `chatgpt` and `api-key`. The
default is `chatgpt`. A key does not opt in to API use by itself; API use is
billed at OpenAI API rates. Restart the proxy after changing credentials or
order. Use `duolane codex auth order --reset` to remove the saved order.
