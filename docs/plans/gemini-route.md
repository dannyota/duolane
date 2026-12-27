# Gemini Route Plan

> **For agentic workers:** Follow the repository's [workflow](../../instructions/workflow.md). The primary owns Git.

**Goal:** Claude Code calls four Gemini models by name through duolane, on the Google plan login that `agy` keeps, as it calls Codex models today.

**Architecture:** A third provider in `src/providers/gemini/` translates Messages to `generateContent` and back. It borrows the access token `agy` maintains and never refreshes it. Each slice is one pull request that leaves `master` green. The route stays off by default, and its names answer HTTP 400 until the last wiring slice.

**Tech stack:** Rust, reqwest, axum, the existing SSE and account store code. No new dependency.

**Spec:** [ADR 0002](../adr/0002-claude-and-codex-only.md), [Gemini route](../design/gemini.md), [architecture](../design/architecture.md#reasoning-across-backends), [security](../design/security.md).

## Global constraints

- Task 1 is a gate. If it fails, stop: withdraw the ADR amendment and the design edits, and keep the `duolane agy` bridge.
- duolane names itself. No slice adds a Google client header, metadata value, OAuth client id, prompt rewrite, or account rotation, also not to make a live check pass.
- Never open, print, or commit the real login file. Tests use toy tokens, a temporary home, and a mock upstream.
- The Claude route stays byte-exact, and existing Codex tests pass unchanged, except where a move changes an import path.
- One test per rule, with a hostile and a legitimate case. `make check` before every commit.
- Sonnet implements and Carbon reviews. Tasks 3, 4, and 9 also get an adversarial security review. If the live route is in use, the reviewer must not run through it.

## Review focus

- No log, error, capture, or monitor field holds the Google token, and no code path keeps the refresh token.
- A Gemini signature never reaches Anthropic or OpenAI, and a Codex signature never reaches Google.
- The same history gives the same bytes, before and after a turn ends and after a model switch.
- A stream that Google cuts, blocks, or ends for another reason never looks like a finished turn.
- A refusal is reported once, without a retry, another host, or another account.

## Task 1: Probe the gate

**Files:** none in the repository. A throwaway script in the session scratchpad, deleted afterwards.

**Needs the owner's approval for the run**, because it sends the plan login to Google from another program, which the FAQ forbids.

- [ ] Inspect only the key names and value types of the login file with a script that prints no value. Record the field names in the design.
- [ ] Send at most four requests with `User-Agent: duolane/<version>` and no Antigravity metadata: `loadCodeAssist`; one short prompt to `gemini-4-carbon-low`; the same with Claude Code's real system prompt and tool list; one tool result turn that replays a thought signature.
- [ ] Stop at the first 403. Do not vary the prompt, headers, or host to turn a refusal into an answer.
- [ ] Pass: all four answer. Record the date, the `agy` version, and the wire facts in the design, and remove the matching unverified items. Fail: follow the global constraint.

## Task 2: Share the reasoning signature

**Files:** `src/providers/reasoning_signature.rs` (moved from `src/providers/codex/translate/`), `src/providers/codex/translate/`, `src/providers/anthropic/mod.rs`, `tests/reasoning_portability.rs`.

- [ ] Add the Gemini format and its account tag beside the Codex one, with the size limits of the design.
- [ ] Make the final guard of the Claude route refuse any duolane signature, not only a Codex one.
- [ ] Test all rows of the conversion table for the Anthropic and Codex columns, and that a body without a duolane signature is unchanged.

## Task 3: Settings and login reader

**Files:** `src/config.rs`, `src/config/gemini.rs`, `src/providers/gemini/auth.rs`, `src/paths.rs`.

- [ ] Add `gemini.enabled` and `gemini.baseUrl` with their environment override and startup check.
- [ ] Read the login file through the checked path helpers. Test a symlink, a group-readable file, an oversized file, a missing expiry, and a valid toy file.
- [ ] Prove with a test that a refresh token in the file appears in no debug output or error.

## Task 4: Renewal and project

**Files:** `src/providers/gemini/auth.rs`, `src/providers/gemini/project.rs`, `src/agy/live_usage.rs`.

- [ ] Expose the bounded quota child to the proxy. Test one renewal at a time, the one minute floor, and a hung fake `agy`.
- [ ] Look the project up once per token, within its limits.
- [ ] Test that a project change during a request ends in HTTP 409.

## Task 5: Request translation

**Files:** `src/providers/gemini/translate/request.rs`, `src/providers/translate_shared.rs`.

- [ ] Translate system text, messages, images, and documents. Move the shared tool result rendering out of the Codex translator only if both use it unchanged.
- [ ] Order calls and results as Gemini needs them, and place signatures and the validator value.
- [ ] Test determinism: a history, and the same history one turn later, share their prefix bytes. Test a history from Claude and one from Codex.

## Task 6: Tool schemas

**Files:** `src/providers/gemini/translate/schema.rs`.

- [ ] Convert keywords by the design's three lists. Test a property named `pattern`, a nested `const`, and one unsupported keyword.
- [ ] Map `tool_choice`, and refuse hosted web search with HTTP 400.

## Task 7: Stream translation

**Files:** `src/providers/gemini/translate/stream.rs`, `src/providers/gemini/sse.rs`.

- [ ] Decode bounded SSE frames and emit thinking, text, and whole tool calls, each signature directly before its call.
- [ ] Map finish reasons and usage. Test a cut stream, a blocked prompt, an unknown finish reason, and parallel calls.
- [ ] Collect the stream for a client that did not ask for streaming.

## Task 8: Client, errors, and retries

**Files:** `src/providers/gemini/client.rs`, `src/providers/gemini/errors.rs`, `src/providers/recovery.rs` (moved from `src/providers/codex/`), `src/provider.rs`.

- [ ] Send the envelope with duolane's identity. Test the exact header and body field names against the mock, so an added client field fails.
- [ ] Map each row of the error table. Test that a 429 without a reset time is sent once.
- [ ] Latch a terms violation until the login file changes.

## Task 9: Route the models

**Files:** `src/registry.rs`, `src/providers/gemini/mod.rs`, `src/server/messages.rs`, `src/server/auto_review.rs`, `src/session.rs`, `src/intercept/classify.rs`, `tests/gemini_messages.rs`, `tests/intercept.rs`.

- [ ] Match ids and aliases before the `claude-*` rule, and refuse tier suffixes. Test the off state, in which no Google file is opened.
- [ ] Add `count_tokens`, effort, and the compaction cap.
- [ ] Test a full mock session through both entry points: Claude, Gemini with a tool call, Codex, Gemini again.

## Task 10: Picker and agents

**Files:** `src/intercept/picker.rs`, `src/agents.rs`, `tests/intercept_commands.rs`.

- [ ] Add the four rows after the Codex aliases, inside the 20 row and 16 KiB limits, only when the route is on.
- [ ] Write and remove the four agent files under the existing ownership rules.

## Task 11: Monitor card

**Files:** `src/monitor/snapshot.rs`, `src/tui/cards.rs`, `src/tui/cards/`, `src/tui/usage_limits.rs`.

- [ ] Show the Gemini card only after a Gemini request, with its traffic line.
- [ ] Refresh the plan through the shared runner under the existing timing rules. Test one child for a renewal and a refresh that overlap.

## Task 12: User documentation and live checks

**Files:** `README.md`, `docs/wiki/`, `AGENTS.md`, `docs/changelog/`, `docs/design/gemini.md`.

- [ ] Document turning the route on, with the FAQ link and the suspension risk in the first paragraph.
- [ ] Run the live checks below, each with the owner's approval, and record the results in the design.

## Live checks that need the owner's approval

Each run uses the plan login and carries the suspension risk.

|Check|After|Requests|
|-|-|-|
|The gate|Task 1|4|
|`agy usage --json` renews an expired token, and `agy` stays signed in|Task 4|1 child, no model call|
|A Claude Code session: main model, picker, subagent, image, parallel tools, compaction|Task 9|About 20|
|Claude to Gemini to Codex to Gemini in one conversation|Task 9|About 6|
|Cached token counts on a second turn|Task 9|2|
