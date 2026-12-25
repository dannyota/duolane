# Review read roots

The path check and the folders a [review turn](agy-review-reads.md) may read.
The [rule](agy-review-reads.md#rule) decides which requests reach this check.

## Path check

- The raw string is absolute, has at most 4096 bytes, and has no `.`, `..`, or
  empty segment between `/` separators, checked on the string before anything is
  parsed or resolved. A request that fails here never loads the roots.
- The paths are resolved with symbolic links followed through the bridge's
  shared resolver, which runs one blocking job per distinct path, holds at most
  1024 jobs, and gives the request 1 second within the turn deadline. A path
  that does not resolve in time fails.
- The resolved path lies inside one of the allowed roots, compared by whole path
  components after both are resolved, so `/src/app-2` is not inside `/src/app`.

## Allowed roots

The canonical workspace is always a root. A read wholly within it needs no Git
metadata. Load additional roots on the first request with a resolved path
outside the workspace that passes the tool and path checks. Reuse them for the
review task, including follow-up prompts. Loading uses one shared resolver job
with at most 2 seconds within the turn deadline. The request waits for the load,
and a timeout leaves no additional roots. Cancellation ends the check.

A link file is opened with `O_NOFOLLOW` and `O_NONBLOCK`, must be a regular file
of at most 4 KiB by `fstat`, and its value is its content with one trailing `\n`
or `\r\n` removed. A relative path in it is resolved against the folder named
below. A folder that must be real is checked with `lstat` and must be a
directory, not a symbolic link.

The following checks affect only additional roots.

1. `HOME` must be set, absolute, and resolvable to load additional roots.
2. Resolve the workspace `W` and inspect only its own `.git`. A missing or
   symlinked `W/.git` leaves the workspace as the sole root. This includes a
   workspace inside a repository or dotfiles repository that lacks its own
   `.git`.
3. When `W/.git` is a directory, use it as the common directory `C`. When it is
   a link file of the form `gitdir: <path>`, resolve the path against `W` to
   find the worktree's Git directory `G`. Resolve `G/commondir` against `G` to
   find `C`. Require `G` to be `C/worktrees/<name>` and `G/gitdir` to resolve
   against `G` to `W/.git`.
4. Require a real `C/worktrees` directory. Stop at the 65th entry and discard
   all additional roots. Each entry `E = C/worktrees/<name>` must be a real
   directory with `<name>` as one normal path component.
5. For each entry `E`, require `E/commondir` to resolve against `E` to `C` and
   `E/gitdir` to name `R/.git`. Open `R/.git` as a link file and require its
   `gitdir:` path to resolve against `R` to `E`. Skip a removed worktree.
6. Add each verified `R` except `W`, `/`, `$HOME`, or an ancestor of `$HOME`.

The bridge discovers only linked worktrees as additional roots. A bare `.git`
folder and a main worktree's Git directory look alike without reading Git
configuration. A main worktree outside `W` and worktrees linked through
`core.worktree` are therefore outside the detected roots.
