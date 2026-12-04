//! The cache key on Linux: one item in a Secret Service collection of its own.
//!
//! The collection has its own password, set when the desktop's keyring creates it. dqlrs
//! unlocks it (the keyring asks for that password), reads or writes the key, and locks it
//! again, so each dqlrs process asks once. The login collection, which is unlocked for the
//! whole session, held the key in older versions; the first unlock moves it here.
//!
//! gnome-keyring's unlock prompt offers "Automatically unlock this keyring whenever I'm logged
//! in", ticked by default. Ticked, it saves the password in the login keyring and later unlocks
//! ask nothing: the keyring still opens a prompt, but completes it at once without showing it.
//! dqlrs runs the unlock prompt itself, and refuses one that completes faster than anyone could
//! type a password.

use std::collections::HashMap;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use futures_util::StreamExt;

use secret_service::blocking::{Collection, SecretService};
use secret_service::{EncryptionType, Error};
use zbus::{OwnedObjectPath, OwnedVariant};
use zeroize::Zeroizing;

/// The collection's label.
const COLLECTION: &str = "dqlrs";
const CONTENT_TYPE: &str = "text/plain";
const SECRETS: &str = "org.freedesktop.secrets";

/// No one reads an unlock prompt and types a password in less time than this.
const FASTEST_ANSWER: Duration = Duration::from_millis(300);

pub(crate) const SAVED_PASSWORD: &str =
    "the dqlrs keyring opened without asking for its password, \
because the password is saved in the login keyring. In Passwords and Keys, delete \
\"Unlock password for: dqlrs\" from the Login keyring, and leave \"Automatically unlock\" \
unticked the next time dqlrs asks";

/// How long the keyring's prompts are waited for.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(120);

/// What the caller stores and how it reads the stored text back.
pub(crate) struct Entry<'a> {
    pub service: &'a str,
    pub kind: &'a str,
    pub label: &'a str,
    /// A new secret, used when neither collection holds one. Returned with `created`.
    pub fresh: Zeroizing<String>,
}

pub(crate) struct Loaded {
    pub secret: Zeroizing<String>,
    pub created: bool,
    pub moved: bool,
}

/// Unlock the dqlrs collection, read the entry or store it, lock the collection again.
pub(crate) fn load_or_store(entry: Entry<'_>) -> Result<Loaded, String> {
    let service = entry.service.to_string();
    let kind = entry.kind.to_string();
    let label = entry.label.to_string();
    let fresh = entry.fresh;
    let (sender, receiver) = mpsc::sync_channel(1);
    // The blocking client runs its own executor; a thread keeps it out of any runtime the
    // caller is in, and lets an unanswered prompt time out.
    std::thread::spawn(move || {
        let _ = sender.send(run(&service, &kind, &label, fresh));
    });
    receiver
        .recv_timeout(PROMPT_TIMEOUT)
        .unwrap_or_else(|_| Err("the keyring prompt was not answered in time".to_string()))
}

fn run(service: &str, kind: &str, label: &str, fresh: Zeroizing<String>) -> Result<Loaded, String> {
    let ss = SecretService::connect(EncryptionType::Dh).map_err(text)?;
    let (collection, created) = find_or_create(&ss)?;
    // Created just now, it is unlocked. Unlocked by another dqlrs process, it is used as is.
    if !created && collection.is_locked().map_err(text)? {
        match unlock(&collection.collection_path)? {
            Unlock::Asked => {}
            Unlock::WithoutAsking => {
                let _ = collection.lock();
                return Err(SAVED_PASSWORD.to_string());
            }
        }
    }
    let result = read_or_store(&ss, &collection, service, kind, label, fresh);
    // Locked again whatever happened, so the next process has to ask.
    let relocked = collection.lock().map_err(text);
    let loaded = result?;
    relocked.map_err(|err| format!("could not lock the dqlrs keyring again ({err})"))?;
    Ok(loaded)
}

enum Unlock {
    Asked,
    WithoutAsking,
}

/// Unlock the collection, running the keyring's prompt here so its timing can be seen.
fn unlock(path: &OwnedObjectPath) -> Result<Unlock, String> {
    let zbus = |err: zbus::Error| format!("secret service: {err}");
    zruntime::block_on(async {
        let conn = zbus::Connection::session().await.map_err(zbus)?;
        let service = zbus::Proxy::new(
            &conn,
            SECRETS,
            "/org/freedesktop/secrets",
            "org.freedesktop.Secret.Service",
        )
        .await
        .map_err(zbus)?;
        let (unlocked, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) = service
            .call("Unlock", &(vec![path.as_ref()],))
            .await
            .map_err(zbus)?;
        if prompt.as_str() == "/" {
            return if unlocked.contains(path) {
                Ok(Unlock::WithoutAsking)
            } else {
                Err("the keyring did not unlock the dqlrs collection".to_string())
            };
        }
        let prompt = zbus::Proxy::new(
            &conn,
            SECRETS,
            prompt.as_ref(),
            "org.freedesktop.Secret.Prompt",
        )
        .await
        .map_err(zbus)?;
        let mut completed = prompt.receive_signal("Completed").await.map_err(zbus)?;
        let started = Instant::now();
        let () = prompt.call("Prompt", &("",)).await.map_err(zbus)?;
        let signal = completed
            .next()
            .await
            .ok_or_else(|| "the keyring prompt went away".to_string())?;
        let elapsed = started.elapsed();
        let (dismissed, _result): (bool, OwnedVariant) =
            signal.body().deserialize().map_err(zbus)?;
        if dismissed {
            Err("the keyring unlock was dismissed".to_string())
        } else if elapsed < FASTEST_ANSWER {
            Ok(Unlock::WithoutAsking)
        } else {
            Ok(Unlock::Asked)
        }
    })
}

/// The dqlrs collection, and whether it was created just now (and so is unlocked).
fn find_or_create<'a>(ss: &'a SecretService<'a>) -> Result<(Collection<'a>, bool), String> {
    // Found by its label: gnome-keyring keeps no alias but `default`.
    for collection in ss.get_all_collections().map_err(text)? {
        if collection.get_label().map_err(text)? == COLLECTION {
            return Ok((collection, false));
        }
    }
    ss.create_collection(COLLECTION, "")
        .map(|collection| (collection, true))
        .map_err(|err| match err {
            Error::Prompt => "creating the dqlrs keyring was dismissed".to_string(),
            err => format!("could not create the dqlrs keyring ({err})"),
        })
}

fn read_or_store(
    ss: &SecretService<'_>,
    collection: &Collection<'_>,
    service: &str,
    kind: &str,
    label: &str,
    fresh: Zeroizing<String>,
) -> Result<Loaded, String> {
    let attributes = HashMap::from([("service", service), ("kind", kind)]);
    if let Some(item) = collection
        .search_items(attributes.clone())
        .map_err(text)?
        .into_iter()
        .next()
    {
        let secret = Zeroizing::new(item.get_secret().map_err(text)?);
        return Ok(Loaded {
            secret: utf8(&secret)?,
            created: false,
            moved: false,
        });
    }
    let older = older_item(ss, collection, &attributes)?;
    let (secret, created) = match &older {
        Some(secret) => (secret.clone(), false),
        None => (fresh, true),
    };
    collection
        .create_item(
            label,
            attributes.clone(),
            secret.as_bytes(),
            true,
            CONTENT_TYPE,
        )
        .map_err(text)?;
    let moved = older.is_some();
    if moved {
        if let Ok(default) = ss.get_default_collection() {
            for item in default.search_items(attributes).map_err(text)? {
                item.delete().map_err(text)?;
            }
        }
    }
    Ok(Loaded {
        secret,
        created,
        moved,
    })
}

/// The key as older versions stored it, in the default (login) collection.
fn older_item(
    ss: &SecretService<'_>,
    ours: &Collection<'_>,
    attributes: &HashMap<&str, &str>,
) -> Result<Option<Zeroizing<String>>, String> {
    let default = match ss.get_default_collection() {
        Ok(default) => default,
        Err(Error::NoResult) => return Ok(None),
        Err(err) => return Err(text(err)),
    };
    if default.collection_path == ours.collection_path {
        return Ok(None);
    }
    if default.is_locked().map_err(text)? {
        return Ok(None);
    }
    match default
        .search_items(attributes.clone())
        .map_err(text)?
        .first()
    {
        Some(item) => {
            let secret = Zeroizing::new(item.get_secret().map_err(text)?);
            utf8(&secret).map(Some)
        }
        None => Ok(None),
    }
}

fn utf8(bytes: &[u8]) -> Result<Zeroizing<String>, String> {
    std::str::from_utf8(bytes)
        .map(|text| Zeroizing::new(text.to_string()))
        .map_err(|_| "the stored key is not text".to_string())
}

fn text(err: Error) -> String {
    format!("secret service: {err}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run with a desktop keyring, for example by `scripts/keyring-test.sh`, which starts one
    /// under a virtual display and answers its prompts.
    #[test]
    #[ignore = "needs a desktop keyring that can prompt"]
    fn the_collection_is_locked_after_each_use_and_takes_over_the_login_item() {
        let service = "dqlrs-test";
        let kind = format!("cache-key-{}", std::process::id());
        let entry = |fresh: &str| Entry {
            service,
            kind: &kind,
            label: "dqlrs test key",
            fresh: Zeroizing::new(fresh.to_string()),
        };
        let locked = || {
            let ss = SecretService::connect(EncryptionType::Dh).unwrap();
            let (collection, _) = find_or_create(&ss).unwrap();
            collection.is_locked().unwrap()
        };

        // An item where older versions kept it.
        let older_kind = format!("{kind}-older");
        {
            let ss = SecretService::connect(EncryptionType::Dh).unwrap();
            let login = ss.get_default_collection().unwrap();
            login.ensure_unlocked().unwrap();
            let attributes = HashMap::from([("service", service), ("kind", older_kind.as_str())]);
            login
                .create_item("older", attributes, b"old-secret", true, CONTENT_TYPE)
                .unwrap();
        }
        let older = load_or_store(Entry {
            kind: &older_kind,
            ..entry("unused")
        })
        .unwrap();
        assert_eq!(older.secret.as_str(), "old-secret");
        assert!(older.moved && !older.created);
        {
            let ss = SecretService::connect(EncryptionType::Dh).unwrap();
            let login = ss.get_default_collection().unwrap();
            let attributes = HashMap::from([("service", service), ("kind", older_kind.as_str())]);
            assert!(login.search_items(attributes).unwrap().is_empty());
        }
        assert!(locked());

        let first = load_or_store(entry("first-secret")).unwrap();
        assert!(first.created && !first.moved);
        assert_eq!(first.secret.as_str(), "first-secret");
        assert!(locked());

        let second = load_or_store(entry("second-secret")).unwrap();
        assert!(!second.created && !second.moved);
        assert_eq!(second.secret.as_str(), "first-secret");
        assert!(locked());
    }

    /// The keyring's prompts are answered with "Automatically unlock" left ticked.
    #[test]
    #[ignore = "needs a desktop keyring that can prompt"]
    fn an_unlock_that_does_not_ask_is_refused() {
        let kind = format!("cache-key-{}", std::process::id());
        let entry = || Entry {
            service: "dqlrs-test",
            kind: &kind,
            label: "dqlrs test key",
            fresh: Zeroizing::new("a-secret".to_string()),
        };
        // Creates the keyring, then unlocks it once with the box ticked.
        load_or_store(entry()).unwrap();
        load_or_store(entry()).unwrap();
        let err = load_or_store(entry()).err().unwrap();
        assert_eq!(err, SAVED_PASSWORD);
        let ss = SecretService::connect(EncryptionType::Dh).unwrap();
        let (collection, _) = find_or_create(&ss).unwrap();
        assert!(collection.is_locked().unwrap());
    }
}
