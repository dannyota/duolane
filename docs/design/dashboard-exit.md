# How a dashboard ends

`duolane` first remembers its terminal and decides from it whether a run is
interactive. Until the dashboard starts, a signal has its default action. Before
any of that it sets `SIGCHLD` to its default action: a launcher that ignores it
makes the Linux kernel reap children itself and free their process IDs for
reuse. A stop sends nothing to a child that is already reaped.

- `duolane monitor` and `duolane demo` exit with 0 on the first quit or signal.
- `duolane serve` shuts down on a confirmed `q`, `Ctrl-C`, `SIGTERM`, `SIGINT`,
  or `SIGHUP`. It closes its listeners first, then cancels its workers, and
  exits with 0 when they and the open requests are done.
- A `Ctrl-C` or signal during that shutdown forces the quit, also without a
  dashboard: kill every process group it started, restore the terminal, wait for
  nothing else, and exit with 130, whatever else ended it. A `SIGHUP` within 1
  second of a hang-up does not count, because one closed terminal can send two.
- A closed terminal ends a dashboard as its first signal does, also when no
  signal arrives. `serve` then gives open requests at most 30 seconds before it
  forces the quit. An error is this end only when the terminal was gone as the
  error arose. Any other error, such as a closed pipe on standard output, shuts
  down the same way and exits with 1.
- During a [handoff](monitor-accounts.md#account-actions), the first signal
  sends the command `SIGTERM` and gives it 5 seconds. A closed terminal or a
  second signal gives it none. Then its process group is killed, so no child
  keeps an account lock. No result, frame, or new worker follows.

crossterm 0.29 never returns from a read of a closed terminal
([source](https://github.com/crossterm-rs/crossterm/blob/0.29/src/event/source/unix/mio.rs)),
so a separate thread reads after a hang-up check, and no wait for it is
unbounded. It can spin only until the process exits.
