//! Header environment for the web UI.
//!
//! Local DynamoDB shows `host:port`. A live session shows the aws-vault
//! profile and region, and keeps the access key masked. Secrets and session
//! tokens are never read.
//!
//! [`credential_exposure`] lists AWS credentials that any program of this user can use without
//! dqlrs, an agent's shell included. It checks only whether they are there and never keeps a
//! value. See `rust-docs/security/attacks/04-agent-runs-dqlrs-or-the-aws-sdk.md`.

use std::path::{Path, PathBuf};

use dql_engine::CallerIdentity;
use serde::Serialize;
use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvFacts {
    pub vault: Option<String>,
    pub region: Option<String>,
    pub default_region: Option<String>,
    pub access_key_id: Option<String>,
    pub expiration: Option<String>,
}

impl EnvFacts {
    pub fn from_env() -> Self {
        Self {
            vault: nonempty("AWS_VAULT"),
            region: nonempty("AWS_REGION"),
            default_region: nonempty("AWS_DEFAULT_REGION"),
            access_key_id: nonempty("AWS_ACCESS_KEY_ID"),
            expiration: nonempty("AWS_CREDENTIAL_EXPIRATION"),
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct EnvironmentView {
    pub kind: &'static str,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expiration: Option<String>,
}

pub fn environment_view(
    local: Option<(&str, u16)>,
    session_region: &str,
    memory: bool,
    facts: &EnvFacts,
) -> EnvironmentView {
    if let Some((host, port)) = local {
        return EnvironmentView {
            kind: "local",
            label: format!("{host}:{port}"),
            profile: None,
            region: None,
            access_key: None,
            expiration: None,
        };
    }
    if memory {
        return EnvironmentView {
            kind: "memory",
            label: "memory".to_string(),
            profile: None,
            region: None,
            access_key: None,
            expiration: None,
        };
    }
    let region = facts
        .region
        .clone()
        .or_else(|| facts.default_region.clone())
        .or_else(|| {
            let region = session_region.trim();
            if region.is_empty() {
                None
            } else {
                Some(region.to_string())
            }
        });
    let profile = facts.vault.clone();
    let label = match (&profile, &region) {
        (Some(profile), Some(region)) => format!("{profile} · {region}"),
        (Some(profile), None) => profile.clone(),
        (None, Some(region)) => region.clone(),
        (None, None) => "aws".to_string(),
    };
    EnvironmentView {
        kind: "aws",
        label,
        profile,
        region,
        access_key: facts.access_key_id.as_deref().map(mask_access_key),
        expiration: facts.expiration.clone(),
    }
}

pub fn identity_payload(identity: &CallerIdentity) -> Value {
    json!({
        "ok": true,
        "account": identity.account,
        "arn": identity.arn,
        "user_id": identity.user_id,
        "principal": principal_from_arn(&identity.arn),
    })
}

pub fn principal_from_arn(arn: &str) -> String {
    let resource = arn.split(':').nth(5).unwrap_or("").trim();
    if resource.is_empty() {
        return String::new();
    }
    let Some((kind, name)) = resource.split_once('/') else {
        return resource.to_string();
    };
    if kind == "assumed-role" {
        let mut parts = name.split('/');
        let role = parts.next().unwrap_or(name);
        return match parts.next() {
            Some(session) if !session.is_empty() => format!("{role} ({session})"),
            _ => role.to_string(),
        };
    }
    name.rsplit('/').next().unwrap_or(name).to_string()
}

fn mask_access_key(key: &str) -> String {
    let key = key.trim();
    let chars: Vec<char> = key.chars().collect();
    if chars.len() < 8 {
        return "••••".to_string();
    }
    let prefix: String = chars.iter().take(4).collect();
    let suffix: String = chars.iter().skip(chars.len() - 4).collect();
    format!("{prefix}…{suffix}")
}

/// An AWS credential source outside dqlrs that an agent can use too.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Exposure {
    pub kind: &'static str,
    pub detail: String,
}

/// Where the AWS SDK looks for credentials, and what the environment says.
#[derive(Debug, Clone)]
pub struct CredentialPlaces {
    pub home: Option<PathBuf>,
    pub credentials_file: Option<PathBuf>,
    pub sso_cache: Option<PathBuf>,
    /// `AWS_ACCESS_KEY_ID` is set.
    pub env_keys: bool,
    /// `AWS_VAULT` is set: aws-vault started this process.
    pub vault: bool,
    /// `AWS_CONFIG_FILE` or `~/.aws/config`.
    pub config_file: Option<PathBuf>,
    /// `AWS_VAULT_FILE_PASSPHRASE` or `AWS_VAULT_PASS_PASSWORD` is set (attack 15).
    pub vault_passphrase: bool,
    /// `AWS_CONTAINER_CREDENTIALS_FULL_URI` is set: aws-vault's `--ecs-server`.
    pub ecs_server: bool,
    /// Seconds until `AWS_CREDENTIAL_EXPIRATION`, when it is set and readable.
    pub expires_in: Option<i64>,
    /// The running `dqlrs`, or its folder, is writable by this non-root user (attack 16).
    pub exe_writable: bool,
}

impl CredentialPlaces {
    pub fn from_env() -> Self {
        let home = nonempty("HOME")
            .or_else(|| nonempty("USERPROFILE"))
            .map(PathBuf::from);
        let credentials_file = nonempty("AWS_SHARED_CREDENTIALS_FILE")
            .map(PathBuf::from)
            .or_else(|| {
                home.as_ref()
                    .map(|home| home.join(".aws").join("credentials"))
            });
        let sso_cache = home
            .as_ref()
            .map(|home| home.join(".aws").join("sso").join("cache"));
        let config_file = nonempty("AWS_CONFIG_FILE")
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|home| home.join(".aws").join("config")));
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs() as i64);
        Self {
            home,
            credentials_file,
            sso_cache,
            env_keys: nonempty("AWS_ACCESS_KEY_ID").is_some(),
            vault: nonempty("AWS_VAULT").is_some(),
            config_file,
            vault_passphrase: nonempty("AWS_VAULT_FILE_PASSPHRASE").is_some()
                || nonempty("AWS_VAULT_PASS_PASSWORD").is_some(),
            ecs_server: nonempty("AWS_CONTAINER_CREDENTIALS_FULL_URI").is_some(),
            expires_in: nonempty("AWS_CREDENTIAL_EXPIRATION")
                .and_then(|text| unix_seconds(&text))
                .map(|at| at - now),
            exe_writable: crate::process_guard::exe_writable(),
        }
    }
}

/// The message shown with a non-empty exposure list.
pub const EXPOSURE_HINT: &str = "Agents and other programs you run can use these AWS credentials directly, without dqlrs, its grants, or the MCP switch. Keep the keys in aws-vault and start dqlrs with `aws-vault exec`; see Credentials in the README.";

/// AWS credentials any program of this user can use without dqlrs. Only for a live AWS session:
/// memory and DynamoDB Local need none.
pub fn credential_exposure(places: &CredentialPlaces) -> Vec<Exposure> {
    let mut found = Vec::new();
    if let Some(file) = &places.credentials_file {
        if holds_access_keys(file) {
            found.push(Exposure {
                kind: "credentials_file",
                detail: format!("{} holds AWS access keys.", shown(file, places)),
            });
        }
    }
    if let Some(cache) = &places.sso_cache {
        if has_json(cache) {
            found.push(Exposure {
                kind: "sso_cache",
                detail: format!("AWS SSO sessions are cached in {}.", shown(cache, places)),
            });
        }
    }
    if places.env_keys && !places.vault {
        found.push(Exposure {
            kind: "environment",
            detail: "AWS keys are in this shell's environment without aws-vault, so programs started from it get them too.".to_string(),
        });
    }
    // Attack 15: settings under which aws-vault hands credentials to an agent's shell too.
    if places.vault_passphrase {
        found.push(Exposure {
            kind: "vault_passphrase",
            detail: "The aws-vault passphrase is in this environment (AWS_VAULT_FILE_PASSPHRASE or AWS_VAULT_PASS_PASSWORD), so any program can unlock the vault.".to_string(),
        });
    }
    if places.vault && !places.env_keys && !places.ecs_server {
        found.push(Exposure {
            kind: "ec2_server",
            detail: "aws-vault seems to serve credentials with --ec2-server, which every local process can read. Use plain aws-vault exec or --ecs-server.".to_string(),
        });
    }
    if places.vault
        && places
            .expires_in
            .is_some_and(|left| left > LONG_SESSION_SECS)
    {
        found.push(Exposure {
            kind: "long_session",
            detail: "This aws-vault session lasts more than an hour; anything that reads it can use it that long. Use a shorter --duration.".to_string(),
        });
    }
    if places.exe_writable {
        found.push(Exposure {
            kind: "binary_writable",
            detail: "This dqlrs, or the folder it is in, can be changed by your user, so a program you run could replace it before the next aws-vault exec. Install dqlrs in a root-owned folder such as /usr/local/bin and call it by full path.".to_string(),
        });
    }
    if let Some(config) = &places.config_file {
        if names_credential_process(config) {
            found.push(Exposure {
                kind: "credential_process",
                detail: format!(
                    "{} has credential_process, so any AWS SDK or CLI started by any program fetches credentials.",
                    shown(config, places)
                ),
            });
        }
    }
    found
}

/// Sessions longer than this are reported.
const LONG_SESSION_SECS: i64 = 60 * 60;

/// Whether an AWS config file sets `credential_process`. Only key names are read.
fn names_credential_process(file: &Path) -> bool {
    std::fs::read_to_string(file).is_ok_and(|text| {
        text.lines().any(|line| {
            line.split_once('=')
                .is_some_and(|(key, _)| key.trim().eq_ignore_ascii_case("credential_process"))
        })
    })
}

/// Seconds since 1970 for an RFC 3339 UTC time such as `2026-12-03T18:04:05Z`.
fn unix_seconds(text: &str) -> Option<i64> {
    let text = text.trim();
    let (date, time) = text.split_once('T')?;
    let mut date = date.split('-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let time = time.strip_suffix('Z')?;
    let mut time = time.split(':');
    let hour: i64 = time.next()?.parse().ok()?;
    let minute: i64 = time.next()?.parse().ok()?;
    let second: i64 = time.next()?.split('.').next()?.parse().ok()?;
    // Days from civil date (Howard Hinnant's algorithm).
    let (y, m) = if month <= 2 {
        (year - 1, month + 9)
    } else {
        (year, month - 3)
    };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

/// Whether a credentials file names an access key. Only the key names are read.
fn holds_access_keys(file: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(file) else {
        return false;
    };
    text.lines().any(|line| {
        line.split_once('=').is_some_and(|(key, value)| {
            key.trim().eq_ignore_ascii_case("aws_access_key_id") && !value.trim().is_empty()
        })
    })
}

fn has_json(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
    })
}

/// `~/…` for a path under the home folder.
fn shown(path: &Path, places: &CredentialPlaces) -> String {
    match places
        .home
        .as_ref()
        .and_then(|home| path.strip_prefix(home).ok())
    {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

fn nonempty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places(home: &Path) -> CredentialPlaces {
        CredentialPlaces {
            home: Some(home.to_path_buf()),
            credentials_file: Some(home.join(".aws").join("credentials")),
            sso_cache: Some(home.join(".aws").join("sso").join("cache")),
            env_keys: false,
            vault: false,
            config_file: Some(home.join(".aws").join("config")),
            vault_passphrase: false,
            ecs_server: false,
            expires_in: None,
            exe_writable: false,
        }
    }

    #[test]
    fn nothing_is_exposed_without_keys_files_or_sso_sessions() {
        let home = tempfile::tempdir().unwrap();
        assert!(credential_exposure(&places(home.path())).is_empty());
        // A config with only a region, and an empty cache folder, are not credentials.
        std::fs::create_dir_all(home.path().join(".aws/sso/cache")).unwrap();
        std::fs::write(
            home.path().join(".aws/credentials"),
            "[default]\nregion = us-east-1\naws_access_key_id =\n",
        )
        .unwrap();
        assert!(credential_exposure(&places(home.path())).is_empty());
        // aws-vault put the keys in the environment: they are this process's alone.
        let mut vaulted = places(home.path());
        vaulted.env_keys = true;
        vaulted.vault = true;
        assert!(credential_exposure(&vaulted).is_empty());
    }

    #[test]
    fn keys_files_sso_sessions_and_bare_environment_keys_are_exposed() {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join(".aws/sso/cache")).unwrap();
        std::fs::write(
            home.path().join(".aws/credentials"),
            "[work]\n AWS_ACCESS_KEY_ID = AKIAIOSFODNN7EXAMPLE\naws_secret_access_key = wJalrXUtnFEMI\n",
        )
        .unwrap();
        std::fs::write(home.path().join(".aws/sso/cache/abc.json"), "{}").unwrap();
        let mut places = places(home.path());
        places.env_keys = true;
        let found = credential_exposure(&places);
        let kinds: Vec<_> = found.iter().map(|item| item.kind).collect();
        assert_eq!(kinds, ["credentials_file", "sso_cache", "environment"]);
        assert_eq!(found[0].detail, "~/.aws/credentials holds AWS access keys.");
        assert_eq!(
            found[1].detail,
            "AWS SSO sessions are cached in ~/.aws/sso/cache."
        );
        // No value from the file is repeated.
        let text = serde_json::to_string(&found).unwrap();
        assert!(!text.contains("AKIA") && !text.contains("wJalr"), "{text}");
    }

    fn facts() -> EnvFacts {
        EnvFacts {
            vault: Some("jonsmith".to_string()),
            region: Some("us-east-1".to_string()),
            default_region: Some("us-west-2".to_string()),
            access_key_id: Some("AKIAIOSFODNN7EXAMPLE".to_string()),
            expiration: Some("2020-04-16T11:16:27Z".to_string()),
        }
    }

    #[test]
    fn local_endpoint_is_only_host_and_port() {
        let view = environment_view(Some(("localhost", 8000)), "us-east-1", false, &facts());
        assert_eq!(view.kind, "local");
        assert_eq!(view.label, "localhost:8000");
        assert!(view.profile.is_none());
        assert!(view.access_key.is_none());
        let json = serde_json::to_string(&view).unwrap();
        assert!(!json.contains("AKIA"));
        assert!(!json.contains("jonsmith"));
    }

    #[test]
    fn memory_hides_ambient_vault_variables() {
        let view = environment_view(None, "us-east-1", true, &facts());
        assert_eq!(view.kind, "memory");
        assert_eq!(view.label, "memory");
        assert!(view.profile.is_none());
    }

    #[test]
    fn aws_label_uses_vault_profile_and_region() {
        let view = environment_view(None, "eu-west-1", false, &facts());
        assert_eq!(view.kind, "aws");
        assert_eq!(view.label, "jonsmith · us-east-1");
        assert_eq!(view.profile.as_deref(), Some("jonsmith"));
        assert_eq!(view.region.as_deref(), Some("us-east-1"));
        assert_eq!(view.access_key.as_deref(), Some("AKIA…MPLE"));
        assert_eq!(view.expiration.as_deref(), Some("2020-04-16T11:16:27Z"));
        let json = serde_json::to_string(&view).unwrap();
        assert!(!json.contains("AKIAIOSFODNN7EXAMPLE"));
    }

    #[test]
    fn aws_falls_back_to_default_region_then_the_session() {
        let mut bare = EnvFacts {
            vault: None,
            region: None,
            default_region: Some("us-west-2".to_string()),
            access_key_id: Some("short".to_string()),
            expiration: None,
        };
        let view = environment_view(None, "eu-west-1", false, &bare);
        assert_eq!(view.label, "us-west-2");
        assert_eq!(view.access_key.as_deref(), Some("••••"));

        bare.default_region = None;
        let view = environment_view(None, "eu-west-1", false, &bare);
        assert_eq!(view.label, "eu-west-1");
        assert!(view.profile.is_none());
        assert!(view.expiration.is_none());
    }

    #[test]
    fn principal_comes_from_the_caller_arn() {
        assert_eq!(
            principal_from_arn("arn:aws:iam::123456789012:user/jonsmith"),
            "jonsmith"
        );
        assert_eq!(
            principal_from_arn("arn:aws:iam::123456789012:user/team/jonsmith"),
            "jonsmith"
        );
        assert_eq!(
            principal_from_arn("arn:aws:sts::123456789012:assumed-role/Admin/jonsmith"),
            "Admin (jonsmith)"
        );
        assert_eq!(
            principal_from_arn("arn:aws:iam::123456789012:role/Admin"),
            "Admin"
        );
        assert_eq!(principal_from_arn("arn:aws:iam::123456789012:root"), "root");
    }

    #[test]
    fn aws_vault_settings_that_serve_agents_are_named() {
        let home = tempfile::tempdir().unwrap();
        // Plain aws-vault exec with a short session: nothing to report.
        let mut vaulted = places(home.path());
        vaulted.vault = true;
        vaulted.env_keys = true;
        vaulted.expires_in = Some(15 * 60);
        assert!(credential_exposure(&vaulted).is_empty());

        let kinds = |places: &CredentialPlaces| {
            credential_exposure(places)
                .into_iter()
                .map(|exposure| exposure.kind)
                .collect::<Vec<_>>()
        };
        let mut long = vaulted.clone();
        long.expires_in = Some(8 * 3600);
        assert_eq!(kinds(&long), ["long_session"]);
        let mut replaceable = vaulted.clone();
        replaceable.exe_writable = true;
        assert_eq!(kinds(&replaceable), ["binary_writable"]);
        let mut passphrase = vaulted.clone();
        passphrase.vault_passphrase = true;
        assert_eq!(kinds(&passphrase), ["vault_passphrase"]);
        // --ec2-server leaves no keys in the environment; --ecs-server sets a container URI.
        let mut ec2 = vaulted.clone();
        ec2.env_keys = false;
        assert_eq!(kinds(&ec2), ["ec2_server"]);
        ec2.ecs_server = true;
        assert!(kinds(&ec2).is_empty());

        std::fs::create_dir_all(home.path().join(".aws")).unwrap();
        std::fs::write(
            home.path().join(".aws/config"),
            "[profile work]\ncredential_process = aws-vault export --format=json work\n",
        )
        .unwrap();
        let found = credential_exposure(&vaulted);
        assert_eq!(found[0].kind, "credential_process");
        assert!(
            found[0].detail.starts_with("~/.aws/config"),
            "{}",
            found[0].detail
        );
        assert!(!found[0].detail.contains("export"), "{}", found[0].detail);
    }

    #[test]
    fn reads_rfc3339_expirations() {
        assert_eq!(unix_seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix_seconds("2026-12-03T18:04:05Z"), Some(1_796_321_045));
        assert_eq!(unix_seconds("2000-02-29T12:00:00.123Z"), Some(951_825_600));
        assert_eq!(unix_seconds("tomorrow"), None);
    }
}
