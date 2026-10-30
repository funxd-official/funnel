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

/// The shareable part of the environments: names, descriptions and flags,
/// never values. Lives in the workspace (and so in Git) so a teammate who
/// checks it out sees which variables to fill in.
///
/// In the file every environment lists the variables under it (they are
/// the same for all: each environment has its own value for each one), one
/// line each: `token: API token (secret)`. Older forms — a list of
/// `{name, description, secret}`, or one `variables:` list at the top —
/// are still read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EnvironmentTemplate {
    pub environments: Vec<TemplateEnvironment>,
    pub variables: Vec<TemplateVariable>,
}

/// How [`EnvironmentTemplate`] is written.
#[derive(Serialize, Deserialize)]
struct TemplateFile {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    environments: Vec<TemplateFileEnvironment>,
    /// Only when there's no environment to put them under (and from older files).
    #[serde(default, skip_serializing_if = "TemplateVars::is_empty")]
    variables: TemplateVars,
}

#[derive(Serialize, Deserialize)]
struct TemplateFileEnvironment {
    name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    protected: bool,
    #[serde(default, skip_serializing_if = "TemplateVars::is_empty")]
    variables: TemplateVars,
}

/// Variables in the file: `name: description`, ` (secret)` at the end of a
/// secret one, nothing after the colon when there's neither. A list of
/// `{name, description, secret}` (the older form) is read too.
#[derive(Default)]
struct TemplateVars(Vec<TemplateVariable>);

const SECRET_SUFFIX: &str = "(secret)";

impl TemplateVars {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Serialize for TemplateVars {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = s.serialize_map(Some(self.0.len()))?;
        for v in &self.0 {
            let text = match (v.description.trim(), v.secret) {
                ("", false) => None,
                ("", true) => Some(SECRET_SUFFIX.to_string()),
                (d, false) => Some(d.to_string()),
                (d, true) => Some(format!("{d} {SECRET_SUFFIX}")),
            };
            map.serialize_entry(&v.name, &text)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for TemplateVars {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = TemplateVars;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("variables as `name: description`, or a list")
            }

            fn visit_unit<E: serde::de::Error>(self) -> Result<TemplateVars, E> {
                Ok(TemplateVars::default())
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<TemplateVars, A::Error> {
                let mut out = Vec::new();
                while let Some((name, text)) = map.next_entry::<String, Option<String>>()? {
                    let text = text.unwrap_or_default();
                    let text = text.trim();
                    let (description, secret) = match text.strip_suffix(SECRET_SUFFIX) {
                        Some(rest) => (rest.trim_end(), true),
                        None => (text, false),
                    };
                    out.push(TemplateVariable {
                        name,
                        description: description.to_string(),
                        secret,
                    });
                }
                Ok(TemplateVars(out))
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<TemplateVars, A::Error> {
                let mut out = Vec::new();
                while let Some(v) = seq.next_element::<TemplateVariable>()? {
                    out.push(v);
                }
                Ok(TemplateVars(out))
            }
        }
        d.deserialize_any(Visitor)
    }
}

impl Serialize for EnvironmentTemplate {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let nested = !self.environments.is_empty();
        TemplateFile {
            environments: self
                .environments
                .iter()
                .map(|e| TemplateFileEnvironment {
                    name: e.name.clone(),
                    protected: e.protected,
                    variables: TemplateVars(self.variables.clone()),
                })
                .collect(),
            variables: TemplateVars(if nested { Vec::new() } else { self.variables.clone() }),
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for EnvironmentTemplate {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let file = TemplateFile::deserialize(d)?;
        let mut variables: Vec<TemplateVariable> = Vec::new();
        let all = file
            .variables
            .0
            .into_iter()
            .chain(file.environments.iter().flat_map(|e| e.variables.0.iter().cloned()));
        for v in all {
            match variables.iter_mut().find(|x| x.name == v.name) {
                Some(x) => {
                    x.secret |= v.secret;
                    if x.description.is_empty() {
                        x.description = v.description;
                    }
                }
                None => variables.push(v),
            }
        }
        Ok(EnvironmentTemplate {
            environments: file
                .environments
                .into_iter()
                .map(|e| TemplateEnvironment {
                    name: e.name,
                    protected: e.protected,
                })
                .collect(),
            variables,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TemplateEnvironment {
    pub name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub protected: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TemplateVariable {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret: bool,
}

/// What [`EnvironmentSet::merge_template`] added.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TemplateMerge {
    pub environments: Vec<String>,
    pub variables: Vec<String>,
}

impl TemplateMerge {
    pub fn is_empty(&self) -> bool {
        self.environments.is_empty() && self.variables.is_empty()
    }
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

    /// Variables with no value in `env` (its own or the global one).
    pub fn empty_in(&self, env: EnvironmentId) -> usize {
        self.variables
            .iter()
            .filter(|v| v.effective(Some(env)).is_empty())
            .count()
    }

    pub fn missing_count(&self, env: EnvironmentId) -> usize {
        self.missing_values().iter().filter(|m| m.environment == env).count()
    }

    /// Variables with no value in any environment (nor a global one), e.g.
    /// fresh from the team's template. Unlike [`missing_values`](Self::missing_values)
    /// (set elsewhere, empty here) these simply haven't been filled in yet.
    pub fn unfilled(&self) -> Vec<&str> {
        self.variables
            .iter()
            .filter(|v| v.global.is_empty() && v.values.values().all(String::is_empty))
            .map(|v| v.name.as_str())
            .collect()
    }

    /// Names only, in the current order — safe to commit.
    pub fn template(&self) -> EnvironmentTemplate {
        EnvironmentTemplate {
            environments: self
                .environments
                .iter()
                .map(|e| TemplateEnvironment {
                    name: e.name.clone(),
                    protected: e.protected,
                })
                .collect(),
            variables: self
                .variables
                .iter()
                .map(|v| TemplateVariable {
                    name: v.name.clone(),
                    description: v.description.clone(),
                    secret: v.secret,
                })
                .collect(),
        }
    }

    /// Bring in what the team's template has and this computer doesn't:
    /// environments (matched by name) and variables, with empty values.
    /// Nothing local is removed or overwritten, except that a variable the
    /// team marks secret or an environment it protects stays that way here.
    pub fn merge_template(&mut self, template: &EnvironmentTemplate) -> TemplateMerge {
        let mut added = TemplateMerge::default();
        for t in &template.environments {
            match self.environments.iter_mut().find(|e| e.name == t.name) {
                Some(e) => e.protected |= t.protected,
                None => {
                    let id = self.add_environment(&t.name);
                    if let Some(e) = self.environments.iter_mut().find(|e| e.id == id) {
                        e.protected = t.protected;
                    }
                    added.environments.push(t.name.clone());
                }
            }
        }
        for t in &template.variables {
            match self.variables.iter_mut().find(|v| v.name == t.name) {
                Some(v) => {
                    v.secret |= t.secret;
                    if v.description.is_empty() {
                        v.description = t.description.clone();
                    }
                }
                None => {
                    self.variables.push(Variable {
                        name: t.name.clone(),
                        description: t.description.clone(),
                        secret: t.secret,
                        ..Default::default()
                    });
                    added.variables.push(t.name.clone());
                }
            }
        }
        added
    }

    /// Adds an environment. Names identify environments when they're shared
    /// (`environments.yaml`), so a taken name gets a number: "Staging 2".
    pub fn add_environment(&mut self, name: impl Into<String>) -> EnvironmentId {
        let base = name.into();
        let taken = |n: &str| self.environments.iter().any(|e| e.name.eq_ignore_ascii_case(n));
        let name = if taken(&base) {
            (2..)
                .map(|i| format!("{base} {i}"))
                .find(|n| !taken(n))
                .expect("some name is free")
        } else {
            base
        };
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
            // `=x`, `MY KEY=x`: not a variable name.
            let valid = key.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'));
            if !valid {
                continue;
            }
            let value = dotenv_value(value.trim());
            let value = value.as_str();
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

/// A `.env` value: quoted as written (`"a # b"`), or unquoted up to an
/// inline ` # comment`.
fn dotenv_value(raw: &str) -> String {
    if let Some(q) = raw.chars().next().filter(|c| *c == '"' || *c == '\'') {
        let body = &raw[1..];
        return match body.find(q) {
            Some(end) => body[..end].to_string(),
            None => body.to_string(),
        };
    }
    match raw.find(" #") {
        Some(i) => raw[..i].trim_end().to_string(),
        None => raw.to_string(),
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

    #[test]
    fn template_shares_names_only_and_merges_without_overwriting() {
        let mut mine = EnvironmentSet::default();
        let staging = mine.add_environment("Staging");
        let mut host = Variable::new("host");
        host.description = "gRPC server".into();
        host.values.insert(staging, "grpc.staging:443".into());
        let mut token = Variable::new("token");
        token.secret = true;
        token.values.insert(staging, "s3cret".into());
        mine.variables = vec![host, token];
        mine.environments[0].protected = false;

        let template = mine.template();
        let yaml = format!("{template:?}");
        assert!(
            !yaml.contains("grpc.staging") && !yaml.contains("s3cret"),
            "no values: {yaml}"
        );

        // A teammate with nothing yet gets the names, all empty.
        let mut theirs = EnvironmentSet::default();
        let added = theirs.merge_template(&template);
        assert_eq!(added.environments, ["Staging"]);
        assert_eq!(added.variables, ["host", "token"]);
        let env = theirs.environments[0].id;
        assert_eq!(theirs.unfilled(), ["host", "token"]);
        assert!(theirs.variables[1].secret);
        assert_eq!(theirs.variables[0].description, "gRPC server");

        // Merging again changes nothing, and local values survive.
        theirs.variables[0].values.insert(env, "localhost:50051".into());
        assert!(theirs.merge_template(&template).is_empty());
        assert_eq!(theirs.unfilled(), ["token"]);
        // Filled somewhere but not everywhere is "missing", not "to fill".
        let qa = theirs.add_environment("QA");
        assert!(theirs
            .missing_values()
            .iter()
            .any(|m| m.variable == "host" && m.environment == qa));
        assert_eq!(theirs.unfilled(), ["token"]);
        assert_eq!(theirs.variables[0].value_in(env), "localhost:50051");
    }

    #[test]
    fn dotenv_files_as_people_write_them() {
        let mut set = EnvironmentSet::default();
        let env = set.add_environment("Local");
        let text = "# comment\r\n\r\nexport API_URL=https://x\r\nQUOTED=\"a b\"\r\nSINGLE='c # d'\r\n\
                    INLINE=val # note\r\nEMPTY=\r\n=orphan\r\nMY KEY=x\r\nHASH=\"http://x/#f\"\r\nDB_PASSWORD=p\r\n";
        assert_eq!(set.import_dotenv(env, text), 7);
        let value = |n: &str| {
            set.variables
                .iter()
                .find(|v| v.name == n)
                .map(|v| v.value_in(env).to_string())
        };
        assert_eq!(value("API_URL").as_deref(), Some("https://x"));
        assert_eq!(value("QUOTED").as_deref(), Some("a b"));
        assert_eq!(value("SINGLE").as_deref(), Some("c # d"));
        assert_eq!(value("INLINE").as_deref(), Some("val"));
        assert_eq!(value("EMPTY").as_deref(), Some(""));
        assert_eq!(value("HASH").as_deref(), Some("http://x/#f"));
        assert!(set
            .variables
            .iter()
            .all(|v| !v.name.is_empty() && !v.name.contains(' ')));
        assert!(set.variables.iter().find(|v| v.name == "DB_PASSWORD").unwrap().secret);
    }
}

#[cfg(test)]
mod template_file {
    use super::*;

    #[test]
    fn variables_are_written_under_each_environment_and_old_files_still_read() {
        let mut set = EnvironmentSet::default();
        set.add_environment("Local dev");
        let mut token = Variable::new("token");
        token.secret = true;
        set.variables = vec![Variable::new("base_url"), token, Variable::new("timeout")];
        set.variables[0].description = "REST base URL".into();
        set.variables[1].description = "API token".into();
        let t = set.template();
        let json = serde_json::to_value(&t).unwrap();
        assert_eq!(
            json["environments"][0]["variables"],
            serde_json::json!({"base_url": "REST base URL", "token": "API token (secret)", "timeout": null})
        );
        assert!(json.get("variables").is_none());
        // Through text: a JSON `Value` would sort the names.
        let back: EnvironmentTemplate = serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
        assert_eq!(back, t, "order, descriptions and secret come back");

        // A secret with no description.
        let only = serde_json::json!({"environments": [{"name": "Dev", "variables": {"key": "(secret)", "x": ""}}]});
        let read: EnvironmentTemplate = serde_json::from_value(only).unwrap();
        assert!(read.variables[0].secret && read.variables[0].description.is_empty());
        assert!(!read.variables[1].secret);

        // The list form of the previous version.
        let list = serde_json::json!({
            "environments": [{"name": "Dev", "variables": [{"name": "api"}, {"name": "token", "secret": true}]}]
        });
        let read: EnvironmentTemplate = serde_json::from_value(list).unwrap();
        assert_eq!(read.variables.len(), 2);
        assert!(read.variables[1].secret);

        let old = serde_json::json!({
            "environments": [{"name": "Staging"}],
            "variables": [{"name": "api"}, {"name": "token", "secret": true}]
        });
        let read: EnvironmentTemplate = serde_json::from_value(old).unwrap();
        assert_eq!(read.variables.len(), 2);
        assert!(read.variables[1].secret);
    }
}
