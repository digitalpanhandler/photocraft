//! The Action Timeline panel: exact rollback points with replayable action suppression and editing.

use serde_json::json;

use craft::behavior::IconId;
use craft::ui::buttons::{IconButton, IconButtonShape};
use craft::ui::contract::{Entry, Props as _, Show as _};
use craft::ui::dialog::{PromptAnswer, PromptChoice, StandardPrompt};
use craft::ui::menu::Menu;

use super::PhotocraftApp;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Action {
    Edit,
    ActivateSelection,
    Toggle,
    Move,
    Delete,
}

#[derive(Clone, Debug, PartialEq)]
struct DialogEdit {
    dialog: craft::ui::dialog::DialogId,
    document: photocraft_doc::DocId,
    step: u64,
    command: String,
    restore: usize,
    restore_selection: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActionTimelineUi {
    pub(crate) selected: Option<(photocraft_doc::DocId, u64)>,
    editor: Option<DialogEdit>,
}

struct PendingDelete {
    document: photocraft_doc::DocId,
    step: u64,
    generation: u64,
}

#[derive(Clone, Copy)]
enum SelectionBadge {
    Add,
    Subtract,
    Intersect,
    Compound,
    Deselect,
    DeletePixels,
}

impl SelectionBadge {
    fn label(self) -> &'static str {
        match self {
            Self::Add => tl!("Add to selection"),
            Self::Subtract => tl!("Subtract from selection"),
            Self::Intersect => tl!("Intersect with selection"),
            Self::Compound => tl!("Compound selection"),
            Self::Deselect => tl!("Deselect"),
            Self::DeletePixels => tl!("Delete selected pixels"),
        }
    }
}

fn selection_badge(step: &photocraft_engine::action_timeline::ActionTimelineStep) -> Option<SelectionBadge> {
    match step.command.as_deref()? {
        "select.rect" if !step.edits.is_empty() => Some(SelectionBadge::Compound),
        "select.deselect" => Some(SelectionBadge::Deselect),
        "edit.clear" if step.selection_was_active() => Some(SelectionBadge::DeletePixels),
        command if command.starts_with("select.") => match step.params.get("mode").and_then(serde_json::Value::as_str) {
            Some("add") => Some(SelectionBadge::Add),
            Some("subtract") => Some(SelectionBadge::Subtract),
            Some("intersect") => Some(SelectionBadge::Intersect),
            _ => None,
        },
        _ => None,
    }
}

fn paint_badge(ui: &egui::Ui, rect: egui::Rect, badge: SelectionBadge, pending: bool) {
    let side = rect.height() * 0.42;
    let area = egui::Rect::from_min_size(rect.right_bottom() - egui::vec2(side, side), egui::Vec2::splat(side));
    let ink = if pending { ui.visuals().weak_text_color() } else { ui.visuals().text_color() };
    let stroke = egui::Stroke { color: ink, ..ui.visuals().widgets.inactive.fg_stroke };
    let painter = ui.painter();
    painter.rect_filled(area, ui.visuals().widgets.inactive.corner_radius, ui.visuals().panel_fill);
    let mark = area.shrink(side * 0.2);
    match badge {
        SelectionBadge::Add | SelectionBadge::Subtract => {
            painter.line_segment([mark.left_center(), mark.right_center()], stroke);
            if matches!(badge, SelectionBadge::Add) {
                painter.line_segment([mark.center_top(), mark.center_bottom()], stroke);
            }
        }
        SelectionBadge::Deselect => {
            painter.line_segment([mark.left_bottom(), mark.right_top()], stroke);
        }
        SelectionBadge::DeletePixels => {
            painter.line_segment([mark.left_top(), mark.right_bottom()], stroke);
            painter.line_segment([mark.left_bottom(), mark.right_top()], stroke);
        }
        SelectionBadge::Intersect | SelectionBadge::Compound => {
            let a = egui::Rect::from_min_size(mark.min, mark.size() * 0.72);
            let b = egui::Rect::from_min_max(mark.max - mark.size() * 0.72, mark.max);
            painter.rect_stroke(a, 0.0, stroke, egui::StrokeKind::Inside);
            painter.rect_stroke(b, 0.0, stroke, egui::StrokeKind::Inside);
            if matches!(badge, SelectionBadge::Intersect) {
                painter.rect_filled(a.intersect(b), 0.0, ink);
            }
        }
    }
}

pub fn body(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    let Some(st) = app.session.active() else {
        ui.centered_and_justified(|ui| ui.label(tl!("Open a document to see its Action Timeline.")));
        return;
    };
    let document = st.doc.id;
    let timeline = st.action_timeline.clone();
    let evaluated = app
        .ui
        .action_timeline
        .editor
        .as_ref()
        .filter(|editor| editor.document == document)
        .and_then(|editor| timeline.steps().iter().position(|step| step.id == editor.step))
        .map_or(timeline.cursor(), |position| position + 1);
    let mut selected = app.ui.action_timeline.selected.filter(|(doc, _)| *doc == document).map(|(_, step)| step);
    let current = selected.and_then(|id| timeline.steps().iter().find(|step| step.id == id));
    if selected.is_some() && current.is_none() {
        selected = None;
    }

    egui::ScrollArea::horizontal().id_salt("action_timeline_actions").show(ui, |ui| {
        ui.horizontal(|ui| {
            if timeline.steps().is_empty() {
                ui.label(tl!("No actions yet"));
            }
            for (position, step) in timeline.steps().iter().enumerate() {
                let current = timeline.cursor() == position + 1;
                let state = if step.enabled { "" } else { tl!(" (suppressed)") };
                let broken = if step.broken.is_some() { tl!(" (broken)") } else { "" };
                let pending = position >= evaluated;
                let pending_label = if pending { tl!(" (pending)") } else { "" };
                let badge = selection_badge(step);
                let operation = badge.map_or_else(String::new, |badge| format!(" ({})", badge.label()));
                let label = format!("{}. {}{operation}{state}{broken}{pending_label}", position + 1, step.label);
                let tooltip = step.broken.as_ref().or(step.unsupported.as_ref()).map_or_else(|| label.clone(), |reason| format!("{label}\n{reason}"));
                let can_edit = timeline.supported(position)
                    && step.enabled
                    && step.command.as_deref().is_some_and(|command| {
                        command == "select.rect" || command.starts_with("sketch.") || crate::actions::runner::has_recorded_editor(app, command)
                    });
                let icon = match step.command.as_deref() {
                    Some("select.rect") if step.params.get("ellipse").and_then(serde_json::Value::as_bool) == Some(true) => {
                        crate::icons::tool_icon(crate::state::Tool::EllipseMarquee)
                    }
                    Some("select.rect") => crate::icons::tool_icon(crate::state::Tool::RectMarquee),
                    Some("select.deselect" | "edit.clear") if badge.is_some() => crate::icons::tool_icon(crate::state::Tool::RectMarquee),
                    Some(command) if command.starts_with("filter.blur") => IconId::new("droplet"),
                    _ => super::history::step_icon(&step.label),
                };
                let icon = step.command.as_deref().and_then(|command| crate::sketch_ui::action_icon(command, &step.params)).unwrap_or_else(|| icon.into());
                ui.push_id(step.id, |ui| {
                    let shape = if pending { IconButtonShape::Glyph } else { IconButtonShape::Square };
                    let button = IconButton::new(icon).shape(shape).label(label.clone()).tooltip(tooltip).selected(selected == Some(step.id)).show(ui);
                    if let Some(badge) = badge {
                        paint_badge(ui, button.response.rect, badge, pending);
                    }
                    if step.broken.is_some() {
                        ui.painter().rect_stroke(
                            button.response.rect,
                            ui.visuals().widgets.inactive.corner_radius,
                            egui::Stroke::new(1.5, ui.visuals().error_fg_color),
                            egui::StrokeKind::Inside,
                        );
                    }
                    let rows = [
                        Entry::new(Action::ActivateSelection, tl!("Activate Selection").to_owned()).enabled(step.is_selection_action()),
                        Entry::new(Action::Edit, tl!("Edit Feature").to_owned()).enabled(can_edit),
                        Entry::new(Action::Toggle, if step.enabled { tl!("Suppress Feature") } else { tl!("Unsuppress Feature") }.to_owned())
                            .enabled(timeline.supported(position)),
                        Entry::new(Action::Move, tl!("Move Timeline to Here").to_owned()),
                        Entry::new(Action::Delete, tl!("Delete Feature").to_owned()),
                    ];
                    let action = Menu::context(label.clone(), &button.response).pick(ui, &rows).picked;
                    if button.clicks > 0 {
                        selected = Some(step.id);
                    }
                    if can_edit && (action == Some(Action::Edit) || button.clicks >= 2) {
                        edit(app, position, step);
                    } else if action == Some(Action::ActivateSelection) || button.clicks == 1 && step.is_selection_action() {
                        activate_selection(app, step);
                    } else if action == Some(Action::Move) && run(app, "actionTimeline.select", json!({"position": position + 1})).is_ok() {
                        selected = Some(step.id);
                    } else if action == Some(Action::Toggle) {
                        let _ = run(app, "actionTimeline.setEnabled", json!({"step": step.id, "enabled": !step.enabled}));
                    } else if action == Some(Action::Delete) {
                        ask_delete(app, document, step.id, timeline.generation(), &step.label);
                    }
                    if !step.enabled {
                        ui.label("×").on_hover_text(tl!("Suppressed"));
                    }
                    if current {
                        let marker = ui.label("|").on_hover_text(tl!("Timeline position"));
                        marker.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("| {}", tl!("Timeline position"))));
                    }
                });
            }
        });
    });
    if let Some(reason) = selected.and_then(|id| timeline.steps().iter().find(|step| step.id == id)).and_then(|step| step.broken.as_ref()) {
        ui.label(format!("{}: {reason}", tl!("Action needs repair")));
    }
    app.ui.action_timeline.selected = selected.map(|step| (document, step));
}

fn activate_selection(app: &mut PhotocraftApp, step: &photocraft_engine::action_timeline::ActionTimelineStep) {
    if app.ui.action_timeline.editor.is_some() {
        crate::dialogs::alerts::report_error(app, tl!("Finish the current Action Timeline editor before activating another selection."));
    } else if run(app, "actionTimeline.activateSelection", json!({"step": step.id})).is_ok() && !app.ui.status_error {
        app.ui.status = crate::i18n::fmt(tl!("Selection from \"{name}\" activated. The image and timeline position are unchanged."), &[("name", &step.label)]);
    }
}

pub(crate) fn selected_sketch(app: &PhotocraftApp) -> Option<(photocraft_doc::sketch::Sketch, serde_json::Value)> {
    let st = app.session.active()?;
    let (document, id) = app.ui.action_timeline.selected?;
    if document != st.doc.id || st.action_timeline.selection_source() != Some(id) {
        return None;
    }
    let step = st.action_timeline.steps().iter().find(|step| step.id == id)?;
    Some((step.sketch_output()?.clone(), step.params.clone()))
}

pub(crate) fn ask_delete(app: &mut PhotocraftApp, document: photocraft_doc::DocId, step: u64, generation: u64, label: &str) {
    let question = crate::i18n::fmt(tl!("Delete \"{name}\"? You can restore it with Undo."), &[("name", label)]);
    let prompt = StandardPrompt::custom(question)
        .title(tl!("Delete Feature"))
        .icon(IconId::new("warning"))
        .button(PromptChoice::Proceed, tl!("Delete"))
        .button(PromptChoice::Cancel, tl!("Cancel"))
        .default_choice(PromptChoice::Cancel)
        .tag(PendingDelete { document, step, generation });
    if crate::dialogs::alerts::open_prompt(app, prompt).is_err() {
        crate::dialogs::alerts::report_error(app, tl!("Answer the open question first, then delete the feature again."));
    }
}

pub(crate) fn answer_delete(app: &mut PhotocraftApp, _ctx: &egui::Context, answer: &mut PromptAnswer) -> bool {
    let Some(pending) = answer.take_tag::<PendingDelete>() else { return false };
    if answer.choice == PromptChoice::Proceed {
        let valid = app.session.active().is_some_and(|st| {
            st.doc.id == pending.document
                && st.action_timeline.generation() == pending.generation
                && st.action_timeline.steps().iter().any(|step| step.id == pending.step)
        });
        if !valid {
            crate::dialogs::alerts::report_error(app, tl!("The document or Action Timeline changed. Select the feature again to delete it."));
        } else if run(app, "actionTimeline.delete", json!({"step": pending.step})).is_ok()
            && app.ui.action_timeline.selected == Some((pending.document, pending.step))
        {
            app.ui.action_timeline.selected = None;
        }
    }
    true
}

fn edit(app: &mut PhotocraftApp, position: usize, step: &photocraft_engine::action_timeline::ActionTimelineStep) {
    if let Some(reason) = &step.unsupported {
        app.ui.status = reason.clone();
        app.ui.status_error = true;
        return;
    }
    let Some(command) = step.command.as_deref() else {
        app.ui.status = step.unsupported.clone().unwrap_or_else(|| tl!("This action cannot be edited.").to_owned());
        app.ui.status_error = true;
        return;
    };
    if command.starts_with("sketch.")
        && let Some(sketch) = step.params.get("sketch").and_then(serde_json::Value::as_str)
    {
        let Some(state) = app.session.active() else { return };
        let end = state.action_timeline.steps().len();
        if state.action_timeline.cursor() != end && run(app, "actionTimeline.select", json!({"position":end})).is_err() {
            return;
        }
        if command == "sketch.corner" {
            crate::sketch_ui::edit_corner(app, step);
        } else if command == "sketch.text" {
            crate::sketch_ui::edit_text(app, step);
        } else {
            crate::sketch_ui::edit_sketch(app, sketch.to_owned());
        }
        if let Some(document) = app.session.active().map(|state| state.doc.id) {
            app.ui.action_timeline.selected = Some((document, step.id));
        }
        return;
    }
    if command == "select.rect" {
        if run(app, "actionTimeline.beginEdit", json!({"step": step.id})).is_ok() {
            let tool = if step.params.get("ellipse").and_then(serde_json::Value::as_bool) == Some(true) {
                "tools.select.ellipseMarquee"
            } else {
                "tools.select.rectMarquee"
            };
            let ctx = app.ctx().clone();
            if let Err(error) = crate::menus::invoke::invoke(app, &ctx, tool, json!({})) {
                app.ui.status = match app.run("actionTimeline.cancelEdit", json!({})) {
                    Ok(_) => error,
                    Err(restore) => format!("{error}; {restore}"),
                };
                app.ui.status_error = true;
                return;
            }
            app.ui.status =
                tl!("Edit the selection: drag its outline, Shift-drag to add, Alt-drag to subtract, or draw outside it to replace. Later actions will replay.")
                    .to_string();
            app.ui.status_error = false;
        }
        return;
    }
    let Some(st) = app.session.active() else { return };
    let document = st.doc.id;
    let restore = st.action_timeline.cursor();
    let restore_selection = st.action_timeline.selection_source();
    if run(app, "actionTimeline.select", json!({"position": position})).is_err() {
        return;
    }
    match crate::actions::open_recorded_editor(app, command, &step.params) {
        Ok(dialog) => {
            crate::actions::runner::hold_editor_ok(app, dialog);
            app.ui.action_timeline.editor = Some(DialogEdit { dialog, document, step: step.id, command: command.to_string(), restore, restore_selection });
        }
        Err(error) => {
            app.ui.status = match app.run("actionTimeline.select", json!({"position": restore})) {
                Ok(_) => error,
                Err(restore) => format!("{error}; {restore}"),
            };
            app.ui.status_error = true;
        }
    }
}

pub(crate) fn owns_dialog(app: &PhotocraftApp, dialog: craft::ui::dialog::DialogId) -> bool {
    app.ui.action_timeline.editor.as_ref().is_some_and(|held| held.dialog == dialog)
}

pub(crate) fn check(app: &PhotocraftApp, dialog: craft::ui::dialog::DialogId, command: &str, _params: &serde_json::Value) -> Result<(), String> {
    let held = app
        .ui
        .action_timeline
        .editor
        .as_ref()
        .filter(|held| held.dialog == dialog)
        .ok_or_else(|| tl!("No Action Timeline step belongs to this editor.").to_string())?;
    if held.command != command {
        return Err(tl!("The Action Timeline command changed.").into());
    }
    if app.session.active().is_none_or(|st| st.doc.id != held.document) {
        return Err(tl!("Return to the edited document before applying this change.").into());
    }
    Ok(())
}

pub(crate) fn confirm(
    app: &mut PhotocraftApp,
    dialog: craft::ui::dialog::DialogId,
    command: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, String> {
    check(app, dialog, command, &params)?;
    let held = app.ui.action_timeline.editor.take().ok_or_else(|| tl!("No Action Timeline step is waiting.").to_string())?;
    let result = run(app, "actionTimeline.setParams", json!({"step": held.step, "params": params}));
    if result.is_err() {
        app.ui.action_timeline.editor = Some(held);
    }
    app.filter_preview = None;
    result
}

pub(crate) fn cancel(app: &mut PhotocraftApp, dialog: craft::ui::dialog::DialogId) {
    let Some(held) = app.ui.action_timeline.editor.take().filter(|held| held.dialog == dialog) else { return };
    if app.session.active().is_none_or(|st| st.doc.id != held.document) {
        app.ui.status = tl!("Return to the edited document and select the last action to restore the timeline.").to_owned();
        app.ui.status_error = true;
        app.filter_preview = None;
        return;
    }
    if app.session.active().is_some_and(|st| st.action_timeline.cursor() != held.restore)
        && let Err(error) = app.run("actionTimeline.select", json!({"position": held.restore}))
    {
        app.ui.status = error;
        app.ui.status_error = true;
    } else if let Some(step) = held.restore_selection {
        let _ = run(app, "actionTimeline.activateSelection", json!({"step": step}));
    }
    app.filter_preview = None;
}

fn run(app: &mut PhotocraftApp, command: &str, params: serde_json::Value) -> Result<serde_json::Value, String> {
    match app.run(command, params) {
        Ok(result) => {
            let incomplete = result["replay"]["complete"] == false || result["actionTimeline"]["complete"] == false;
            app.ui.status = if incomplete {
                tl!("The edit was kept, but later actions need repair. Select an outlined action for details.")
            } else {
                tl!("Action Timeline updated.")
            }
            .to_string();
            app.ui.status_error = incomplete;
            Ok(result)
        }
        Err(error) => {
            app.ui.status = error.clone();
            app.ui.status_error = true;
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use craft::ui::patterns::form_dialogs::{FieldValue, HostedParamDialog};
    use egui::accesskit::Role;
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };

    use super::*;

    #[test]
    fn editing_a_corner_from_rollback_restores_its_controls_on_the_latest_sketch() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width":100,"height":100})).unwrap();
        app.run("sketch.create", json!({"sketch":"outline","x":10,"y":10,"width":80,"height":80})).unwrap();
        app.run("sketch.corner", json!({"sketch":"outline","firstEdge":1,"secondEdge":2,"kind":"chamfer","size":12})).unwrap();
        let step = app.session.active().unwrap().action_timeline.steps()[1].clone();
        app.run("sketch.finish", json!({"sketch":"outline"})).unwrap();
        app.run("actionTimeline.select", json!({"position":1})).unwrap();
        edit(&mut app, 1, &step);
        let workspace = app.ui.sketch.workspace.as_ref().unwrap();
        assert_eq!(workspace.tool, crate::sketch_ui::SketchTool::Chamfer);
        assert_eq!(workspace.corner_size, 12.0);
        assert_eq!(workspace.corner_step, Some(step.id));
        let state = app.session.active().unwrap();
        assert_eq!(state.action_timeline.cursor(), state.action_timeline.steps().len(), "editing a saved corner must not insert a new action at rollback");
        assert!(state.doc.selection.is_some(), "later Finish Sketch output remains present for live replay");
    }

    fn click(harness: &mut Harness<'_, Box<PhotocraftApp>>, at: egui::Pos2, button: egui::PointerButton) {
        harness.hover_at(at);
        harness.run_steps(1);
        for pressed in [true, false] {
            harness.event(egui::Event::PointerButton { pos: at, button, pressed, modifiers: egui::Modifiers::NONE });
            harness.run_steps(1);
        }
        harness.run_steps(2);
    }

    #[test]
    fn reopening_a_sketch_then_drawing_and_rounding_more_geometry_updates_the_existing_fill() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width":160,"height":160,"background":"white"})).unwrap();
        app.run("sketch.create", json!({"sketch":"shape","x":20,"y":20,"width":40,"height":40})).unwrap();
        let root = app.session.active().unwrap().action_timeline.steps()[0].clone();
        app.run("sketch.finish", json!({"sketch":"shape"})).unwrap();
        app.run("edit.fill", json!({"contents":"black"})).unwrap();
        let fill = app.session.active().unwrap().action_timeline.steps().last().unwrap().id;
        edit(&mut app, 0, &root);
        app.ui.sketch.workspace.as_mut().unwrap().tool = crate::sketch_ui::SketchTool::Rectangle;
        for at in [[90.0, 20.0], [140.0, 70.0]] {
            crate::canvas::testing::clear_of_dialogs(&mut app, at);
            crate::canvas::testing::click(&mut app, at, egui::Modifiers::NONE);
        }
        let st = app.session.active().unwrap();
        let layer = st.active_layer.unwrap();
        assert_eq!(st.action_timeline.steps().last().unwrap().id, fill);
        let pixels = st.doc.layer(layer).unwrap().surface().unwrap();
        assert!(pixels.rgba(110, 40)[0] < pixels.rgba(75, 40)[0], "the existing fill already covers the new region");
        app.ui.sketch.workspace.as_mut().unwrap().tool = crate::sketch_ui::SketchTool::Fillet;
        for at in [[115.0, 20.0], [140.0, 45.0]] {
            crate::canvas::testing::clear_of_dialogs(&mut app, at);
            crate::canvas::testing::click(&mut app, at, egui::Modifiers::NONE);
        }
        let corner = app.ui.sketch.workspace.as_ref().unwrap().corner_step.unwrap();
        assert_eq!(
            app.session.active().unwrap().action_timeline.steps().iter().find(|step| step.id == corner).unwrap().command.as_deref(),
            Some("sketch.corner")
        );
        let count = app.session.active().unwrap().action_timeline.steps().len();
        let mut h = Harness::builder()
            .with_context(app.ctx().clone())
            .with_size(egui::vec2(1200.0, 800.0))
            .build_ui_state(|ui, app| crate::sketch_ui::properties(app, ui), app);
        h.run_steps(3);
        h.query_all_by_role_and_label(Role::SpinButton, "Radius").last().unwrap().focus();
        h.run_steps(1);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run_steps(1);
        h.event(egui::Event::Text("10".into()));
        h.run_steps(1);
        h.key_press(egui::Key::Tab);
        h.run_steps(3);
        let st = h.state().session.active().unwrap();
        assert_eq!(st.action_timeline.steps().len(), count);
        assert_eq!(st.action_timeline.steps().last().unwrap().id, fill);
        assert_eq!(st.doc.sketches[0].corners[0].size, 10.0);
        assert!(st.action_timeline.steps().iter().all(|step| step.broken.is_none()));
    }

    fn glyph_color(h: &Harness<'_, Box<PhotocraftApp>>, label: &str) -> egui::Color32 {
        fn find(shape: &egui::Shape, rect: egui::Rect) -> Option<egui::Color32> {
            match shape {
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| find(s, rect)),
                egui::Shape::PaintChunk(shapes) => shapes.iter().find_map(|s| find(&s.shape, rect)),
                egui::Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() && rect.contains(mesh.calc_bounds().center()) => {
                    mesh.vertices.first().map(|vertex| vertex.color)
                }
                _ => None,
            }
        }
        let rect = h.get_by_role_and_label(Role::Button, label).rect();
        h.output().shapes.iter().find_map(|shape| find(&shape.shape, rect)).expect("the action paints its icon")
    }

    #[test]
    fn sketch_timeline_icons_paint_scissors_treatments_and_movement_instead_of_sliders() {
        fn marks(shape: &egui::Shape, rect: egui::Rect, counts: &mut [usize; 3]) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| marks(shape, rect, counts)),
                egui::Shape::PaintChunk(shapes) => shapes.iter().for_each(|shape| marks(&shape.shape, rect, counts)),
                egui::Shape::Circle(circle) if rect.contains(circle.center) => counts[0] += 1,
                egui::Shape::Path(path) if path.points.len() > 2 && path.points.iter().all(|point| rect.contains(*point)) => counts[1] += 1,
                egui::Shape::LineSegment { points, .. } if points.iter().all(|point| rect.contains(*point)) => counts[2] += 1,
                _ => {}
            }
        }
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width":100,"height":100})).unwrap();
        app.run("sketch.create", json!({"sketch":"shape","x":10,"y":10,"width":80,"height":80})).unwrap();
        app.run("sketch.corner", json!({"sketch":"shape","firstEdge":1,"secondEdge":2,"kind":"fillet","size":10})).unwrap();
        app.run("sketch.corner", json!({"sketch":"shape","firstEdge":3,"secondEdge":4,"kind":"chamfer","size":10})).unwrap();
        app.run("sketch.moveEntity", json!({"sketch":"shape","entity":1,"dx":0,"dy":5})).unwrap();
        app.run("sketch.trim", json!({"sketch":"shape","entity":1,"at":[50,15]})).unwrap();
        let labels: Vec<_> =
            app.session.active().unwrap().action_timeline.steps().iter().enumerate().map(|(index, step)| format!("{}. {}", index + 1, step.label)).collect();
        let mut h = Harness::builder().with_context(app.ctx().clone()).with_size(egui::vec2(720.0, 360.0)).build_ui_state(|ui, app| body(app, ui), app);
        h.run_steps(3);
        let signatures: Vec<_> = labels
            .iter()
            .skip(1)
            .map(|label| {
                let rect = h.get_by_role_and_label(Role::Button, label).rect();
                let mut signature = [0; 3];
                for shape in &h.output().shapes {
                    marks(&shape.shape, rect, &mut signature);
                }
                signature
            })
            .collect();
        assert!(signatures[0][1] > 0, "a fillet paints a curved stroke");
        assert!(signatures[1][2] > 0, "a chamfer paints its bevel strokes");
        assert!(signatures[2][2] > signatures[1][2], "movement paints the directional arrows");
        assert!(signatures[3][0] > 0, "trim paints the scissor handles");
        assert_ne!(signatures[0], signatures[1]);
        assert_ne!(signatures[2], signatures[3]);
    }

    #[test]
    fn downstream_ink_changes_only_for_rollback_or_editing_and_pending_actions_stay_interactive() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width": 16, "height": 16})).unwrap();
        app.run("select.rect", json!({"x": 1, "y": 1, "width": 8, "height": 8})).unwrap();
        app.run("edit.fill", json!({"contents": "black"})).unwrap();
        app.run("image.adjustments.invert", json!({})).unwrap();
        let names: Vec<_> = app.session.active().unwrap().action_timeline.steps().iter().map(|step| step.label.clone()).collect();
        let first = format!("1. {}", names[0]);
        let last = format!("3. {}", names[2]);
        let pending = format!("{last} (pending)");
        let mut h = Harness::builder()
            .with_context(app.ctx().clone())
            .with_size(egui::vec2(720.0, 360.0))
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(|ui, app| body(app, ui), app);
        h.run_steps(3);
        let normal = glyph_color(&h, &last);
        let at = h.get_by_role_and_label(Role::Button, &first).rect().center();
        click(&mut h, at, egui::PointerButton::Primary);
        assert_eq!(glyph_color(&h, &last), normal, "ordinary selection must not dim downstream actions");
        click(&mut h, at, egui::PointerButton::Primary);
        assert_ne!(glyph_color(&h, &pending), normal, "canvas editing changes the actual downstream icon ink");
        let at = h.get_by_role_and_label(Role::Button, &pending).rect().center();
        click(&mut h, at, egui::PointerButton::Secondary);
        h.get_by_role_and_label(Role::MenuItem, "Move Timeline to Here");
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        h.state_mut().run("actionTimeline.cancelEdit", json!({})).unwrap();
        h.hover_at(egui::pos2(600.0, 300.0));
        h.run_steps(4);
        assert_eq!(glyph_color(&h, &last), normal);

        let step = h.state().session.active().unwrap().action_timeline.steps()[1].clone();
        edit(h.state_mut(), 1, &step);
        h.run_steps(4);
        h.get_by_role_and_label(Role::Button, &format!("2. {}", names[1]));
        assert_ne!(glyph_color(&h, &pending), normal, "a dialog keeps its edited action active and dims only later ones");
        let dialog = h.state().ui.action_timeline.editor.as_ref().unwrap().dialog;
        cancel(h.state_mut(), dialog);
        h.run_steps(4);
        assert_eq!(glyph_color(&h, &last), normal);
    }

    #[test]
    fn selection_badges_paint_distinct_marks_without_extra_accessibility_nodes() {
        fn marks(shape: &egui::Shape, rect: egui::Rect, out: &mut Vec<(bool, bool, bool)>) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| marks(s, rect, out)),
                egui::Shape::PaintChunk(shapes) => shapes.iter().for_each(|s| marks(&s.shape, rect, out)),
                egui::Shape::LineSegment { points, .. } if points.iter().all(|p| rect.contains(*p) && p.x > rect.center().x && p.y > rect.center().y) => {
                    let delta = points[1] - points[0];
                    out.push((delta.x == 0.0, delta.y == 0.0, delta.x * delta.y > 0.0));
                }
                _ => {}
            }
        }
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width": 16, "height": 16, "background": "transparent"})).unwrap();
        app.run("edit.fill", json!({"contents": "color", "color": "#336699"})).unwrap();
        app.run("select.rect", json!({"x": 1, "y": 1, "width": 8, "height": 8})).unwrap();
        app.run("select.rect", json!({"x": 4, "y": 4, "width": 8, "height": 8, "mode": "add"})).unwrap();
        app.run("select.rect", json!({"x": 2, "y": 2, "width": 2, "height": 2, "mode": "subtract"})).unwrap();
        app.run("edit.clear", json!({})).unwrap();
        app.run("select.deselect", json!({})).unwrap();
        let names: Vec<_> = app.session.active().unwrap().action_timeline.steps().iter().map(|step| step.label.clone()).collect();
        let mut h = Harness::builder().with_context(app.ctx().clone()).with_size(egui::vec2(720.0, 360.0)).build_ui_state(|ui, app| body(app, ui), app);
        h.run_steps(3);
        let mut painted = Vec::new();
        for (index, operation) in [(2, "Add to selection"), (3, "Subtract from selection"), (4, "Delete selected pixels"), (5, "Deselect")] {
            let label = format!("{}. {} ({operation})", index + 1, names[index]);
            assert_eq!(h.query_all_by_role_and_label(Role::Button, &label).count(), 1);
            let rect = h.get_by_role_and_label(Role::Button, &label).rect();
            let mut signature = Vec::new();
            for shape in &h.output().shapes {
                marks(&shape.shape, rect, &mut signature);
            }
            assert!(!signature.is_empty(), "{operation} paints its mark");
            assert!(!painted.contains(&signature), "{operation} differs from the earlier badges");
            painted.push(signature);
        }
    }

    #[test]
    fn broken_actions_expose_the_failure_without_an_extra_icon_or_widget_node() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width": 16, "height": 16})).unwrap();
        app.run("layer.new.layer", json!({"name": "Target"})).unwrap();
        app.run("layer.new.layer", json!({"name": "Other"})).unwrap();
        app.run("layer.setProps", json!({"layer": "Target", "opacity": 0.5})).unwrap();
        let first = app.session.active().unwrap().action_timeline.steps()[0].id;
        let result = run(&mut app, "actionTimeline.setEnabled", json!({"step": first, "enabled": false})).unwrap();
        assert_eq!(result["replay"]["complete"], false);
        assert!(app.ui.status_error);
        assert!(app.ui.status.contains("kept"));
        let step = &app.session.active().unwrap().action_timeline.steps()[2];
        let label = format!("3. {} (broken)", step.label);
        let reason = step.broken.clone().unwrap();
        let mut harness = Harness::builder().with_context(app.ctx().clone()).with_size(egui::vec2(720.0, 360.0)).build_ui_state(|ui, app| body(app, ui), app);
        harness.run_steps(3);
        let at = harness.get_by_role_and_label(Role::Button, &label).rect().center();
        click(&mut harness, at, egui::PointerButton::Primary);
        harness.get_by_role_and_label(Role::Label, &format!("Action needs repair: {reason}"));
        assert_eq!(harness.query_all_by_role_and_label(Role::Button, &label).count(), 1);
    }

    #[test]
    fn context_menu_suppresses_and_restores_an_action() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width": 16, "height": 16})).unwrap();
        app.run("layer.new.layer", json!({"name": "First"})).unwrap();
        app.run("layer.new.layer", json!({"name": "Second"})).unwrap();
        let second_name = app.session.active().unwrap().action_timeline.steps()[1].label.clone();
        let height = Rc::new(Cell::new(0.0));
        let measured = Rc::clone(&height);
        let mut harness = Harness::builder().with_context(app.ctx().clone()).with_size(egui::vec2(720.0, 360.0)).with_step_dt(1.0 / 60.0).build_ui_state(
            move |ui, app| {
                measured.set(ui.vertical(|ui| body(app, ui)).response.rect.height());
                crate::dialogs::run(app, ui);
            },
            app,
        );
        harness.run_steps(3);

        let at = harness.get_by_role_and_label(Role::Button, &format!("2. {second_name}")).rect().center();
        click(&mut harness, at, egui::PointerButton::Secondary);
        harness.get_by_role_and_label(Role::MenuItem, "Suppress Feature").click();
        harness.run_steps(3);

        let names: Vec<_> = harness.state().session.active().unwrap().doc.layers.iter().map(|layer| layer.name.clone()).collect();
        assert_eq!(names, ["Background", "First"]);
        assert!(!harness.state().session.active().unwrap().action_timeline.steps()[1].enabled);

        let at = harness.get_by_role_and_label(Role::Button, &format!("2. {second_name} (suppressed)")).rect().center();
        click(&mut harness, at, egui::PointerButton::Secondary);
        harness.get_by_role_and_label(Role::MenuItem, "Unsuppress Feature").click();
        harness.run_steps(3);
        assert_eq!(harness.state().session.active().unwrap().doc.layers.len(), 3);

        let original_height = height.get();
        click(&mut harness, at, egui::PointerButton::Secondary);
        harness.get_by_role_and_label(Role::MenuItem, "Delete Feature").click();
        harness.run_steps(3);
        assert_eq!(harness.state().session.active().unwrap().action_timeline.steps().len(), 2);
        let dialog = harness.get_by_role_and_label(Role::Dialog, "Delete Feature");
        dialog.get_by_role_and_label(Role::Button, "Delete");
        dialog.get_by_role_and_label(Role::Button, "Cancel");
        assert!((height.get() - original_height).abs() < 0.1, "the confirmation must not expand the timeline");
        harness.key_press(egui::Key::Escape);
        harness.run_steps(3);
        assert_eq!(harness.state().session.active().unwrap().action_timeline.steps().len(), 2);

        click(&mut harness, at, egui::PointerButton::Secondary);
        harness.get_by_role_and_label(Role::MenuItem, "Delete Feature").click();
        harness.run_steps(3);
        harness.get_by_role_and_label(Role::Dialog, "Delete Feature").get_by_role_and_label(Role::Button, "Cancel").click();
        harness.run_steps(3);
        assert_eq!(harness.state().session.active().unwrap().action_timeline.steps().len(), 2);

        click(&mut harness, at, egui::PointerButton::Secondary);
        harness.get_by_role_and_label(Role::MenuItem, "Delete Feature").click();
        harness.run_steps(3);
        harness.get_by_role_and_label(Role::Dialog, "Delete Feature").get_by_role_and_label(Role::Button, "Delete").click();
        harness.run_steps(3);
        assert_eq!(harness.state().session.active().unwrap().action_timeline.steps().len(), 1);
        assert_eq!(harness.state().session.active().unwrap().doc.layers.len(), 2);
    }

    #[test]
    fn delete_confirmation_rejects_changed_timeline_or_document() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width": 16, "height": 16})).unwrap();
        app.run("layer.new.layer", json!({"name": "First"})).unwrap();
        let timeline = &app.session.active().unwrap().action_timeline;
        let (document, step, generation) = (app.session.active().unwrap().doc.id, timeline.steps()[0].id, timeline.generation());

        ask_delete(&mut app, document, step, generation, "First");
        ask_delete(&mut app, document, step, generation, "First");
        assert!(app.ui.status_error, "a second prompt must not be silently discarded");
        app.run("layer.new.layer", json!({"name": "Second"})).unwrap();
        let id = crate::dialogs::alerts::prompt_tagged::<PendingDelete>(&app).unwrap();
        crate::dialogs::testing::show(&mut app);
        app.framework.dialogs.get_mut_by_id::<StandardPrompt>(id).unwrap().set_choice(PromptChoice::Proceed);
        let ctx = app.ctx().clone();
        crate::dialogs::confirm(&mut app, &ctx, id).unwrap();
        assert!(app.ui.status_error);
        assert_eq!(app.session.active().unwrap().action_timeline.steps().len(), 2);

        let generation = app.session.active().unwrap().action_timeline.generation();
        ask_delete(&mut app, document, step, generation, "First");
        app.run("file.new", json!({"width": 16, "height": 16})).unwrap();
        app.run("layer.new.layer", json!({"name": "Other document"})).unwrap();
        let id = crate::dialogs::alerts::prompt_tagged::<PendingDelete>(&app).unwrap();
        crate::dialogs::testing::show(&mut app);
        app.framework.dialogs.get_mut_by_id::<StandardPrompt>(id).unwrap().set_choice(PromptChoice::Proceed);
        crate::dialogs::confirm(&mut app, &ctx, id).unwrap();
        assert!(app.ui.status_error);
        assert_eq!(app.session.active().unwrap().action_timeline.steps().len(), 1);
        assert_eq!(app.session.active().unwrap().doc.layers.len(), 2);
    }

    #[test]
    fn double_click_editor_opens_the_saved_smooth_radius_and_replays_after_apply() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width": 16, "height": 16})).unwrap();
        app.run("select.rect", json!({"x": 2, "y": 2, "width": 8, "height": 8})).unwrap();
        app.run("select.modify.smooth", json!({"radius": 4})).unwrap();
        let name = app.session.active().unwrap().action_timeline.steps()[1].label.clone();
        let mut harness = Harness::builder()
            .with_context(app.ctx().clone())
            .with_size(egui::vec2(720.0, 360.0))
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(|ui, app| body(app, ui), app);
        harness.run_steps(3);
        let at = harness.get_by_role_and_label(Role::Button, &format!("2. {name}")).rect().center();
        click(&mut harness, at, egui::PointerButton::Primary);
        assert!(harness.state().ui.action_timeline.editor.is_none());
        assert_eq!(harness.state().session.active().unwrap().action_timeline.cursor(), 2);
        click(&mut harness, at, egui::PointerButton::Primary);
        let app = harness.state_mut();
        let dialog = app.ui.action_timeline.editor.as_ref().expect("the editor opens").dialog;
        let fields = app.framework.dialogs.get_by_id::<HostedParamDialog>(dialog).expect("the Smooth dialog opens").fields();
        assert_eq!(fields.get("radius"), Some(&FieldValue::Number(4.0)));
        assert_eq!(app.session.active().unwrap().action_timeline.cursor(), 1, "the editor works before Smooth");
        confirm(app, dialog, "select.modify.smooth", json!({"radius": 7})).unwrap();

        let timeline = &app.session.active().unwrap().action_timeline;
        assert_eq!(timeline.steps()[1].params["radius"], 7.0);
        assert_eq!(timeline.cursor(), 2);
        assert!(app.ui.action_timeline.editor.is_none());
    }

    #[test]
    fn fill_shortcut_opens_the_full_editor_replays_later_actions_and_cancel_restores_the_end() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width": 16, "height": 16, "background": "transparent"})).unwrap();
        app.run("tools.setColors", json!({"foreground": "#ff0000"})).unwrap();
        app.run("edit.fillForeground", json!({})).unwrap();
        app.run("image.adjustments.invert", json!({})).unwrap();
        let step = app.session.active().unwrap().action_timeline.steps()[0].clone();
        edit(&mut app, 0, &step);
        let dialog = app.ui.action_timeline.editor.as_ref().expect("Fill is a supported editor").dialog;
        crate::dialogs::testing::show(&mut app);
        let fields = app.framework.dialogs.get_by_id::<HostedParamDialog>(dialog).unwrap().fields();
        assert_eq!(step.command.as_deref(), Some("edit.fill"));
        assert_eq!(fields.text("contents"), Some("color"), "the shortcut opens the full Fill form, not the target-only schema");
        assert_eq!(fields.color("color"), Some([1.0, 0.0, 0.0]));
        crate::smart_filter_dialog::tests::set(&mut app, dialog, "color", json!("#00ff00"));
        app.background_jobs = false;
        let ctx = app.ctx().clone();
        let before = app.session.active().unwrap().doc.clone();
        crate::canvas::ensure_filter_preview(&mut app, 0, &ctx).expect("the timeline Fill previews before downstream replay");
        let preview = app.filter_preview.as_ref().unwrap().result.as_ref().unwrap();
        let color = preview.layer(app.session.active().unwrap().active_layer.unwrap()).unwrap().surface().unwrap().rgba(4, 4);
        assert!(color[1] > color[0] && color[1] > color[2], "preview shows this green Fill, not the later Invert: {color:?}");
        assert_eq!(app.session.active().unwrap().doc, before);
        crate::dialogs::testing::confirm(&mut app, dialog).unwrap();
        assert!(app.filter_preview.is_none());
        let st = app.session.active().unwrap();
        assert_eq!(st.action_timeline.steps().len(), 2);
        assert_eq!(st.action_timeline.cursor(), 2);
        assert!(st.action_timeline.steps().iter().all(|step| step.broken.is_none()));
        let color = st.doc.layer(st.active_layer.unwrap()).unwrap().surface().unwrap().rgba(4, 4);
        assert!(color[0] > color[1] && color[2] > color[1], "the later Invert replays over green: {color:?}");
        let (doc, history) = (st.doc.clone(), st.history.current_id());

        let step = st.action_timeline.steps()[0].clone();
        edit(&mut app, 0, &step);
        let dialog = app.ui.action_timeline.editor.as_ref().unwrap().dialog;
        crate::dialogs::testing::show(&mut app);
        crate::smart_filter_dialog::tests::set(&mut app, dialog, "color", json!("#0000ff"));
        crate::canvas::ensure_filter_preview(&mut app, 0, &ctx).expect("the second edit previews too");
        crate::dialogs::testing::cancel(&mut app, dialog).unwrap();
        let st = app.session.active().unwrap();
        assert_eq!(st.action_timeline.cursor(), 2);
        assert_eq!(st.doc, doc);
        assert_eq!(st.history.current_id(), history);
        assert!(app.ui.action_timeline.editor.is_none());
        assert!(app.filter_preview.is_none());
    }

    #[test]
    fn single_clicking_a_selection_activates_its_result_without_rollback_or_extra_steps() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("select.rect", json!({"x": 20, "y": 20, "width": 30, "height": 30})).unwrap();
        app.run("select.modify.smooth", json!({"radius": 2})).unwrap();
        let selection = app.session.active().unwrap().doc.selection.clone();
        app.run("select.deselect", json!({})).unwrap();
        app.run("edit.fill", json!({"contents": "black"})).unwrap();
        let st = app.session.active().unwrap();
        let (document, step, name, cursor, history, doc) = (
            st.doc.id,
            st.action_timeline.steps()[1].id,
            st.action_timeline.steps()[1].label.clone(),
            st.action_timeline.cursor(),
            st.history.current_id(),
            st.doc.clone(),
        );
        let tool = app.ui.tool;
        let mut harness = Harness::builder()
            .with_context(app.ctx().clone())
            .with_size(egui::vec2(720.0, 360.0))
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(|ui, app| body(app, ui), app);
        harness.run_steps(3);
        let label = format!("2. {name}");
        let at = harness.get_by_role_and_label(Role::Button, &label).rect().center();
        for _ in 0..2 {
            harness.run_steps(40);
            click(&mut harness, at, egui::PointerButton::Primary);
            assert_eq!(harness.get_by_role_and_label(Role::Button, &label).accesskit_node().toggled(), Some(egui::accesskit::Toggled::True));
            let app = harness.state();
            let st = app.session.active().unwrap();
            assert_eq!(app.ui.action_timeline.selected, Some((document, step)));
            assert_eq!(st.action_timeline.cursor(), cursor);
            assert_eq!(st.history.current_id(), history);
            let mut expected = (*doc).clone();
            expected.selection = selection.clone();
            assert_eq!(st.doc.as_ref(), &expected, "only the selected region changes; the later fill stays visible");
            assert_eq!(st.action_timeline.steps().len(), cursor);
            assert_eq!(app.ui.tool, tool);
            assert!(app.ui.action_timeline.editor.is_none());
            assert!(app.framework.dialogs.open_dialogs().is_empty());
        }
        harness.run_steps(40);
        click(&mut harness, at, egui::PointerButton::Primary);
        click(&mut harness, at, egui::PointerButton::Primary);
        let dialog = harness.state().ui.action_timeline.editor.as_ref().expect("Smooth opens its editor").dialog;
        crate::dialogs::testing::cancel(harness.state_mut(), dialog).unwrap();
        harness.run_steps(3);
        assert_eq!(harness.state().session.active().unwrap().doc.selection, selection, "cancelling the editor preserves the activated outline");
        harness.state_mut().run("select.deselect", json!({})).unwrap();
        harness.run_steps(3);
        harness.get_by_role_and_label(Role::Button, &label).focus();
        harness.run_steps(2);
        harness.key_press(egui::Key::Space);
        harness.run_steps(3);
        assert_eq!(harness.state().session.active().unwrap().doc.selection, selection, "keyboard activation uses the same selection result");
        let app = harness.state_mut();
        app.run("edit.fill", json!({"contents": "color", "color": "#ff0000"})).unwrap();
        assert_eq!(app.session.active().unwrap().action_timeline.steps().last().unwrap().selection_source, Some(step));
        let rectangle = app.session.active().unwrap().action_timeline.steps()[0].id;
        let reply = app.run("actionTimeline.setParams", json!({"step": rectangle, "params": {"x": 20, "y": 20, "width": 60, "height": 30}})).unwrap();
        assert_eq!(reply["replay"]["complete"], true, "{reply}");
        let st = app.session.active().unwrap();
        let pixels = st.doc.layer(st.active_layer.unwrap()).unwrap().surface().unwrap();
        assert!(
            pixels.rgba(70, 35)[0] > pixels.rgba(90, 90)[0],
            "the later fill follows the selected Smooth action: inside={:?}, outside={:?}",
            pixels.rgba(70, 35),
            pixels.rgba(90, 90),
        );
        harness.run_steps(3);
        click(&mut harness, at, egui::PointerButton::Secondary);
        harness.get_by_role_and_label(Role::MenuItem, "Move Timeline to Here").click();
        harness.run_steps(3);
        assert_eq!(harness.state().session.active().unwrap().action_timeline.cursor(), 2);
    }

    #[test]
    fn double_click_selection_enters_canvas_editing_and_replays_later_actions() {
        use crate::canvas::{ToolEvent, tool_event};

        for ellipse in [false, true] {
            let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
            app.run("file.new", json!({"width": 100, "height": 100, "background": "transparent"})).unwrap();
            app.sync_views();
            app.ui.extras.snap = false;
            app.run("select.rect", json!({"x": 20, "y": 20, "width": 30, "height": 30, "ellipse": ellipse})).unwrap();
            app.run("edit.fill", json!({"contents": "white"})).unwrap();
            app.run("select.modify.smooth", json!({"radius": 2})).unwrap();
            let name = app.session.active().unwrap().action_timeline.steps()[0].label.clone();
            let mut harness = Harness::builder()
                .with_context(app.ctx().clone())
                .with_size(egui::vec2(720.0, 360.0))
                .with_step_dt(1.0 / 60.0)
                .build_ui_state(|ui, app| body(app, ui), app);
            harness.run_steps(3);
            let at = harness.get_by_role_and_label(Role::Button, &format!("1. {name}")).rect().center();
            click(&mut harness, at, egui::PointerButton::Primary);
            assert_eq!(harness.state().session.active().unwrap().action_timeline.cursor(), 3);
            click(&mut harness, at, egui::PointerButton::Primary);
            let app = harness.state_mut();
            assert!(!app.ui.status_error, "{}", app.ui.status);
            assert_eq!(app.session.active().unwrap().action_timeline.cursor(), 1);
            assert_eq!(app.ui.tool, if ellipse { crate::state::Tool::EllipseMarquee } else { crate::state::Tool::RectMarquee });
            assert!(app.framework.dialogs.open_dialogs().is_empty(), "selection editing is on the canvas");
            let modifiers = egui::Modifiers::SHIFT;
            tool_event(app, ToolEvent::Down { x: 45.0, y: 25.0, pressure: 1.0 }, modifiers);
            tool_event(app, ToolEvent::Move { x: 65.0, y: 45.0, pressure: 1.0 }, modifiers);
            tool_event(app, ToolEvent::Up { x: 65.0, y: 45.0 }, modifiers);
            assert!(!app.ui.status_error, "{}", app.ui.status);
            let st = app.session.active().unwrap();
            assert_eq!(st.action_timeline.steps().len(), 3);
            assert_eq!(st.action_timeline.steps()[0].edits.len(), 1);
            assert_eq!(st.action_timeline.steps()[0].edits[0]["mode"], "add");
            assert_eq!(st.action_timeline.cursor(), 3);
            assert!(st.action_timeline.steps().iter().all(|step| step.broken.is_none()));
            let pixels = st.doc.layer(st.active_layer.unwrap()).unwrap().surface().unwrap();
            assert!(pixels.rgba(50, 35)[3] > pixels.rgba(80, 80)[3], "the later Fill follows the expanded selection");
        }
    }

    #[test]
    fn context_edit_selection_then_dragging_keeps_and_replays_smooth() {
        use crate::canvas::{ToolEvent, tool_event};

        for (mods, mode) in [(egui::Modifiers::SHIFT, "add"), (egui::Modifiers::ALT, "subtract")] {
            let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
            app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
            app.sync_views();
            app.ui.extras.snap = false;
            app.run("select.rect", json!({"x": 20, "y": 20, "width": 30, "height": 30})).unwrap();
            app.run("select.modify.smooth", json!({"radius": 2})).unwrap();
            let name = app.session.active().unwrap().action_timeline.steps()[0].label.clone();
            let mut harness = Harness::builder()
                .with_context(app.ctx().clone())
                .with_size(egui::vec2(720.0, 360.0))
                .with_step_dt(1.0 / 60.0)
                .build_ui_state(|ui, app| body(app, ui), app);
            harness.run_steps(3);
            let at = harness.get_by_role_and_label(Role::Button, &format!("1. {name}")).rect().center();
            click(&mut harness, at, egui::PointerButton::Secondary);
            harness.get_by_role_and_label(Role::MenuItem, "Edit Feature").click();
            harness.run_steps(3);
            let app = harness.state_mut();
            assert!(!app.ui.status_error, "{}", app.ui.status);
            assert!(app.ui.status.starts_with("Edit the selection"), "{}", app.ui.status);
            tool_event(app, ToolEvent::Down { x: 45.0, y: 25.0, pressure: 1.0 }, mods);
            tool_event(app, ToolEvent::Move { x: 65.0, y: 45.0, pressure: 1.0 }, mods);
            tool_event(app, ToolEvent::Up { x: 65.0, y: 45.0 }, mods);
            assert!(!app.ui.status_error, "{}", app.ui.status);
            let timeline = &app.session.active().unwrap().action_timeline;
            assert_eq!(timeline.steps().len(), 2);
            assert_eq!(timeline.steps()[1].command.as_deref(), Some("select.modify.smooth"));
            assert_eq!(timeline.steps()[0].edits.len(), 1);
            assert_eq!(timeline.steps()[0].edits[0]["mode"], mode);
            assert_eq!(timeline.cursor(), 2);
        }
    }
}
