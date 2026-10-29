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
/// Credential Manager, Secret Service on Linux). Values are also cached in
/// memory so one session never prompts twice for the same item.
pub struct KeyringSecretStore {
    service: &'static str,
    cache: Mutex<HashMap<String, String>>,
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

impl SecretStore for KeyringSecretStore {
    fn get(&self, key: &str) -> Option<String> {
        if let Some(v) = self.cache.lock().expect("secret cache").get(key) {
            return Some(v.clone());
        }
        let value = keyring::Entry::new(self.service, key).ok()?.get_password().ok()?;
        self.cache
            .lock()
            .expect("secret cache")
            .insert(key.to_string(), value.clone());
        Some(value)
    }

    fn set(&self, key: &str, value: &str) -> StorageResult<()> {
        let mut cache = self.cache.lock().expect("secret cache");
        if cache.get(key).is_some_and(|v| v == value) {
            return Ok(());
        }
        cache.insert(key.to_string(), value.to_string());
        keyring::Entry::new(self.service, key)
            .and_then(|e| e.set_password(value))
            .map_err(|e| StorageError(format!("Couldn't save a secret to {STORE_NAME}: {e}")))
    }

    fn delete(&self, key: &str) {
        self.cache.lock().expect("secret cache").remove(key);
        if let Ok(entry) = keyring::Entry::new(self.service, key) {
            let _ = entry.delete_credential();
        }
    }
}
