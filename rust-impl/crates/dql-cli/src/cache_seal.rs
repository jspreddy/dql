//! AES-256-GCM for the table cache and the query-result cache.
//!
//! A sealed file is a version byte, a 12-byte nonce, then ciphertext and the
//! 16-byte tag. Byte `0x7b` (`{`) is plaintext JSON from before sealing and is
//! rewritten in place. Authentication failure is a cache miss.
//!
//! The 32-byte key is per OS user and it does not live next to the cache files.
//!
//! The system stores ask the person at the computer before the key is read or written: Touch ID
//! or the login password on macOS, Windows Hello on Windows, and the password of a locked
//! keyring collection on a Linux desktop. A session that cannot answer runs without caches.
//!
//! Older versions kept the MCP token as a second raw item in these stores. `api_token` now keeps
//! only its hash; [`LegacyApiToken`] reads the old item once so it can be hashed, then deletes it.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use zeroize::Zeroizing;

const VERSION: u8 = 1;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
const MIN_LEN: usize = 1 + NONCE_LEN + TAG_LEN;
const KEY_LEN: usize = 32;
const STORE_TIMEOUT: Duration = Duration::from_secs(3);

const SECRET_SERVICE: &str = "dqlrs";
const KEYCHAIN_ACCOUNT: &str = "dqlrs";

struct SecretId {
    noun: &'static str,
    /// Debug and test builds only: a file path that overrides the store.
    #[cfg_attr(not(any(test, debug_assertions)), allow(dead_code))]
    env_var: &'static str,
    file_name: &'static str,
    kind: &'static str,
    /// Where older versions kept it on macOS; moved once, then deleted.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    keychain_service: &'static str,
    /// The macOS item that only dqlrs can read without a keychain prompt.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    protected_service: &'static str,
    label: &'static str,
    lost: &'static str,
}

const CACHE_SECRET: SecretId = SecretId {
    noun: "cache key",
    env_var: "DQLRS_CACHE_KEY_FILE",
    file_name: "cache.key",
    kind: "cache-key",
    keychain_service: "dqlrs-cache-key",
    protected_service: "dqlrs-cache-key-protected",
    label: "dqlrs cache key",
    lost: "Losing it makes cached table definitions and query history unreadable.",
};

/// Where older versions kept the raw MCP token. Read once to hash it, then deleted.
const LEGACY_API_TOKEN: LegacyId = LegacyId {
    noun: "api token",
    file_name: "api-token",
    kind: "api-token",
    keychain_service: "dqlrs-api-token",
};

struct LegacyId {
    noun: &'static str,
    file_name: &'static str,
    kind: &'static str,
    keychain_service: &'static str,
}

/// `secret-tool` and `security` are run from these system folders only, never from `PATH`, so a
/// program earlier on `PATH` cannot answer for them.
const SECRET_TOOL_DIRS: &[&str] = &["/usr/bin", "/bin", "/run/current-system/sw/bin"];
const SECURITY_TOOL: &str = "/usr/bin/security";

/// The process key, or why it could not be had. A failure is kept too, so a dismissed prompt
/// is not asked again for every cache read in the same process.
static KEY: Mutex<Option<Result<[u8; KEY_LEN], String>>> = Mutex::new(None);
static KEY_ERROR_LOGGED: AtomicBool = AtomicBool::new(false);
static FILE_KEY: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Store {
    File,
    SecretService,
    Keychain,
    Dpapi,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|err| err.into_inner())
}

/// The process key. The first call loads or creates it. Later calls reuse it.
pub(crate) fn cache_key() -> Result<[u8; KEY_LEN], String> {
    let mut slot = lock(&KEY);
    if let Some(found) = slot.as_ref() {
        return found.clone();
    }
    let found = load_platform_key(&CACHE_SECRET);
    if let Err(err) = &found {
        if !KEY_ERROR_LOGGED.swap(true, Ordering::Relaxed) {
            eprintln!(
                "{}",
                crate::style::Style::stderr().warn(&format!(
                    "dqlrs cache key: {err}; caches are off for this run"
                ))
            );
        }
    }
    *slot = Some(found.clone());
    found
}

fn load_platform_key(secret: &SecretId) -> Result<[u8; KEY_LEN], String> {
    // Debug and test builds only. A release build never takes a key path from its environment,
    // which anything that starts dqlrs could set.
    #[cfg(any(test, debug_assertions))]
    if let Some(path) = std::env::var_os(secret.env_var) {
        if !path.is_empty() {
            return load_or_create_file(Path::new(&path), secret);
        }
    }
    if cfg!(test) {
        return load_or_create_file(&test_key_path(secret.file_name), secret);
    }
    load_os_key(secret)
}

fn test_key_path(file_name: &str) -> PathBuf {
    std::env::temp_dir()
        .join(format!("dqlrs-test-key-{}", std::process::id()))
        .join(file_name)
}

/// A file in the dqlrs config folder: `$XDG_CONFIG_HOME/dqlrs` or `~/.config/dqlrs`, or
/// `%LOCALAPPDATA%\dqlrs` on Windows. Tests use a folder of their own.
pub(crate) fn config_file(file_name: &str) -> PathBuf {
    if cfg!(test) {
        return test_key_path(file_name);
    }
    #[cfg(target_os = "windows")]
    {
        dpapi_key_path(file_name)
    }
    #[cfg(not(target_os = "windows"))]
    {
        default_key_file(file_name)
    }
}

fn os_store() -> Store {
    select_store(
        current_os(),
        is_wsl(),
        std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some(),
        secret_tool().is_some(),
    )
}

/// The MCP token as older versions stored it: a raw item in the cache key's store.
pub(crate) struct LegacyApiToken {
    token: Zeroizing<String>,
    place: LegacyPlace,
}

enum LegacyPlace {
    File(PathBuf),
    SecretService,
    Keychain,
}

impl LegacyApiToken {
    /// The old token, if a store still holds it. Nothing is created. A store that fails to
    /// answer is reported and skipped; the caller then makes a new token.
    pub(crate) fn find() -> Option<Self> {
        if cfg!(test) {
            return None;
        }
        let found = match os_store() {
            Store::SecretService => secret_lookup(LEGACY_API_TOKEN.kind, LEGACY_API_TOKEN.noun)
                .map(|key| key.map(|key| (key, LegacyPlace::SecretService))),
            Store::Keychain => {
                let home = std::env::var_os("HOME").map(PathBuf::from);
                if login_keychain_present(home.as_deref()) {
                    keychain_lookup(LEGACY_API_TOKEN.keychain_service, LEGACY_API_TOKEN.noun)
                        .map(|key| key.map(|key| (key, LegacyPlace::Keychain)))
                } else {
                    Ok(None)
                }
            }
            Store::Dpapi => legacy_dpapi(),
            Store::File => Ok(None),
        };
        let found = match found {
            Ok(Some(found)) => Some(found),
            Ok(None) => None,
            Err(err) => {
                eprintln!(
                    "{}",
                    crate::style::Style::stderr().warn(&format!(
                        "dqlrs MCP token: could not read the old token ({err}); making a new one"
                    ))
                );
                None
            }
        };
        // Every store fell back to this file when it could not be used.
        let found = found.or_else(|| {
            let path = default_key_file(LEGACY_API_TOKEN.file_name);
            legacy_file(&path).map(|key| (key, LegacyPlace::File(path)))
        });
        found.map(|(key, place)| Self {
            token: Zeroizing::new(encode_hex(&key)),
            place,
        })
    }
}

impl crate::api_token::Legacy for LegacyApiToken {
    fn token(&self) -> &str {
        &self.token
    }

    fn forget(self) -> Result<(), String> {
        match self.place {
            LegacyPlace::File(path) => fs::remove_file(&path).map_err(|err| err.to_string()),
            LegacyPlace::SecretService => secret_clear(LEGACY_API_TOKEN.kind),
            LegacyPlace::Keychain => keychain_delete(LEGACY_API_TOKEN.keychain_service),
        }
    }
}

/// A raw 32-byte file, as the file store wrote it. Anything else is left alone.
fn legacy_file(path: &Path) -> Option<[u8; KEY_LEN]> {
    let bytes = Zeroizing::new(fs::read(path).ok()?);
    key_from_exact(&bytes, "", LEGACY_API_TOKEN.noun).ok()
}

#[cfg(target_os = "windows")]
fn legacy_dpapi() -> Result<Option<([u8; KEY_LEN], LegacyPlace)>, String> {
    let path = dpapi_key_path(LEGACY_API_TOKEN.file_name);
    if !path.is_file() {
        return Ok(None);
    }
    let blob = fs::read(&path).map_err(|err| err.to_string())?;
    let raw = Zeroizing::new(dpapi_unprotect(&blob, LEGACY_API_TOKEN.noun)?);
    let key = key_from_exact(&raw, &path.display().to_string(), LEGACY_API_TOKEN.noun)?;
    Ok(Some((key, LegacyPlace::File(path))))
}

#[cfg(not(target_os = "windows"))]
fn legacy_dpapi() -> Result<Option<([u8; KEY_LEN], LegacyPlace)>, String> {
    Ok(None)
}

fn load_os_key(secret: &SecretId) -> Result<[u8; KEY_LEN], String> {
    match os_store() {
        Store::File => load_or_create_file(&default_key_file(secret.file_name), secret),
        Store::SecretService => load_secret_service_key(secret),
        Store::Keychain => load_keychain_key(secret),
        Store::Dpapi => load_dpapi_key(secret),
    }
}

fn current_os() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        "other"
    }
}

fn select_store(os: &str, wsl: bool, dbus: bool, secret_tool: bool) -> Store {
    match os {
        "macos" => Store::Keychain,
        "windows" => Store::Dpapi,
        "linux" if !wsl && dbus && secret_tool => Store::SecretService,
        _ => Store::File,
    }
}

fn default_key_file(file_name: &str) -> PathBuf {
    let xdg = std::env::var("XDG_CONFIG_HOME").ok();
    let home = std::env::var("HOME").ok();
    key_file_from(xdg.as_deref(), home.as_deref(), file_name)
}

fn key_file_from(xdg: Option<&str>, home: Option<&str>, file_name: &str) -> PathBuf {
    if let Some(dir) = xdg {
        if !dir.is_empty() {
            return PathBuf::from(dir).join("dqlrs").join(file_name);
        }
    }
    if let Some(dir) = home {
        if !dir.is_empty() {
            return PathBuf::from(dir)
                .join(".config")
                .join("dqlrs")
                .join(file_name);
        }
    }
    PathBuf::from(".config").join("dqlrs").join(file_name)
}

/// Load the raw 32-byte secret at `path`, or create it once.
///
/// A file whose length is not 32 bytes is an error. A new secret is not written
/// over it.
fn load_or_create_file(path: &Path, secret: &SecretId) -> Result<[u8; KEY_LEN], String> {
    let _guard = lock(&FILE_KEY);
    if path.is_file() {
        let bytes = Zeroizing::new(fs::read(path).map_err(|err| err.to_string())?);
        return key_from_exact(&bytes, &path.display().to_string(), secret.noun);
    }
    let key = random_key()?;
    write_private(path, &key).map_err(|err| err.to_string())?;
    announce(secret, &path.display().to_string());
    Ok(key)
}

fn key_from_exact(bytes: &[u8], place: &str, noun: &str) -> Result<[u8; KEY_LEN], String> {
    if bytes.len() != KEY_LEN {
        return Err(format!("{noun} in {place} is not 32 bytes"));
    }
    let mut key = [0u8; KEY_LEN];
    key.copy_from_slice(bytes);
    Ok(key)
}

/// The key in a keyring collection of its own, locked between uses (`locked_collection`).
#[cfg(target_os = "linux")]
fn load_secret_service_key(secret: &SecretId) -> Result<[u8; KEY_LEN], String> {
    crate::presence::desktop_session()?;
    let fresh = Zeroizing::new(encode_hex(&random_key()?));
    let loaded = crate::locked_collection::load_or_store(crate::locked_collection::Entry {
        service: SECRET_SERVICE,
        kind: secret.kind,
        label: secret.label,
        fresh,
    })?;
    let key = decode_hex(&loaded.secret, secret.noun)?;
    if loaded.created {
        announce(secret, "the dqlrs keyring");
    } else if loaded.moved {
        moved(
            secret,
            "the login keyring",
            "the dqlrs keyring, which asks for its password",
        );
    }
    Ok(key)
}

#[cfg(not(target_os = "linux"))]
fn load_secret_service_key(_secret: &SecretId) -> Result<[u8; KEY_LEN], String> {
    Err("the desktop secret service is only used on Linux".to_string())
}

/// The key in the login keychain, behind Touch ID or the login password.
///
/// The item is written by dqlrs itself, so the keychain trusts only dqlrs with it: another
/// program, `/usr/bin/security` included, gets the keychain's own password prompt. Older
/// versions wrote the item with `/usr/bin/security`, which any program could run to read it;
/// that item is moved once and deleted.
#[cfg(target_os = "macos")]
fn load_keychain_key(secret: &SecretId) -> Result<[u8; KEY_LEN], String> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if !login_keychain_present(home.as_deref()) {
        return load_or_create_file(&default_key_file(secret.file_name), secret);
    }
    crate::presence::confirm()?;
    if let Some(key) = mac_keychain::find(secret.protected_service, secret.noun)? {
        return Ok(key);
    }
    let older = keychain_lookup(secret.keychain_service, secret.noun)?;
    let key = match older {
        Some(key) => key,
        None => random_key()?,
    };
    mac_keychain::add(secret.protected_service, &key)?;
    if older.is_some() {
        if let Err(err) = keychain_delete(secret.keychain_service) {
            eprintln!(
                "{}",
                crate::style::Style::stderr().warn(&format!(
                    "dqlrs {}: could not delete the old keychain item {} ({err})",
                    secret.noun, secret.keychain_service
                ))
            );
        }
        moved(
            secret,
            "the old keychain item",
            "a keychain item only dqlrs can read",
        );
    } else {
        announce(secret, "the login keychain");
    }
    Ok(key)
}

#[cfg(not(target_os = "macos"))]
fn load_keychain_key(_secret: &SecretId) -> Result<[u8; KEY_LEN], String> {
    Err("the login keychain is only used on macOS".to_string())
}

#[cfg(target_os = "macos")]
mod mac_keychain {
    use security_framework::os::macos::keychain::SecKeychain;
    use zeroize::Zeroizing;

    use super::{decode_hex, encode_hex, KEYCHAIN_ACCOUNT, KEY_LEN};

    const ITEM_NOT_FOUND: i32 = -25300;

    pub(super) fn find(service: &str, noun: &str) -> Result<Option<[u8; KEY_LEN]>, String> {
        let keychain =
            SecKeychain::default().map_err(|err| format!("keychain lookup failed: {err}"))?;
        match keychain.find_generic_password(service, KEYCHAIN_ACCOUNT) {
            Ok((password, _item)) => {
                let text = Zeroizing::new(
                    std::str::from_utf8(&password)
                        .map_err(|_| format!("{noun} is not hex"))?
                        .to_string(),
                );
                decode_hex(&text, noun).map(Some)
            }
            Err(err) if err.code() == ITEM_NOT_FOUND => Ok(None),
            Err(err) => Err(format!("keychain lookup failed: {err}")),
        }
    }

    /// Written through the Security framework, so the item's access list names this binary.
    pub(super) fn add(service: &str, key: &[u8; KEY_LEN]) -> Result<(), String> {
        let hex = Zeroizing::new(encode_hex(key));
        let keychain =
            SecKeychain::default().map_err(|err| format!("keychain store failed: {err}"))?;
        keychain
            .add_generic_password(service, KEYCHAIN_ACCOUNT, hex.as_bytes())
            .map_err(|err| format!("keychain store failed: {err}"))
    }
}

/// The login keychain is a file under `$HOME`. A test home, or any home
/// without one, must not call `security`: that dialog blocks until timeout.
fn login_keychain_present(home: Option<&Path>) -> bool {
    let Some(home) = home else {
        return false;
    };
    if home.as_os_str().is_empty() {
        return false;
    }
    let dir = home.join("Library").join("Keychains");
    dir.join("login.keychain-db").is_file() || dir.join("login.keychain").is_file()
}

fn load_dpapi_key(secret: &SecretId) -> Result<[u8; KEY_LEN], String> {
    #[cfg(target_os = "windows")]
    {
        load_dpapi_key_windows(secret)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = secret;
        Err("DPAPI secrets are only available on Windows".to_string())
    }
}

fn announce(secret: &SecretId, place: &str) {
    eprintln!(
        "{}",
        crate::style::Style::stderr().dim(&format!(
            "saved a new {} in {place}. {}",
            secret.noun, secret.lost
        ))
    );
}

#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
fn moved(secret: &SecretId, from: &str, to: &str) {
    eprintln!(
        "{}",
        crate::style::Style::stderr()
            .dim(&format!("moved the {} from {from} to {to}", secret.noun))
    );
}

fn random_key() -> Result<[u8; KEY_LEN], String> {
    let mut key = [0u8; KEY_LEN];
    getrandom::getrandom(&mut key).map_err(|err| err.to_string())?;
    Ok(key)
}

pub(crate) fn seal(key: &[u8; KEY_LEN], plaintext: &[u8]) -> Result<Vec<u8>, String> {
    let mut nonce_bytes = [0u8; NONCE_LEN];
    getrandom::getrandom(&mut nonce_bytes).map_err(|err| err.to_string())?;
    let cipher =
        Aes256Gcm::new_from_slice(key).map_err(|_| "cache key must be 32 bytes".to_string())?;
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce_bytes), plaintext)
        .map_err(|_| "cache encrypt failed".to_string())?;
    let mut out = Vec::with_capacity(1 + NONCE_LEN + ciphertext.len());
    out.push(VERSION);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

pub(crate) fn open(key: &[u8; KEY_LEN], blob: &[u8]) -> Result<Vec<u8>, String> {
    if blob.first() != Some(&VERSION) || blob.len() < MIN_LEN {
        return Err("not a sealed cache file".to_string());
    }
    let cipher =
        Aes256Gcm::new_from_slice(key).map_err(|_| "cache key must be 32 bytes".to_string())?;
    cipher
        .decrypt(
            Nonce::from_slice(&blob[1..1 + NONCE_LEN]),
            &blob[1 + NONCE_LEN..],
        )
        .map_err(|_| "authentication failed".to_string())
}

/// Write `plaintext` as a sealed file. The parent directory is created `0700`
/// and the file is `0600`. Callers that own a further parent (`.dqlrs-web-cache`)
/// tighten that directory themselves. This does not walk up to the workspace
/// or to `~/.config`.
pub(crate) fn write_sealed(path: &Path, plaintext: &[u8]) -> Result<(), String> {
    let key = cache_key()?;
    let sealed = seal(&key, plaintext)?;
    write_private(path, &sealed).map_err(|err| err.to_string())
}

/// Read a cache file. Plaintext JSON is sealed in place and returned. A bad
/// tag, a short file, or a missing key is `None`.
pub(crate) fn read_bytes(path: &Path) -> Option<Vec<u8>> {
    let bytes = fs::read(path).ok()?;
    if bytes.first() == Some(&b'{') && serde_json::from_slice::<serde_json::Value>(&bytes).is_ok() {
        let _ = write_sealed(path, &bytes);
        return Some(bytes);
    }
    if bytes.first() != Some(&VERSION) || bytes.len() < MIN_LEN {
        return None;
    }
    let key = cache_key().ok()?;
    open(&key, &bytes).ok()
}

/// Create `dir` and set it to `0700`. Ancestors created along the way keep
/// the process umask. Only `dir` itself is tightened.
pub(crate) fn ensure_owner_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    set_mode(dir, 0o700)
}

/// Set an existing directory to `0700`. Missing paths are left alone.
pub(crate) fn restrict_dir(dir: &Path) -> io::Result<()> {
    if dir.is_dir() {
        set_mode(dir, 0o700)?;
    }
    Ok(())
}

/// Write `bytes` to `path` as a `0600` file, replacing it whole. The parent is created `0700`.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            ensure_owner_dir(parent)?;
        }
    }
    let tmp = temp_path(path)?;
    {
        let mut file = open_private(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    replace_file(&tmp, path)?;
    set_mode(path, 0o600)?;
    sync_parent(path);
    Ok(())
}

fn temp_path(path: &Path) -> io::Result<PathBuf> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "cache file name"))?;
    let mut tmp_name = std::ffi::OsString::from(".");
    tmp_name.push(name);
    tmp_name.push(".tmp");
    Ok(path.with_file_name(tmp_name))
}

fn open_private(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    set_mode(path, 0o600)?;
    Ok(file)
}

fn replace_file(tmp: &Path, path: &Path) -> io::Result<()> {
    if fs::rename(tmp, path).is_err() {
        let _ = fs::remove_file(path);
        fs::rename(tmp, path)?;
    }
    Ok(())
}

fn sync_parent(path: &Path) {
    if let Some(parent) = path.parent() {
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
    }
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> io::Result<()> {
    Ok(())
}

fn is_wsl() -> bool {
    if std::env::var_os("WSL_DISTRO_NAME").is_some() || std::env::var_os("WSL_INTEROP").is_some() {
        return true;
    }
    fs::read_to_string("/proc/sys/kernel/osrelease").is_ok_and(|text| wsl_release(&text))
}

fn wsl_release(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("microsoft") || lower.contains("wsl")
}

fn secret_tool() -> Option<PathBuf> {
    SECRET_TOOL_DIRS
        .iter()
        .map(|dir| Path::new(dir).join("secret-tool"))
        .find(|path| path.is_file())
}

fn secret_tool_command() -> Result<Command, String> {
    secret_tool()
        .map(crate::process_guard::command)
        .ok_or_else(|| "secret-tool is not installed in a system folder".to_string())
}

fn secret_lookup(kind: &str, noun: &str) -> Result<Option<[u8; KEY_LEN]>, String> {
    let mut cmd = secret_tool_command()?;
    cmd.args(["lookup", "service", SECRET_SERVICE, "kind", kind]);
    let output = run_command(&mut cmd, None, noun)?;
    if output.status.success() {
        let text = String::from_utf8_lossy(&output.stdout);
        return decode_hex(&text, noun).map(Some);
    }
    if output.status.code() == Some(1) && output.stderr.is_empty() {
        return Ok(None);
    }
    let err = String::from_utf8_lossy(&output.stderr);
    let err = err.trim();
    if output.status.code() == Some(1) && not_found_message(err) {
        return Ok(None);
    }
    Err(format!("secret-tool lookup failed: {err}"))
}

fn secret_clear(kind: &str) -> Result<(), String> {
    let mut cmd = secret_tool_command()?;
    cmd.args(["clear", "service", SECRET_SERVICE, "kind", kind]);
    let output = run_command(&mut cmd, None, kind)?;
    if output.status.success() {
        Ok(())
    } else {
        Err("secret-tool clear failed".to_string())
    }
}

fn not_found_message(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("not found") || lower.contains("no such") || lower.contains("could not be found")
}

/// A missing login keychain, not a missing password item.
///
/// "could not be found" is also what `security` prints for a missing item
/// ("item could not be found in the keychain"). Treating that as an empty
/// store makes `add-generic-password` open the keychain dialog.
fn keychain_unavailable(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("timed out")
        || lower.contains("keychain could not be found")
        || lower.contains("no such keychain")
        || lower.contains("default keychain")
}

fn keychain_lookup(service: &str, noun: &str) -> Result<Option<[u8; KEY_LEN]>, String> {
    let mut cmd = crate::process_guard::command(SECURITY_TOOL);
    cmd.args([
        "find-generic-password",
        "-s",
        service,
        "-a",
        KEYCHAIN_ACCOUNT,
        "-w",
    ]);
    let output = run_command(&mut cmd, None, noun)?;
    if output.status.success() {
        let text = String::from_utf8_lossy(&output.stdout);
        return decode_hex(&text, noun).map(Some);
    }
    let err = String::from_utf8_lossy(&output.stderr);
    let err = err.trim();
    if keychain_unavailable(err) {
        return Err(format!("keychain lookup failed: {err}"));
    }
    if output.status.code() == Some(44) || not_found_message(err) {
        return Ok(None);
    }
    Err(format!("keychain lookup failed: {err}"))
}

fn keychain_delete(service: &str) -> Result<(), String> {
    let mut cmd = crate::process_guard::command(SECURITY_TOOL);
    cmd.args([
        "delete-generic-password",
        "-s",
        service,
        "-a",
        KEYCHAIN_ACCOUNT,
    ]);
    let output = run_command(&mut cmd, None, service)?;
    if output.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&output.stderr);
        Err(format!("keychain delete failed: {}", err.trim()))
    }
}

fn run_command(
    cmd: &mut Command,
    stdin_bytes: Option<&[u8]>,
    noun: &str,
) -> Result<std::process::Output, String> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    if stdin_bytes.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    let mut child = cmd.spawn().map_err(|err| err.to_string())?;
    if let Some(bytes) = stdin_bytes {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(bytes);
        }
    }
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return child.wait_with_output().map_err(|err| err.to_string()),
            Ok(None) if started.elapsed() >= STORE_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{noun} store timed out"));
            }
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(err.to_string());
            }
        }
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn decode_hex(text: &str, noun: &str) -> Result<[u8; KEY_LEN], String> {
    let text = text.trim();
    if text.len() != KEY_LEN * 2 {
        return Err(format!("{noun} is not 32 bytes"));
    }
    let bytes = text.as_bytes();
    let mut out = [0u8; KEY_LEN];
    for index in 0..KEY_LEN {
        let hi = hex_val(bytes[index * 2], noun)?;
        let lo = hex_val(bytes[index * 2 + 1], noun)?;
        out[index] = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_val(byte: u8, noun: &str) -> Result<u8, String> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(format!("{noun} is not hex")),
    }
}

#[cfg(target_os = "windows")]
fn load_dpapi_key_windows(secret: &SecretId) -> Result<[u8; KEY_LEN], String> {
    // DPAPI itself never asks: any program running as this user can unprotect the blob. dqlrs
    // asks Windows Hello first, so dqlrs does not use the key without the person.
    crate::presence::confirm()?;
    let path = dpapi_key_path(secret.file_name);
    if path.is_file() {
        let blob = fs::read(&path).map_err(|err| err.to_string())?;
        let raw = Zeroizing::new(dpapi_unprotect(&blob, secret.noun)?);
        return key_from_exact(&raw, &path.display().to_string(), secret.noun);
    }
    let key = random_key()?;
    let blob = dpapi_protect(&key, secret.noun)?;
    write_private(&path, &blob).map_err(|err| err.to_string())?;
    announce(secret, &path.display().to_string());
    Ok(key)
}

#[cfg(any(target_os = "windows", test))]
fn dpapi_key_path_from(local_app_data: Option<&std::ffi::OsStr>, file_name: &str) -> PathBuf {
    let base = match local_app_data {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from("."),
    };
    base.join("dqlrs").join(file_name)
}

#[cfg(target_os = "windows")]
fn dpapi_key_path(file_name: &str) -> PathBuf {
    dpapi_key_path_from(std::env::var_os("LOCALAPPDATA").as_deref(), file_name)
}

#[cfg(target_os = "windows")]
fn dpapi_protect(data: &[u8], noun: &str) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::{GetLastError, LocalFree};
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    unsafe {
        let mut input = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(data.len()).map_err(|_| format!("{noun} is too long"))?,
            pbData: data.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        let ok = CryptProtectData(
            &input,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        );
        if ok == 0 {
            return Err(format!("CryptProtectData failed ({})", GetLastError()));
        }
        if output.pbData.is_null() || output.cbData == 0 {
            return Err("CryptProtectData returned an empty blob".to_string());
        }
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(bytes)
    }
}

#[cfg(target_os = "windows")]
fn dpapi_unprotect(data: &[u8], noun: &str) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::{GetLastError, LocalFree};
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    unsafe {
        let mut input = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(data.len()).map_err(|_| format!("{noun} blob is too long"))?,
            pbData: data.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        let ok = CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        );
        if ok == 0 {
            return Err(format!("CryptUnprotectData failed ({})", GetLastError()));
        }
        if output.pbData.is_null() || output.cbData == 0 {
            return Err("CryptUnprotectData returned an empty blob".to_string());
        }
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(bytes)
    }
}

#[cfg(all(unix, test))]
pub(crate) fn mode_bits(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .map(|meta| meta.permissions().mode() & 0o777)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hides(bytes: &[u8], secret: &[u8]) -> bool {
        secret.is_empty() || !bytes.windows(secret.len()).any(|window| window == secret)
    }

    #[test]
    fn seal_round_trips_and_hides_the_plaintext() {
        let key = random_key().unwrap();
        let plain = b"SELECT marker_row FROM posts";
        let sealed = seal(&key, plain).unwrap();
        let again = seal(&key, plain).unwrap();
        assert_ne!(sealed, again);
        assert_eq!(sealed[0], VERSION);
        assert!(sealed.len() >= MIN_LEN);
        assert!(hides(&sealed, b"marker_row"));
        assert!(hides(&sealed, b"posts"));
        assert_eq!(open(&key, &sealed).unwrap(), plain);
        let mut wrong = key;
        wrong[0] ^= 0xff;
        assert!(open(&wrong, &sealed).is_err());
        assert!(open(&key, &[VERSION, 1, 2, 3]).is_err());
    }

    #[test]
    fn file_key_reloads_after_the_copy_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dqlrs").join("cache.key");
        #[cfg(unix)]
        let before = mode_bits(dir.path());
        let sealed = {
            let created = load_or_create_file(&path, &CACHE_SECRET).unwrap();
            seal(&created, b"SELECT marker_row;").unwrap()
        };
        let loaded = load_or_create_file(&path, &CACHE_SECRET).unwrap();
        assert_eq!(open(&loaded, &sealed).unwrap(), b"SELECT marker_row;");
        assert_eq!(fs::read(&path).unwrap().len(), KEY_LEN);
        #[cfg(unix)]
        {
            assert_eq!(mode_bits(&path), 0o600);
            assert_eq!(mode_bits(path.parent().unwrap()), 0o700);
            assert_eq!(mode_bits(dir.path()), before);
        }
    }

    #[test]
    fn a_short_key_file_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.key");
        fs::write(&path, [1u8, 2, 3]).unwrap();
        let err = load_or_create_file(&path, &CACHE_SECRET).unwrap_err();
        assert!(err.contains("not 32 bytes"));
        assert!(err.contains("cache key"));
        assert_eq!(fs::read(&path).unwrap(), vec![1, 2, 3]);
    }

    #[test]
    fn the_old_token_file_is_read_as_hex_and_deleted() {
        use crate::api_token::Legacy;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("api-token");
        let key = random_key().unwrap();
        fs::write(&path, key).unwrap();
        let found = legacy_file(&path).map(|key| LegacyApiToken {
            token: Zeroizing::new(encode_hex(&key)),
            place: LegacyPlace::File(path.clone()),
        });
        let found = found.unwrap();
        assert_eq!(found.token(), encode_hex(&key));
        found.forget().unwrap();
        assert!(!path.exists());
        // A file that is not a raw 32-byte token is not taken, and stays.
        fs::write(&path, [9u8, 8, 7]).unwrap();
        assert!(legacy_file(&path).is_none());
        assert_eq!(fs::read(&path).unwrap(), vec![9, 8, 7]);
        assert!(legacy_file(&dir.path().join("missing")).is_none());
        assert_ne!(LEGACY_API_TOKEN.kind, CACHE_SECRET.kind);
        assert_ne!(
            LEGACY_API_TOKEN.keychain_service,
            CACHE_SECRET.keychain_service
        );
    }

    #[test]
    fn key_store_tools_come_from_system_folders_only() {
        assert!(SECURITY_TOOL.starts_with('/'));
        for dir in SECRET_TOOL_DIRS {
            assert!(dir.starts_with('/'), "{dir}");
        }
        if let Some(path) = secret_tool() {
            assert!(path.is_absolute());
        }
        // A secret-tool earlier on PATH is not picked.
        let shadow = tempfile::tempdir().unwrap();
        fs::write(shadow.path().join("secret-tool"), "#!/bin/sh\necho 00\n").unwrap();
        let chosen = secret_tool();
        assert!(chosen.is_none_or(|path| !path.starts_with(shadow.path())));
    }

    #[test]
    fn write_sealed_is_owner_only_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        let before = mode_bits(dir.path());
        let path = dir.path().join("definitions").join("item.json");
        let plain = b"SELECT alpha FROM posts";
        write_sealed(&path, plain).unwrap();
        let stored = fs::read(&path).unwrap();
        assert_eq!(stored[0], VERSION);
        assert!(hides(&stored, b"alpha"));
        assert!(hides(&stored, b"posts"));
        assert_eq!(read_bytes(&path).unwrap(), plain);
        let names: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["item.json".to_string()]);
        #[cfg(unix)]
        {
            assert_eq!(mode_bits(&path), 0o600);
            assert_eq!(mode_bits(path.parent().unwrap()), 0o700);
            assert_eq!(mode_bits(dir.path()), before);
        }
    }

    #[test]
    fn read_bytes_migrates_plaintext_json_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("list.json");
        let plain = br#"{"saved_at_ms":1,"names":["marker_table"]}"#;
        fs::write(&path, plain).unwrap();
        assert_eq!(read_bytes(&path).unwrap(), plain);
        let stored = fs::read(&path).unwrap();
        assert_eq!(stored[0], VERSION);
        assert!(hides(&stored, b"marker_table"));
        assert_eq!(read_bytes(&path).unwrap(), plain);
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains("list.json"))
            .collect();
        assert_eq!(names, vec!["list.json".to_string()]);
    }

    #[test]
    fn authentication_failure_is_a_miss() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("list.json");
        let mut key = cache_key().unwrap();
        key[0] ^= 0xff;
        fs::write(&path, seal(&key, b"{\"names\":[\"secret\"]}").unwrap()).unwrap();
        assert!(read_bytes(&path).is_none());
        fs::write(&path, br#"{"not":"json""#).unwrap();
        assert!(read_bytes(&path).is_none());
    }

    #[test]
    fn key_file_path_prefers_xdg_then_home() {
        assert_eq!(
            key_file_from(Some("/xdg"), Some("/home/me"), "cache.key"),
            PathBuf::from("/xdg/dqlrs/cache.key")
        );
        assert_eq!(
            key_file_from(Some(""), Some("/home/me"), "cache.key"),
            PathBuf::from("/home/me/.config/dqlrs/cache.key")
        );
        assert_eq!(
            key_file_from(None, None, "cache.key"),
            PathBuf::from(".config/dqlrs/cache.key")
        );
        assert_eq!(
            key_file_from(Some("/xdg"), Some("/home/me"), "api-token"),
            PathBuf::from("/xdg/dqlrs/api-token")
        );
        assert_eq!(
            dpapi_key_path_from(
                Some(std::ffi::OsStr::new(r"C:\Users\me\AppData\Local")),
                "cache.key"
            ),
            PathBuf::from(r"C:\Users\me\AppData\Local")
                .join("dqlrs")
                .join("cache.key")
        );
        assert_eq!(
            dpapi_key_path_from(
                Some(std::ffi::OsStr::new(r"C:\Users\me\AppData\Local")),
                "api-token"
            ),
            PathBuf::from(r"C:\Users\me\AppData\Local")
                .join("dqlrs")
                .join("api-token")
        );
        assert_eq!(
            dpapi_key_path_from(None, "api-token"),
            PathBuf::from(".").join("dqlrs").join("api-token")
        );
    }

    #[test]
    fn a_home_without_a_login_keychain_is_not_the_keychain_store() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!login_keychain_present(None));
        assert!(!login_keychain_present(Some(dir.path())));
        assert!(!login_keychain_present(Some(Path::new(""))));
        let keychain = dir.path().join("Library").join("Keychains");
        fs::create_dir_all(&keychain).unwrap();
        fs::write(keychain.join("login.keychain-db"), b"").unwrap();
        assert!(login_keychain_present(Some(dir.path())));
    }

    #[test]
    fn a_missing_keychain_is_not_a_missing_password_item() {
        assert!(keychain_unavailable(
            "keychain lookup failed: The specified keychain could not be found."
        ));
        assert!(keychain_unavailable("cache key store timed out"));
        let item = "The specified item could not be found in the keychain.";
        assert!(!keychain_unavailable(item));
        assert!(not_found_message(item));
    }

    #[test]
    fn store_selection_matches_the_platform_table() {
        assert_eq!(select_store("macos", false, false, false), Store::Keychain);
        assert_eq!(select_store("windows", false, false, false), Store::Dpapi);
        assert_eq!(
            select_store("linux", false, true, true),
            Store::SecretService
        );
        assert_eq!(select_store("linux", true, true, true), Store::File);
        assert_eq!(select_store("linux", false, false, true), Store::File);
        assert_eq!(select_store("linux", false, true, false), Store::File);
        assert_eq!(select_store("other", false, true, true), Store::File);
        assert!(wsl_release("5.15.0-microsoft-standard-WSL2"));
        assert!(!wsl_release("6.8.0-generic"));
    }

    #[test]
    fn hex_round_trip_rejects_a_short_secret() {
        let key = [0xabu8; KEY_LEN];
        let hex = Zeroizing::new(encode_hex(&key));
        assert_eq!(decode_hex(&hex, "cache key").unwrap(), key);
        assert!(decode_hex("abcd", "cache key").is_err());
        assert!(decode_hex(&format!("{}\n", *hex), "api token").is_ok());
        assert!(decode_hex("zz", "api token")
            .unwrap_err()
            .contains("api token"));
    }
}
