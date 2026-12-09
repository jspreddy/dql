//! Tokens for `/mcp` and TCP `--serve`.
//!
//! The MCP token is the bearer value in an agent's MCP config. `dqlrs` keeps only its SHA-256
//! hash on disk (`mcp-token.sha256` in the dqlrs config folder), so reading the user's files or
//! key stores yields nothing that opens `/mcp`. The token itself is known only to the process
//! that made it, which shows it once; the MCP menu's "New config" makes a new one and retires the
//! old. See `rust-docs/security/attacks/03-token-and-cache-key-in-user-stores.md`.
//!
//! Before this, the token was a raw secret in the same stores as the cache key. The first start
//! after upgrading hashes that token, so configs already set up keep working, and deletes the
//! old item.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const DIGEST_LEN: usize = 32;

/// The file that holds the MCP token's hash.
pub(crate) const HASH_FILE: &str = "mcp-token.sha256";

/// The MCP token: its hash, and the token itself when this process made it.
pub(crate) struct McpToken {
    state: Mutex<State>,
    /// Where the hash lives. `None` keeps it in memory only (tests).
    path: Option<PathBuf>,
}

struct State {
    digest: [u8; DIGEST_LEN],
    raw: Option<Zeroizing<String>>,
}

/// What [`McpToken::open`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Opened {
    /// A hash from an earlier start. The token is not known to this process.
    Stored,
    /// The token from before hashing, now hashed. Its old store item is deleted.
    Migrated,
    /// No token yet; this process made one.
    Minted,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|err| err.into_inner())
}

impl McpToken {
    /// The user's MCP token, from the hash file in the dqlrs config folder. The first start
    /// hashes the token from before hashing, if there is one, or makes a new token.
    pub(crate) fn open() -> io::Result<(Self, Opened)> {
        Self::open_at(
            crate::cache_seal::config_file(HASH_FILE),
            crate::cache_seal::LegacyApiToken::find,
        )
    }

    /// [`McpToken::open`] with the hash at `path` and the legacy lookup given.
    pub(crate) fn open_at<L: Legacy>(
        path: PathBuf,
        legacy: impl FnOnce() -> Option<L>,
    ) -> io::Result<(Self, Opened)> {
        if path.is_file() {
            let digest = read_digest(&path)?;
            let token = Self::with(digest, None, Some(path));
            return Ok((token, Opened::Stored));
        }
        if let Some(old) = legacy() {
            let raw = Zeroizing::new(old.token().to_string());
            write_digest(&path, &digest_of(&raw))?;
            // The hash is written, so the old item can go. If deleting fails, the token still
            // works; only a copy stays behind.
            if let Err(err) = old.forget() {
                eprintln!(
                    "{}",
                    crate::style::Style::stderr().warn(&format!(
                        "dqlrs MCP token: could not delete the old copy ({err})"
                    ))
                );
            }
            let token = Self::with(digest_of(&raw), Some(raw), Some(path));
            return Ok((token, Opened::Migrated));
        }
        let raw = Zeroizing::new(ephemeral());
        write_digest(&path, &digest_of(&raw))?;
        let token = Self::with(digest_of(&raw), Some(raw), Some(path));
        Ok((token, Opened::Minted))
    }

    /// A token kept in memory only, never on disk.
    #[cfg(test)]
    pub(crate) fn in_memory(raw: &str) -> Self {
        Self::with(digest_of(raw), Some(Zeroizing::new(raw.to_string())), None)
    }

    fn with(
        digest: [u8; DIGEST_LEN],
        raw: Option<Zeroizing<String>>,
        path: Option<PathBuf>,
    ) -> Self {
        Self {
            state: Mutex::new(State { digest, raw }),
            path,
        }
    }

    /// Whether `presented` is the MCP token. The hashes are compared in constant time.
    pub(crate) fn verify(&self, presented: &str) -> bool {
        let presented = digest_of(presented);
        let state = lock(&self.state);
        bytes_match(&state.digest, &presented)
    }

    /// The token, when this process made it or hashed it on this start.
    pub(crate) fn raw(&self) -> Option<Zeroizing<String>> {
        lock(&self.state).raw.clone()
    }

    /// Make a new token. It replaces the old one, which stops working at once.
    pub(crate) fn mint(&self) -> io::Result<Zeroizing<String>> {
        let raw = Zeroizing::new(ephemeral());
        let digest = digest_of(&raw);
        // Hold the lock across the write so two clicks cannot leave the file and memory apart.
        let mut state = lock(&self.state);
        if let Some(path) = &self.path {
            write_digest(path, &digest)?;
        }
        state.digest = digest;
        state.raw = Some(raw.clone());
        Ok(raw)
    }
}

/// A token from before hashing, and how to delete it.
pub(crate) trait Legacy {
    fn token(&self) -> &str;
    fn forget(self) -> Result<(), String>;
}

/// A fresh 64-hex-character token from the operating system's random number generator.
/// TCP `--serve --bind` uses one per listener, so a token printed for it is worthless once the
/// process exits and never opens the web API or `/mcp`.
pub fn ephemeral() -> String {
    let mut bytes = Zeroizing::new([0u8; 32]);
    getrandom::getrandom(&mut *bytes).expect("operating system random number generator");
    hex_encode(&*bytes)
}

pub fn stderr_line(token: &str) -> String {
    format!("dqlrs token {token}")
}

/// Compare two tokens without stopping at the first difference.
pub fn matches(expected: &str, presented: &str) -> bool {
    bytes_match(expected.as_bytes(), presented.as_bytes())
}

fn bytes_match(expected: &[u8], presented: &[u8]) -> bool {
    let mut diff = expected.len() ^ presented.len();
    let longest = expected.len().max(presented.len());
    for index in 0..longest {
        let left = expected.get(index).copied().unwrap_or(0);
        let right = presented.get(index).copied().unwrap_or(0);
        diff |= usize::from(left ^ right);
    }
    diff == 0
}

fn digest_of(token: &str) -> [u8; DIGEST_LEN] {
    Sha256::digest(token.as_bytes()).into()
}

/// The hash file is 64 hex characters and a newline. The hash is not secret; the file is `0600`
/// like the other dqlrs files.
fn write_digest(path: &Path, digest: &[u8; DIGEST_LEN]) -> io::Result<()> {
    let mut text = hex_encode(digest);
    text.push('\n');
    crate::cache_seal::write_private(path, text.as_bytes())
}

fn read_digest(path: &Path) -> io::Result<[u8; DIGEST_LEN]> {
    let text = std::fs::read_to_string(path)?;
    hex_decode(text.trim()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{} is not a SHA-256 hash; delete it and choose New config in the MCP menu",
                path.display()
            ),
        )
    })
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn hex_decode(text: &str) -> Option<[u8; DIGEST_LEN]> {
    if text.len() != DIGEST_LEN * 2 {
        return None;
    }
    let mut out = [0u8; DIGEST_LEN];
    for (index, pair) in text.as_bytes().chunks(2).enumerate() {
        let pair = std::str::from_utf8(pair).ok()?;
        out[index] = u8::from_str_radix(pair, 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct FakeLegacy<'a> {
        token: String,
        forgotten: &'a Cell<bool>,
    }

    impl Legacy for FakeLegacy<'_> {
        fn token(&self) -> &str {
            &self.token
        }
        fn forget(self) -> Result<(), String> {
            self.forgotten.set(true);
            Ok(())
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "dqlrs-mcp-token-{name}-{}-{}",
            std::process::id(),
            ephemeral()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn no_legacy() -> Option<FakeLegacy<'static>> {
        None
    }

    #[test]
    fn a_new_token_is_stored_only_as_its_hash() {
        let dir = temp_dir("new");
        let path = dir.join(HASH_FILE);
        let (token, opened) = McpToken::open_at(path.clone(), no_legacy).unwrap();
        assert_eq!(opened, Opened::Minted);
        let raw = token.raw().unwrap();
        assert_eq!(raw.len(), 64);
        assert!(token.verify(&raw));
        assert!(!token.verify("not-the-token"));
        let disk = std::fs::read_to_string(&path).unwrap();
        assert!(
            !disk.contains(raw.as_str()),
            "the file holds the token itself"
        );
        assert_eq!(disk.trim(), hex_encode(&digest_of(&raw)));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        // The next start checks the same token but cannot show it.
        let (again, opened) = McpToken::open_at(path, no_legacy).unwrap();
        assert_eq!(opened, Opened::Stored);
        assert!(again.raw().is_none());
        assert!(again.verify(&raw));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_token_from_before_hashing_keeps_working_and_its_copy_is_deleted() {
        let dir = temp_dir("legacy");
        let path = dir.join(HASH_FILE);
        let forgotten = Cell::new(false);
        let old = "ab".repeat(32);
        let (token, opened) = McpToken::open_at(path.clone(), || {
            Some(FakeLegacy {
                token: old.clone(),
                forgotten: &forgotten,
            })
        })
        .unwrap();
        assert_eq!(opened, Opened::Migrated);
        assert!(forgotten.get());
        assert!(token.verify(&old));
        assert_eq!(
            token.raw().as_deref().map(String::as_str),
            Some(old.as_str())
        );
        let (again, opened) = McpToken::open_at(path, no_legacy).unwrap();
        assert_eq!(opened, Opened::Stored);
        assert!(again.verify(&old));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_new_config_retires_the_old_token_on_disk_too() {
        let dir = temp_dir("mint");
        let path = dir.join(HASH_FILE);
        let (token, _) = McpToken::open_at(path.clone(), no_legacy).unwrap();
        let old = token.raw().unwrap();
        let new = token.mint().unwrap();
        assert_ne!(old, new);
        assert!(!token.verify(&old));
        assert!(token.verify(&new));
        let (again, _) = McpToken::open_at(path, no_legacy).unwrap();
        assert!(!again.verify(&old));
        assert!(again.verify(&new));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_damaged_hash_file_is_an_error_not_a_new_token() {
        let dir = temp_dir("bad");
        let path = dir.join(HASH_FILE);
        std::fs::write(&path, "not a hash\n").unwrap();
        let err = McpToken::open_at(path, no_legacy).err().unwrap();
        assert!(err.to_string().contains("New config"), "{err}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_in_memory_token_mints_without_a_file() {
        let token = McpToken::in_memory("abc");
        assert!(token.verify("abc"));
        let new = token.mint().unwrap();
        assert!(token.verify(&new));
        assert!(!token.verify("abc"));
    }

    #[test]
    fn ephemeral_tokens_are_fresh() {
        let one = ephemeral();
        let two = ephemeral();
        assert_eq!(one.len(), 64);
        assert!(one.chars().all(|ch| ch.is_ascii_hexdigit()));
        assert_ne!(one, two);
        assert!(stderr_line(&one).starts_with("dqlrs token "));
    }

    #[test]
    fn match_rejects_a_different_length_and_a_near_miss() {
        assert!(matches("abcd", "abcd"));
        assert!(!matches("abcd", "abce"));
        assert!(!matches("abcd", "abc"));
        assert!(!matches("abcd", "abcde"));
        assert!(!matches("abcd", ""));
    }
}
