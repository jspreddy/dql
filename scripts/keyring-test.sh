#!/usr/bin/env bash
# The cache key is kept only behind a password (`key_wrap`, `cache_seal::unlock`). These tests
# cover the wrap, where it is stored, and upgrading an older readable key. A live terminal or
# keychain prompt is not part of the automated run; the web form is covered by
# dqlrs-web/playwright/tests/cache-key.spec.js.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
cd "$here/rust-impl"
cargo test -p dql-cli --lib key_wrap
cargo test -p dql-cli --lib cache_seal::unlock
