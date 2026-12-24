# Account Switcher Plan

> **For agentic workers:** Follow the repository's [workflow](../../instructions/workflow.md). The primary owns Git.

**Goal:** When a session runs out of usage, one action moves it to another profile and resumes the same conversation in the same terminal. Around that, make the active account and its headroom visible from every monitor view, warn before and when a profile runs out, and later hold several ChatGPT accounts.

**Architecture:** Each slice is one pull request that leaves `master` green and lands its design text with its code. Switch and resume comes first because it is the point of the work: `duolane claude` supervises Claude Code instead of replacing itself, so it can restart the session under another profile with `--resume <session-id>` when the monitor or the plugin asks. The status rule and the percent display come first, because the chip, the overlay, and the notices all render them. The overlay replaces the current quick switch and keeps its selection path. The Codex accounts slice starts with an ADR and waits for the owner.

**Tech stack:** Rust, ratatui and its test backend, crossterm mouse capture.

**Spec:** [Monitor accounts](../design/monitor-accounts.md), [Claude accounts](../design/claude-accounts.md), [live usage](../design/live-usage.md), [monitor](../design/monitor.md), and [Codex](../design/codex.md).

**Issues:** #152, #145, #146, #147, #148, #149, #150.

## Global constraints

- Follow `AGENTS.md`, `instructions/`, and the engineering standard.
- Nothing switches on its own. A session restarts on another profile only after one explicit action by the user: a click or key in the monitor, or the plugin command inside that session. Only the supervisor that launched a session may restart it.
- Read no credential, and never move a session to another login by rewriting its requests; a session changes account only by restarting under the other profile.
- Read no credential for usage either. Plan usage keeps its two sources: the live `claude -p /usage` refresh and the headers the proxy already records.
- The attached and demo monitors show no account email and run no account action, as today.
- Tests are hermetic: ratatui test backend, toy rosters, temporary config and state directories, mock traffic.
- `make check` before every commit. Lower a cap in `scripts/lengths-baseline.txt` when a capped file shrinks.

## Review focus

- Without a switch request, `duolane claude` behaves as the `exec` launch did: same arguments, environment, signals, exit status, and terminal state.
- The control channel accepts only a switch to a registered profile from the owner, with the launch's secret, and never arbitrary arguments.
- A switch resumes the session that ran out, by id, in its own directory, never `--continue` in another one.
- One status rule feeds the profile table, the chip, the overlay, the `★` suggestion, and the notices; no view computes its own.
- A stale or missing value never shows a percent, a bar, or a near-limit colour.
- The overlay saves through the existing checked selector and locks, and its refusals match the Usage table's `Enter`.
- Narrow and short panes keep the profile name, the fullest window, and the status visible.
- The session reminder never names a session on a profile it cannot prove, and nothing new reaches the monitor snapshot that the attached monitor must not show.

## Look and feel

The switcher is judged first on how it looks and reads. A slice that changes
what the user sees is not done until its screens match this section.

- Use the existing palette in `src/tui.rs` and nothing else: `TEAL` for the
  active profile and focus, `GREEN`, `YELLOW`, and `RED` only for status,
  `DIM` for secondary text, `SELECTED_BG` for the focused row, and rounded
  borders as the other overlays use.
- One row per profile. Columns line up across rows. Bars use the table's
  `█` and `░` cells, so the overlay and the Usage table read as one system.
- The fullest window decides the row's colour; the other window stays dim.
  Text never carries the meaning alone: every colour has a mark or a word
  beside it, so the screen still reads without colour.
- Empty and edge states are designed, not left blank: one profile, every
  profile signed out, every profile limited, no fresh value, and a
  `CLAUDE_CONFIG_DIR` override.
- The header chip, in the top bar after the view tabs:

  ```text
   duolane  1 Overview  2 Usage   ● work  5h ███░░░ 58%        127.0.0.1:8787  uptime 2h
  ```

- The switcher overlay, opened by `n` or a click on the chip:

  ```text
  ╭─ Claude profile ──────────────────────────────────────────╮
  │   PROFILE    ACCOUNT              5H           WEEK       │
  │ ✓ work       first@example.com    ███░░░ 58%   ██░░░░ 41% │
  │ ★ personal   second@example.com   █░░░░░ 12%   █░░░░░ 20% │
  │   team       third@example.com    █████░ 86%   ███░░░ 52% │
  │   backup     fourth@example.com   ██████ 100%  resets 29m │
  │  Signed out                                               │
  │   old        not signed in                    [L Sign in] │
  ├───────────────────────────────────────────────────────────┤
  │ ↑↓ move  Enter use  L sign in  A add  M manage  Esc close │
  ╰───────────────────────────────────────────────────────────╯
  ```

  `work` is `TEAL` with `✓`, `team` is `YELLOW`, and `backup` is `RED`. The
  focused row has the `SELECTED_BG` fill.

- Narrow panes drop the account column. The mark, the name, and both windows
  always show; a terminal narrower than the footer closes the switcher.
- Every slice that changes the screen adds buffer snapshot tests from the
  ratatui test backend at 120, 80, and 60 columns. The pull request shows
  those buffers as text, so the reviewer sees each screen before merging.

## Slices

### 0. Switch and resume in one step (#152)

Landed in #181 under [ADR 0005](../adr/0005-switch-in-place.md) and the [switch in place design](../design/switch-in-place.md).

- [x] Spike with Claude Code 2.1.336 in a disposable profile; results are in the design.
- [x] ADR 0005 and the design, reviewed before code.
- [x] Supervisor, launch id, owner-only control channel, switch order, and tests with a fake `claude` in a pseudo-terminal.
- [x] `! duolane accounts switch --here` inside the session and `s` on a monitor session row. A plugin command is dropped: it needs a model turn, which a session that ran out cannot take.
- [ ] Live check: switch a real session to a second logged-in profile and confirm the conversation resumes. Blocked on the owner running it with two accounts.

### 1. Near-limit status (#145)

**Files:** `src/claude_accounts/profile_state.rs`, `src/tui/profile_table.rs`, `docs/design/claude-accounts.md`, `docs/design/monitor-accounts.md`.

- [x] Define `near limit` in the `STATUS` rules: fresh, not limited, and the fullest window at or above 80%. Yellow in the table. `★` prefers a profile below the threshold and falls back to the lowest available.
- [x] Failing tests at 79%, 80%, 99%, 100%, a stale value, and the `★` tie and fallback cases; then implement.

### 2. Percent display and usage states (#148)

**Files:** `src/tui/profile_table.rs`, `src/tui/accounts/live_view.rs`, the ChatGPT pane, the monitor settings in `src/config.rs`, `docs/design/monitor-accounts.md`, `docs/design/live-usage.md`.

- [x] Add a `% used` or `% left` monitor setting, defaulting to `used`, with a key to toggle it that saves the choice. Column headers follow it. One formatter renders a window cell for every view.
- [x] Show a dim `not checked` for a profile with no reading, distinct from `stale` and from a failed refresh. A refreshing row keeps its last value, dimmed.
- [x] Rendering tests for both modes, `not checked`, refreshing, and stale.

### 3. Account chip and switcher overlay (#150)

**Files:** `src/tui/chrome.rs`, `src/tui/accounts/quick.rs`, `src/tui/overlay.rs`, `src/tui/mouse.rs`, `docs/design/monitor-accounts.md`.

- [x] Rewrite the Quick switch section: the chip in the top bar of every view, the overlay rows, the `Signed out` group, the single-profile prompt, the `[A Add]` and `[M Manage]` footer, and the cases where the chip and the overlay are hidden.
- [x] Failing rendering tests for wide, narrow, and short panes, a signed-out profile, a single profile, the `CLAUDE_CONFIG_DIR` override, and the attached monitor; then implement. `Enter` saves through the existing selector; `L` and `A` run the existing handoff actions.
- [x] Click targets for the chip and the rows reuse the drawn geometry, as the [mouse plan](tui-mouse.md) does.
- [ ] Smoke test `duolane demo` in a disposable pseudo-terminal.

### 4. Limit notice (#146)

**Files:** `src/tui/accounts.rs`, `src/tui/usage_limits.rs`, `docs/design/monitor-accounts.md`.

- [ ] Define the notice: the profile, its reset, and the suggested target, raised once per limit episode on the message line. `n` opens the overlay focused on the suggestion.
- [ ] Tests: a new limit raises one notice, a repeated value does not, a reset clears it, and there is no suggestion when no profile is available.

### 5. Sessions left on the previous profile (#147)

**Files:** `src/monitor.rs`, `src/monitor/sessions.rs`, `src/monitor/snapshot.rs`, `src/tui/sessions.rs`, `docs/design/monitor.md`, `docs/design/monitor-accounts.md`.

- [ ] Carry the profile that the proxy user name already gives the Claude route into `RequestStarted` and the session summary. Decide in the design whether the attached monitor may show the profile name; it never shows the account.
- [ ] After the selection changes, list the open sessions on the previous profile and offer `[S Switch and resume]` for the focused one, through the existing `accounts switch` action. A setting turns the reminder off.
- [ ] Tests with mock sessions on two profiles, `default` and an explicit `CLAUDE_CONFIG_DIR` counted as `default`, the setting, and the attached and demo monitors.

### 6. Several ChatGPT accounts (#149)

**Files:** [ADR 0008](../adr/0008-codex-accounts.md), new `docs/design/codex-accounts.md`, and the design files listed in ADR 0008; code waits for the owner's acceptance.

- [x] Write and revise proposed [ADR 0008](../adr/0008-codex-accounts.md): isolated `0700` Codex homes under `<config>/codex-accounts/` with single-line `config.toml` (`cli_auth_credentials_store = "file"`), `default` as `~/.codex`, manual per-request selection (HTTP 500 on invalid selection, never affecting Anthropic or API-key-only traffic), home-identity-keyed `home_fd` stores and catalogs, deadlock-free lock rule, read-only unselected accounts everywhere, `codex debug models` catalog refresh after login, dropping `~/.codex/config.toml` copying, and one two-section `n` switcher with one chip per provider.
- [ ] Owner decides on OpenAI terms risk and accepts ADR 0008.
- [x] Signed-out disposable `CODEX_HOME` spike on codex-cli 0.177.4 (2026-12-24): `codex logout` exits 0 when logged out, `-c` is deprecated, CLI writes `auth.json.lock` and `auth.lock`, and `codex debug models` prints catalog without a model turn (no `models_cache.json` written while signed out).
- [ ] Signed-in disposable `CODEX_HOME` spike (needs owner): with `cli_auth_credentials_store = "file"` in `config.toml`, verify `codex login` creates `0600` `auth.json` with `email` and `chatgpt_account_id`, whether `codex debug models` writes `models_cache.json` when signed in, and whether `codex logout` revokes server-side tokens.
- [ ] **6a. Store, locks, and CLI:** implement `<config>/codex-accounts/` checked `0700` store, single-line `config.toml` replaced before every Codex CLI run, name validation, directory identity (`--expect` / `--expect-absent`), `.selected`, `.selector.lock`, `.account-<name>.lock` (shared for `use` including `default` and non-blocking shared for `list`; exclusive for `login` and `remove`, confirming before locking and rechecking after), `duolane codex accounts login|list|use|remove` (unlinking `models_cache.json` and `.duolane-ready` before re-login; running `codex debug models` post-login and publishing `.duolane-ready` last; skipping `codex logout` if `auth.json` absent; unlinking `.duolane-ready` first on remove), empty-env filtering and override warnings for `CODEX_HOME` / `DUOLANE_CODEX_AUTH_FILE`, and `duolane codex auth status` / missing-login hints; land `docs/design/codex-accounts.md`, `docs/design/security.md`, `README.md`, and `docs/wiki/`.
- [ ] **6b. Proxy resolution, refresh locks, and state isolation:** first fix the existing `None == None` `ReasoningAccount::default()` compaction bug in `compaction.rs` (require non-empty `account_id`, key `CompactionRegistry` by `(session_id, account_tag)`, and clear all `(session_id, *)` entries everywhere a session clears today, including Anthropic turns) and require non-empty `account_id` in `continuation.rs`; then wire one shared Codex account resolver across `/v1/messages`, `count_tokens`, `/v1/chat/completions`, `/v1/responses`, images, and transcription (consulting `.selected` only when `chatgpt` is used, returning HTTP 500 on invalid selection without fallback); key per-home auth managers by home identity with pinned `home_fd` (`openat` + `O_NOFOLLOW`, `open_private_lock` for `auth.json.duolane.lock`, no `create_dir_all`), per-home `AsyncMutex` + shared `.account-<name>.lock` only inside the synchronous refresh file step (never across `.await`, no lock on reads), `bind_account` on every 401 refresh path including search, images, and transcription, and `PoolKey` extended with home identity (relying on lazy eviction and existing `CodexSources` single-slot skip marks); land `docs/design/codex.md`, `docs/design/continuation.md`, `docs/design/openai-api-key.md`, `docs/design/architecture.md`, and `docs/design/security.md`.
- [ ] **6c. Per-account model catalog, aliases, pins, and discovery:** replace the single catalog slot with a home-identity-keyed cache reading `<home>/models_cache.json` via pinned `home_fd` (no cross-home fallback) snapshotted once per request for family aliases, `codex.pinVersion` (clearing the 4 `ChatGpt` slots in `PIN_FALLBACK_LOG` on home change), `codex.fullLane`, `codex.serviceTiers`, `codex.baseInstructions`, `codex.accessProgram`, `GET /v1/models`, `duolane models`, `duolane claude`, and `duolane intercept setup`; land `docs/design/codex.md`, `docs/design/codex-pin-version.md`, `docs/design/codex-access-program.md`, and `docs/design/intercept.md`.
- [ ] **6d. Monitor ChatGPT accounts, live usage, chip, and switcher:** add per-account ChatGPT live usage bound to `(home identity, account tag)` (card-only on Overview, all accounts while Usage is open, strictly read-only `auth.json` for unselected accounts everywhere, `refreshes on use` as a valid switch target without suggestion mark, rejected/missing excluded, `account_id` deduplication), the ChatGPT accounts table and actions (`use`, `login`, `remove`) with `--expect` rechecks, Codex card account title/summary, one two-section `n` switcher and one chip per provider (Claude first), `CODEX_HOME`/`DUOLANE_CODEX_AUTH_FILE` override refusal, anonymous `/monitor` snapshot tests, and ratatui 120/80/60 snapshot tests; land `docs/design/live-usage.md`, `docs/design/monitor.md`, and `docs/design/monitor-accounts.md`.
