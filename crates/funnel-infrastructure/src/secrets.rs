use funnel_application::ports::{SecretStore, StorageError, StorageResult};
use std::collections::HashMap;
use std::sync::Mutex;

const SERVICE: &str = "app.funnel.secrets";

/// What the OS calls its secret store, for error messages.
const STORE_NAME: &str = if cfg!(target_os = "windows") {
    "Windows Credential Manager"
} else {
    "the OS keychain"
};

/// Secret variable values in the OS keychain (macOS Keychain, Windows
/// Credential Manager, Secret Service on Linux). What the keychain said is
/// cached in memory — values and "not there" — so one session never asks
/// twice for the same item: each call can block (and, on macOS, prompt).
pub struct KeyringSecretStore {
    service: &'static str,
    cache: Mutex<HashMap<String, Option<String>>>,
    /// The first read that failed, until it's reported.
    error: Mutex<Option<String>>,
}

impl Default for KeyringSecretStore {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyringSecretStore {
    pub fn new() -> Self {
        Self::with_service(SERVICE)
    }

    /// Git account tokens use service `funnel`, account `<provider>:<host>:<user>`.
    pub fn with_service(service: &'static str) -> Self {
        Self {
            service,
            cache: Mutex::default(),
            error: Mutex::default(),
        }
    }
}

/// Process-local secrets, for tests and `FUNNEL_SECRETS=memory`.
#[derive(Default)]
pub struct MemorySecretStore(Mutex<HashMap<String, String>>);

impl SecretStore for MemorySecretStore {
    fn get(&self, key: &str) -> Option<String> {
        self.0.lock().expect("secret map").get(key).cloned()
    }

    fn set(&self, key: &str, value: &str) -> StorageResult<()> {
        self.0.lock().expect("secret map").insert(key.into(), value.into());
        Ok(())
    }

    fn delete(&self, key: &str) {
        self.0.lock().expect("secret map").remove(key);
    }
}

impl KeyringSecretStore {
    /// `Some(None)`: the keychain is known not to have it.
    fn cached(&self, key: &str) -> Option<Option<String>> {
        self.cache.lock().expect("secret cache").get(key).cloned()
    }

    fn remember(&self, key: &str, value: Option<String>) {
        self.cache.lock().expect("secret cache").insert(key.to_string(), value);
    }
}

impl SecretStore for KeyringSecretStore {
    fn get(&self, key: &str) -> Option<String> {
        if let Some(v) = self.cached(key) {
            return v;
        }
        let value = match read(keyring::Entry::new(self.service, key).and_then(|e| e.get_password())) {
            Ok(value) => value,
            Err(e) => {
                self.error.lock().expect("secret error").get_or_insert(e);
                None
            }
        };
        // A failed read is remembered as "not there" too: asking again would
        // prompt again, and `delete` then leaves the value it couldn't see.
        self.remember(key, value.clone());
        value
    }

    fn take_error(&self) -> Option<String> {
        self.error.lock().expect("secret error").take()
    }

    // The cache lock is never held during a keychain call: it can block,
    // and Git reads tokens from another thread meanwhile.
    fn set(&self, key: &str, value: &str) -> StorageResult<()> {
        if self.cached(key).is_some_and(|v| v.as_deref() == Some(value)) {
            return Ok(());
        }
        keyring::Entry::new(self.service, key)
            .and_then(|e| e.set_password(value))
            .map_err(|e| StorageError(format!("Couldn't save a secret to {STORE_NAME}: {e}")))?;
        self.remember(key, Some(value.to_string()));
        Ok(())
    }

    fn delete(&self, key: &str) {
        // Saving environments deletes every empty secret: skip the ones
        // already known to be gone.
        if matches!(self.cached(key), Some(None)) {
            return;
        }
        if let Ok(entry) = keyring::Entry::new(self.service, key) {
            let _ = entry.delete_credential();
        }
        self.remember(key, None);
    }
}

/// A keychain read: `Ok(None)` only when the item really isn't there.
fn read(result: keyring::Result<String>) -> Result<Option<String>, String> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(format!(
            "Couldn't read secrets from {STORE_NAME}: {e}. Their values are empty until Funnel is opened again."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_keychain_that_cant_be_read_isnt_an_empty_one() {
        assert_eq!(read(Ok("v".into())), Ok(Some("v".into())));
        assert_eq!(read(Err(keyring::Error::NoEntry)), Ok(None));
        let refused = read(Err(keyring::Error::NoStorageAccess("denied".into())));
        assert!(refused.is_err_and(|e| e.contains("Couldn't read secrets")));
    }
}
