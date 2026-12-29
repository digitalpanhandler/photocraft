use std::borrow::Cow;
use std::cell::RefCell;

use craft::behavior::{ColumnKey, ColumnWidth, DisplayOrder, EditEvent, IconId, ItemSource, Selection};
use craft::ui::contract::{
    Bind, CollectionEvent, ColumnSpec, Props as _, ReorderRule, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, SpaceAction, ToggleColumn,
    request_rename,
};
use craft::ui::layout_components::Stack;
use craft::ui::list::{List, ListRow, RowEvent, ThumbSize, ThumbTarget, ToggleCell};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::primitives::{ContentPainterCx, IconSpec, StrokeWidth};
use craft::ui::sections::{FooterAction, FooterBar};
use craft::ui::style::{Corners, SurfaceKind};
use photocraft_doc::sketch::Sketch;
use serde_json::json;

use crate::PhotocraftApp;

const EYE: ColumnKey = ColumnKey::new("eye");
const NAME: ColumnKey = ColumnKey::new("name");

enum Request {
    Edit(String),
    Rename(String, String),
    Visibility(String, bool),
    Reorder(String, usize),
    View(usize, u64),
    Delete(String),
    New,
}

struct Rows<'a> {
    sketches: &'a [Sketch],
    editing: Option<&'a str>,
}

impl<'a> Rows<'a> {
    fn sketch(&self, at: usize) -> &'a Sketch {
        &self.sketches[self.sketches.len() - 1 - at]
    }

    fn visible(&self, sketch: &Sketch) -> bool {
        sketch.visible || self.editing == Some(sketch.id.as_str())
    }
}

impl DisplayOrder<String> for Rows<'_> {
    fn len(&self) -> usize {
        self.sketches.len()
    }

    fn key(&self, at: usize) -> String {
        self.sketch(at).id.clone()
    }

    fn text(&self, at: usize) -> Option<Cow<'_, str>> {
        Some(Cow::Borrowed(self.sketch(at).display_name()))
    }
}

impl ItemSource<String> for Rows<'_> {
    fn toggled(&self, at: usize, column: &ColumnKey) -> bool {
        *column == EYE && self.visible(self.sketch(at))
    }
}

fn announce(app: &mut PhotocraftApp, message: String) {
    app.ui.status = message.clone();
    app.ui.status_error = false;
    craft::ui::runtime::access::announce(app.ctx(), message, craft::ui::runtime::access::Politeness::Polite);
}

pub(crate) fn panel(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    let Some(state) = app.session.active() else { return empty_panel(ui) };
    let document = state.doc.clone();
    let timeline = state.action_timeline.clone();
    let document_id = document.id.0;
    if app
        .ui
        .sketch
        .workspace
        .as_ref()
        .is_some_and(|workspace| workspace.document == document_id && !document.sketches.iter().any(|sketch| sketch.id == workspace.sketch))
    {
        app.ui.sketch.workspace = None;
    }
    let selected = app.ui.sketch.selected.as_ref().filter(|(doc, id)| *doc == document_id && document.sketches.iter().any(|sketch| sketch.id == *id));
    let mut selection = selected.map_or_else(Selection::default, |(_, id)| Selection::single(id.clone()));
    let selected_id = selection.items.first().cloned();
    let editing = app.ui.sketch.workspace.as_ref().filter(|workspace| workspace.document == document_id).map(|workspace| workspace.sketch.as_str());
    let rows = Rows { sketches: &document.sketches, editing };
    let requests = RefCell::new(Vec::new());
    let available = !app.dialog_open() && !photocraft_engine::action_timeline::canvas_editing(&app.session);
    ui.add_enabled_ui(available, |ui| {
        Stack::new()
            .fill()
            .footer(|ui, _| {
                if let Some(request) = footer(ui, true, selected_id.as_deref()) {
                    requests.borrow_mut().push(request);
                }
            })
            .show(ui, |ui, _| {
                let columns =
                    vec![ColumnSpec::toggle(EYE, "", ToggleColumn::default()).icon(IconId::new("eye")), ColumnSpec::new(NAME, "", ColumnWidth::fill(1.0))];
                let out = List::new(tl!("Sketches"))
                    .id_salt(("sketch-list", document_id))
                    .select(SelectMode::Single)
                    .allow_empty(true)
                    .reorder(ReorderRule::new())
                    .space(SpaceAction::ToggleCell)
                    .rename(true)
                    .rename_column(NAME)
                    .rename_on_name_only(true)
                    .rename_draft(|key| document.sketches.iter().find(|sketch| sketch.id == *key).map(|sketch| sketch.display_name().to_owned()))
                    .deletable(true)
                    .columns(columns)
                    .empty(tl!("No sketches yet."))
                    .selection(Bind::bound(&mut selection))
                    .show_items(ui, &rows, &mut |_, item| sketch_row(&rows, item.at).cells(item.cells()).state(item.row.clone()));
                for event in out.events {
                    let request = match event {
                        CollectionEvent::Activate(key) | CollectionEvent::Item(key, RowEvent::ThumbClicked { clicks: 2, .. }) => Some(Request::Edit(key)),
                        CollectionEvent::Rename(EditEvent::Commit { after, .. } | EditEvent::Set { after, .. }) => Some(Request::Rename(after.key, after.name)),
                        CollectionEvent::Toggle(EditEvent::Set { after, .. } | EditEvent::Commit { after, .. }) => {
                            Some(Request::Visibility(after.key, after.on))
                        }
                        CollectionEvent::Delete(keys) => keys.into_iter().next().map(Request::Delete),
                        CollectionEvent::Reorder(EditEvent::Set { after, .. } | EditEvent::Commit { after, .. }) => {
                            selection = Selection::single(after.key.clone());
                            Some(Request::Reorder(after.key, after.to))
                        }
                        _ => None,
                    };
                    requests.borrow_mut().extend(request);
                }
                if let Some(menu) = out.menu {
                    let _ = Menu::context(tl!("Sketch"), &out.response).show(ui, |ui, _| {
                        if MenuItem::new(tl!("Edit Sketch")).show(ui).ran {
                            requests.borrow_mut().push(Request::Edit(menu.key.clone()));
                        }
                        if MenuItem::new(tl!("Rename Sketch")).show(ui).ran {
                            request_rename(ui.ctx(), out.response.id, &menu.key);
                        }
                        Menu::submenu_row(ui, tl!("Dependent actions"), |ui, _| {
                            dependent_actions(ui, &timeline, &menu.key, &requests);
                        });
                    });
                }
                out.response
            });
    });
    app.ui.sketch.selected = selection.items.into_iter().next().map(|id| (document_id, id));
    for request in requests.into_inner() {
        apply(app, document_id, &timeline, request);
    }
}

fn empty_panel(ui: &mut egui::Ui) {
    Stack::new()
        .fill()
        .footer(|ui, _| {
            let _ = footer(ui, false, None);
        })
        .show(ui, |ui, _| ui.label(tl!("Open a document first.")));
}

fn footer(ui: &mut egui::Ui, document: bool, selected: Option<&str>) -> Option<Request> {
    let actions = [
        FooterAction::new(IconSpec::svg(IconId::new("trash")), tl!("Delete Sketch")).enabled(document && selected.is_some()),
        FooterAction::new(IconSpec::svg(IconId::new("new_layer")), tl!("New Sketch")).enabled(document),
    ];
    match FooterBar::actions(actions).show_footer(ui).picked {
        Some(0) => selected.map(|id| Request::Delete(id.to_owned())),
        Some(1) => Some(Request::New),
        _ => None,
    }
}

fn sketch_row<'a>(rows: &Rows<'a>, at: usize) -> ListRow<'a> {
    let sketch = rows.sketch(at);
    let name = sketch.display_name();
    let label = if rows.editing == Some(sketch.id.as_str()) { crate::i18n::fmt(tl!("{name} (editing)"), &[("name", name)]) } else { name.to_owned() };
    let row = ListRow::new(label)
        .layer(true)
        .elide_middle(true)
        .tooltip(name.to_owned())
        .toggle(ToggleCell::eye(EYE, rows.visible(sketch)).off_box().name(crate::i18n::fmt(tl!("Show construction: {name}"), &[("name", name)])))
        .thumb_name(ThumbTarget::First, tl!("Sketch preview: {row}"), None);
    match photocraft_engine::sketch::outline(sketch) {
        Ok(path) => row.thumb(ThumbSize::Small, move |painter, rect| paint_preview(painter, rect, &path)),
        Err(error) => {
            let reason = crate::i18n::fmt(tl!("Sketch preview unavailable: {reason}"), &[("reason", &error)]);
            row.icon(IconSpec::svg(IconId::new("warning"))).description(reason.clone()).tooltip(reason)
        }
    }
}

fn paint_preview(painter: &ContentPainterCx<'_>, rect: egui::Rect, path: &photocraft_doc::Path) {
    painter.surface(rect, SurfaceKind::Well, Corners::None);
    let Some((x0, y0, x1, y1)) = path.control_bounds() else { return };
    let inset = painter.style_cx().tokens.space.pad.control;
    let inner = rect.shrink(inset.min(rect.width().min(rect.height()) * 0.2));
    let scale = (f64::from(inner.width()) / (x1 - x0).max(1.0)).min(f64::from(inner.height()) / (y1 - y0).max(1.0));
    let center = [(x0 + x1) * 0.5, (y0 + y1) * 0.5];
    let stroke = egui::Stroke::new(painter.stroke_width(StrokeWidth::Thin), painter.ink_on(SurfaceKind::Well));
    for line in photocraft_vector::flatten_path(path, 0.25 / scale) {
        let points = line.pts.iter().map(|(x, y)| inner.center() + egui::vec2(((x - center[0]) * scale) as f32, ((y - center[1]) * scale) as f32)).collect();
        let shape = if line.closed { egui::Shape::closed_line(points, stroke) } else { egui::Shape::line(points, stroke) };
        painter.painter.add(shape);
    }
}

fn dependent_actions(ui: &mut egui::Ui, timeline: &photocraft_engine::action_timeline::ActionTimeline, sketch: &str, requests: &RefCell<Vec<Request>>) {
    let mut sources = std::collections::BTreeSet::new();
    let mut found = false;
    for (index, step) in timeline.steps().iter().enumerate() {
        let source = step.params["sketch"] == sketch && step.command.as_deref().is_some_and(|command| command.starts_with("sketch."));
        let depends = step.selection_source.is_some_and(|id| sources.contains(&id));
        if source || depends {
            sources.insert(step.id);
        }
        if depends && !source {
            found = true;
            let label = format!("{}. {}", index + 1, crate::i18n::t(&step.label));
            let label = if step.broken.is_some() {
                crate::i18n::fmt(tl!("{action} (needs repair)"), &[("action", &label)])
            } else if !step.enabled {
                crate::i18n::fmt(tl!("{action} (suppressed)"), &[("action", &label)])
            } else {
                label
            };
            if MenuItem::new(label).show(ui).ran {
                requests.borrow_mut().push(Request::View(index + 1, step.id));
            }
        }
    }
    if !found {
        MenuItem::new(tl!("No dependent actions.")).enabled(false).show(ui);
    }
}

fn apply(app: &mut PhotocraftApp, document_id: u64, timeline: &photocraft_engine::action_timeline::ActionTimeline, request: Request) {
    match request {
        Request::Edit(id) => {
            let end = timeline.steps().len();
            if timeline.cursor() != end
                && let Err(error) = app.run("actionTimeline.select", json!({"position":end}))
            {
                crate::notices::error(app, error.to_string());
                return;
            }
            match app.session.active().and_then(|state| state.doc.sketches.iter().find(|sketch| sketch.id == id)).map(|sketch| sketch.display_name().to_owned())
            {
                Some(name) => {
                    crate::sketch_ui::edit_sketch(app, id);
                    announce(app, crate::i18n::fmt(tl!("Editing sketch: {name}"), &[("name", &name)]));
                }
                None => crate::notices::error(app, tl!("Restore this sketch in the timeline before editing it.").to_owned()),
            }
        }
        Request::Rename(id, name) => match app.run("sketch.rename", json!({"sketch":id,"name":name})) {
            Ok(reply) => {
                if reply["actionTimeline"]["complete"] != false {
                    announce(app, crate::i18n::fmt(tl!("Sketch renamed: {name}"), &[("name", &name)]));
                }
            }
            Err(error) => crate::notices::error(app, error.to_string()),
        },
        Request::Visibility(id, visible) => match app.run("sketch.setVisible", json!({"sketch":id,"visible":visible})) {
            Ok(reply) => {
                if !visible && app.ui.sketch.workspace.as_ref().is_some_and(|workspace| workspace.document == document_id && workspace.sketch == id) {
                    app.ui.sketch.workspace = None;
                }
                if reply["actionTimeline"]["complete"] != false {
                    announce(
                        app,
                        if visible {
                            tl!("Sketch construction shown. Image content is unchanged.")
                        } else {
                            tl!("Sketch construction hidden. Image content is unchanged.")
                        }
                        .to_owned(),
                    );
                }
            }
            Err(error) => crate::notices::error(app, error.to_string()),
        },
        Request::Reorder(id, index) => match app.run("sketch.reorder", json!({"sketch":id,"index":index})) {
            Ok(reply) => {
                if reply["actionTimeline"]["complete"] != false {
                    announce(app, tl!("Sketch list reordered. Action execution order is unchanged.").to_owned());
                }
            }
            Err(error) => crate::notices::error(app, error.to_string()),
        },
        Request::View(position, step) => match app.run("actionTimeline.select", json!({"position":position})) {
            Ok(_) => {
                app.ui.sketch.workspace = None;
                app.ui.action_timeline.selected = app.session.active().map(|state| (state.doc.id, step));
                let ctx = app.ctx().clone();
                if let Err(error) = crate::menus::invoke::invoke(app, &ctx, "window.panel.activate", json!({"panel":"actionTimeline"})) {
                    crate::notices::error(app, error);
                    return;
                }
                announce(app, tl!("Viewing the dependent action in the timeline.").to_owned());
            }
            Err(error) => crate::notices::error(app, error.to_string()),
        },
        Request::Delete(id) => {
            let source = timeline.steps().iter().find(|step| step.command.as_deref() == Some("sketch.create") && step.params["sketch"] == id);
            let target = source.zip(app.session.active()).and_then(|(source, state)| {
                state.doc.sketches.iter().find(|sketch| sketch.id == id).map(|sketch| (state.doc.id, source.id, sketch.display_name().to_owned()))
            });
            if let Some((document, step, name)) = target {
                super::action_timeline::ask_delete(app, document, step, timeline.generation(), &name);
            } else {
                crate::notices::error(app, tl!("This sketch has no creation action to delete.").to_owned());
            }
        }
        Request::New => {
            if let Err(error) = crate::sketch_ui::start_from_menu(app) {
                crate::notices::error(app, error);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::Role;
    use egui_kittest::{
        Harness,
        kittest::{NodeT as _, Queryable},
    };

    fn app() -> Box<PhotocraftApp> {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width":100,"height":100,"background":"white"})).unwrap();
        app.run("sketch.create", json!({"sketch":"shape","x":10,"y":10,"width":40,"height":40})).unwrap();
        app
    }

    fn row_menu(h: &mut Harness<'_, Box<PhotocraftApp>>, name: &str) {
        h.get_by_role_and_label(Role::ListItem, name).focus();
        h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::F10);
        h.run_steps(3);
    }

    fn ordering_app() -> Box<PhotocraftApp> {
        let mut app = app();
        for id in ["middle", "latest"] {
            app.run("sketch.create", json!({"sketch":id})).unwrap();
        }
        app
    }

    fn above(h: &Harness<'_, Box<PhotocraftApp>>, first: &str, second: &str) -> bool {
        h.get_by_role_and_label(Role::ListItem, first).rect().bottom() <= h.get_by_role_and_label(Role::ListItem, second).rect().top()
    }

    #[test]
    fn newest_sketches_start_at_the_top_and_keyboard_reordering_keeps_selection_and_focus() {
        let app = ordering_app();
        let mut h = Harness::builder().with_context(app.ctx().clone()).with_size(egui::vec2(320.0, 400.0)).build_ui_state(|ui, app| panel(app, ui), app);
        h.run_steps(3);
        assert!(above(&h, "latest", "middle"));
        assert!(above(&h, "middle", "shape"));
        h.get_by_role_and_label(Role::ListItem, "latest").click();
        h.run_steps(3);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::OpenBracket);
        h.run_steps(3);
        assert!(above(&h, "middle", "latest"));
        assert!(above(&h, "latest", "shape"));
        let row = h.get_by_role_and_label(Role::ListItem, "latest");
        assert!(row.is_focused());
        assert_eq!(row.accesskit_node().is_selected(), Some(true));
        assert_eq!(h.state().ui.sketch.selected.as_ref().unwrap().1, "latest");
        assert!(!h.state().ui.status_error);
        assert!(h.state().ui.status.contains("execution order is unchanged"));
        h.state_mut().run("edit.undo", json!({})).unwrap();
        h.run_steps(3);
        assert!(above(&h, "latest", "middle"));
        h.state_mut().run("edit.redo", json!({})).unwrap();
        h.run_steps(3);
        assert!(above(&h, "middle", "latest"));
        h.get_by_role_and_label(Role::Button, "New Sketch").click();
        h.run_steps(3);
        assert!(above(&h, "Sketch 1 (editing)", "middle"));
        assert!(above(&h, "middle", "latest"));
    }

    #[test]
    fn dragging_a_sketch_from_bottom_to_top_commits_one_reorder_and_its_eye_keeps_the_right_identity() {
        let app = ordering_app();
        let mut h = Harness::builder().with_context(app.ctx().clone()).with_size(egui::vec2(320.0, 400.0)).build_ui_state(|ui, app| panel(app, ui), app);
        h.run_steps(3);
        let actions = h.state().session.active().unwrap().action_timeline.steps().len();
        let from = h.get_by_role_and_label(Role::ListItem, "shape").rect().right_center() - egui::vec2(12.0, 0.0);
        let to = h.get_by_role_and_label(Role::ListItem, "latest").rect().center_top() + egui::vec2(0.0, 1.0);
        h.hover_at(from);
        h.run_steps(1);
        h.event(egui::Event::PointerButton { pos: from, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
        h.hover_at(from - egui::vec2(0.0, 12.0));
        h.run_steps(2);
        h.hover_at(to);
        h.run_steps(3);
        assert!(above(&h, "latest", "shape"), "a held drag only previews its drop");
        h.event(egui::Event::PointerButton { pos: to, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
        h.run_steps(3);
        assert!(above(&h, "shape", "latest"));
        assert!(above(&h, "latest", "middle"));
        let state = h.state().session.active().unwrap();
        assert_eq!(state.action_timeline.steps().len(), actions + 1);
        assert_eq!(state.action_timeline.steps().last().unwrap().params, json!({"sketch":"shape","index":0}));
        assert_eq!(h.state().ui.sketch.selected.as_ref().unwrap().1, "shape");
        h.get_by_role_and_label(Role::Switch, "Show construction: shape").click();
        h.run_steps(3);
        let state = h.state().session.active().unwrap();
        assert!(photocraft_engine::sketch::find(&state.doc, "shape").unwrap().visible);
        assert!(!photocraft_engine::sketch::find(&state.doc, "latest").unwrap().visible);
    }

    #[test]
    fn keyboard_rename_cancel_edit_and_visibility_keep_the_source_and_pixels() {
        let app = app();
        let before = app.session.active().unwrap().doc.layers.clone();
        let mut h = Harness::builder()
            .with_context(app.ctx().clone())
            .with_size(egui::vec2(320.0, 650.0))
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(|ui, app| panel(app, ui), app);
        h.run_steps(3);
        h.get_by_role_and_label(Role::ListItem, "shape").click();
        h.run_steps(3);
        assert_eq!(h.get_by_role_and_label(Role::ListItem, "shape").accesskit_node().is_selected(), Some(true));
        row_menu(&mut h, "shape");
        h.get_by_role_and_label(Role::MenuItem, "Rename Sketch").focus();
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert!(h.get_by_role_and_label(Role::TextInput, "shape").is_focused());
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        assert!(h.query_by_role_and_label(Role::TextInput, "shape").is_none());
        assert!(h.get_by_role_and_label(Role::ListItem, "shape").is_focused());
        h.key_press(egui::Key::F2);
        h.run_steps(3);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text(" ".into()));
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert_eq!(h.state().session.active().unwrap().doc.sketches[0].display_name(), "shape");
        assert!(h.state().ui.status_error);
        assert!(h.state().ui.notices.iter().any(|notice| notice.tone == crate::notices::Tone::Bad));
        assert!(h.get_by_role_and_label(Role::ListItem, "shape").is_focused());
        h.key_press(egui::Key::F2);
        h.run_steps(3);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text("Outer profile".into()));
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        let sketch = &h.state().session.active().unwrap().doc.sketches[0];
        assert_eq!(sketch.id, "shape");
        assert_eq!(sketch.display_name(), "Outer profile");
        row_menu(&mut h, "Outer profile");
        h.get_by_role_and_label(Role::MenuItem, "Edit Sketch").focus();
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        h.get_by_role_and_label(Role::ListItem, "Outer profile (editing)");
        assert_eq!(h.state().ui.sketch.workspace.as_ref().unwrap().sketch, "shape");
        h.get_by_role_and_label(Role::ListItem, "Outer profile (editing)").focus();
        h.run_steps(2);
        assert!(h.get_by_role_and_label(Role::ListItem, "Outer profile (editing)").is_focused());
        h.key_press(egui::Key::Space);
        h.run_steps(3);
        assert!(h.state().ui.sketch.workspace.is_none());
        h.get_by_role_and_label(Role::ListItem, "Outer profile").focus();
        h.run_steps(2);
        assert!(h.get_by_role_and_label(Role::ListItem, "Outer profile").is_focused());
        h.key_press(egui::Key::Space);
        h.run_steps(3);
        let state = h.state().session.active().unwrap();
        assert!(state.doc.sketches[0].visible);
        assert_eq!(state.doc.layers, before);
        let at = h.get_by_role_and_label(Role::Image, "Sketch preview: Outer profile").rect().center();
        h.hover_at(at);
        h.run_steps(1);
        for pressed in [true, false, true, false] {
            h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
            h.run_steps(1);
        }
        h.run_steps(3);
        assert_eq!(h.state().ui.sketch.workspace.as_ref().unwrap().sketch, "shape");
    }

    #[test]
    fn rename_drafts_do_not_cross_documents_and_dependent_actions_are_navigable() {
        let mut app = app();
        app.run("sketch.finish", json!({"sketch":"shape"})).unwrap();
        app.run("edit.fill", json!({"contents":"color","color":[255,0,0]})).unwrap();
        let fill = app.session.active().unwrap().action_timeline.steps().last().unwrap().id;
        app.ui.sketch.selected = Some((app.session.active().unwrap().doc.id.0, "shape".into()));
        let mut h = Harness::builder().with_context(app.ctx().clone()).with_size(egui::vec2(320.0, 650.0)).build_ui_state(|ui, app| panel(app, ui), app);
        h.run_steps(3);
        row_menu(&mut h, "shape");
        h.get_by_role_and_label(Role::MenuItem, "Dependent actions").focus();
        h.key_press(egui::Key::ArrowRight);
        h.run_steps(3);
        let dependent = h.query_all_by_role(Role::MenuItem).find(|node| node.accesskit_node().label().is_some_and(|label| label.starts_with("3. "))).unwrap();
        dependent.focus();
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert_eq!(h.state().ui.action_timeline.selected.unwrap().1, fill);
        row_menu(&mut h, "shape");
        h.get_by_role_and_label(Role::MenuItem, "Rename Sketch").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::TextInput, "shape");
        h.state_mut().run("file.new", json!({"width":100,"height":100})).unwrap();
        h.state_mut().run("sketch.create", json!({"sketch":"shape"})).unwrap();
        h.run_steps(3);
        assert!(h.query_by_role_and_label(Role::TextInput, "shape").is_none());
        assert_eq!(h.state().session.active().unwrap().doc.sketches[0].display_name(), "shape");
    }

    #[test]
    fn an_empty_panel_creates_the_first_sketch_by_keyboard() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width":100,"height":100})).unwrap();
        let mut h = Harness::builder().with_context(app.ctx().clone()).with_size(egui::vec2(320.0, 650.0)).build_ui_state(|ui, app| panel(app, ui), app);
        h.run_steps(3);
        h.get_by_label("No sketches yet.");
        h.get_by_role_and_label(Role::Button, "New Sketch").focus();
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert!(h.query_by_label("No sketches yet.").is_none());
        h.get_by_role_and_label(Role::ListItem, "Sketch 1 (editing)");
        assert_eq!(h.state().session.active().unwrap().doc.sketches.len(), 1);
        assert!(h.state().ui.sketch.workspace.is_some());
    }

    #[test]
    fn saved_layouts_gain_the_sketches_tab_and_keep_an_explicitly_closed_tab_closed() {
        use super::super::panel_docking;
        use craft::behavior::dock::{Action, Workspace};
        let old = app();
        let mut layout = old.ui.docking.layout().clone();
        layout.apply(Action::close("sketches".to_owned())).unwrap();
        let saved = json!({"docking":Workspace::new(layout)});
        let mut app = app();
        panel_docking::load_at_launch(&mut app, &saved);
        let tabs = panel_docking::probe::group_of(&app, "layers");
        let layers = tabs.iter().position(|tab| tab == "layers").unwrap();
        assert_eq!(tabs.get(layers + 1).map(String::as_str), Some("sketches"));
        assert!(panel_docking::is_front(&app, "layers"), "adding a tab must not replace the active Layers panel");
        let ctx = app.ctx().clone();
        crate::menus::invoke(&mut app, &ctx, "window.panel.sketches", json!({})).unwrap();
        assert!(panel_docking::is_front(&app, "sketches"));
        crate::menus::invoke(&mut app, &ctx, "window.panel.sketches", json!({})).unwrap();
        let saved = panel_docking::snapshot(&app);
        panel_docking::load_at_launch(&mut app, &saved);
        assert!(!panel_docking::is_shown(&app, "sketches"), "the user's saved closed state takes precedence");
        crate::menus::invoke(&mut app, &ctx, "window.panel.sketches", json!({})).unwrap();
        assert!(panel_docking::is_front(&app, "sketches"));
        assert!(panel_docking::probe::group_of(&app, "sketches").iter().any(|panel| panel == "layers"));
    }

    #[test]
    fn footer_actions_stay_below_the_rows_and_delete_is_confirmed_and_undoable() {
        let mut app = app();
        crate::sketch_ui::edit_sketch(&mut app, "shape".into());
        let mut h = Harness::builder().with_context(app.ctx().clone()).with_size(egui::vec2(320.0, 400.0)).build_ui_state(
            |ui, app| {
                panel(app, ui);
                crate::dialogs::run(app, ui);
            },
            app,
        );
        h.run_steps(3);
        let new = h.get_by_role_and_label(Role::Button, "New Sketch").rect();
        let delete = h.get_by_role_and_label(Role::Button, "Delete Sketch").rect();
        assert!(new.top() > h.get_by_role_and_label(Role::ListItem, "shape (editing)").rect().bottom());
        assert_eq!(new.center().y, delete.center().y);
        assert!(h.query_by_role_and_label(Role::Button, "Rename Sketch").is_none());
        assert!(h.query_by_role_and_label(Role::Button, "Edit Sketch").is_none());
        h.get_by_role_and_label(Role::Button, "Delete Sketch").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::Dialog, "Delete Feature");
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        assert_eq!(h.state().session.active().unwrap().doc.sketches.len(), 1);
        h.get_by_role_and_label(Role::Button, "Delete Sketch").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::Dialog, "Delete Feature").get_by_role_and_label(Role::Button, "Delete").click();
        h.run_steps(3);
        assert!(h.state().session.active().unwrap().doc.sketches.is_empty());
        assert!(h.state().ui.sketch.workspace.is_none());
        assert!(h.get_by_role_and_label(Role::Button, "Delete Sketch").accesskit_node().is_disabled());
        assert_eq!(h.get_by_role_and_label(Role::Button, "New Sketch").rect(), new);
        h.state_mut().run("edit.undo", json!({})).unwrap();
        h.run_steps(3);
        h.get_by_role_and_label(Role::ListItem, "shape");
        h.get_by_role_and_label(Role::Button, "New Sketch").click();
        h.run_steps(3);
        assert!(h.state().session.active().unwrap().doc.sketches.len() > 1);
        assert_eq!(h.get_by_role_and_label(Role::Button, "New Sketch").rect(), new);
    }

    #[test]
    fn previews_draw_the_evaluated_geometry_and_refresh_after_corner_edits() {
        fn lines(shape: &egui::Shape, area: egui::Rect, found: &mut Vec<Vec<egui::Pos2>>) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| lines(shape, area, found)),
                egui::Shape::PaintChunk(shapes) => shapes.iter().for_each(|shape| lines(&shape.shape, area, found)),
                egui::Shape::Path(path) if path.points.len() > 2 && path.points.iter().all(|point| area.contains(*point)) => found.push(path.points.clone()),
                _ => {}
            }
        }
        let app = app();
        let mut h = Harness::builder().with_context(app.ctx().clone()).with_size(egui::vec2(320.0, 400.0)).build_ui_state(|ui, app| panel(app, ui), app);
        h.run_steps(3);
        let area = h.get_by_role_and_label(Role::Image, "Sketch preview: shape").rect();
        let mut before = Vec::new();
        h.output().shapes.iter().for_each(|shape| lines(&shape.shape, area, &mut before));
        assert!(!before.is_empty(), "the preview draws actual sketch geometry");
        h.state_mut().run("sketch.corner", json!({"sketch":"shape","firstEdge":1,"secondEdge":2,"kind":"fillet","size":8})).unwrap();
        h.run_steps(3);
        let mut after = Vec::new();
        h.output().shapes.iter().for_each(|shape| lines(&shape.shape, area, &mut after));
        assert_ne!(before, after, "the preview follows the evaluated fillet, not the original rectangle");
        assert!(after.iter().map(Vec::len).sum::<usize>() > before.iter().map(Vec::len).sum::<usize>());
    }
}
