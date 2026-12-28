# ded

A terminal UI that lists running processes with a fuzzy filter, so you can find the process you want and kill it without reaching for `ps aux | grep`, copying a pid, and typing `kill -9`.

![Language](https://img.shields.io/badge/language-Rust-orange?logo=rust&logoColor=white)
![Edition](https://img.shields.io/badge/edition-2024-blue)
![Version](https://img.shields.io/badge/version-0.0.1-informational)
![Platforms](https://img.shields.io/badge/platform-macOS%20%7C%20Linux-lightgrey)
![License](https://img.shields.io/badge/license-MIT-green)
![Tests](https://img.shields.io/badge/tests-91%20passing-brightgreen)
[![CI](https://github.com/marcelomp/ded-cli/actions/workflows/ci.yml/badge.svg)](https://github.com/marcelomp/ded-cli/actions/workflows/ci.yml)

The tests and version badges are static, taken from `cargo test` and `Cargo.toml` on the current revision — bump them on every release. The CI badge is live once the repository is pushed to `marcelomp/ded-cli`; until then the link 404s.

## Features

- **Find it fast** — type to fuzzy-filter against process names *and* full command lines, with word anchors (`^node`, `3000$`), exact substrings (`'ssh`), negations (`!grep`), and best-match ranking.
- **Kill with care** — a `y/N` confirmation by default, `SIGTERM` first with automatic escalation to `SIGKILL` if the process ignores it, and clear reporting either way.
- **Scopes for real life** — one process, a whole `--children` tree (deepest first), or a `--group` kill.
- **Sort your way** — click a column header to sort, click again to flip (`▲`/`▼` shows the direction), `ctrl-s` for busiest-first.
- **Mouse and keyboard** — click rows to select, scroll the wheel, or never touch the mouse at all.
- **Safe by design** — refuses to kill pid 1, itself, or any kill whose tree or group would reach ded and your shell.
- **One-shot mode** (`-o`) for scripts and keybindings — kills, quits itself, and reports on the real terminal.
- **Feather-light** — ~2% CPU idle, 0% while you are typing in the filter; the scanner pauses whenever its output would be thrown away.

The full walkthrough, use case by use case, is in [`docs/features.md`](docs/features.md); what is next lives in [`docs/roadmap.md`](docs/roadmap.md).

## Install

The crates.io name `ded` belongs to an unrelated crate (the crate here is `ded-cli`; `ded-cli` itself is not published), so build it from source. You need a stable Rust toolchain (1.88 or newer; the crate uses edition 2024).

```sh
# from the project directory
cargo build --release     # binary lands at target/release/ded
cargo install --path .    # or install it as `ded` on your PATH (~/.cargo/bin)
```

Then run it:

```sh
ded
```

### Homebrew (macOS)

A formula lives at [`Formula/ded.rb`](Formula/ded.rb). The repository is pushed and tagged (`v0.0.1`) and the formula's `sha256` is filled in, but the GitHub repositories are **private for now**, and Homebrew's fetch is unauthenticated — so `brew tap marcelomp/ded && brew install marcelomp/ded/ded` starts working the day the repositories are made public. Until then, see [`Formula/README.md`](Formula/README.md) for the local-tap workflow that exercises the formula today, and how to bump it on a release. Either way, `cargo install --path . --locked` above is the way to get `ded` on your PATH right now.

### Linux packages (.deb, .rpm)

[`packaging/`](packaging/) holds an [nfpm](https://nfpm.goreleaser.com/) config and a build script that produce both a `.deb` and an `.rpm` from one source of truth:

```sh
packaging/build-packages.sh            # artifacts land in target/packages/
```

These are **not built or published** yet — they must be built from a Linux ELF binary, so run the script on a Linux host or cross-compile first; see [`packaging/README.md`](packaging/README.md) for that note and the cross-compilation instructions.

## Usage

Run `ded` with no arguments and the whole process table appears, sorted busiest first, with the filter line at the bottom. Type to narrow the list, move the selection with the arrow keys, and press enter to kill what is selected.

Click a column header to sort by it — clicking the sorted header again flips the direction, and the header shows an `▲`/`▼` arrow. `ctrl-s` resets to busiest-first. The mouse also selects rows and scrolls the list.

```text
$ ded
```

Say a runaway `node` process is pegging a core. Start `ded`, type `node server`, and the list narrows to the node process running `server.js` — it is already selected as the top match. Press enter:

```text
 kill 41822 node? [y/N]
```

Press `y`, and `ded` sends `SIGTERM` to it, clears the filter, and refreshes so the row disappears. If the process is still alive two seconds later, `ded` escalates to `SIGKILL` and tells you.

The table shows `PID`, `NAME`, `USER`, `CPU%`, `MEM` and `COMMAND`. The optional columns are dropped as the terminal narrows, so a small window still shows the command line.

### Options

| Flag | Description | Default |
| --- | --- | --- |
| `--children` | Signal the selected process and all of its descendants. Conflicts with `--group`. | off |
| `--group` | Signal the selected process's whole process group. Conflicts with `--children`. | off |
| `-y`, `--yes` | Kill without asking for confirmation. | off |
| `-o`, `--os`, `--quit-after-kill` | One-shot mode: quit as soon as the selected process is gone, and print what was killed. Waits out the escalation, so a process that ignores `TERM` is still finished off with `KILL` first. | off |
| `--signal <SIGNAL>` | Signal to send first: `TERM`, `KILL`, `INT`, `HUP`, `QUIT`, `USR1`, `USR2`, or a number. Case-insensitive, and a `SIG` prefix is accepted (`sigterm`, `15`). | `TERM` |
| `--escalate-after <MS>` | Escalate to `KILL` this many milliseconds after the first signal. `0` disables escalation. | `2000` |
| `--interval <MS>` | How often to poll for processes, in milliseconds. Values below `50` are raised to `50` so the polling thread cannot spin. | `1500` |
| `-h`, `--help` | Print help, including the key list and the filter syntax. | |
| `-V`, `--version` | Print the version. | |

## Keybindings

| Key | Action |
| --- | --- |
| `up` / `down`, `ctrl-p` / `ctrl-n` | Move the selection |
| `pageup` / `pagedown` | Move the selection a page at a time |
| `left` / `right` | Move the filter cursor |
| `home` / `end` | Jump the filter cursor to the start or the end |
| `backspace` / `delete` | Delete the character before or at the cursor |
| any other character | Insert it into the filter |
| `ctrl-u` | Clear the filter |
| `ctrl-r` | Refresh now, even while the list is frozen |
| `ctrl-s` | Reset the sort to busiest-first |
| `enter` | Kill the selected process |
| `esc` | Clear the filter, or quit when the filter is already empty |
| `ctrl-c` | Quit |

### Mouse

Ded captures the mouse while running, so the terminal no longer receives clicks and wheel events for scrollback — they drive the list instead.

| Input | Action |
| --- | --- |
| Click a column header | Sort by that column (busiest-first for numbers, alphabetical for text) |
| Click the sorted header again | Flip the direction; the header shows `▲` / `▼` |
| Click a row | Select it |
| Wheel up / down | Move the selection |

Nothing mouse-related counts while the `kill … ? [y/N]` prompt is up.

While the `kill … ? [y/N]` prompt is up, only the answer counts:

| Key | Action |
| --- | --- |
| `y` / `Y` | Go ahead and kill |
| `n` / `N`, `esc` | Cancel |
| `ctrl-c` | Quit |

## Filter syntax

The filter matches against the process name and its full command line joined into one string, so `node` matches both the name and any argument.

| Input | Meaning |
| --- | --- |
| `node` | Fuzzy subsequence match, anywhere in the name or command line |
| `node server` | Every space-separated word must match, so this finds the node process running `server.js` |
| `^node` | Anchored to a word start — matches `node`, not `anode` |
| `server$` | Anchored to the end of a word |
| `'ssh` | Contiguous substring rather than a subsequence |
| `!node` | Negation: exclude everything that matches |
| `\!node` | A backslash escapes an operator, so this searches for a literal `!` |

Matching is case-insensitive while a word is all lowercase, and becomes case-sensitive for a word once it contains an uppercase letter.

With a filter active, results are ranked best-match-first and the top match is selected, so you can often just type and press enter. The exception is a query made only of negations: nothing is being ranked, so the list keeps its display order and rows are merely excluded. With no filter, the order is busiest first — CPU, then memory, then pid, so the order never jitters between refreshes.

## Behaviour worth knowing

- **The list is frozen while a filter is active.** New processes are held back so rows cannot shift under your cursor mid-keystroke; the withheld snapshot is applied the moment you clear the filter. `ctrl-r` overrides this and applies a fresh snapshot immediately.
- **Escalation.** The default first signal is `SIGTERM`. If the target is still alive `--escalate-after` milliseconds later (2000 by default), `ded` sends `SIGKILL` to the same targets and says so in the status line. Escalation happens at most once, and `--escalate-after 0` turns it off. Nothing escalates if the first signal was not delivered.
- **Confirmation.** `enter` asks `kill <pid> <name>? [y/N]` before anything is sent. `-y` / `--yes` skips the prompt.
- **Safety refusals.** `ded` refuses, with an error in the status line, to kill pid 1 (init), to kill itself, and to run a `--group` kill whose process group contains `ded` and the shell that launched it — that last one would take your terminal session down with the target. A `--children` kill whose resolved tree reaches `ded` itself (which is what selecting one of `ded`'s ancestors, like the shell that launched it, would do) is refused the same way.
- **Scope.** The default signals only the selected process. `--children` walks the descendants and signals them deepest-first, with the selected process last, so a tree dies from the leaves up. `--group` sends one `killpg` to the process group.
- **Permission errors are reported, not swallowed.** A process owned by another user cannot be signalled, and the status line says `permission denied sending TERM — process is owned by another user`.
- **After a successful kill** the filter is cleared and a fresh snapshot is requested, so the killed row disappears and you are back in front of the full list.
- **One-shot mode.** `-o` / `--os` (long form `--quit-after-kill`) closes the interface by itself once the process is gone, and prints a line like `41822 node: killed with TERM` on the normal terminal afterwards. It deliberately does *not* quit if the kill failed — the error is the useful output, so the interface stays up with it on screen.
- **Messages are transient.** A status line message is cleared by your next keypress.

## Packages used

| Package | Version | What it is for |
| --- | --- | --- |
| [`ratatui`](https://crates.io/crates/ratatui) | 0.30 | The TUI: layout, table, status line, and terminal setup/teardown |
| [`crossterm`](https://crates.io/crates/crossterm) | 0.29 | Terminal backend and key events (used through `ratatui`'s `crossterm_0_29` feature) |
| [`sysinfo`](https://crates.io/crates/sysinfo) | 0.40 | Reading the process table (name, user, CPU, memory, command line) and sending signals |
| [`nucleo`](https://crates.io/crates/nucleo) | 0.5 | The fuzzy matcher behind the filter, running on a background thread |
| [`clap`](https://crates.io/crates/clap) | 4.6 | Command-line argument parsing and `--help` |
| [`libc`](https://crates.io/crates/libc) | 0.2 | Process-group signalling (`killpg`, `getpgid`, `getpgrp`) on unix |

## Running the tests

```sh
cargo test
```

91 tests pass, covering the filter operators, selection and freezing, the display sort and its mouse wiring, the scanner pause and refresh pokes, the kill rules and refusals, and the real signal paths — a few of them spawn their own `sleep` processes and signal those, never anything they did not start.

One test is ignored by default because it prints the rendered layout instead of asserting on it:

```sh
cargo test preview_the_layout -- --ignored --nocapture
```
