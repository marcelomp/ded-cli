# typed: false
# frozen_string_literal: true

# Homebrew formula for `ded` — a Rust TUI that lists running processes with a
# fuzzy filter and kills the selected one on Enter.
#
# ── Read this before editing ────────────────────────────────────────────────
#
# `ded` is an *interactive* TUI. It is deliberately not useful as a dependency
# of another formula: it needs a real terminal to do anything, so no other
# formula can meaningfully call it during a build. It is installed for people
# to run by hand. Do not add it to another formula's `depends_on`.
#
# Status of this file: the repository has no remote and no tags yet, so the
# `sha256` below is not yet knowable and is marked PLACEHOLDER. Nothing else
# is invented: the homepage, url and license are real. See Formula/README.md
# for the step-by-step on filling in the digest, installing locally today,
# and bumping.
#
# ────────────────────────────────────────────────────────────────────────────

class Ded < Formula
  desc "Interactively fuzzy-find and kill running processes"
  homepage "https://github.com/marcelomp/ded-cli"

  # ── Stable (released) source ───────────────────────────────────────────────
  #
  # This URL assumes the repository is pushed to GitHub as `marcelomp/ded-cli`
  # and released with a tag `v0.0.1`, matching the `version` in Cargo.toml. If
  # you tag without the `v`, change this URL to match — the formula's own
  # `version` is derived from the tag in this URL, so the two must agree.
  url "https://github.com/marcelomp/ded-cli/archive/refs/tags/v0.0.1.tar.gz"

  # PLACEHOLDER: a real digest cannot exist until the tag is pushed, so this
  # is 64 zeros and `brew install` (stable) will refuse it until replaced.
  # Homebrew will tell you the correct value when it rejects this one, or
  # compute it yourself after pushing the tag:
  #
  #   curl -fsSL https://github.com/marcelomp/ded-cli/archive/refs/tags/v0.0.1.tar.gz | shasum -a 256
  #
  # Paste the resulting 64 hex digits here, replacing the zeros.
  sha256 "0000000000000000000000000000000000000000000000000000000000000000"

  license "MIT"

  # ── Development source ─────────────────────────────────────────────────────
  #
  # Builds the default branch instead of a release tarball:
  #
  #   brew install --HEAD marcelomp/ded-cli
  #
  # This stanza needs the remote to exist, exactly like the stable `url` does:
  # Homebrew resolves `head` by running `git clone` on this URL, so it cannot
  # work before the repository is pushed. To exercise the formula against a
  # local checkout in the meantime, point the tapped copy's `head` at the
  # checkout with an explicit strategy — see Formula/README.md.
  #
  # `branch:` is mandatory for a git URL. The default branch is `main`.
  head "https://github.com/marcelomp/ded-cli.git", branch: "main"

  depends_on "rust" => :build

  # Denies the network during the build, test and postinstall phases. It does
  # NOT cover the fetch phase — Homebrew's network-access phases are only
  # :build, :test and :postinstall — and that is exactly what makes the `fetch`
  # method below work: it warms the cargo cache with the network still up, and
  # the `install` phase that follows runs `cargo install --offline`.
  deny_network_access!

  # `fetch` + `std_cargo_args` are a matched pair. Defining `fetch` makes
  # `fetch_defined?` true, which makes `std_cargo_args` append `--offline` to
  # the `cargo install` below — so the install phase never reaches the network.
  def fetch
    system "cargo", "fetch", *std_cargo_fetch_args
  end

  def install
    # std_cargo_args expands to roughly:
    #   --jobs N --locked --root=<prefix> --path=. [--offline]
    # `--locked` means Cargo.lock must exist and be up to date in the source
    # tree. It is committed (`.gitignore` only ignores `/target`), so keep it
    # that way: if Cargo.lock is ever dropped from the repository or a
    # dependency is bumped without refreshing it, this build fails.
    #
    # The installed binary is `ded` — the crate is `ded-cli` and declares
    # `[[bin]] name = "ded"` in Cargo.toml, which is what `cargo install` uses.
    system "cargo", "install", *std_cargo_args
  end

  test do
    # `ded` is a TUI, so this test touches only the non-interactive command
    # line surface. Never drive the TUI from here: the test block has no
    # terminal and `HOME` points at a throwaway directory.

    # `ded --version` prints the crate name and version from Cargo.toml, e.g.
    # "ded 0.0.1". The shape is matched rather than interpolating the formula's
    # own `version`, because the two disagree on a --HEAD build: Homebrew's head
    # spec has the literal version "HEAD" (that is why head installs live in
    # `Cellar/ded/HEAD`), so `"ded #{version}"` would expect "ded HEAD" while
    # the binary prints the Cargo.toml version. Matching the shape passes both.
    assert_match(/^ded \d+\.\d+\.\d+/, shell_output("#{bin}/ded --version"))

    # An unknown --signal is rejected by the argument parser before the TUI is
    # ever started, so this is safe with no terminal attached. clap exits 2 on
    # a usage error.
    assert_match "unknown signal", shell_output("#{bin}/ded --signal NOPE 2>&1", 2)
  end
end
