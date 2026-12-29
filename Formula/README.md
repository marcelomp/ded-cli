# Packaging `ded` with Homebrew

`Formula/ded.rb` is the Homebrew formula for this project, published through
the tap [`marcelomp/homebrew-ded`](https://github.com/marcelomp/homebrew-ded).
This file covers installing it, bumping it on a release, and running its test.

## The formula

Every value is real: `marcelomp/ded-cli` is public, the tag `v0.0.1` exists,
and the `sha256` is the digest of that tag's archive tarball.

| Field | Value |
| --- | --- |
| `homepage` | `https://github.com/marcelomp/ded-cli` |
| `url` | `.../archive/refs/tags/v0.0.1.tar.gz` — recompute `sha256` on every bump (see "Bumping"). |
| `sha256` | Digest of the tagged tarball. |
| `license` | `"MIT"` — `LICENSE` is committed and `Cargo.toml` declares `license = "MIT"`. |
| `head` | `.../ded-cli.git`, `branch: "main"` — the default branch. |

## Installing

```sh
brew tap marcelomp/ded                 # clones github.com/marcelomp/homebrew-ded
brew install marcelomp/ded/ded         # stable tag
brew install --HEAD marcelomp/ded/ded  # or straight from the default branch
```

If Homebrew refuses the tap as untrusted, trust it once:

```sh
brew trust marcelomp/ded
```

Installing with the **fully-qualified** name (`marcelomp/ded/ded`) trusts the
formula automatically. Installing by the short name from a third-party tap
needs a one-off:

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
  still `ded`. `ded-cli` is not published on crates.io — build from source or
  use the tap.
- **homebrew-core** has no formula named `ded`, so there is no collision.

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
4. Publish the new formula to the tap and upgrade:

   ```sh
   brew update                        # pulls the tap
   brew upgrade marcelomp/ded/ded
   ```

   For a `--HEAD` install, `brew update` alone will not notice new upstream
   commits; `brew upgrade --fetch-HEAD marcelomp/ded/ded` makes Homebrew fetch
   the upstream repository to decide whether the HEAD build is out of date. Or
   just `brew reinstall --HEAD marcelomp/ded/ded`.

Optionally add a `livecheck` block once releases exist, so Homebrew can notice
new tags:

```ruby
livecheck do
  url :stable
  strategy :github_latest
end
```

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
