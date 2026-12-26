# ADR 0008: Manage several ChatGPT accounts in isolated Codex homes

Status: accepted 2026-12-25 by the owner.

## Context

duolane reads one Codex login from `$CODEX_HOME/auth.json` (default
`~/.codex/auth.json`, or `DUOLANE_CODEX_AUTH_FILE`) and one sibling
`models_cache.json` ([security](../design/security.md#credentials),
[Codex route](../design/codex.md#model-catalog)). Issue #149 asks for several
ChatGPT accounts in isolated Codex homes with manual switching. Standing owner
rules apply: single-user tool, manual selection only, no automatic rotation,
cross-account ChatGPT fallback, pooling, or load balancing. Unlike
[Claude profiles](../design/claude-accounts.md), which apply per
`duolane claude` launch, the Codex route runs in one long-running
`duolane serve` process shared by all sessions.

### Verified facts

Checked against OpenAI docs, codex-cli 0.177.4, and this repository on
2026-12-24:

- `CODEX_HOME` relocates Codex CLI state; `cli_auth_credentials_store` selects
  `file`, `keyring`, `auto`, or `ephemeral`, and local `requirements.toml` or
  macOS MDM overrides `config.toml`
  ([Config locations](https://learn.chatgpt.com/docs/config-file/config-advanced#config-and-state-locations),
  [Credential storage](https://learn.chatgpt.com/docs/auth#credential-storage)).
- In an empty disposable `CODEX_HOME`, codex-cli 0.177.4 marked `-c key=value`
  deprecated in favor of `config.toml`, created `auth.json.lock` and
  `auth.lock`, exited 0 on `codex logout` ("Not logged in"), and printed the
  catalog on `codex debug models` without a model turn (writing no
  `models_cache.json` while signed out; help states it refreshes unless
  `--bundled` is given).
- duolane never reads `~/.codex/config.toml` and has no TOML parser; all Codex
  proxy settings live in `<duolane config>/config.json` and `DUOLANE_*`.
- Today, each Codex backend builds its own `CodexHttpClient` bound to one fixed
  `codex_auth_file()` (which does not filter empty env strings);
  `CODEX_REFRESH_LOCK` is one process-wide async mutex; `model_catalog.rs` has
  one cache slot; and `bind_account` is missing on 401 refreshes in search,
  images, and transcription.
- Narrow latent bug today: `CompactionRegistry` (`compaction.rs`) compares
  `ReasoningAccount`, where absent `account_id` produces
  `ReasoningAccount::default()`, so two logins lacking `account_id` match
  (`None == None`) and replay opaque compaction items across accounts.
  `ContinuationRegistry` also serializes `null` into `prompt_signature`, though
  `HandshakeIdentity` (`CredentialId`) already blocks cross-account wire replay
  today at the cost of one retry.

### OpenAI terms on several accounts

- Verified first-party docs (not consumer Terms of Use): OpenAI's
  [Sign in with ChatGPT OSS guide](https://developers.openai.com/siwc/token-sharing-open-source/profiles-and-sessions#managing-chatgpt-accounts)
  documents managing multiple accounts ("Your app needs to manage multiple
  account registrations so users can choose an existing ChatGPT account or add
  another" and "Switching accounts does not require signing out of every other
  saved account"), though it governs Sign-in-with-ChatGPT OAuth clients rather
  than Codex CLI `auth.json` or consumer subscription terms. The
  [Codex for Open Source Program Terms](https://learn.chatgpt.com/docs/codex-for-oss-terms#6-fraud-abuse-and-revocation)
  prohibit using "multiple identities or accounts to obtain more than one
  benefit" under that grant program.
- OpenAI's [Terms of Use](https://openai.com/policies/terms-of-use/), effective
  2026-01-01 and read on 2026-12-24, forbid to "circumvent any rate limits or
  restrictions" and to "share your account credentials or make your account
  available to anyone else". Neither they nor the
  [Usage Policies](https://openai.com/policies/usage-policies/), effective
  2026-12-17, limit how many accounts one person may hold or mention switching
  between them.
- **Accepted risk:** switching to a second subscription because the first
  reached its limit can be read as circumventing a rate limit, and OpenAI may
  suspend an account for a breach. The text does not settle it. Manual selection
  without rotation or fallback narrows the risk and does not remove it. The
  owner accepted it on 2026-12-25.
- Not read: the Business Terms, which cover business plans, the terms for the
  EEA, Switzerland, and the UK, and any Help Center article on this topic.

## Decision

1. **Homes, selector, and permissions:** On Unix, store named homes in `0700`
   `<duolane config>/codex-accounts/<name>/` (reusing the Claude name rule and
   checked directory traversal) and save `<name>\n` atomically in `0600`
   `codex-accounts/.selected`. `default` is `~/.codex`, never has a managed
   home, and is never rewritten by named account operations. Absent `.selected`
   means `default`. Non-empty `DUOLANE_CODEX_AUTH_FILE` or `CODEX_HOME`
   overrides `.selected` (empty values are ignored everywhere); CLI `use` and
   `login` warn and monitor selection refuses while overridden.
2. **Per-request resolution, failure, and locks:** One shared resolver serves
   every Codex route and reads `.selected` only when the `chatgpt` source is
   used (plus `count_tokens` when `chatgpt` is first, and discovery/picker when
   enabled). An invalid, unsafe, or unregistered `.selected` returns HTTP 500
   with a fixed message, never falls back to `default` or `api-key`, and never
   affects the Anthropic route. Each request pins an immutable handle keyed by
   home identity `(canonical path, dev, ino, birth time)` with an open verified
   `home_fd` (`openat` with `O_NOFOLLOW` for `auth.json`, `models_cache.json`,
   and `auth.json.duolane.lock` via `open_private_lock`; no `create_dir_all` on
   writes). In-flight requests stay pinned; `bind_account` runs on every 401
   refresh path, including search, images, and transcription. Keep existing
   `CodexSources` single-slot skip marks (clearing on `CredentialId` change).
   Extend `PoolKey` to include home identity alongside `ReasoningAccount` and
   `HandshakeIdentity`, relying on lazy eviction of mismatched entries, TTL, and
   pool bounds. One lock rule: reading `auth.json` takes no account lock because
   it is published atomically; `.account-<name>.lock` is taken shared only in
   the synchronous file step of a refresh (after a per-home `AsyncMutex`, never
   across `.await`), in `use` (including `use default`), and non-blocking shared
   in `list`, and exclusive for `login` and `remove`. `remove` confirms on the
   terminal before taking the lock and rechecks after. Unselected accounts are
   strictly read-only everywhere (no background or Usage-view refresh); only the
   selected account and in-flight requests bound to a deselected account may
   refresh tokens.
3. **Account-bound conversation state:** Keep `duolane:codex:v1:<account tag>`
   encrypted reasoning degradation. Require non-empty `account_id` to record or
   replay continuation or compaction. Bind `ContinuationState` to home identity
   and `ReasoningAccount`. Key `CompactionRegistry` by
   `(session_id, account_tag)` and clear all `(session_id, *)` entries
   everywhere a session clears today (compaction off or Anthropic turn). Keep
   generation-gated reported limits.
4. **No `~/.codex/config.toml` copy:** Drop copying `~/.codex/config.toml`,
   last-good fallback, and monitor config warnings from issue #149. duolane
   reads no `config.toml` key and shares all proxy settings via `config.json`.
   Before every Codex CLI run in a named home, replace `<home>/config.toml`
   (`0600`) with the one line `cli_auth_credentials_store = "file"` instead of
   passing deprecated `-c`, so no run can use the OS keyring.
5. **Per-account catalog, aliases, and pins:** Key catalog caches by home
   identity, reading only `<home>/models_cache.json` with no fallback to
   `~/.codex/models_cache.json` and no catalog fetch by duolane. Snapshot the
   bound home's catalog once per request for aliases, global `codex.pinVersion`,
   lanes, tiers, base instructions, access programs, and `count_tokens`; clear
   the 4 ChatGPT slots in `PIN_FALLBACK_LOG` when the selected home changes.
   `GET /v1/models`, `duolane models`, `duolane claude`, and
   `duolane intercept setup` read the selected account's catalog.
6. **Isolated `login` and `remove`:** Add
   `duolane codex accounts login|list|use|remove`. On an existing named home,
   `login` unlinks `models_cache.json` and `.duolane-ready` before starting
   `codex login`, then runs `codex debug models` (discarded output, bounded
   timeout, same stripped env) to populate `models_cache.json` (failure never
   fails login), and publishes `.duolane-ready` last, after verifying `0600`
   ChatGPT `auth.json`. Missing-login and auth errors name
   `duolane codex accounts login <name>` when `<name>` is selected. `remove`
   refuses `default`, skips `codex logout` when `auth.json` is absent, resets
   `.selected` to `default` if needed, unlinks `.duolane-ready` first, and
   recursively removes `<name>/` with `O_NOFOLLOW`.
7. **Monitor contract:** Keep Codex account names, identities, live usage, and
   actions strictly inside the in-process Unix monitor (HTTP `/monitor`,
   attached, and demo stay anonymous). Bind live usage to
   `(home identity, account tag)`. Unselected accounts stay read-only; an
   expired access token with a refresh token present shows `refreshes on use`,
   stays a valid switch target, and never gets the suggestion mark; a rejected
   or missing login is not a target. Use one `n` switcher overlay with a Claude
   section and a ChatGPT section, and one header chip per provider when width
   allows (Claude first). Leave exact layout, keys, and glyphs to
   `monitor-accounts.md`.

`docs/design/codex-accounts.md` will own the mechanics: directory layout,
stripped env variables, `--expect` identity checks, preflight depth limits,
`codex auth status` output, and lock timeouts.

## Consequences

- Switching applies on the next Codex request without restarting `duolane serve`
  or `duolane claude`, while in-flight requests finish cleanly on their pinned
  home. Concurrent refreshes against `~/.codex/auth.json` while `default` is
  selected remain best-effort against an external Codex CLI, as today.
- Defaults set here and accepted with this ADR: unselected accounts stay
  read-only everywhere including named homes (`refreshes on use` once an access
  token expires); `~/.codex/config.toml` copying is dropped; `login` populates
  `models_cache.json` via `codex debug models`; one two-section `n` switcher and
  one chip per provider (Claude first).
- If the spike shows `codex debug models` writes no `models_cache.json`, fresh
  named homes fall back to built-in models and pins until Codex CLI populates
  the cache: newer catalog-only versions are absent from family aliases,
  `codex.baseInstructions` sends no template, `daybreak_blue` fails locally with
  HTTP 400, `ultrafast` uses built-ins only, and non-family catalog ids are
  unavailable.
- Design docs changing after acceptance (unchanged until then): new
  `docs/design/codex-accounts.md`, `codex.md` (`#model-catalog`,
  `#base-instructions`, `#transport-and-retries`), `security.md`
  (`#credentials`, `#limits`), `continuation.md` (`#recording-a-response`,
  `#continuing`, `#the-socket-without-continuation`), `codex-pin-version.md`
  (`#selection`), `codex-access-program.md` (`#scope-and-compatibility`),
  `openai-api-key.md` (`#sources`, `#commands`, `#moving-to-the-next-source`),
  `live-usage.md` (`#chatgpt-subscription`, `#when-it-runs`,
  `#what-the-view-shows`), `monitor.md` (`#views`, `#usage-cards`, `#usage`,
  `#reported-limits`), `monitor-switcher.md` (`#quick-switch`),
  `monitor-accounts.md` (`#profile-table`, `#profile-state`, `#account-details`,
  `#account-actions`), `intercept.md` (`#model-picker`), `architecture.md`
  (`#routing`, `#codex-route`, `#reasoning-across-backends`), plus `README.md`
  and `docs/wiki/`.

## Unverified behavior

- **OpenAI terms:** no first-party text settles manual switching between
  accounts of one person ([terms](#openai-terms-on-several-accounts)).
- **Signed-in Codex CLI spike (needs owner):** confirm in a signed-in disposable
  `CODEX_HOME` with `config.toml` setting `cli_auth_credentials_store = "file"`
  whether `codex debug models` writes `models_cache.json`, whether `auth.json`
  is written `0600` with `email` and `chatgpt_account_id` claims, and whether
  `codex logout` revokes server-side tokens.

## Alternatives rejected

- **Per-request or per-session selection:** pollutes transcripts, pickers, and
  agents; blocks switching a running session off a limited account without
  restarting; edges toward pooling.
- **Copying or swapping `auth.json`:** rewrites `~/.codex`, duplicates rotating
  refresh tokens, and mismatches `models_cache.json`.
- **Automatic rotation, cross-account fallback, pooling, or load balancing:**
  rejected by standing owner rule and raises rate-limit circumvention risk.
- **Copying `~/.codex/config.toml`:** duolane never reads it, and copying can
  import `keyring` or workspace locks that break isolated logins.
- **Proxy restart to switch / refreshing unselected accounts:** restarting drops
  active sessions; refreshing unselected accounts mutates idle credentials and
  races an open Codex CLI on `~/.codex`.
- **Sharing `~/.codex/models_cache.json` or fetching catalogs from duolane:**
  leaks plan entitlements across accounts; direct fetches were rejected in
  [Codex alias version pin](../design/codex-pin-version.md).
- **Reading Codex credentials from OS keyring or passing deprecated `-c`:**
  relies on undocumented keyring keys or deprecated flags.

## History

- 2026-12-24: proposed for issue #149; revised after design review.
- 2026-12-25: accepted by the owner, with the OpenAI terms risk above.
- 2026-12-25: the [design](../design/codex-accounts.md) refines three mechanics.
  A refresh takes the home's file lock and no account lock, and `login` and
  `remove` take both, so no token exchange overlaps a sign-out. `use default`
  takes no account lock, because nothing takes that lock exclusively. `default`
  and overrides may keep a symlinked `models_cache.json`, as they can today.
- 2026-12-25: the layout, keys, and glyphs of the monitor's ChatGPT views live
  in [Monitor Codex accounts](../design/monitor-codex-accounts.md), because
  `monitor-accounts.md` has no room for them.
- 2026-12-25: two login states have clearer words. `refreshes on use` reads
  `signed in (idle)`, and `unsafe` reads `file error`.
