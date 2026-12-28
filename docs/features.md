# ded — features and use cases

`ded` is a terminal UI that lists every running process with a fuzzy filter at
the bottom: type to narrow the list, pick the row, press Enter to kill it. No
`ps aux | grep`, no copying pids, no `kill -9` by hand.

This page walks the features the way you meet them — use case by use case —
then collects the full reference tables. See also the
[roadmap](roadmap.md) for what is coming next.

---

## Use cases

### 1. Kill the process that is eating your CPU

Open `ded`. The list opens **busiest first**, so the process pegging your
machine is already on the first row and selected. Press `enter`, confirm with
`y`, done. `ded` sends `SIGTERM`, and if the process is still alive two
seconds later it escalates to `SIGKILL` by itself and tells you.

```
up/down … select · enter … kill · y … confirm
```

### 2. Find one process among hundreds

Just type. The filter matches the process name **and its full command line**
with a fuzzy subsequence match, so `nodeserv` finds the `node` process
running `server.js`. Space-separated words must *all* match, and results are
ranked best-match-first with the top hit already selected — usually you type
and press enter without touching the arrows.

Operators make it precise when it matters:

| You type | You get |
| --- | --- |
| `node server` | Both words must match |
| `^node` | Name/word **starts** with node — `anode` stays out |
| `3000$` | A word **ending** in 3000 — the port in the args |
| `'--port 3000` | A contiguous substring, not a subsequence |
| `!grep` | Exclude everything matching grep |
| `\!node` | A literal search for `!node` |

Matching is case-insensitive while a word is all lowercase and case-sensitive
the moment it has an uppercase letter.

### 3. Kill a whole service — tree or group

A dev server left its workers behind; a daemon forked helpers.

- `--children` — signals the selected process **and every descendant**,
  deepest first, the selected process last: the tree dies from the leaves up.
- `--group` — one `killpg` to the process's whole process group.

```sh
ded --children --signal TERM
ded --group
```

### 4. Kill from a script or a keyboard shortcut

One-shot mode closes the interface by itself once the target is gone and
prints a line like `41822 node: killed with TERM` on the normal terminal —
where a script or a keybinding can read it. It refuses to quit when the kill
*failed*, because the error is the useful output.

```sh
# keybinding-ready: kill without questions, hard and fast
ded --yes --quit-after-kill --signal TERM --escalate-after 500
```

(Pre-seeding the filter from the command line — `ded node` — is on the
[roadmap](roadmap.md) and would make one-shot keybindings even shorter.)

### 5. Send a different signal

`--signal` accepts `TERM`, `KILL`, `INT`, `HUP`, `QUIT`, `USR1`, `USR2`, a
`SIG`-prefixed name, or a bare number — `--signal 15` is `TERM`.
`--escalate-after <ms>` sets (or with `0` disables) the automatic escalation
to `KILL`; escalation happens at most once.

### 6. Keep the list still while you search

The moment the filter is non-empty the list **freezes**: new processes are
held back so rows cannot shift under your cursor mid-keystroke. Clear the
filter and the held-back snapshot applies itself. `ctrl-r` overrides the
freeze and applies a fresh snapshot immediately.

### 7. Sort by what you care about

Click a column header to sort by it — numbers lead with the busiest end,
text with the alphabet. Click the sorted header again to flip the direction;
the header shows an `▲`/`▼` arrow so the order is never a guess. `ctrl-s`
resets to busiest-first. Sorting survives background refreshes, and a ranked
filter still orders by match quality — negation-only queries follow the
display sort.

### 8. Use the mouse

The mouse works alongside the keyboard: click a header to sort, click a row
to select it, scroll the wheel to move the selection. (Ded captures the mouse
while running, so terminal scrollback does not scroll under it — the wheel
belongs to the list.)

### 9. Stay safe

Ded is a kill tool, so it refuses the kills that are never what you meant:

- pid 1 (init) — never.
- ded itself — never, not even by filter accident.
- a `--group` kill whose group contains ded **and the shell that launched it**
  — that would take your session down with the target.
- a `--children` kill whose resolved tree reaches ded itself — which is what
  selecting one of ded's ancestors would do.

Permission errors are reported, not swallowed: killing another user's process
says so in the status line. Every kill asks `kill <pid> <name>? [y/N]` unless
you passed `--yes`.

### 10. Keep the tool light

The scanner runs on a background thread, the UI never blocks on it, and the
heavy work is metered: the scanner **pauses entirely while the list is frozen
behind a filter** (0% CPU while you type), snapshots identical to the one on
screen are dropped, and idle usage is ~2% on a typical machine at the default
1.5 s cadence — `--interval` trades freshness for CPU, `ctrl-r` refreshes on
demand.

---

## Quick reference

### Command-line flags

| Flag | Meaning | Default |
| --- | --- | --- |
| `--children` | Kill the selection and all descendants (conflicts with `--group`) | off |
| `--group` | Kill the selection's whole process group (conflicts with `--children`) | off |
| `-y`, `--yes` | Skip the confirmation prompt | off |
| `-o`, `--os`, `--quit-after-kill` | One-shot: quit when the target is gone, report on the real terminal | off |
| `--signal <SIGNAL>` | First signal: name, `SIG`-prefixed, or number | `TERM` |
| `--escalate-after <MS>` | Escalate to `KILL` after this long; `0` disables | `2000` |
| `--interval <MS>` | Poll cadence; floored at `50` | `1500` |

### Keyboard

| Key | Action |
| --- | --- |
| `↑`/`↓`, `ctrl-p`/`ctrl-n` | Move the selection |
| `pageup` / `pagedown` | Move a page at a time |
| `←`/`→`, `home`/`end` | Move the filter cursor |
| `backspace` / `delete` | Edit the filter |
| any other character | Type it into the filter |
| `ctrl-u` | Clear the filter |
| `ctrl-r` | Refresh now (works while frozen) |
| `ctrl-s` | Reset the sort to busiest-first |
| `enter` | Kill the selection |
| `esc` | Clear the filter — quit when it is already empty |
| `ctrl-c` | Quit |

While `kill … ? [y/N]` is up, only `y`/`Y` (go), `n`/`N`/`esc` (cancel) and
`ctrl-c` (quit) count.

### Mouse

| Input | Action |
| --- | --- |
| Click a column header | Sort by that column |
| Click it again | Flip the direction (the header shows `▲`/`▼`) |
| Click a row | Select it |
| Wheel up / down | Move the selection |

---

## Under the hood, briefly

- **UI**: a btop-flavoured panel — live process count and total memory in the
  border, a CPU meter per row that fills and turns green → yellow → red with
  load, a detail strip showing the untruncated command line of the selection,
  a scrollbar when the list is longer than the screen. Columns are dropped
  gracefully as the terminal narrows, so a small window still shows the
  command line.
- **List**: `PID`, `NAME`, `USER`, `CPU%`, `MEM`, `COMMAND`. Order ties break
  on memory then pid so it never jitters between refreshes.
- **Architecture**: the state machine, the process source and the killer are
  separate layers with test doubles, so the rules are tested without a real
  terminal or real processes (91 tests + one layout preview).

## Platforms

macOS and Linux today; Windows later. Install with
`cargo install --path . --locked` from a checkout. A Homebrew formula and
Linux `.deb`/`.rpm` packaging exist in the repository — see the
[README](../README.md) for their current status.
