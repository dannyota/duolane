# Codex access program

ChatGPT Messages explicitly select `standard` by default to match native
standard-mode intent. [Codex route](codex.md) owns translation and transport.

## Evidence and approaches

Messages rejected the same transcript with a Daybreak hardware-policy error;
native standard mode answered it twice. Explicit Blue was unavailable for the
tested Astra model. A token or hardware root cause remains unproven; a benign
prompt's success alone does not establish compatibility.

[OpenAI's Daybreak guide](https://developers.openai.com/api/docs/guides/daybreak)
documents `access_programs.cyber` and automatic selection when omitted. Native
Codex's
[`for_auth`](https://github.com/openai/codex/blob/main/codex-rs/core/src/cyber_access_program.rs)
forwards an explicit program for ChatGPT, with separate gates for API keys. Its
[tests](https://github.com/openai/codex/blob/main/codex-rs/core/tests/suite/cyber_access_program.rs)
show `standard`, `daybreak_blue`, and `available_access_programs.cyber`. These
sources were read from a public main snapshot, not the installed binary's pin.
The HTTP and WebSocket send paths at
[Codex commit 47d3db8](https://github.com/openai/codex/blob/47d3db8a15da62466f22fc8a5f80643524319ee4/codex-rs/core/src/client.rs)
assign the same field after request construction, including Lite. The
[WebSocket conversion](https://github.com/openai/codex/blob/47d3db8a15da62466f22fc8a5f80643524319ee4/codex-rs/codex-api/src/common.rs)
retains it.

Explicit standard with opt-in Blue fixes program intent. Omission permits
auto-selection; the evidence supports no re-login or hardware emulation change.

## Setting

- `codex.accessProgram` is a JSON string: `standard` (default), `daybreak_blue`,
  or `server-default`. `DUOLANE_CODEX_ACCESS_PROGRAM` uses the same values.
- Trim whitespace and compare without ASCII case. Valid env overrides valid
  file, then `standard`. Empty, unknown, or non-string values fall through
  without invalidating other config fields.
- `standard` emits `"access_programs":{"cyber":"standard"}`; `daybreak_blue`
  emits `"access_programs":{"cyber":"daybreak_blue"}`. `server-default` omits
  the entire field and deliberately restores legacy server selection.
- Resolve the setting and final-model capability once per request, retaining the
  result across retries and account rebinding. Override summaries name only
  valid setting sources and canonical values; invalid input is never echoed.

## Scope and compatibility

- Apply only to `chatgpt` Messages, including titles, classifiers, and
  summaries. Typed translation starts without a program; the ChatGPT branch sets
  it before continuation and compaction.
- `api-key` Messages retain their existing omission for `standard` and
  `server-default`. This setting defines ChatGPT intent, not an API-key program.
  Blue requires the configured auth order to be exactly `chatgpt`; otherwise
  return local HTTP 400 before sending, rather than use another credential.
- Native `/v1/responses` preserves incoming `access_programs`, including unknown
  members, or absence. Config never overrides it. Chat Completions, standalone
  search, images, transcription, token counting, and the byte-exact Claude route
  receive neither program injection nor Blue validation.
- Read optional `available_access_programs.cyber` for the final resolved model
  from the request's [Codex catalog](codex-accounts-requests.md#model-catalog).
  A string array is authoritative: a selected program absent from it fails
  locally with HTTP 400. Empty means none; unrelated names grant no support.
- Missing, null, or malformed capability metadata is unknown and must not
  discard the model. With unknown capability, attempt explicit standard and let
  the backend decide; Blue requires advertised `daybreak_blue` and otherwise
  fails locally. `server-default` skips this compatibility check. No hardcoded
  model entitlement list or new catalog fetch is needed.

## Transport, errors, and limits

Both HTTP lanes and WebSocket `response.create` carry the same selection;
WebSocket still omits `stream`. Program changes invalidate continuation and
native compaction replay; a compaction request retains its parent selection.
Existing allowed transport retries keep the program. Policy, entitlement, and
hardware-verification failures are final, including during server compaction:
never fall through from such a compaction denial to a summary request. There is
no retry, credential refresh, source fallback, program downgrade, or fabricated
verification proof. Backend access checks remain authoritative even when the
catalog advertises Blue.

Live acceptance of explicit standard across models and Lite remains unverified.
Stale catalog capabilities can reject a valid choice; `server-default` is an
explicit escape hatch. Daybreak Red, security-agent features, API-key program
support, and authentication changes are outside this fix.
