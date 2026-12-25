# Codex alias version pin

A Codex family alias such as `terra` selects the newest version of its family
([Codex route](codex.md)). A user who prefers another generation, for example
6.1 while 6.2 is out, had to type full model IDs everywhere. This document owns
one setting that pins the version every family alias selects (owner,
2026-12-03), or each family's version on its own (owner, 2026-12-04).

## Approaches

On 2026-12-12 Codex CLI 0.177.3 listed `gpt-6.3-astra` and 0.174.0 omitted it.
An older CLI could replace the newer cache.

- Exact family ids and per-family pins for versions missing from the cache,
  chosen by the owner on 2026-12-12. The backend decides access.
- A separate catalog fetch by duolane, rejected by the owner. It adds a network
  request and requires claiming a Codex
  [`client_version`](https://github.com/openai/codex/blob/main/codex-rs/codex-api/src/endpoint/models.rs)
  fixed in a release or invented by duolane.
- One version pin for every family, chosen by the owner. One value moves every
  alias at once, a later patch of the pinned version still updates on its own,
  and a family without that version keeps working.
- A version pin per family in the same setting, chosen by the owner on
  2026-12-04, so one family can stay on another generation while the rest move.
  A second setting for the families was rejected: the user would need a
  precedence rule between two keys.
- A pinned model ID per family, rejected: the user has to name a model for each
  family and edit every entry when moving on.
- A version cap, rejected by the owner: a family without the capped version
  should use its newest model, not an older one.

## Setting

- A pin is one to three components of ASCII digits joined by `.`, such as `6.1`.
  Surrounding whitespace is trimmed first, so a value of only spaces is empty,
  and leading zeros in a component are ignored, so `06.1` is `6.1`.
- `codex.pinVersion` in `config.json` is a string, the pin for every family, or
  an object. An object's keys are `*`, the pin for every family without its own
  entry, and the family names `terra`, `sol`, `astra`, and `luna`, written in
  lower case without spaces. Each value is a pin, or `null`, `""`, or a string
  of only spaces for no pin. `{"*": "6.1", "astra": "6.0"}` pins Astra to 6.0
  and the other families to 6.1, and `{"*": "6.1", "luna": ""}` leaves Luna
  unpinned.
- `DUOLANE_CODEX_PIN_VERSION` holds the same setting as a comma-separated list.
  Surrounding whitespace on the whole value is trimmed first; an empty result
  clears the pin from the file. Otherwise the value is split on `,`. An item
  without `=` is the `*` pin, and `family=pin` is one family's pin, with an
  empty pin meaning no pin: `6.1,astra=6.0,luna=`. Whitespace around items,
  names, and pins is trimmed, and family names compare without case. `*` is
  written only without `=`.
- The environment variable wins when it is set, as a whole: the file's entries
  are not merged into it.
- A value is invalid as a whole when any part of it is: an unknown family name
  or object key, the same family or `*` twice, an invalid pin, an empty list
  item such as in `6.1,`, `*=` with or without a pin, or in the file an entry
  that is not a string or `null`. Duplicate keys in the file object are refused,
  not resolved to the last one. The file value is read on its own, so a number
  such as `6.1`, or any other value that is not a string or an object, is
  invalid without making the rest of `config.json` unreadable. An invalid value
  from either source counts as not set, so the other source, or no pin, applies.
- A valid value that pins no family at all, such as a missing key, `null`, `""`,
  `{}`, `{"*": null}`, or `{"luna": ""}`, means no pin.
- Each family uses its own entry, where an empty entry leaves it unpinned, or
  the `*` pin when the family has no entry. This is the family's effective pin.
- The setting is read when a request starts, as `codex.fullLane` is, and one
  value holds for the whole request, across sources and retries.
- The startup summary of overrides shows `codex.pinVersion (env)` when the
  environment variable is set, valid or empty. Otherwise, for a valid file value
  that pins at least one family, it shows `codex.pinVersion: <pins>`: the `*`
  pin if set, then `family=pin` or `family=none` for each family with its own
  entry in the order `terra`, `sol`, `astra`, `luna`, joined by a comma and a
  space, such as `6.1, astra=6.0, luna=none`. An invalid value, or one that pins
  no family, shows no line.

The family's effective pin applies wherever a Codex family alias is resolved:
`terra`, `sol`, `astra`, `luna`, and their `claude-` forms, with or without a
tier suffix, on `/v1/messages`, Chat Completions, and native Responses; in
`codex.model` and `autoReviewModel` when they name a family alias, which keep
their precedence; and in the model list and the `/model` picker, so `[1m]`
describes the model the alias will select. When a Luna search request has no Sol
of its own version, it resolves `sol` with Sol's effective pin. Full model IDs
and the Claude aliases' ordered target lists are not changed.

## Selection

- A candidate's version is padded with zeros to three components, as alias
  selection already does, then cut to the number of components the pin has. It
  matches when the result equals the pin, comparing components as integers. With
  the pin `6.1`, `gpt-6.1-terra` and `gpt-6.1.5-terra` match and `gpt-6.2-terra`
  and `gpt-6-terra` do not; `6` matches every 6.x; `6.0` matches `gpt-6-sol`.
- Each source keeps its own candidates. With the ChatGPT login: the matching
  listed, API-capable entries of the request's
  [account catalog](codex-accounts-requests.md#model-catalog), as without a pin,
  then the matching built-in models. With the API key: only OpenAI's model list
  when it has been fetched, or the built-in models before that.
- Among matching candidates the alias selects the highest by the existing rule.
- If no candidate matches a family's own pin, the alias selects the
  [exact id](codex.md#model-catalog) `gpt-<pin>-<family>` with the normalized
  pin's component count. For example, `astra=06.3` selects `gpt-6.3-astra`. The
  same slug limits and source eligibility apply as if the caller had typed that
  id. duolane skips an API key whose fetched list lacks the id. A backend
  refusal never causes a switch to another version.
- If no candidate matches `*` (including a string pin or a bare environment
  pin), the alias selects as if unpinned. With `{"*": "6.1", "astra": "6.3"}`,
  Luna keeps its newest version if it lacks 6.1. A family absent from a fetched
  API list stays unavailable there.
- [Luna search](codex.md#lanes) prefers a known full-lane Sol of Luna's version
  even when Luna is unlisted. Otherwise the `sol` alias considers only known
  full-lane candidates. Only Sol's own pin can select an unlisted Sol. duolane
  never constructs one from Luna's version. A pinned Sol the catalog lists as
  Lite-only is not unlisted, so the pin falls back as a `*` miss does. Every
  Luna moves, whatever its catalog Lite field says. Before choosing a source,
  duolane checks the final Sol id against the same slug limits and source
  eligibility rules as a direct request, including when Sol's pin supplies the
  exact id.
- The selection is made once per request and held across retries, as today.

## Logging

Through the proxy's logger. An invalid value is a warning, which the logger also
prints to standard error when no dashboard owns the terminal. Falling back to
another version when `*` has no match is expected and informational.

- An invalid value is logged at start, and again when a request reads an invalid
  value different from the last one logged for that source. The proxy keeps one
  hash per source, the environment and the file, cleared when that source is
  valid, empty, or unset. The log names only the setting, never a key, family
  name, or value from the input, which may be a secret pasted by mistake.
- Only a `*` miss that selects another version, or a Luna search move whose
  pinned Sol is Lite-only, logs `codex_pin_version_fallback`. An exact selection
  or a skipped source never logs a fallback. The event is logged once per
  source, family, and pin: the proxy remembers the last pin logged for each of
  the eight source and family pairs. Selecting a different Codex home clears the
  four ChatGPT entries. The model list and the picker never log.

## Tests

- Parsing: valid forms, whitespace, leading zeros, four components, letters, an
  empty or blank environment value clearing a file pin, `null` and `""` in the
  file, and a numeric file value beside `authToken` that leaves `authToken` in
  effect.
- Family pins: an object with `*` and one family, a family alone, `""` and
  `null` entries, `{}`, an unknown family, a numeric entry, and the environment
  list with a family name in upper case, a duplicate, an empty item, two `*`
  pins, and `astra=`; an environment value replacing a file object as a whole.
- Selection with family pins: a family with its own pin, a family on `*`, a
  family with neither, and a family cleared under `*` by `""`, `null`, or
  `luna=`.
- Whole-value rejection: `{"*": "6.1", "unknown": "6"}`, `6.1,astra=bad`,
  `*=6.1`, a key in upper case in the file, and duplicate file keys apply no
  pin, and `secret=6.1` never puts `secret` in the log.
- The summary line for each case above, including an object written as
  `{"luna": "6", "terra": "6.1"}` shown in the order `terra=6.1, luna=6`, and
  values that pin no family showing no line.
- A Luna search move where Luna and Sol have different effective pins, and where
  Sol takes the `*` pin.
- Selection with the ChatGPT login: two- and three-component matches, a
  one-component pin, `6.0` against a one-component model, a match only among
  built-in models, and a family with no match whether newer or older versions
  exist.
- With no matching version, `astra=06.3` selects `gpt-6.3-astra` on ChatGPT and
  skips an API key whose fetched list lacks it. Neither logs a fallback. The
  same miss on `*` selects the newest available version and logs once.
- ChatGPT rejects a pinned id marked `supported_in_api: false` or longer than
  128 bytes, including a Sol id selected during a Luna search move.
- Selection with the API key: a fetched list with and without a match, an empty
  list, and the built-in models before the list arrives.
- A `claude-` form, a tier suffix that the pinned model narrows, `codex.model`
  naming a family alias and a full ID, Chat Completions and native Responses,
  the picker's `[1m]`, and the Luna search move.
- One pin for a request whose config changes between two sources, and the
  fallback logged once per source, family, and pin, two invalid sources logged
  once each over many requests without their values, and never from the model
  list or the picker.
