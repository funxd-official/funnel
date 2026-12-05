//! What changed between two versions of the workspace, in plain words
//! (screen 22): per request, test and environment list instead of per YAML
//! line. Pure: the caller supplies both versions.

use crate::collection::{Collection, Node};
use crate::environment::EnvironmentTemplate;
use crate::ids::{CollectionId, FolderId, RequestId};
use crate::request::{Auth, BodyKind, KeyValue, Request, RequestKind};
use crate::testing::{SuiteId, TestSuite};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
}

impl ChangeKind {
    /// The A / M / D column of the changes list.
    pub fn letter(self) -> &'static str {
        match self {
            ChangeKind::Added => "A",
            ChangeKind::Modified => "M",
            ChangeKind::Deleted => "D",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ChangeKind::Added => "ADDED",
            ChangeKind::Modified => "MODIFIED",
            ChangeKind::Deleted => "DELETED",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Same,
    Removed,
    Added,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub kind: LineKind,
    pub text: String,
}

/// One part of an item (Headers, Body, Steps…) with its lines marked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub title: String,
    pub lines: Vec<Line>,
}

/// What a change is about, so the app can open or put it back.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ItemKey {
    Request {
        collection: CollectionId,
        request: RequestId,
    },
    /// The collection itself: added, deleted, renamed or its folders.
    Collection(CollectionId),
    Suite(SuiteId),
    /// The shared variable list (`environments.yaml`).
    Environments,
    /// One environment in `environments.yaml`, by name.
    Environment(String),
    /// Any other file in the workspace, by its path.
    File(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ItemChange {
    pub kind: ChangeKind,
    pub key: ItemKey,
    /// `POST`, `RPC`, `TEST`, `ENV`, `COL`, `FILE`…
    pub badge: String,
    pub name: String,
    /// Where it lives, e.g. `Shop Backend › Auth`.
    pub place: String,
    /// One line for the list: `Header X-Client changed · body +1 line`.
    pub summary: String,
    /// Changed sections only.
    pub sections: Vec<Section>,
    /// Titles of the sections that stayed the same.
    pub unchanged: Vec<String>,
}

impl ItemChange {
    /// How many parts changed ("2 changes").
    pub fn change_count(&self) -> usize {
        self.sections.len().max(1)
    }
}

// ---------------------------------------------------------------- lines

/// Line diff (longest common subsequence). Very large inputs fall back to
/// "all removed, all added" instead of using a lot of memory.
pub fn diff_lines(old: &str, new: &str) -> Vec<Line> {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let line = |kind, text: &str| Line {
        kind,
        text: text.to_string(),
    };
    let Some(steps) = diff_slices(&a, &b) else {
        return a
            .iter()
            .map(|t| line(LineKind::Removed, t))
            .chain(b.iter().map(|t| line(LineKind::Added, t)))
            .collect();
    };
    let (mut i, mut j) = (0, 0);
    steps
        .into_iter()
        .map(|kind| {
            let text = if kind == LineKind::Added { b[j] } else { a[i] };
            i += usize::from(kind != LineKind::Added);
            j += usize::from(kind != LineKind::Removed);
            line(kind, text)
        })
        .collect()
}

/// What to do with each item to get from `a` to `b`. `None` when the part
/// that differs is too large to match up.
pub(crate) fn diff_slices(a: &[&str], b: &[&str]) -> Option<Vec<LineKind>> {
    // What both start and end with needs no matching.
    let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let end = a[start..]
        .iter()
        .rev()
        .zip(b[start..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (a, b) = (&a[start..a.len() - end], &b[start..b.len() - end]);
    if a.len() * b.len() > 4_000_000 {
        return None;
    }
    // lcs[i][j] = LCS length of a[i..] and b[j..].
    let mut lcs = vec![vec![0u32; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i][j] = if a[i] == b[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let mut out = vec![LineKind::Same; start];
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            out.push(LineKind::Same);
            i += 1;
            j += 1;
        } else if i < a.len() && (j == b.len() || lcs[i + 1][j] >= lcs[i][j + 1]) {
            // Removals first, so a changed line reads "- old / + new".
            out.push(LineKind::Removed);
            i += 1;
        } else {
            out.push(LineKind::Added);
            j += 1;
        }
    }
    out.extend(std::iter::repeat_n(LineKind::Same, end));
    Some(out)
}

// ---------------------------------------------------------------- fields

/// One comparable part of an item: stable id, display title, text.
struct Field {
    id: &'static str,
    title: String,
    text: String,
    /// Noun for a `key: value` list ("Header"), to name the changed keys.
    noun: Option<&'static str>,
}

fn field(id: &'static str, title: impl Into<String>, text: impl Into<String>) -> Field {
    Field {
        id,
        title: title.into(),
        text: text.into(),
        noun: None,
    }
}

fn kv_field(id: &'static str, title: &str, noun: &'static str, list: &[KeyValue]) -> Field {
    let text = list
        .iter()
        .filter(|kv| !kv.is_blank())
        .map(|kv| {
            let mut s = format!("{}: {}", kv.key, kv.value);
            if !kv.enabled {
                s.push_str("  (off)");
            }
            if !kv.description.is_empty() {
                s.push_str(&format!("  # {}", kv.description));
            }
            s
        })
        .collect::<Vec<_>>()
        .join("\n");
    Field {
        noun: Some(noun),
        ..field(id, title, text)
    }
}

fn auth_text(auth: &Auth) -> String {
    match auth {
        Auth::None => String::new(),
        Auth::Bearer { token, prefix } => format!("Bearer token\nPrefix: {prefix}\nToken: {token}"),
        Auth::Basic { username, password } => format!("Basic\nUsername: {username}\nPassword: {password}"),
        Auth::ApiKey { key, value, location } => format!("API key\nName: {key}\nValue: {value}\nIn: {location:?}"),
    }
}

fn on_off(b: bool) -> &'static str {
    if b {
        "on"
    } else {
        "off"
    }
}

fn timeout(t: Option<u32>) -> String {
    t.map_or("default".into(), |s| format!("{s} s"))
}

fn request_fields(r: &Request) -> Vec<Field> {
    let mut fields = kind_fields(r);
    let saves: Vec<String> = r
        .captures
        .iter()
        .filter(|s| !s.is_blank())
        .map(|s| {
            let off = if s.enabled { "" } else { "  (off)" };
            format!("{} ← {}{off}", s.variable.trim(), s.source())
        })
        .collect();
    if !saves.is_empty() {
        fields.push(field("save", "Capture", saves.join("\n")));
    }
    // Scripts run code on a teammate's computer: shown in full, line by line.
    for (id, title, code) in [
        ("script_before", "Before request script", &r.scripts.before),
        ("script_after", "After response script", &r.scripts.after),
    ] {
        if !code.trim().is_empty() {
            fields.push(field(id, title, code.trim_end()));
        }
    }
    fields
}

fn kind_fields(r: &Request) -> Vec<Field> {
    match &r.kind {
        RequestKind::Http(h) => {
            let body = match h.body.kind {
                BodyKind::None => String::new(),
                BodyKind::Json => h.body.json.clone(),
                BodyKind::Raw => h.body.raw.clone(),
                BodyKind::Form => kv_field("", "", "", &h.body.form).text,
                BodyKind::Multipart => h
                    .body
                    .multipart
                    .iter()
                    .map(|m| {
                        let v = if m.is_file {
                            format!("@{}", m.value)
                        } else {
                            m.value.clone()
                        };
                        format!("{}: {v}{}", m.key, if m.enabled { "" } else { "  (off)" })
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            };
            vec![
                field("method", "Method", h.method.as_str()),
                field("url", "URL", h.url.clone()),
                kv_field("params", "Params", "Param", &h.params),
                kv_field("headers", "Headers", "Header", &h.headers),
                field("body", format!("Body · {}", h.body.kind.label()), body),
                field("auth", "Auth", auth_text(&h.auth)),
                field(
                    "options",
                    "Options",
                    format!(
                        "Timeout: {}\nFollow redirects: {}\nVerify TLS: {}",
                        timeout(h.options.timeout_secs),
                        on_off(h.options.follow_redirects),
                        on_off(h.options.verify_tls)
                    ),
                ),
            ]
        }
        RequestKind::Grpc(g) => vec![
            field("address", "Address", g.address.clone()),
            field("method", "Method", format!("{}/{}", g.service, g.method)),
            field("body", "Message · JSON", g.message.clone()),
            kv_field("metadata", "Metadata", "Metadata", &g.metadata),
            field("auth", "Auth", auth_text(&g.auth)),
            field(
                "proto",
                "Proto",
                g.proto_files
                    .iter()
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            field(
                "options",
                "Options",
                format!(
                    "TLS: {}\nTimeout: {}\nTransport: {}",
                    on_off(g.tls),
                    timeout(g.timeout_secs),
                    g.transport.map_or("default", |t| t.label())
                ),
            ),
        ],
        RequestKind::WebSocket(w) => vec![
            field("url", "URL", w.url.clone()),
            kv_field("headers", "Headers", "Header", &w.headers),
            field("body", "Message", w.compose.clone()),
            field("saved", "Saved messages", w.saved_messages.join("\n")),
        ],
    }
}

/// Compare two lists of fields. Returns changed sections, unchanged titles
/// and the short phrases for the summary line.
fn compare(old: &[Field], new: &[Field]) -> (Vec<Section>, Vec<String>, Vec<String>) {
    let (mut sections, mut unchanged, mut phrases) = (Vec::new(), Vec::new(), Vec::new());
    let mut ids: Vec<&str> = new.iter().map(|f| f.id).collect();
    for f in old {
        if !ids.contains(&f.id) {
            ids.push(f.id);
        }
    }
    for id in ids {
        let o = old.iter().find(|f| f.id == id);
        let n = new.iter().find(|f| f.id == id);
        let (ot, nt) = (o.map_or("", |f| f.text.as_str()), n.map_or("", |f| f.text.as_str()));
        let title = n.or(o).map(|f| f.title.clone()).unwrap_or_default();
        if ot == nt {
            if !nt.is_empty() {
                unchanged.push(title);
            }
            continue;
        }
        let lines = diff_lines(ot, nt);
        phrases.push(phrase(&title, n.or(o).and_then(|f| f.noun), ot, nt, &lines));
        sections.push(Section { title, lines });
    }
    (sections, unchanged, phrases)
}

/// `Header X-Client changed`, `GET → POST`, `Timeout 30 s → 60 s`, `body +1 line`.
fn phrase(title: &str, noun: Option<&str>, old: &str, new: &str, lines: &[Line]) -> String {
    let short = title.split(" · ").next().unwrap_or(title);
    if let Some(noun) = noun {
        let keys = |t: &str| -> HashMap<String, String> {
            t.lines()
                .filter_map(|l| l.split_once(": ").map(|(k, v)| (k.to_string(), v.to_string())))
                .collect()
        };
        let (a, b) = (keys(old), keys(new));
        let mut parts = Vec::new();
        let added: Vec<_> = b.keys().filter(|k| !a.contains_key(*k)).collect();
        let removed: Vec<_> = a.keys().filter(|k| !b.contains_key(*k)).collect();
        let changed: Vec<_> = b.keys().filter(|k| a.get(*k).is_some_and(|v| v != &b[*k])).collect();
        for (list, verb) in [(changed, "changed"), (added, "added"), (removed, "removed")] {
            match list.len() {
                0 => {}
                1 => parts.push(format!("{noun} {} {verb}", list[0])),
                n => parts.push(format!("{n} {} {verb}", plural_noun(noun))),
            }
        }
        if parts.is_empty() {
            return format!("{short} changed");
        }
        return parts.join(", ");
    }
    let single = |t: &str| t.lines().count() <= 1;
    if single(old) && single(new) && !old.is_empty() && !new.is_empty() && old.len() + new.len() < 40 {
        return format!("{short} {old} → {new}");
    }
    // Settings written as `Key: value` lines: name the ones that changed.
    let pairs = |t: &str| -> Vec<(String, String)> {
        t.lines()
            .filter_map(|l| l.split_once(": ").map(|(k, v)| (k.to_string(), v.to_string())))
            .collect()
    };
    let (a, b) = (pairs(old), pairs(new));
    if !a.is_empty() && a.len() == old.lines().count() && a.len() == b.len() && a.len() == new.lines().count() {
        let changed: Vec<String> = a
            .iter()
            .zip(&b)
            .filter(|(x, y)| x.0 == y.0 && x.1 != y.1)
            .map(|(x, y)| format!("{} {} → {}", x.0, x.1, y.1))
            .collect();
        if !changed.is_empty() && changed.len() <= 2 {
            return changed.join(", ");
        }
    }
    let plus = lines.iter().filter(|l| l.kind == LineKind::Added).count();
    let minus = lines.iter().filter(|l| l.kind == LineKind::Removed).count();
    let lower = short.to_lowercase();
    match (plus, minus) {
        (_, 0) if old.is_empty() => format!("{short} added"),
        (0, _) if new.is_empty() => format!("{short} removed"),
        (p, 0) => format!("{lower} +{p} {}", if p == 1 { "line" } else { "lines" }),
        (0, m) => format!("{lower} −{m} {}", if m == 1 { "line" } else { "lines" }),
        _ => format!("{short} changed"),
    }
}

fn plural_noun(noun: &str) -> String {
    match noun {
        "Metadata" => "metadata keys".into(),
        n => format!("{}s", n.to_lowercase()),
    }
}

fn summary(phrases: Vec<String>) -> String {
    let n = phrases.len();
    let mut shown: Vec<String> = phrases.into_iter().take(3).collect();
    if n > 3 {
        shown.push(format!("+{} more", n - 3));
    }
    // Only the first phrase starts with a capital, as a sentence would.
    shown
        .iter()
        .enumerate()
        .map(|(i, p)| if i == 0 { capitalize(p) } else { p.clone() })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// Every field shown as added (a new item) or removed (a deleted one).
fn whole(fields: &[Field], kind: LineKind) -> Vec<Section> {
    fields
        .iter()
        .filter(|f| !f.text.is_empty())
        .map(|f| Section {
            title: f.title.clone(),
            lines: f
                .text
                .lines()
                .map(|t| Line {
                    kind,
                    text: t.to_string(),
                })
                .collect(),
        })
        .collect()
}

// ---------------------------------------------------------------- collections

struct Located<'a> {
    collection: &'a Collection,
    request: &'a Request,
    folder: Option<FolderId>,
    place: String,
}

fn locate_all(collections: &[Collection]) -> Vec<Located<'_>> {
    fn walk<'a>(
        c: &'a Collection,
        nodes: &'a [Node],
        folder: Option<FolderId>,
        trail: &mut Vec<String>,
        out: &mut Vec<Located<'a>>,
    ) {
        for n in nodes {
            match n {
                Node::Request(r) => out.push(Located {
                    collection: c,
                    request: r,
                    folder,
                    place: std::iter::once(c.name.clone())
                        .chain(trail.iter().cloned())
                        .collect::<Vec<_>>()
                        .join(" › "),
                }),
                Node::Folder(f) => {
                    trail.push(f.name.clone());
                    walk(c, &f.children, Some(f.id), trail, out);
                    trail.pop();
                }
            }
        }
    }
    let mut out = Vec::new();
    for c in collections {
        walk(c, &c.nodes, None, &mut Vec::new(), &mut out);
    }
    out
}

fn folders(c: &Collection) -> Vec<(FolderId, String)> {
    fn walk(nodes: &[Node], trail: &str, out: &mut Vec<(FolderId, String)>) {
        for n in nodes {
            if let Node::Folder(f) = n {
                let path = if trail.is_empty() {
                    f.name.clone()
                } else {
                    format!("{trail} / {}", f.name)
                };
                out.push((f.id, path.clone()));
                walk(&f.children, &path, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(&c.nodes, "", &mut out);
    out
}

/// Changes between the old and new versions of some collections. Pass every
/// collection whose file changed; a request that moved between two of them
/// is reported once, as moved.
pub fn diff_collections(old: &[Collection], new: &[Collection]) -> Vec<ItemChange> {
    let mut out = Vec::new();
    let old_req = locate_all(old);
    let new_req = locate_all(new);
    let old_by_id: HashMap<RequestId, &Located> = old_req.iter().map(|l| (l.request.id, l)).collect();
    let new_ids: HashSet<RequestId> = new_req.iter().map(|l| l.request.id).collect();
    let old_cols: HashSet<CollectionId> = old.iter().map(|c| c.id).collect();
    let new_cols: HashSet<CollectionId> = new.iter().map(|c| c.id).collect();

    for c in new {
        match old.iter().find(|o| o.id == c.id) {
            None => out.push(collection_item(ChangeKind::Added, c)),
            Some(o) => {
                if let Some(item) = collection_changes(o, c) {
                    out.push(item);
                }
            }
        }
    }
    for c in old.iter().filter(|c| !new_cols.contains(&c.id)) {
        out.push(collection_item(ChangeKind::Deleted, c));
    }

    for n in &new_req {
        let key = ItemKey::Request {
            collection: n.collection.id,
            request: n.request.id,
        };
        let badge = n.request.badge().to_string();
        match old_by_id.get(&n.request.id) {
            // Part of a brand-new collection: that item already says so.
            None if !old_cols.contains(&n.collection.id) => {}
            None => out.push(ItemChange {
                kind: ChangeKind::Added,
                key,
                badge,
                name: n.request.name.clone(),
                place: n.place.clone(),
                summary: "New request".into(),
                sections: whole(&request_fields(n.request), LineKind::Added),
                unchanged: Vec::new(),
            }),
            Some(o) => {
                let (sections, unchanged, mut phrases) =
                    compare(&request_fields(o.request), &request_fields(n.request));
                let mut sections = sections;
                if o.request.name != n.request.name {
                    phrases.insert(0, format!("Renamed from \"{}\"", o.request.name));
                    sections.insert(
                        0,
                        Section {
                            title: "Name".into(),
                            lines: diff_lines(&o.request.name, &n.request.name),
                        },
                    );
                }
                let moved = o.collection.id != n.collection.id || o.folder != n.folder;
                if moved && o.place != n.place {
                    phrases.insert(0, format!("Moved to {}", n.place));
                    sections.insert(
                        0,
                        Section {
                            title: "Place".into(),
                            lines: diff_lines(&o.place, &n.place),
                        },
                    );
                }
                if sections.is_empty() {
                    continue;
                }
                out.push(ItemChange {
                    kind: ChangeKind::Modified,
                    key,
                    badge,
                    name: n.request.name.clone(),
                    place: n.place.clone(),
                    summary: summary(phrases),
                    sections,
                    unchanged,
                });
            }
        }
    }
    for o in old_req.iter().filter(|o| !new_ids.contains(&o.request.id)) {
        // Gone with its whole collection: the collection item says so.
        if !new_cols.contains(&o.collection.id) {
            continue;
        }
        out.push(ItemChange {
            kind: ChangeKind::Deleted,
            key: ItemKey::Request {
                collection: o.collection.id,
                request: o.request.id,
            },
            badge: o.request.badge().to_string(),
            name: o.request.name.clone(),
            place: o.place.clone(),
            summary: "Deleted".into(),
            sections: whole(&request_fields(o.request), LineKind::Removed),
            unchanged: Vec::new(),
        });
    }
    out
}

fn request_list(c: &Collection) -> String {
    locate_all(std::slice::from_ref(c))
        .iter()
        .map(|l| format!("{} {}", l.request.badge(), l.request.name))
        .collect::<Vec<_>>()
        .join("\n")
}

fn collection_item(kind: ChangeKind, c: &Collection) -> ItemChange {
    let n = c.requests().len();
    let count = format!("{n} {}", if n == 1 { "request" } else { "requests" });
    let line = if kind == ChangeKind::Added {
        LineKind::Added
    } else {
        LineKind::Removed
    };
    ItemChange {
        kind,
        key: ItemKey::Collection(c.id),
        badge: "COL".into(),
        name: c.name.clone(),
        place: c.name.clone(),
        summary: match kind {
            ChangeKind::Added => format!("New collection · {count}"),
            _ => format!("Deleted · {count}"),
        },
        sections: whole(&[field("requests", "Requests", request_list(c))], line),
        unchanged: Vec::new(),
    }
}

/// Collection name and folders (requests are reported on their own).
fn collection_changes(old: &Collection, new: &Collection) -> Option<ItemChange> {
    let mut phrases = Vec::new();
    let mut sections = Vec::new();
    if old.name != new.name {
        phrases.push(format!("Renamed from \"{}\"", old.name));
        sections.push(Section {
            title: "Name".into(),
            lines: diff_lines(&old.name, &new.name),
        });
    }
    let (of, nf) = (folders(old), folders(new));
    if of != nf {
        let old_ids: HashMap<FolderId, &str> = of.iter().map(|(id, p)| (*id, p.as_str())).collect();
        let new_ids: HashMap<FolderId, &str> = nf.iter().map(|(id, p)| (*id, p.as_str())).collect();
        for (id, path) in &nf {
            match old_ids.get(id) {
                None => phrases.push(format!("Folder {path} added")),
                Some(p) if p != path => phrases.push(format!("Folder {p} → {path}")),
                _ => {}
            }
        }
        for (id, path) in &of {
            if !new_ids.contains_key(id) {
                phrases.push(format!("Folder {path} removed"));
            }
        }
        if phrases.is_empty() {
            phrases.push("Folders reordered".into());
        }
        let text = |f: &[(FolderId, String)]| f.iter().map(|(_, p)| p.clone()).collect::<Vec<_>>().join("\n");
        sections.push(Section {
            title: "Folders".into(),
            lines: diff_lines(&text(&of), &text(&nf)),
        });
    }
    if sections.is_empty() {
        return None;
    }
    Some(ItemChange {
        kind: ChangeKind::Modified,
        key: ItemKey::Collection(new.id),
        badge: "COL".into(),
        name: new.name.clone(),
        place: new.name.clone(),
        summary: summary(phrases),
        sections,
        unchanged: Vec::new(),
    })
}

// ---------------------------------------------------------------- tests

fn suite_fields(s: &TestSuite, request_name: &dyn Fn(RequestId) -> String) -> Vec<Field> {
    let mut fields = vec![field(
        "steps",
        "Steps",
        s.steps
            .iter()
            .enumerate()
            .map(|(i, st)| format!("{}. {}", i + 1, request_name(st.request)))
            .collect::<Vec<_>>()
            .join("\n"),
    )];
    fields.push(field("iterations", "Runs", format!("Iterations: {}", s.iterations)));
    let checks = s
        .steps
        .iter()
        .enumerate()
        .map(|(i, st)| {
            let mut lines = vec![format!("Step {} · {}", i + 1, request_name(st.request))];
            for a in &st.assertions {
                lines.push(format!(
                    "  check {}{}",
                    a.describe(),
                    if a.enabled { "" } else { "  (off)" }
                ));
            }
            for c in &st.captures {
                lines.push(format!("  save {{{{{}}}}} ← {}", c.variable, c.path));
            }
            lines.join("\n")
        })
        .collect::<Vec<_>>()
        .join("\n");
    fields.push(field("checks", "Checks", checks));
    fields
}

/// Changes between the old and new versions of some test suites.
/// `request_name` names a step's request (`POST Create session`).
pub fn diff_suites(
    old: &[TestSuite],
    new: &[TestSuite],
    request_name: &dyn Fn(RequestId) -> String,
) -> Vec<ItemChange> {
    let mut out = Vec::new();
    for s in new {
        let key = ItemKey::Suite(s.id);
        match old.iter().find(|o| o.id == s.id) {
            None => out.push(ItemChange {
                kind: ChangeKind::Added,
                key,
                badge: "TEST".into(),
                name: s.name.clone(),
                place: "Tests".into(),
                summary: format!(
                    "New test · {} {}",
                    s.steps.len(),
                    if s.steps.len() == 1 { "step" } else { "steps" }
                ),
                sections: whole(&suite_fields(s, request_name), LineKind::Added),
                unchanged: Vec::new(),
            }),
            Some(o) => {
                let (mut sections, unchanged, _) =
                    compare(&suite_fields(o, request_name), &suite_fields(s, request_name));
                let mut phrases = Vec::new();
                if o.name != s.name {
                    phrases.push(format!("Renamed from \"{}\"", o.name));
                    sections.insert(
                        0,
                        Section {
                            title: "Name".into(),
                            lines: diff_lines(&o.name, &s.name),
                        },
                    );
                }
                let (a, b) = (o.steps.len(), s.steps.len());
                if b > a {
                    phrases.push(format!("+{} {}", b - a, if b - a == 1 { "step" } else { "steps" }));
                } else if a > b {
                    phrases.push(format!("−{} {}", a - b, if a - b == 1 { "step" } else { "steps" }));
                }
                for (i, st) in s.steps.iter().enumerate() {
                    if let Some(os) = o.steps.iter().find(|x| x.id == st.id) {
                        if os.assertions != st.assertions || os.captures != st.captures {
                            phrases.push(format!("Step {} checks changed", i + 1));
                        }
                    }
                }
                if o.iterations != s.iterations {
                    phrases.push(format!("Iterations {} → {}", o.iterations, s.iterations));
                }
                if phrases.is_empty() && !sections.is_empty() {
                    phrases.push("Steps reordered".into());
                }
                if sections.is_empty() {
                    continue;
                }
                out.push(ItemChange {
                    kind: ChangeKind::Modified,
                    key,
                    badge: "TEST".into(),
                    name: s.name.clone(),
                    place: "Tests".into(),
                    summary: summary(phrases),
                    sections,
                    unchanged,
                });
            }
        }
    }
    for o in old.iter().filter(|o| !new.iter().any(|s| s.id == o.id)) {
        out.push(ItemChange {
            kind: ChangeKind::Deleted,
            key: ItemKey::Suite(o.id),
            badge: "TEST".into(),
            name: o.name.clone(),
            place: "Tests".into(),
            summary: "Deleted".into(),
            sections: whole(&suite_fields(o, request_name), LineKind::Removed),
            unchanged: Vec::new(),
        });
    }
    out
}

// ---------------------------------------------------------------- environments

fn template_fields(t: &EnvironmentTemplate) -> Vec<Field> {
    vec![
        field(
            "environments",
            "Environments",
            t.environments
                .iter()
                .map(|e| format!("{}{}", e.name, if e.protected { "  (protected)" } else { "" }))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        field(
            "variables",
            "Variables",
            t.variables.iter().map(variable_line).collect::<Vec<_>>().join("\n"),
        ),
    ]
}

/// Changes to the shared environment names. Values are never in the
/// workspace, so they can't show up here.
/// `token  (secret)`: one line per variable, as the readable view shows it.
fn variable_line(v: &crate::environment::TemplateVariable) -> String {
    let mut s = v.name.clone();
    if v.secret {
        s.push_str(SECRET_MARK);
    }
    if v.global {
        s.push_str("  (Globals)");
    }
    if !v.description.is_empty() {
        s.push_str(&format!("  # {}", v.description));
    }
    s
}

/// Marks a secret variable's line in an environment change.
pub const SECRET_MARK: &str = "  (secret)";

/// Section titles of environment changes (the view draws them as rows).
pub const ENV_SECTION: &str = "Environment";
pub const VARIABLES_SECTION: &str = "Variables";

fn plural_variables(n: usize) -> String {
    if n == 0 {
        "no variables".into()
    } else if n == 1 {
        "1 variable".into()
    } else {
        format!("{n} variables")
    }
}

/// `environments.yaml` by entity: one change per environment added,
/// removed or changed, and one for the variable list when it changed in a
/// file that was already committed (a new environment lists its variables).
pub fn diff_env_template(old: Option<&EnvironmentTemplate>, new: Option<&EnvironmentTemplate>) -> Vec<ItemChange> {
    let empty = EnvironmentTemplate::default();
    let (o, n) = (old.unwrap_or(&empty), new.unwrap_or(&empty));
    if o == n {
        return Vec::new();
    }
    let mut out = Vec::new();
    let env_item = |kind, name: &str, summary: String, sections: Vec<Section>| ItemChange {
        kind,
        key: ItemKey::Environment(name.to_string()),
        badge: "ENV".into(),
        name: name.to_string(),
        place: "Env".into(),
        summary,
        sections,
        unchanged: Vec::new(),
    };
    let all_vars = |t: &EnvironmentTemplate, kind: LineKind| Section {
        title: format!("{VARIABLES_SECTION} · {} · names only", t.variables.len()),
        lines: t
            .variables
            .iter()
            .map(|v| Line {
                kind,
                text: variable_line(v),
            })
            .collect(),
    };
    for e in &n.environments {
        match o.environments.iter().find(|x| x.name == e.name) {
            None => out.push(env_item(
                ChangeKind::Added,
                &e.name,
                format!("New environment · {}", plural_variables(n.variables.len())),
                vec![
                    Section {
                        title: ENV_SECTION.into(),
                        lines: vec![Line {
                            kind: LineKind::Added,
                            text: e.name.clone(),
                        }],
                    },
                    all_vars(n, LineKind::Added),
                ],
            )),
            Some(x) if x.protected != e.protected => out.push(env_item(
                ChangeKind::Modified,
                &e.name,
                if e.protected {
                    "Now protected"
                } else {
                    "No longer protected"
                }
                .into(),
                vec![Section {
                    title: ENV_SECTION.into(),
                    lines: vec![
                        Line {
                            kind: LineKind::Removed,
                            text: format!("{}{}", x.name, if x.protected { "  (protected)" } else { "" }),
                        },
                        Line {
                            kind: LineKind::Added,
                            text: format!("{}{}", e.name, if e.protected { "  (protected)" } else { "" }),
                        },
                    ],
                }],
            )),
            Some(_) => {}
        }
    }
    for e in &o.environments {
        if !n.environments.iter().any(|x| x.name == e.name) {
            out.push(env_item(
                ChangeKind::Deleted,
                &e.name,
                "Environment removed".into(),
                vec![Section {
                    title: ENV_SECTION.into(),
                    lines: vec![Line {
                        kind: LineKind::Removed,
                        text: e.name.clone(),
                    }],
                }],
            ));
        }
    }
    // The variable list itself, unless every environment is new (then each
    // of them already lists the variables).
    let kept_envs = n
        .environments
        .iter()
        .any(|e| o.environments.iter().any(|x| x.name == e.name));
    if o.variables != n.variables && (kept_envs || n.environments.is_empty()) {
        let (sections, unchanged, _) = compare(&template_fields(o), &template_fields(n));
        let sections: Vec<Section> = sections.into_iter().filter(|s| s.title == VARIABLES_SECTION).collect();
        let added: Vec<_> = n
            .variables
            .iter()
            .filter(|v| !o.variables.iter().any(|x| x.name == v.name))
            .collect();
        let removed: Vec<_> = o
            .variables
            .iter()
            .filter(|v| !n.variables.iter().any(|x| x.name == v.name))
            .collect();
        let mut phrases = Vec::new();
        for (list, verb) in [(added, "added"), (removed, "removed")] {
            match list.len() {
                0 => {}
                1 => phrases.push(format!("variable {} {verb}", list[0].name)),
                k => phrases.push(format!("{k} variables {verb}")),
            }
        }
        if phrases.is_empty() {
            phrases.push("Variable details changed".into());
        }
        out.push(ItemChange {
            kind: ChangeKind::Modified,
            key: ItemKey::Environments,
            badge: "ENV".into(),
            name: "Variables".into(),
            place: "Env".into(),
            summary: summary(phrases),
            sections,
            unchanged: unchanged.into_iter().filter(|t| t != "Environments").collect(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request::{HttpMethod, HttpRequest};
    use crate::Folder;

    #[test]
    fn environments_are_diffed_one_by_one() {
        use crate::environment::{TemplateEnvironment, TemplateVariable};
        let var = |n: &str, secret| TemplateVariable {
            name: n.into(),
            description: String::new(),
            secret,
            global: false,
        };
        let env = |n: &str| TemplateEnvironment {
            name: n.into(),
            protected: false,
            color: String::new(),
        };
        let new = EnvironmentTemplate {
            environments: vec![env("Local dev")],
            variables: vec![var("base_url", false), var("token", true), var("timeout", false)],
        };
        let items = diff_env_template(None, Some(&new));
        assert_eq!(
            items.len(),
            1,
            "a new file: one change per environment, no separate variable list"
        );
        assert_eq!(items[0].name, "Local dev");
        assert_eq!(items[0].summary, "New environment · 3 variables");
        assert_eq!(items[0].sections[1].title, "Variables · 3 · names only");
        assert_eq!(items[0].sections[1].lines[1].text, "token  (secret)");

        let mut more = new.clone();
        more.environments.push(env("Staging"));
        more.variables.push(var("region", false));
        let items = diff_env_template(Some(&new), Some(&more));
        let names: Vec<_> = items.iter().map(|i| (i.name.as_str(), i.summary.as_str())).collect();
        assert_eq!(
            names,
            [
                ("Staging", "New environment · 4 variables"),
                ("Variables", "Variable region added")
            ]
        );
    }

    fn http(name: &str, method: HttpMethod) -> Request {
        Request::new(
            name,
            RequestKind::Http(HttpRequest {
                method,
                url: "{{api}}/sessions".into(),
                ..Default::default()
            }),
        )
    }

    #[test]
    fn line_diff_marks_changed_lines() {
        let d = diff_lines("a\nb\nc", "a\nB\nc\nd");
        let kinds: Vec<_> = d.iter().map(|l| (l.kind, l.text.as_str())).collect();
        assert_eq!(
            kinds,
            vec![
                (LineKind::Same, "a"),
                (LineKind::Removed, "b"),
                (LineKind::Added, "B"),
                (LineKind::Same, "c"),
                (LineKind::Added, "d"),
            ]
        );
    }

    #[test]
    fn a_changed_script_shows_up_in_the_request_change() {
        let mut old = Collection::new("Shop");
        old.nodes.push(Node::Request(http("Login", HttpMethod::Post)));
        let mut new = old.clone();
        if let Some(Node::Request(r)) = new.nodes.first_mut() {
            r.scripts.before = "funnel.env.set('ts', Date.now());\n".into();
        }
        let changes = diff_collections(&[old], &[new]);
        assert_eq!(changes.len(), 1);
        assert!(
            changes[0].summary.contains("Before request script"),
            "{}",
            changes[0].summary
        );
    }

    #[test]
    fn requests_are_described_in_plain_words() {
        let mut old = Collection::new("Shop");
        let mut session = http("Create session", HttpMethod::Post);
        if let RequestKind::Http(h) = &mut session.kind {
            h.headers.push(KeyValue::new("X-Client", "funnel/0.3"));
        }
        let logout = http("Logout", HttpMethod::Delete);
        old.nodes.push(Node::Request(session.clone()));
        old.nodes.push(Node::Request(logout));

        let mut new = old.clone();
        new.nodes
            .retain(|n| !matches!(n, Node::Request(r) if r.name == "Logout"));
        if let Some(Node::Request(r)) = new.nodes.first_mut() {
            if let RequestKind::Http(h) = &mut r.kind {
                h.headers[0].value = "funnel/0.4".into();
                h.options.timeout_secs = Some(60);
            }
        }
        new.nodes.push(Node::Request(http("Refresh token", HttpMethod::Post)));

        let changes = diff_collections(&[old], &[new]);
        let rows: Vec<_> = changes
            .iter()
            .map(|c| (c.kind.letter(), c.badge.as_str(), c.name.as_str(), c.summary.as_str()))
            .collect();
        assert_eq!(
            rows,
            vec![
                (
                    "M",
                    "POST",
                    "Create session",
                    "Header X-Client changed · Timeout default → 60 s"
                ),
                ("A", "POST", "Refresh token", "New request"),
                ("D", "DEL", "Logout", "Deleted"),
            ]
        );
        let headers = &changes[0].sections[0];
        assert_eq!(headers.title, "Headers");
        assert_eq!(headers.lines[0].kind, LineKind::Removed);
        assert_eq!(headers.lines[1].text, "X-Client: funnel/0.4");
        assert!(changes[0].unchanged.contains(&"URL".to_string()));
    }

    #[test]
    fn moving_a_request_into_a_folder_is_one_change() {
        let mut old = Collection::new("Shop");
        let r = http("Login", HttpMethod::Post);
        old.nodes.push(Node::Request(r.clone()));
        let mut new = old.clone();
        new.nodes.clear();
        let mut f = Folder::new("Auth");
        f.children.push(Node::Request(r));
        new.nodes.push(Node::Folder(f));

        let changes = diff_collections(&[old], &[new]);
        assert_eq!(changes.len(), 2, "{changes:#?}");
        assert_eq!(changes[0].summary, "Folder Auth added");
        assert_eq!(changes[1].summary, "Moved to Shop › Auth");
    }

    #[test]
    fn a_new_collection_is_one_item() {
        let mut c = Collection::new("Public API");
        c.nodes.push(Node::Request(http("Get user", HttpMethod::Get)));
        c.nodes.push(Node::Request(http("Logout", HttpMethod::Delete)));
        let changes = diff_collections(&[], &[c]);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].summary, "New collection · 2 requests");
        assert_eq!(changes[0].sections[0].lines[0].text, "GET Get user");
    }

    #[test]
    fn environment_names_changes() {
        let old = EnvironmentTemplate::default();
        let mut new = old.clone();
        new.environments.push(crate::environment::TemplateEnvironment {
            name: "Staging".into(),
            protected: false,
            color: String::new(),
        });
        new.variables.push(crate::environment::TemplateVariable {
            name: "token".into(),
            description: String::new(),
            secret: true,
            global: false,
        });
        let c = diff_env_template(Some(&old), Some(&new));
        assert_eq!(c.len(), 1, "the new environment lists the new variable");
        assert_eq!(c[0].summary, "New environment · 1 variable");
        assert_eq!(c[0].sections[1].lines[0].text, "token  (secret)");
    }
}
