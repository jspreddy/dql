//! The AI page's agent timelines: one chat per MCP agent, with its access requests, what the
//! person did with them, and grants and revokes.
//!
//! A chat is keyed by the name the agent gave in `initialize` (`clientInfo`), so reconnects and
//! restarts continue it. An agent that gave no name gets one chat per session. Grants and
//! revokes that no request made, such as `GRANT MCP READ` in a .dql run, go to one shared chat.
//!
//! The transcript is stored per workspace and connection, in
//! `<workspace>/.dqlrs-cache/<connection>/agent-chats.json`, sealed with the cache key. While
//! the key is locked or caches are off, it lives in memory; once the key unlocks, what was kept
//! in memory is merged into the stored transcript.
//!
//! Nothing here is sent to an agent. It is a record for the person.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::cache_seal;
use crate::workspace_cache;

const FILE_NAME: &str = "agent-chats.json";
/// Most events kept per chat, and most chats kept. The oldest go first.
const MAX_EVENTS: usize = 500;
const MAX_CHATS: usize = 100;
/// The chat for grants and revokes that no agent's request made.
pub const SHARED_CHAT: &str = "grants";
const SHARED_NAME: &str = "Grants from .dql runs";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct Chat {
    name: String,
    events: Vec<Value>,
}

#[derive(Default)]
struct Inner {
    /// The connection the chats belong to. A new connection starts from its own transcript.
    connection: Option<String>,
    /// Whether the stored transcript for `connection` has been read (or found missing).
    loaded: bool,
    chats: BTreeMap<String, Chat>,
}

pub struct Chats {
    inner: Mutex<Inner>,
    /// When this process started (unix ms). A chat with events from before it gets a restart
    /// marker, since grants live in memory and did not survive.
    started: u64,
}

/// Where a chat's events come from: who, and how the chat is named.
pub struct Who<'a> {
    /// The agent's session id, used when it gave no name.
    pub session: &'a str,
    /// The name from `clientInfo`, if any.
    pub name: Option<&'a str>,
    /// The label it has in this process, such as `M1`.
    pub label: &'a str,
}

impl Who<'_> {
    fn key(&self) -> String {
        match self.name {
            Some(name) => format!("agent:{name}"),
            None => format!("session:{}", self.session),
        }
    }

    fn title(&self) -> String {
        match self.name {
            Some(name) => name.to_string(),
            None => format!("Unnamed agent ({})", self.label),
        }
    }
}

impl Default for Chats {
    fn default() -> Self {
        Self::new()
    }
}

impl Chats {
    pub fn new() -> Self {
        Self::started_at(unix_ms())
    }

    fn started_at(started: u64) -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            started,
        }
    }

    /// Add one event to an agent's chat and store the transcript when the cache key allows it.
    /// `event` gets `at` (unix ms) and `label` added.
    pub fn record(&self, workspace: &Path, connection: &str, who: &Who<'_>, mut event: Value) {
        event["at"] = json!(unix_ms());
        event["label"] = json!(who.label);
        self.push(workspace, connection, who.key(), who.title(), event);
    }

    /// Add a grant or revoke that no request made to the shared chat.
    pub fn record_shared(&self, workspace: &Path, connection: &str, mut event: Value) {
        event["at"] = json!(unix_ms());
        self.push(
            workspace,
            connection,
            SHARED_CHAT.to_string(),
            SHARED_NAME.to_string(),
            event,
        );
    }

    fn push(&self, workspace: &Path, connection: &str, key: String, title: String, event: Value) {
        let mut inner = self.lock();
        load(&mut inner, workspace, connection);
        let chat = inner.chats.entry(key).or_insert_with(|| Chat {
            name: title.clone(),
            events: Vec::new(),
        });
        chat.name = title;
        if needs_restart(chat, self.started) {
            chat.events.push(restart_event(self.started));
        }
        chat.events.push(event);
        let extra = chat.events.len().saturating_sub(MAX_EVENTS);
        chat.events.drain(..extra);
        trim_chats(&mut inner.chats);
        store(&inner, workspace, connection);
    }

    /// Every chat for this connection, newest activity first, with its events oldest first.
    /// `stored` says whether the transcript is on disk or only in memory for this run.
    pub fn list(&self, workspace: &Path, connection: &str) -> Value {
        let mut inner = self.lock();
        load(&mut inner, workspace, connection);
        let mut chats: Vec<Value> = inner
            .chats
            .iter()
            .map(|(key, chat)| {
                // A chat with nothing since this process started ends with the restart, shown
                // here; it is stored once the chat gets its next event.
                let mut events = chat.events.clone();
                if needs_restart(chat, self.started) {
                    events.push(restart_event(self.started));
                }
                json!({
                    "key": key,
                    "name": chat.name,
                    "shared": key == SHARED_CHAT,
                    "last_at": last_at(chat),
                    "events": events,
                })
            })
            .collect();
        chats.sort_by_key(|chat| std::cmp::Reverse(chat["last_at"].as_u64().unwrap_or(0)));
        json!({
            "chats": chats,
            "stored": if inner.loaded { "disk" } else { "memory" },
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|err| err.into_inner())
    }
}

fn path(workspace: &Path, connection: &str) -> PathBuf {
    workspace_cache::connection_dir(workspace, connection).join(FILE_NAME)
}

/// Whether a chat's events all come from before this process started.
fn needs_restart(chat: &Chat, started: u64) -> bool {
    !chat.events.is_empty() && last_at(chat) < started
}

fn restart_event(started: u64) -> Value {
    json!({"kind": "restart", "at": started})
}

fn last_at(chat: &Chat) -> u64 {
    chat.events
        .last()
        .and_then(|event| event["at"].as_u64())
        .unwrap_or(0)
}

/// Keep the `MAX_CHATS` chats with the newest activity.
fn trim_chats(chats: &mut BTreeMap<String, Chat>) {
    while chats.len() > MAX_CHATS {
        let Some(oldest) = chats
            .iter()
            .min_by_key(|(_, chat)| last_at(chat))
            .map(|(key, _)| key.clone())
        else {
            break;
        };
        chats.remove(&oldest);
    }
}

/// Whether the cache key is open, without asking for it. Locked means the page has not been
/// unlocked yet; off means caches are off for this run.
fn key_open() -> bool {
    cache_seal::disk_cache_available() && cache_seal::cache_key().is_ok()
}

/// Read the stored transcript once per connection, merging what was kept in memory meanwhile.
fn load(inner: &mut Inner, workspace: &Path, connection: &str) {
    if inner.connection.as_deref() != Some(connection) {
        inner.connection = Some(connection.to_string());
        inner.loaded = false;
        inner.chats.clear();
    }
    if inner.loaded || !key_open() {
        return;
    }
    let file = path(workspace, connection);
    let stored: BTreeMap<String, Chat> = if file.exists() {
        let Some(bytes) = cache_seal::read_bytes(&file) else {
            // A file this key cannot open stays as it is; the chats stay in memory.
            return;
        };
        serde_json::from_slice(&bytes).unwrap_or_default()
    } else {
        BTreeMap::new()
    };
    let in_memory = std::mem::replace(&mut inner.chats, stored);
    for (key, chat) in in_memory {
        let target = inner.chats.entry(key).or_insert_with(|| Chat {
            name: chat.name.clone(),
            events: Vec::new(),
        });
        target.name = chat.name;
        target.events.extend(chat.events);
        target
            .events
            .sort_by_key(|event| event["at"].as_u64().unwrap_or(0));
        let extra = target.events.len().saturating_sub(MAX_EVENTS);
        target.events.drain(..extra);
    }
    trim_chats(&mut inner.chats);
    inner.loaded = true;
}

fn store(inner: &Inner, workspace: &Path, connection: &str) {
    if !inner.loaded {
        return;
    }
    let Ok(body) = serde_json::to_vec(&inner.chats) else {
        return;
    };
    if workspace_cache::ensure_connection_dir(workspace, connection).is_err() {
        return;
    }
    let _ = cache_seal::write_sealed(&path(workspace, connection), &body);
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn who<'a>(session: &'a str, name: Option<&'a str>, label: &'a str) -> Who<'a> {
        Who {
            session,
            name,
            label,
        }
    }

    #[test]
    fn a_named_agent_keeps_one_chat_across_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let chats = Chats::new();
        let first = who("s1", Some("Cursor 1.2"), "M1");
        let second = who("s2", Some("Cursor 1.2"), "M3");
        chats.record(
            dir.path(),
            "conn",
            &first,
            json!({"kind": "request", "request": "r1"}),
        );
        chats.record(
            dir.path(),
            "conn",
            &second,
            json!({"kind": "granted", "table": "t"}),
        );
        chats.record(
            dir.path(),
            "conn",
            &who("s9", None, "M2"),
            json!({"kind": "request"}),
        );
        chats.record_shared(dir.path(), "conn", json!({"kind": "revoked", "table": "x"}));
        let listed = chats.list(dir.path(), "conn");
        let list = listed["chats"].as_array().unwrap();
        assert_eq!(list.len(), 3);
        let cursor = list
            .iter()
            .find(|chat| chat["name"] == "Cursor 1.2")
            .unwrap();
        let events = cursor["events"].as_array().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["label"], "M1");
        assert_eq!(events[1]["label"], "M3");
        assert!(list.iter().any(|chat| chat["name"] == "Unnamed agent (M2)"));
        let shared = list.iter().find(|chat| chat["key"] == SHARED_CHAT).unwrap();
        assert_eq!(shared["shared"], true);
    }

    #[test]
    fn a_chat_keeps_only_its_newest_events() {
        let dir = tempfile::tempdir().unwrap();
        let chats = Chats::new();
        let agent = who("s1", Some("Claude"), "M1");
        for n in 0..(MAX_EVENTS + 5) {
            chats.record(
                dir.path(),
                "conn",
                &agent,
                json!({"kind": "request", "n": n}),
            );
        }
        let listed = chats.list(dir.path(), "conn");
        let events = listed["chats"][0]["events"].as_array().unwrap();
        assert_eq!(events.len(), MAX_EVENTS);
        assert_eq!(events[0]["n"], 5);
    }

    #[test]
    fn another_connection_starts_its_own_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let chats = Chats::new();
        let agent = who("s1", Some("Claude"), "M1");
        chats.record(dir.path(), "conn-a", &agent, json!({"kind": "request"}));
        let other = chats.list(dir.path(), "conn-b");
        assert_eq!(other["chats"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn a_restart_marks_chats_that_carry_on_from_an_earlier_process() {
        let dir = tempfile::tempdir().unwrap();
        let before = Chats::started_at(1);
        before.record(
            dir.path(),
            "conn",
            &who("s1", Some("Cursor"), "M1"),
            json!({"kind": "granted", "request": "r1", "table": "mcp_r1"}),
        );
        // The same process never marks itself.
        assert_eq!(
            before.list(dir.path(), "conn")["chats"][0]["events"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        // A later process: the transcript carries over (as it would from disk), its events
        // older than the new process's start.
        let started = unix_ms();
        let after = Chats::started_at(started);
        {
            let mut carried = before.inner.lock().unwrap().chats.clone();
            for chat in carried.values_mut() {
                for event in &mut chat.events {
                    event["at"] = json!(started - 10_000);
                }
            }
            let mut inner = after.inner.lock().unwrap();
            inner.chats = carried;
            inner.connection = Some("conn".into());
            inner.loaded = true;
        }
        let listed = after.list(dir.path(), "conn");
        let events = listed["chats"][0]["events"].as_array().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[1]["kind"], "restart");
        assert_eq!(events[1]["at"], started);

        // The next event stores the marker once, before itself.
        after.record(
            dir.path(),
            "conn",
            &who("s2", Some("Cursor"), "M1"),
            json!({"kind": "request", "request": "r1"}),
        );
        after.record(
            dir.path(),
            "conn",
            &who("s2", Some("Cursor"), "M1"),
            json!({"kind": "ran", "request": "r1"}),
        );
        let kinds: Vec<String> = after.list(dir.path(), "conn")["chats"][0]["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| event["kind"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(kinds, ["granted", "restart", "request", "ran"]);
    }
}
