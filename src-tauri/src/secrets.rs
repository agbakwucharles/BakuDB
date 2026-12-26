//! Credential storage. Secrets only ever live in the OS keychain (macOS Keychain, Windows
//! Credential Manager, Linux Secret Service) or in zeroizing memory for a live session.

use bakudb_core::{
    config::Secret,
    error::{Error, Kind, Result},
};
use std::{
    collections::HashMap,
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};
use zeroize::Zeroizing;

const SERVICE: &str = "app.techwithbaku.bakudb";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretKind {
    /// Password of the database user
    Password,
    /// SSH password or key passphrase
    Ssh,
}

impl SecretKind {
    fn suffix(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Ssh => "ssh",
        }
    }
}

fn account(profile_id: &str, kind: SecretKind) -> String {
    format!("{profile_id}:{}", kind.suffix())
}

/// Calls may block on the OS, so async code goes through `spawn_blocking`.
pub trait SecretStore: Send + Sync {
    fn get(&self, profile_id: &str, kind: SecretKind) -> Result<Option<Secret>>;
    fn set(&self, profile_id: &str, kind: SecretKind, value: &str) -> Result<()>;
    fn delete(&self, profile_id: &str, kind: SecretKind) -> Result<()>;
}

pub struct KeyringStore;

fn keyring_err(e: impl std::fmt::Display) -> Error {
    Error::new(Kind::Credentials, format!("The system credential store is unavailable: {e}"))
}

impl KeyringStore {
    fn entry(id: &str, kind: SecretKind) -> Result<keyring::Entry> {
        keyring::Entry::new(SERVICE, &account(id, kind)).map_err(keyring_err)
    }
}

impl SecretStore for KeyringStore {
    fn get(&self, id: &str, kind: SecretKind) -> Result<Option<Secret>> {
        match Self::entry(id, kind)?.get_password() {
            Ok(p) => Ok(Some(Zeroizing::new(p))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(keyring_err(e)),
        }
    }
    fn set(&self, id: &str, kind: SecretKind, value: &str) -> Result<()> {
        Self::entry(id, kind)?.set_password(value).map_err(keyring_err)
    }
    fn delete(&self, id: &str, kind: SecretKind) -> Result<()> {
        match Self::entry(id, kind)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(keyring_err(e)),
        }
    }
}

/// In-memory store for tests.
#[derive(Default)]
pub struct MemoryStore {
    values: Mutex<HashMap<String, Secret>>,
    /// Refuses everything, like a keychain that is locked
    pub locked: AtomicBool,
}
impl MemoryStore {
    fn values(&self) -> Result<MutexGuard<'_, HashMap<String, Secret>>> {
        if self.locked.load(Ordering::Relaxed) { Err(keyring_err("it is locked")) } else { Ok(self.values.lock().unwrap()) }
    }
}

impl SecretStore for MemoryStore {
    fn get(&self, id: &str, kind: SecretKind) -> Result<Option<Secret>> {
        Ok(self.values()?.get(&account(id, kind)).cloned())
    }
    fn set(&self, id: &str, kind: SecretKind, value: &str) -> Result<()> {
        self.values()?.insert(account(id, kind), Zeroizing::new(value.into()));
        Ok(())
    }
    fn delete(&self, id: &str, kind: SecretKind) -> Result<()> {
        self.values()?.remove(&account(id, kind));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_are_separate() {
        let s = MemoryStore::default();
        s.set("a", SecretKind::Password, "pw").unwrap();
        assert!(s.get("a", SecretKind::Ssh).unwrap().is_none());
        assert_eq!(&**s.get("a", SecretKind::Password).unwrap().unwrap(), "pw");
        s.delete("a", SecretKind::Password).unwrap();
        assert!(s.get("a", SecretKind::Password).unwrap().is_none());
    }

    /// Uses the real store of this system, so it only runs when asked for:
    /// `cargo test -p bakudb --lib -- --ignored system_store`
    #[test]
    #[ignore = "touches the credential store of this system"]
    fn system_store() {
        let (s, id) = (KeyringStore, format!("test-{}", uuid::Uuid::new_v4()));
        assert!(s.get(&id, SecretKind::Password).unwrap().is_none());
        s.set(&id, SecretKind::Password, "pä ss").unwrap();
        s.set(&id, SecretKind::Password, "p@ss 'wörd").unwrap();
        let got = s.get(&id, SecretKind::Password);
        s.delete(&id, SecretKind::Password).unwrap();
        assert_eq!(got.unwrap().unwrap().as_str(), "p@ss 'wörd");
        assert!(s.get(&id, SecretKind::Password).unwrap().is_none());
        s.delete(&id, SecretKind::Password).unwrap();
    }
}
