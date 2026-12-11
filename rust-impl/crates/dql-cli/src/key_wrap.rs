//! Passphrase wrap for the cache key.
//!
//! The blob is magic, a version, Argon2id parameters, a salt, a nonce, then
//! AES-256-GCM ciphertext of the 32-byte key. The passphrase is read from the
//! terminal. It never goes onto a session bus. No terminal means the caller
//! runs without caches.

use std::io::{BufRead, Write};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use zeroize::Zeroize;

pub(crate) const WRAP_FILE: &str = "cache.key.wrap";

const MAGIC: &[u8; 4] = b"DQLW";
const VERSION: u8 = 1;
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

/// Interactive cost. Tests use a tiny [`Kdf`] so they stay fast.
pub(crate) fn production() -> Kdf {
    Kdf {
        m_kib: 19 * 1024,
        t: 2,
        p: 1,
    }
}

pub(crate) fn seal(key: &[u8; KEY_LEN], passphrase: &str, kdf: Kdf) -> Result<Vec<u8>, String> {
    check_passphrase(passphrase)?;
    let mut salt = [0u8; SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    fill(&mut salt)?;
    fill(&mut nonce)?;
    let mut derived = derive(passphrase, &salt, kdf)?;
    let cipher = Aes256Gcm::new_from_slice(&derived).map_err(|_| "wrap key".to_string())?;
    derived.zeroize();
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce), key.as_slice())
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

pub(crate) fn open(blob: &[u8], passphrase: &str) -> Result<[u8; KEY_LEN], String> {
    check_passphrase(passphrase)?;
    if blob.len() < HEADER_LEN + KEY_LEN + 16 || &blob[..4] != MAGIC {
        return Err("not a wrapped cache key".to_string());
    }
    if blob[4] != VERSION || blob[5] != KDF_ARGON2ID {
        return Err("unsupported cache key wrap".to_string());
    }
    let kdf = Kdf {
        m_kib: u32::from_le_bytes(blob[6..10].try_into().unwrap()),
        t: u32::from_le_bytes(blob[10..14].try_into().unwrap()),
        p: u32::from_le_bytes(blob[14..18].try_into().unwrap()),
    };
    let salt: [u8; SALT_LEN] = blob[18..18 + SALT_LEN].try_into().unwrap();
    let nonce: [u8; NONCE_LEN] = blob[18 + SALT_LEN..HEADER_LEN].try_into().unwrap();
    let mut derived = derive(passphrase, &salt, kdf)?;
    let cipher = Aes256Gcm::new_from_slice(&derived).map_err(|_| "wrap key".to_string())?;
    derived.zeroize();
    let plain = cipher
        .decrypt(Nonce::from_slice(&nonce), &blob[HEADER_LEN..])
        .map_err(|_| "the cache key password was not accepted".to_string())?;
    if plain.len() != KEY_LEN {
        return Err("wrapped cache key is not 32 bytes".to_string());
    }
    let mut key = [0u8; KEY_LEN];
    key.copy_from_slice(&plain);
    Ok(key)
}

/// Password for a wrap that already exists.
#[cfg(unix)]
pub(crate) fn prompt_existing() -> Result<zeroize::Zeroizing<String>, String> {
    prompt("Password for the dqlrs cache key: ")
}

/// Password for a new wrap, typed twice.
#[cfg(unix)]
pub(crate) fn prompt_new() -> Result<zeroize::Zeroizing<String>, String> {
    let first = prompt("New password for the dqlrs cache key: ")?;
    let second = prompt("Again: ")?;
    if first.as_str() != second.as_str() {
        return Err("the cache key passwords did not match".to_string());
    }
    Ok(first)
}

#[cfg(unix)]
fn prompt(text: &str) -> Result<zeroize::Zeroizing<String>, String> {
    let mut tty = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .map_err(|_| "there is no terminal to ask for the cache key password".to_string())?;
    write!(tty, "{text}").map_err(|err| err.to_string())?;
    tty.flush().map_err(|err| err.to_string())?;
    let line = read_hidden(&mut tty)?;
    check_passphrase(&line)?;
    Ok(zeroize::Zeroizing::new(line))
}

#[cfg(unix)]
fn read_hidden(tty: &mut std::fs::File) -> Result<String, String> {
    use std::os::fd::AsRawFd;
    let fd = tty.as_raw_fd();
    let mut old = std::mem::MaybeUninit::<libc::termios>::uninit();
    if unsafe { libc::tcgetattr(fd, old.as_mut_ptr()) } != 0 {
        return Err("the terminal could not hide the cache key password".to_string());
    }
    let old = unsafe { old.assume_init() };
    let mut hidden = old;
    hidden.c_lflag &= !libc::ECHO;
    hidden.c_lflag |= libc::ECHONL;
    if unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &hidden) } != 0 {
        return Err("the terminal could not hide the cache key password".to_string());
    }
    let restored = Echo(fd, old);
    let mut line = String::new();
    std::io::BufReader::new(&mut *tty)
        .read_line(&mut line)
        .map_err(|err| err.to_string())?;
    drop(restored);
    if line.ends_with('\n') {
        line.pop();
    }
    if line.ends_with('\r') {
        line.pop();
    }
    Ok(line)
}

#[cfg(unix)]
struct Echo(i32, libc::termios);

#[cfg(unix)]
impl Drop for Echo {
    fn drop(&mut self) {
        unsafe {
            libc::tcsetattr(self.0, libc::TCSAFLUSH, &self.1);
        }
    }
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
        assert!(kdf.m_kib >= 19 * 1024);
        assert!(kdf.t >= 2);
        assert_eq!(kdf.p, 1);
    }

    #[test]
    fn the_wrap_file_name_is_not_the_raw_key_file() {
        assert_eq!(WRAP_FILE, "cache.key.wrap");
        assert_ne!(WRAP_FILE, "cache.key");
    }
}
