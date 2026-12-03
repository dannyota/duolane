# Codex alias version pin

A Codex family alias such as `terra` selects the newest version of its family
([Codex route](codex.md)). A user who prefers another generation, for example
6.1 while 6.2 is out, had to type full model IDs everywhere. This document owns
one setting that pins the version every family alias selects (owner,
2026-12-03).

## Approaches

- One version pin for every family, chosen by the owner. One value moves every
  alias at once, a later patch of the pinned version still updates on its own,
  and a family without that version keeps working.
- A pinned model ID per family, rejected: the user has to name a model for each
  family and edit every entry when moving on.
- A version cap, rejected by the owner: a family without the capped version
  should use its newest model, not an older one.

## Setting

- `codex.pinVersion` in `config.json` and `DUOLANE_CODEX_PIN_VERSION` hold a
  pin: one to three components of ASCII digits joined by `.`, such as `6.1`.
  Surrounding whitespace is trimmed first, so a value of only spaces is empty,
  and leading zeros in a component are ignored, so `06.1` is `6.1`.
- The environment variable wins when it is set. Set to an empty value, it clears
  the pin from the file. In the file, a missing key, `null`, or `""` means no
  pin.
- The file value is read as any JSON value, so a number such as `6.1`, or any
  other non-string, is invalid without making the rest of `config.json`
  unreadable. An invalid value from either source counts as not set, so the
  other source, or no pin, applies.
- The pin is read when a request starts, as `codex.fullLane` is, and one value
  holds for the whole request, across sources and retries.
- The startup summary of overrides shows `codex.pinVersion (env)` when the
  environment variable is set, valid or empty, and otherwise
  `codex.pinVersion: <pin>` for a valid file pin. An invalid value shows no
  line.

The pin applies wherever a Codex family alias is resolved: `terra`, `sol`,
`astra`, `luna`, and their `claude-` forms, with or without a tier suffix, on
`/v1/messages`, Chat Completions, and native Responses; in `codex.model` and
`autoReviewModel` when they name a family alias, which keep their precedence; in
the model list and the `/model` picker, so `[1m]` describes the model the alias
will select; and in the Sol model a Luna search request moves to when its own
version has no Sol. Full model IDs and the Claude aliases' ordered target lists
are not changed.

## Selection

- A candidate's version is padded with zeros to three components, as alias
  selection already does, then cut to the number of components the pin has. It
  matches when the result equals the pin, comparing components as integers. With
  the pin `6.1`, `gpt-6.1-terra` and `gpt-6.1.5-terra` match and `gpt-6.2-terra`
  and `gpt-6-terra` do not; `6` matches every 6.x; `6.0` matches `gpt-6-sol`.
- Each source keeps its own candidates. With the ChatGPT login: the matching
  listed, API-capable catalog entries, as without a pin, then the matching
  built-in models, then the family's newest model as without a pin. With the API
  key: only OpenAI's model list when it has been fetched, or the built-in models
  before that; a family with no match there uses that same list's newest, and a
  family absent from it stays absent, so the request moves to the next source as
  today.
- Among matching candidates the alias selects the highest by the existing rule.
- The selection is made once per request and held across retries, as today.

## Logging

Through the proxy's logger. An invalid pin is a warning, which the logger also
prints to standard error when no dashboard owns the terminal. A family without a
match is the designed outcome and is informational:

- An invalid pin is logged at start, and again when a request reads an invalid
  value different from the last one logged for that source. The proxy keeps one
  hash per source, the environment and the file, cleared when that source is
  valid or unset. The log names the setting and never the value, which may be a
  secret pasted by mistake.
- A family without a match is logged when a request resolves it, once per
  source, family, and pin: the proxy remembers the last pin logged for each of
  the eight source and family pairs. The model list and the picker never log.

## Tests

- Parsing: valid forms, whitespace, leading zeros, four components, letters, an
  empty or blank environment value clearing a file pin, `null` and `""` in the
  file, and a numeric file value beside `authToken` that leaves `authToken` in
  effect.
- The summary line for each case above.
- Selection with the ChatGPT login: two- and three-component matches, a
  one-component pin, `6.0` against a one-component model, a match only among
  built-in models, and a family with no match whether newer or older versions
  exist.
- Selection with the API key: a fetched list with and without a match, an empty
  list, and the built-in models before the list arrives.
- A `claude-` form, a tier suffix that the pinned model narrows, `codex.model`
  naming a family alias and a full ID, Chat Completions and native Responses,
  the picker's `[1m]`, and the Luna search move.
- One pin for a request whose config changes between two sources, and the
  fallback logged once per source, family, and pin, two invalid sources logged
  once each over many requests without their values, and never from the model
  list or the picker.
