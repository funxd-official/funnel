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
    /// One of [`ENV_COLORS`]; empty is the accent (amber).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub color: String,
}

/// Colours an environment can have (the New environment dialog).
pub const ENV_COLORS: [&str; 4] = ["green", "cyan", "amber", "red"];

impl Environment {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: EnvironmentId::new(),
            name: name.into(),
            protected: false,
            color: String::new(),
        }
    }
}

/// Who wrote a value last when it wasn't typed in: Capture after a
/// response (`from Login · 10:02`). Typing a value clears it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AutoSource {
    pub from: String,
    pub at: chrono::DateTime<chrono::Utc>,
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
    /// The Globals value: used by every environment that has none of its own.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub global: String,
    /// Made in Globals: one value for all environments, so it isn't listed
    /// (or counted as to fill) under each environment.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_globals: bool,
    /// Values written by Capture, per environment, with where they came from.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub auto: BTreeMap<EnvironmentId, AutoSource>,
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
    /// Variables with one value for every environment (Globals).
    #[serde(default, skip_serializing_if = "TemplateVars::is_empty")]
    globals: TemplateVars,
}

#[derive(Serialize, Deserialize)]
struct TemplateFileEnvironment {
    name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    protected: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    color: String,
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
        // A description that ends in "(secret)" on a variable that isn't one
        // would be read back as a secret: the older form says it in full.
        if self
            .0
            .iter()
            .any(|v| !v.secret && v.description.trim().ends_with(SECRET_SUFFIX))
        {
            return self.0.serialize(s);
        }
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
                        global: false,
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

impl EnvironmentTemplate {
    /// This file with what changed here from `old` to `now`, and nothing
    /// else: a name a teammate took out stays out.
    pub fn with_changes(mut self, old: &Self, now: &Self) -> Self {
        apply_changes(&mut self.environments, &old.environments, &now.environments, |e| {
            &e.name
        });
        apply_changes(&mut self.variables, &old.variables, &now.variables, |v| &v.name);
        self
    }

    /// Take from `now` what `names` lists.
    pub fn catch_up(&mut self, names: &Self, now: &Self) {
        catch_up(&mut self.environments, &names.environments, &now.environments, |e| {
            &e.name
        });
        catch_up(&mut self.variables, &names.variables, &now.variables, |v| &v.name);
    }
}

fn apply_changes<T: Clone + PartialEq>(file: &mut Vec<T>, old: &[T], now: &[T], name: impl Fn(&T) -> &String) {
    let at = |list: &[T], n: &String| list.iter().position(|x| name(x) == n);
    for (i, gone) in old.iter().enumerate().filter(|(_, o)| at(now, name(o)).is_none()) {
        let Some(pos) = at(file, name(gone)) else { continue };
        // Another name in its place: renamed.
        let renamed = now
            .get(i)
            .filter(|n| old.len() == now.len() && at(old, name(n)).is_none() && at(file, name(n)).is_none());
        match renamed {
            Some(n) => file[pos] = n.clone(),
            None => drop(file.remove(pos)),
        }
    }
    for n in now {
        if at(old, name(n)).is_some_and(|i| old[i] == *n) {
            continue;
        }
        match at(file, name(n)) {
            Some(pos) => file[pos] = n.clone(),
            None => file.push(n.clone()),
        }
    }
}

fn catch_up<T: Clone>(mine: &mut Vec<T>, names: &[T], now: &[T], name: impl Fn(&T) -> &String) {
    for n in now.iter().filter(|n| names.iter().any(|x| name(x) == name(n))) {
        match mine.iter_mut().find(|m| name(m) == name(n)) {
            Some(m) => *m = n.clone(),
            None => mine.push(n.clone()),
        }
    }
}

impl Serialize for EnvironmentTemplate {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let nested = !self.environments.is_empty();
        let (globals, own): (Vec<_>, Vec<_>) = self.variables.iter().cloned().partition(|v| v.global);
        TemplateFile {
            environments: self
                .environments
                .iter()
                .map(|e| TemplateFileEnvironment {
                    name: e.name.clone(),
                    protected: e.protected,
                    color: e.color.clone(),
                    variables: TemplateVars(own.clone()),
                })
                .collect(),
            variables: TemplateVars(if nested { Vec::new() } else { own }),
            globals: TemplateVars(globals),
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
            .chain(file.environments.iter().flat_map(|e| e.variables.0.iter().cloned()))
            .chain(
                file.globals
                    .0
                    .into_iter()
                    .map(|v| TemplateVariable { global: true, ..v }),
            );
        for v in all {
            match variables.iter_mut().find(|x| x.name == v.name) {
                // Listed under the environments and in Globals: an
                // environment variable with a Globals value as well.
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
                    color: e.color,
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
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub color: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TemplateVariable {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret: bool,
    /// In Globals rather than under each environment.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub global: bool,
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

impl EnvironmentSet {
    /// One variable per name. A values file changed by hand can list one
    /// twice: the page then edits the first while requests send the last.
    /// The first stays, and takes from the others what it has no value for.
    pub fn merge_duplicates(&mut self) {
        let mut first: std::collections::HashMap<String, usize> = Default::default();
        let mut out: Vec<Variable> = Vec::with_capacity(self.variables.len());
        for v in std::mem::take(&mut self.variables) {
            let Some(&i) = first.get(&v.name) else {
                first.insert(v.name.clone(), out.len());
                out.push(v);
                continue;
            };
            let kept = &mut out[i];
            kept.secret |= v.secret;
            for (env, value) in v.values {
                let own = kept.values.entry(env).or_default();
                if own.is_empty() {
                    *own = value;
                }
            }
            if kept.global.is_empty() {
                kept.global = v.global;
            }
        }
        self.variables = out;
    }

    pub fn active_env(&self) -> Option<&Environment> {
        let id = self.active?;
        self.environments.iter().find(|e| e.id == id)
    }

    pub fn get(&self, id: EnvironmentId) -> Option<&Environment> {
        self.environments.iter().find(|e| e.id == id)
    }

    /// Variables listed under each environment (not made in Globals).
    pub fn env_variables(&self) -> impl Iterator<Item = &Variable> {
        self.variables.iter().filter(|v| !v.in_globals)
    }

    /// Variables in Globals: made there, or given a Globals value.
    pub fn global_variables(&self) -> impl Iterator<Item = &Variable> {
        self.variables.iter().filter(|v| v.in_globals || !v.global.is_empty())
    }

    /// Variables with no value in `env`, its own or from Globals: requests
    /// that use them fail there.
    pub fn to_fill(&self, env: EnvironmentId) -> Vec<&str> {
        self.env_variables()
            .filter(|v| v.effective(Some(env)).is_empty())
            .map(|v| v.name.as_str())
            .collect()
    }

    /// Globals with no value yet.
    pub fn globals_to_fill(&self) -> Vec<&str> {
        self.variables
            .iter()
            .filter(|v| v.in_globals && v.global.is_empty())
            .map(|v| v.name.as_str())
            .collect()
    }

    /// Type a value (in an environment, or Globals for `None`): it's no
    /// longer one Capture wrote.
    pub fn type_value(&mut self, env: Option<EnvironmentId>, name: &str, value: &str) {
        if let Some(v) = self.variables.iter_mut().find(|v| v.name == name) {
            match env {
                Some(e) => {
                    v.values.insert(e, value.to_string());
                    v.auto.remove(&e);
                }
                None => v.global = value.to_string(),
            }
        }
    }

    pub fn scope(&self) -> VariableScope {
        let mut scope = VariableScope::new();
        for v in &self.variables {
            scope.insert(v.name.clone(), v.effective(self.active), v.secret);
        }
        scope
    }

    /// Variables with no value in `env` (its own or the global one).
    pub fn empty_in(&self, env: EnvironmentId) -> usize {
        self.to_fill(env).len()
    }

    /// Variables with no value in any environment (nor a global one), e.g.
    /// fresh from the team's template.
    pub fn unfilled(&self) -> Vec<&str> {
        self.env_variables()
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
                    color: e.color.clone(),
                })
                .collect(),
            variables: self
                .variables
                .iter()
                .map(|v| TemplateVariable {
                    name: v.name.clone(),
                    description: v.description.clone(),
                    secret: v.secret,
                    global: v.in_globals,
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
        // A name written by hand that is none (blank, or with a space in a
        // variable's) is left in the file and not brought in.
        for t in template.environments.iter().filter(|t| !t.name.trim().is_empty()) {
            // As `add_environment` tells names apart: a match it doesn't see
            // would add "staging 2" on every load.
            let same = |e: &&mut Environment| e.name.eq_ignore_ascii_case(&t.name);
            match self.environments.iter_mut().find(same) {
                Some(e) => {
                    e.protected |= t.protected;
                    if e.color.is_empty() {
                        e.color = t.color.clone();
                    }
                }
                None => {
                    let id = self.add_environment(&t.name);
                    if let Some(e) = self.environments.iter_mut().find(|e| e.id == id) {
                        e.protected = t.protected;
                        e.color = t.color.clone();
                    }
                    added.environments.push(t.name.clone());
                }
            }
        }
        for t in template
            .variables
            .iter()
            .filter(|t| crate::env_save::valid_variable(&t.name))
        {
            match self.variables.iter_mut().find(|v| v.name == t.name) {
                Some(v) => {
                    v.secret |= t.secret;
                    v.in_globals |= t.global;
                    if v.description.is_empty() {
                        v.description = t.description.clone();
                    }
                }
                None => {
                    self.variables.push(Variable {
                        name: t.name.clone(),
                        description: t.description.clone(),
                        secret: t.secret,
                        in_globals: t.global,
                        ..Default::default()
                    });
                    added.variables.push(t.name.clone());
                }
            }
        }
        added
    }

    /// A copy for another workspace: its own ids, so neither changes the
    /// other's keychain entries. Only the names in `only`, if given.
    pub fn for_workspace(&self, only: Option<&EnvironmentTemplate>) -> Self {
        let mut out = Self::default();
        let mut ids = BTreeMap::new();
        for e in &self.environments {
            if only.is_none_or(|t| t.environments.iter().any(|x| x.name == e.name)) {
                let copy = Environment {
                    id: EnvironmentId::new(),
                    ..e.clone()
                };
                ids.insert(e.id, copy.id);
                out.environments.push(copy);
            }
        }
        for v in &self.variables {
            if only.is_none_or(|t| t.variables.iter().any(|x| x.name == v.name)) {
                let mut copy = v.clone();
                copy.values = v
                    .values
                    .iter()
                    .filter_map(|(id, x)| Some((*ids.get(id)?, x.clone())))
                    .collect();
                copy.auto = v
                    .auto
                    .iter()
                    .filter_map(|(id, x)| Some((*ids.get(id)?, x.clone())))
                    .collect();
                out.variables.push(copy);
            }
        }
        let active = self.active.and_then(|id| ids.get(&id).copied());
        out.active = active.or(out.environments.first().map(|e| e.id));
        out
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

    /// Set one variable's value in one environment, adding the variable
    /// when it doesn't exist (secret when its name says so, as for a
    /// `.env`). True when it was added.
    pub fn set_value(&mut self, env: EnvironmentId, name: &str, value: &str) -> bool {
        let name = name.trim();
        if let Some(var) = self.variables.iter_mut().find(|v| v.name == name) {
            if var.in_globals {
                // One value for every environment, the one its page shows.
                var.global = value.to_string();
            } else {
                var.values.insert(env, value.to_string());
            }
            return false;
        }
        let mut var = Variable::new(name);
        var.secret = looks_secret(name);
        var.values.insert(env, value.to_string());
        self.variables.push(var);
        true
    }

    /// Import `KEY=value` lines (a `.env` file) into one environment.
    pub fn import_dotenv(&mut self, env: EnvironmentId, text: &str) -> usize {
        let mut count = 0;
        let mut rest = crate::without_bom(text);
        while !rest.is_empty() {
            let (line, after) = rest.split_once('\n').unwrap_or((rest, ""));
            let here = rest;
            rest = after;
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.strip_prefix("export ").unwrap_or(key);
            // A quoted value (a key, a certificate) can go on over more lines.
            let raw = here.split_once('=').map_or("", |(_, v)| v);
            let mut value = value;
            if let Some(end) = quoted_end(raw).filter(|end| *end > line_len(raw)) {
                value = &raw[..end];
                rest = raw[end..].split_once('\n').map_or("", |(_, after)| after);
            }
            let key = key.trim();
            // `=x`, `MY KEY=x`: not a variable name.
            if !dotenv_key(key) {
                continue;
            }
            let value = dotenv_value(value);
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
            // An export without secrets leaves them empty ("fill them in"):
            // that isn't a reason to empty the one that is here.
            if !(value.is_empty() && var.secret && !var.value_in(env).is_empty()) {
                var.values.insert(env, value.to_string());
            }
            count += 1;
        }
        count
    }
}

/// A `.env` holding values locked with a password (a value that only
/// mentions `ENC[v1:` isn't one).
pub fn is_locked(text: &str) -> bool {
    text.lines().any(|l| {
        l.split_once('=')
            .is_some_and(|(_, v)| v.trim().starts_with(LOCKED_PREFIX))
    })
}

const LOCKED_PREFIX: &str = "ENC[v1:";

/// Unlock the `ENC[v1:…]` values of a `.env`. `None` when any of them
/// doesn't open (a wrong password): then nothing should be imported.
pub fn unlock_dotenv(text: &str, open: &mut dyn FnMut(&str) -> Option<String>) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        match line.split_once('=') {
            Some((key, value)) if value.trim().starts_with(LOCKED_PREFIX) => {
                let plain = open(value.trim())?;
                out.push_str(key);
                out.push('=');
                if !plain.is_empty() {
                    out.push_str(&dotenv_quote(&plain));
                }
            }
            _ => out.push_str(line),
        }
        out.push('\n');
    }
    Some(out)
}

/// A name a `.env` file can hold: `API_KEY`, `db.host`, `x-tenant`.
fn dotenv_key(key: &str) -> bool {
    key.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn line_len(text: &str) -> usize {
    text.find('\n').unwrap_or(text.len())
}

/// Where a value that starts with a quote ends, after its closing one. Only
/// with nothing but a comment behind it: the quote of a later `B="x"` isn't it.
fn quoted_end(text: &str) -> Option<usize> {
    let start = text.find(|c: char| c != ' ' && c != '\t')?;
    let quote = text[start..].chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let mut escaped = false;
    for (i, c) in text[start + 1..].char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quote == '"' => escaped = true,
            c if c == quote => {
                let end = start + 1 + i + 1;
                let behind = text[end..end + line_len(&text[end..])].trim();
                return (behind.is_empty() || behind.starts_with('#')).then_some(end);
            }
            _ => {}
        }
    }
    None
}

/// A `.env` value: `"double quoted" (with `\"`, `\\`, `\n`, `\r`, `\t`),
/// `'single quoted'` as written, or unquoted up to an inline ` # comment`.
fn dotenv_value(raw: &str) -> String {
    let text = raw.trim();
    if let Some(body) = text.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = body.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => return out,
                '\\' => match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some(q @ ('"' | '\\')) => out.push(q),
                    // Any other backslash is kept (`"C:\Users\me"` from Windows).
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                },
                c => out.push(c),
            }
        }
        return out;
    }
    if let Some(body) = text.strip_prefix('\'') {
        return match body.find('\'') {
            Some(end) => body[..end].to_string(),
            None => body.to_string(),
        };
    }
    // In `raw`, spaces in front included: `KEY= # note` is an empty value.
    match raw.find(" #") {
        Some(i) => raw[..i].trim().to_string(),
        None => text.to_string(),
    }
}

/// A value as written in a `.env`: plain when it reads back the same,
/// otherwise double-quoted with escapes.
fn dotenv_quote(value: &str) -> String {
    let plain = !value.is_empty()
        && !value.starts_with(LOCKED_PREFIX)
        && value
            .chars()
            .all(|c| c.is_ascii_graphic() && !matches!(c, '"' | '\'' | '\\' | '#' | '`' | '$'));
    if plain {
        return value.to_string();
    }
    let mut out = String::from('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// How an environment is exported.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExportFormat {
    /// `KEY=value` lines.
    #[default]
    DotEnv,
    /// A JSON environment (`name` + `values`), which API tools import.
    Json,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::DotEnv => "env",
            ExportFormat::Json => "json",
        }
    }
}

impl EnvironmentSet {
    /// What an environment exports: `(name, value, secret)` in the list's
    /// order. A secret's value is left empty unless `with_secrets`.
    pub fn export_values(&self, env: EnvironmentId, with_secrets: bool) -> Vec<(String, String, bool)> {
        self.variables
            .iter()
            .filter(|v| !v.name.trim().is_empty())
            .map(|v| {
                let value = if v.secret && !with_secrets {
                    String::new()
                } else {
                    v.effective(Some(env)).to_string()
                };
                (v.name.trim().to_string(), value, v.secret)
            })
            .collect()
    }

    /// The environment as a `.env` file, and the names a `.env` can't hold
    /// (left out).
    pub fn to_dotenv(&self, env: EnvironmentId, with_secrets: bool) -> (String, Vec<String>) {
        self.to_dotenv_locked(env, with_secrets, None)
    }

    /// Like `to_dotenv`; with `lock`, every value is written locked
    /// (`ENC[v1:…]`, see the Sealer port) and only Funnel can read it back.
    pub fn to_dotenv_locked(
        &self,
        env: EnvironmentId,
        with_secrets: bool,
        lock: Option<&dyn Fn(&str) -> String>,
    ) -> (String, Vec<String>) {
        let name = self.get(env).map_or("Environment", |e| e.name.as_str());
        let name: String = name.chars().filter(|c| !c.is_control()).collect();
        let mut text = match lock {
            Some(_) => format!("# Funnel environment \"{name}\" (values locked with a password)\n"),
            None => format!("# Funnel environment \"{name}\"\n"),
        };
        let values = self.export_values(env, with_secrets);
        if !with_secrets && values.iter().any(|(_, _, secret)| *secret) {
            text.push_str("# Secrets are left empty: fill them in.\n");
        }
        let mut skipped = Vec::new();
        for (key, value, _) in values {
            if !dotenv_key(&key) {
                skipped.push(key);
                continue;
            }
            let written = match (value.is_empty(), lock) {
                (true, _) => String::new(),
                (false, Some(lock)) => lock(&value),
                (false, None) => dotenv_quote(&value),
            };
            text.push_str(&format!("{key}={written}\n"));
        }
        (text, skipped)
    }

    /// The environment as JSON (`name` + `values`, the layout API tools
    /// import, and Funnel's Import… too).
    /// back into Funnel).
    pub fn to_json(&self, env: EnvironmentId, with_secrets: bool) -> serde_json::Value {
        let name = self.get(env).map_or("Environment", |e| e.name.as_str());
        let values: Vec<serde_json::Value> = self
            .export_values(env, with_secrets)
            .into_iter()
            .map(|(key, value, secret)| {
                serde_json::json!({
                    "key": key,
                    "value": value,
                    "type": if secret { "secret" } else { "default" },
                    "enabled": true,
                })
            })
            .collect();
        serde_json::json!({
            "id": uuid::Uuid::now_v7().to_string(),
            "name": name,
            "values": values,
        })
    }
}

/// `TOKEN`, `api_key`, `DB_PASSWORD`, `clientSecret` → true.
/// Why `name` can't be a new variable (B3), or `None` when it can: letters,
/// digits and `_`, no spaces, not taken.
pub fn variable_name_problem(name: &str, taken: impl Fn(&str) -> bool) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return Some("Give the variable a name.".into());
    }
    if name.contains(char::is_whitespace) {
        let fixed: String = name.split_whitespace().collect::<Vec<_>>().join("_");
        return Some(format!("Use _ instead of a space: {fixed}"));
    }
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Some("Use letters, digits and _ only.".into());
    }
    if taken(name) {
        return Some(format!("{name} already exists."));
    }
    None
}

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
        "credential",
    ]
    .iter()
    .any(|w| n.contains(w))
        // `auth` too, but `author`, `authority` and the `WWW-Authenticate`
        // challenge aren't about a secret; `authorization` is.
        || n.match_indices("auth").any(|(i, _)| {
            let rest = &n[i + 4..];
            let author = rest.starts_with("or") && !rest.starts_with("oriz") && !rest.starts_with("oris");
            !author && !rest.starts_with("enticate")
        })
}

#[cfg(test)]
mod tests {
    #[test]
    fn new_variable_names_say_what_to_fix() {
        let taken = |n: &str| n == "TokenAuth";
        assert_eq!(variable_name_problem("", taken).unwrap(), "Give the variable a name.");
        assert_eq!(
            variable_name_problem("user token", taken).unwrap(),
            "Use _ instead of a space: user_token"
        );
        assert_eq!(
            variable_name_problem("a-b", taken).unwrap(),
            "Use letters, digits and _ only."
        );
        assert_eq!(
            variable_name_problem("TokenAuth", taken).unwrap(),
            "TokenAuth already exists."
        );
        assert_eq!(variable_name_problem("user_token2", taken), None);
    }

    #[test]
    fn globals_apply_everywhere_and_the_environment_wins_a_clash() {
        let mut set = EnvironmentSet::default();
        let testing = set.add_environment("Testing");
        let bl = set.add_environment("Business-Logic-v2");
        set.set_value(testing, "token", "t-1");
        set.variables.push(Variable {
            name: "timeout".into(),
            global: "30s".into(),
            in_globals: true,
            ..Default::default()
        });
        // `token` also gets a Globals value: Testing's own value wins.
        set.variables[0].global = "from-globals".into();
        set.active = Some(testing);
        let scope = set.scope();
        assert_eq!(scope.get("token"), Some("t-1"));
        assert_eq!(scope.get("timeout"), Some("30s"));
        set.active = Some(bl);
        assert_eq!(set.scope().get("token"), Some("from-globals"));
        assert_eq!(
            set.env_variables().map(|v| v.name.as_str()).collect::<Vec<_>>(),
            ["token"]
        );
        assert_eq!(
            set.global_variables().count(),
            2,
            "made in Globals, or with a Globals value"
        );
    }

    #[test]
    fn to_fill_counts_one_environment_and_skips_globals() {
        let mut set = EnvironmentSet::default();
        let testing = set.add_environment("Testing");
        let bl = set.add_environment("Business-Logic-v2");
        for name in ["TokenAuth", "InquiryPassword", "PasswordBrifast", "new_variable"] {
            set.variables.push(Variable::new(name));
        }
        set.set_value(testing, "TokenAuth", "eyJ");
        set.set_value(testing, "InquiryPassword", "pw");
        set.set_value(testing, "new_variable", "BRI-0001");
        set.variables.push(Variable {
            name: "channel".into(),
            in_globals: true,
            ..Default::default()
        });
        assert_eq!(set.to_fill(testing), ["PasswordBrifast"]);
        assert_eq!(set.to_fill(bl).len(), 4, "the other environment has its own count");
        assert_eq!(set.globals_to_fill(), ["channel"]);
        set.type_value(Some(testing), "PasswordBrifast", "x");
        assert!(set.to_fill(testing).is_empty(), "0 when every value is there");
    }

    #[test]
    fn typing_a_value_clears_where_capture_put_it() {
        let mut set = EnvironmentSet::default();
        let e = set.add_environment("Testing");
        set.set_value(e, "token", "a");
        set.variables[0].auto.insert(
            e,
            AutoSource {
                from: "Login".into(),
                at: chrono::Utc::now(),
            },
        );
        set.type_value(Some(e), "token", "typed");
        assert!(set.variables[0].auto.is_empty());
        assert_eq!(set.variables[0].value_in(e), "typed");
    }

    #[test]
    fn globals_and_colours_go_through_the_shared_file() {
        let mut set = EnvironmentSet::default();
        let e = set.add_environment("Testing");
        set.environments[0].color = "cyan".into();
        set.set_value(e, "token", "secret-value");
        set.variables.push(Variable {
            name: "timeout".into(),
            description: "Seconds".into(),
            global: "30s".into(),
            in_globals: true,
            ..Default::default()
        });
        let yaml = serde_yaml::to_string(&set.template()).unwrap();
        assert!(yaml.contains("globals:\n  timeout: Seconds"), "{yaml}");
        assert!(yaml.contains("color: cyan"), "{yaml}");
        assert!(
            !yaml.contains("30s") && !yaml.contains("secret-value"),
            "names only: {yaml}"
        );
        let read: EnvironmentTemplate = serde_yaml::from_str(&yaml).unwrap();
        let mut other = EnvironmentSet::default();
        other.merge_template(&read);
        assert_eq!(other.environments[0].color, "cyan");
        let timeout = other.variables.iter().find(|v| v.name == "timeout").unwrap();
        assert!(timeout.in_globals);
        assert!(!other.variables.iter().find(|v| v.name == "token").unwrap().in_globals);
    }

    use super::*;

    #[test]
    fn set_value_updates_one_environment_or_adds_the_variable() {
        let mut set = EnvironmentSet::default();
        let staging = set.add_environment("Staging");
        let prod = set.add_environment("Production");
        set.variables.push(Variable::new("host"));
        set.variables[0].values.insert(prod, "prod.example.com".into());
        assert!(!set.set_value(staging, "host", "staging.example.com"));
        assert_eq!(set.variables[0].value_in(staging), "staging.example.com");
        assert_eq!(set.variables[0].value_in(prod), "prod.example.com");
        assert!(set.set_value(staging, "access_token", "eyJ"));
        let added = set.variables.iter().find(|v| v.name == "access_token").unwrap();
        assert!(added.secret, "a token goes to the keychain");
        assert_eq!(added.value_in(staging), "eyJ");
    }

    #[test]
    fn a_dotenv_export_reads_back_the_same() {
        let mut set = EnvironmentSet::default();
        let staging = set.add_environment("Staging");
        let tricky = [
            ("host", "api.example.com:8443"),
            ("greeting", "hello world # not a comment"),
            ("quoted", r#"say "hi" and 'bye'"#),
            ("path", r"C:\Users\Ü"),
            ("multi", "line one\nline two"),
            ("empty", ""),
            ("eq", "a=b=c"),
        ];
        for (name, value) in tricky {
            let mut v = Variable::new(name);
            v.values.insert(staging, value.to_string());
            set.variables.push(v);
        }
        let mut bad = Variable::new("has space");
        bad.values.insert(staging, "x".into());
        set.variables.push(bad);

        let (text, skipped) = set.to_dotenv(staging, true);
        assert_eq!(skipped, ["has space"]);
        // A Windows path written by hand keeps its backslashes.
        let mut win = EnvironmentSet::default();
        let w = win.add_environment("Win");
        win.import_dotenv(w, "DIR=\"C:\\Users\\me\"\n");
        assert_eq!(win.variables[0].value_in(w), r"C:\Users\me");
        assert!(text.starts_with("# Funnel environment \"Staging\""));

        let mut back = EnvironmentSet::default();
        let env = back.add_environment("Back");
        back.import_dotenv(env, &text);
        for (name, value) in tricky.iter().filter(|(_, v)| !v.is_empty()) {
            let got = back.variables.iter().find(|v| v.name == *name).map(|v| v.value_in(env));
            assert_eq!(got, Some(*value), "{name}");
        }
    }

    #[test]
    fn locked_values_round_trip_and_a_wrong_password_imports_nothing() {
        let mut set = EnvironmentSet::default();
        let env = set.add_environment("Staging");
        for (name, value) in [("host", "api.example.com"), ("token", r#"t "q" #1"#), ("empty", "")] {
            let mut v = Variable::new(name);
            v.values.insert(env, value.to_string());
            set.variables.push(v);
        }
        // A stand-in lock: reversible, so the test needs no crypto.
        let lock = |v: &str| format!("ENC[v1:{}]", v.chars().rev().collect::<String>());
        let (text, _) = set.to_dotenv_locked(env, true, Some(&lock));
        assert!(text.contains("values locked with a password"));
        assert!(!text.contains("api.example.com"));
        assert!(is_locked(&text));
        assert!(text.contains("empty=\n"), "an empty value stays empty");

        let mut open = |t: &str| {
            t.strip_prefix("ENC[v1:")?
                .strip_suffix(']')
                .map(|r| r.chars().rev().collect())
        };
        let plain = unlock_dotenv(&text, &mut open).unwrap();
        assert!(!is_locked(&plain));
        let mut back = EnvironmentSet::default();
        let b = back.add_environment("Back");
        back.import_dotenv(b, &plain);
        let get = |n: &str| {
            back.variables
                .iter()
                .find(|v| v.name == n)
                .map(|v| v.value_in(b).to_string())
        };
        assert_eq!(get("host").as_deref(), Some("api.example.com"));
        assert_eq!(get("token").as_deref(), Some(r#"t "q" #1"#));

        let mut wrong = |_: &str| None;
        assert_eq!(unlock_dotenv(&text, &mut wrong), None);
    }

    #[test]
    fn secrets_are_left_out_unless_asked() {
        let mut set = EnvironmentSet::default();
        let prod = set.add_environment("Production");
        let mut token = Variable::new("token");
        token.secret = true;
        token.values.insert(prod, "s3cret-value".into());
        set.variables.push(token);
        let mut host = Variable::new("host");
        host.global = "shared.example".into();
        set.variables.push(host);

        let (text, _) = set.to_dotenv(prod, false);
        assert!(!text.contains("s3cret-value"));
        assert!(text.contains("token=\n"));
        assert!(text.contains("Secrets are left empty"));
        assert!(text.contains("host=shared.example"), "the shared value is used");
        assert!(set.to_dotenv(prod, true).0.contains("token=s3cret-value"));

        let pm = set.to_json(prod, false);
        assert_eq!(pm["name"], "Production");
        assert_eq!(pm["values"][0]["type"], "secret");
        assert_eq!(pm["values"][0]["value"], "");
        assert_eq!(set.to_json(prod, true)["values"][0]["value"], "s3cret-value");
    }

    #[test]
    fn finds_missing_and_resolves_active() {
        let mut set = EnvironmentSet::default();
        let staging = set.add_environment("Staging");
        let prod = set.add_environment("Production");
        let mut key = Variable::new("api_key");
        key.values.insert(staging, "dev-key".into());
        set.variables.push(key);

        assert_eq!(set.to_fill(prod), ["api_key"]);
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
        assert_eq!(theirs.variables[0].value_in(env), "localhost:50051");
    }

    #[test]
    fn a_copy_for_another_workspace_has_its_own_ids_and_only_its_names() {
        let mut set = EnvironmentSet::default();
        let staging = set.add_environment("Staging");
        set.add_environment("Client A");
        set.set_value(staging, "token", "t");
        set.set_value(staging, "client_a_key", "k");
        let only = EnvironmentTemplate {
            environments: vec![set.template().environments[0].clone()],
            variables: vec![set.template().variables[0].clone()],
        };
        let copy = set.for_workspace(Some(&only));
        assert_eq!((copy.environments.len(), copy.variables.len()), (1, 1));
        assert_ne!(copy.environments[0].id, staging);
        assert_eq!(copy.scope().get("token"), Some("t"));
        assert_eq!(set.for_workspace(None).variables.len(), 2);
    }

    #[test]
    fn dotenv_values_over_several_lines_and_a_windows_file() {
        let mut set = EnvironmentSet::default();
        let env = set.add_environment("x");
        let text =
            "\u{feff}HOST=a\r\nKEY=\"-----BEGIN\r\nab=c\r\n-----END\" # k\r\nB='one\ntwo'\nOPEN=\"never closed\nC=\"1\"\nMSG='tis\nD='2'\n";
        assert_eq!(set.import_dotenv(env, text), 7);
        let value = |n: &str| set.variables.iter().find(|v| v.name == n).unwrap().value_in(env);
        assert_eq!(value("HOST"), "a");
        assert_eq!(value("KEY").replace('\r', ""), "-----BEGIN\nab=c\n-----END");
        assert_eq!(value("B"), "one\ntwo");
        assert_eq!(value("OPEN"), "never closed");
        assert_eq!(value("C"), "1", "an open quote doesn't take the rest of the file");
        assert_eq!((value("MSG"), value("D")), ("tis", "2"));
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

    #[test]
    fn an_import_keeps_a_secret_the_file_left_empty() {
        let mut set = EnvironmentSet::default();
        let env = set.add_environment("Local");
        set.import_dotenv(env, "DB_PASSWORD=p\nAPI_URL=https://x\n");
        // An empty value with a comment; an export without secrets.
        assert_eq!(
            set.import_dotenv(env, "EMPTY= # fill me in\nDB_PASSWORD=\nAPI_URL=\n"),
            3
        );
        let value = |n: &str| set.variables.iter().find(|v| v.name == n).unwrap().value_in(env);
        assert_eq!((value("EMPTY"), value("DB_PASSWORD")), ("", "p"));
        assert_eq!(value("API_URL"), "", "one that isn't a secret is emptied");
        // A value that only mentions a lock isn't locked; one that looks locked is quoted.
        assert!(!is_locked("NOTE=\"see ENC[v1:abc] in the docs\"\n") && is_locked("A = ENC[v1:abc]\n"));
        assert_eq!(dotenv_quote("ENC[v1:abc]"), "\"ENC[v1:abc]\"");
    }

    #[test]
    fn names_written_by_hand_that_are_none_arent_brought_in() {
        let text = "environments:\n- name: ''\n- name: '  '\n- name: Dev\n  variables:\n    '': x\n    my var: y\n    good: z\n";
        let template: EnvironmentTemplate = serde_yaml::from_str(text).unwrap();
        let mut set = EnvironmentSet::default();
        let added = set.merge_template(&template);
        assert_eq!(
            (added.environments, added.variables),
            (vec!["Dev".to_string()], vec!["good".to_string()])
        );

        // "(secret)" at the end of a description is the file's mark of a
        // secret: one that isn't a secret is written in full, and stays none.
        set.variables[0].description = "ask ops (secret)".into();
        let yaml = serde_yaml::to_string(&set.template()).unwrap();
        let read: EnvironmentTemplate = serde_yaml::from_str(&yaml).unwrap();
        assert_eq!(read, set.template(), "{yaml}");
        assert!(!read.variables[0].secret);
    }

    #[test]
    fn a_variable_listed_twice_is_one_and_a_globals_one_has_one_value() {
        let mut set = EnvironmentSet::default();
        let (a, b) = (set.add_environment("A"), set.add_environment("B"));
        let mut first = Variable::new("api");
        first.values.insert(a, "first".into());
        let mut second = Variable::new("api");
        second.values.insert(a, "second".into());
        second.values.insert(b, "only here".into());
        set.variables = vec![first, second, Variable::new("other")];
        set.merge_duplicates();
        assert_eq!(set.variables.len(), 2);
        assert_eq!(
            (set.variables[0].value_in(a), set.variables[0].value_in(b)),
            ("first", "only here")
        );
        set.type_value(Some(a), "api", "typed");
        assert_eq!(set.scope().get("api"), Some("typed"), "what is typed is what is sent");

        // Capture into a variable made in Globals: the value its page shows.
        set.variables[1].in_globals = true;
        assert!(!set.set_value(a, "other", "captured"));
        assert_eq!(
            (set.variables[1].global.as_str(), set.variables[1].value_in(a)),
            ("captured", "")
        );
    }
}

#[cfg(test)]
mod template_file {
    use super::*;

    #[test]
    fn a_name_in_other_case_is_the_same_environment() {
        let mut set = EnvironmentSet::default();
        let id = set.add_environment("Staging");
        let names = ["staging", "Staging", "Ö", "ö"].map(|name| TemplateEnvironment {
            name: name.into(),
            protected: name == "staging",
            color: String::new(),
        });
        let template = EnvironmentTemplate {
            environments: names.to_vec(),
            ..Default::default()
        };
        for _ in 0..3 {
            set.merge_template(&template);
            let names: Vec<_> = set.environments.iter().map(|e| e.name.as_str()).collect();
            assert_eq!(names, ["Staging", "Ö", "ö"], "nothing is added again");
        }
        assert!(set.get(id).unwrap().protected, "what the team set still applies");
    }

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
