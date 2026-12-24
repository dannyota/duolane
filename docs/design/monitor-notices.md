# Monitor notices

The in-process monitor on Unix raises two proactive notices: a
[limit notice](#limit-notice) when a Claude profile becomes `limited`, and a
[session reminder](#sessions-on-the-previous-profile) when switchable sessions
remain open on a profile after the saved selection changes. Neither notice
switches a profile, stops a process, restarts a session, sends a provider
request, or reads a credential. The attached, demo, and non-Unix monitors never
track or show either notice.

## Placement and priority

Both notices reuse existing chrome without changing the
[five-band layout](tui-layout.md#bands).

On Overview, a notice occupies the bottom footer row as a one-line banner on
`PANEL_BG`, replacing footer hints and their click targets. Priority on
Overview's footer row, highest first:

1. Connection error (`Reconnecting; showing last snapshot: …`).
2. Session-switch lookup or pre-confirmation refusal banner.
3. Clipboard copy notice, suppressed while `Sessions on <prev>` is open and as
   [text selection](tui-selection.md#osc-52-and-terminal-ownership) defines.
4. Limit notice (while the monitor phase is `Running`).
5. Previous-profile session reminder (while `Running` and enabled).
6. Normal footer hints.

In Usage, both notices use the Claude profiles pane's selectable
[message line](monitor-accounts.md#profile-table). Priority on the Usage message
line, highest first:

1. Running account action or in-flight session switch (checked in `note_line`
   before lower items, not through `status`).
2. Unsaved `%` display choice notice.
3. Result of the last account action (including a finished session switch).
4. Result of a profile selection.
5. Limit notice.
6. Previous-profile session reminder.
7. `CLAUDE_CONFIG_DIR` override.
8. Focused profile summary and account details check age.

Clearing and dismissal rules:

- A new limit episode clears only succeeded action messages (`Tone::Good`) and
  plain selection confirmations (`Saved for next launch` or
  `<name> saved for the next launch`) in Usage when no action or switch is busy
  and no unread switcher result is pending; it never clears errors, refusals, an
  unsaved `%` notice, or an in-flight action.
- When a selection change activates the session reminder, clear a plain
  selection confirmation so the reminder shows immediately; never clear a
  refusal or action error.
- Record which footer notice (`None`, `Limit(LiveAccount)`, or
  `SessionReminder`) was actually drawn on Overview's footer, resetting it to
  `None` in Usage and whenever a connection error overwrites the footer. On
  Overview, after [text selection](tui-selection.md#selection-lifetime), modal
  overlays, and an open session or request detail (`detail.is_some()`) claim
  `Esc`, `Esc` dismisses only that recorded notice.
- In Usage, `Esc` keeps returning to Overview without stalling on a notice.
- Whenever `selected` changes to another profile from any origin (switcher,
  Usage `Enter`, or a roster reload), mark active limit episodes of every
  account except the newly selected profile's dismissed. Saving the same profile
  again dismisses its own episode. Closing the switcher without saving or
  hitting a refusal leaves active limit notices in place.
- Pressing `D` inside `Sessions on <previous>` dismisses the session reminder.

## Limit notice

The limit notice reads only the verified fresh
[profile state](monitor-accounts.md#profile-state) values that
[live usage](live-usage.md) already produces. It never merges
`claude-usage.json`, triggers no refresh, and uses the existing `STATUS` and `★`
rules in `src/claude_accounts/profile_state.rs`. Expose structured
`limited_reset_at` and `limited_expiry` from `roster::status` on `ProfileState`
so the notice never parses status strings.

### Episode key and lifecycle

An episode is keyed in monitor memory only by verified `LiveAccount` (lowercased
email and organization) and stores
`{ reset_at: Option<u64>, expiry: u64, dismissed: bool }`. `reset_at` comes from
`Status::Limited(Option<u64>)`; `expiry` is the maximum
`window.resets_at.unwrap_or(observed_at + length)` across limited windows
(18,000 seconds for `5h`, 604,800 for `week`), matching `roster::status`.

On each monitor tick and state update at wall-clock `now`:

1. Remove every episode with `expiry + 60 <= now`. An episode stops showing at
   `expiry` (`now < expiry` is required to display) and is removed 60 seconds
   later or earlier on a fresh non-limited reading, absorbing minute-truncated
   `/usage` reset times without re-firing a dismissed episode.
2. Collapse verified fresh readings by `LiveAccount` to the single reading with
   the newest `observed_at`, through one shared helper reused with
   `verified_totals` in `src/claude_accounts/profile_state.rs`.
3. For each collapsed fresh non-limited reading (`available`, `near limit`, or
   `no limits reported`), remove that account's episode.
4. For each collapsed fresh `Status::Limited(reset_at)`, insert
   `{ reset_at, expiry, dismissed: false }` and raise one notice if absent; if
   active, update `reset_at` and `expiry` in place without changing `dismissed`.
   Repeated readings, reset jitter, a 429 gaining a reset time later, or a
   second window hitting 100% never re-trigger a dismissed notice, while a
   visible notice updates its reset time in place.
5. Stale values, `refreshing`, failed refreshes (`unknown`), and unverified
   readings neither start nor clear an episode.

Roster and lifecycle rules:

- `default` participates identically to named profiles once verified.
- Two profiles sharing one verified account share one episode and raise one
  notice, naming the saved profile if it holds that account, else the Claude
  card's active profile, else the first matching profile in roster order.
- If no roster profile holds an episode's account (removed, replaced, or signed
  out), stop showing its notice while keeping the bounded episode until removal.
- When several distinct accounts have displayable (`!dismissed && now < expiry`)
  episodes, show one at a time in priority order: saved profile's account,
  Claude card profile's account, then roster order, appending `(+N more)` when
  `N > 0` others remain and width allows. `Esc` dismisses only the shown
  episode.
- Episodes stay in monitor memory only, keeping the
  [account details](monitor-accounts.md#account-details) boundary; monitor
  restart starts empty.

### Notice text and quick switch

```text
! work limited, resets 14:00. n to switch to personal (12%)
```

- `!` and `<profile> limited` use `RED` (never colour alone); `n` uses `TEAL`.
- Format `reset_at` in the monitor's local time zone as `HH:MM` on the same
  local calendar date as `now` and `Mon D HH:MM` (such as `Dec 28 14:00`)
  otherwise. Omit `, resets <time>` when `reset_at` is `None`.
- Include `. n to switch to <target> (<pct>)` only when `CLAUDE_CONFIG_DIR` does
  not override selection and `ProfileState`'s `★` profile is an eligible
  [Quick switch](monitor-accounts.md#quick-switch) target against the saved
  selection. Format `<pct>` from the `★` profile's fuller fresh window in the
  chosen `%` [display](monitor-accounts.md#profile-table) (`(12%)` or
  `(88% left)`), omitting it for a fresh `no limits reported` result.
- Pressing `n` while a notice shows runs the existing
  [Quick switch](monitor-accounts.md#quick-switch) opener unchanged, focusing
  `★` when eligible and keeping all existing `n` rules and blocks.

## Sessions on the previous profile

After the saved Claude selection changes to another profile, the in-process Unix
monitor lists open switchable sessions proven to still run on the previous
profile and offers `[S Switch and resume]` through the existing per-session
[switch in place](switch-in-place.md). It never runs `--continue` in
`duolane serve`'s directory and never stops or restarts a session without
confirmation.

### Proving a session's profile

A live launch record is the only proof of a session's profile. The proxy,
`MonitorState`, `MonitorSnapshot`, `SessionSnapshot`, and `/monitor` HTTP JSON
do not change, and protocol version 1 stays unchanged. The attached and demo
monitors learn nothing new.

- Scan `launches/` on a cancellable background worker using all
  [control channel](switch-in-place.md#control-channel) checks.
- Group all live launches with a valid canonical `session` UUID across all
  profiles first; include a UUID only when its total live-launch count is 1 and
  its `profile` equals the previous saved profile. Ambiguous UUIDs (even with
  other or missing `profile` files), invalid `session` or `profile` files, and
  sessions without a live launch record are excluded.
- Launches without switching in place have no live launch record and are not
  listed: `duolane claude -w`, `-p`, explicit `CLAUDE_CONFIG_DIR`,
  `duolane intercept setup`, gateway mode, and non-switchable `default` launches
  (`src/intercept/wrapper.rs` does not change).
- Canonicalize `SessionSnapshot.session_id` via `canonical_session` when
  matching `MonitorSnapshot.sessions` for project (last non-empty path
  component) and age from `last_seen` (`<1m`, `2m`, `1h5m`); fall back to the
  8-character UUID prefix and `-` when absent.

### Reminder lifecycle, overlay, and keys

- Start: whenever the in-process Unix monitor observes `selected` change from a
  known non-empty profile `prev` to a different non-empty profile `next` (from
  the switcher, Usage `Enter`, or a roster reload), while
  `monitor.sessionSwitchReminder` is enabled and `CLAUDE_CONFIG_DIR` does not
  override selection, run a background launch probe for `prev`. Startup load,
  saving the same profile, and error-recovery reloads never start a reminder.
- Activate and refresh: show the reminder only when the probe returns at least
  one session on `prev`. While active, re-probe off the draw thread at most
  every 2 seconds, on `r`, when opening the overlay, and after a session switch
  completes.
- End: clear the reminder and close its overlay when zero live launches remain
  on `prev`, on dismiss (`D` in the overlay or `Esc` on the visible Overview
  banner), when `selected` changes again (probing the new previous profile),
  when `CLAUDE_CONFIG_DIR` override becomes active, or on monitor exit.
- Banner and message line text (`!` in `YELLOW`, `o` in `TEAL`; singular
  `1 session still on`):

  ```text
  ! 2 sessions still on work (duolane 2m, api 15m) · o switch
  ```

- Opening key: `o` (case-insensitive) in Overview or Usage opens the modal
  `Sessions on <prev>` overlay while the reminder is active, and is listed in
  the `?` help overlay (raising `render_help_overlay` height to 19 so `Esc` is
  not clipped). `o` does nothing when no reminder is active, while typing a
  name, during a busy action or switch, or under any modal overlay.
- Modal overlay: rounded `TEAL` border on `BG` reusing `picker.rs` chrome
  helpers, titled `Sessions on <prev>`, blocking underlying clicks, drags, and
  [text selection](tui-selection.md#selection-lifetime). Columns are `PROJECT`,
  `SESSION` (8-character UUID prefix), and `AGE`, sorted by newest `last_seen`
  first (`-` last), then UUID. Focus tracks canonical session UUID, highlighted
  with `SELECTED_BG`; if a re-probe removes the focused UUID while other rows
  remain, focus moves to the previous index clamped to the remaining rows.
- Overlay keys and mouse:
  - `↑`/`↓` and `j`/`k` move focus; a left click on a row focuses that UUID
    (revalidated against frame size and drawn targets).
  - `S` (case-insensitive) or clicking `[S Switch and resume]` acts only on a
    currently listed focused UUID, closes the overlay, and starts the existing
    [per-session in-place switch](monitor-accounts.md#switch-a-session-in-place)
    carrying `expected_profile = Some(prev)` and preferring `selected` before
    `★` and table order. If lookup finds the launch left `prev`, refuse with
    `<label> is no longer on <prev>` and re-probe instead of opening
    `Switch session`. From Usage, `poll_accounts()` keeps `Switch session` open
    (cancelling only on non-`Running` phase or a blocking overlay), and lookup
    progress (`Checking <label>…`), refusals, and worker disconnects show on the
    Usage message line.
  - `D` (case-insensitive) or clicking `D dismiss` dismisses the reminder and
    closes the overlay.
  - `Esc`, `q`, or clicking `Esc close` closes the overlay without dismissing
    the reminder or asking to quit. Clicks outside the overlay do nothing; help,
    setup, and shutdown take precedence when open over it.

### Configuration

| Environment variable                      | Config key                      | Default |
| ----------------------------------------- | ------------------------------- | ------- |
| `DUOLANE_MONITOR_SESSION_SWITCH_REMINDER` | `monitor.sessionSwitchReminder` | `true`  |

- `monitor.sessionSwitchReminder` is an optional boolean in `config.json`'s
  optional `monitor` object, type-checked at startup by `check_config_file()`.
- `DUOLANE_MONITOR_SESSION_SWITCH_REMINDER` overrides it with standard boolean
  values (`1`/`true`/`yes`/`on` vs `0`/`false`/`no`/`off`, trimmed, ASCII
  case-insensitive); invalid values fall through to `config.json`, then `true`.
- Read once at monitor start, listed in `config_override_summary_lines()` when
  set, and disables only the session reminder, never the limit notice.

## Bounds and narrow panes

- Every displayed profile name, project label, and session id passes
  [terminal output](security.md#terminal-output) sanitization within the
  [security limits](security.md#limits). No email, token, or credential appears
  in either notice or overlay.
- Bounds: at most 64 limit episodes in memory (evicting dismissed entries first,
  then earliest `expiry`); truncate sorted `Sessions on <prev>` rows to 64 with
  no pseudo-row; existing `launches/` scan and file limits in
  [control channel](switch-in-place.md#control-channel) and
  [security limits](security.md#limits); at most one background probe thread,
  cancelled and joined on shutdown.
- Limit notice narrowing (one line, 3 forms): full -> compact
  `! <profile> limited, resets <time> · n → <target>` -> `! <profile> limited`
  ellipsized to fit.
- Session reminder banner narrowing (one line, 2 forms): up to 2
  `<project> <age>` items (project capped at 16 cells, plus `+<M>` for the rest)
  when it fits -> `! <N> sessions still on <prev> · o switch` ellipsized to fit.
- `Sessions on <prev>` overlay: `PROJECT` (up to 22 cells), `SESSION` (8 cells),
  and `AGE` (6 cells) all fit at every width `>= 47` where the footer fits. Rows
  scroll to keep the focused UUID in view. Close the overlay below 47 columns or
  below 6 rows (borders, header, one row, separator, footer).
- Short Usage panes follow the message line's visibility rule; Overview's 1-row
  footer always fits.

## Tests

Use `TestBackend`, fake clocks, toy rosters, temporary config/state directories,
and synthetic snapshots, including 120, 80, and 60 column buffer snapshots.

Limit notice:

- `fresh_limit_raises_one_notice_with_reset_and_suggestion`
- `repeated_limited_reading_and_reset_time_change_do_not_retrigger`
- `reset_reading_or_expiry_plus_grace_clears_episode_and_rearms`
- `stale_refreshing_and_failed_readings_neither_start_nor_clear_episode`
- `default_shared_account_newest_observation_and_multi_account_priority`
- `limit_notice_omits_suggestion_when_unavailable_saved_or_overridden`
- `limit_notice_renders_on_overview_footer_and_usage_message_line_with_priority`
- `n_opens_switcher_esc_dismisses_drawn_banner_and_selection_change_dismisses_others`
- `limit_notice_sanitizes_text_and_fits_120_80_and_60_columns`
- `attached_and_demo_monitors_never_show_limit_notice`

Previous-profile sessions reminder:

- `unique_live_launch_proves_profile_across_all_launches_and_canonicalizes_snapshot_ids`
- `monitor_snapshot_json_adds_no_profile_or_launch_fields`
- `selection_change_starts_reminder_clamps_focus_and_clears_when_done`
- `o_opens_overlay_and_s_switches_from_overview_and_usage_preferring_saved_selection`
- `stale_reminder_row_refuses_switch_and_reprobes`
- `d_in_overlay_and_esc_on_overview_dismiss_reminder`
- `session_switch_reminder_setting_defaults_on_disables_via_config_or_env_and_rejects_bad_type`
- `reminder_overlay_and_banner_sanitize_text_bound_rows_and_fit_120_80_and_60_columns`
- `attached_demo_and_overridden_monitors_never_show_session_reminder`
