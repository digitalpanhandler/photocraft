//! The Action Timeline panel: exact rollback points with replayable action suppression and editing.

use serde_json::json;

use craft::behavior::IconId;
use craft::ui::buttons::IconButton;
use craft::ui::contract::{Entry, Props as _, Show as _};
use craft::ui::dialog::{PromptAnswer, PromptChoice, StandardPrompt};
use craft::ui::menu::Menu;

use super::PhotocraftApp;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Action {
    Edit,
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
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActionTimelineUi {
    selected: Option<(photocraft_doc::DocId, u64)>,
    editor: Option<DialogEdit>,
}

struct PendingDelete {
    document: photocraft_doc::DocId,
    step: u64,
    generation: u64,
}

pub fn body(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    let Some(st) = app.session.active() else {
        ui.centered_and_justified(|ui| ui.label(tl!("Open a document to see its Action Timeline.")));
        return;
    };
    let document = st.doc.id;
    let timeline = st.action_timeline.clone();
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
                let label = format!("{}. {}{state}", position + 1, step.label);
                let icon = match step.command.as_deref() {
                    Some("select.rect") if step.params.get("ellipse").and_then(serde_json::Value::as_bool) == Some(true) => {
                        crate::icons::tool_icon(crate::state::Tool::EllipseMarquee)
                    }
                    Some("select.rect") => crate::icons::tool_icon(crate::state::Tool::RectMarquee),
                    Some(command) if command.starts_with("filter.blur") => IconId::new("droplet"),
                    _ => super::history::step_icon(&step.label),
                };
                ui.push_id(step.id, |ui| {
                    let button = IconButton::new(icon).label(label.clone()).tooltip(label.clone()).selected(selected == Some(step.id)).show(ui);
                    button.response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected == Some(step.id), &label));
                    let rows = [
                        Entry::new(Action::Edit, tl!("Edit Feature").to_owned()),
                        Entry::new(Action::Toggle, if step.enabled { tl!("Suppress Feature") } else { tl!("Unsuppress Feature") }.to_owned()),
                        Entry::new(Action::Move, tl!("Move Timeline to Here").to_owned()),
                        Entry::new(Action::Delete, tl!("Delete Feature").to_owned()),
                    ];
                    let action = Menu::context(label.clone(), &button.response).pick(ui, &rows).picked;
                    if button.clicks > 0 {
                        selected = Some(step.id);
                    }
                    if action == Some(Action::Edit)
                        || (button.clicks >= 2
                            && step
                                .command
                                .as_deref()
                                .is_some_and(|command| command != "select.rect" && crate::actions::runner::has_recorded_editor(app, command)))
                    {
                        edit(app, position, step);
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
    app.ui.action_timeline.selected = selected.map(|step| (document, step));
}

fn ask_delete(app: &mut PhotocraftApp, document: photocraft_doc::DocId, step: u64, generation: u64, label: &str) {
    let question = crate::i18n::fmt(tl!("Delete \"{name}\"? This cannot be undone in the Action Timeline."), &[("name", label)]);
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
    let Some(command) = step.command.as_deref() else {
        app.ui.status = step.unsupported.clone().unwrap_or_else(|| tl!("This action cannot be edited.").to_owned());
        app.ui.status_error = true;
        return;
    };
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
    if run(app, "actionTimeline.select", json!({"position": position})).is_err() {
        return;
    }
    match crate::actions::open_recorded_editor(app, command, &step.params) {
        Ok(dialog) => {
            crate::actions::runner::hold_editor_ok(app, dialog);
            app.ui.action_timeline.editor = Some(DialogEdit { dialog, document, step: step.id, command: command.to_string(), restore });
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
    let result = app.run("actionTimeline.setParams", json!({"step": held.step, "params": params}));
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
    }
    app.filter_preview = None;
}

fn run(app: &mut PhotocraftApp, command: &str, params: serde_json::Value) -> Result<serde_json::Value, String> {
    match app.run(command, params) {
        Ok(_) => {
            app.ui.status = tl!("Action Timeline updated.").to_string();
            app.ui.status_error = false;
            Ok(serde_json::Value::Null)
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

    fn click(harness: &mut Harness<'_, Box<Box<PhotocraftApp>>>, at: egui::Pos2, button: egui::PointerButton) {
        harness.hover_at(at);
        harness.run_steps(1);
        for pressed in [true, false] {
            harness.event(egui::Event::PointerButton { pos: at, button, pressed, modifiers: egui::Modifiers::NONE });
            harness.run_steps(1);
        }
        harness.run_steps(2);
    }

    #[test]
    fn context_menu_suppresses_and_restores_an_action() {
        let mut app = Box::new(PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default()));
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
        let mut app = Box::new(PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default()));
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
    fn clicking_a_feature_only_selects_it_when_no_dialog_exists() {
        let mut app = Box::new(PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default()));
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("select.rect", json!({"x": 20, "y": 20, "width": 30, "height": 30})).unwrap();
        app.run("select.modify.smooth", json!({"radius": 2})).unwrap();
        let st = app.session.active().unwrap();
        let (document, step, name, cursor, history, doc) = (
            st.doc.id,
            st.action_timeline.steps()[0].id,
            st.action_timeline.steps()[0].label.clone(),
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
        let at = harness.get_by_role_and_label(Role::Button, &format!("1. {name}")).rect().center();
        for _ in 0..2 {
            click(&mut harness, at, egui::PointerButton::Primary);
            assert_eq!(harness.get_by_role_and_label(Role::Button, &format!("1. {name}")).accesskit_node().toggled(), Some(egui::accesskit::Toggled::True));
            let app = harness.state();
            let st = app.session.active().unwrap();
            assert_eq!(app.ui.action_timeline.selected, Some((document, step)));
            assert_eq!(st.action_timeline.cursor(), cursor);
            assert_eq!(st.history.current_id(), history);
            assert!(std::sync::Arc::ptr_eq(&st.doc, &doc));
            assert_eq!(app.ui.tool, tool);
            assert!(app.ui.action_timeline.editor.is_none());
            assert!(app.framework.dialogs.open_dialogs().is_empty());
        }
        click(&mut harness, at, egui::PointerButton::Secondary);
        harness.get_by_role_and_label(Role::MenuItem, "Move Timeline to Here").click();
        harness.run_steps(3);
        assert_eq!(harness.state().session.active().unwrap().action_timeline.cursor(), 1);
    }

    #[test]
    fn context_edit_selection_then_dragging_keeps_and_replays_smooth() {
        use crate::canvas::{ToolEvent, tool_event};

        for (mods, mode) in [(egui::Modifiers::SHIFT, "add"), (egui::Modifiers::ALT, "subtract")] {
            let mut app = Box::new(PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default()));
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
