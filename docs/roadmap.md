# ded — roadmap

Where the project is headed. Priorities were set 2026-12-28 at v0.0.1
(macOS/Linux, private GitHub repositories, 91 tests passing): **architecture,
tests and performance improvements come first**; everything else waits or
happens opportunistically.

Companion page: [features.md](features.md) for what exists today.

---

## High priority — architecture, tests, performance

### Architecture

- **Platform process collector behind `ProcSource`.** The whole process scan
  currently goes through `sysinfo`, and on macOS that costs ~30 ms of CPU per
  sweep (per-pid mach calls, ~800 processes). A thin native reader —
  `proc_listallpids` + one `proc_pidinfo` call per pid on macOS, `/proc`
  walking on Linux — behind the existing `ProcSource` trait would make the
  scan an order of magnitude leaner *and* is the seam Windows support will
  need later anyway. One abstraction, three payoffs.

### Performance

- **Close the gap to btop.** Measured 2026-12-28: ded idles at ~2% CPU at the
  default cadence against btop's ~0.2% — the difference is the sweep cost
  above, not the UI (which is parked ~99% of the time). The native collector
  is the main lever; after it lands, re-measure and re-baseline.
- **Adaptive refresh cadence.** Slow the sweep when the terminal is unfocused
  or the user has been idle, restore full cadence on activity. The frozen-list
  pause (0% CPU while filtering) already proved the pattern pays off.
- **Skip redraw work when unfocused** — nothing is watching; the same
  "don't render what nobody sees" logic the frozen pause uses.

### Tests

- **Deterministic refresher-timing tests.** The pause/refresh thread test
  sleeps on wall-clock timing (generous margins, but still): make it tick by
  an injectable clock so CI slowdowns cannot flake it.
- **Property tests for the parsers.** The filter syntax (`^ $ ' !` and
  escapes) and the signal parser (`--signal sigint`/`15`) are hand-rolled
  state machines; round-trip and never-panic properties would lock them down.
- **MSRV job in CI.** `rust-version = "1.88"` is declared, but CI only runs
  stable — add a 1.88 toolchain job so the claim stays enforced, not aspirational.
- **Golden-frame UI tests.** The `TestBackend` render tests assert on
  substrings; a snapshot harness over whole frames would catch accidental
  layout shifts (like the header-arrow work did by hand).

## Medium priority — UX and CLI

- **Positional query to pre-seed the filter**: `ded node` opens filtered to
  node. Pairs naturally with `--quit-after-kill` for keybindings — one key
  press kills the best match.
- **Shell completions** via `clap_complete` (bash/zsh/fish).
- **Man page**: the nfpm config's `contents` is already shaped to carry one;
  write it once `--help` is considered stable.

## Ideas — discussed, not committed

- Multi-select kills (mark several rows, one confirmation).
- A tree view (`--children`-shaped) as an alternative display mode.
- Remember the sort column across runs.
- A tiny config file (signal, interval, sort) — only if the flag surface
  starts to feel heavy.
- Themes / colour overrides.

## Distribution — blocked on making the repositories public

- Flip `marcelomp/ded-cli` and `marcelomp/homebrew-ded` to public: at that
  moment `brew tap marcelomp/ded && brew install marcelomp/ded/ded` starts
  working (the formula's `sha256` is already filled for tag `v0.0.1`); run
  `brew audit --strict --formula marcelomp/ded/ded` afterwards — its URL
  check fails against private repositories.
- Build and test the `.deb`/`.rpm` on a Linux host (`packaging/build-packages.sh`
  refuses non-ELF binaries on macOS by design); the packaging docs and the
  `DED_*` variables are ready.

## Deferred by design — do not pick up unprompted

- **Windows support** (AGENTS.md: "Windows later"). The platform collector
  above is its prerequisite, not its start date.
- **crates.io publishing**. The name situation is documented in the README;
  nothing is published on purpose.
