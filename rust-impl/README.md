# DQL Rust Implementation

[![Check](https://github.com/jspreddy/dql/actions/workflows/check.yml/badge.svg)](https://github.com/jspreddy/dql/actions/workflows/check.yml)

Maintainer guide for the Cargo workspace that builds `dqlrs`. User install,
flags, and examples: [`rust-docs/`](../rust-docs/). Python-to-Rust differences:
[`rust-docs/migration-from-python.md`](../rust-docs/migration-from-python.md).

This crate lives in [jspreddy/dql](https://github.com/jspreddy/dql), a fork of
[stevearc/dql](https://github.com/stevearc/dql).

## Target state

The target state of this repository is Rust, not Python. `dqlrs` is the primary
tool. Python remains for the original `dql` client and for integrations where
Rust is not feasible. New `dqlrs` features, including the web UI, are
implemented in Rust.

| Crate | Role |
| --- | --- |
| `dql-cli` | `dqlrs` binary: clap flags, meta-commands, ratatui REPL, `dqlrs web` |
| `dql-parser` | Lexer/parser and typed statement AST |
| `dql-expr` | Expression rendering, placeholders, value conversion |
| `dql-models` | Table/index metadata and query planning |
| `dql-engine` | Statement execution (AWS SDK + in-memory backends) |
| `dql-output` | smart / column / expanded / json / rich formatters and display |

Work from this directory (`rust-impl/`).

## Workspace layout

```text
crates/
  dql-cli/      # binary + REPL + meta-commands
  dql-parser/   # grammar / AST
  dql-expr/     # DynamoDB expression strings + value helpers
  dql-models/   # TableMeta, QueryPlan, index matching
  dql-engine/   # Engine<B>, MemoryBackend, SdkBackend, file I/O
  dql-output/   # formatters, display backends, table-meta text
```

Helpers live at the repo root: [`../scripts/`](../scripts/) (`rust-smoke-test.sh`, `install_dynamodb_local.sh`, `install-dqlrs.sh`, `bump-version.sh`).

Default CLI backend is live AWS. `DQL_BACKEND=memory` is for offline demos and
smoke tests. Engine unit tests use `MemoryBackend` directly. DynamoDB Local is
selected with `-H` / `-p`.

## Local checks

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release -p dql-cli
../scripts/rust-smoke-test.sh
```

Optional CloudWatch/`watch` build:

```bash
cargo build -p dql-cli --features watch
```

Install a local build:

```bash
cargo install --path crates/dql-cli --locked --root ~/.local
```

## DynamoDB Local tests

Integration tests expect Local on port 8000 (override with `DQL_LOCAL_HOST` /
`DQL_LOCAL_PORT`). They run with the normal suite and fail if Local is down.

```bash
../scripts/install_dynamodb_local.sh background
cargo test -p dql-engine --test dynamodb_local_smoke
cargo test -p dql-engine --test dynamodb_local_parity
cargo test --workspace
cargo run -p dql-cli -- -H localhost -p 8000 -c "CREATE TABLE t (id STRING HASH KEY); SCAN * FROM t"
```

Harness: `crates/dql-engine/tests/support/mod.rs` (`LocalHarness`).

## Toolchain

See `rust-toolchain.toml`. CI: `.github/workflows/check.yml` runs `just check`
(Python and Rust lint) on every merge into `v-rust`.

## Versioning

Python and Rust versions bump independently. Rust uses
[cargo-release](https://github.com/crate-ci/cargo-release) with
[`release.toml`](release.toml); install it once with
`cargo install cargo-release --locked`. The version lives only in `Cargo.toml`
(`[workspace.package]`); every crate inherits it. From the repository root:

```bash
just version -- rust --dry-run patch   # print what would change
just version rust patch                # 0.7.10 -> 0.7.11
just version rust minor                # 0.7.10 -> 0.8.0
just version rust alpha                # pre-release: 0.7.10 -> 0.7.11-alpha.1, then -alpha.2
just version rust beta                 # also rc
just version rust release              # drop the pre-release: 0.7.11-alpha.2 -> 0.7.11
just version rust 0.8.0-rc.1           # or set an exact version
just version -- rust release --tag     # also tag dqlrs-<version>
```

Pre-release levels only move forward (alpha, then beta, then rc); `release`
drops the suffix. Versions use semver pre-release identifiers (`-alpha.1`), not
the old `-devN` builds.

Each bump is one commit, `Bump version: OLD → NEW`, holding `Cargo.toml` and
`Cargo.lock`. A stable bump also points the README install commands at the new
`dqlrs-<version>` tag, through cargo-release's `pre-release-replacements` in
[`crates/dql-cli/release.toml`](crates/dql-cli/release.toml); pre-releases leave
them alone. [`scripts/changelog.py`](../scripts/changelog.py) starts a
changelog section at each bump. Nothing is published or pushed. Release tags are
`dqlrs-<version>` so they do not collide with Python `python-<version>` tags.

[What uses what](../screenshots/release-flow/release-flow.png) for every versioning
entry point ([interactive](../screenshots/release-flow/release-flow.html)).

### Releasing from GitHub

**Actions → Release dqlrs → Run workflow**
([`release.yml`](../.github/workflows/release.yml)) releases without a checkout:

| Input | What it does |
| --- | --- |
| `level` | `patch`, `minor`, `major`, `alpha`, `beta`, `rc` or `release`, as above |
| `version` | An exact version such as `0.8.0` or `0.8.0-rc.1`; overrides `level` |
| `dry_run` | Shows the change in the job log without opening a pull request or tagging |

The job runs `scripts/bump-version.sh`, regenerates `CHANGELOG.md`, and for a
stable release points the README install commands at the new tag. `v-rust` takes changes only through pull
requests, so the job opens **Release dqlrs NEW**, merges it itself, and tags
the merge commit `dqlrs-NEW`. The tag message links to that version's heading
in `CHANGELOG.md` (`scripts/changelog.py --link NEW`). A pre-release is tagged too, but the README keeps
pointing at the last stable release.

When `version` is the current version and has no tag yet, nothing is bumped:
the job tags the `v-rust` commit where that version landed.

### Binaries on the GitHub Release

After tagging, the same run builds `dqlrs` and publishes it on the tag's GitHub
Release ([`publish-binaries.yml`](../.github/workflows/publish-binaries.yml)). It runs
in the same run because a tag pushed with the job token starts no other workflow.

| Target | Runner | File |
| --- | --- | --- |
| `x86_64-unknown-linux-gnu` (also WSL) | `ubuntu-22.04` | `dqlrs-<version>-linux-x86_64.tar.gz` |
| `aarch64-unknown-linux-gnu` (also WSL on ARM) | `ubuntu-22.04-arm` | `dqlrs-<version>-linux-aarch64.tar.gz` |
| `x86_64-apple-darwin` | `macos-15-intel` | `dqlrs-<version>-macos-x86_64.tar.gz` |
| `aarch64-apple-darwin` | `macos-15` | `dqlrs-<version>-macos-aarch64.tar.gz` |
| `x86_64-pc-windows-msvc` | `windows-2022` | `dqlrs-<version>-windows-x86_64.zip` |

- The Release starts as a draft, with that version's `CHANGELOG.md` section and a
  download table as its notes (`scripts/release_assets.py notes`).
- Each build runs `dqlrs --version`, which must print the tag's version. Then it packs
  the binary with `LICENSE` and `README.md` (`scripts/release_assets.py package`), and
  uploads the archive and a `.sha256` file to the draft.
- When all five have uploaded, the draft is published. A version with a pre-release
  suffix is marked as a pre-release; any other version becomes the latest release.
- With `dry_run`, every target is built from `v-rust` and nothing is published. Each archive is kept on the run as an artifact for 7 days, to try by hand.

The Linux builds link against the glibc of Ubuntu 22.04 (2.35), so they need that or
newer. The macOS and Windows binaries are not signed.

To build and publish binaries for a tag that already exists, run **Actions →
Publish dqlrs binaries** with that tag. Turn off `publish` to only build. A run on a
Release that already exists replaces its files. `just release-assets-test` checks the
asset names, the packing and the notes; `just check` runs it.
