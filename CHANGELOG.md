# Changelog

All notable changes to `ded` are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Fixed

- `--children` on an ancestor of `ded` itself (say, the shell that launched it)
  is now refused instead of signalling a tree that includes `ded`.

## [0.1.0]

### Added

- Terminal UI listing running processes busiest first, with a fuzzy filter
  against the process name and full command line (`^`, `$`, `'`, `!`
  operators, smart case, multi-word queries).
- Kill the selection with a `y/N` confirmation prompt, or skip it with
  `-y` / `--yes`.
- `--signal` accepts `TERM`, `KILL`, `INT`, `HUP`, `QUIT`, `USR1`, `USR2`,
  a `SIG`-prefixed name, or a number; `--escalate-after` escalates a still-
  running target to `KILL` (default 2000 ms, `0` disables).
- Scopes: the process alone (default), `--children` (descendants deepest-
  first, selection last), or `--group` (one `killpg`).
- Safety refusals: pid 1, the tool's own pid, a `--group` kill of the group
  containing the tool and its shell.
- `-o` / `--os` / `--quit-after-kill` one-shot mode: quit once the target is
  gone and print what was killed on the normal terminal.
- `--interval` polling floor of 50 ms; refresh-on-demand with `ctrl-r`.
- Homebrew formula and nfpm config producing `.deb` and `.rpm` packages.
