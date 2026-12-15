//! Unlocking the password-wrapped cache key.
//!
//! The key is stored only as `key_wrap` ciphertext. That blob goes in the OS store (the login
//! keychain, the Secret Service, or a DPAPI-protected file on Windows), with a file in the dqlrs
//! config folder as the fallback. The blob is useless without the password, so the store only
//! keeps it out of the way.
//!
//! Who may ask for the password is set once per process with [`set_prompt_mode`]: the CLI and
//! REPL ask at the terminal, `dqlrs web` asks in the browser, and everything else (MCP over
//! stdio, the notebook, `--serve`) never asks and runs without caches.

use std::fs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};

use zeroize::Zeroizing;

use super::{
    announce, decode_hex_vec, default_key_file, encode_hex, key_from_exact, keychain_delete,
    keychain_lookup, keychain_lookup_text, keychain_store_text, lock, login_keychain_present,
    os_store, random_key, secret_clear, secret_lookup, secret_lookup_text, secret_store_text,
    KeyState, SecretId, Store, CACHE_SECRET, KEY, KEY_LEN,
};
use crate::key_wrap;

const WRAP_SERVICE: &str = "dqlrs-cache-key-wrap";
const WRAP_KIND: &str = "cache-key-wrap";
const WRAP_LABEL: &str = "dqlrs cache key (password-wrapped)";
const WRAP_NOUN: &str = "wrapped cache key";
/// Held while deciding whether to create a key, so two first runs can't each make one.
const LOCK_FILE: &str = "cache.key.lock";
const TRIES: usize = 3;
/// A wrap appeared between choosing a new password and saving it.
const ANOTHER_PROCESS: &str =
    "another dqlrs process set the cache key password first; enter that password";

/// Who may ask for the cache key password in this process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PromptMode {
    /// Nothing asks. Caches are off unless the key is already unlocked.
    Never = 0,
    /// Ask at the terminal the first time the cache is needed.
    Terminal = 1,
    /// Wait for the `dqlrs web` unlock form.
    Browser = 2,
}

static MODE: AtomicU8 = AtomicU8::new(PromptMode::Never as u8);

/// Set once at startup, before the session first touches the cache.
pub(crate) fn set_prompt_mode(mode: PromptMode) {
    MODE.store(mode as u8, Ordering::SeqCst);
}

fn prompt_mode() -> PromptMode {
    match MODE.load(Ordering::SeqCst) {
        1 => PromptMode::Terminal,
        2 => PromptMode::Browser,
        _ => PromptMode::Never,
    }
}

/// What the `dqlrs web` page shows about the key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum KeyStatus {
    Unlocked,
    /// A wrapped key exists: ask for its password.
    Locked,
    /// No key yet: ask for a new password.
    New,
    /// A readable key from an older version exists: ask for a new password to wrap it.
    Upgrade,
    /// Nothing can be unlocked, and why.
    Off(String),
}

/// `DQLRS_NO_CACHE_PROMPT=1`: never ask, and run without the disk caches. Release builds honor
/// it too, since it only turns something off. Scripts and test harnesses that run dqlrs under a
/// terminal set it so nothing waits for a password.
pub(super) fn prompt_disabled_by_env() -> bool {
    std::env::var_os("DQLRS_NO_CACHE_PROMPT").is_some_and(|value| !value.is_empty() && value != "0")
}

/// Whether a prompt could unlock the key in this process. It never prompts itself.
pub(super) fn can_ask() -> bool {
    can_ask_with(
        prompt_disabled_by_env(),
        prompt_mode(),
        std::io::stdin().is_terminal(),
    )
}

fn can_ask_with(disabled: bool, mode: PromptMode, stdin_is_terminal: bool) -> bool {
    if disabled {
        return false;
    }
    match mode {
        PromptMode::Never => false,
        PromptMode::Browser => true,
        PromptMode::Terminal => stdin_is_terminal,
    }
}

/// The first `cache_key` call in a process lands here.
pub(super) fn load(secret: &SecretId) -> KeyState {
    if prompt_disabled_by_env() {
        return KeyState::Off("DQLRS_NO_CACHE_PROMPT is set".to_string());
    }
    match prompt_mode() {
        PromptMode::Never => {
            KeyState::Off("nothing can ask for the cache key password here".to_string())
        }
        PromptMode::Browser => KeyState::Locked,
        PromptMode::Terminal => {
            if !std::io::stdin().is_terminal() {
                return KeyState::Off(
                    "stdin is not a terminal, so the cache key password cannot be asked for"
                        .to_string(),
                );
            }
            match terminal_unlock(secret, &Places::current()) {
                Ok(keys) => KeyState::Unlocked(keys),
                Err(err) => KeyState::Failed(err),
            }
        }
    }
}

fn terminal_unlock(secret: &SecretId, places: &Places) -> Result<key_wrap::Keys, String> {
    if let Some(blob) = places.find_wrap()? {
        return unlock_at_terminal(&blob);
    }
    if places.find_legacy(secret)?.is_some() {
        warn("dqlrs now keeps its cache key behind a password. Choose one to keep using the caches you have; until it is saved, they can't be read.");
    } else {
        warn("dqlrs encrypts its workspace caches with a key kept behind a password. Choose one.");
    }
    // Ask first: the lock is never held while someone types, so a prompt left open can't block
    // other dqlrs processes.
    let password = ask_new_password()?;
    let guard = places.lock()?;
    if let Some(blob) = places.find_wrap()? {
        drop(guard);
        if let Ok(keys) = key_wrap::open_keys(&blob, &password) {
            return Ok(keys);
        }
        warn("Another dqlrs process set the cache key password while you were choosing one. Enter that password.");
        return unlock_at_terminal(&blob);
    }
    // Looked for again under the lock, so the old key another process just wrapped (and
    // deleted) isn't mistaken for missing.
    let legacy = places.find_legacy(secret)?;
    create(secret, places, legacy, &password)
}

/// Ask for the password of an existing wrap, up to [`TRIES`] times.
fn unlock_at_terminal(blob: &[u8]) -> Result<key_wrap::Keys, String> {
    for attempt in 1..=TRIES {
        let password = key_wrap::prompt("Password for the dqlrs cache key: ")?;
        match key_wrap::open_keys(blob, &password) {
            Ok(keys) => return Ok(keys),
            Err(err) if err == key_wrap::WRONG_PASSWORD && attempt < TRIES => {
                warn("That password didn't unlock the cache. Try again.");
            }
            Err(err) => return Err(err),
        }
    }
    Err(key_wrap::WRONG_PASSWORD.to_string())
}

fn ask_new_password() -> Result<Zeroizing<String>, String> {
    for _ in 0..TRIES {
        let first = key_wrap::prompt("New password for the dqlrs cache key: ")?;
        if let Some(problem) = key_wrap::new_password_problem(&first) {
            warn(&format!("{problem}."));
            continue;
        }
        let second = key_wrap::prompt("Type it again: ")?;
        if first.as_str() != second.as_str() {
            warn("The two passwords did not match.");
            continue;
        }
        return Ok(first);
    }
    Err("no cache key password was chosen".to_string())
}

/// Wrap the old readable keys, or a new one, store the wrap, then delete the readable copies.
///
/// Call with [`Places::lock`] held, after looking for a wrap again, so two processes can't both
/// create one.
fn create(
    secret: &SecretId,
    places: &Places,
    legacy: Option<Legacy>,
    password: &str,
) -> Result<key_wrap::Keys, String> {
    let keys: key_wrap::Keys = match &legacy {
        Some(old) => old.keys.clone(),
        None => vec![Zeroizing::new(random_key()?)],
    };
    let plain: Zeroizing<Vec<[u8; KEY_LEN]>> =
        Zeroizing::new(keys.iter().map(|key| **key).collect());
    let blob = key_wrap::seal_keys(&plain, password, kdf())?;
    let place = places.store_wrap(&blob)?;
    match legacy {
        Some(old) => {
            let several = old.keys.len() > 1;
            old.forget(secret);
            note(&format!(
                "wrapped the {} with your password and saved it in {place}. The readable copy was deleted.",
                secret.noun
            ));
            if several {
                note("dqlrs had made more than one cache key; all of them are wrapped, so caches sealed with any of them stay readable.");
            }
        }
        None => announce(secret, &place),
    }
    Ok(keys)
}

/// The page's view of the key. It never prompts.
pub(crate) fn status() -> KeyStatus {
    // The first call settles the process state, as a cache read would.
    let state = {
        let slot = lock(&KEY);
        slot.clone()
    };
    let state = match state {
        Some(state) => state,
        None => {
            let _ = super::cache_key();
            match lock(&KEY).clone() {
                Some(state) => state,
                None => KeyState::Locked,
            }
        }
    };
    match state {
        KeyState::Unlocked(_) => return KeyStatus::Unlocked,
        KeyState::Off(err) | KeyState::Failed(err) => return KeyStatus::Off(err),
        KeyState::Locked => {}
    }
    let places = Places::current();
    match places.find_wrap() {
        Ok(Some(_)) => KeyStatus::Locked,
        Ok(None) => match places.find_legacy(&CACHE_SECRET) {
            Ok(Some(_)) => KeyStatus::Upgrade,
            Ok(None) => KeyStatus::New,
            Err(err) => KeyStatus::Off(err),
        },
        Err(err) => KeyStatus::Off(err),
    }
}

/// What [`unlock_with_password`] did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum UnlockError {
    /// Another process set a password first; the page should ask for that one.
    AnotherProcess,
    Other(String),
}

impl std::fmt::Display for UnlockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AnotherProcess => f.write_str(ANOTHER_PROCESS),
            Self::Other(err) => f.write_str(err),
        }
    }
}

impl From<String> for UnlockError {
    fn from(err: String) -> Self {
        Self::Other(err)
    }
}

/// The `dqlrs web` unlock form: open the wrap with `password`, or create one with it.
///
/// `choosing` is true when the page asked for a new password. If a wrap exists by then, another
/// process set a password first, and the page is told to ask for that one.
pub(crate) fn unlock_with_password(password: &str, choosing: bool) -> Result<(), UnlockError> {
    let mut slot = lock(&KEY);
    match slot.as_ref() {
        Some(KeyState::Unlocked(_)) => return Ok(()),
        Some(KeyState::Off(err)) => return Err(UnlockError::Other(err.clone())),
        _ => {}
    }
    let places = Places::current();
    let keys = match places.find_wrap()? {
        Some(blob) => match key_wrap::open_keys(&blob, password) {
            Ok(keys) => keys,
            Err(_) if choosing => return Err(UnlockError::AnotherProcess),
            Err(err) => return Err(UnlockError::Other(err)),
        },
        None => {
            if let Some(problem) = key_wrap::new_password_problem(password) {
                return Err(UnlockError::Other(problem));
            }
            let _guard = places.lock()?;
            match places.find_wrap()? {
                Some(blob) => {
                    key_wrap::open_keys(&blob, password).map_err(|_| UnlockError::AnotherProcess)?
                }
                None => {
                    let legacy = places.find_legacy(&CACHE_SECRET)?;
                    create(&CACHE_SECRET, &places, legacy, password)?
                }
            }
        }
    };
    *slot = Some(KeyState::Unlocked(keys));
    Ok(())
}

/// What the REPL `unlock` command did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Retry {
    Unlocked,
    AlreadyUnlocked,
}

/// The REPL `unlock` command: ask at the terminal again after a failed prompt.
///
/// It never turns caches on where they are off on purpose: with `DQLRS_NO_CACHE_PROMPT`, without
/// a terminal, or in a mode that never asks.
pub(crate) fn retry_terminal_unlock() -> Result<Retry, String> {
    if prompt_disabled_by_env() {
        return Err(
            "DQLRS_NO_CACHE_PROMPT is set, so dqlrs does not ask for the cache key password"
                .to_string(),
        );
    }
    if prompt_mode() != PromptMode::Terminal || !std::io::stdin().is_terminal() {
        return Err("nothing here can ask for the cache key password".to_string());
    }
    let mut slot = lock(&KEY);
    match slot.as_ref() {
        Some(KeyState::Unlocked(_)) => return Ok(Retry::AlreadyUnlocked),
        Some(KeyState::Off(err)) => return Err(err.clone()),
        _ => {}
    }
    match terminal_unlock(&CACHE_SECRET, &Places::current()) {
        Ok(keys) => {
            *slot = Some(KeyState::Unlocked(keys));
            Ok(Retry::Unlocked)
        }
        Err(err) => {
            *slot = Some(KeyState::Failed(err.clone()));
            Err(err)
        }
    }
}

/// Debug builds with `DQLRS_CACHE_WRAP_FILE` set use a cheap Argon2 so tests stay fast.
fn kdf() -> key_wrap::Kdf {
    #[cfg(debug_assertions)]
    if wrap_override().is_some() {
        return key_wrap::Kdf {
            m_kib: 8,
            t: 1,
            p: 1,
        };
    }
    key_wrap::production()
}

/// Debug and test builds only: keep the wrap in this file and never touch an OS store.
fn wrap_override() -> Option<PathBuf> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var_os("DQLRS_CACHE_WRAP_FILE")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

/// Where the wrap and the older readable key are looked for.
struct Places {
    store: Store,
    /// The wrap file: the fallback, or on Windows the DPAPI store itself.
    file: PathBuf,
    /// The OS store an older version kept the readable key in, if any.
    legacy_store: Option<Store>,
    /// The readable key file older versions wrote when a store failed.
    legacy_file: PathBuf,
}

impl Places {
    fn current() -> Self {
        if let Some(file) = wrap_override() {
            let legacy_file = file
                .parent()
                .unwrap_or(Path::new("."))
                .join(CACHE_SECRET.file_name);
            return Self {
                store: Store::File,
                file,
                legacy_store: None,
                legacy_file,
            };
        }
        let store = os_store();
        Self {
            store,
            file: wrap_file_path(),
            legacy_store: Some(store),
            legacy_file: default_key_file(CACHE_SECRET.file_name),
        }
    }

    /// Take the lock that guards creating a key. It is released when the file is dropped, and by
    /// the OS if the process dies.
    fn lock(&self) -> Result<fs::File, String> {
        let path = self.file.with_file_name(LOCK_FILE);
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                super::ensure_owner_dir(parent)
                    .map_err(|err| format!("{}: {err}", parent.display()))?;
            }
        }
        let mut options = fs::OpenOptions::new();
        options.create(true).write(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options
            .open(&path)
            .map_err(|err| format!("{}: {err}", path.display()))?;
        file.lock()
            .map_err(|err| format!("could not lock {}: {err}", path.display()))?;
        Ok(file)
    }

    fn find_wrap(&self) -> Result<Option<Vec<u8>>, String> {
        let stored = match self.store {
            Store::Keychain if keychain_ready() => keychain_lookup_text(WRAP_SERVICE, WRAP_NOUN),
            Store::SecretService => secret_lookup_text(WRAP_KIND, WRAP_NOUN),
            _ => Ok(None),
        };
        let file = read_wrap_file(&self.file)?;
        pick_wrap(stored, file)
    }

    /// Store `blob`, and say where it went.
    fn store_wrap(&self, blob: &[u8]) -> Result<String, String> {
        let hex = Zeroizing::new(encode_hex(blob));
        let stored = match self.store {
            Store::Keychain if keychain_ready() => Some(
                keychain_store_text(WRAP_SERVICE, WRAP_NOUN, &hex)
                    .map(|()| "the login keychain".to_string()),
            ),
            Store::SecretService => Some(
                secret_store_text(WRAP_KIND, WRAP_LABEL, WRAP_NOUN, &hex)
                    .map(|()| "the desktop secret service".to_string()),
            ),
            _ => None,
        };
        match stored {
            Some(Ok(place)) => {
                // A fallback file from an earlier run would only be confusing now.
                let _ = fs::remove_file(&self.file);
                return Ok(place);
            }
            Some(Err(err)) => warn(&format!(
                "dqlrs cache key: {err}; saving the wrapped key in a file instead"
            )),
            None => {}
        }
        write_wrap_file(&self.file, blob, self.store).map_err(|err| err.to_string())?;
        Ok(self.file.display().to_string())
    }

    /// The readable keys an older version stored, if any: the store's first, then the file's
    /// when it differs. Older versions could leave a different key in the file when the store
    /// timed out, and caches sealed with either must stay readable.
    fn find_legacy(&self, secret: &SecretId) -> Result<Option<Legacy>, String> {
        let mut keys: key_wrap::Keys = Vec::new();
        let mut places = Vec::new();
        match self.legacy_store {
            Some(Store::Keychain) if keychain_ready() => {
                if let Some(found) = keychain_lookup(secret.keychain_service, secret.noun)? {
                    keys.push(Zeroizing::new(found));
                    places.push(OldPlace::Keychain);
                }
            }
            Some(Store::SecretService) => {
                if let Some(found) = secret_lookup(secret.kind, secret.noun)? {
                    keys.push(Zeroizing::new(found));
                    places.push(OldPlace::SecretService);
                }
            }
            Some(Store::Dpapi) => {
                if let Some((found, path)) = legacy_dpapi_key(secret)? {
                    keys.push(Zeroizing::new(found));
                    places.push(OldPlace::File(path));
                }
            }
            _ => {}
        }
        if let Ok(bytes) = fs::read(&self.legacy_file) {
            let bytes = Zeroizing::new(bytes);
            if let Ok(found) = key_from_exact(&bytes, "", secret.noun) {
                if keys.iter().all(|key| **key != found) {
                    keys.push(Zeroizing::new(found));
                }
                places.push(OldPlace::File(self.legacy_file.clone()));
            }
        }
        if keys.is_empty() {
            return Ok(None);
        }
        Ok(Some(Legacy { keys, places }))
    }
}

/// The store's answer wins. When the store fails, a fallback file still opens; with no file the
/// error stands, so a store that is merely unreachable never leads to a second, different key.
fn pick_wrap(
    stored: Result<Option<Zeroizing<String>>, String>,
    file: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, String> {
    match stored {
        Ok(Some(text)) => decode_hex_vec(&text, WRAP_NOUN).map(Some),
        Ok(None) => Ok(file),
        Err(err) => match file {
            Some(bytes) => Ok(Some(bytes)),
            None => Err(err),
        },
    }
}

fn keychain_ready() -> bool {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    login_keychain_present(home.as_deref())
}

#[cfg(target_os = "windows")]
fn wrap_file_path() -> PathBuf {
    super::dpapi_key_path(key_wrap::WRAP_FILE)
}

#[cfg(not(target_os = "windows"))]
fn wrap_file_path() -> PathBuf {
    default_key_file(key_wrap::WRAP_FILE)
}

/// A wrap file is the raw `key_wrap` blob, or on Windows that blob protected with DPAPI.
fn read_wrap_file(path: &Path) -> Result<Option<Vec<u8>>, String> {
    if !path.is_file() {
        return Ok(None);
    }
    let bytes = fs::read(path).map_err(|err| format!("{}: {err}", path.display()))?;
    if key_wrap::is_wrap(&bytes) {
        return Ok(Some(bytes));
    }
    #[cfg(target_os = "windows")]
    {
        super::dpapi_unprotect(&bytes, WRAP_NOUN).map(Some)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err(format!("{} is not a wrapped cache key", path.display()))
    }
}

fn write_wrap_file(path: &Path, blob: &[u8], store: Store) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    if store == Store::Dpapi {
        if let Ok(protected) = super::dpapi_protect(blob, WRAP_NOUN) {
            return super::write_private(path, &protected);
        }
    }
    let _ = store;
    super::write_private(path, blob)
}

#[cfg(target_os = "windows")]
fn legacy_dpapi_key(secret: &SecretId) -> Result<Option<([u8; KEY_LEN], PathBuf)>, String> {
    let path = super::dpapi_key_path(secret.file_name);
    if !path.is_file() {
        return Ok(None);
    }
    let blob = fs::read(&path).map_err(|err| err.to_string())?;
    let raw = Zeroizing::new(super::dpapi_unprotect(&blob, secret.noun)?);
    let key = key_from_exact(&raw, &path.display().to_string(), secret.noun)?;
    Ok(Some((key, path)))
}

#[cfg(not(target_os = "windows"))]
fn legacy_dpapi_key(_secret: &SecretId) -> Result<Option<([u8; KEY_LEN], PathBuf)>, String> {
    Ok(None)
}

/// The readable keys from an older version, and every place they were found.
struct Legacy {
    keys: key_wrap::Keys,
    places: Vec<OldPlace>,
}

enum OldPlace {
    Keychain,
    SecretService,
    File(PathBuf),
}

impl Legacy {
    fn forget(self, secret: &SecretId) {
        for place in self.places {
            let result = match place {
                OldPlace::Keychain => keychain_delete(secret.keychain_service),
                OldPlace::SecretService => secret_clear(secret.kind),
                OldPlace::File(path) => fs::remove_file(&path).map_err(|err| err.to_string()),
            };
            if let Err(err) = result {
                warn(&format!(
                    "dqlrs cache key: could not delete the old readable copy ({err})"
                ));
            }
        }
    }
}

fn warn(text: &str) {
    eprintln!("{}", crate::style::Style::stderr().warn(text));
}

fn note(text: &str) {
    eprintln!("{}", crate::style::Style::stderr().dim(text));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file_places(dir: &Path) -> Places {
        Places {
            store: Store::File,
            file: dir.join(key_wrap::WRAP_FILE),
            legacy_store: None,
            legacy_file: dir.join("cache.key"),
        }
    }

    #[test]
    fn a_new_key_is_wrapped_into_the_file_store_and_opens_with_its_password() {
        let dir = tempfile::tempdir().unwrap();
        let places = file_places(dir.path());
        assert!(places.find_wrap().unwrap().is_none());
        assert!(places.find_legacy(&CACHE_SECRET).unwrap().is_none());
        let keys = create(&CACHE_SECRET, &places, None, "correct horse").unwrap();
        assert_eq!(keys.len(), 1);
        let key = *keys[0];
        let blob = places.find_wrap().unwrap().expect("wrap stored");
        assert!(blob.windows(KEY_LEN).all(|window| window != key));
        assert_eq!(key_wrap::open(&blob, "correct horse").unwrap(), key);
        assert!(key_wrap::open(&blob, "wrong horse").is_err());
        #[cfg(unix)]
        assert_eq!(super::super::mode_bits(&places.file), 0o600);
    }

    #[test]
    fn an_old_readable_key_is_wrapped_and_its_file_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let places = file_places(dir.path());
        let old = [0x5au8; KEY_LEN];
        fs::write(&places.legacy_file, old).unwrap();
        let legacy = places
            .find_legacy(&CACHE_SECRET)
            .unwrap()
            .expect("old key found");
        let keys = create(&CACHE_SECRET, &places, Some(legacy), "correct horse").unwrap();
        assert_eq!(*keys[0], old, "the caches stay readable");
        assert!(!places.legacy_file.exists(), "the readable copy is gone");
        let blob = places.find_wrap().unwrap().unwrap();
        assert_eq!(key_wrap::open(&blob, "correct horse").unwrap(), old);
    }

    #[test]
    fn every_distinct_old_key_is_wrapped_and_the_first_stays_current() {
        let dir = tempfile::tempdir().unwrap();
        let places = file_places(dir.path());
        let from_store = [0x11u8; KEY_LEN];
        let from_file = [0x22u8; KEY_LEN];
        let legacy = Legacy {
            keys: vec![Zeroizing::new(from_store), Zeroizing::new(from_file)],
            places: Vec::new(),
        };
        let keys = create(&CACHE_SECRET, &places, Some(legacy), "correct horse").unwrap();
        assert_eq!(*keys[0], from_store);
        let blob = places.find_wrap().unwrap().unwrap();
        let opened = key_wrap::open_keys(&blob, "correct horse").unwrap();
        assert_eq!(opened.len(), 2);
        assert_eq!(*opened[0], from_store);
        assert_eq!(*opened[1], from_file);
    }

    #[test]
    fn the_same_old_key_in_two_places_is_wrapped_once() {
        let dir = tempfile::tempdir().unwrap();
        let places = file_places(dir.path());
        let old = [0x33u8; KEY_LEN];
        fs::write(&places.legacy_file, old).unwrap();
        let legacy = places.find_legacy(&CACHE_SECRET).unwrap().unwrap();
        assert_eq!(legacy.keys.len(), 1);
    }

    #[test]
    fn the_create_lock_is_held_until_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let places = file_places(dir.path());
        let held = places.lock().unwrap();
        let other = fs::OpenOptions::new()
            .write(true)
            .open(dir.path().join(LOCK_FILE))
            .unwrap();
        assert!(other.try_lock().is_err(), "a second holder waits");
        drop(held);
        assert!(other.try_lock().is_ok(), "released when dropped");
    }

    #[test]
    fn a_second_creator_finds_the_first_wrap_under_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let places = std::sync::Arc::new(file_places(dir.path()));
        let first = {
            let places = std::sync::Arc::clone(&places);
            std::thread::spawn(move || {
                let _guard = places.lock().unwrap();
                match places.find_wrap().unwrap() {
                    Some(blob) => key_wrap::open_keys(&blob, "first password")
                        .ok()
                        .map(|k| *k[0]),
                    None => create(&CACHE_SECRET, &places, None, "first password")
                        .ok()
                        .map(|k| *k[0]),
                }
            })
        };
        let second = {
            let places = std::sync::Arc::clone(&places);
            std::thread::spawn(move || {
                let _guard = places.lock().unwrap();
                match places.find_wrap().unwrap() {
                    Some(blob) => key_wrap::open_keys(&blob, "first password")
                        .ok()
                        .map(|k| *k[0]),
                    None => create(&CACHE_SECRET, &places, None, "first password")
                        .ok()
                        .map(|k| *k[0]),
                }
            })
        };
        let (a, b) = (
            first.join().unwrap().unwrap(),
            second.join().unwrap().unwrap(),
        );
        assert_eq!(a, b, "both processes end with the one key that was saved");
    }

    #[test]
    fn a_legacy_file_of_the_wrong_length_is_not_an_old_key() {
        let dir = tempfile::tempdir().unwrap();
        let places = file_places(dir.path());
        fs::write(&places.legacy_file, b"not a key").unwrap();
        assert!(places.find_legacy(&CACHE_SECRET).unwrap().is_none());
        assert!(places.legacy_file.exists());
    }

    #[test]
    fn a_file_that_is_not_a_wrap_is_an_error_not_a_new_key() {
        let dir = tempfile::tempdir().unwrap();
        let places = file_places(dir.path());
        fs::write(&places.file, b"garbage").unwrap();
        #[cfg(not(target_os = "windows"))]
        assert!(places.find_wrap().is_err());
    }

    #[test]
    fn the_store_answer_wins_and_a_failed_store_needs_a_file() {
        let blob = vec![1u8, 2, 3];
        let hex = Zeroizing::new(encode_hex(&[9u8, 8]));
        assert_eq!(
            pick_wrap(Ok(Some(hex)), Some(blob.clone())).unwrap(),
            Some(vec![9, 8])
        );
        assert_eq!(
            pick_wrap(Ok(None), Some(blob.clone())).unwrap(),
            Some(blob.clone())
        );
        assert_eq!(pick_wrap(Ok(None), None).unwrap(), None);
        assert_eq!(
            pick_wrap(Err("store down".to_string()), Some(blob.clone())).unwrap(),
            Some(blob)
        );
        assert_eq!(
            pick_wrap(Err("store down".to_string()), None).unwrap_err(),
            "store down"
        );
    }

    #[test]
    fn caches_are_skipped_when_nothing_can_ask() {
        // MCP over stdio, --serve, and the notebook.
        assert!(!can_ask_with(false, PromptMode::Never, true));
        // The CLI with piped stdin.
        assert!(!can_ask_with(false, PromptMode::Terminal, false));
        // DQLRS_NO_CACHE_PROMPT wins in every mode.
        assert!(!can_ask_with(true, PromptMode::Terminal, true));
        assert!(!can_ask_with(true, PromptMode::Browser, true));
        // A terminal, or the dqlrs web page, can still ask on first use.
        assert!(can_ask_with(false, PromptMode::Terminal, true));
        assert!(can_ask_with(false, PromptMode::Browser, false));
    }

    #[test]
    fn the_prompt_mode_defaults_to_never() {
        assert_eq!(PromptMode::Never as u8, 0);
        assert_eq!(
            match 0u8 {
                1 => PromptMode::Terminal,
                2 => PromptMode::Browser,
                _ => PromptMode::Never,
            },
            PromptMode::Never
        );
    }
}
