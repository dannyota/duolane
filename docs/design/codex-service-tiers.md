# Codex service tiers

A Codex request runs on the standard tier unless it asks for another one. This
document owns how a request, a per-model setting, and the global setting choose
the tier (owner, 2026-12-06).

## Tiers

| Value                | Sent as     | Offered by                           |
| -------------------- | ----------- | ------------------------------------ |
| `fast` or `priority` | `priority`  | Every Codex model                    |
| `ultrafast`          | `ultrafast` | ChatGPT models with tier support     |
| `flex`               | `flex`      | Every Codex model                    |
| `default`            | not sent    | Every Codex model, the standard tier |

For ChatGPT, the [catalog](codex.md#model-catalog) advertises ultrafast when
`service_tiers` contains an object with `id` equal to `ultrafast` or
`additional_speed_tiers` contains the string `ultrafast`. The
[Codex model definitions](https://github.com/openai/codex/blob/main/codex-rs/protocol/src/openai_models.rs)
give the two field formats. Any JSON array in either field overrides the
built-in list, even an empty array or one with only malformed items. duolane
ignores non-array fields and malformed or unrelated items without dropping the
model. The built-in list applies only when neither field is an array, including
when the entry is missing.

The same rule governs exact suffixes, advertised variants and the tier sent for
the final model after overrides and search moves.

duolane narrows the chosen tier to one the resolved model offers, because the
backend serves an unavailable tier at standard speed without an error. Ultrafast
falls back to priority. The [OpenAI API key](openai-api-key.md) source offers no
ultrafast, so there it always falls back.

## Sources

- Suffix. `-fast` on an allowed exact Codex model id or on a family alias
  requests priority. On ChatGPT an allowed exact id accepts `-ultrafast` only if
  the model offers it. An unlisted family id on ChatGPT accepts `-fast` and
  rejects `-ultrafast`. The API key accepts both on eligible ids and sends
  priority for either. A family alias always accepts `-ultrafast`, because its
  target changes with the catalog. The Claude aliases take no tier suffix.
- `codex.serviceTiers` in `config.json` maps a model key to a tier, for example
  `{"sol": "ultrafast", "terra": "fast"}`.
- `codex.serviceTier` in `config.json`, or `DUOLANE_CODEX_SERVICE_TIER`, which
  wins over the file value, sets one global tier for every Codex model.

`codex.serviceTiers`, `codex.serviceTier`, and `DUOLANE_CODEX_SERVICE_TIER`
accept every value in the table. `default` in `codex.serviceTiers` opts a model
or a family out of the global tier. JSON `null` leaves a setting unset.

A `codex.serviceTiers` key is one of two forms, matched exactly and in lower
case as written:

- A family: `terra`, `sol`, `astra`, or `luna`. The `claude-` forms are not
  keys.
- A model id that the [model catalog](codex.md#model-catalog) slug rule accepts,
  such as `gpt-6.1-sol`. That rule already excludes tier suffixes, family
  aliases, and Claude aliases.

## Precedence

Highest first:

1. A tier suffix on an override model (`codex.model` or `DUOLANE_CODEX_MODEL`).
2. A tier suffix on the requested model name.
3. The `codex.serviceTiers` entry for the resolved upstream model id.
4. The `codex.serviceTiers` entry for the family of the resolved upstream model.
   A model has a family only when its id is `gpt-<version>-<family>`; any other
   id, such as `gpt-5.4`, skips this step.
5. The global tier.

Steps 3 and 4 use the model that will run, so they apply however the request
named it: a family alias, a `claude-` alias, an exact id, a Claude alias
override, a pinned version, an auto-review replacement, or a Luna request that
hosted search moved to Sol.

A suffix wins over the settings because duolane advertises `sol-fast` beside
`sol`, and a request for one must get the tier it names. The settings are
defaults for names without a suffix.

## Invalid settings

- A wrong JSON type, such as a `codex.serviceTiers` that is not an object or an
  entry that is not a string, stops `duolane serve` at startup like any other
  malformed setting.
- An unknown tier value, or a `codex.serviceTiers` key in neither form above,
  fails each request in scope before anything is sent upstream, with the error
  an unknown global tier produces. Every entry is checked, also when a suffix or
  another entry wins.
- A valid key that matches no model is not an error and never applies, because
  the catalog of model ids changes without a release.

## Scope

The settings apply to translated `/v1/messages` and `/v1/messages/count_tokens`
requests on both Codex sources. Standalone search carries only the suffix tier.
Other Codex routes take no tier from the settings.
