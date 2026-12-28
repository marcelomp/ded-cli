# AGENTS.md

`ded` (crate `ded-cli`, repository `ded-cli`) — a Rust TUI (binary crate,
edition 2024) that lists running processes with a fuzzy filter at the bottom:
type to filter, arrows to select, Enter to kill. Targets macOS and Linux;
Windows later.

## Architecture

Layered so the interesting logic is testable with no terminal and no real process.

- `app.rs` — pure state machine. No I/O, no terminal, no signals: key events and
  snapshots in, requests out (`kill_request`, `force_refresh`). Selection, filtering,
  freezing, confirmation and the kill refusals all live here.
- `kill.rs` / `proc.rs` — the `Killer` and `ProcSource` traits; real impls are
  `SysinfoKiller` and `SysinfoSource`, tests use recording doubles.
- `ui.rs` — a pure function from `App` to the screen.
- `tui.rs` — the event loop wiring them: input, ingest, kill, escalate, draw. Owns the
  refresher thread (`std::thread` + `mpsc`, no async runtime) and the `nucleo` worker.
- `cli.rs` — the clap argument surface.

## Files

| File | Responsibility |
| --- | --- |
| `main.rs` | Parse args, call `tui::run`, map errors to an exit code. |
| `cli.rs` | clap `Args`, signal parsing, scope flags, interval floor. |
| `app.rs` | `App` state machine, `FilterField`, display sort, kill refusals. |
| `kill.rs` | `Sig`, scopes/targets, `Killer`, dispatch and escalation rules. |
| `proc.rs` | `ProcRow`, `ProcSource`, `SysinfoSource`, `Refresher` thread. |
| `ui.rs` | ratatui table, detail strip, filter line, status bar. |
| `tui.rs` | Terminal setup and the event loop. |
| `Formula/`, `packaging/` | Distribution only: Homebrew formula, and an nfpm config for `.deb`/`.rpm`. |
| `docs/` | User-facing documentation only: `features.md` (the feature list, use case by use case) and `roadmap.md` (priorities and ideas). Keep these in step when behaviour changes. |

## Conventions

- **Conventional Commits** for every commit: `feat:`, `fix:`, `refactor:`, `test:`,
  `docs:`, `chore:`.
- Gates must all be clean: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test`.
- The toolchain is at `~/.cargo/bin`, not on the PATH of non-interactive shells: use
  `export PATH="$HOME/.cargo/bin:$PATH"` or a full path.

## Safety-critical rules

- `App::check_killable` refuses pid 1, ded's own pid, and a group kill whose group is
  ded's own (`refuses_group_containing_us`).
- After `Killer::resolve`, a target set containing ded's own pid is refused
  (`targets_contain_us`) — a `--children` kill of one of ded's ancestors (the shell
  that launched it) would otherwise take ded down with the tree.
- TERM first, then escalate to KILL after `--escalate-after` only if still alive
  (`PendingKill::should_escalate`); never escalate twice.
- `sysinfo`'s `kill_with` returns `None` for an *unsupported signal*, not for a dead
  process — a dead process is `Some(false)` → `Denied`.
