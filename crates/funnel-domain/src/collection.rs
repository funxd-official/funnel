use crate::ids::{CollectionId, FolderId, RequestId};
use crate::request::{Protocol, Request};
use serde::{Deserialize, Serialize};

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
}
