//! Passphrase wrap for the cache key.
//!
//! The blob is magic, a version, Argon2id parameters, a salt, a nonce, then
//! AES-256-GCM ciphertext. Version 1 holds one 32-byte key. Version 2 holds the
//! current key followed by older keys, so caches sealed with a key an older dqlrs
//! made stay readable after the upgrade. The password comes from the
//! terminal or from the `dqlrs web` unlock form. Without the password the blob
//! is useless, so where it is stored does not matter for its secrecy.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use zeroize::Zeroize;

pub(crate) const WRAP_FILE: &str = "cache.key.wrap";

const MAGIC: &[u8; 4] = b"DQLW";
const VERSION_ONE_KEY: u8 = 1;
const VERSION: u8 = 2;
/// The most keys one wrap holds: the current one and up to seven older ones.
pub(crate) const MAX_KEYS: usize = 8;
const KDF_ARGON2ID: u8 = 1;
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const KEY_LEN: usize = 32;
const HEADER_LEN: usize = 4 + 1 + 1 + 4 + 4 + 4 + SALT_LEN + NONCE_LEN;

/// Argon2id memory (KiB), iterations, and lanes.
#[derive(Clone, Copy)]
pub(crate) struct Kdf {
    pub m_kib: u32,
    pub t: u32,
    pub p: u32,
}

/// Upper bounds for the settings read from a wrap: 1 GiB, 16 passes, 8 lanes.
const MAX_M_KIB: u32 = 1024 * 1024;
const MAX_T: u32 = 16;
const MAX_P: u32 = 8;

/// The cost of a new wrap: 64 MiB and 3 passes, well above OWASP's Argon2id minimum. It runs
/// once per process. Tests use a tiny [`Kdf`] so they stay fast.
pub(crate) fn production() -> Kdf {
    Kdf {
        m_kib: 64 * 1024,
        t: 3,
        p: 1,
    }
}

/// The keys a wrap holds. The first is the current key; the rest are older keys kept only to
/// read caches they sealed. Each key is wiped when dropped.
pub(crate) type Keys = Vec<zeroize::Zeroizing<[u8; KEY_LEN]>>;

#[cfg(test)]
pub(crate) fn seal(key: &[u8; KEY_LEN], passphrase: &str, kdf: Kdf) -> Result<Vec<u8>, String> {
    seal_keys(&[*key], passphrase, kdf)
}

/// Wrap `keys`, the current key first.
pub(crate) fn seal_keys(
    keys: &[[u8; KEY_LEN]],
    passphrase: &str,
    kdf: Kdf,
) -> Result<Vec<u8>, String> {
    check_passphrase(passphrase)?;
    if keys.is_empty() || keys.len() > MAX_KEYS {
        return Err("a cache key wrap holds 1 to 8 keys".to_string());
    }
    let mut plain = zeroize::Zeroizing::new(Vec::with_capacity(keys.len() * KEY_LEN));
    for key in keys {
        plain.extend_from_slice(key);
    }
    let mut salt = [0u8; SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    fill(&mut salt)?;
    fill(&mut nonce)?;
    let mut derived = derive(passphrase, &salt, kdf)?;
    let cipher = Aes256Gcm::new_from_slice(&derived).map_err(|_| "wrap key".to_string())?;
    derived.zeroize();
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce), plain.as_slice())
        .map_err(|_| "cache key wrap failed".to_string())?;
    let mut out = Vec::with_capacity(HEADER_LEN + ciphertext.len());
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.push(KDF_ARGON2ID);
    out.extend_from_slice(&kdf.m_kib.to_le_bytes());
    out.extend_from_slice(&kdf.t.to_le_bytes());
    out.extend_from_slice(&kdf.p.to_le_bytes());
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

/// The current key only. Callers that keep older keys use [`open_keys`].
#[cfg(test)]
pub(crate) fn open(blob: &[u8], passphrase: &str) -> Result<[u8; KEY_LEN], String> {
    open_keys(blob, passphrase).map(|keys| *keys[0])
}

/// Every key in the wrap, the current key first.
pub(crate) fn open_keys(blob: &[u8], passphrase: &str) -> Result<Keys, String> {
    check_passphrase(passphrase)?;
    if blob.len() < HEADER_LEN + KEY_LEN + 16 || &blob[..4] != MAGIC {
        return Err("not a wrapped cache key".to_string());
    }
    let version = blob[4];
    if !matches!(version, VERSION_ONE_KEY | VERSION) || blob[5] != KDF_ARGON2ID {
        return Err("unsupported cache key wrap".to_string());
    }
    let kdf = Kdf {
        m_kib: u32::from_le_bytes(blob[6..10].try_into().unwrap()),
        t: u32::from_le_bytes(blob[10..14].try_into().unwrap()),
        p: u32::from_le_bytes(blob[14..18].try_into().unwrap()),
    };
    check_kdf(kdf)?;
    let salt: [u8; SALT_LEN] = blob[18..18 + SALT_LEN].try_into().unwrap();
    let nonce: [u8; NONCE_LEN] = blob[18 + SALT_LEN..HEADER_LEN].try_into().unwrap();
    let mut derived = derive(passphrase, &salt, kdf)?;
    let cipher = Aes256Gcm::new_from_slice(&derived).map_err(|_| "wrap key".to_string())?;
    derived.zeroize();
    let plain = zeroize::Zeroizing::new(
        cipher
            .decrypt(Nonce::from_slice(&nonce), &blob[HEADER_LEN..])
            .map_err(|_| WRONG_PASSWORD.to_string())?,
    );
    let count = plain.len() / KEY_LEN;
    let whole = plain.len().is_multiple_of(KEY_LEN);
    let fits = match version {
        VERSION_ONE_KEY => count == 1,
        _ => (1..=MAX_KEYS).contains(&count),
    };
    if !whole || !fits {
        return Err("the wrapped cache key has the wrong length".to_string());
    }
    Ok(plain
        .as_chunks::<KEY_LEN>()
        .0
        .iter()
        .map(|chunk| zeroize::Zeroizing::new(*chunk))
        .collect())
}

/// The shortest password accepted for a new wrap.
pub(crate) const MIN_NEW_PASSWORD: usize = 8;

/// Read a password from the terminal with echo off.
///
/// Unix reads `/dev/tty` and Windows reads the console, so piped stdin is left alone. The
/// REPL runs in raw mode, where Enter never ends a line, so raw mode is switched off for the
/// prompt and back on afterwards.
pub(crate) fn prompt(text: &str) -> Result<zeroize::Zeroizing<String>, String> {
    let raw = crossterm::terminal::is_raw_mode_enabled().unwrap_or(false);
    if raw {
        let _ = crossterm::terminal::disable_raw_mode();
        eprintln!();
    }
    let read = rpassword::prompt_password(text);
    if raw {
        let _ = crossterm::terminal::enable_raw_mode();
    }
    let line = zeroize::Zeroizing::new(
        read.map_err(|err| format!("the cache key password could not be read ({err})"))?,
    );
    check_passphrase(&line)?;
    Ok(line)
}

/// Why a new password is refused, if it is.
pub(crate) fn new_password_problem(passphrase: &str) -> Option<String> {
    if passphrase.chars().count() < MIN_NEW_PASSWORD {
        return Some(format!(
            "the cache key password needs at least {MIN_NEW_PASSWORD} characters"
        ));
    }
    check_passphrase(passphrase).err()
}

/// The error `open` gives for a password that does not open the wrap.
pub(crate) const WRONG_PASSWORD: &str = "the cache key password was not accepted";

/// The Argon2id settings come from the file, so a crafted file must not be able to ask for
/// gigabytes of memory or hours of work before the password is even checked.
fn check_kdf(kdf: Kdf) -> Result<(), String> {
    let memory = (8..=MAX_M_KIB).contains(&kdf.m_kib);
    let passes = (1..=MAX_T).contains(&kdf.t);
    let lanes = (1..=MAX_P).contains(&kdf.p);
    if memory && passes && lanes {
        Ok(())
    } else {
        Err("the wrapped cache key asks for Argon2 settings out of range".to_string())
    }
}

/// Whether `bytes` is a wrap this module wrote (by its magic), as opposed to, say, DPAPI output.
pub(crate) fn is_wrap(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && &bytes[..4] == MAGIC
}

fn check_passphrase(passphrase: &str) -> Result<(), String> {
    if passphrase.is_empty() {
        Err("the cache key password was empty".to_string())
    } else if passphrase.len() > 1024 {
        Err("the cache key password is too long".to_string())
    } else {
        Ok(())
    }
}

fn derive(passphrase: &str, salt: &[u8], kdf: Kdf) -> Result<[u8; KEY_LEN], String> {
    let params =
        Params::new(kdf.m_kib, kdf.t, kdf.p, Some(KEY_LEN)).map_err(|err| err.to_string())?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut derived = [0u8; KEY_LEN];
    argon
        .hash_password_into(passphrase.as_bytes(), salt, &mut derived)
        .map_err(|err| err.to_string())?;
    Ok(derived)
}

fn fill(bytes: &mut [u8]) -> Result<(), String> {
    getrandom::getrandom(bytes).map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fast() -> Kdf {
        Kdf {
            m_kib: 8,
            t: 1,
            p: 1,
        }
    }

    #[test]
    fn a_wrap_round_trips_and_hides_the_key() {
        let key = [0xabu8; KEY_LEN];
        let blob = seal(&key, "correct horse", fast()).unwrap();
        assert!(blob.windows(KEY_LEN).all(|window| window != key));
        assert_eq!(open(&blob, "correct horse").unwrap(), key);
        assert!(open(&blob, "wrong").is_err());
        assert!(open(&blob[..HEADER_LEN], "correct horse").is_err());
    }

    #[test]
    fn two_wraps_of_one_key_differ() {
        let key = [7u8; KEY_LEN];
        let first = seal(&key, "pw", fast()).unwrap();
        let second = seal(&key, "pw", fast()).unwrap();
        assert_ne!(first, second);
        assert_eq!(open(&first, "pw").unwrap(), key);
    }

    #[test]
    fn an_empty_password_is_refused() {
        let key = [1u8; KEY_LEN];
        assert!(seal(&key, "", fast()).is_err());
        let blob = seal(&key, "x", fast()).unwrap();
        assert!(open(&blob, "").is_err());
    }

    #[test]
    fn production_kdf_is_the_interactive_cost() {
        let kdf = production();
        assert!(kdf.m_kib >= 64 * 1024);
        assert!(kdf.t >= 3);
        assert_eq!(kdf.p, 1);
        assert!(check_kdf(kdf).is_ok());
    }

    #[test]
    fn a_wrap_that_asks_for_too_much_work_is_refused_before_hashing() {
        let key = [3u8; KEY_LEN];
        let mut blob = seal(&key, "pw", fast()).unwrap();
        blob[6..10].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(open(&blob, "pw").unwrap_err().contains("out of range"));
        let mut blob = seal(&key, "pw", fast()).unwrap();
        blob[10..14].copy_from_slice(&1000u32.to_le_bytes());
        assert!(open(&blob, "pw").unwrap_err().contains("out of range"));
        let mut blob = seal(&key, "pw", fast()).unwrap();
        blob[14..18].copy_from_slice(&0u32.to_le_bytes());
        assert!(open(&blob, "pw").unwrap_err().contains("out of range"));
    }

    #[test]
    fn new_passwords_need_eight_characters() {
        assert!(new_password_problem("short").is_some());
        assert!(new_password_problem("").is_some());
        assert!(new_password_problem("eight ch").is_none());
        assert!(new_password_problem(&"x".repeat(2000)).is_some());
    }

    #[test]
    fn a_wrap_keeps_older_keys_after_the_current_one() {
        let current = [1u8; KEY_LEN];
        let older = [2u8; KEY_LEN];
        let blob = seal_keys(&[current, older], "pw", fast()).unwrap();
        assert_eq!(blob[4], VERSION);
        let keys = open_keys(&blob, "pw").unwrap();
        assert_eq!(keys.len(), 2);
        assert_eq!(*keys[0], current);
        assert_eq!(*keys[1], older);
        assert_eq!(open(&blob, "pw").unwrap(), current);
        assert!(seal_keys(&[], "pw", fast()).is_err());
        assert!(seal_keys(&[current; MAX_KEYS + 1], "pw", fast()).is_err());
    }

    #[test]
    fn a_version_one_wrap_still_opens() {
        let key = [9u8; KEY_LEN];
        let mut salt = [0u8; SALT_LEN];
        let mut nonce = [0u8; NONCE_LEN];
        fill(&mut salt).unwrap();
        fill(&mut nonce).unwrap();
        let kdf = fast();
        let derived = derive("pw", &salt, kdf).unwrap();
        let cipher = Aes256Gcm::new_from_slice(&derived).unwrap();
        let ciphertext = cipher
            .encrypt(Nonce::from_slice(&nonce), key.as_slice())
            .unwrap();
        let mut blob = Vec::new();
        blob.extend_from_slice(MAGIC);
        blob.push(VERSION_ONE_KEY);
        blob.push(KDF_ARGON2ID);
        blob.extend_from_slice(&kdf.m_kib.to_le_bytes());
        blob.extend_from_slice(&kdf.t.to_le_bytes());
        blob.extend_from_slice(&kdf.p.to_le_bytes());
        blob.extend_from_slice(&salt);
        blob.extend_from_slice(&nonce);
        blob.extend_from_slice(&ciphertext);
        let keys = open_keys(&blob, "pw").unwrap();
        assert_eq!(keys.len(), 1);
        assert_eq!(*keys[0], key);
    }

    #[test]
    fn the_wrap_file_name_is_not_the_raw_key_file() {
        assert_eq!(WRAP_FILE, "cache.key.wrap");
        assert_ne!(WRAP_FILE, "cache.key");
    }
}
