# Claude proxy reading

What the in-process monitor shows for a Claude profile when its
[live usage](live-usage.md) check fails (owner, 2026-12-27).

The usage endpoint can refuse checks while the account works: on 2026-12-27 it
answered HTTP 429 for six profiles at once, one of them at 9% of its five hour
window. The proxy still sees the current numbers on each Claude response. After
`check throttled`, a refresh the user asked for can make it see them with a
[quota message](claude-quota-message.md).

- When a check fails as `timed out`, `check throttled`, or `not available`, the
  profile shows the proxy's newest
  [recorded reading](claude-accounts.md#plan-usage) for that profile name.
  `signed out` never does, and `access disabled` only with a
  [newer reading](claude-quota-message.md#result).
- It needs the account details to report a login for the profile's current
  directory, and that login to match the account the failed check found, if it
  found one. When they differ, the details are checked again and no reading
  shows until they agree. A profile without a reading keeps `unknown` and the
  reason.
- One value per account: when the check of any profile verified to hold an
  account failed for one of those reasons, every profile verified to hold it
  shows the newest value among their fresh live values and proxy readings. A
  live value shows as live. A profile that is refreshing, signed out, or refused
  with `access disabled` and no newer reading keeps its own state. The rows, the
  card, the header chip, the switcher, the switch targets, and the confirmations
  all take this one value.
- A refreshing card keeps its earlier live value only while no newer reading of
  the account exists, and otherwise shows `refreshing`.
- A window whose reset has passed, or that has no reset and is older than its
  own length, is dropped. A reading left without a window is no reading.
- The reading is read again at most once a second, so it follows the requests
  the proxy serves while checks fail. A check that succeeds replaces it.
- A reading older than the last sign-in duolane ran for that profile is ignored,
  as [plan usage](claude-accounts.md#plan-usage) defines. A login changed inside
  Claude Code is not detected until its first request through the proxy.

## What the view shows

- The numbers and bars show at any age until their window resets, with the age
  as `proxy <age>` in `SEEN` and on the card's button, yellow from 15 minutes
  on. The one line card band marks the Claude segment instead of the shared
  button.
- In a table too narrow for `SEEN`, `STATUS` shows `proxy <age>` instead, except
  that a `limited` row keeps its status.
- The profile switcher shows bars only for a reading less than 15 minutes old,
  and `proxy <age>` alone for an older one.
- Everywhere else that shows a reading's number, the header chip and the
  confirmations for a profile change, also shows `proxy <age>`. A place too
  narrow for the mark drops the number before the mark.
- The [limit notice](monitor-notices.md) ignores readings: a failed check
  neither starts nor clears an episode.
- A proxy reading gives `STATUS` by the `accounts list` rules at any age, so a
  full window stays `limited`, and no switch target, until it resets. From 15
  minutes on it never reads `near limit` and counts in neither
  [the total nor the suggestion](live-usage.md#what-the-view-shows).

## Evidence

- On 2026-12-27 a direct request for each of six `team` profiles, all with an
  unexpired token, got HTTP 429 `rate_limit_error` with `retry-after` 0 to 3327
  and no `anthropic-ratelimit-unified-*` header. The times matched no window
  reset. Claude Code 2.1.358 `/usage`, a minute later, printed both windows for
  the profile with `retry-after` 0 and none for one that had 3195 seconds left.
