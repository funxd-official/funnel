use crate::ids::{CollectionId, FolderId, RequestId};
use crate::request::{Protocol, Request};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// A collection is one YAML file on disk: a named tree of folders and requests.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Collection {
    pub id: CollectionId,
    pub name: String,
    #[serde(default)]
    pub nodes: Vec<Node>,
}

// Requests dominate the tree, so boxing them would cost more than the
// padding on the few folders.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "node", rename_all = "snake_case")]
pub enum Node {
    Folder(Folder),
    Request(Request),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Folder {
    pub id: FolderId,
    pub name: String,
    #[serde(default)]
    pub children: Vec<Node>,
}

/// Index path from the collection root to a node, used to put a deleted
/// request back exactly where it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodePath(pub Vec<usize>);

impl Folder {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: FolderId::new(),
            name: name.into(),
            children: Vec::new(),
        }
    }

    /// The single protocol family inside this folder, shown as a dim hint
    /// ("gRPC", "REST", "WS"). `None` when mixed or empty.
    pub fn family(&self) -> Option<Protocol> {
        let mut found: Option<Protocol> = None;
        let mut mixed = false;
        visit(&self.children, &mut |r| match found {
            None => found = Some(r.protocol()),
            Some(p) if p != r.protocol() => mixed = true,
            _ => {}
        });
        if mixed {
            None
        } else {
            found
        }
    }

    pub fn request_count(&self) -> usize {
        let mut n = 0;
        visit(&self.children, &mut |_| n += 1);
        n
    }
}

/// A request or a folder, by id — what can be dragged in the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NodeKey {
    Request(RequestId),
    Folder(FolderId),
}

impl Node {
    pub fn key(&self) -> NodeKey {
        match self {
            Node::Request(r) => NodeKey::Request(r.id),
            Node::Folder(f) => NodeKey::Folder(f.id),
        }
    }

    /// True if `key` is this node or anything inside it (a folder can't be
    /// moved into itself).
    pub fn contains(&self, key: NodeKey) -> bool {
        self.key() == key
            || match self {
                Node::Folder(f) => f.children.iter().any(|c| c.contains(key)),
                Node::Request(_) => false,
            }
    }

    /// Every request id in this node.
    pub fn request_ids(&self) -> Vec<RequestId> {
        match self {
            Node::Request(r) => vec![r.id],
            Node::Folder(f) => f.children.iter().flat_map(Node::request_ids).collect(),
        }
    }
}

impl Collection {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: CollectionId::new(),
            name: name.into(),
            nodes: Vec::new(),
        }
    }

    pub fn requests(&self) -> Vec<&Request> {
        let mut out = Vec::new();
        collect(&self.nodes, &mut out);
        out
    }

    pub fn find_request(&self, id: RequestId) -> Option<&Request> {
        self.requests().into_iter().find(|r| r.id == id)
    }

    pub fn find_request_mut(&mut self, id: RequestId) -> Option<&mut Request> {
        find_mut(&mut self.nodes, id)
    }

    /// Names of the folders that lead to a request, for breadcrumbs.
    pub fn folder_trail(&self, id: RequestId) -> Option<Vec<String>> {
        trail(&self.nodes, id)
    }

    /// Folder by name at the top level, created on demand.
    pub fn folder_mut(&mut self, name: &str) -> &mut Folder {
        let idx = self
            .nodes
            .iter()
            .position(|n| matches!(n, Node::Folder(f) if f.name == name));
        let idx = idx.unwrap_or_else(|| {
            self.nodes.push(Node::Folder(Folder::new(name)));
            self.nodes.len() - 1
        });
        match &mut self.nodes[idx] {
            Node::Folder(f) => f,
            Node::Request(_) => unreachable!("index points at a folder"),
        }
    }

    pub fn remove_request(&mut self, id: RequestId) -> Option<(Request, NodePath)> {
        let path = path_to(&self.nodes, id)?;
        let removed = remove_at(&mut self.nodes, &path.0)?;
        Some((removed, path))
    }

    /// Re-insert a request at `path`; falls back to the end of the deepest
    /// folder that still exists.
    pub fn insert_at(&mut self, path: &NodePath, request: Request) {
        fn go(nodes: &mut Vec<Node>, path: &[usize], request: Request) {
            if let [i, rest @ ..] = path {
                if !rest.is_empty() {
                    if let Some(Node::Folder(f)) = nodes.get_mut(*i) {
                        return go(&mut f.children, rest, request);
                    }
                }
            }
            let at = path.last().copied().unwrap_or(0).min(nodes.len());
            nodes.insert(at, Node::Request(request));
        }
        go(&mut self.nodes, &path.0, request);
    }

    /// Add a node inside folder `parent`, or at the top level when `None`.
    /// Returns false when the folder no longer exists.
    pub fn add_node(&mut self, parent: Option<FolderId>, node: Node) -> bool {
        fn go(nodes: &mut [Node], id: FolderId, node: &mut Option<Node>) -> bool {
            for n in nodes {
                if let Node::Folder(f) = n {
                    if f.id == id {
                        f.children.extend(node.take());
                        return true;
                    }
                    if go(&mut f.children, id, node) {
                        return true;
                    }
                }
            }
            false
        }
        match parent {
            None => {
                self.nodes.push(node);
                true
            }
            Some(id) => go(&mut self.nodes, id, &mut Some(node)),
        }
    }

    /// Copy a request right below the original ("Get user copy").
    /// Name, folders and order as in `old`; what's in the requests stays.
    /// A request `old` doesn't have goes last in its folder, or at the top
    /// level when that's gone.
    pub fn lay_out_as(&mut self, old: &Collection) {
        fn go(old: &[Node], mine: &mut Vec<(Option<FolderId>, Request)>) -> Vec<Node> {
            let mut out = Vec::new();
            for node in old {
                match node {
                    Node::Request(r) => {
                        let at = mine.iter().position(|(_, m)| m.id == r.id);
                        out.extend(at.map(|i| Node::Request(mine.remove(i).1)));
                    }
                    Node::Folder(f) => out.push(Node::Folder(Folder {
                        children: go(&f.children, mine),
                        ..f.clone()
                    })),
                }
            }
            out
        }
        fn list(nodes: &[Node], folder: Option<FolderId>, out: &mut Vec<(Option<FolderId>, Request)>) {
            for node in nodes {
                match node {
                    Node::Request(r) => out.push((folder, r.clone())),
                    Node::Folder(f) => list(&f.children, Some(f.id), out),
                }
            }
        }
        let mut mine = Vec::new();
        list(&self.nodes, None, &mut mine);
        self.name = old.name.clone();
        self.nodes = go(&old.nodes, &mut mine);
        for (folder, request) in mine {
            let folder = folder.filter(|f| self.keys().contains(&NodeKey::Folder(*f)));
            if let Some(children) = self.children_mut(folder) {
                children.push(Node::Request(request));
            }
        }
    }

    /// Every request and folder in it.
    pub fn keys(&self) -> HashSet<NodeKey> {
        fn go(nodes: &[Node], out: &mut HashSet<NodeKey>) {
            for n in nodes {
                out.insert(n.key());
                if let Node::Folder(f) = n {
                    go(&f.children, out);
                }
            }
        }
        let mut out = HashSet::new();
        go(&self.nodes, &mut out);
        out
    }

    /// Make every request and folder id the only one: in this collection and
    /// among `seen`, those of the collections before it. The same request twice
    /// is kept once; one that differs gets an id of its own. Whether anything
    /// changed.
    pub fn own_ids(&mut self, seen: &mut HashSet<NodeKey>) -> bool {
        fn go(
            nodes: &mut Vec<Node>,
            elsewhere: &HashSet<NodeKey>,
            here: &mut HashMap<NodeKey, Node>,
            changed: &mut bool,
        ) {
            nodes.retain_mut(|node| {
                let key = node.key();
                match here.get(&key) {
                    Some(first) if first == node => {
                        *changed = true;
                        return false;
                    }
                    Some(_) => {}
                    None if elsewhere.contains(&key) => {}
                    None => {
                        here.insert(key, node.clone());
                        if let Node::Folder(f) = node {
                            go(&mut f.children, elsewhere, here, changed);
                        }
                        return true;
                    }
                }
                *changed = true;
                match node {
                    Node::Request(r) => r.id = RequestId::new(),
                    Node::Folder(f) => {
                        f.id = FolderId::new();
                        go(&mut f.children, elsewhere, here, changed);
                    }
                }
                true
            });
        }
        let mut changed = false;
        go(&mut self.nodes, seen, &mut HashMap::new(), &mut changed);
        seen.extend(self.keys());
        changed
    }

    pub fn duplicate_request(&mut self, id: RequestId) -> Option<RequestId> {
        let path = path_to(&self.nodes, id)?;
        let mut copy = self.find_request(id)?.clone();
        copy.id = RequestId::new();
        copy.name = format!("{} copy", copy.name);
        let new_id = copy.id;
        let mut below = path.0.clone();
        if let Some(last) = below.last_mut() {
            *last += 1;
        }
        self.insert_at(&NodePath(below), copy);
        Some(new_id)
    }

    /// Where a node sits: its parent folder (`None` = top level) and index.
    pub fn locate(&self, key: NodeKey) -> Option<(Option<FolderId>, usize)> {
        fn go(nodes: &[Node], parent: Option<FolderId>, key: NodeKey) -> Option<(Option<FolderId>, usize)> {
            for (i, n) in nodes.iter().enumerate() {
                if n.key() == key {
                    return Some((parent, i));
                }
                if let Node::Folder(f) = n {
                    if let Some(found) = go(&f.children, Some(f.id), key) {
                        return Some(found);
                    }
                }
            }
            None
        }
        go(&self.nodes, None, key)
    }

    /// Remove a request or folder (with everything in it) and return it.
    pub fn take(&mut self, key: NodeKey) -> Option<Node> {
        let (parent, index) = self.locate(key)?;
        Some(self.children_mut(parent)?.remove(index))
    }

    /// Insert at `index` (clamped) inside `parent`; false if the folder is gone.
    pub fn insert(&mut self, parent: Option<FolderId>, index: usize, node: Node) -> bool {
        match self.children_mut(parent) {
            Some(children) => {
                let at = index.min(children.len());
                children.insert(at, node);
                true
            }
            None => false,
        }
    }

    /// The child list of a folder, or the top level for `None`.
    pub fn children_mut(&mut self, parent: Option<FolderId>) -> Option<&mut Vec<Node>> {
        fn go(nodes: &mut [Node], id: FolderId) -> Option<&mut Vec<Node>> {
            for n in nodes.iter_mut() {
                if let Node::Folder(f) = n {
                    if f.id == id {
                        return Some(&mut f.children);
                    }
                    if let Some(found) = go(&mut f.children, id) {
                        return Some(found);
                    }
                }
            }
            None
        }
        match parent {
            None => Some(&mut self.nodes),
            Some(id) => go(&mut self.nodes, id),
        }
    }

    /// `(id, "Folder › Sub", depth)` for every folder, in tree order.
    pub fn folders(&self) -> Vec<(FolderId, String, usize)> {
        fn go(nodes: &[Node], trail: &mut Vec<String>, out: &mut Vec<(FolderId, String, usize)>) {
            for n in nodes {
                if let Node::Folder(f) = n {
                    trail.push(f.name.clone());
                    out.push((f.id, trail.join(" › "), trail.len() - 1));
                    go(&f.children, trail, out);
                    trail.pop();
                }
            }
        }
        let mut out = Vec::new();
        go(&self.nodes, &mut Vec::new(), &mut out);
        out
    }

    pub fn remove_folder(&mut self, id: FolderId) -> bool {
        fn go(nodes: &mut Vec<Node>, id: FolderId) -> bool {
            if let Some(i) = nodes.iter().position(|n| matches!(n, Node::Folder(f) if f.id == id)) {
                nodes.remove(i);
                return true;
            }
            nodes.iter_mut().any(|n| match n {
                Node::Folder(f) => go(&mut f.children, id),
                Node::Request(_) => false,
            })
        }
        go(&mut self.nodes, id)
    }
}

fn visit(nodes: &[Node], f: &mut impl FnMut(&Request)) {
    for n in nodes {
        match n {
            Node::Request(r) => f(r),
            Node::Folder(folder) => visit(&folder.children, f),
        }
    }
}

fn collect<'a>(nodes: &'a [Node], out: &mut Vec<&'a Request>) {
    for n in nodes {
        match n {
            Node::Request(r) => out.push(r),
            Node::Folder(f) => collect(&f.children, out),
        }
    }
}

fn find_mut(nodes: &mut [Node], id: RequestId) -> Option<&mut Request> {
    for n in nodes {
        match n {
            Node::Request(r) if r.id == id => return Some(r),
            Node::Folder(f) => {
                if let Some(r) = find_mut(&mut f.children, id) {
                    return Some(r);
                }
            }
            _ => {}
        }
    }
    None
}

fn trail(nodes: &[Node], id: RequestId) -> Option<Vec<String>> {
    for n in nodes {
        match n {
            Node::Request(r) if r.id == id => return Some(Vec::new()),
            Node::Folder(f) => {
                if let Some(mut rest) = trail(&f.children, id) {
                    rest.insert(0, f.name.clone());
                    return Some(rest);
                }
            }
            _ => {}
        }
    }
    None
}

fn path_to(nodes: &[Node], id: RequestId) -> Option<NodePath> {
    for (i, n) in nodes.iter().enumerate() {
        match n {
            Node::Request(r) if r.id == id => return Some(NodePath(vec![i])),
            Node::Folder(f) => {
                if let Some(NodePath(mut rest)) = path_to(&f.children, id) {
                    rest.insert(0, i);
                    return Some(NodePath(rest));
                }
            }
            _ => {}
        }
    }
    None
}

fn remove_at(nodes: &mut Vec<Node>, path: &[usize]) -> Option<Request> {
    match path {
        [i] => match nodes.get(*i) {
            Some(Node::Request(_)) => match nodes.remove(*i) {
                Node::Request(r) => Some(r),
                Node::Folder(_) => None,
            },
            _ => None,
        },
        [i, rest @ ..] => match nodes.get_mut(*i) {
            Some(Node::Folder(f)) => remove_at(&mut f.children, rest),
            _ => None,
        },
        [] => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request::{HttpRequest, RequestKind};

    #[test]
    fn the_old_layout_keeps_what_is_in_the_requests() {
        let request = |name: &str| Request::new(name, RequestKind::Http(Default::default()));
        let mut f = Folder::new("F");
        f.children = vec![Node::Request(request("C"))];
        let mut old = Collection::new("Shop");
        old.nodes = vec![
            Node::Request(request("A")),
            Node::Request(request("B")),
            Node::Folder(f),
        ];
        let mut now = old.clone();
        now.name = "Toko".into();
        now.nodes.reverse();
        if let Node::Folder(f) = &mut now.nodes[0] {
            f.name = "G".into();
            f.children.push(Node::Request(request("new in F")));
        }
        if let Node::Request(b) = &mut now.nodes[1] {
            b.name = "B edited".into();
        }
        now.nodes.pop(); // A was deleted
        let mut added = Folder::new("Added");
        added.children = vec![Node::Request(request("new elsewhere"))];
        now.nodes.push(Node::Folder(added));
        now.lay_out_as(&old);
        assert_eq!(now.name, "Shop");
        let names: Vec<_> = now.requests().iter().map(|r| r.name.clone()).collect();
        assert_eq!(names, ["B edited", "C", "new in F", "new elsewhere"]);
        assert!(
            matches!(&now.nodes[1], Node::Folder(f) if f.name == "F"),
            "{:?}",
            now.nodes
        );
        assert_eq!(now.nodes.len(), 3, "the added folder is gone, its request isn't");
    }

    #[test]
    fn ids_a_merge_left_twice_become_one_each() {
        let request = |name: &str| Request::new(name, RequestKind::Http(Default::default()));
        let (a, b, d) = (request("A"), request("B"), request("D"));
        let mut edited = b.clone();
        edited.name = "B edited".into();
        let mut f = Folder::new("F");
        f.children = vec![Node::Request(d.clone()), Node::Request(a.clone())];
        let mut c = Collection::new("Shop");
        c.nodes = [a.clone(), b.clone(), edited].into_iter().map(Node::Request).collect();
        c.nodes.push(Node::Folder(f.clone()));
        c.nodes.push(Node::Folder(f));
        let mut seen = HashSet::new();
        assert!(c.own_ids(&mut seen));
        let names: Vec<_> = c.requests().iter().map(|r| r.name.clone()).collect();
        assert_eq!(names, ["A", "B", "B edited", "D"], "the same one is kept once");
        assert_eq!(c.find_request(b.id).unwrap().name, "B");
        assert_eq!(c.keys().len(), 5, "four requests and a folder, each its own id");
        assert!(!c.own_ids(&mut HashSet::new()), "nothing left to change");

        // One moved to another collection on one side, edited on the other.
        let mut other = Collection::new("Other");
        other.nodes = vec![Node::Request(d.clone()), Node::Request(request("E"))];
        assert!(other.own_ids(&mut seen));
        assert_eq!(other.requests().len(), 2);
        assert!(other.find_request(d.id).is_none());
    }

    #[test]
    fn remove_and_undo_restores_position() {
        let mut c = Collection::new("Shop Backend");
        let a = Request::new("A", RequestKind::Http(HttpRequest::default()));
        let b = Request::new("B", RequestKind::Http(HttpRequest::default()));
        let b_id = b.id;
        let folder = c.folder_mut("Public API");
        folder.children.push(Node::Request(a));
        folder.children.push(Node::Request(b));

        let (removed, path) = c.remove_request(b_id).unwrap();
        assert_eq!(path, NodePath(vec![0, 1]));
        assert!(c.find_request(b_id).is_none());

        c.insert_at(&path, removed);
        assert_eq!(c.folder_trail(b_id).unwrap(), ["Public API"]);
        assert_eq!(c.requests()[1].name, "B");
    }

    #[test]
    fn add_inside_folder_and_duplicate_below() {
        let mut c = Collection::new("Shop");
        let folder = Folder::new("Public API");
        let fid = folder.id;
        c.nodes.push(Node::Folder(folder));
        let a = Request::new("A", RequestKind::Http(HttpRequest::default()));
        let a_id = a.id;
        assert!(c.add_node(Some(fid), Node::Request(a)));
        c.add_node(
            Some(fid),
            Node::Request(Request::new("B", RequestKind::Http(HttpRequest::default()))),
        );
        assert!(!c.add_node(Some(FolderId::new()), Node::Folder(Folder::new("gone"))));

        let copy = c.duplicate_request(a_id).unwrap();
        let names: Vec<_> = c.requests().iter().map(|r| r.name.clone()).collect();
        assert_eq!(names, ["A", "A copy", "B"]);
        assert_eq!(c.folder_trail(copy).unwrap(), ["Public API"]);
        assert_ne!(copy, a_id);
    }

    #[test]
    fn locate_take_and_insert_move_nodes() {
        let mut c = Collection::new("Shop");
        let mut api = Folder::new("API");
        let api_id = api.id;
        let mut inner = Folder::new("Inner");
        let inner_id = inner.id;
        let a = Request::new("A", RequestKind::Http(HttpRequest::default()));
        let a_key = NodeKey::Request(a.id);
        inner.children.push(Node::Request(a));
        api.children.push(Node::Folder(inner));
        c.nodes.push(Node::Folder(api));
        let b = Request::new("B", RequestKind::Http(HttpRequest::default()));
        let b_key = NodeKey::Request(b.id);
        c.nodes.push(Node::Request(b));

        assert_eq!(c.locate(a_key), Some((Some(inner_id), 0)));
        assert_eq!(c.locate(b_key), Some((None, 1)));

        // Move B to the top of Inner, before A.
        let b = c.take(b_key).unwrap();
        assert!(c.insert(Some(inner_id), 0, b));
        let names: Vec<_> = c.requests().iter().map(|r| r.name.clone()).collect();
        assert_eq!(names, ["B", "A"]);
        assert_eq!(c.folder_trail(c.requests()[0].id).unwrap(), ["API", "Inner"]);

        // A folder contains itself and its children; insert into a gone folder fails.
        let api_node = c.take(NodeKey::Folder(api_id)).unwrap();
        assert!(api_node.contains(NodeKey::Folder(inner_id)) && api_node.contains(a_key));
        assert_eq!(api_node.request_ids().len(), 2);
        assert!(!c.insert(Some(inner_id), 0, api_node.clone()));
        assert!(c.insert(None, 99, api_node));
        assert_eq!(
            c.folders().iter().map(|f| (f.1.as_str(), f.2)).collect::<Vec<_>>(),
            [("API", 0), ("API › Inner", 1)]
        );
    }
}
