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

**Files:** `src/intercept/wrapper.rs`, a new `src/intercept/supervisor.rs`, `src/claude_accounts/switch.rs`, the proxy user name parsing, `plugin/`, `docs/design/claude-accounts.md`, `docs/design/security.md`, `docs/design/claude-code-plugin.md`.

- [ ] Spike, no merge: with a fake and then a real Claude Code in a disposable profile, find the signal that ends a turn cleanly and check that `--resume <id>` under a second profile keeps the conversation. Record the versions and results in the design.
- [ ] Design the supervisor, the launch id in the proxy user name, the control socket and its secret, and the switch sequence. Write an ADR if the intercept launch contract changes. Get review before code.
- [ ] Failing tests with a fake `claude`: no switch keeps today's behaviour; a switch restarts with `--resume <id>` and the target `CLAUDE_CONFIG_DIR`; a bad secret, an unknown or removed profile, and a second concurrent switch are refused; signals, `Ctrl-Z`, and exit status pass through; the terminal is restored. Then implement.
- [ ] The monitor marks a `limited` session row with `[S Switch]`; a click or `s` opens the existing profile confirmation on the suggested profile, the switcher overlay once #150 lands, and sends the switch. The plugin adds `/duolane:switch [profile]`.
- [ ] Smoke test in a disposable pseudo-terminal with a fake `claude` and mock upstream.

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

**Files:** a new ADR, `docs/design/codex.md`, `docs/design/security.md`; code waits for the owner's acceptance.

- [ ] Write the ADR: an isolated Codex home per account, `default` as the existing login, the selection and lock model shared with Claude profiles, how shared settings are copied with a last-good fallback, and how compaction state stays keyed by account.
- [ ] Update the Codex and security designs. Plan the code slices in this file after the owner accepts the ADR.
