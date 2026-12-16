//! Save Response (screens 06.8–06.12): Funnel's request and response mapped
//! to `funnel-save-response`, and the examples kept in the workspace.
//!
//! A request has no file of its own (a collection is one YAML file), so its
//! examples live in `collections/examples/<request id>.examples/`, keyed by
//! the request's id: renaming or moving the request, or its collection,
//! keeps them. Collection files are only read from `collections/` itself.

use crate::state::{AppState, ExampleTab, Tab, TabId};
use funnel_domain::{
    Body, BodyKind, CollectionId, HttpMethod, KeyValue, Request, RequestId, RequestKind, Response, ResponseStatus,
};
use funnel_save_response::model::{Example, LiveResponse, RequestSnapshot, ResponseSnapshot};
use funnel_save_response::store;
use funnel_save_response::ui::ExampleView;
use std::path::{Path, PathBuf};

/// The path `store` treats as the request's file: its examples go in the
/// folder next to it.
pub fn request_file(workspace: &Path, request: RequestId) -> PathBuf {
    workspace
        .join("collections")
        .join("examples")
        .join(format!("{request}.yaml"))
}

/// The request as written: `{{variables}}` stay unresolved, so no token or
/// secret value reaches the file.
pub fn snapshot(req: &Request) -> Option<RequestSnapshot> {
    let pairs = |rows: &[KeyValue]| {
        rows.iter()
            .filter(|r| r.enabled && !r.is_blank())
            .map(|r| (r.key.clone(), r.value.clone()))
            .collect()
    };
    match &req.kind {
        RequestKind::Http(h) => Some(RequestSnapshot::Rest {
            method: h.method.as_str().into(),
            url: h.url.clone(),
            headers: pairs(&h.headers),
            body: match h.body.kind {
                BodyKind::Json => Some(h.body.json.clone()),
                BodyKind::Raw => Some(h.body.raw.clone()),
                BodyKind::Form => Some(
                    funnel_domain::url::join_query(
                        "",
                        &h.body
                            .form
                            .iter()
                            .filter(|f| f.enabled && !f.is_blank())
                            .map(|f| (f.key.clone(), f.value.clone()))
                            .collect::<Vec<_>>(),
                    )
                    .trim_start_matches('?')
                    .to_string(),
                ),
                // Files are paths on this computer: not part of an example.
                BodyKind::Multipart | BodyKind::None => None,
            }
            .filter(|b| !b.is_empty()),
        }),
        RequestKind::Grpc(g) => Some(RequestSnapshot::Grpc {
            service: g.service.clone(),
            method: g.method.clone(),
            message: g.message.clone(),
            metadata: pairs(&g.metadata),
        }),
        RequestKind::WebSocket(_) => None,
    }
}

/// The response after Send: the body as shown (text, JSON pretty-printed) and
/// as received.
pub fn live(resp: &Response) -> LiveResponse {
    let content_type = resp
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.clone());
    let snapshot = match &resp.status {
        ResponseStatus::Http { code, .. } => ResponseSnapshot::Rest {
            status: *code,
            headers: resp.headers.clone(),
            body: resp.body.clone(),
        },
        ResponseStatus::Grpc { code, .. } => ResponseSnapshot::Grpc {
            code: u8::try_from(*code).unwrap_or(2), // UNKNOWN
            message: resp.body.clone(),
            metadata: resp.headers.clone(),
            trailers: resp.trailers.clone(),
        },
    };
    LiveResponse {
        snapshot,
        raw: resp.raw.to_vec(),
        content_type,
    }
}

/// What the Save Response menu needs each frame: the status and the
/// content-type, without copying a body of up to 5 MB.
pub fn menu_live(resp: &Response) -> LiveResponse {
    let empty = Response {
        headers: resp
            .headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            .cloned()
            .collect(),
        status: resp.status.clone(),
        trailers: Vec::new(),
        body: String::new(),
        raw: Default::default(),
        size_bytes: 0,
        truncated: false,
        timing: Default::default(),
    };
    live(&empty)
}

/// The request pane's content for an example: `base` (the saved request, or
/// a blank one) with the snapshot's fields. It gets a fresh id so autosave
/// never mistakes it for the request.
pub fn request_from(snap: &RequestSnapshot, base: &Request, name: &str) -> Request {
    let mut req = base.clone();
    req.id = RequestId::new();
    req.name = name.to_string();
    let rows = |pairs: &[(String, String)]| pairs.iter().map(|(k, v)| KeyValue::new(k, v)).collect();
    match (snap, &mut req.kind) {
        (
            RequestSnapshot::Rest {
                method,
                url,
                headers,
                body,
            },
            RequestKind::Http(h),
        ) => {
            h.method = HttpMethod::parse(method).unwrap_or(h.method);
            h.url = url.clone();
            h.sync_params_from_url();
            h.headers = rows(headers);
            // The body as it was sent, whatever kind the request has by now.
            let body = body.clone().unwrap_or_default();
            let json = h.body.kind == BodyKind::Json || serde_json::from_str::<serde::de::IgnoredAny>(&body).is_ok();
            h.body = match (body.is_empty(), json) {
                (true, _) => Body::default(),
                (false, true) => Body {
                    kind: BodyKind::Json,
                    json: body,
                    ..Default::default()
                },
                (false, false) => Body {
                    kind: BodyKind::Raw,
                    raw: body,
                    ..Default::default()
                },
            };
        }
        (
            RequestSnapshot::Grpc {
                service,
                method,
                message,
                metadata,
            },
            RequestKind::Grpc(g),
        ) => {
            g.service = service.clone();
            g.method = method.clone();
            g.message = message.clone();
            g.metadata = rows(metadata);
        }
        // The request changed protocol meanwhile: keep it as it is.
        _ => {}
    }
    req
}

/// A request's examples, read from disk the first time they are needed.
pub fn examples_of(state: &mut AppState, request: RequestId) -> &[Example] {
    if !state.examples.contains_key(&request) {
        let file = request_file(&state.workspace.path, request);
        let (list, problems) = store::list_readable(&file).unwrap_or_else(|e| (Vec::new(), vec![e]));
        state.examples.insert(request, list);
        state.toast_unreadable(&problems.iter().map(ToString::to_string).collect::<Vec<_>>());
    }
    &state.examples[&request]
}

fn reload(state: &mut AppState, request: RequestId) {
    state.examples.remove(&request);
    examples_of(state, request);
}

/// Response panel › Save Response › Save as example: write it, select its
/// "e.g." row and open it in a tab.
pub fn save_as_example(state: &mut AppState, tab_id: TabId) -> Result<(), String> {
    let tab = state.tabs.iter().find(|t| t.id == tab_id).ok_or("The tab is closed.")?;
    // An example's tab has an id no request has: its examples would be orphans.
    if tab.example.is_some() {
        return Err("This is an example already. Open its request to save another.".into());
    }
    let crate::state::RunState::Done(resp) = &tab.view.run else {
        return Err("Send the request first.".into());
    };
    // The file is shared through Git: without the secrets the answer echoes or sets.
    let mut kept = resp.clone();
    funnel_domain::masking::mask_response(&mut kept, &state.envs.scope());
    let live = live(&kept);
    if !live.can_save_as_example() {
        return Err("Binary response. Use Save response to file.".into());
    }
    let sent = tab.view.sent.as_ref().unwrap_or(&tab.draft);
    let snap = snapshot(sent).ok_or("WebSocket messages can't be saved as an example.")?;
    let (request, collection) = (tab.request_id, tab.collection);
    let file = request_file(&state.workspace.path, request);
    let ex = store::save_as_example(&file, snap, live.snapshot).map_err(|e| e.to_string())?;
    reload(state, request);
    open_example(state, collection, request, &ex.id);
    Ok(())
}

/// Opens (or switches to) the example's tab.
pub fn open_example(state: &mut AppState, collection: CollectionId, request: RequestId, id: &str) {
    state.section = crate::state::Section::Collections;
    state.tree.selected_example = Some((request, id.to_string()));
    if let Some(i) = state.tabs.iter().position(|t| {
        t.example
            .as_ref()
            .is_some_and(|e| e.request == request && e.view.example.id == id)
    }) {
        state.active = Some(i);
        return;
    }
    let Some(ex) = examples_of(state, request).iter().find(|e| e.id == id).cloned() else {
        return;
    };
    let Some(base) = state
        .collection(collection)
        .and_then(|c| c.find_request(request))
        .cloned()
    else {
        return;
    };
    let draft = request_from(&ex.request, &base, &ex.name);
    let tab_id = state.next_tab_id();
    let mut tab = Tab::new(tab_id, collection, draft, false);
    tab.example = Some(Box::new(ExampleTab {
        request,
        request_name: base.name.clone(),
        view: ExampleView::new(ex),
    }));
    state.tabs.push(tab);
    state.active = Some(state.tabs.len() - 1);
}

/// Deletes an example and closes its tab; returns it for Undo.
pub fn delete_example(state: &mut AppState, request: RequestId, id: &str) -> Result<Example, String> {
    let ex = store::delete(&request_file(&state.workspace.path, request), id).map_err(|e| e.to_string())?;
    state.tabs.retain(|t| {
        !t.example
            .as_ref()
            .is_some_and(|e| e.request == request && e.view.example.id == id)
    });
    state.active = (!state.tabs.is_empty()).then(|| state.active.unwrap_or(0).min(state.tabs.len() - 1));
    if state
        .tree
        .selected_example
        .as_ref()
        .is_some_and(|(r, i)| *r == request && i == id)
    {
        state.tree.selected_example = None;
    }
    reload(state, request);
    Ok(ex)
}

/// Undo of a delete: the same file comes back.
pub fn restore_example(state: &mut AppState, request: RequestId, ex: &Example) -> Result<(), String> {
    store::write(&request_file(&state.workspace.path, request), ex).map_err(|e| e.to_string())?;
    reload(state, request);
    Ok(())
}

pub fn rename_example(state: &mut AppState, request: RequestId, id: &str, name: &str) -> Result<(), String> {
    let ex = store::rename(&request_file(&state.workspace.path, request), id, name).map_err(|e| e.to_string())?;
    for t in state.tabs.iter_mut() {
        if let Some(e) = t
            .example
            .as_mut()
            .filter(|e| e.request == request && e.view.example.id == id)
        {
            e.view.example.name = ex.name.clone();
            t.draft.name = ex.name.clone();
            t.saved.name = ex.name.clone();
        }
    }
    reload(state, request);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::RunState;
    use funnel_domain::{Collection, EnvironmentSet, HttpRequest, Settings, Timing};

    fn state_with(req: Request, workspace: &Path) -> (AppState, CollectionId) {
        let mut c = Collection::new("Shop");
        let cid = c.id;
        c.nodes.push(funnel_domain::Node::Request(req));
        let mut state = AppState::new(
            vec![c],
            EnvironmentSet::default(),
            Settings::default(),
            "me@host".into(),
        );
        state.workspace.path = workspace.to_path_buf();
        (state, cid)
    }

    fn login() -> Request {
        let mut h = HttpRequest {
            method: HttpMethod::Post,
            url: "{{api}}/v2/sessions".into(),
            ..Default::default()
        };
        h.headers.push(KeyValue::new("Authorization", "Bearer {{token}}"));
        h.body.kind = BodyKind::Json;
        h.body.json = r#"{"email":"{{email}}"}"#.into();
        Request::new("Create session", RequestKind::Http(h))
    }

    fn response(code: u16, body: &str) -> Response {
        Response {
            status: ResponseStatus::Http {
                code,
                reason: "Created".into(),
            },
            headers: vec![("content-type".into(), "application/json".into())],
            trailers: Vec::new(),
            body: body.into(),
            raw: body.as_bytes().to_vec().into(),
            size_bytes: body.len(),
            truncated: false,
            timing: Timing::default(),
        }
    }

    #[test]
    fn variables_stay_unresolved_and_binary_bodies_are_kept_out() {
        let Some(RequestSnapshot::Rest { url, headers, body, .. }) = snapshot(&login()) else {
            panic!("a REST snapshot");
        };
        assert_eq!(url, "{{api}}/v2/sessions");
        assert_eq!(headers, vec![("Authorization".into(), "Bearer {{token}}".into())]);
        assert_eq!(body.as_deref(), Some(r#"{"email":"{{email}}"}"#));
        let mut png = response(200, "PNG…");
        png.headers = vec![("Content-Type".into(), "image/png".into())];
        assert!(!live(&png).can_save_as_example());
        png.raw = b"\x89PNG\xff".to_vec().into();
        assert_eq!(
            funnel_save_response::export::file_bytes(&live(&png)),
            b"\x89PNG\xff",
            "saved as received"
        );
        assert!(live(&response(201, "{}")).can_save_as_example());
        let mut latin = response(200, "café");
        latin.headers = vec![("Content-Type".into(), "text/plain; charset=iso-8859-1".into())];
        latin.raw = b"caf\xe9".to_vec().into();
        assert!(live(&latin).can_save_as_example(), "text in the charset it names");
        latin.headers = vec![("Content-Type".into(), "text/plain".into())];
        assert!(!live(&latin).can_save_as_example(), "not UTF-8 and no charset named");
    }

    /// Send → Save as example → YAML on disk → tab open; the request in the
    /// collection does not change.
    #[test]
    fn saving_an_example_opens_it_and_leaves_the_request_alone() {
        let dir = tempfile::tempdir().unwrap();
        let req = login();
        let rid = req.id;
        let (mut state, cid) = state_with(req.clone(), dir.path());
        let tab_id = state.next_tab_id();
        let mut tab = Tab::new(tab_id, cid, req.clone(), false);
        tab.view.run = RunState::Done(response(201, r#"{"token":"abc"}"#));
        state.tabs.push(tab);

        save_as_example(&mut state, tab_id).unwrap();
        let folder = store::examples_dir(&request_file(dir.path(), rid));
        let file = folder.join("201-created.yaml");
        let before = std::fs::read_to_string(&file).unwrap();
        assert!(before.contains("Bearer {{token}}") && before.contains("status: 201"));
        assert_eq!(examples_of(&mut state, rid).len(), 1);
        assert_eq!(state.tree.selected_example, Some((rid, "201-created".into())));

        let ex_tab = state.active_tab().unwrap().id;
        let t = state.tab_mut(ex_tab).unwrap();
        assert!(
            t.example.is_some() && t.draft.id != rid,
            "the example tab has its own draft"
        );
        assert_eq!(
            snapshot(&t.draft),
            Some(t.example.as_ref().unwrap().view.example.request.clone())
        );
        // Opened again after the request's body became a form: still its own.
        let example = t.example.as_ref().unwrap().view.example.clone();
        let mut now = req.clone();
        if let RequestKind::Http(h) = &mut now.kind {
            h.body.kind = BodyKind::Form;
            h.body.form = vec![KeyValue::new("new", "form")];
        }
        let shown = request_from(&example.request, &now, "e");
        assert_eq!(snapshot(&shown), Some(example.request));
        let kept = state.collection(cid).unwrap().find_request(rid).unwrap();
        assert_eq!(kept, &req, "the request itself is unchanged");
        assert!(std::fs::read_dir(dir.path().join("collections")).unwrap().all(|e| e
            .unwrap()
            .path()
            .extension()
            .is_none_or(|x| x != "yaml")));
    }

    #[test]
    fn an_example_has_the_request_that_was_sent_not_a_later_edit() {
        let dir = tempfile::tempdir().unwrap();
        let sent = login();
        let (mut state, cid) = state_with(sent.clone(), dir.path());
        let tab_id = state.next_tab_id();
        let mut tab = Tab::new(tab_id, cid, sent.clone(), false);
        tab.view.run = RunState::Done(response(201, "{}"));
        tab.view.sent = Some(sent.clone());
        if let RequestKind::Http(h) = &mut tab.draft.kind {
            h.body.json = "edited after Send".into();
        }
        state.tabs.push(tab);
        save_as_example(&mut state, tab_id).unwrap();
        let saved = examples_of(&mut state, sent.id)[0].request.clone();
        assert_eq!(Some(saved), snapshot(&sent));
    }

    #[test]
    fn delete_then_undo_and_rename() {
        let dir = tempfile::tempdir().unwrap();
        let req = login();
        let rid = req.id;
        let (mut state, cid) = state_with(req.clone(), dir.path());
        let tab_id = state.next_tab_id();
        let mut tab = Tab::new(tab_id, cid, req, false);
        tab.view.run = RunState::Done(response(201, "{}"));
        state.tabs.push(tab);
        save_as_example(&mut state, tab_id).unwrap();

        rename_example(&mut state, rid, "201-created", "Session created").unwrap();
        assert_eq!(examples_of(&mut state, rid)[0].name, "Session created");
        let gone = delete_example(&mut state, rid, "201-created").unwrap();
        assert!(examples_of(&mut state, rid).is_empty());
        assert!(state.tabs.iter().all(|t| t.example.is_none()), "its tab closes");
        restore_example(&mut state, rid, &gone).unwrap();
        assert_eq!(examples_of(&mut state, rid)[0].name, "Session created");
    }
}
