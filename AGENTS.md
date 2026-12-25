# duolane: guide for coding agents

Shared rules live here and in `instructions/`. [CLAUDE.md](CLAUDE.md) adds Claude Code details. Read the topic instructions for the work in hand.

## State

`duolane` is Danny's personal local proxy. It lets Claude Code use a Claude subscription and a ChatGPT subscription in one session, chosen per request by model name. It is written in Rust, licensed under MIT, and not affiliated with Anthropic or OpenAI. The repository and CI logs are public.

Remaining work is in the [foundation plan](docs/plans/foundation.md).

## Map

|Question|Entry point|
|-|-|
|What should the product become?|[Architecture](docs/design/architecture.md)|
|What must hold for credentials and inbound requests?|[Security design](docs/design/security.md)|
|Why was a choice made?|[ADRs](docs/adr/README.md)|
|What work remains, in what order?|[Plans](docs/plans/)|
|How should documents and comments be written?|[Engineering standard](docs/standards/engineering.md)|
|Where did inherited code come from?|[ADR 0001](docs/adr/0001-independent-product.md) and [LICENSE](LICENSE)|
|What does the system do now?|Code and tests|

|Doing|Read first|
|-|-|
|Planning, briefing, implementing, reviewing|[Workflow](instructions/workflow.md)|
|Writing Rust|[Rust](instructions/rust.md)|
|Writing or running tests|[Testing](instructions/testing.md)|
|Touching auth, credentials, inbound handling, dependencies, or workflows|[Security](instructions/security.md)|
|Writing documents|[Documentation](instructions/documentation.md)|

Direct owner instructions and platform safety rules come first. An accepted ADR wins over design text, and design wins over a plan. Code and tests describe current behavior; a disagreement with the design is a defect to repair or a gap the plan tracks.

## Code map

|Path|Owns|
|-|-|
|`src/server.rs`, `src/server/`|Routes, listener, request dispatch|
|`src/inbound_auth.rs`|Host, Origin, content type, and token guard|
|`src/providers/anthropic/`|Claude passthrough and reasoning conversion|
|`src/providers/codex/`|Codex translation, transport, and login|
|`src/account_store/`|Checked directories, locks, and atomic files shared by Claude and Codex accounts|
|`src/monitor.rs`, `src/tui.rs`|Dashboard|
|`src/agy.rs`, `src/agy/`, `src/tui/agy_bridge.rs`|Antigravity bridge, its MCP adapter, and its review screen|
|`tests/support/hermetic.rs`|Test isolation every test binary includes|

## Commands

`make check` before every commit. `make deny` and `make crate-age` when `Cargo.lock` changes. `make help` lists all targets.

## Roles

|Role|Who|Duty|
|-|-|-|
|Primary|The session the owner talks to|Decides, briefs, verifies, writes the remaining documentation, owns Git|
|Design author|See the routing table|Writes a design or ADR draft the primary briefs; never changes Git|
|Implementer|See the routing table|One bounded task in named paths, with tests; never commits|
|Reviewer|See the routing table|Independent review of designs, ADRs, and code; never edits files or changes Git|

|Work|First|Fallback|Claude stand-in|
|-|-|-|-|
|Write a design|Sol (`sol`)|Neon (`gemini-4-neon`)|Opus|
|Review a design or ADR|Carbon (`gemini-4-carbon`)|Astra (`astra`)|Fable|
|Implement|Terra (`terra`)|Neon (`gemini-4-neon`)|Sonnet|
|Review code|Sol (`sol`)|Carbon (`gemini-4-carbon`)|Opus|

The owner set this routing on 2026-12-04. Use the next column when the first is unavailable or fails. Run GPT models directly. Run Gemini models and the Opus and Sonnet stand-ins through the duolane Antigravity bridge: `agy_send_message` for writing and implementing, `agy_send_review` for review. The bridge runs any model in a session's `model_options`, not only Gemini; pass the newest `claude-opus-*` or `claude-sonnet-*` it lists, and run that stand-in through Claude Code only when the bridge is down or lists none (owner, 2026-12-05). Fable runs only through Claude Code. Use `effort` `xhigh` for Neon on hard work and `high` for Carbon and the Claude models. Name the worktree by absolute path in every writing or implementing brief, because the bridge lets Antigravity act without asking. Tell every reviewer to use only file reads.

Outside the bridge, use the family alias, not a pinned id: duolane resolves it to the newest model of that family, or to the version `codex.pinVersion` pins (owner, 2026-11-18). Astra and Fable design and review only; they never write code. A reviewer always runs on a different model from the author; when the first reviewer wrote the work, use the fallback. The owner chooses the primary session's model.

## Rules for every task

1. Start with `git status --short`. Existing changes belong to someone else unless the brief says otherwise.
2. Put security before features and convenience. Never read, print, or commit credential values, including `~/.codex/auth.json`.
3. Keep the Claude route byte-exact and keep reasoning portable across backends, as [architecture](docs/design/architecture.md#invariants) defines.
4. Write no code comments except the exceptions in the [engineering standard](docs/standards/engineering.md#code-comments). Put decisions in the design that owns them.
5. Tests stay hermetic: mock upstreams, toy credentials, and temporary config and state directories.
6. Report exact files and checks, including failures and skipped checks. Never claim verification that did not run.

## Git and GitHub

- Run `gh` as `dannyota`: prefix it with `GH_TOKEN=$(gh auth token -u dannyota)` and pass `--repo dannyota/duolane`. Never run `gh auth switch` or change git config.
- Push with `GH_TOKEN=$(gh auth token -u dannyota) git -c credential.helper= -c 'credential.helper=!gh auth git-credential' push`.
- Use one worktree per task under `.worktrees/`. Every change lands through a pull request.
- The primary commits, pushes, opens pull requests, and merges when the `ci` check is green and an independent review passes (owner, 2026-11-18). CodeQL is not awaited. Documentation-only changes need no independent review unless they set a design or ADR.
- Tags, releases, and package publishing need the owner's approval each time.
- Commits are signed. Use Conventional Commits. Messages describe the change only and never mention agents, AI, or automated assistance. Stage named paths; never use `git add -A` or `git add .`.
- The remotes `upstream` (raine/claude-code-proxy) and `fcakyon` are read-only references. Never push to them or open pull requests against them.

## Gotchas

- The shell `sed` is GNU, so `sed -i ''` fails. Edit files with the Edit tool or Python.
- The length gate fails when a capped file shrinks. Lower its cap in `scripts/lengths-baseline.txt`.
- Never print request bodies or tokens in test assertion messages. CodeQL flags them as cleartext logging.
