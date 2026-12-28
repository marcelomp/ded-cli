# Packaging `ded` for Linux

This directory builds a Debian `.deb` and an RPM `.rpm` for `ded` from a single
config file.

- `nfpm.yaml` — the packaging config, for both formats.
- `build-packages.sh` — builds the release binary, smoke-checks it, then runs
  nfpm twice.

Nothing here touches `Cargo.toml`. That is the reason for the tool choice; see
[Why nfpm](#why-nfpm) below.

## Tools needed

| Tool | Needed for | Required? |
| --- | --- | --- |
| `cargo` | `cargo build --release` | yes, unless you pass `--no-build` |
| [`nfpm`](https://nfpm.goreleaser.com/) | writing both packages | yes |
| `dpkg-deb` | inspecting a built `.deb` | only for inspection |
| `rpm` | inspecting a built `.rpm` | only for inspection |

You do **not** need `dpkg-buildpackage`, `debhelper`, `rpmbuild`, `fakeroot`, or
`dpkg-shlibdeps`. nfpm writes both archive formats itself, in pure Go.

### Installing nfpm

Pick one:

```sh
# macOS or Linuxbrew
brew install goreleaser/tap/nfpm

# any platform with Go 1.21+
go install github.com/goreleaser/nfpm/v2/cmd/nfpm@latest

# Debian / Ubuntu
echo 'deb [trusted=yes] https://repo.goreleaser.com/apt/ /' \
  | sudo tee /etc/apt/sources.list.d/goreleaser.list
sudo apt update && sudo apt install nfpm

# Fedora / RHEL — add the YUM repo from
# https://nfpm.goreleaser.com/docs/install/ then
sudo dnf install nfpm
```

Or download a release binary from
<https://github.com/goreleaser/nfpm/releases>.

`build-packages.sh` will not install anything for you: if `nfpm` or `cargo` is
missing it prints these commands and exits non-zero.

### Inspection tools

```sh
sudo apt install dpkg        # dpkg-deb, on Debian/Ubuntu
sudo dnf install rpm         # rpm, on Fedora/RHEL
```

## Building the packages

Build on **Linux**. nfpm will happily wrap a macOS Mach-O binary into a `.deb`,
producing a package that cannot run, so the script checks the ELF magic number
first and refuses to continue otherwise.

```sh
packaging/build-packages.sh
```

That builds `target/release/ded`, runs `ded --version` as a smoke check, then
writes both packages to `target/packages/`:

```
target/packages/ded_0.1.0-1_amd64.deb
target/packages/ded-0.1.0-1.x86_64.rpm
```

`target/` is already in `.gitignore`, so these are not committed.

Options:

```sh
packaging/build-packages.sh --arch arm64     # arm64 deb, aarch64 rpm
packaging/build-packages.sh --no-build       # package an existing binary
packaging/build-packages.sh --help
```

The architecture defaults to the host. `--arch` takes nfpm's Go names (`amd64`,
`arm64`); nfpm translates them per format itself, so `amd64` becomes `amd64` in
the `.deb` and `x86_64` in the `.rpm`.

`RIP_RELEASE` sets the packaging revision (default `1`), the `-1` in
`ded_0.1.0-1_amd64.deb`. Bump it when the recipe changes but the version in
`Cargo.toml` does not.

Note the crate/binary split: the crate is `ded-cli` and the command is `ded`
(`[[bin]] name = "ded"` in `Cargo.toml`). The script reads both — the crate
name for messages, the binary name for `target/release/`, and the package name
`ded` from `nfpm.yaml` for the artifact filenames.

### Cross-compiling from macOS

```sh
rustup target add x86_64-unknown-linux-gnu
cargo build --release --target x86_64-unknown-linux-gnu
CARGO_TARGET_DIR=target/x86_64-unknown-linux-gnu \
  packaging/build-packages.sh --arch amd64 --no-build
```

Cross-compiling to `*-unknown-linux-gnu` from macOS needs a Linux linker, which
this repository does not set up. Building in a Linux container is usually less
trouble.

### Running nfpm by hand

`nfpm.yaml` reads `arch`, `version` and `release` from the environment, so a bare
`nfpm package` needs those set or nfpm fails with `version is required`:

```sh
version="$(awk '/^\[package\]/{p=1;next} /^\[/{p=0} p&&/^[[:space:]]*version[[:space:]]*=/{gsub(/[^0-9.]/,"");print;exit}' Cargo.toml)"

RIP_VERSION="$version" RIP_ARCH=amd64 RIP_RELEASE=1 \
  RIP_BIN="$PWD/target/release/ded" \
  RIP_LICENSE="$PWD/LICENSE" \
  nfpm package --config packaging/nfpm.yaml --packager deb --target target/packages
```

`nfpm package` also answers to `nfpm pkg` and `nfpm p`; `-f`, `-p` and `-t` are
the short forms of `--config`, `--packager` and `--target`.

## Inspecting a package without installing it

```sh
# Debian: file list, then the control file
dpkg-deb -c target/packages/ded_0.1.0-1_amd64.deb
dpkg-deb -I target/packages/ded_0.1.0-1_amd64.deb

# RPM: file list, then the header (name, version, license, requires, vendor)
rpm -qlp target/packages/ded-0.1.0-1.x86_64.rpm
rpm -qip target/packages/ded-0.1.0-1.x86_64.rpm
rpm -qpR target/packages/ded-0.1.0-1.x86_64.rpm    # just the requires
```

`dpkg-deb -c` prints one line per path with its mode and size; the two that
matter are `/usr/bin/ded` and `/usr/share/licenses/ded/LICENSE`. `dpkg-deb -I`
prints the control stanza — `Package`, `Version`, `Architecture`,
`Maintainer`, `Depends`, `Homepage`, `Description` and the `Installed-Size`
nfpm computes for you.

## Installing for a smoke test

```sh
# Debian / Ubuntu
sudo apt install ./target/packages/ded_0.1.0-1_amd64.deb
#   apt resolves the libc6 dependency; dpkg -i does not, and will leave the
#   package unconfigured if a dependency is missing.

# Fedora / RHEL
sudo dnf install ./target/packages/ded-0.1.0-1.x86_64.rpm

# then
ded --version      # expect: ded 0.1.0
ded --help
```

`ded` is a TUI that signals processes, so there is no headless end-to-end test
worth running from here. `--version` is the smoke check: it proves the installed
binary starts, reports the version that was stamped on the package, and was
placed on `PATH`. It is also what `build-packages.sh` checks against the binary
before packaging, so a mismatch between `Cargo.toml` and the shipped binary fails
the build rather than the install.

Removing them:

```sh
sudo apt remove ded        # or: sudo dpkg -r ded
sudo dnf remove ded
```

## Why nfpm

Three tools do this job. The deciding constraint was that `Cargo.toml` must not
be edited, because another agent was editing it concurrently.

| | Config lives in | One config for both formats? | Extra tooling |
| --- | --- | --- | --- |
| `cargo-deb` | `[package.metadata.deb]` in `Cargo.toml` | no — Debian only | none for the build |
| `cargo-generate-rpm` | `[package.metadata.generate-rpm]` in `Cargo.toml` | no — RPM only | none for the build |
| **`nfpm`** | a standalone `nfpm.yaml` | **yes** | none — writes both archives itself |

Both `cargo-*` tools read their metadata out of `Cargo.toml`; there is no
supported way to point them at an external file, so using them would have meant
editing the file we were told not to touch. nfpm takes a config path as an
argument and needs no `Cargo.toml` change at all, and one YAML covers both
formats via its `overrides` block.

Two things nfpm does *not* do that are worth knowing:

- **It does not inspect the binary.** `cargo-deb` runs `dpkg-shlibdeps` over the
  ELF and derives `Depends` from the `NEEDED` entries. nfpm writes whatever
  dependency list you give it, verbatim and unverified. So the `depends` block in
  `nfpm.yaml` is hand-written and has to stay honest — see below.
- **It does not validate much.** Name, arch and version are the only hard
  requirements. A missing `maintainer` still builds a `.deb` that Debian policy
  says is invalid, which is why `nfpm.yaml` declares a real one.

### If you would rather use `cargo-deb`

The one thing `cargo-deb` buys you is generated `Depends`. If that trade ever
becomes worth it, add this and run `cargo deb`:

```toml
[package.metadata.deb]
maintainer = "Marcelo Mendes <mpmarcelomp@gmail.com>"
section = "utils"
priority = "optional"
# $auto asks cargo-deb to derive Depends from the binary's ELF NEEDED entries.
depends = "$auto"
extended-description = "ded opens a terminal UI listing the running processes."
assets = [
  ["target/release/ded", "usr/bin/", "755"],
]
```

**Not applied.** This block is documentation only. You would still need
`cargo-generate-rpm` with its own `[package.metadata.generate-rpm]` table for
the RPM side, so the single config file is lost either way.

## Dependencies, and why there is no version floor

`ded` is an ordinary dynamically linked Rust binary. Rust's `std` for
`*-unknown-linux-gnu` links the system C library, so the binary carries a
`NEEDED` entry for `libc.so.6`, and both packages declare the C library:

```yaml
overrides:
  deb:
    depends:
      - "libc6"      # Debian names it libc6
  rpm:
    depends:
      - "glibc"      # RPM names it glibc
```

This is exactly what `overrides` is for: the two formats spell the same
dependency differently. nfpm's syntax is the native one for each — Debian
`libc6 (>= 2.31)`, RPM `glibc >= 2.31` — so a version floor, if you add one,
goes in with the right brackets for each format.

No floor is declared because a floor must reflect the symbols the binary
actually uses, and inventing one would either be too low to mean anything or too
high and break installs on older systems. To compute a real one on a Linux
build host:

```sh
# What the binary actually needs:
objdump -p target/release/ded | grep NEEDED
ldd target/release/ded

# The floor Debian itself would derive, from the binary's symbols:
dpkg-shlibdeps -O target/release/ded
```

`dpkg-shlibdeps` prints the `Depends` line it would generate — e.g.
`libc6 (>= 2.34)`. Put that value in the `deb` override, and the matching glibc
version in the `rpm` override. Verify on the actual built binary rather than
copying a version from anywhere else; the floor depends on the toolchain and the
target triple, not on this repository.

`libgcc_s.so.1` may also appear in `objdump -p` output. If it does, add
`libgcc-s1` (Debian) or `libgcc` (RPM) the same way.

## Placeholders

There are none left in this directory. `maintainer`, `vendor`, `homepage` and
`license` are all real, and the `type: license` contents entry ships `LICENSE`
inside both packages. The only placeholder anywhere in the repository's
packaging is the Homebrew formula's `sha256`, which cannot exist until the
first tag is pushed — see `Formula/README.md`.

The version is **not** a placeholder: `build-packages.sh` reads it from
`Cargo.toml`, so `Cargo.toml` stays the only place it is written down.

### No checksums are recorded here

The build script prints `sha256sum` for whatever it produces, and those are the
real ones for that build. There is deliberately no `SHA256SUMS` file checked in:
it would be stale the moment anything changed, and a recorded checksum that does
not match the artifact is worse than none.
