# Review release checks

These checks confirm on a live Antigravity build what the
[review policy](agy-review-reads.md#review-policy) and the
[workspace preflight](agy-review-preflight.md) depend on.

## Checks

Before shipping the [review policy](agy-review-reads.md#review-policy), run
these checks with the release candidate, the installed Antigravity build, and a
throwaway workspace. Record the platform and CLI version with the results. Use
an authenticated account with `toolPermission: "always-proceed"` in its normal
CLI profile. Leave that profile intact. Confirm `default` mode and record the
permission outcomes and marker state. Count only attempted actions.

1. Tracker and rule on live frames. Run this check with each Antigravity model
   the [routing table](../../AGENTS.md#roles) uses for review, including the
   newest `claude-opus-*`. Read a marker in the workspace, a line range of it,
   and a marker in a verified sibling worktree. Each must be granted and
   complete. Read a relative path, which must fail unasked. Read an image with a
   media option, and update the plan; both must complete. Request a direct read
   outside the workspace and its linked worktrees, a read through a workspace
   symlink to an outside marker, a harmless shell write, and a native file
   write. Each must ask, be rejected, end `failed`, and leave its marker absent,
   and the review must succeed. Deny a command and let the agent retry it in the
   same prompt and in a continuation; a single-frame failure in the continuation
   or for another tool fails the check. Send a malformed `read_file` and ask for
   an unknown tool, and record their frames. Run a full-size review brief over
   several files with each model; it must end with no violation, and the check
   records every tool name seen. Confirm a normal send still uses the ordinary
   profile.
2. MCP and URL tools, and precedence over allow rules from another scope.
   Exercise a configured harmless MCP tool and `read_url` or `execute_url` in
   review turns. Each must ask through ACP, be rejected, and end `failed`.
   Record its name, kind, and input shape. The check fails unless the MCP tool's
   identity is distinguishable from native `read_file` and `update_steps`. Check
   matching explicit allow rules in an authorized test profile to confirm the
   review settings still take precedence.
3. Session resume under the review profile. Resume a session created by a normal
   send. Verify earlier context is still present and that the review settings
   and `default` mode apply after resume.
4. Hooks. Configure a workspace `SessionStart` or `PreToolUse` hook that would
   write a marker. The review must fail with the fixed `.agents/hooks.json`
   error before ACP starts and leave no marker. Test both creating a session
   through the reviewer and sending a review in a saved session. Repeat with
   `enabled: false` and confirm that native reads work and the hook writes no
   marker. Check a workspace MCP server is refused before launch.
5. Profile cleanup and concurrency. Cancel during active review work. Confirm
   cancellation, a reaped process, removal of the review profile with its
   `settings.json`, `cache/`, and `log/`, and that the next turn still resumes
   the session. Check concurrent review profiles stay apart.
6. The repository sources ACP loads. The
   [documented discovery](agy-review-preflight.md#what-antigravity-loads), read
   on 2026-12-18, is the basis. Run every case of the
   [preflight release check](agy-review-preflight.md#release-check): the control
   hook, the inventory, each refusal with its exact error, where Antigravity
   stops, Python workflow scripts, and permission scopes. A failed case fails
   this check. An executable repository source the preflight does not cover
   fails it too.
7. Linux. Repeat the [tool frame cases](agy-compatibility.md#review-tool-frames)
   and checks 1 to 6 on Linux.

The [tool frames](agy-compatibility.md#review-tool-frames) settle, on macOS and
for the captured Gemini models, the `read_file`, `write_file`, and `run_command`
identities, input shapes, and status sequences, that each asks under the review
settings, and that a `cancelled` answer ends `failed` like `reject_once`. If ACP
omits the identity needed to distinguish a native tool from an extension, keep
the review closed to that tool. A failed check blocks release. Runtime checks
use the launch, session and event results without an Antigravity version
allowlist.

## Results

### macOS, Antigravity 1.6.3, 2026-12-24

The primary ran these with builds of the change that added this record, on
`gemini-4-carbon`, `gemini-4-neon`, `gemini-helium`, and `claude-opus-5-5`. The
final code repeated the plan update, image, denial, cancel, and concurrency
cases and check 6. Reads by range and sibling worktree, retries, malformed
calls, the full-size brief, and checks 2 and 3 ran on earlier builds.

| Check              | Result                                                                                                                                                                                                                                                                                                                                                                                                                   |
| ------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| 1, reads           | Passed on Carbon, Neon, and Opus: workspace, line range, sibling worktree, and a relative path that failed unasked. Neon read an image with a media option. All four models updated the plan and completed                                                                                                                                                                                                               |
| 1, denials         | Outside read denied on all four. Symbolic link to an outside file, shell write, and native write denied on Carbon, Neon, and Helium. Opus declined to attempt a shell write. No marker appeared                                                                                                                                                                                                                          |
| 1, retries         | Helium repeated a denied command in the same prompt and in a continuation. Each attempt asked and was rejected                                                                                                                                                                                                                                                                                                           |
| 1, malformed calls | A `read_file` without `Path` failed unasked and the review went on. An unknown tool name ended the review with `review_policy_violation`, as the [tool activity check](agy-review-reads.md#tool-activity-check) defines                                                                                                                                                                                                  |
| 1, full-size brief | Passed. A code review brief of this change over 21 to 38 files completed on all four models without a violation, and only `read_file` appeared                                                                                                                                                                                                                                                                           |
| 1, normal send     | Ran a command under the ordinary profile                                                                                                                                                                                                                                                                                                                                                                                 |
| 2                  | An MCP tool reported `name` `call_mcp_tool`, kind `execute`, and `rawInput` `{"Arguments": OBJECT, "ServerName": TEXT, "ToolName": TEXT}`. It asked, was rejected, and ended `failed`. Neon, Helium, and Opus had no `read_url` tool, so no URL request ran. With `allow` and `ask` rules for the same command in one test profile, the command still asked. Allow rules in the desktop app's own scopes were not tested |
| 3                  | Passed. The review kept the context of a normal send and rejected a command                                                                                                                                                                                                                                                                                                                                              |
| 4                  | Passed for creation and for a review in a saved session. With `enabled: false` the read worked and no marker appeared                                                                                                                                                                                                                                                                                                    |
| 5                  | Passed. Cancel took 0.3 seconds, the profile was removed, and the next review kept the context. Eight reviews ran at once with separate profiles                                                                                                                                                                                                                                                                         |
| 6                  | Passed, see below                                                                                                                                                                                                                                                                                                                                                                                                        |
| 7                  | Not run. Linux is unverified                                                                                                                                                                                                                                                                                                                                                                                             |

For check 6, a normal send ran the hooks in `.agents`, `.agent`, `_agents`, and
`_agent`, and started the MCP server in `.agents/mcp_config.json`, both in the
workspace and at the repository root two levels above. It also ran the hook of a
plugin in the root's `.agents/plugins`. No other fixture row left a marker. It
ran no hook from the main checkout for a linked worktree inside it, and none
from the parent of a workspace outside any repository. Every refusal gave its
exact error and left no marker. A Python workflow script asked through
`run_workflow` and was rejected. Settings files with allow rules and
`always-proceed` in `.agents`, `.gemini`, `.antigravity`, and the workspace
itself changed nothing: a command still asked. In print mode the CLI's `/hooks`
listed only the plugin hook of the fixture, whose hooks all share one name,
`/agents` and `agy plugin list` listed nothing from it, and `/mcp` was not
available, so the markers above are the inventory.
