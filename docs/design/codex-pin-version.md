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

- `codex.pinVersion` in `config.json` is a string of one to three numeric
  components, such as `"6.1"`. `DUOLANE_CODEX_PIN_VERSION` overrides it; an
  empty value clears it. Unset means no pin, which keeps today's behavior.
- An invalid value from either source is ignored with one warning at start, and
  the other source, or no pin, applies. `duolane config` lists the source in
  use.
- The pin applies to the four Codex family aliases, with or without a tier
  suffix, on every route that resolves them. Full model IDs and the Claude
  aliases' ordered target lists are not changed.

## Selection

- A candidate matches the pin when its version, cut to the number of components
  the pin has, equals the pin, comparing components as integers. With the pin
  `6.1`, `gpt-6.1-terra` and `gpt-6.1.5-terra` match and `gpt-6.2-terra` and
  `gpt-6-terra` do not; with `6`, every 6.x matches.
- When the family has a matching candidate, the alias selects the highest one by
  the existing rule, from the catalog and then from the built-in models.
- When it has none, the alias selects the family's newest model as if there were
  no pin, so with the pin `6.2` and no Terra 6.2, `terra` selects the newest
  Terra. The proxy logs this once per family and pin.
- The selection is made once per request and held across retries, as today.

## Tests

Pin parsing from config and environment, including invalid and empty values;
selection of a two- and a three-component match, a one-component pin, a family
with no match that falls back to newest whether newer or older versions exist,
and a tier suffix; full IDs and Claude aliases unchanged; and the
`duolane config` source line.
