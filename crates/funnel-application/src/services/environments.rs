use crate::ports::{EnvironmentRepository, SecretStore, StorageError, StorageResult};
use funnel_domain::{EnvironmentId, EnvironmentSet};
use std::sync::Arc;

/// Use case: load and save environments, routing secret values to the
/// secret store so they never reach disk or Git.
pub struct EnvironmentService {
    repo: Arc<dyn EnvironmentRepository>,
    secrets: Arc<dyn SecretStore>,
}

impl EnvironmentService {
    pub fn new(repo: Arc<dyn EnvironmentRepository>, secrets: Arc<dyn SecretStore>) -> Self {
        Self { repo, secrets }
    }

    /// The saved environments, or an empty set and why they couldn't be read.
    pub fn load(&self) -> (EnvironmentSet, Option<StorageError>) {
        let (mut set, problem) = match self.repo.load() {
            Ok(set) => (set, None),
            Err(e) => (EnvironmentSet::default(), Some(e)),
        };
        let env_ids: Vec<EnvironmentId> = set.environments.iter().map(|e| e.id).collect();
        for var in set.variables.iter_mut().filter(|v| v.secret) {
            for env in &env_ids {
                if let Some(value) = self.secrets.get(&secret_key(&var.name, *env)) {
                    var.values.insert(*env, value);
                }
            }
            if let Some(value) = self.secrets.get(&global_key(&var.name)) {
                var.global = value;
            }
        }
        (set, problem)
    }

    pub fn save(&self, set: &EnvironmentSet) -> StorageResult<()> {
        let mut public = set.clone();
        for var in public.variables.iter_mut().filter(|v| v.secret) {
            for (env, value) in std::mem::take(&mut var.values) {
                let key = secret_key(&var.name, env);
                if value.is_empty() {
                    self.secrets.delete(&key);
                } else {
                    self.secrets.set(&key, &value)?;
                }
                // Keep the key so the matrix knows a value exists elsewhere.
                var.values.insert(env, String::new());
            }
            // A secret's Globals value goes to the keychain as well.
            let global = std::mem::take(&mut var.global);
            if global.is_empty() {
                self.secrets.delete(&global_key(&var.name));
            } else {
                self.secrets.set(&global_key(&var.name), &global)?;
            }
        }
        // What was saved before and isn't a secret any more (deleted, renamed)
        // leaves the keychain too. Undo writes the values again.
        let gone = self.repo.load().map(|old| keys(&old)).unwrap_or_default();
        self.repo.save(&public)?;
        let kept = keys(&public);
        for key in gone.iter().filter(|k| !kept.contains(k)) {
            self.secrets.delete(key);
        }
        Ok(())
    }
}

/// Every keychain key a set can have.
fn keys(set: &EnvironmentSet) -> Vec<String> {
    set.variables
        .iter()
        .filter(|v| v.secret)
        .flat_map(|v| {
            v.values
                .keys()
                .map(|env| secret_key(&v.name, *env))
                .chain([global_key(&v.name)])
                .collect::<Vec<_>>()
        })
        .collect()
}

fn secret_key(variable: &str, env: EnvironmentId) -> String {
    format!("{env}/{variable}")
}

fn global_key(variable: &str) -> String {
    format!("globals/{variable}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use funnel_domain::Variable;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MemRepo(Mutex<EnvironmentSet>);
    impl EnvironmentRepository for MemRepo {
        fn load(&self) -> StorageResult<EnvironmentSet> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn save(&self, set: &EnvironmentSet) -> StorageResult<()> {
            *self.0.lock().unwrap() = set.clone();
            Ok(())
        }
    }

    #[derive(Default)]
    struct MemSecrets(Mutex<HashMap<String, String>>);
    impl SecretStore for MemSecrets {
        fn get(&self, key: &str) -> Option<String> {
            self.0.lock().unwrap().get(key).cloned()
        }
        fn set(&self, key: &str, value: &str) -> Result<(), StorageError> {
            self.0.lock().unwrap().insert(key.into(), value.into());
            Ok(())
        }
        fn delete(&self, key: &str) {
            self.0.lock().unwrap().remove(key);
        }
    }

    #[test]
    fn secrets_never_reach_the_repository() {
        let repo = Arc::new(MemRepo::default());
        let service = EnvironmentService::new(repo.clone(), Arc::new(MemSecrets::default()));
        let mut set = EnvironmentSet::default();
        let env = set.add_environment("Staging");
        let mut pw = Variable::new("pw");
        pw.secret = true;
        pw.values.insert(env, "hunter2".into());
        set.variables.push(pw);

        service.save(&set).unwrap();
        assert_eq!(repo.0.lock().unwrap().variables[0].value_in(env), "");
        assert_eq!(service.load().0.variables[0].value_in(env), "hunter2");
    }

    #[test]
    fn a_deleted_secret_doesnt_come_back() {
        let secrets = Arc::new(MemSecrets::default());
        let service = EnvironmentService::new(Arc::new(MemRepo::default()), secrets.clone());
        let mut set = EnvironmentSet::default();
        let env = set.add_environment("Staging");
        let mut token = Variable::new("token");
        token.secret = true;
        token.values.insert(env, "old".into());
        set.variables.push(token);
        service.save(&set).unwrap();
        let before = set.clone();

        set.variables.clear();
        service.save(&set).unwrap();
        assert_eq!(secrets.get(&secret_key("token", env)), None);
        // Undo.
        service.save(&before).unwrap();
        assert_eq!(service.load().0.variables[0].value_in(env), "old");
        // Its environment goes: the value too.
        let mut set = before;
        set.remove_environment(env);
        service.save(&set).unwrap();
        assert_eq!(secrets.get(&secret_key("token", env)), None);
    }

    #[test]
    fn a_secret_globals_value_goes_to_the_keychain_too() {
        let repo = Arc::new(MemRepo::default());
        let service = EnvironmentService::new(repo.clone(), Arc::new(MemSecrets::default()));
        let mut set = EnvironmentSet::default();
        set.add_environment("Testing");
        set.variables.push(Variable {
            name: "api_key".into(),
            secret: true,
            in_globals: true,
            global: "k-123".into(),
            ..Default::default()
        });
        service.save(&set).unwrap();
        assert_eq!(repo.0.lock().unwrap().variables[0].global, "");
        assert_eq!(service.load().0.variables[0].global, "k-123");
    }
}
