# Testing

- Write the failing test first. A bug fix keeps a test that fails without the fix.
- Tests drive real code paths with only the network faked. Mock upstreams use loopback listeners and shapes copied from recorded or documented responses.
- Tests never touch the owner's home directory. Every test binary includes `tests/support/hermetic.rs`, which points HOME, the XDG and platform directories, `DUOLANE_CONFIG_DIR`, `DUOLANE_STATE_DIR`, and `CODEX_HOME` at a per-process temporary directory before `main` runs. It also removes the caller's `CLAUDE*`, `CODEX*`, `OPENAI*`, `ANTHROPIC*`, `DUOLANE_*`, `*_PROXY`, and `NODE_EXTRA_CA_CERTS` variables, so a test sees only what it sets, also when the binary is run by hand. It then sets `TEST_ENV_SCRUBBED`; a test process that has it changes nothing, so a child keeps what its parent passed. A test that starts a child with a cleared environment and caller variables sets the marker for it. A new test binary must include it.
- A process test sets the environment of its child explicitly.
- When you set `HOME` for a test run from a shell, set it for the test command only, never for Git commands, because Git reads the commit identity and signing key from it. Tests must not spawn Git.
- Name a test after the behavior it proves.
- Tests run under nextest, one process per test, through `make test`. Plain parallel `cargo test` is not supported, because the Codex connect gate, connection counters, and refresh lock are process-wide; `make test` fails when cargo-nextest is not installed.
- A test never depends on wall-clock margins or sleeps for ordering: use a paused tokio clock and explicit signals, bound every wait on a mock with the shared watchdog, and prove that no extra connection was opened by checking the listener queue after the operation ends. `.config/nextest.toml` stops any test that runs past 3 minutes.
- Keep tests minimal (owner): one test per rule, with a hostile and a legitimate case. No exhaustive variants.
- Security fixes include the hostile case and the legitimate case that must keep working.
- Live checks against real Claude or ChatGPT accounts run only with the owner's approval for that run. Mocks do not prove upstream behavior, so state which claims stay unverified.
