//! Sidebar: search + one "+ New" at the top; content per rail section.

use super::menu;
use super::tree_dnd::{self, DragItem, DropRow};
use super::tree_menu::{self, Target};
use crate::actions::Action;
use crate::state::EnvView;
use crate::state::{AppState, HistoryFilter, Section, SettingsPage};
use crate::ui::kit::icons::{self, Icon};
use crate::ui::kit::{caption, dashed_rect, elided, input, primary_button, small_link};
use crate::ui::theme::{badge_color, c, font, shortcut, stroke};
use chrono::{Datelike, Local};
use egui::{pos2, vec2, Align2, Frame, Margin, Rect, RichText, ScrollArea, Sense, Ui};
use funnel_domain::response::format_ms;
use funnel_domain::{Collection, Node, NodeKey, Protocol};

const ROW_H: f32 = 26.0;
/// The sidebar's width until it is dragged, and its limits.
pub const SIDEBAR_W: f32 = 264.0;
const SIDEBAR_RANGE: std::ops::RangeInclusive<f32> = 200.0..=480.0;

pub fn show(ctx: &egui::Context, state: &mut AppState, out: &mut Vec<Action>) {
    let id = egui::Id::new("sidebar");
    let resizable = !matches!(state.section, Section::Settings | Section::Tools);
    let panel = if resizable {
        let handle = ctx.read_response(id.with("__resize"));
        // Double-click on the edge: back to the default width.
        let reset = handle.as_ref().is_some_and(|r| r.hovered())
            && ctx.input(|i| i.pointer.button_double_clicked(egui::PointerButton::Primary));
        // egui takes the width as the pointer's distance from the panel's left
        // edge, either side: dragged past it (the pointer can leave the window
        // while it drags), the panel would jump to its widest. There it's the narrowest.
        let left = ctx.data(|d| d.get_temp::<f32>(id.with("left")));
        let past_left = handle.as_ref().is_some_and(|r| r.dragged())
            && ctx.pointer_latest_pos().zip(left).is_some_and(|(p, l)| p.x < l);
        let panel = egui::SidePanel::left(id).width_range(SIDEBAR_RANGE).resizable(true);
        if reset {
            out.push(Action::SetSidebarWidth(None));
            // The second click's release also ends a "drag": not a new width.
            ctx.data_mut(|d| d.remove_temp::<f32>(id.with("dragging")));
            panel.exact_width(SIDEBAR_W)
        } else if past_left {
            panel.exact_width(*SIDEBAR_RANGE.start())
        } else {
            // egui doesn't hold a default width to the range: a hand-edited settings.json could.
            let width = state.settings.sidebar_width.unwrap_or(SIDEBAR_W);
            panel.default_width(width.clamp(*SIDEBAR_RANGE.start(), *SIDEBAR_RANGE.end()))
        }
    } else {
        // Its own id, so the width dragged on the other pages is kept.
        egui::SidePanel::left("sidebar_settings")
            .exact_width(220.0)
            .resizable(false)
    };
    let shown = panel.frame(Frame::new().fill(c::PANEL)).show(ctx, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        match state.section {
            Section::Collections => collections(ui, state, out),
            Section::History => history(ui, state, out),
            Section::Env => environments(ui, state, out),
            Section::Settings => settings(ui, state, out),
            Section::Tools => tools(ui, state, out),
            Section::Tests => super::tests_sidebar::show(ui, state, out),
            Section::Git => super::git_sidebar::show(ui, state, out),
        }
    });
    if resizable {
        ctx.data_mut(|d| d.insert_temp(id.with("left"), shown.response.rect.left()));
        // Saved once, when a drag of the edge ends (not when the window shrinks).
        // Only a drag that changed the width: pressing the edge counts as a
        // drag too, and would save the default right after a double-click
        // reset it to "follow the default".
        let dragging = ctx.read_response(id.with("__resize")).is_some_and(|r| r.dragged());
        let was = id.with("dragging");
        let width = shown.response.rect.width().round();
        if dragging {
            if ctx.data(|d| d.get_temp::<f32>(was)).is_none() {
                ctx.data_mut(|d| d.insert_temp(was, width));
            }
        } else if let Some(start) = ctx.data_mut(|d| d.remove_temp::<f32>(was)) {
            if (width - start).abs() >= 1.0 {
                out.push(Action::SetSidebarWidth(Some(width)));
            }
        }
    }
}

/// Search box + "+ New" with the grouped New menu (screen 09).
fn header(ui: &mut Ui, search: &mut String, hint: &str, out: &mut Vec<Action>) {
    Frame::new().inner_margin(Margin::symmetric(10, 10)).show(ui, |ui| {
        let w = ui.available_width();
        ui.allocate_ui_with_layout(vec2(w, 30.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let resp = primary_button(ui, "+ New");
            let popup = ui.make_persistent_id("new_menu");
            if resp.clicked() {
                ui.memory_mut(|m| m.toggle_popup(popup));
            }
            egui::popup_below_widget(ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                new_menu(ui, out);
            });
            let w = ui.available_width();
            crate::ui::kit::search_input(ui, search, w, hint);
        });
    });
}

fn new_menu(ui: &mut Ui, out: &mut Vec<Action>) {
    ui.set_width(320.0);
    ui.spacing_mut().item_spacing.y = 0.0;
    let row = |ui: &mut Ui, badge: &str, title: &str, desc: &str, keys: &str, enabled: bool| -> bool {
        let (rect, resp) =
            ui.allocate_exact_size(vec2(320.0, 44.0), if enabled { Sense::click() } else { Sense::hover() });
        if enabled && resp.hovered() {
            ui.painter().rect_filled(rect, 3, c::INPUT);
            ui.painter()
                .rect_filled(Rect::from_min_size(rect.min, vec2(2.0, rect.height())), 0, c::ACCENT);
        }
        let alpha = if enabled { c::TEXT } else { c::DIM };
        ui.painter().text(
            rect.min + vec2(12.0, 14.0),
            Align2::LEFT_CENTER,
            badge,
            font::mono_strong(font::CAPTION),
            if enabled { badge_color(badge) } else { c::DIM },
        );
        ui.painter().text(
            rect.min + vec2(60.0, 14.0),
            Align2::LEFT_CENTER,
            title,
            font::sans(font::BODY),
            alpha,
        );
        ui.painter().text(
            rect.min + vec2(60.0, 30.0),
            Align2::LEFT_CENTER,
            desc,
            font::sans(11.0),
            c::DIM,
        );
        if !keys.is_empty() {
            ui.painter().text(
                rect.right_top() + vec2(-10.0, 14.0),
                Align2::RIGHT_CENTER,
                keys,
                font::sans(10.5),
                c::DIM,
            );
        }
        resp.clicked()
    };
    let group = |ui: &mut Ui, title: &str| {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            caption(ui, title);
        });
        ui.add_space(4.0);
    };
    group(ui, "Request");
    if row(
        ui,
        "REST",
        "HTTP request",
        "GET, POST, PUT, DELETE…",
        &shortcut("N"),
        true,
    ) {
        out.push(Action::NewHttp);
    }
    if row(
        ui,
        "gRPC",
        "gRPC request",
        "From a running server or a .proto file",
        "",
        true,
    ) {
        out.push(Action::NewGrpc);
    }
    if row(ui, "WS", "WebSocket connection", "Send & watch live messages", "", true) {
        out.push(Action::NewWebSocket);
    }
    ui.separator();
    group(ui, "Organize");
    // The flow-map scenario comes later; a Test already chains requests.
    row(
        ui,
        "SCN",
        "Scenario",
        "Flow map · later — use Test to chain requests",
        "",
        false,
    );
    if row(ui, "▪", "Folder", "Group requests in a collection", "", true) {
        out.push(Action::NewFolder);
    }
    ui.separator();
    group(ui, "Other");
    if row(ui, "ENV", "Environment", "A set of variables, e.g. Staging", "", true) {
        out.push(Action::NewEnvironment);
    }
    if row(ui, "COL", "Collection", "A separate YAML file of requests", "", true) {
        out.push(Action::NewCollection);
    }
    if row(
        ui,
        "TEST",
        "Test",
        "Run requests in order and check responses",
        "",
        true,
    ) {
        out.push(Action::NewTestSuite);
    }
    ui.separator();
    let (rect, resp) = ui.allocate_exact_size(vec2(320.0, 32.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 3, c::INPUT);
    }
    ui.painter().text(
        rect.left_center() + vec2(12.0, 0.0),
        Align2::LEFT_CENTER,
        "Import…",
        font::sans(font::BODY),
        c::TEXT,
    );
    ui.painter().text(
        rect.left_center() + vec2(70.0, 0.0),
        Align2::LEFT_CENTER,
        ".proto · server · cURL · JSON · .env",
        font::sans(11.0),
        c::DIM,
    );
    ui.painter().text(
        rect.right_center() - vec2(10.0, 0.0),
        Align2::RIGHT_CENTER,
        shortcut("I"),
        font::sans(10.5),
        c::DIM,
    );
    if resp.clicked() {
        out.push(Action::OpenImport(Vec::new()));
    }
}

fn footer(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let rect = ui.max_rect();
    let footer = Rect::from_min_max(pos2(rect.min.x, rect.max.y - 36.0), rect.max);
    ui.painter().hline(footer.x_range(), footer.min.y, stroke(1.0, c::LINE));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(footer.shrink2(vec2(12.0, 0.0))));
    child.horizontal_centered(add);
}

// ------------------------------------------------------------ collections

fn collections(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    let mut search = std::mem::take(&mut state.tree.search);
    header(ui, &mut search, "Search…", out);
    state.tree.search = search;
    let query = state.tree.search.trim().to_lowercase();

    let rect = ui.available_rect_before_wrap();
    let list = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.max.y - 36.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(list));
    ScrollArea::vertical()
        .id_salt("tree")
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if state.collections.is_empty() {
                ui.add_space(110.0);
                ui.vertical_centered(|ui| {
                    icons::tile(ui, Icon::Collections, 44.0);
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new("No collections yet")
                            .font(font::strong(12.5))
                            .color(c::TEXT),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Requests you save will appear here,\ngrouped by collection.")
                            .font(font::sans(12.0))
                            .color(c::MUTED),
                    );
                });
                background_menu(ui, out);
                return;
            }
            let single = state.collections.len() == 1;
            let cx = menu_cx(state);
            for ci in 0..state.collections.len() {
                let col = state.collections[ci].clone();
                // Folded like a folder (same remembered set); a search shows matches anyway.
                let key = col.id.to_string();
                let collapsed = query.is_empty() && state.tree.collapsed.contains(&key);
                if collection_header(ui, &col, single, collapsed, &cx, out) {
                    state.set_folder_collapsed(key, !collapsed);
                }
                if !collapsed {
                    let open: Vec<(funnel_domain::RequestId, bool)> =
                        state.tabs.iter().map(|t| (t.request_id, t.is_dirty())).collect();
                    // With the pointer in the collection but in no open folder,
                    // the guide runs down from the collection's arrow.
                    let (x, top) = (ui.cursor().min.x + 16.0, ui.cursor().min.y);
                    let inner = nodes(ui, state, &col, &col.nodes, 0, &query, &open, &cx, out);
                    let block = Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=ui.cursor().min.y);
                    if !inner && ui.rect_contains_pointer(block) {
                        guide(ui, x, top + 2.0, block.max.y - 2.0);
                    }
                }
                ui.add_space(if collapsed { 2.0 } else { 8.0 });
            }
            tree_dnd::overlay(ui, list);
            background_menu(ui, out);
        });

    footer(ui, |ui| {
        if small_link(ui, "Import…", c::TEXT).clicked() {
            out.push(Action::OpenImport(Vec::new()));
        }
        ui.label(
            RichText::new(".proto · server · cURL · JSON")
                .font(font::sans(11.5))
                .color(c::DIM),
        );
    });
}

/// Returns true when clicked (fold or open the collection).
fn collection_header(
    ui: &mut Ui,
    col: &Collection,
    single: bool,
    collapsed: bool,
    cx: &tree_menu::MenuCx,
    out: &mut Vec<Action>,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    if resp.hovered() || resp.context_menu_opened() {
        ui.painter().rect_filled(rect, 0, c::INPUT.gamma_multiply(0.5));
    }
    chevron(ui, pos2(rect.min.x + 16.0, rect.center().y), collapsed);
    let text = if single {
        format!("COLLECTIONS · {}", col.name.to_uppercase())
    } else {
        col.name.to_uppercase()
    };
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &text,
        0.0,
        egui::TextFormat {
            font_id: font::strong(font::CAPTION),
            color: c::DIM,
            extra_letter_spacing: 0.8,
            ..Default::default()
        },
    );
    let galley = ui.fonts(|f| f.layout_job(job));
    ui.painter().galley(
        pos2(rect.min.x + 28.0, rect.center().y - galley.size().y / 2.0),
        galley,
        c::DIM,
    );
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.context_menu(|ui| tree_menu::show(ui, Target::Collection(col.id), cx, out));
    tree_menu::more_button(ui, rect, Target::Collection(col.id), cx, out);
    out.extend(tree_dnd::target(ui, rect, 0.0, col.id, DropRow::Collection));
    resp.clicked()
}

/// The tree guide line down an open folder or collection the pointer is in.
fn guide(ui: &Ui, x: f32, top: f32, bottom: f32) {
    if bottom > top {
        ui.painter()
            .vline(x.round() + 0.5, top..=bottom, stroke(1.0, c::LINE_STRONG));
    }
}

/// The tree's fold arrow: › closed, ⌄ open, drawn as lines so it stays crisp and readable.
pub(crate) fn chevron(ui: &Ui, center: egui::Pos2, collapsed: bool) {
    let (a, b) = (4.0, 2.2);
    let points = if collapsed {
        vec![center + vec2(-b, -a), center + vec2(b, 0.0), center + vec2(-b, a)]
    } else {
        vec![center + vec2(-a, -b), center + vec2(0.0, b), center + vec2(a, -b)]
    };
    ui.painter().add(egui::Shape::line(points, stroke(1.5, c::MUTED)));
}

/// Test suites and move destinations for the tree's menus.
fn menu_cx(state: &AppState) -> tree_menu::MenuCx {
    fn walk(
        nodes: &[Node],
        collection: funnel_domain::CollectionId,
        chain: &mut Vec<funnel_domain::FolderId>,
        out: &mut Vec<tree_menu::Place>,
        server: &mut Vec<funnel_domain::FolderId>,
    ) {
        for n in nodes {
            if let Node::Folder(f) = n {
                if from_server(&f.children) {
                    server.push(f.id);
                }
                chain.push(f.id);
                out.push(tree_menu::Place {
                    collection,
                    folder: Some(f.id),
                    label: f.name.clone(),
                    depth: chain.len(),
                    chain: chain.clone(),
                });
                walk(&f.children, collection, chain, out, server);
                chain.pop();
            }
        }
    }
    fn from_server(nodes: &[Node]) -> bool {
        nodes.iter().any(|n| match n {
            Node::Folder(f) => from_server(&f.children),
            Node::Request(r) => matches!(&r.kind, funnel_domain::RequestKind::Grpc(g) if g.server_schema().is_some()),
        })
    }
    let mut places = Vec::new();
    let mut server_folders = Vec::new();
    for c in &state.collections {
        places.push(tree_menu::Place {
            collection: c.id,
            folder: None,
            label: c.name.clone(),
            depth: 0,
            chain: Vec::new(),
        });
        walk(&c.nodes, c.id, &mut Vec::new(), &mut places, &mut server_folders);
    }
    tree_menu::MenuCx {
        suites: state.tests.suites.iter().map(|s| (s.id, s.name.clone())).collect(),
        places,
        websockets: state
            .collections
            .iter()
            .flat_map(|c| c.requests())
            .filter(|r| r.protocol() == Protocol::WebSocket)
            .map(|r| r.id)
            .collect(),
        server_folders,
    }
}

/// Right-click on the empty space below the tree.
fn background_menu(ui: &mut Ui, out: &mut Vec<Action>) {
    let size = vec2(ui.available_width(), ui.available_height().max(48.0));
    let resp = ui.allocate_response(size, Sense::click());
    resp.context_menu(|ui| tree_menu::show(ui, Target::Background, &tree_menu::MenuCx::default(), out));
}

fn matches(node: &Node, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    match node {
        Node::Request(r) => r.name.to_lowercase().contains(query),
        Node::Folder(f) => f.name.to_lowercase().contains(query) || f.children.iter().any(|n| matches(n, query)),
    }
}

/// Returns true when it drew the indent guide of a hovered open folder.
#[allow(clippy::too_many_arguments)]
fn nodes(
    ui: &mut Ui,
    state: &mut AppState,
    col: &Collection,
    list: &[Node],
    depth: usize,
    query: &str,
    open: &[(funnel_domain::RequestId, bool)],
    cx: &tree_menu::MenuCx,
    out: &mut Vec<Action>,
) -> bool {
    let mut guided = false;
    for node in list.iter().filter(|n| matches(n, query)) {
        // 8 px in from the collection's arrow, then 16 px a level.
        let indent = 20.0 + depth as f32 * 16.0;
        match node {
            Node::Folder(f) => {
                let key = f.id.to_string();
                let collapsed = query.is_empty() && state.tree.collapsed.contains(&key);
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click_and_drag());
                tree_dnd::source(ui, &resp, || DragItem {
                    collection: col.id,
                    key: NodeKey::Folder(f.id),
                    badge: "▪".into(),
                    label: f.name.clone(),
                });
                // Stays lit while its menu is open, so it's clear what the menu acts on.
                if resp.hovered() || resp.context_menu_opened() {
                    ui.painter().rect_filled(rect, 0, c::INPUT.gamma_multiply(0.5));
                }
                chevron(ui, pos2(rect.min.x + indent + 4.0, rect.center().y), collapsed);
                let family_w = if f.family().is_some() { 44.0 } else { 0.0 };
                let name_max = rect.max.x - 34.0 - family_w - (rect.min.x + indent + 16.0);
                let name = elided(ui, &f.name, font::sans(font::BODY), c::TEXT, name_max);
                let (name_w, cut) = (name.size().x, name.elided);
                ui.painter().galley(
                    pos2(rect.min.x + indent + 16.0, rect.center().y - name.size().y / 2.0),
                    name,
                    c::TEXT,
                );
                let resp = if cut { resp.on_hover_text(&f.name) } else { resp };
                if let Some(family) = f.family() {
                    ui.painter().text(
                        pos2(rect.min.x + indent + 22.0 + name_w, rect.center().y),
                        Align2::LEFT_CENTER,
                        family.family_label(),
                        font::sans(10.5),
                        c::DIM,
                    );
                }
                if resp.clicked() {
                    state.set_folder_collapsed(key, !collapsed);
                }
                let target = Target::Folder(col.id, f.id);
                resp.context_menu(|ui| tree_menu::show(ui, target, cx, out));
                tree_menu::more_button(ui, rect, target, cx, out);
                tree_dnd::dim_if_dragged(ui, rect, NodeKey::Folder(f.id));
                out.extend(tree_dnd::target(ui, rect, indent, col.id, DropRow::Folder(f.id)));
                if !collapsed && !f.children.is_empty() {
                    let inner = nodes(ui, state, col, &f.children, depth + 1, query, open, cx, out);
                    // Indent guide: a line down the open folder the pointer is in
                    // (only the innermost one, as in VS Code).
                    let block = Rect::from_x_y_ranges(rect.x_range(), rect.min.y..=ui.cursor().top());
                    if !inner && ui.rect_contains_pointer(block) {
                        guide(ui, rect.min.x + indent + 4.0, rect.max.y + 2.0, block.max.y - 2.0);
                        #[cfg(feature = "screenshot")]
                        ui.data_mut(|d| d.insert_temp(egui::Id::new("tree_guide"), f.name.clone()));
                        guided = true;
                    }
                    guided |= inner;
                }
            }
            Node::Request(r) => {
                let selected = state.tree.selected == Some(r.id);
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click_and_drag());
                tree_dnd::source(ui, &resp, || DragItem {
                    collection: col.id,
                    key: NodeKey::Request(r.id),
                    badge: r.badge().to_string(),
                    label: r.name.clone(),
                });
                if selected {
                    ui.painter().rect_filled(rect, 0, c::INPUT);
                    ui.painter()
                        .rect_filled(Rect::from_min_size(rect.min, vec2(2.0, rect.height())), 0, c::ACCENT);
                } else if resp.hovered() || resp.context_menu_opened() {
                    ui.painter().rect_filled(rect, 0, c::INPUT.gamma_multiply(0.5));
                }
                let badge = r.badge();
                ui.painter().text(
                    pos2(rect.min.x + indent + 16.0, rect.center().y),
                    Align2::LEFT_CENTER,
                    badge,
                    font::mono_strong(font::CAPTION),
                    badge_color(badge),
                );
                let name_x = rect.min.x + indent + 56.0;
                let name = elided(
                    ui,
                    &r.name,
                    font::sans(font::BODY),
                    if selected { c::TEXT } else { c::SOFT },
                    rect.max.x - 34.0 - name_x,
                );
                let cut = name.elided;
                ui.painter()
                    .galley(pos2(name_x, rect.center().y - name.size().y / 2.0), name, c::TEXT);
                let resp = if cut { resp.on_hover_text(&r.name) } else { resp };
                // The unsaved dot gives way to the ⋯ button while hovered.
                if !ui.rect_contains_pointer(rect) && open.iter().any(|(id, dirty)| *id == r.id && *dirty) {
                    ui.painter()
                        .circle_filled(pos2(rect.max.x - 16.0, rect.center().y), 3.0, c::ACCENT);
                }
                let (cid, rid) = (col.id, r.id);
                if resp.double_clicked() {
                    out.push(Action::OpenRequest {
                        collection: cid,
                        request: rid,
                        preview: false,
                    });
                } else if resp.clicked() {
                    out.push(Action::OpenRequest {
                        collection: cid,
                        request: rid,
                        preview: true,
                    });
                }
                let target = Target::Request(cid, rid);
                resp.context_menu(|ui| tree_menu::show(ui, target, cx, out));
                tree_menu::more_button(ui, rect, target, cx, out);
                tree_dnd::dim_if_dragged(ui, rect, NodeKey::Request(rid));
                out.extend(tree_dnd::target(
                    ui,
                    rect,
                    indent,
                    cid,
                    DropRow::Request(NodeKey::Request(rid)),
                ));
                if query.is_empty() {
                    example_rows(ui, state, cid, rid, indent, out);
                }
            }
        }
    }
    guided
}

/// Saved examples under their request: "e.g." rows (06.9 / 06.11).
fn example_rows(
    ui: &mut Ui,
    state: &mut AppState,
    collection: funnel_domain::CollectionId,
    request: funnel_domain::RequestId,
    indent: f32,
    out: &mut Vec<Action>,
) {
    let rows: Vec<(String, String)> = crate::examples::examples_of(state, request)
        .iter()
        .map(|e| (e.id.clone(), e.name.clone()))
        .collect();
    for (id, name) in rows {
        let selected = state
            .tree
            .selected_example
            .as_ref()
            .is_some_and(|(r, i)| *r == request && *i == id);
        // The request's text starts at indent + 16; its examples one step in.
        let resp = funnel_save_response::ui::example_row(ui, &name, selected, indent + 32.0);
        if resp.double_clicked() {
            out.push(Action::AskRename(crate::state::RenameTarget::Example {
                request,
                id: id.clone(),
            }));
        } else if resp.clicked() {
            out.push(Action::OpenExample {
                collection,
                request,
                id: id.clone(),
            });
        }
        resp.context_menu(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if super::menu::item(ui, "Open", "", true) {
                out.push(Action::OpenExample {
                    collection,
                    request,
                    id: id.clone(),
                });
            }
            if super::menu::item(ui, "Rename…", "F2", true) {
                out.push(Action::AskRename(crate::state::RenameTarget::Example {
                    request,
                    id: id.clone(),
                }));
            }
            if super::menu::danger_item(ui, "Delete", crate::ui::theme::delete_key()) {
                out.push(Action::DeleteExample {
                    request,
                    id: id.clone(),
                });
            }
        });
    }
}

// ------------------------------------------------------------ history

fn history(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    let mut search = std::mem::take(&mut state.history.search);
    header(ui, &mut search, "Search history…", out);
    state.history.search = search;

    let failed = state.history.entries.iter().filter(|e| !e.succeeded()).count();
    Frame::new()
        .inner_margin(Margin {
            left: 10,
            right: 10,
            top: 0,
            bottom: 8,
        })
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let failed_label = format!("Failed {failed}");
                // Red only draws the eye when something actually failed.
                let failed_color = if failed > 0 { c::ERR } else { c::SOFT };
                for (filter, label, color) in [
                    (HistoryFilter::All, "All", c::TEXT),
                    (HistoryFilter::Succeeded, "Succeeded", c::SOFT),
                    (HistoryFilter::Failed, failed_label.as_str(), failed_color),
                ] {
                    if chip(ui, label, state.history.filter == filter, color) {
                        state.history.filter = filter;
                    }
                }
                let proto_label = match state.history.protocol {
                    None => "Protocol ▾".to_string(),
                    Some(p) => format!("{} ▾", p.family_label()),
                };
                let resp = chip_response(ui, &proto_label, state.history.protocol.is_some(), c::SOFT);
                let popup = ui.make_persistent_id("proto_filter");
                if resp.clicked() {
                    ui.memory_mut(|m| m.toggle_popup(popup));
                }
                egui::popup_below_widget(ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (p, label) in [
                        (None, "Any protocol"),
                        (Some(Protocol::Http), "REST"),
                        (Some(Protocol::Grpc), "gRPC"),
                        (Some(Protocol::WebSocket), "WebSocket"),
                    ] {
                        if menu::item(ui, label, "", true) {
                            state.history.protocol = p;
                        }
                    }
                });
            });
        });

    let query = state.history.search.trim().to_lowercase();
    let filter = state.history.filter;
    let protocol = state.history.protocol;
    let entries: Vec<_> = state
        .history
        .entries
        .iter()
        .filter(|e| match filter {
            HistoryFilter::All => true,
            HistoryFilter::Succeeded => e.succeeded(),
            HistoryFilter::Failed => !e.succeeded(),
        })
        .filter(|e| protocol.is_none_or(|p| e.protocol == p))
        .filter(|e| {
            query.is_empty() || e.name.to_lowercase().contains(&query) || e.sent.target.to_lowercase().contains(&query)
        })
        .cloned()
        .collect();

    let rect = ui.available_rect_before_wrap();
    let list = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.max.y - 36.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(list));
    ScrollArea::vertical()
        .id_salt("history_list")
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if entries.is_empty() {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("Nothing here yet").font(font::sans(12.0)).color(c::MUTED));
                });
            }
            let today = Local::now().date_naive();
            let mut last_group = String::new();
            for e in &entries {
                let local = e.at.with_timezone(&Local);
                let date = local.date_naive();
                let group = if date == today {
                    "Today".to_string()
                } else if Some(date) == today.pred_opt() {
                    "Yesterday".to_string()
                } else {
                    format!("{} {}", date.day(), month(date.month()))
                };
                if group != last_group {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        caption(ui, &group);
                    });
                    ui.add_space(4.0);
                    last_group = group;
                }
                let selected = state.history.selected == Some(e.id);
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
                if selected {
                    ui.painter().rect_filled(rect, 0, c::INPUT);
                    ui.painter()
                        .rect_filled(Rect::from_min_size(rect.min, vec2(2.0, rect.height())), 0, c::ACCENT);
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, 0, c::INPUT.gamma_multiply(0.5));
                }
                let top = rect.min.y + 15.0;
                ui.painter().text(
                    pos2(rect.min.x + 12.0, top),
                    Align2::LEFT_CENTER,
                    &e.badge,
                    font::mono_strong(font::CAPTION),
                    badge_color(&e.badge),
                );
                let time = ui.painter().text(
                    pos2(rect.max.x - 12.0, top),
                    Align2::RIGHT_CENTER,
                    local.format("%H:%M").to_string(),
                    font::mono(11.0),
                    c::DIM,
                );
                let name = elided(
                    ui,
                    &e.name,
                    font::sans(font::BODY),
                    c::TEXT,
                    time.min.x - 8.0 - (rect.min.x + 56.0),
                );
                ui.painter()
                    .galley(pos2(rect.min.x + 56.0, top - name.size().y / 2.0), name, c::TEXT);
                let status_color = if e.succeeded() { c::OK } else { c::ERR };
                let status = ui
                    .painter()
                    .layout_no_wrap(e.status_short(), font::mono(11.0), status_color);
                let sw = status.size().x;
                ui.painter()
                    .galley(pos2(rect.min.x + 56.0, top + 10.0), status, status_color);
                ui.painter().text(
                    pos2(rect.min.x + 62.0 + sw, top + 17.0),
                    Align2::LEFT_CENTER,
                    format!("· {}", format_ms(e.duration_ms)),
                    font::mono(11.0),
                    c::DIM,
                );
                if resp.clicked() {
                    state.history.selected = Some(e.id);
                    state.history.banner_closed = false;
                }
                if resp.double_clicked() {
                    out.push(Action::OpenHistoryInTab(e.id));
                }
            }
        });

    let days = state.settings.history_days;
    footer(ui, |ui| {
        ui.label(
            RichText::new(format!("Kept for {days} days"))
                .font(font::sans(11.5))
                .color(c::DIM),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if small_link(ui, "Clear history", c::SOFT).clicked() {
                out.push(Action::ClearHistory);
            }
        });
    });
}

fn month(m: u32) -> &'static str {
    [
        "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
    ][(m.max(1) - 1) as usize % 12]
}

fn chip(ui: &mut Ui, label: &str, active: bool, color: egui::Color32) -> bool {
    chip_response(ui, label, active, color).clicked()
}

fn chip_response(ui: &mut Ui, label: &str, active: bool, color: egui::Color32) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(label.to_string(), font::sans(11.5), color);
    let size = galley.size() + vec2(16.0, 8.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let fill = if active { c::LINE } else { egui::Color32::TRANSPARENT };
    ui.painter()
        .rect(rect, 10, fill, stroke(1.0, c::LINE), egui::StrokeKind::Inside);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

// ------------------------------------------------------------ environments

fn environments(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    let mut search = std::mem::take(&mut state.env_view.search);
    header(ui, &mut search, "Search variables…", out);
    state.env_view.search = search;
    let viewing = crate::controller::viewed_env(state);

    // Globals: one value for every environment.
    let globals = state.envs.global_variables().count();
    let empty = state.envs.globals_to_fill().len();
    let resp = env_row(
        ui,
        viewing == EnvView::Globals,
        |p, rect| {
            crate::ui::kit::icons::paint(
                p,
                crate::ui::kit::icons::Icon::Globe,
                pos2(rect.min.x + 18.0, rect.center().y),
                c::SOFT,
            )
        },
        "Globals",
        &format!("all environments · {}", crate::ui::kit::plural(globals, "variable")),
        empty,
    );
    if resp.clicked() {
        out.push(Action::ViewEnv(EnvView::Globals));
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        caption(ui, "Environments");
    });
    ui.add_space(6.0);
    if state.envs.environments.is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            ui.label(
                RichText::new("No environments yet")
                    .font(font::sans(12.0))
                    .color(c::MUTED),
            );
        });
        ui.add_space(4.0);
    }
    let count = crate::ui::kit::plural(state.envs.env_variables().count(), "variable");
    for env in state.envs.environments.clone() {
        let active = state.envs.active == Some(env.id);
        let sub = match (active, env.protected) {
            (true, true) => format!("active · protected · {count}"),
            (true, false) => format!("active · {count}"),
            (false, true) => format!("protected · {count}"),
            (false, false) => count.clone(),
        };
        let dot = crate::ui::theme::env_dot(&env, active);
        let resp = env_row(
            ui,
            viewing == EnvView::Env(env.id),
            |p, rect| {
                p.circle_filled(pos2(rect.min.x + 18.0, rect.min.y + 16.0), 3.5, dot);
            },
            &env.name,
            &sub,
            state.envs.to_fill(env.id).len(),
        );
        // Clicking views it; only the dropdown, ⌘E or Use this environment make it active.
        if resp.clicked() {
            out.push(Action::ViewEnv(EnvView::Env(env.id)));
        }
        let id = env.id;
        let rect = resp.rect;
        resp.on_hover_text(if active {
            "Active environment"
        } else {
            "View · Use this environment makes it active"
        })
        .context_menu(|ui| menu::env_menu(ui, id, active, out));
        let btn = egui::Rect::from_center_size(rect.right_center() - vec2(16.0, 6.0), vec2(22.0, 20.0));
        menu::more_button(ui, rect, btn, false, ui.id().with(("env_more", id)), |ui| {
            menu::env_menu(ui, id, active, out)
        });
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        if small_link(ui, "+ New environment", c::SOFT).clicked() {
            out.push(Action::NewEnvironment);
        }
    });

    hint_box(ui, |ui| {
        ui.label(RichText::new("How to use").font(font::strong(11.5)).color(c::TEXT));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            ui.label(RichText::new("Write").font(font::sans(11.5)).color(c::MUTED));
            ui.label(RichText::new("{{name}}").font(font::mono(11.5)).color(c::ACCENT));
            ui.label(
                RichText::new("in a URL, header or body. The value comes from the active environment.")
                    .font(font::sans(11.5))
                    .color(c::MUTED),
            );
        });
    });
}

/// One sidebar row of the Env page: icon or dot, name, meta below and an
/// amber `N to fill` badge. The viewed one has a background and a 2 px
/// accent line on the left.
fn env_row(
    ui: &mut Ui,
    selected: bool,
    mark: impl FnOnce(&egui::Painter, Rect),
    name: &str,
    meta: &str,
    to_fill: usize,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::click());
    let p = ui.painter();
    if selected {
        p.rect_filled(rect, 0, c::INPUT);
        p.rect_filled(Rect::from_min_size(rect.min, vec2(2.0, rect.height())), 0, c::ACCENT);
    } else if resp.hovered() {
        p.rect_filled(rect, 0, c::INPUT.gamma_multiply(0.5));
    }
    mark(p, rect);
    let x = rect.min.x + 34.0;
    let mut name_right = rect.max.x - 12.0;
    if to_fill > 0 {
        name_right =
            p.text(
                pos2(rect.max.x - 12.0, rect.min.y + 17.0),
                Align2::RIGHT_CENTER,
                format!("{to_fill} to fill"),
                font::sans(11.5),
                c::ACCENT,
            )
            .min
            .x - 8.0;
    }
    let name = elided(ui, name, font::sans(font::BODY + 0.5), c::TEXT, name_right - x);
    p.galley(pos2(x, rect.min.y + 17.0 - name.size().y / 2.0), name, c::TEXT);
    let meta = elided(ui, meta, font::sans(11.5), c::MUTED, rect.max.x - 12.0 - x);
    p.galley(pos2(x, rect.min.y + 35.0 - meta.size().y / 2.0), meta, c::MUTED);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Dashed hint box pinned to the bottom of the sidebar, sized to its content.
/// Returns the top of the box, so a list above can stop there.
pub(super) fn hint_box(ui: &mut Ui, add: impl Fn(&mut Ui)) -> f32 {
    let rect = ui.max_rect();
    let inner_w = rect.width() - 20.0 - 24.0;
    // Measure in an invisible child first, then draw for real.
    let probe = Rect::from_min_size(rect.min, vec2(inner_w, 400.0));
    let mut measure = ui.new_child(egui::UiBuilder::new().max_rect(probe).invisible());
    measure.spacing_mut().item_spacing.y = 4.0;
    add(&mut measure);
    let content_h = measure.min_rect().height();

    let hint = Rect::from_min_max(
        pos2(rect.min.x + 10.0, rect.max.y - 10.0 - content_h - 24.0),
        pos2(rect.max.x - 10.0, rect.max.y - 10.0),
    );
    dashed_rect(ui, hint, c::LINE_STRONG);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(hint.shrink(12.0)));
    child.spacing_mut().item_spacing.y = 4.0;
    add(&mut child);
    hint.min.y
}

// ------------------------------------------------------------ tools

fn tools(ui: &mut Ui, state: &AppState, out: &mut Vec<Action>) {
    use crate::state::{Tool, ToolAction};
    ui.add_space(10.0);
    for (group, rows) in [
        ("Text", &[(Tool::TextDiff, Icon::Tools)][..]),
        (
            "Base64",
            &[
                (Tool::Codec, Icon::Swap),
                (Tool::Decode, Icon::File),
                (Tool::Encode, Icon::Upload),
            ],
        ),
    ] {
        ui.horizontal(|ui| {
            ui.add_space(14.0);
            caption(ui, group);
        });
        ui.add_space(4.0);
        for &(tool, icon) in rows {
            let active = state.tools.tool == tool;
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, tool.title()));
            #[cfg(feature = "screenshot")]
            crate::debug::mark(ui.ctx(), tool.title(), rect);
            if active {
                ui.painter().rect_filled(rect, 0, c::INPUT);
                ui.painter()
                    .rect_filled(Rect::from_min_size(rect.min, vec2(2.0, rect.height())), 0, c::ACCENT);
            } else if resp.hovered() || resp.has_focus() {
                ui.painter().rect_filled(rect, 0, c::INPUT.gamma_multiply(0.5));
            }
            let color = if active { c::ACCENT } else { c::SOFT };
            icons::paint(ui.painter(), icon, rect.left_center() + vec2(23.0, 0.0), color);
            ui.painter().text(
                rect.left_center() + vec2(42.0, 0.0),
                Align2::LEFT_CENTER,
                tool.title(),
                font::sans(font::BODY),
                if active { c::TEXT } else { c::SOFT },
            );
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                out.push(Action::Tool(ToolAction::Show(tool)));
            }
        }
        ui.add_space(8.0);
    }
    hint_box(ui, |ui| {
        ui.label(
            RichText::new("Nothing here is saved. Text and files stay in memory until you close Funnel.")
                .font(font::sans(11.5))
                .color(c::MUTED),
        );
    });
}

// ------------------------------------------------------------ settings

fn settings(ui: &mut Ui, state: &mut AppState, out: &mut Vec<Action>) {
    let _ = out;
    Frame::new().inner_margin(Margin::symmetric(10, 10)).show(ui, |ui| {
        let mut q = String::new();
        input(ui, &mut q, ui.available_width(), false, "Search settings…");
    });
    for page in SettingsPage::ALL {
        let active = state.settings_page == page;
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
        if active {
            ui.painter().rect_filled(rect, 0, c::INPUT);
            ui.painter()
                .rect_filled(Rect::from_min_size(rect.min, vec2(2.0, rect.height())), 0, c::ACCENT);
        } else if resp.hovered() {
            ui.painter().rect_filled(rect, 0, c::INPUT.gamma_multiply(0.5));
        }
        ui.painter().text(
            rect.left_center() + vec2(14.0, 0.0),
            Align2::LEFT_CENTER,
            page.title(),
            font::sans(font::BODY),
            if active { c::TEXT } else { c::SOFT },
        );
        if resp.clicked() {
            state.settings_page = page;
        }
    }
    hint_box(ui, |ui| {
        ui.label(
            RichText::new("Settings apply to all workspaces on this computer.")
                .font(font::sans(11.5))
                .color(c::MUTED),
        );
    });
}
