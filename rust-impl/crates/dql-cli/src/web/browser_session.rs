//! Browser sessions for `dqlrs web`.
//!
//! The page never carries a reusable secret. At startup the server prints a single-use launch
//! link (`/?launch=<code>`). Opening it trades the code for a session cookie (`HttpOnly`,
//! `SameSite=Strict`) and a CSRF token the page fetches from `/api/session`. A later `GET /`
//! serves plain HTML, so a local process that fetches the page learns nothing. See
//! `rust-docs/security/attacks/01-page-serves-the-token.md`.

use std::net::IpAddr;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// How long an unused launch link stays valid.
pub(crate) const LAUNCH_TTL: Duration = Duration::from_secs(5 * 60);

/// The launch code and the sessions it has opened, for one server process.
pub(crate) struct Sessions {
    launch: Mutex<Option<Launch>>,
    sessions: Mutex<Vec<BrowserSession>>,
    port: OnceLock<u16>,
}

struct Launch {
    code: String,
    issued: Instant,
}

#[derive(Clone)]
pub(crate) struct BrowserSession {
    pub(crate) secret: String,
    pub(crate) csrf: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RedeemError {
    /// No code is outstanding, the code does not match, or it was already used.
    Unknown,
    /// The code matched but is older than [`LAUNCH_TTL`].
    Expired,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|err| err.into_inner())
}

impl Sessions {
    pub(crate) fn new() -> Self {
        Self {
            launch: Mutex::new(None),
            sessions: Mutex::new(Vec::new()),
            port: OnceLock::new(),
        }
    }

    /// Record the bound port. It names the cookie and checks `Origin`.
    pub(crate) fn set_port(&self, port: u16) {
        let _ = self.port.set(port);
    }

    pub(crate) fn port(&self) -> Option<u16> {
        self.port.get().copied()
    }

    /// The session cookie's name. Browsers share cookies across ports on one host, so two
    /// servers on `127.0.0.1` need different names.
    pub(crate) fn cookie_name(&self) -> String {
        match self.port() {
            Some(port) => format!("dqlrs_session_{port}"),
            None => "dqlrs_session".to_string(),
        }
    }

    /// A new launch code. It replaces any code not yet used.
    pub(crate) fn mint_launch(&self) -> String {
        let code = random_hex();
        *lock(&self.launch) = Some(Launch {
            code: code.clone(),
            issued: Instant::now(),
        });
        code
    }

    /// Trade a launch code for a new session. The code works once.
    pub(crate) fn redeem(&self, code: &str) -> Result<BrowserSession, RedeemError> {
        let mut launch = lock(&self.launch);
        let Some(current) = launch.as_ref() else {
            return Err(RedeemError::Unknown);
        };
        if !crate::api_token::matches(&current.code, code) {
            return Err(RedeemError::Unknown);
        }
        let expired = current.issued.elapsed() > LAUNCH_TTL;
        *launch = None;
        if expired {
            return Err(RedeemError::Expired);
        }
        drop(launch);
        let session = BrowserSession {
            secret: random_hex(),
            csrf: random_hex(),
        };
        lock(&self.sessions).push(session.clone());
        Ok(session)
    }

    /// The session whose secret is `secret`, compared in constant time.
    pub(crate) fn find(&self, secret: &str) -> Option<BrowserSession> {
        lock(&self.sessions)
            .iter()
            .find(|session| crate::api_token::matches(&session.secret, secret))
            .cloned()
    }

    /// `Set-Cookie` value for a new session.
    pub(crate) fn set_cookie(&self, session: &BrowserSession) -> String {
        format!(
            "{}={}; HttpOnly; SameSite=Strict; Path=/",
            self.cookie_name(),
            session.secret
        )
    }

    /// The session secret from a `Cookie` header, if this server's cookie is in it.
    pub(crate) fn secret_from_cookie_header(&self, header: &str) -> Option<String> {
        let name = self.cookie_name();
        header.split(';').find_map(|pair| {
            let (key, value) = pair.trim().split_once('=')?;
            (key == name).then(|| value.trim().to_string())
        })
    }

    /// Whether `origin` is exactly this server: `http://` plus a loopback host plus this port.
    /// A page on another loopback port is same-site for cookies but not this origin.
    pub(crate) fn is_own_origin(&self, origin: &str) -> bool {
        let Some(rest) = origin.strip_prefix("http://") else {
            return false;
        };
        let Some((host, port)) = split_host_port(rest) else {
            return false;
        };
        loopback_host(host) && port.is_some() && port == self.port()
    }
}

/// Whether a `Host` header names this machine: `localhost` or a loopback address, with or
/// without a port. A rebinding page sends its own hostname here, so this rejects it.
pub(crate) fn allowed_host(header: Option<&str>) -> bool {
    let Some(value) = header.map(str::trim).filter(|value| !value.is_empty()) else {
        return false;
    };
    match split_host_port(value) {
        Some((host, _)) => loopback_host(host),
        None => false,
    }
}

fn loopback_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    bare.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Split `host`, `host:port`, `[v6]`, or `[v6]:port`. A bad port is `None`.
fn split_host_port(value: &str) -> Option<(&str, Option<u16>)> {
    if let Some(rest) = value.strip_prefix('[') {
        let (host, tail) = rest.split_once(']')?;
        let host = &value[..host.len() + 2];
        return match tail.strip_prefix(':') {
            Some(port) => Some((host, Some(port.parse().ok()?))),
            None if tail.is_empty() => Some((host, None)),
            None => None,
        };
    }
    match value.rsplit_once(':') {
        // A second colon means a bare IPv6 address without brackets.
        Some((host, _)) if host.contains(':') => Some((value, None)),
        Some((host, port)) => Some((host, Some(port.parse().ok()?))),
        None => Some((value, None)),
    }
}

fn random_hex() -> String {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).expect("operating system random number generator");
    let mut out = String::with_capacity(64);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launch_code_works_once() {
        let sessions = Sessions::new();
        let code = sessions.mint_launch();
        let session = sessions.redeem(&code).unwrap();
        assert_eq!(session.secret.len(), 64);
        assert_ne!(session.secret, session.csrf);
        assert!(sessions.find(&session.secret).is_some());
        assert_eq!(sessions.redeem(&code).err(), Some(RedeemError::Unknown));
    }

    #[test]
    fn a_wrong_or_replaced_code_is_refused() {
        let sessions = Sessions::new();
        assert_eq!(
            sessions.redeem("anything").err(),
            Some(RedeemError::Unknown)
        );
        let old = sessions.mint_launch();
        let new = sessions.mint_launch();
        assert_eq!(sessions.redeem(&old).err(), Some(RedeemError::Unknown));
        assert!(sessions.redeem(&new).is_ok());
        assert!(sessions.find("not-a-session").is_none());
    }

    #[test]
    fn an_old_code_is_expired_and_spent() {
        let sessions = Sessions::new();
        let code = sessions.mint_launch();
        lock(&sessions.launch).as_mut().unwrap().issued =
            Instant::now() - LAUNCH_TTL - Duration::from_secs(1);
        assert_eq!(sessions.redeem(&code).err(), Some(RedeemError::Expired));
        assert_eq!(sessions.redeem(&code).err(), Some(RedeemError::Unknown));
    }

    #[test]
    fn the_cookie_is_named_for_the_port_and_read_back() {
        let sessions = Sessions::new();
        sessions.set_port(8765);
        let session = sessions.redeem(&sessions.mint_launch()).unwrap();
        let cookie = sessions.set_cookie(&session);
        assert!(cookie.starts_with("dqlrs_session_8765="), "{cookie}");
        assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));
        let header = format!(
            "other=1; dqlrs_session_9999=x; dqlrs_session_8765={}",
            session.secret
        );
        assert_eq!(
            sessions.secret_from_cookie_header(&header),
            Some(session.secret)
        );
        assert_eq!(
            sessions.secret_from_cookie_header("dqlrs_session_9999=x"),
            None
        );
    }

    #[test]
    fn only_loopback_hosts_are_allowed() {
        for host in [
            "127.0.0.1:8765",
            "localhost:8765",
            "LOCALHOST",
            "[::1]:8765",
            "127.0.0.2",
            "[::1]",
        ] {
            assert!(allowed_host(Some(host)), "{host}");
        }
        for host in [
            "attacker.example:8765",
            "attacker.example",
            "10.0.0.5:8765",
            "",
            "127.0.0.1:x",
            "[::1]x",
        ] {
            assert!(!allowed_host(Some(host)), "{host}");
        }
        assert!(!allowed_host(None));
    }

    #[test]
    fn own_origin_needs_the_same_port() {
        let sessions = Sessions::new();
        sessions.set_port(8765);
        assert!(sessions.is_own_origin("http://127.0.0.1:8765"));
        assert!(sessions.is_own_origin("http://localhost:8765"));
        assert!(sessions.is_own_origin("http://[::1]:8765"));
        assert!(!sessions.is_own_origin("http://127.0.0.1:3000"));
        assert!(!sessions.is_own_origin("http://localhost"));
        assert!(!sessions.is_own_origin("https://127.0.0.1:8765"));
        assert!(!sessions.is_own_origin("http://attacker.example:8765"));
    }
}
