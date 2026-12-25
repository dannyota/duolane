# Account Switcher Plan

> **For agentic workers:** Follow the repository's [workflow](../../instructions/workflow.md). The primary owns Git.

**Goal:** When a session runs out of usage, one action moves it to another profile and resumes the same conversation in the same terminal. Around that, make the active account and its headroom visible from every monitor view, warn before and when a profile runs out, and later hold several ChatGPT accounts.

**Architecture:** Each slice is one pull request that leaves `master` green and lands its design text with its code. Switch and resume comes first because it is the point of the work: `duolane claude` supervises Claude Code instead of replacing itself, so it can restart the session under another profile with `--resume <session-id>` when the monitor or the plugin asks. The status rule and the percent display come first, because the chip, the overlay, and the notices all render them. The overlay replaces the current quick switch and keeps its selection path. The Codex accounts slice follows accepted ADR 0008.

**Tech stack:** Rust, ratatui and its test backend, crossterm mouse capture.

**Spec:** [Monitor accounts](../design/monitor-accounts.md), [Monitor notices](../design/monitor-notices.md), [Claude accounts](../design/claude-accounts.md), [live usage](../design/live-usage.md), [monitor](../design/monitor.md), and [Codex](../design/codex.md).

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

**Files:** `src/claude_accounts/roster.rs`, `src/claude_accounts/profile_state.rs`, `src/tui/accounts.rs`, `src/tui/accounts/selection.rs`, `src/tui/accounts/controls.rs`, `src/tui/accounts/picker.rs`, `src/tui/accounts/render.rs`, `src/tui/accounts/notices.rs`, `src/tui/chrome.rs`, `src/tui/key.rs`, `src/tui.rs`.

- [x] Design in [Monitor notices](../design/monitor-notices.md).
- [x] Move `confirm`/`confirm_with` from `src/tui/accounts.rs` into `src/tui/accounts/selection.rs` to stay under the 700-line gate, expose `limited_reset_at`/`limited_expiry` from `roster::status` on `ProfileState` plus a shared newest-per-`LiveAccount` helper reused by `verified_totals`, and implement bounded in-memory episode tracking (stop showing at `expiry`, remove at `expiry + 60s` or fresh non-limited reading, saved > card > roster priority) in `src/tui/accounts/notices.rs`.
- [x] Wire rendering and dismissal across `src/tui/chrome.rs`, `src/tui/accounts/controls.rs` (ranking in-flight switches at Priority 1, clearing only successes on new episodes), `src/tui/accounts/render.rs` (passing `inner.width`, `now`, `zone`), `src/tui/accounts/picker.rs`, `src/tui/key.rs`, and `src/tui.rs` (recording the drawn Overview footer notice so `Esc` dismisses only what is visible after detail/overlay/selection, and selection changes from any origin dismiss other accounts' episodes while same-profile save dismisses its own).
- [x] Add the 10 behavior-named tests in [Monitor notices](../design/monitor-notices.md#tests), including 120, 80, and 60 column buffer snapshots.

### 5. Sessions left on the previous profile (#147)

**Files:** `src/config.rs`, `src/config/monitor.rs`, `src/config/auto_review.rs`, `src/intercept/launch/client.rs`, `src/intercept/launch.rs`, `src/intercept.rs`, `src/tui/accounts.rs`, `src/tui/accounts/controls.rs`, `src/tui/accounts/picker.rs`, `src/tui/accounts/render.rs`, `src/tui/accounts/session_reminder.rs`, `src/tui/accounts/session_switch.rs`, `src/tui/accounts/session_switch_worker.rs`, `src/tui/chrome.rs`, `src/tui/key.rs`, `src/tui/mouse.rs`, `src/tui/overlay.rs`, `src/tui.rs`, `docs/wiki/Configuration.md`.

- [x] Design in [Monitor notices](../design/monitor-notices.md).
- [x] Move `auto_review_model`/`auto_review_effort` into `src/config/auto_review.rs` to keep `src/config.rs` under 700 lines, add `monitor.sessionSwitchReminder` (default `true`) and `DUOLANE_MONITOR_SESSION_SWITCH_REMINDER` in `src/config/monitor.rs` (validated by `check_config_file()`, reported in `config_override_summary_lines()`, documented in `docs/wiki/Configuration.md`), and add a checked live-launch scan helper in `src/intercept/launch/client.rs` re-exported through `src/intercept/launch.rs` and `src/intercept.rs` (no changes to `src/monitor*`, the proxy, or `src/intercept/wrapper.rs`).
- [x] Implement the background probe (grouping all live launches by canonical UUID first, canonicalizing `SessionSnapshot.session_id`), reminder lifecycle, Overview/Usage banner, `o` key, `?` help entry (`render_help_overlay` height 19), modal `Sessions on <prev>` overlay (`PROJECT`, `SESSION`, `AGE`; UUID focus clamped to previous index on removal; `S`, `D`, `Esc`/`q`; `MonitorLayer::Blocked`; copy-notice suppression), and `session_switch.rs` / `session_switch_worker.rs` / `key.rs` handoff carrying `expected_profile` (refusing and re-probing if moved), preferring `selected`, keeping `Switch session` open when invoked from Usage, and routing Usage-origin progress/refusals/disconnects to the Usage message line.
- [x] Add the 9 behavior-named tests in [Monitor notices](../design/monitor-notices.md#tests), including 120, 80, and 60 column buffer snapshots.

### 6. Several ChatGPT accounts (#149)

**Files:** [ADR 0008](../adr/0008-codex-accounts.md), new `docs/design/codex-accounts.md`, and the design files listed in ADR 0008.

- [x] Write and revise [ADR 0008](../adr/0008-codex-accounts.md): isolated `0700` Codex homes under `<config>/codex-accounts/` with single-line `config.toml` (`cli_auth_credentials_store = "file"`), `default` as `~/.codex`, manual per-request selection (HTTP 500 on invalid selection, never affecting Anthropic or API-key-only traffic), home-identity-keyed `home_fd` stores and catalogs, deadlock-free lock rule, read-only unselected accounts everywhere, `codex debug models` catalog refresh after login, dropping `~/.codex/config.toml` copying, and one two-section `n` switcher with one chip per provider.
- [x] Owner accepted the OpenAI terms risk and ADR 0008 (2026-12-25).
- [x] Signed-out disposable `CODEX_HOME` spike on codex-cli 0.177.4 (2026-12-24): `codex logout` exits 0 when logged out, `-c` is deprecated, CLI writes `auth.json.lock` and `auth.lock`, and `codex debug models` prints catalog without a model turn (no `models_cache.json` written while signed out).
- [ ] Signed-in disposable `CODEX_HOME` spike (needs owner): with `cli_auth_credentials_store = "file"` in `config.toml`, verify `codex login` creates `0600` `auth.json` with `email` and `chatgpt_account_id`, whether `codex debug models` writes `models_cache.json` when signed in, and whether `codex logout` revokes server-side tokens.
- [x] **6a. Store, locks, and CLI:** implement `<config>/codex-accounts/` checked `0700` store, single-line `config.toml` replaced before every Codex CLI run, name validation, directory identity (`--expect` / `--expect-absent`), `.selected`, `.selector.lock`, `.account-<name>.lock` (shared without waiting for `use <name>` and `list`, held by `use` until `.selected` is written; none for `default`; exclusive for `login` and `remove`, confirming before locking and rechecking after), the home's `auth.json.duolane.lock` (created only by `login`; taken by `login` and `remove` after the account lock with a 40 second wait and held until they end), `duolane codex accounts login|list|use|remove` (requiring a terminal for `login` and `remove`; checking every direct entry of the home before each Codex CLI run; unlinking `.duolane-ready`, running `codex logout` if `auth.json` exists, and unlinking `models_cache.json`, `auth.json`, `auth.json.lock`, and `auth.lock` before re-login; running `codex debug models` post-login and publishing `.duolane-ready` last; skipping `codex logout` on remove if `auth.json` is absent or the home is unsafe; unlinking `.duolane-ready` first on remove), empty-env filtering and override warnings for `CODEX_HOME` / `DUOLANE_CODEX_AUTH_FILE`, `duolane codex auth status` / missing-login hints, and the path of the default login or override in `duolane codex auth login|device|logout`; land `docs/design/codex-accounts.md`, `docs/design/security.md`, `README.md`, and `docs/wiki/`.
  - Move to a new `src/account_store/`, keeping Claude profile behavior: `store.rs`, `store/acl.rs`, `store/safe_mode.rs`, and `access_hint.rs` (`settings_read` takes a file name and size limit); `valid_name`; the directory identity from `identity.rs`; `inherit_login_lock` from `default_login.rs`; the directory listing, depth walk, and depth limit from `remove_preflight.rs`; `Signals` and `clean` from `roster.rs`. Drop the `0700` check on the target from `remove_dir_tree_nofollow`, keep its type, owner, and identity checks, and set the target to `0700` before unlinking. Add a lock attempt that polls until a deadline, a replace that ignores the old file, and a bounded child run that kills the child's process group at a deadline or on a signal.
  - Test `login`: creates a `0700` home, writes `config.toml` before each run, and registers last; passes the home, working directory, and stripped environment to the child; runs `codex logout` only when `auth.json` exists and continues when it fails; deletes the old `auth.json` and Codex CLI lock files but not the home's file lock, so a failed or cancelled re-login leaves the account signed out; does not register a missing, `0644`, or tokenless `auth.json`; survives a failing or hanging `codex debug models`; aborts unregistered on a signal during `codex debug models`; and honors `--expect` and `--expect-absent`.
  - Test the entry check: a symlink or a hard link in the home, also as `auth.json`, makes `login` refuse before it changes anything, names the path, and leaves the link target unchanged; symlinks under `tmp/` do not.
  - Test the terminal rule: `login`, and `remove` with and without `--yes`, change nothing and take no lock without a terminal.
  - Test the locks: `login` and `remove` change nothing while another process holds the file lock, and take it once it is free; a killed duolane leaves both locks with the running child.
  - Test `remove`: keeps the account when `codex logout` fails; removes a `0755` and a `0500` home; refuses a home of another user; skips the run without `auth.json` and, with a message, on an unsafe home; refuses an unsafe `.selected` before `codex logout`; resets only its own selection; does not follow symlinks; and refuses a home replaced during the prompt.
  - Test `use`: saves only a `signed in` or `signed in (idle)` account, repairs an invalid `.selected`, and keeps the account lock until `.selected` is written.
  - Test `list` and `codex auth status`: every `LOGIN` state, ignored invalid entries, a symlinked `~/.codex`, `same as` only when account ID and full email match, no token in the output, no changed login, API key lines and one error on a selection failure, and no failure from a broken `.selected` under an override.
  - Test shared rules: `login default` and `remove default` are refused; a non-empty override wins and warns, and an empty one is ignored; `use` and `remove` fail and `list` shows `busy` while `login` runs; an unsafe store and an invalid name are refused.
- [x] **6b. Proxy resolution, refresh locks, and state isolation:** (the compaction and continuation account rule landed in #234) wire one shared Codex account resolver across `/v1/messages`, `count_tokens`, `/v1/chat/completions`, `/v1/responses`, images, and transcription (consulting `.selected` only when `chatgpt` is used, returning HTTP 500 on invalid selection without fallback); key per-home auth managers by home identity with pinned `home_fd` (`openat` + `O_NOFOLLOW`; a named-home refresh opens the existing private `auth.json.duolane.lock` without `O_CREAT`, `default` and overrides create it as today without a new mode check; no `create_dir_all`), per-home `AsyncMutex` then `auth.json.duolane.lock` across the exchange and the save (marker and login file checked under the lock, never created by a refresh in a named home, no account lock), `bind_account` on every 401 refresh path including search, images, and transcription (accepting the bound credential ID and its in-process exchanges, and otherwise requiring a known and equal account ID and user), and `PoolKey` and `ContinuationState` extended with the home identity of every home (relying on lazy eviction and existing `CodexSources` single-slot skip marks); land `docs/design/codex.md`, `docs/design/continuation.md`, `docs/design/openai-api-key.md`, `docs/design/architecture.md`, and `docs/design/security.md`.
- [x] **6c. Per-account model catalog, aliases, pins, and discovery:** replace the single catalog slot with a home-identity-keyed cache reading `<home>/models_cache.json` via pinned `home_fd` (no cross-home fallback) snapshotted once per request for family aliases, `codex.pinVersion` (clearing the 4 `ChatGpt` slots in `PIN_FALLBACK_LOG` on home change), `codex.fullLane`, `codex.serviceTiers`, `codex.baseInstructions`, `codex.accessProgram`, `GET /v1/models`, `duolane models`, `duolane claude`, and `duolane intercept setup`; land `docs/design/codex.md`, `docs/design/codex-pin-version.md`, `docs/design/codex-access-program.md`, and `docs/design/intercept.md`.
- [ ] **6d. Monitor ChatGPT accounts, live usage, chip, and switcher:** add per-account ChatGPT live usage bound to `(home identity, account tag)` (card-only on Overview, all accounts while Usage is open, strictly read-only `auth.json` for unselected accounts everywhere, `signed in (idle)` as a valid switch target without suggestion mark, rejected/missing excluded, deduplication by account ID and email), the ChatGPT accounts table and actions (`use`, `login`, `remove`) with `--expect` rechecks, Codex card account title/summary, one two-section `n` switcher and one chip per provider (Claude first), `CODEX_HOME`/`DUOLANE_CODEX_AUTH_FILE` override refusal, anonymous `/monitor` snapshot tests, and ratatui 120/80/60 snapshot tests; the design is `docs/design/monitor-codex-accounts.md`. All four parts need 6b merged, land in this order, leave `master` green, and update the design text that says slice 6d adds them. New code goes in new modules: `src/tui.rs`, `src/tui/accounts.rs`, `src/tui/accounts/controls.rs`, and `src/tui/accounts/live_usage.rs` are close to the 700-line limit, and `src/tui/profile_table.rs` has 691 lines with its inline tests, which move to their own file first.
  - [x] **6d-1a. Accounts table:** the account reader with the binding, the table with its override and failure states, focus by provider and name across both tables, the stacked layout, the card title, and the anonymity tests. Only the login in use has usage, through the existing single slot, which compares the binding instead of the account of the last Codex request (`src/tui/accounts/live_view.rs`, `src/tui/accounts/cards.rs`). Every other `signed in` row reads `not checked`, no row has `★`, the only button is `R Refresh`, and `n` and the header stay Claude only. Remove the side-by-side path from 180 cells (`src/tui/accounts/render.rs`, `src/tui/accounts/live_view.rs`, `src/tui/subscription.rs`) and its text in `docs/design/monitor.md`. Also land the ChatGPT row of `docs/design/tui-selection.md` and the replaced pane rules in `docs/design/live-usage.md`.
    - Reuse: the rows and states of `src/codex_accounts/commands.rs` (split reading from printing, no lock for the monitor, the subject); `Columns`, `Row`, `RowLabel`, and `summary` of `src/tui/profile_table.rs` (a column set without `PLAN` and `LOGIN`, the lane color, the reset time step); the states of `src/claude_accounts/profile_state.rs` (windows with their own length); the title in `src/tui/accounts/cards.rs`.
    - Tests: `monitor_rows_match_codex_accounts_list`, `reading_accounts_takes_no_lock_and_writes_nothing`, `account_reader_keeps_no_token`, `selection_from_another_terminal_appears`, `accounts_table_snapshot_{120,80,60}`, `override_table_snapshot`, `selection_failure_shows_its_text_and_no_card_numbers`, `login_state_wins_over_usage_status`, `other_window_length_shows_on_message_line_and_counts`, `custom_base_url_shows_no_usage`, `tables_stack_at_every_width`, `table_without_focus_shrinks_first`, `arrows_cross_from_claude_to_chatgpt_rows`, `click_in_other_table_lands_on_selected_row`, `value_hides_when_binding_changes`, `codex_card_title_names_login_in_use`, `hostile_email_is_filtered_in_table`, `monitor_snapshot_json_names_no_chatgpt_account`, `attached_and_demo_monitors_show_no_chatgpt_accounts`.
  - [x] **6d-1b. Usage per account:** read-only usage for the other accounts, the forced refresh and retry of the login in use, rejection marks, same-account sharing, `★`, and the card summary.
    - Reuse: `src/tui/accounts/live_usage.rs` (one slot per home identity and account tag in place of the single slot); the suggestion of `src/claude_accounts/profile_state.rs`; the last line of the Claude card in `src/tui/accounts/cards.rs`.
    - Tests: `overview_reads_login_in_use_and_usage_reads_all`, `unselected_login_near_expiry_is_not_refreshed`, `unselected_refreshes_on_use_account_sends_no_request`, `login_in_use_retries_one_401_after_refresh`, `read_only_account_never_retries_a_401`, `rejected_login_is_asked_only_by_key_or_button`, `new_credential_clears_rejection`, `same_account_rows_share_one_call`, `opening_usage_keeps_chatgpt_floor_and_two_call_limit`, `new_selection_is_asked_at_once`, `closing_usage_cancels_other_accounts_only`, `refreshes_on_use_and_rejected_logins_are_never_suggested`, `codex_card_summary_names_fullest_other_account`.
  - [ ] **6d-2. Actions:** `Enter`, `a`, `l`, and `d` with their buttons, account check, confirmations, refusals, and handoffs.
    - Reuse: `select_in` of `src/codex_accounts/commands.rs` (optional expected selection and binding, no lock wait for the monitor); `Action` and the overlays of `src/tui/accounts/controls.rs` and `src/tui/accounts/quick.rs` (a provider that sets the arguments, labels, and texts); `run_handoff` of `src/tui/actions.rs` (the terminal as standard error for the two commands).
    - Tests: `use_refuses_changed_selection`, `actions_refuse_changed_account`, `use_checks_account_and_user_of_default`, `use_reports_busy_lock_without_waiting`, `use_repairs_an_invalid_selection`, `chatgpt_actions_pass_recorded_identity`, `chatgpt_handoff_gives_terminal_as_stderr`, `login_and_remove_drop_that_accounts_usage`, `chatgpt_confirmations_snapshot`, `chatgpt_refusal_texts`, `message_line_follows_its_priority`, `account_poll_leaves_confirmation_and_name_entry_alone`, `reload_key_cancels_chatgpt_confirmation`, `override_refuses_use_and_allows_login_and_remove`, `claude_action_blocks_chatgpt_action`, `confirmation_keys_win_over_usage_keys`, `hostile_email_is_filtered_in_confirmation`.
  - [ ] **6d-3. Switcher and chips:** the two-section switcher, both header chips, and the help text for `n` and `Tab`. Also land the README and `docs/wiki/` pages that describe the monitor.
    - Reuse: `src/tui/accounts/picker.rs` and `src/tui/accounts/picker_chrome.rs` (rows, footer, frame); `target`, `is_candidate`, `fullest`, and `Chip` of `src/tui/accounts/quick.rs`; the chip drawing in `src/tui/chrome.rs`.
    - Tests: `two_section_switcher_snapshot_{120,80,60}`, `switcher_keys_cross_sections`, `n_skips_rejected_and_missing_logins`, `switcher_uses_account_without_confirmation`, `switcher_closes_when_focused_account_changes`, `switcher_section_shows_override_and_takes_no_focus`, `switcher_login_and_manage_keep_the_focused_account`, `switcher_keys_win_over_view_keys`, `header_chips_snapshot_{120,80,60}`, `chip_dot_is_red_for_a_red_status`, `chip_click_opens_its_section`, `hostile_email_is_filtered_in_switcher`.
