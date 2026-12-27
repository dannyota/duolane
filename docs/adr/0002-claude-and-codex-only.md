# ADR 0002: Claude, Codex, and Gemini are the only backends

Status: accepted 2026-11-18 by the owner, amended 2026-11-22. The Gemini
amendment of 2026-12-27 is proposed: the owner chose it, and it takes effect
only if the [gate](../design/gemini.md#gate) passes.

## Context

The inherited code also translates requests for Kimi, Grok, and Cursor. Those
backends add about 18,700 lines under `src/providers`, each with its own login,
token storage, and wire format. The owner uses Claude and Codex only.

Some users pay for OpenAI models with an API key instead of, or as well as, a
ChatGPT plan. The OpenAI API serves the same Codex families through its
Responses API ([models](https://developers.openai.com/api/docs/models)). The
owner asked that users choose the API key, the ChatGPT login, or both in an
order they set (2026-11-22).

The owner also pays for a Google plan and wants Gemini models in Claude Code by
model name, as Codex models work today, on the plan login and without per-token
billing (2026-12-27). Google offers no permitted way to do that:

- The [Antigravity FAQ](https://antigravity.google/docs/faq/) forbids using
  Antigravity OAuth tokens in third-party software and using Antigravity as a
  raw model proxy. It says a violation may suspend Antigravity access.
- A [pilot](https://aistudio.google.com/docs/google-ai-plan-in-other-apps) lets
  a Google AI Ultra plan serve seven listed apps until 2027-01-09. duolane is
  not one, and the page forbids unlisted apps and proxies.

## Decision

- duolane routes `claude-*` models and the Claude aliases to Anthropic, and
  Codex models to the ChatGPT Codex backend or to the OpenAI API with an API
  key. The Kimi, Grok, and Cursor backends, their logins, their commands, and
  any code only they use are removed.
- The user chooses which Codex credentials duolane uses and in which order.
  duolane never starts spending API credit without that choice.
- duolane stores a key the user enters in a private file.
  [OpenAI API key](../design/openai-api-key.md) owns the details.
- duolane routes four Gemini models to Google with the login the Antigravity CLI
  keeps. The route is off until the user turns it on.
  [Gemini route](../design/gemini.md) owns the details.
- duolane names itself to Google. It does not copy the identity of Google's
  client, rewrite a prompt to pass a filter, or rotate accounts. If Google
  refuses such requests, the route reports the refusal.
- duolane reads the Google access token and never refreshes it. `agy` alone
  rotates the login.

## Consequences

- There are fewer credentials to protect and less code to review and upgrade.
- Users of those backends need another tool.
- Provider selection stays simple: two translated backends, chosen by model
  name. Codex has one or two credential sources, and Gemini has one.
- An API key is a second Codex credential to protect. Unlike the ChatGPT login,
  it bills at API rates and does not expire.
- The two sources differ in endpoints, errors, and features, so the Codex route
  carries per-source rules.
- The Gemini route breaks Google's terms. Google may suspend the owner's
  Antigravity access, which would also stop the `duolane agy` bridge, a use the
  FAQ permits. The owner was told this and accepts it (2026-12-27).
- Reports say Google refuses Claude Code's system prompt and hides Gemini 4 from
  other clients. If the probe confirms either, the route cannot work under this
  decision and the amendment is withdrawn.
- One user of another proxy reported a suspension within an hour of
  [rewriting the prompt](https://github.com/router-for-me/CLIProxyAPI/issues/7904).
  duolane avoids that step, but the terms do not depend on it.
- There is a third translated format and a third kind of encrypted reasoning.

## Alternatives rejected

- Keeping them behind Cargo features. The code would still need upgrades,
  review, and tests.
- Keeping them unchanged. They hold credentials the owner has no use for.
- A separate OpenAI provider chosen by model name. The user would switch models
  by hand when a plan limit is reached, with no order.
- Reading the key from the Codex CLI's API-key login. The Codex CLI holds one
  login at a time, so the two sources could not be combined.
- The operating system keychain. Linux hosts without a desktop session have no
  Secret Service, so a file would still be needed, and the ChatGPT tokens
  already live in a private file.
- A Gemini API key. Google permits it for any tool, but it bills per token,
  which the owner ruled out.
- The Antigravity bridge as a model proxy over ACP. The FAQ forbids that use by
  name, and `agy` would run its own agent, prompt, and tools instead of Claude
  Code's. Handing `agy` a whole task stays permitted, and the bridge does that.
- The OAuth client of Google's app or of a pilot app. duolane would present
  itself as that app.
- Sending Antigravity's `User-Agent` and a rewritten prompt, as other proxies
  do. It hides the client from Google.

## History

- 2026-11-18: accepted.
- 2026-11-22: Codex models may also go to the OpenAI API with an API key, in an
  order the user chooses.
- 2026-12-27: Gemini models on the Google plan login proposed as a third
  backend, off by default and subject to a live probe.
