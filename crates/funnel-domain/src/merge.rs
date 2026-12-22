//! Pull conflicts (screens 26–28): a file Git couldn't merge, split into
//! the parts both sides agree on and the blocks that need a choice.

/// How a conflict block is settled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    Ours,
    Theirs,
    /// Yours, then theirs.
    Both,
    /// Typed by the user (whole lines).
    Custom(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub ours: Vec<String>,
    pub theirs: Vec<String>,
    pub choice: Option<Choice>,
    /// Where it is, in words: `steps · Wait for payment · timeout`.
    pub context: String,
}

impl Conflict {
    /// One `key: value` line on each side with the same key: the block is a
    /// single field. Returns `(prefix, ours, theirs)` where the prefix holds
    /// the indentation and `key: `.
    pub fn field(&self) -> Option<(String, String, String)> {
        let ([o], [t]) = (self.ours.as_slice(), self.theirs.as_slice()) else {
            return None;
        };
        let split = |l: &str| {
            let at = l.find(": ")?;
            Some((l[..at + 2].to_string(), l[at + 2..].to_string()))
        };
        let (po, vo) = split(o)?;
        let (pt, vt) = split(t)?;
        (po == pt).then_some((po, vo, vt))
    }

    /// The lines this block becomes, once chosen.
    pub fn resolved(&self) -> Option<Vec<String>> {
        Some(match self.choice.as_ref()? {
            Choice::Ours => self.ours.clone(),
            Choice::Theirs => self.theirs.clone(),
            Choice::Both => self.ours.iter().chain(&self.theirs).cloned().collect(),
            Choice::Custom(text) => text.lines().map(str::to_string).collect(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Chunk {
    Same(Vec<String>),
    Conflict(Conflict),
}

/// A conflicted file. Without conflict markers (one side deleted it, or it
/// isn't text) the whole file is one block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeFile {
    /// Relative to the repository root.
    pub path: String,
    pub chunks: Vec<Chunk>,
    /// Yours / theirs deleted the file (whole-file conflicts only).
    pub ours_deleted: bool,
    pub theirs_deleted: bool,
    /// Not text: one side or the other, as it is.
    pub binary: bool,
    pub trailing_newline: bool,
}

impl MergeFile {
    /// Read the file Git left with `<<<<<<<` / `=======` / `>>>>>>>` markers.
    /// `ours` / `theirs` are the two versions, for files without markers.
    pub fn read(path: &str, working: Option<&str>, ours: Option<&str>, theirs: Option<&str>) -> MergeFile {
        if let Some(chunks) = working.and_then(parse_markers) {
            return MergeFile {
                path: path.to_string(),
                chunks,
                ours_deleted: false,
                theirs_deleted: false,
                binary: false,
                trailing_newline: working.is_some_and(|w| w.ends_with('\n')),
            };
        }
        let lines = |t: Option<&str>| t.map(|t| t.lines().map(str::to_string).collect()).unwrap_or_default();
        MergeFile {
            path: path.to_string(),
            chunks: vec![Chunk::Conflict(Conflict {
                ours: lines(ours),
                theirs: lines(theirs),
                choice: None,
                context: "Whole file".into(),
            })],
            ours_deleted: ours.is_none(),
            theirs_deleted: theirs.is_none(),
            binary: false,
            trailing_newline: ours.or(theirs).is_none_or(|t| t.ends_with('\n')),
        }
    }

    /// A file that isn't text.
    pub fn of_binary(path: &str, ours_deleted: bool, theirs_deleted: bool) -> MergeFile {
        MergeFile {
            ours_deleted,
            theirs_deleted,
            binary: true,
            ..MergeFile::read(path, None, None, None)
        }
    }

    pub fn conflicts(&self) -> impl Iterator<Item = &Conflict> {
        self.chunks.iter().filter_map(|c| match c {
            Chunk::Conflict(x) => Some(x),
            Chunk::Same(_) => None,
        })
    }

    pub fn conflict_mut(&mut self, index: usize) -> Option<&mut Conflict> {
        self.chunks
            .iter_mut()
            .filter_map(|c| match c {
                Chunk::Conflict(x) => Some(x),
                Chunk::Same(_) => None,
            })
            .nth(index)
    }

    pub fn total(&self) -> usize {
        self.conflicts().count()
    }

    pub fn unresolved(&self) -> usize {
        self.conflicts().filter(|c| c.choice.is_none()).count()
    }

    /// The whole-file block chose a side that deleted the file.
    pub fn deletes(&self) -> bool {
        match self.conflicts().next().and_then(|c| c.choice.as_ref()) {
            Some(Choice::Ours) => self.ours_deleted,
            Some(Choice::Theirs) => self.theirs_deleted,
            _ => false,
        }
    }

    /// The merged text: `None` while a block is open, `Some(None)` when the
    /// file is deleted.
    pub fn result(&self) -> Option<Option<String>> {
        if self.unresolved() > 0 {
            return None;
        }
        if self.deletes() {
            return Some(None);
        }
        let mut lines = Vec::new();
        for chunk in &self.chunks {
            match chunk {
                Chunk::Same(l) => lines.extend(l.iter().cloned()),
                Chunk::Conflict(c) => lines.extend(c.resolved()?),
            }
        }
        let mut text = lines.join("\n");
        if self.trailing_newline && !text.is_empty() {
            text.push('\n');
        }
        Some(Some(text))
    }

    /// One side of the file as a whole (yours or theirs).
    pub fn side(&self, ours: bool) -> String {
        let mut lines = Vec::new();
        for chunk in &self.chunks {
            match chunk {
                Chunk::Same(l) => lines.extend(l.iter().cloned()),
                Chunk::Conflict(c) => lines.extend(if ours { c.ours.clone() } else { c.theirs.clone() }),
            }
        }
        lines.join("\n")
    }

    /// Short description for the sidebar row.
    pub fn summary(&self) -> String {
        match self.total() {
            1 => {
                let c = self.conflicts().next().map(|c| c.context.clone()).unwrap_or_default();
                if c == "Whole file" {
                    match (self.ours_deleted, self.theirs_deleted) {
                        (true, _) => "You deleted it; it changed on the remote".into(),
                        (_, true) => "Deleted on the remote; you changed it".into(),
                        _ => "Changed on both sides".into(),
                    }
                } else {
                    format!("{} changed on both sides", last_part(&c))
                }
            }
            n => format!("{n} blocks changed on both sides"),
        }
    }
}

fn last_part(context: &str) -> &str {
    context.rsplit(" · ").next().unwrap_or(context)
}

/// Chunks of a file with conflict markers, or `None` when it has none. Git
/// makes the markers of a file both sides renamed one longer.
pub fn parse_markers(text: &str) -> Option<Vec<Chunk>> {
    let first = text.lines().find(|l| l.starts_with("<<<<<<<"))?;
    let size = if first.starts_with("<<<<<<<< ") { 8 } else { 7 };
    let [start, base, middle, end] = ["<", "|", "=", ">"].map(|c| c.repeat(size));
    #[derive(PartialEq)]
    enum At {
        Same,
        Ours,
        Base,
        Theirs,
    }
    let mut chunks = Vec::new();
    let mut same: Vec<String> = Vec::new();
    let (mut ours, mut theirs) = (Vec::new(), Vec::new());
    let mut at = At::Same;
    let mut found = false;
    for line in text.lines() {
        let marker = |m: &str| line == m || line.starts_with(&format!("{m} "));
        match at {
            At::Same if marker(&start) => {
                found = true;
                at = At::Ours;
            }
            At::Same => same.push(line.to_string()),
            At::Ours if marker(&base) => at = At::Base,
            At::Ours | At::Base if line == middle => at = At::Theirs,
            At::Ours => ours.push(line.to_string()),
            At::Base => {}
            At::Theirs if marker(&end) => {
                let before: Vec<&str> = chunks
                    .iter()
                    .flat_map(|c| match c {
                        Chunk::Same(l) => l.iter().map(String::as_str).collect::<Vec<_>>(),
                        Chunk::Conflict(c) => c.ours.iter().map(String::as_str).collect(),
                    })
                    .chain(same.iter().map(String::as_str))
                    .collect();
                let first = ours.first().or(theirs.first()).cloned().unwrap_or_default();
                let context = context_of(&before, &first);
                if !same.is_empty() {
                    chunks.push(Chunk::Same(std::mem::take(&mut same)));
                }
                chunks.push(Chunk::Conflict(Conflict {
                    ours: std::mem::take(&mut ours),
                    theirs: std::mem::take(&mut theirs),
                    choice: None,
                    context,
                }));
                at = At::Same;
            }
            At::Theirs => theirs.push(line.to_string()),
        }
    }
    if !found || at != At::Same {
        return None;
    }
    if !same.is_empty() {
        chunks.push(Chunk::Same(same));
    }
    Some(chunks)
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The YAML keys (and list item names) above a line:
/// `steps · Wait for payment · timeout`.
fn context_of(before: &[&str], first: &str) -> String {
    let mut parts = Vec::new();
    if let Some(key) = key_of(first) {
        parts.push(key);
    }
    let mut limit = indent(first);
    for (at, line) in before.iter().enumerate().rev() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let i = indent(line);
        if i < limit {
            parts.push(item_name(&before[at + 1..], i).unwrap_or_else(|| label_of(line)));
            limit = i;
            if i == 0 {
                break;
            }
        }
    }
    parts.retain(|p| !p.is_empty());
    parts.reverse();
    if parts.is_empty() {
        "Top of the file".into()
    } else {
        parts.join(" · ")
    }
}

/// A list item is better known by its `name:` (or `key:`) further down:
/// `- node: request` / `  name: Create session` → `Create session`.
fn item_name(after: &[&str], item_indent: usize) -> Option<String> {
    let inner = item_indent + 2;
    let mut key = None;
    for line in after {
        if line.trim().is_empty() {
            continue;
        }
        if indent(line) < inner {
            break;
        }
        if indent(line) > inner {
            continue;
        }
        let t = line.trim_start();
        if let Some(v) = t.strip_prefix("name: ") {
            return Some(v.trim().trim_matches(['"', '\'']).to_string());
        }
        if let Some(v) = t.strip_prefix("key: ") {
            key = Some(v.trim().trim_matches(['"', '\'']).to_string());
        }
    }
    key
}

/// `timeout: 60s` → `timeout`; `- name: Check order` → `name`.
fn key_of(line: &str) -> Option<String> {
    let t = line.trim_start().trim_start_matches("- ");
    let (key, _) = t.split_once(':')?;
    let key = key.trim().trim_matches('"');
    (!key.is_empty() && !key.contains(' ')).then(|| key.to_string())
}

/// A list item is named by its `name:` (or first value); a map by its key.
fn label_of(line: &str) -> String {
    let t = line.trim_start();
    match t.strip_prefix("- ") {
        Some(item) => match item.split_once(':') {
            Some((_, v)) if !v.trim().is_empty() => v.trim().trim_matches('"').to_string(),
            Some((k, _)) => k.trim().to_string(),
            None => item.trim().to_string(),
        },
        None => t.split(':').next().unwrap_or("").trim().trim_matches('"').to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "name: Checkout\nsteps:\n  - name: Check order\n    check: ok\n  - name: Wait for payment\n    ws: realtime\n<<<<<<< HEAD\n    timeout: 60s\n=======\n    timeout: 45s\n>>>>>>> origin/main\n  - name: Done\n";

    #[test]
    fn markers_become_blocks_with_a_place() {
        let f = MergeFile::read("c.yaml", Some(FILE), None, None);
        assert_eq!(f.total(), 1);
        let c = f.conflicts().next().unwrap();
        assert_eq!(c.context, "steps · Wait for payment · timeout");
        assert_eq!(c.field().unwrap(), ("    timeout: ".into(), "60s".into(), "45s".into()));
        assert_eq!(f.summary(), "timeout changed on both sides");
        assert!(f.result().is_none());
    }

    #[test]
    fn choices_build_the_result() {
        let mut f = MergeFile::read("c.yaml", Some(FILE), None, None);
        f.conflict_mut(0).unwrap().choice = Some(Choice::Custom("    timeout: 50s".into()));
        let text = f.result().unwrap().unwrap();
        assert!(text.contains("    timeout: 50s\n  - name: Done\n"));
        assert!(!text.contains("<<<<"));
        f.conflict_mut(0).unwrap().choice = Some(Choice::Both);
        assert!(f.result().unwrap().unwrap().contains("60s\n    timeout: 45s"));
    }

    #[test]
    fn list_items_are_named_by_their_name_field() {
        let text = "nodes:\n- node: folder\n  name: Public API\n  children:\n  - node: request\n    name: Create session\n    method: POST\n<<<<<<< HEAD\n    url: a\n=======\n    url: b\n>>>>>>> origin/main\n";
        let f = MergeFile::read("c.yaml", Some(text), None, None);
        assert_eq!(
            f.conflicts().next().unwrap().context,
            "Public API · Create session · url"
        );
    }

    #[test]
    fn diff3_style_and_whole_files() {
        let text = "a\n<<<<<<< ours\nx\n||||||| base\nb\n=======\ny\n>>>>>>> theirs\n";
        let chunks = parse_markers(text).unwrap();
        assert_eq!(chunks.len(), 2);
        assert!(parse_markers("plain\n").is_none());
        assert!(parse_markers("<<<<<<< x\nunclosed\n").is_none());

        // Both sides renamed the file: longer markers, and `=======` is text.
        let text = "<<<<<<<< HEAD:a.yaml\nx\n=======\n========\ny\n>>>>>>>> origin/main:b.yaml\n";
        let chunks = parse_markers(text).unwrap();
        let [Chunk::Conflict(c)] = &chunks[..] else {
            panic!("{chunks:?}")
        };
        assert_eq!(
            (&c.ours[..], &c.theirs[..]),
            (&["x".into(), "=======".into()][..], &["y".into()][..])
        );
        let mut f = MergeFile::read("x.yaml", None, None, Some("t\n"));
        assert!(f.ours_deleted);
        f.conflict_mut(0).unwrap().choice = Some(Choice::Ours);
        assert_eq!(f.result(), Some(None));
        f.conflict_mut(0).unwrap().choice = Some(Choice::Theirs);
        assert_eq!(f.result(), Some(Some("t\n".into())));
    }
}
