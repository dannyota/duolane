# Account Switcher Plan

> **For agentic workers:** Follow the repository's [workflow](../../instructions/workflow.md). The primary owns Git.

**Goal:** Make the active account and its headroom visible from every monitor view, switch Claude profiles in one step, warn before and when a profile runs out, and later hold several ChatGPT accounts.

**Architecture:** Each slice is one pull request that leaves `master` green and lands its design text with its code. The status rule and the percent display come first, because the chip, the overlay, and the notices all render them. The overlay replaces the current quick switch and keeps its selection path. The Codex accounts slice starts with an ADR and waits for the owner.

**Tech stack:** Rust, ratatui and its test backend, crossterm mouse capture.

**Spec:** [Monitor accounts](../design/monitor-accounts.md), [Claude accounts](../design/claude-accounts.md), [live usage](../design/live-usage.md), [monitor](../design/monitor.md), and [Codex](../design/codex.md).

**Issues:** #145, #146, #147, #148, #149, #150.

## Global constraints

- Follow `AGENTS.md`, `instructions/`, and the engineering standard.
- The monitor only advises and saves a selection. It never starts a launch on its own, never stops or restarts a session, and never switches without a key press.
- Read no credential. Plan usage keeps its two sources: the live `claude -p /usage` refresh and the headers the proxy already records.
- The attached and demo monitors show no account email and run no account action, as today.
- Tests are hermetic: ratatui test backend, toy rosters, temporary config and state directories, mock traffic.
- `make check` before every commit. Lower a cap in `scripts/lengths-baseline.txt` when a capped file shrinks.

## Review focus

- One status rule feeds the profile table, the chip, the overlay, the `★` suggestion, and the notices; no view computes its own.
- A stale or missing value never shows a percent, a bar, or a near-limit colour.
- The overlay saves through the existing checked selector and locks, and its refusals match the Usage table's `Enter`.
- Narrow and short panes keep the profile name, the fullest window, and the status visible.
- The session reminder never names a session on a profile it cannot prove, and nothing new reaches the monitor snapshot that the attached monitor must not show.

## Slices

### 1. Near-limit status (#145)

**Files:** `src/claude_accounts/profile_state.rs`, `src/tui/profile_table.rs`, `docs/design/claude-accounts.md`, `docs/design/monitor-accounts.md`.

- [ ] Define `near limit` in the `STATUS` rules: fresh, not limited, and the fullest window at or above 80%. Yellow in the table. `★` prefers a profile below the threshold and falls back to the lowest available.
- [ ] Failing tests at 79%, 80%, 99%, 100%, a stale value, and the `★` tie and fallback cases; then implement.

### 2. Percent display and usage states (#148)

**Files:** `src/tui/profile_table.rs`, `src/tui/accounts/live_view.rs`, the ChatGPT pane, the monitor settings in `src/config.rs`, `docs/design/monitor-accounts.md`, `docs/design/live-usage.md`.

- [ ] Add a `% used` or `% left` monitor setting, defaulting to `used`, with a key to toggle it that saves the choice. Column headers follow it. One formatter renders a window cell for every view.
- [ ] Show a dim `not checked` for a profile with no reading, distinct from `stale` and from a failed refresh. A refreshing row keeps its last value, dimmed.
- [ ] Rendering tests for both modes, `not checked`, refreshing, and stale.

### 3. Account chip and switcher overlay (#150)

**Files:** `src/tui/chrome.rs`, `src/tui/accounts/quick.rs`, `src/tui/overlay.rs`, `src/tui/mouse.rs`, `docs/design/monitor-accounts.md`.

- [ ] Rewrite the Quick switch section: the chip in the top bar of every view, the overlay rows, the `Signed out` group, the single-profile prompt, the `[A Add]` and `[M Manage]` footer, and the cases where the chip and the overlay are hidden.
- [ ] Failing rendering tests for wide, narrow, and short panes, a signed-out profile, a single profile, the `CLAUDE_CONFIG_DIR` override, and the attached monitor; then implement. `Enter` saves through the existing selector; `L` and `A` run the existing handoff actions.
- [ ] Click targets for the chip and the rows reuse the drawn geometry, as the [mouse plan](tui-mouse.md) does.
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

**Files:** a new ADR, `docs/design/codex.md`, `docs/design/security.md`; code waits for the owner's acceptance.

- [ ] Write the ADR: an isolated Codex home per account, `default` as the existing login, the selection and lock model shared with Claude profiles, how shared settings are copied with a last-good fallback, and how compaction state stays keyed by account.
- [ ] Update the Codex and security designs. Plan the code slices in this file after the owner accepts the ADR.
