#!/usr/bin/env bash
# The cache key is no longer a gnome-keyring collection. Linux wraps it with a
# passphrase (`key_wrap`). These tests cover that wrap. A live terminal prompt
# is not part of the automated run.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
cd "$here/rust-impl"
cargo test -p dql-cli --lib key_wrap
