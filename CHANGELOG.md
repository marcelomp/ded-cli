# Changelog

All notable changes to `ded` are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- Column sorting. Click a column header to sort by it — numbers lead with the
  busiest end, text with the alphabet; clicking the sorted header again flips
  the direction, and the header carries an `▲`/`▼` showing it. `ctrl-s`
  resets to busiest-first. The mouse is captured while the interface runs:
  clicks select rows, the wheel scrolls the selection.

### Changed

- The process scanner now pauses entirely while the list is frozen behind a
  filter: snapshots were being withheld anyway, so the scan was pure waste.
  `ctrl-r` still fetches exactly one fresh snapshot through the pause.
- The default poll interval is 1500 ms, matching btop and htop; `--interval`
  is unchanged for a faster cadence.
- Snapshots are much cheaper to absorb. A snapshot identical to the one
  already on screen is dropped outright, and one that only changes cpu and
  memory numbers no longer restarts the fuzzy matcher and re-clones every
  process into it — the matcher is rebuilt only when a process, its name, or
  its command line actually appears or changes. Most of the per-refresh CPU
  beyond the system scan itself is gone.

### Removed

- Linux `.deb`/`.rpm` packaging (the `packaging/` nfpm config and build
  script). Homebrew and `cargo install --path .` are the supported routes.

## [0.0.1] - 2026-12-28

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

### Fixed

- `--children` on an ancestor of `ded` itself (say, the shell that launched it)
  is now refused instead of signalling a tree that includes `ded`.
