//! What Run showed for an MCP access request, kept after Grant or Deny so the AI page can show
//! the result in the request's card. Stored like web query results, per connection:
//! `<workspace>/.dqlrs-cache/<sha256 of connection key>/grant-results/grant_result_<unix-ms>.json`,
//! each sealed with AES-256-GCM. The plaintext JSON is
//! `{ "request", "query", "status", "table", "classification", "rows", "total" }`.
//!
//! The id is the file's `<unix-ms>` stamp. Request ids (`r1`, `r2`, ...) start again with each
//! run, so the timeline's decision event records this id instead. When the cache key is locked
//! or caches are off, results are kept in memory for this run only.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::cache_seal;
use crate::workspace_cache;

const MAX_RESULTS: usize = 100;
const RESULTS_DIR: &str = "grant-results";
const PREFIX: &str = "grant_result_";

pub struct GrantResults {
    /// Results saved while the disk cache was unavailable, by id, for this run.
    memory: Mutex<BTreeMap<String, Value>>,
}

impl GrantResults {
    pub fn new() -> Self {
        Self {
            memory: Mutex::new(BTreeMap::new()),
        }
    }

    /// Keep one result. Returns its id for the timeline event.
    pub fn save(&self, workspace: &Path, connection: &str, result: &Value) -> String {
        let mut stamp = unix_ms();
        if key_open() {
            if let Some(id) = save_sealed(workspace, connection, result, &mut stamp) {
                return id;
            }
        }
        let mut memory = self.lock();
        while memory.contains_key(&stamp.to_string()) {
            stamp += 1;
        }
        let id = stamp.to_string();
        memory.insert(id.clone(), result.clone());
        while memory.len() > MAX_RESULTS {
            let Some(oldest) = memory.keys().next().cloned() else {
                break;
            };
            memory.remove(&oldest);
        }
        id
    }

    /// The result saved under `id`, from this run's memory or the connection's cache.
    pub fn load(&self, workspace: &Path, connection: &str, id: &str) -> Option<Value> {
        if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        if let Some(result) = self.lock().get(id) {
            return Some(result.clone());
        }
        if !key_open() {
            return None;
        }
        let bytes = cache_seal::read_bytes(&base(workspace, connection).join(file_name(id)))?;
        serde_json::from_slice(&bytes).ok()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Value>> {
        self.memory.lock().unwrap_or_else(|err| err.into_inner())
    }
}

fn save_sealed(
    workspace: &Path,
    connection: &str,
    result: &Value,
    stamp: &mut u128,
) -> Option<String> {
    let dir = base(workspace, connection);
    workspace_cache::ensure_connection_dir(workspace, connection).ok()?;
    cache_seal::ensure_owner_dir(&dir).ok()?;
    let body = serde_json::to_vec(result).ok()?;
    let path = loop {
        let path = dir.join(file_name(&stamp.to_string()));
        if !path.exists() {
            break path;
        }
        *stamp += 1;
    };
    cache_seal::write_sealed(&path, &body).ok()?;
    prune(&dir);
    Some(stamp.to_string())
}

/// `<workspace>/.dqlrs-cache/<connection>/grant-results`.
fn base(workspace: &Path, connection: &str) -> PathBuf {
    workspace_cache::connection_dir(workspace, connection).join(RESULTS_DIR)
}

fn file_name(id: &str) -> String {
    format!("{PREFIX}{id}.json")
}

/// Keep the newest `MAX_RESULTS` files.
fn prune(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(u128, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let stamp = name
                .strip_prefix(PREFIX)?
                .strip_suffix(".json")?
                .parse()
                .ok()?;
            Some((stamp, entry.path()))
        })
        .collect();
    files.sort_by_key(|(stamp, _)| *stamp);
    let extra = files.len().saturating_sub(MAX_RESULTS);
    for (_, path) in files.into_iter().take(extra) {
        let _ = fs::remove_file(path);
    }
}

/// Whether the cache key is open, without asking for it.
fn key_open() -> bool {
    cache_seal::disk_cache_available() && cache_seal::cache_key().is_ok()
}

fn unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn saves_and_loads_a_result_and_refuses_bad_ids() {
        let dir = tempfile::tempdir().unwrap();
        let results = GrantResults::new();
        let result =
            json!({"request": "r1", "status": "denied", "rows": [{"id": "1"}], "total": 1});
        let id = results.save(dir.path(), "conn", &result);
        assert_eq!(results.load(dir.path(), "conn", &id), Some(result));
        assert_eq!(results.load(dir.path(), "conn", "../x"), None);
        assert_eq!(results.load(dir.path(), "conn", ""), None);
        assert_eq!(results.load(dir.path(), "conn", "1"), None);
    }

    #[test]
    fn a_saved_result_is_sealed_on_disk_and_read_back_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let result =
            json!({"request": "r2", "status": "denied", "rows": [{"email": "ada@example.com"}]});
        let id = GrantResults::new().save(dir.path(), "conn", &result);
        let file = base(dir.path(), "conn").join(file_name(&id));
        assert!(file.is_file(), "{file:?}");
        let raw = fs::read(&file).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("ada@example.com"));
        // A new store, as after dqlrs restarts, reads it from disk.
        assert_eq!(
            GrantResults::new().load(dir.path(), "conn", &id),
            Some(result)
        );
        // Another connection's folder doesn't have it.
        assert_eq!(GrantResults::new().load(dir.path(), "other", &id), None);
    }

    #[test]
    fn two_saves_in_the_same_millisecond_get_their_own_ids() {
        let dir = tempfile::tempdir().unwrap();
        let results = GrantResults::new();
        let first = results.save(dir.path(), "conn", &json!({"n": 1}));
        let second = results.save(dir.path(), "conn", &json!({"n": 2}));
        assert_ne!(first, second);
        assert_eq!(results.load(dir.path(), "conn", &first).unwrap()["n"], 1);
        assert_eq!(results.load(dir.path(), "conn", &second).unwrap()["n"], 2);
    }

    #[test]
    fn keeps_only_the_newest_files() {
        let dir = tempfile::tempdir().unwrap();
        for stamp in 0..(MAX_RESULTS as u128 + 5) {
            fs::write(dir.path().join(file_name(&stamp.to_string())), b"x").unwrap();
        }
        prune(dir.path());
        let left = fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(left, MAX_RESULTS);
        assert!(!dir.path().join(file_name("0")).exists());
        assert!(dir
            .path()
            .join(file_name(&(MAX_RESULTS as u128 + 4).to_string()))
            .exists());
    }
}
