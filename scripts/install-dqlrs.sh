#!/bin/sh
# Install dqlrs from its GitHub Release on Linux, macOS or WSL:
#
#   curl -fsSL https://raw.githubusercontent.com/jspreddy/dql/v-rust/scripts/install-dqlrs.sh | sh
#
# It picks the archive for this OS and CPU, checks it against the release's .sha256 file,
# and puts `dqlrs` in ~/.local/bin. It needs no root and changes no shell profile.
#
# Settings, as environment variables (put them after the pipe: `| DQLRS_VERSION=0.8.0 sh`):
#   DQLRS_VERSION      A version such as 0.8.0 or 0.8.0-alpha.1. Default: the newest release,
#                      pre-releases included.
#   DQLRS_INSTALL_DIR  Where to put dqlrs. Default: ~/.local/bin
#   DQLRS_REPO         owner/name on GitHub. Default: jspreddy/dql
#
# POSIX sh on purpose: on Debian and Ubuntu, `sh` is dash.
set -eu

REPO="${DQLRS_REPO:-jspreddy/dql}"
VERSION="${DQLRS_VERSION:-}"
INSTALL_DIR="${DQLRS_INSTALL_DIR:-$HOME/.local/bin}"
# Where the release files are served from. Tests point it at a local server.
DOWNLOAD_BASE="${DQLRS_DOWNLOAD_BASE:-https://github.com/$REPO/releases/download}"
API="https://api.github.com/repos/$REPO/releases?per_page=50"

say() { printf 'dqlrs install: %s\n' "$*"; }
fail() {
  printf 'dqlrs install: error: %s\n' "$*" >&2
  exit 1
}

from_source_hint() {
  printf '%s\n' "To build it from source instead (needs Rust/Cargo):" \
    "  cargo install --git https://github.com/$REPO.git --branch v-rust --locked --root ~/.local dql-cli" >&2
}

# fetch URL FILE: download to a file, with curl or wget.
fetch() {
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL --proto '=https,http' --retry 3 -o "$2" "$1"
  elif command -v wget >/dev/null 2>&1; then
    wget -q -O "$2" "$1"
  else
    fail "this needs curl or wget"
  fi
}

detect_platform() {
  os=$(uname -s)
  arch=$(uname -m)
  case "$os" in
    Linux) os=linux ;;
    Darwin) os=macos ;;
    MINGW* | MSYS* | CYGWIN*)
      fail "on Windows, use PowerShell: irm https://raw.githubusercontent.com/$REPO/v-rust/scripts/install-dqlrs.ps1 | iex"
      ;;
    *)
      from_source_hint
      fail "there is no dqlrs build for $os"
      ;;
  esac
  case "$arch" in
    x86_64 | amd64) arch=x86_64 ;;
    arm64 | aarch64) arch=aarch64 ;;
    *)
      from_source_hint
      fail "there is no dqlrs build for $os on $arch"
      ;;
  esac
  # A Rosetta shell on an Apple Silicon Mac reports x86_64. Install the native build.
  if [ "$os" = macos ] && [ "$arch" = x86_64 ] &&
    [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)" = 1 ]; then
    arch=aarch64
  fi
}

# The Linux builds link against glibc 2.35 (Ubuntu 22.04). Stop early on older glibc or musl.
check_libc() {
  [ "$os" = linux ] || return 0
  if ldd --version 2>&1 | grep -qi musl; then
    from_source_hint
    fail "this system uses musl (for example Alpine); the Linux builds need glibc 2.35 or newer"
  fi
  glibc=$(getconf GNU_LIBC_VERSION 2>/dev/null | sed -n 's/^glibc //p')
  [ -n "$glibc" ] || return 0
  major=${glibc%%.*}
  minor=${glibc#*.}
  minor=${minor%%.*}
  if [ "$major" -lt 2 ] || { [ "$major" -eq 2 ] && [ "$minor" -lt 35 ]; }; then
    from_source_hint
    fail "glibc $glibc is too old; the Linux builds need glibc 2.35 or newer"
  fi
}

# The newest release tagged dqlrs-<version>, pre-releases included. GitHub lists releases
# newest first, and drafts are not shown without a token.
newest_version() {
  fetch "$API" "$tmp/releases.json" || fail "could not list the releases of $REPO"
  version=$(sed -n 's/.*"tag_name": *"dqlrs-\([^"]*\)".*/\1/p' "$tmp/releases.json" | head -n 1)
  if [ -z "$version" ]; then
    from_source_hint
    fail "$REPO has no dqlrs release with prebuilt binaries yet"
  fi
  printf '%s\n' "$version"
}

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d ' ' -f 1
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | cut -d ' ' -f 1
  else
    fail "this needs sha256sum or shasum to check the download"
  fi
}

main() {
  detect_platform
  check_libc

  tmp=$(mktemp -d 2>/dev/null || mktemp -d -t dqlrs)
  trap 'rm -rf "$tmp"' EXIT
  trap 'exit 1' HUP INT TERM

  if [ -z "$VERSION" ]; then
    VERSION=$(newest_version)
  fi
  VERSION=${VERSION#dqlrs-}
  VERSION=${VERSION#v}

  name="dqlrs-$VERSION-$os-$arch"
  url="$DOWNLOAD_BASE/dqlrs-$VERSION/$name.tar.gz"
  say "downloading dqlrs $VERSION for $os $arch"
  if ! fetch "$url" "$tmp/$name.tar.gz"; then
    from_source_hint
    fail "could not download $url (is $VERSION a dqlrs release with binaries?)"
  fi
  fetch "$url.sha256" "$tmp/$name.tar.gz.sha256" || fail "could not download $url.sha256"

  expected=$(cut -d ' ' -f 1 <"$tmp/$name.tar.gz.sha256")
  actual=$(sha256_of "$tmp/$name.tar.gz")
  if [ -z "$expected" ] || [ "$expected" != "$actual" ]; then
    fail "the download does not match its SHA-256 checksum; nothing was installed"
  fi

  tar -xzf "$tmp/$name.tar.gz" -C "$tmp"
  [ -f "$tmp/$name/dqlrs" ] || fail "the archive has no $name/dqlrs"

  mkdir -p "$INSTALL_DIR"
  # Copy then rename, so a running dqlrs is never left half-written.
  cp "$tmp/$name/dqlrs" "$INSTALL_DIR/.dqlrs.new"
  chmod 755 "$INSTALL_DIR/.dqlrs.new"
  mv -f "$INSTALL_DIR/.dqlrs.new" "$INSTALL_DIR/dqlrs"

  installed=$("$INSTALL_DIR/dqlrs" --version 2>/dev/null) ||
    fail "$INSTALL_DIR/dqlrs was installed but does not run on this system"
  say "installed dqlrs $installed at $INSTALL_DIR/dqlrs"

  case ":$PATH:" in
    *":$INSTALL_DIR:"*) ;;
    *)
      say "$INSTALL_DIR is not on your PATH. Add this line to your shell profile:"
      # shellcheck disable=SC2016 # the $PATH here is printed for the user, not expanded
      printf '  export PATH="%s:$PATH"\n' "$INSTALL_DIR"
      ;;
  esac
}

# Everything runs from here, so a download cut off halfway runs nothing.
main "$@"
