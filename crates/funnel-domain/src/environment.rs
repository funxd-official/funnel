use crate::ids::EnvironmentId;
use crate::variables::VariableScope;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Environment {
    pub id: EnvironmentId,
    pub name: String,
    /// Production protection: ask before POST/PUT/DELETE.
    #[serde(default)]
    pub protected: bool,
}

impl Environment {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: EnvironmentId::new(),
            name: name.into(),
            protected: false,
        }
    }
}

/// One row of the variable matrix. Values are keyed by environment;
/// `global` applies when an environment leaves the value empty.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Variable {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub values: BTreeMap<EnvironmentId, String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub global: String,
}

impl Variable {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Default::default()
        }
    }

    pub fn value_in(&self, env: EnvironmentId) -> &str {
        self.values.get(&env).map(String::as_str).unwrap_or("")
    }

    pub fn effective(&self, env: Option<EnvironmentId>) -> &str {
        let own = env.map(|e| self.value_in(e)).unwrap_or("");
        if own.is_empty() {
            &self.global
        } else {
            own
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EnvironmentSet {
    #[serde(default)]
    pub environments: Vec<Environment>,
    #[serde(default)]
    pub variables: Vec<Variable>,
    #[serde(default)]
    pub active: Option<EnvironmentId>,
}

/// A variable that has no value in an environment that other environments
/// do fill in — requests using it will fail there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingValue {
    pub variable: String,
    pub environment: EnvironmentId,
}

impl EnvironmentSet {
    pub fn active_env(&self) -> Option<&Environment> {
        let id = self.active?;
        self.environments.iter().find(|e| e.id == id)
    }

    pub fn get(&self, id: EnvironmentId) -> Option<&Environment> {
        self.environments.iter().find(|e| e.id == id)
    }

    pub fn scope(&self) -> VariableScope {
        let mut scope = VariableScope::new();
        for v in &self.variables {
            scope.insert(v.name.clone(), v.effective(self.active), v.secret);
        }
        scope
    }

    pub fn missing_values(&self) -> Vec<MissingValue> {
        let mut out = Vec::new();
        for v in self.variables.iter().filter(|v| v.global.is_empty()) {
            let filled = self
                .environments
                .iter()
                .filter(|e| !v.value_in(e.id).is_empty())
                .count();
            if filled == 0 {
                continue;
            }
            for e in &self.environments {
                if v.value_in(e.id).is_empty() {
                    out.push(MissingValue {
                        variable: v.name.clone(),
                        environment: e.id,
                    });
                }
            }
        }
        out
    }

    pub fn missing_count(&self, env: EnvironmentId) -> usize {
        self.missing_values().iter().filter(|m| m.environment == env).count()
    }

    pub fn add_environment(&mut self, name: impl Into<String>) -> EnvironmentId {
        let env = Environment::new(name);
        let id = env.id;
        self.environments.push(env);
        if self.active.is_none() {
            self.active = Some(id);
        }
        id
    }

    pub fn remove_environment(&mut self, id: EnvironmentId) {
        self.environments.retain(|e| e.id != id);
        for v in &mut self.variables {
            v.values.remove(&id);
        }
        if self.active == Some(id) {
            self.active = self.environments.first().map(|e| e.id);
        }
    }

    /// Import `KEY=value` lines (a `.env` file) into one environment.
    pub fn import_dotenv(&mut self, env: EnvironmentId, text: &str) -> usize {
        let mut count = 0;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let line = line.strip_prefix("export ").unwrap_or(line);
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let value = value.trim().trim_matches('"').trim_matches('\'');
            let var = match self.variables.iter_mut().find(|v| v.name == key) {
                Some(v) => v,
                None => {
                    self.variables.push(Variable::new(key));
                    self.variables.last_mut().expect("just pushed")
                }
            };
            // A .env has no secret flag; names like TOKEN or DB_PASSWORD are
            // treated as secrets so they go to the keychain, not to disk.
            var.secret |= looks_secret(key);
            var.values.insert(env, value.to_string());
            count += 1;
        }
        count
    }
}

/// `TOKEN`, `api_key`, `DB_PASSWORD`, `clientSecret` → true.
pub fn looks_secret(name: &str) -> bool {
    let n = name.to_ascii_lowercase().replace(['-', '_'], "");
    [
        "token",
        "secret",
        "password",
        "passwd",
        "pwd",
        "apikey",
        "privatekey",
        "auth",
        "credential",
    ]
    .iter()
    .any(|w| n.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_missing_and_resolves_active() {
        let mut set = EnvironmentSet::default();
        let staging = set.add_environment("Staging");
        let prod = set.add_environment("Production");
        let mut key = Variable::new("api_key");
        key.values.insert(staging, "dev-key".into());
        set.variables.push(key);

        let missing = set.missing_values();
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].environment, prod);
        assert_eq!(set.scope().get("api_key"), Some("dev-key"));
    }

    #[test]
    fn imports_dotenv() {
        let mut set = EnvironmentSet::default();
        let env = set.add_environment("Local");
        let n = set.import_dotenv(env, "# c\nHOST=localhost:50051\nexport TOKEN=\"abc\"\n");
        assert_eq!(n, 2);
        assert_eq!(set.scope().get("TOKEN"), Some("abc"));
    }

    #[test]
    fn dotenv_marks_secret_looking_names() {
        let mut set = EnvironmentSet::default();
        let id = set.add_environment("QA");
        set.import_dotenv(id, "API_URL=https://x\nTOKEN=abc\nexport DB_PASSWORD='p'\n");
        let secret = |n: &str| set.variables.iter().find(|v| v.name == n).unwrap().secret;
        assert!(!secret("API_URL"));
        assert!(secret("TOKEN"));
        assert!(secret("DB_PASSWORD"));
    }
}
