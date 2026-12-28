#!/usr/bin/env bash
#
# Build the `ded` release binary and package it as a Debian .deb and an RPM .rpm.
#
#   packaging/build-packages.sh [--arch amd64|arm64] [--no-build]
#
# Artifacts land in target/packages/, which .gitignore already covers (/target).
#
# This script installs nothing. If a required tool is missing it prints the exact
# command to install it and exits non-zero.

set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
root_dir="$(cd -- "$script_dir/.." && pwd)"

# Packaging revision. Bump this when the recipe or packaging/nfpm.yaml changes
# without Cargo.toml's version changing. Not the upstream version.
release="${DED_RELEASE:-1}"

target_dir="${CARGO_TARGET_DIR:-$root_dir/target}"
out_dir="$target_dir/packages"
manifest="$root_dir/Cargo.toml"
config="$script_dir/nfpm.yaml"

die() { printf 'build-packages.sh: %s\n' "$*" >&2; exit 1; }

usage() {
  # Echo the header comment block, minus the shebang and the leading '#'.
  sed -n '3,10p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
}

# --- arguments ---------------------------------------------------------------

do_build=1
arch=""

while [ $# -gt 0 ]; do
  case "$1" in
    --arch)
      [ $# -ge 2 ] || die "--arch needs a value (amd64 or arm64)"
      arch="$2"
      shift 2
      ;;
    --arch=*)
      arch="${1#--arch=}"
      shift
      ;;
    --no-build)
      do_build=0
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      die "unknown argument: $1 (try --help)"
      ;;
  esac
done

# --- host architecture, in Go/nfpm terms -------------------------------------
#
# nfpm names architectures the Go way and translates them itself for each
# format, so amd64 here becomes amd64 in the .deb and x86_64 in the .rpm.

case "$(uname -m)" in
  x86_64|amd64)  host_arch="amd64" ;;
  aarch64|arm64) host_arch="arm64" ;;
  *) host_arch="" ;;
esac

if [ -z "$arch" ]; then
  [ -n "$host_arch" ] || die "unsupported machine '$(uname -m)'; pass --arch amd64 or --arch arm64"
  arch="$host_arch"
fi

case "$arch" in
  amd64|arm64) ;;
  *) die "unsupported --arch '$arch'; nfpm's Go names are amd64 and arm64" ;;
esac

# A native `cargo build` always produces a binary for the host, so asking for a
# different arch and building in the same run would label a host binary with
# another architecture's name. Refuse rather than ship a mislabelled package.
if [ "$do_build" = 1 ] && [ -n "$host_arch" ] && [ "$arch" != "$host_arch" ]; then
  die "--arch $arch on an $host_arch host, with a build.
A native cargo build would produce an $host_arch binary and stamp it as $arch.
Cross-compile first and package the result with --no-build:

  rustup target add $([ "$arch" = amd64 ] && echo x86_64 || echo aarch64)-unknown-linux-gnu
  cargo build --release --target $([ "$arch" = amd64 ] && echo x86_64 || echo aarch64)-unknown-linux-gnu
  CARGO_TARGET_DIR=target/$([ "$arch" = amd64 ] && echo x86_64 || echo aarch64)-unknown-linux-gnu \\
    packaging/build-packages.sh --arch $arch --no-build"
fi

# --- required tools ----------------------------------------------------------

if [ "$do_build" = 1 ] && ! command -v cargo >/dev/null 2>&1; then
  cat >&2 <<'EOF'
build-packages.sh: cargo not found on PATH.

Install the Rust toolchain first:
  https://rustup.rs  (curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh)
or use your distribution's rust package.

This script will not install anything for you.
EOF
  exit 1
fi

if ! command -v nfpm >/dev/null 2>&1; then
  cat >&2 <<'EOF'
build-packages.sh: nfpm not found on PATH.

Install it with one of the following, then re-run:

  # macOS or Linuxbrew
  brew install goreleaser/tap/nfpm

  # any platform with Go 1.21+
  go install github.com/goreleaser/nfpm/v2/cmd/nfpm@latest

  # Debian / Ubuntu
  echo 'deb [trusted=yes] https://repo.goreleaser.com/apt/ /' \
    | sudo tee /etc/apt/sources.list.d/goreleaser.list
  sudo apt update && sudo apt install nfpm

  # Fedora / RHEL: add the YUM repo described at
  # https://nfpm.goreleaser.com/docs/install/ then
  sudo dnf install nfpm

  # or download a release binary from
  # https://github.com/goreleaser/nfpm/releases

This script will not install anything for you.
EOF
  exit 1
fi

# --- the crate name and version, read out of Cargo.toml ----------------------
#
# Scoped to the [package] table so a `version = "..."` in [dependencies] cannot
# be picked up by mistake.

[ -f "$manifest" ] || die "no Cargo.toml at $manifest"

# First `key = "value"` for $1 inside the [package] table.
cargo_field() {
  awk -v key="$1" '
    /^\[package\]/ { inpkg = 1; next }
    /^\[/          { inpkg = 0 }
    inpkg && $0 ~ "^[[:space:]]*" key "[[:space:]]*=" {
      v = $0
      sub(/^[^=]*=[[:space:]]*/, "", v)
      sub(/[[:space:]]*#.*$/, "", v)
      gsub(/"/, "", v)
      gsub(/[[:space:]]+$/, "", v)
      print v
      exit
    }
  ' "$manifest"
}

crate="$(cargo_field name)"
[ -n "$crate" ] || die "could not read a name from [package] in $manifest"

# This crate is `ded-cli`; its `[[bin]]` table names the binary `ded`.
bin_name="$(awk '
  /^\[\[bin\]\]/  { inbin = 1; next }
  /^\[/           { inbin = 0 }
  inbin && $0 ~ /^[[:space:]]*name[[:space:]]*=/ {
    v = $0
    sub(/^[^=]*=[[:space:]]*/, "", v)
    sub(/[[:space:]]*#.*$/, "", v)
    gsub(/"/, "", v)
    gsub(/[[:space:]]+$/, "", v)
    print v
    exit
  }
' "$manifest")"
# Without a [[bin]] table the binary is named after the package.
bin_name="${bin_name:-$crate}"

# The package name nfpm stamps on the artifacts. Keep in sync with `name:` in
# packaging/nfpm.yaml.
pkg_name="ded"

version="$(cargo_field version)"

if [ -z "$version" ]; then
  die "could not read a literal version from [package] in $manifest.
If it uses 'version.workspace = true', read the version from the workspace root
Cargo.toml and set DED_VERSION yourself before running nfpm."
fi

case "$version" in
  [0-9]*) ;;
  *) die "version '$version' from $manifest does not start with a digit; nfpm's
semver schema needs a plain version like 0.1.0" ;;
esac

# --- build -------------------------------------------------------------------

if [ "$do_build" = 1 ]; then
  printf 'building %s %s for %s...\n' "$crate" "$version" "$arch"
  cargo build --release --manifest-path "$manifest"
fi

bin="$target_dir/release/$bin_name"
[ -f "$bin" ] || die "no binary at $bin
Run without --no-build to build it, or check CARGO_TARGET_DIR."

# The license ships inside both packages (see nfpm.yaml), so it must exist.
license="$root_dir/LICENSE"
[ -f "$license" ] || die "no LICENSE at $license"

# A package is only a package if what goes in it is a Linux ELF binary. nfpm is
# happy to wrap a Mach-O or PE file into a .deb/.rpm that will not run, so check
# the magic number before packaging rather than after installing.
magic="$(head -c 4 "$bin" | od -An -tx1 | tr -d ' \n')"
if [ "$magic" != "7f454c46" ]; then
  die "$bin is not an ELF binary (magic $magic).
These packages target Linux. Build on a Linux host, or cross-compile first, e.g.
  rustup target add x86_64-unknown-linux-gnu
  cargo build --release --target x86_64-unknown-linux-gnu
  CARGO_TARGET_DIR=target/x86_64-unknown-linux-gnu \\
    packaging/build-packages.sh --arch amd64 --no-build
and point CARGO_TARGET_DIR at the cross target directory."
fi

# --- smoke check -------------------------------------------------------------
#
# ded is a TUI and cannot be driven headlessly, so --version is the one thing
# worth exercising: it proves the exact binary being packaged starts and reports
# the version we are about to stamp on the package.

reported="$("$bin" --version)" || die "'$bin --version' exited non-zero"
printf 'smoke check: %s\n' "$reported"
case "$reported" in
  *"$version"*) ;;
  *) die "'$bin --version' printed '$reported', which does not contain the
Cargo.toml version '$version'; the package would be mislabelled" ;;
esac

# --- package -----------------------------------------------------------------

mkdir -p "$out_dir"

export DED_VERSION="$version"
export DED_ARCH="$arch"
export DED_RELEASE="$release"
export DED_BIN="$bin"
export DED_LICENSE="$license"

printf 'packaging %s-%s-%s for %s...\n' "$pkg_name" "$version" "$release" "$arch"
nfpm package --config "$config" --packager deb --target "$out_dir"
nfpm package --config "$config" --packager rpm --target "$out_dir"

# --- report ------------------------------------------------------------------

shopt -s nullglob
artifacts=("$out_dir"/*.deb "$out_dir"/*.rpm)
shopt -u nullglob

[ ${#artifacts[@]} -gt 0 ] || die "nfpm reported success but wrote nothing to $out_dir"

printf '\nbuilt %d package(s):\n' "${#artifacts[@]}"
for f in "${artifacts[@]}"; do
  [ -s "$f" ] || die "$f is empty"
  printf '  %s\n' "$f"
done

if command -v sha256sum >/dev/null 2>&1; then
  printf '\nsha256:\n'
  sha256sum "${artifacts[@]}"
elif command -v shasum >/dev/null 2>&1; then
  printf '\nsha256:\n'
  shasum -a 256 "${artifacts[@]}"
fi

cat <<EOF

Inspect the contents without installing:
  dpkg-deb -c $out_dir/${pkg_name}_${version}-${release}_${arch}.deb
  dpkg-deb -I $out_dir/${pkg_name}_${version}-${release}_${arch}.deb
  rpm -qlp   $out_dir/${pkg_name}-${version}-${release}.$([ "$arch" = amd64 ] && echo x86_64 || echo aarch64).rpm
  rpm -qip   $out_dir/${pkg_name}-${version}-${release}.$([ "$arch" = amd64 ] && echo x86_64 || echo aarch64).rpm

Install for a smoke test (needs root):
  sudo apt install $out_dir/${pkg_name}_${version}-${release}_${arch}.deb   # or: sudo dpkg -i <file>
  sudo dnf install $out_dir/${pkg_name}-${version}-${release}.$([ "$arch" = amd64 ] && echo x86_64 || echo aarch64).rpm
  ded --version

See packaging/README.md.
EOF
