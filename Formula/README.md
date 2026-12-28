# Packaging `ded` with Homebrew

`Formula/ded.rb` is the Homebrew formula for this project. This file covers
installing it today, distributing it through a tap, bumping it on a release,
and running its test.

Everything below was checked against the Homebrew installed at `/opt/homebrew`
by reading its own Ruby source, not from memory. Commands are written out in
full.

## What is no longer a placeholder

Every value in the formula is real: the repository is pushed to
`marcelomp/ded-cli`, the tag `v0.0.1` exists, and the `sha256` is the digest
of that tag's archive tarball. Field by field:

| Field | State |
| --- | --- |
| `homepage` | `https://github.com/marcelomp/ded-cli` — the pushed repository. |
| `url` | `.../archive/refs/tags/v0.0.1.tar.gz` — the tag exists. |
| `sha256` | Real — the digest of the tagged tarball. Recompute on every bump (see "Bumping"). |
| `license` | `"MIT"` — `LICENSE` is committed and `Cargo.toml` declares `license = "MIT"`. |
| `head` | `.../ded-cli.git`, `branch: "main"` — the default branch. |

One caveat while the repository is **private**: GitHub serves the archive
tarball and the https clone URL only to authenticated requests, and
Homebrew's fetch is unauthenticated. So stable installs and `--HEAD` both
fail on the network until the repository — and the tap repository — are made
public. Local testing is unaffected: the two options below keep working.

## Installing it locally today

Two things are worth knowing before you try, because both are surprising and
both are why the obvious commands fail.

### 1. `brew install ./Formula/ded.rb` does not work

This is the obvious thing to try, and it used to work. Current Homebrew refuses
to load formulae from filesystem paths: `Formulary.loader_for` accepts only a
bare name or a `user/tap/name` reference, and anything else gets a "Loading
formulae from paths or URLs is not supported; use a formula name" warning and a
`FormulaUnavailableError`. Homebrew's own comment in
`Utils::Path.valid_package_name?` reads: *"Accept bare package names or
user/tap/name references, never filesystem paths."*

The same applies to `brew install https://.../ded.rb`. The supported route is a
**tap**, even for local development.

### 2. While the repository is private, nothing can be fetched — including `--HEAD`

The repository exists now, but it is private: GitHub serves the archive
tarball and the https clone URL only to authenticated requests, and
Homebrew's fetch runs unauthenticated. So neither the stable `url` nor the
`head` URL resolves until the repository is made public. To use `ded`
today, you have two honest options.

#### Option A — run the tool without the formula

```sh
cd ~/dev/ded-cli             # the ded-cli checkout
cargo install --path . --locked
```

This is the practical way to use `ded` today. Note it is `cargo install --path`,
**not** `cargo install ded`: the name `ded` is taken on crates.io by an
unrelated project (`ded-cli` was still free when last checked, but nothing is
published there).

#### Option B — exercise the formula end to end with a local `head` override

Tap the working copy, then point the *tapped copy's* `head` at your local
checkout. `brew tap <user>/<repo> <url>` accepts anything `git clone` does,
including a local path, so the project checkout can be tapped directly. Git
needs at least one commit to clone, so commit first.

```sh
cd ~/dev/ded-cli
git add -A && git commit -m "chore: initial commit"   # git clone needs a commit

brew tap marcelomp/ded-cli ~/dev/ded-cli
```

Now edit the **tapped copy** — not this repository's file — and replace its
`head` line:

```ruby
# in "$(brew --repository)/Library/Taps/marcelomp/ded-cli/Formula/ded.rb"
head "/absolute/path/to/the/checkout", using: :git, branch: "main"
```

`using: :git` is required: a bare filesystem path matches none of Homebrew's
URL patterns and would otherwise fall through to curl, which cannot fetch a
directory.

```sh
brew install --HEAD marcelomp/ded-cli/ded
brew test marcelomp/ded-cli/ded
```

This override is machine-specific and must never be committed to the
distributed formula; `brew audit` also objects to a non-https URL.

Notes on both options:

- The tap name is arbitrary in the two-argument form (`marcelomp/ded-cli`
  here); only the one-argument form imposes the `homebrew-` repo-name
  convention.
- Tapping **clones** the directory. Later edits to your working copy do not
  reach the tap until you commit and run `brew update`.
- The stable path (`brew install marcelomp/ded-cli/ded`, without `--HEAD`)
  fails on the network while the repository is private; it works once the
  repository is public, since the `sha256` is filled in.

A quicker way to iterate on the formula itself, skipping the tap clone: put it
in the tap directory by hand, edit it there directly, and re-run
`brew reinstall --HEAD`.

```sh
mkdir -p "$(brew --repository)/Library/Taps/marcelomp/homebrew-ded/Formula"
cp Formula/ded.rb \
   "$(brew --repository)/Library/Taps/marcelomp/homebrew-ded/Formula/ded.rb"
cd "$(brew --repository)/Library/Taps/marcelomp/homebrew-ded"
git init -q && git add -A && git commit -qm "ded formula"
# now apply the same `head` override shown above, then:
brew install --HEAD marcelomp/homebrew-ded/ded
```

### Once the repositories are public — the normal route

These are the end-state commands. Against the private repositories they fail
at the fetch; the two options above are the way to install locally today.

```sh
brew tap marcelomp/ded                     # clones github.com/marcelomp/homebrew-ded
brew install marcelomp/ded/ded             # after a real release with a real sha256
brew install --HEAD marcelomp/ded/ded      # or straight from the default branch
```

Installing with the **fully-qualified** name (`marcelomp/ded/ded`) trusts
that one formula automatically. Installing by the short name from a third-party
tap does not, and needs a one-off:

```sh
brew trust --formula marcelomp/ded/ded
brew install ded
```

`--build-from-source` is not needed for this formula: a tap formula has no
bottle, so it is already built from source. It only becomes relevant if a
bottle is ever added. `--HEAD` selects the `head` stanza.

### A note on the name `ded`

- **crates.io**: the name `ded` is taken by an unrelated crate, which is why
  `cargo install ded` would install the wrong program. The crate is therefore
  `ded-cli` in `Cargo.toml`, with `[[bin]] name = "ded"` so the *command* is
  still `ded`. `ded-cli` was unclaimed on crates.io when last checked, but
  nothing is published there — build from source or use the packages.
- **homebrew-core** has no formula named `ded`, so there is no collision with
  core and no ambiguity to work around.
- The tap repository convention is `homebrew-ded`; worth re-checking that the
  name is free on GitHub at push time.

## Distributing it through a tap

1. Create a GitHub repository named **`homebrew-ded`**. The `homebrew-` prefix
   is what makes the short `brew tap marcelomp/ded` form resolve to
   `https://github.com/marcelomp/homebrew-ded`; the prefix is dropped when
   typing the command.
2. Put the formula at **`Formula/ded.rb`** in that repository. That is the
   conventional location and the one Homebrew looks in first. It also accepts
   `HomebrewFormula/` or the repository root, and it scans subdirectories —
   which is why homebrew-core files formulae under a letter, as in
   `Formula/r/ripgrep.rb`. For a tap, a flat `Formula/ded.rb` is normal.
3. Push, then:

   ```sh
   brew tap marcelomp/ded
   brew install marcelomp/ded/ded
   ```

4. Optionally add a `livecheck` block once releases exist, so Homebrew can
   notice new tags:

   ```ruby
   livecheck do
     url :stable
     strategy :github_latest
   end
   ```

## Bumping the version on a new release

1. Bump `version` in `Cargo.toml`, commit, tag, and push the tag:

   ```sh
   # after editing version in Cargo.toml
   git commit -am "chore: release v0.2.0"
   git tag v0.2.0
   git push origin HEAD --tags
   ```

2. Update the `url` in `Formula/ded.rb` to the new tag.
3. Recompute the checksum from the **tagged tarball**, not from your working
   copy — GitHub's archive bytes are not the same as a local `git archive`:

   ```sh
   curl -fsSL https://github.com/marcelomp/ded-cli/archive/refs/tags/v0.2.0.tar.gz | shasum -a 256
   ```

   Paste the 64 hex digits into `sha256`. (Homebrew also prints the correct
   value if you leave the old one in place and let the install fail.)
4. Publish the new formula and upgrade:

   ```sh
   brew update                        # pulls the tap
   brew upgrade marcelomp/ded/ded
   ```

   For a `--HEAD` install, `brew update` alone will not notice new upstream
   commits; `brew upgrade --fetch-HEAD marcelomp/ded/ded` makes Homebrew fetch
   the upstream repository to decide whether the HEAD build is out of date. Or
   just `brew reinstall --HEAD marcelomp/ded/ded`.

## Running the formula's test

The `test` block checks the non-interactive command line only — the `--version`
output and the usage error from an unknown `--signal`. It deliberately does not
drive the TUI, which would need a real terminal; `brew test` runs the block in
a temporary directory with `HOME` pointed at that directory.

```sh
brew test marcelomp/ded/ded           # the formula must already be installed
brew test --HEAD marcelomp/ded/ded    # test a --HEAD install
```

`brew test` requires the formula to be installed first.

One subtlety the formula accounts for: on a `--HEAD` build the formula's own
`version` is the literal string `HEAD` (which is why head installs live in
`Cellar/ded/HEAD`), while the binary prints the version from `Cargo.toml`. The
test therefore matches the *shape* of the output rather than interpolating
`version`, so it passes for both a stable and a HEAD install.

To lint the formula (Homebrew's developer command):

```sh
brew audit --strict --formula marcelomp/ded/ded
```

Unlike before, it should no longer complain about a missing license — `MIT` is
declared in both `Cargo.toml` and the formula, and `LICENSE` is committed.
