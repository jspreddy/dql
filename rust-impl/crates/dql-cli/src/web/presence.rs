//! Who is using this web server right now.
//!
//! A web tab is present while its event stream is open. MCP sessions are
//! touched on each `/mcp` request and drop off after a quiet gap.
//!
//! The first time a client is seen it receives a stable identity, `W1`
//! or `M1`. That number is remembered for the life of the process, so a
//! missed heartbeat does not rename the tab.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

const WEB_TTL: Duration = Duration::from_secs(4);
const MCP_TTL: Duration = Duration::from_secs(60);
const COLORS: [&str; 8] = [
    "#c2410c", "#0067a5", "#6a3d9a", "#2e7d32", "#b45309", "#be185d", "#0f766e", "#7c3aed",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Web,
    Mcp,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Web => "web",
            Kind::Mcp => "mcp",
        }
    }

    fn letter(self) -> char {
        match self {
            Kind::Web => 'W',
            Kind::Mcp => 'M',
        }
    }

    fn ttl(self) -> Duration {
        match self {
            Kind::Web => WEB_TTL,
            Kind::Mcp => MCP_TTL,
        }
    }
}

struct Client {
    id: String,
    kind: Kind,
    seen: Instant,
    number: u32,
    color: &'static str,
    /// Web tabs stay until their event stream drops. `generation` ignores a
    /// drop from a stream that has already been replaced by a reconnect.
    pinned: bool,
    generation: u64,
    /// When this client was first listed, and when it was last heard from, for the AI page.
    connected_at: SystemTime,
    last_seen: SystemTime,
}

struct State {
    live: Vec<Client>,
    next_web: u32,
    next_mcp: u32,
    assigned: HashMap<String, (u32, &'static str)>,
    /// The name an MCP agent gave in `initialize` (`clientInfo`), by session id.
    agents: HashMap<String, String>,
}

/// Longest agent name kept. The name comes from the agent, so it is display text only.
const AGENT_NAME_MAX: usize = 80;

pub(crate) struct Book {
    state: Mutex<State>,
}

impl Book {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(State {
                live: Vec::new(),
                next_web: 1,
                next_mcp: 1,
                assigned: HashMap::new(),
                agents: HashMap::new(),
            }),
        }
    }

    /// Returns whether this id was not already listed.
    pub(crate) fn touch(&self, id: &str, kind: Kind) -> bool {
        let mut state = self.lock();
        let now = Instant::now();
        expire(&mut state.live, now);
        if let Some(client) = state
            .live
            .iter_mut()
            .find(|client| client.kind == kind && client.id == id)
        {
            client.seen = now;
            client.last_seen = SystemTime::now();
            return false;
        }
        let (number, color) = assign(&mut state, id, kind);
        state.live.push(Client {
            id: id.to_string(),
            kind,
            seen: now,
            number,
            color,
            pinned: false,
            generation: 0,
            connected_at: SystemTime::now(),
            last_seen: SystemTime::now(),
        });
        true
    }

    /// Mark a web tab present for as long as this stream is open.
    pub(crate) fn hold(&self, id: &str, kind: Kind) -> u64 {
        let mut state = self.lock();
        let now = Instant::now();
        expire(&mut state.live, now);
        if let Some(client) = state
            .live
            .iter_mut()
            .find(|client| client.kind == kind && client.id == id)
        {
            client.seen = now;
            client.last_seen = SystemTime::now();
            client.pinned = true;
            client.generation = client.generation.saturating_add(1);
            return client.generation;
        }
        let (number, color) = assign(&mut state, id, kind);
        let generation = 1;
        state.live.push(Client {
            id: id.to_string(),
            kind,
            seen: now,
            number,
            color,
            pinned: true,
            generation,
            connected_at: SystemTime::now(),
            last_seen: SystemTime::now(),
        });
        generation
    }

    /// Drop a stream-backed tab. A stale generation is a reconnect that already replaced it.
    pub(crate) fn release(&self, id: &str, kind: Kind, generation: u64) -> bool {
        let mut state = self.lock();
        let before = state.live.len();
        state.live.retain(|client| {
            !(client.pinned
                && client.kind == kind
                && client.id == id
                && client.generation == generation)
        });
        state.live.len() != before
    }

    /// Remember the name an MCP agent gave for itself. Control characters are dropped and the
    /// name is cut to `AGENT_NAME_MAX` characters; an empty name is not kept.
    pub(crate) fn name_agent(&self, id: &str, name: &str) {
        let clean: String = name
            .chars()
            .filter(|c| !c.is_control())
            .take(AGENT_NAME_MAX)
            .collect();
        let clean = clean.trim();
        if clean.is_empty() {
            return;
        }
        self.lock().agents.insert(id.to_string(), clean.to_string());
    }

    /// The name an MCP agent gave for itself, if it gave one.
    pub(crate) fn agent_name(&self, id: &str) -> Option<String> {
        self.lock().agents.get(id).cloned()
    }

    /// Drop timed-out MCP sessions. Returns whether the roster changed.
    pub(crate) fn sweep(&self) -> bool {
        let mut state = self.lock();
        let before = state.live.len();
        expire(&mut state.live, Instant::now());
        state.live.len() != before
    }

    pub(crate) fn snapshot(&self) -> Value {
        let mut state = self.lock();
        expire(&mut state.live, Instant::now());
        let listed: Vec<Value> = state
            .live
            .iter()
            .map(|client| {
                let mut row = json!({
                    "id": client.id,
                    "kind": client.kind.as_str(),
                    "label": format!("{}{}", client.kind.letter(), client.number),
                    "color": client.color,
                    "connected_at": unix_ms(client.connected_at),
                    "last_seen": unix_ms(client.last_seen),
                });
                if let Some(agent) = state.agents.get(&client.id) {
                    row["agent"] = json!(agent);
                }
                row
            })
            .collect();
        json!({ "clients": listed })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|err| err.into_inner())
    }
}

/// Web heartbeats must name themselves. Short ids are reserved for the server.
pub(crate) fn valid_web_id(raw: &str) -> Option<&str> {
    let id = raw.trim();
    if (8..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        Some(id)
    } else {
        None
    }
}

pub(crate) fn valid_mcp_id(raw: &str) -> Option<&str> {
    valid_web_id(raw)
}

fn assign(state: &mut State, id: &str, kind: Kind) -> (u32, &'static str) {
    let key = format!("{}:{id}", kind.as_str());
    if let Some(kept) = state.assigned.get(&key).copied() {
        return kept;
    }
    let number = match kind {
        Kind::Web => {
            let number = state.next_web;
            state.next_web += 1;
            number
        }
        Kind::Mcp => {
            let number = state.next_mcp;
            state.next_mcp += 1;
            number
        }
    };
    let color = color_for(number, kind);
    state.assigned.insert(key, (number, color));
    (number, color)
}

fn unix_ms(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn expire(clients: &mut Vec<Client>, now: Instant) {
    clients.retain(|client| {
        client.pinned || now.saturating_duration_since(client.seen) <= client.kind.ttl()
    });
}

fn color_for(number: u32, kind: Kind) -> &'static str {
    let offset = match kind {
        Kind::Web => 0,
        Kind::Mcp => 4,
    };
    let index = (number.saturating_sub(1) as usize + offset) % COLORS.len();
    COLORS[index]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(snapshot: &Value) -> Vec<&str> {
        snapshot["clients"]
            .as_array()
            .unwrap()
            .iter()
            .map(|client| client["label"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn web_clients_expire_sooner_than_mcp() {
        let book = Book::new();
        book.touch("web-window-a", Kind::Web);
        book.touch("web-window-b", Kind::Web);
        book.touch("mcp", Kind::Mcp);
        {
            let mut state = book.lock();
            let stale = Instant::now() - Duration::from_secs(10);
            for client in &mut state.live {
                if client.kind == Kind::Web {
                    client.seen = stale;
                }
            }
        }
        let snapshot = book.snapshot();
        let kinds: Vec<&str> = snapshot["clients"]
            .as_array()
            .unwrap()
            .iter()
            .map(|client| client["kind"].as_str().unwrap())
            .collect();
        assert_eq!(kinds, ["mcp"]);
        assert_eq!(labels(&snapshot), ["M1"]);
    }

    #[test]
    fn an_agent_keeps_its_cleaned_name_and_times() {
        let book = Book::new();
        book.touch("mcp-session-a", Kind::Mcp);
        book.name_agent("mcp-session-a", "  Cursor\u{7} 1.2\n");
        book.name_agent("mcp-session-b", &"x".repeat(200));
        book.touch("mcp-session-b", Kind::Mcp);
        book.touch("web-window-a", Kind::Web);
        let snapshot = book.snapshot();
        let clients = snapshot["clients"].as_array().unwrap();
        assert_eq!(clients[0]["agent"], "Cursor 1.2");
        assert_eq!(clients[1]["agent"].as_str().unwrap().len(), AGENT_NAME_MAX);
        assert!(clients[2].get("agent").is_none());
        for client in clients {
            let since = client["connected_at"].as_u64().unwrap();
            assert!(since > 0);
            assert!(client["last_seen"].as_u64().unwrap() >= since);
        }
    }

    #[test]
    fn the_same_client_keeps_one_row() {
        let book = Book::new();
        book.touch("web-window-a", Kind::Web);
        book.touch("web-window-a", Kind::Web);
        let snapshot = book.snapshot();
        assert_eq!(snapshot["clients"].as_array().unwrap().len(), 1);
        assert_eq!(labels(&snapshot), ["W1"]);
        assert_eq!(snapshot["clients"][0]["color"], "#c2410c");
    }

    #[test]
    fn identities_stay_with_the_client() {
        let book = Book::new();
        book.touch("web-window-a", Kind::Web);
        book.touch("web-window-b", Kind::Web);
        book.touch("mcp", Kind::Mcp);
        let first = book.snapshot();
        assert_eq!(labels(&first), ["W1", "W2", "M1"]);
        assert_eq!(first["clients"][0]["color"], "#c2410c");
        assert_eq!(first["clients"][1]["color"], "#0067a5");
        assert_eq!(first["clients"][2]["color"], "#b45309");

        {
            let mut state = book.lock();
            let stale = Instant::now() - Duration::from_secs(10);
            for client in &mut state.live {
                if client.kind == Kind::Web {
                    client.seen = stale;
                }
            }
        }
        book.touch("web-window-a", Kind::Web);
        book.touch("web-window-c", Kind::Web);
        assert_eq!(labels(&book.snapshot()), ["M1", "W1", "W3"]);
    }

    #[test]
    fn a_held_tab_stays_until_its_stream_drops() {
        let book = Book::new();
        let generation = book.hold("web-window-a", Kind::Web);
        {
            let mut state = book.lock();
            let stale = Instant::now() - Duration::from_secs(30);
            for client in &mut state.live {
                client.seen = stale;
            }
        }
        assert_eq!(labels(&book.snapshot()), ["W1"]);
        assert!(!book.release("web-window-a", Kind::Web, generation - 1));
        assert_eq!(labels(&book.snapshot()), ["W1"]);
        assert!(book.release("web-window-a", Kind::Web, generation));
        assert!(book.snapshot()["clients"].as_array().unwrap().is_empty());
    }
}
