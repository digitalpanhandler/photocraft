//! A per-document, replayable timeline of commands that changed the document.

use std::sync::Arc;

use photocraft_doc::Document;
use photocraft_ops::LayerTarget;
use serde_json::{Value, json};

use crate::commands::CommandSpec;
use crate::{EngineError, Result, Session};

#[derive(Clone, Debug, Default, craft_ui_macros::PlainData)]
pub struct ActionTimeline {
    steps: Vec<ActionTimelineStep>,
    cursor: usize,
    next_id: u64,
    generation: u64,
}

/// One user action, with exact checkpoints and the command needed to replay it.
#[derive(Clone, Debug, craft_ui_macros::PlainData)]
pub struct ActionTimelineStep {
    pub id: u64,
    pub label: String,
    pub command: Option<String>,
    #[plain_data(assume = "JSON values: plain data")]
    pub params: Value,
    /// Additional selection gestures folded into this action, in order.
    #[plain_data(assume = "JSON values: plain data")]
    pub edits: Vec<Value>,
    pub enabled: bool,
    pub unsupported: Option<String>,
    before: Arc<Document>,
    before_layers: LayerTarget,
    after: Arc<Document>,
    after_layers: LayerTarget,
}

impl ActionTimeline {
    pub fn steps(&self) -> &[ActionTimelineStep] {
        &self.steps
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn documents(&self) -> impl Iterator<Item = &Document> {
        self.steps.iter().flat_map(|step| [step.before.as_ref(), step.after.as_ref()])
    }

    pub fn supported(&self, index: usize) -> bool {
        self.steps.get(index).is_some_and(|step| step.command.is_some())
    }

    fn changed(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    fn truncate_branch(&mut self) {
        if self.cursor < self.steps.len() {
            self.steps.truncate(self.cursor);
            self.changed();
        }
    }

    fn record(
        &mut self,
        label: String,
        command: Option<String>,
        params: Value,
        checkpoints: (Arc<Document>, LayerTarget, Arc<Document>, LayerTarget),
        unsupported: Option<String>,
        limit: usize,
    ) {
        self.truncate_branch();
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let (before, before_layers, after, after_layers) = checkpoints;
        self.steps.push(ActionTimelineStep {
            id,
            label,
            command,
            params,
            edits: Vec::new(),
            enabled: true,
            unsupported,
            before,
            before_layers,
            after,
            after_layers,
        });
        let overflow = self.steps.len().saturating_sub(limit.max(1));
        if overflow > 0 {
            self.steps.drain(..overflow);
        }
        self.cursor = self.steps.len();
        self.changed();
    }
}

fn bad(cmd: &str, message: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: cmd.to_string(), msg: message.into() }
}

fn has_document(s: &Session) -> std::result::Result<(), String> {
    s.active().map(|_| ()).ok_or_else(|| "no document open".into())
}

fn index(s: &Session, cmd: &str, p: &Value) -> Result<usize> {
    let Some(st) = s.active() else {
        return Err(EngineError::NoDocument);
    };
    let value = p.get("step").and_then(Value::as_u64).ok_or_else(|| bad(cmd, "`step` must be a step id"))?;
    st.action_timeline.steps.iter().position(|step| step.id == value).ok_or_else(|| bad(cmd, format!("no action timeline step {value}")))
}

/// Record a successful command after its portable action parameters have been prepared.
pub(crate) fn capture(s: &mut Session, command: &str, params: Value, replayable: bool, before: &crate::actions_record::Before) -> Result<()> {
    if s.action_timeline_replaying || command.starts_with("actionTimeline.") || command == "edit.undo" || command == "edit.redo" {
        return Ok(());
    }
    if capture_canvas_edit(s, command, &params)? {
        return Ok(());
    }
    if !before.kept(s) {
        s.action_timeline_edit = None;
    }
    let Some((before_doc, before_layers, before_history)) = before.timeline() else { return Ok(()) };
    let Some(st) = s.active_mut() else { return Ok(()) };
    if st.doc.id != before_doc.id || st.history.current_id() == before_history && Arc::ptr_eq(&st.doc, &before_doc) {
        return Ok(());
    }
    let unsupported = if replayable {
        None
    } else {
        Some(if command.starts_with("edit.purge.") {
            "Purge commands cannot be replayed safely.".to_string()
        } else {
            format!("`{command}` does not provide replayable action parameters.")
        })
    };
    let label = st.history.current_label().to_string();
    let after = st.doc.clone();
    let after_layers = st.layer_target();
    st.action_timeline.record(
        label,
        replayable.then(|| command.to_string()),
        params,
        (before_doc, before_layers, after, after_layers),
        unsupported,
        st.history.max_states,
    );
    Ok(())
}

/// Fold a canvas gesture into the action it was opened to edit.
fn capture_canvas_edit(s: &mut Session, command: &str, params: &Value) -> Result<bool> {
    let Some((document, id)) = s.action_timeline_edit else { return Ok(false) };
    if s.active().is_none_or(|st| st.doc.id != document) {
        s.action_timeline_edit = None;
        return Ok(false);
    }
    let Some(at) = s.active().and_then(|st| st.action_timeline.steps().iter().position(|step| step.id == id)) else {
        s.action_timeline_edit = None;
        return Ok(false);
    };
    let Some(st) = s.active() else {
        s.action_timeline_edit = None;
        return Ok(false);
    };
    let original = &st.action_timeline.steps()[at];
    let selection_action = original.command.as_deref() == Some("select.rect") && command == "select.rect";
    let moving = original.command.as_deref() == Some("select.rect") && command == "select.transformSelection";
    let mut edits = original.edits.clone();
    let replacement = if original.command.as_deref() == Some("select.rect") && command == "select.rect" {
        let replace = params.get("mode").and_then(Value::as_str).is_none_or(|mode| mode == "replace");
        Some(if replace { params.clone() } else { original.params.clone() })
    } else if original.command.as_deref() == Some(command) {
        Some(params.clone())
    } else if moving {
        let mut edited = original.params.clone();
        for shape in std::iter::once(&mut edited).chain(edits.iter_mut()) {
            for (key, delta) in [("x", "dx"), ("y", "dy")] {
                let value = shape.get(key).and_then(Value::as_f64).ok_or_else(|| bad(command, format!("selection has no `{key}`")))?;
                let offset = params.get(delta).and_then(Value::as_f64).ok_or_else(|| bad(command, format!("missing `{delta}`")))?;
                shape[key] = json!(value + offset);
            }
        }
        Some(edited)
    } else {
        return Ok(false);
    };
    let Some(replacement) = replacement else { return Ok(false) };
    let previous = (original.params.clone(), original.edits.clone());
    let Some(st) = s.active_mut() else {
        s.action_timeline_edit = None;
        return Ok(false);
    };
    st.action_timeline.steps[at].params = replacement;
    if moving {
        st.action_timeline.steps[at].edits = edits;
    }
    if selection_action {
        if params.get("mode").and_then(Value::as_str).is_none_or(|mode| mode == "replace") {
            st.action_timeline.steps[at].edits.clear();
        } else {
            st.action_timeline.steps[at].edits.push(params.clone());
        }
    }
    s.action_timeline_edit = None;
    if let Err(error) = recompute_from(s, at, "Action Timeline Canvas Edit") {
        let st = s.active_mut().ok_or(EngineError::NoDocument)?;
        st.action_timeline.steps[at].params = previous.0;
        st.action_timeline.steps[at].edits = previous.1;
        let end = st.action_timeline.steps.len();
        select(s, &json!({"position": end})).map_err(|restore| EngineError::Other(format!("{error}; restoring the timeline also failed: {restore}")))?;
        return Err(error);
    }
    Ok(true)
}

fn restore_checkpoint(s: &mut Session, label: &str, document: Arc<Document>, layers: LayerTarget) -> Result<()> {
    s.edit(label, |doc, active| {
        *doc = document.as_ref().clone();
        *active = layers.active;
        Ok(())
    })?;
    let st = s.active_mut().ok_or(EngineError::NoDocument)?;
    crate::session::restore_target(st, layers);
    Ok(())
}

fn recompute_from(s: &mut Session, start: usize, label: &str) -> Result<()> {
    let (checkpoint, layers, mut steps) = {
        let timeline = &s.active().ok_or(EngineError::NoDocument)?.action_timeline;
        let step = timeline.steps.get(start).ok_or_else(|| bad("actionTimeline.recompute", "invalid timeline step"))?;
        (step.before.clone(), step.before_layers.clone(), timeline.steps.clone())
    };
    for step in &steps[start..] {
        if step.command.is_none() {
            return Err(EngineError::Other(format!("{} cannot be changed because later action `{}` cannot be replayed.", steps[start].label, step.label)));
        }
    }

    let active = s.active.ok_or(EngineError::NoDocument)?;
    let saved = s.docs.get(active).cloned().ok_or(EngineError::NoDocument)?;
    let journal_mark = s.journal.len();
    crate::actions_cmds::begin_document_history(s, label);
    s.action_timeline_replaying = true;
    let result = (|| {
        restore_checkpoint(s, label, checkpoint, layers)?;
        for step in steps.iter_mut().skip(start) {
            let before = s.active().ok_or(EngineError::NoDocument)?.doc.clone();
            let before_layers = s.active().ok_or(EngineError::NoDocument)?.layer_target();
            if step.enabled {
                let command = step.command.as_deref().ok_or_else(|| EngineError::Other(format!("`{}` cannot be replayed", step.label)))?;
                s.execute(command, step.params.clone())?;
                for edit in &step.edits {
                    s.execute(command, edit.clone())?;
                }
            }
            let st = s.active().ok_or(EngineError::NoDocument)?;
            step.before = before;
            step.before_layers = before_layers;
            step.after = st.doc.clone();
            step.after_layers = st.layer_target();
        }
        Ok(())
    })();
    s.action_timeline_replaying = false;
    if result.is_err() {
        *s.docs[active] = saved.into_inner();
        s.journal.truncate(journal_mark);
    } else if let Some(st) = s.active_mut() {
        st.action_timeline.steps = steps;
        st.action_timeline.cursor = st.action_timeline.steps.len();
        st.action_timeline.changed();
    }
    crate::actions_cmds::finish_document_history(s);
    result
}

fn select(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "actionTimeline.select";
    let position = p.get("position").and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok()).ok_or_else(|| bad(CMD, "`position` must be a number"))?;
    let (document, layers) = {
        let timeline = &s.active().ok_or(EngineError::NoDocument)?.action_timeline;
        if position > timeline.steps.len() {
            return Err(bad(CMD, format!("`position` must be at most {}", timeline.steps.len())));
        }
        if position == 0 {
            let first = timeline.steps.first().ok_or_else(|| bad(CMD, "the timeline is empty"))?;
            (first.before.clone(), first.before_layers.clone())
        } else {
            let step = &timeline.steps[position - 1];
            (step.after.clone(), step.after_layers.clone())
        }
    };
    crate::actions_cmds::begin_document_history(s, "Action Timeline Rollback");
    s.action_timeline_replaying = true;
    let result = restore_checkpoint(s, "Action Timeline Rollback", document, layers);
    s.action_timeline_replaying = false;
    if result.is_ok()
        && let Some(st) = s.active_mut()
    {
        st.action_timeline.cursor = position;
        st.action_timeline.changed();
    }
    if result.is_ok() {
        s.action_timeline_edit = None;
    }
    crate::actions_cmds::finish_document_history(s);
    result.map(|()| json!({ "position": position }))
}

fn set_enabled(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "actionTimeline.setEnabled";
    let at = index(s, CMD, p)?;
    let enabled = p.get("enabled").and_then(Value::as_bool).ok_or_else(|| bad(CMD, "`enabled` must be a boolean"))?;
    let supported = s.active().ok_or(EngineError::NoDocument)?.action_timeline.supported(at);
    if !supported {
        return Err(bad(CMD, "this action cannot be replayed or suppressed"));
    }
    let id = s.active().ok_or(EngineError::NoDocument)?.action_timeline.steps[at].id;
    let previous = s.active().ok_or(EngineError::NoDocument)?.action_timeline.steps[at].enabled;
    s.active_mut().ok_or(EngineError::NoDocument)?.action_timeline.steps[at].enabled = enabled;
    if let Err(error) = recompute_from(s, at, "Action Timeline Suppression") {
        if let Some(st) = s.active_mut() {
            st.action_timeline.steps[at].enabled = previous;
            st.action_timeline.changed();
        }
        return Err(error);
    }
    Ok(json!({ "step": id, "enabled": enabled }))
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "actionTimeline.delete";
    let at = index(s, CMD, p)?;
    let id = s.active().ok_or(EngineError::NoDocument)?.action_timeline.steps[at].id;
    set_enabled(s, &json!({"step": id, "enabled": false}))?;
    let timeline = &mut s.active_mut().ok_or(EngineError::NoDocument)?.action_timeline;
    timeline.steps.remove(at);
    timeline.cursor = timeline.steps.len();
    timeline.changed();
    s.action_timeline_edit = None;
    Ok(json!({"step": id}))
}

fn set_params(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "actionTimeline.setParams";
    let at = index(s, CMD, p)?;
    let params = p.get("params").cloned().ok_or_else(|| bad(CMD, "`params` is required"))?;
    let supported = s.active().ok_or(EngineError::NoDocument)?.action_timeline.supported(at);
    if !supported {
        return Err(bad(CMD, "this action cannot be replayed with edited parameters"));
    }
    let id = s.active().ok_or(EngineError::NoDocument)?.action_timeline.steps[at].id;
    let previous = s.active().ok_or(EngineError::NoDocument)?.action_timeline.steps[at].params.clone();
    s.active_mut().ok_or(EngineError::NoDocument)?.action_timeline.steps[at].params = params.clone();
    if let Err(error) = recompute_from(s, at, "Action Timeline Edit") {
        if let Some(st) = s.active_mut() {
            st.action_timeline.steps[at].params = previous;
            st.action_timeline.changed();
        }
        return Err(error);
    }
    Ok(json!({ "step": id, "params": params }))
}

fn list(s: &mut Session, _: &Value) -> Result<Value> {
    let timeline = &s.active().ok_or(EngineError::NoDocument)?.action_timeline;
    let steps: Vec<_> = timeline
        .steps
        .iter()
        .enumerate()
        .map(|(position, step)| {
            json!({
                "position": position,
                "step": step.id,
                "label": step.label,
                "command": step.command,
                "params": step.params,
                "edits": step.edits,
                "enabled": step.enabled,
                "replayable": step.command.is_some(),
                "unsupported": step.unsupported,
                "current": timeline.cursor == position + 1,
            })
        })
        .collect();
    Ok(json!({ "cursor": timeline.cursor, "steps": steps }))
}

fn begin_edit(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "actionTimeline.beginEdit";
    let at = index(s, CMD, p)?;
    if !s.active().ok_or(EngineError::NoDocument)?.action_timeline.supported(at) {
        return Err(bad(CMD, "this action has no replayable command"));
    }
    if !s.active().ok_or(EngineError::NoDocument)?.action_timeline.steps()[at].enabled {
        return Err(bad(CMD, "restore this suppressed action before editing it on the canvas"));
    }
    let id = s.active().ok_or(EngineError::NoDocument)?.action_timeline.steps()[at].id;
    select(s, &json!({"position": at + 1}))?;
    let document = s.active().ok_or(EngineError::NoDocument)?.doc.id;
    s.action_timeline_edit = Some((document, id));
    Ok(json!({"step": id, "position": at}))
}

fn cancel_edit(s: &mut Session, _: &Value) -> Result<Value> {
    let Some((document, id)) = s.action_timeline_edit.take() else { return Ok(json!({})) };
    if s.active().is_none_or(|st| st.doc.id != document) {
        return Err(bad("actionTimeline.cancelEdit", "the edited document is no longer active"));
    }
    let end = s.active().ok_or(EngineError::NoDocument)?.action_timeline.steps().len();
    select(s, &json!({"position": end}))?;
    Ok(json!({"step": id}))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "actionTimeline.beginEdit",
            label: "Edit Action Timeline on Canvas",
            menu: &[],
            shortcut: None,
            params: r#"{"step":id} → {step,position}: roll before one action and fold the next compatible canvas gesture into it"#,
            enabled: has_document,
            run: begin_edit,
            journal: false,
        },
        CommandSpec {
            id: "actionTimeline.cancelEdit",
            label: "Cancel Action Timeline Canvas Edit",
            menu: &[],
            shortcut: None,
            params: "{} → {step?}: restore the end of the original timeline",
            enabled: has_document,
            run: cancel_edit,
            journal: false,
        },
        CommandSpec {
            id: "actionTimeline.delete",
            label: "Delete Action Timeline Step",
            menu: &[],
            shortcut: None,
            params: r#"{"step":id} → {step}: remove one action and recompute later actions"#,
            enabled: has_document,
            run: delete,
            journal: false,
        },
        CommandSpec {
            id: "actionTimeline.list",
            label: "List Action Timeline",
            menu: &[],
            shortcut: None,
            params: "{} → {cursor,steps}: the current rollback position and each action's replay state",
            enabled: has_document,
            run: list,
            journal: false,
        },
        CommandSpec {
            id: "actionTimeline.select",
            label: "Roll Back Action Timeline",
            menu: &[],
            shortcut: None,
            params: r#"{"position":index} → {position}: restore the exact document state after this many actions"#,
            enabled: has_document,
            run: select,
            journal: false,
        },
        CommandSpec {
            id: "actionTimeline.setEnabled",
            label: "Suppress Action Timeline Step",
            menu: &[],
            shortcut: None,
            params: r#"{"step":id,"enabled":bool} → {step,enabled}: suppress or restore one replayable action and recompute later actions"#,
            enabled: has_document,
            run: set_enabled,
            journal: false,
        },
        CommandSpec {
            id: "actionTimeline.setParams",
            label: "Edit Action Timeline Parameters",
            menu: &[],
            shortcut: None,
            params: r#"{"step":id,"params":object} → {step,params}: replace a replayable action's parameters and recompute later actions"#,
            enabled: has_document,
            run: set_params,
            journal: false,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        crate::install().unwrap();
        let mut session = Session::new();
        session.execute("file.new", json!({"width": 16, "height": 16})).unwrap();
        session
    }

    fn layer_names(session: &Session) -> Vec<String> {
        session.active().unwrap().doc.layers.iter().map(|layer| layer.name.clone()).collect()
    }

    #[test]
    fn suppressing_an_action_replays_the_later_actions_without_it() {
        let mut session = session();
        session.execute("layer.new.layer", json!({"name": "First"})).unwrap();
        session.execute("layer.new.layer", json!({"name": "Second"})).unwrap();
        let timeline = &session.active().unwrap().action_timeline;
        assert_eq!(timeline.steps().len(), 2);
        let second = timeline.steps()[1].id;

        session.execute("actionTimeline.setEnabled", json!({"step": second, "enabled": false})).unwrap();

        assert_eq!(layer_names(&session), ["Background", "First"]);
        assert!(!session.active().unwrap().action_timeline.steps()[1].enabled);
    }

    #[test]
    fn rollback_and_a_new_edit_replace_the_later_branch() {
        let mut session = session();
        session.execute("layer.new.layer", json!({"name": "First"})).unwrap();
        session.execute("layer.new.layer", json!({"name": "Second"})).unwrap();

        session.execute("actionTimeline.select", json!({"position": 1})).unwrap();
        assert_eq!(layer_names(&session), ["Background", "First"]);
        session.execute("layer.new.layer", json!({"name": "Branch"})).unwrap();

        let timeline = &session.active().unwrap().action_timeline;
        assert_eq!(timeline.steps().len(), 2);
        assert_eq!(timeline.cursor(), 2);
        assert_eq!(layer_names(&session), ["Background", "First", "Branch"]);
    }

    #[test]
    fn editing_an_earlier_action_recomputes_its_checkpoint() {
        let mut session = session();
        session.execute("layer.new.layer", json!({"name": "First"})).unwrap();
        session.execute("layer.new.layer", json!({"name": "Second"})).unwrap();
        let first = session.active().unwrap().action_timeline.steps()[0].id;

        session.execute("actionTimeline.setParams", json!({"step": first, "params": {"name": "Edited"}})).unwrap();
        session.execute("actionTimeline.select", json!({"position": 1})).unwrap();

        assert_eq!(layer_names(&session), ["Background", "Edited"]);
    }

    #[test]
    fn an_unreplayable_later_action_blocks_and_reverts_suppression() {
        let mut session = session();
        session.execute("layer.new.layer", json!({"name": "First"})).unwrap();
        session.execute("layer.new.layer", json!({"name": "Second"})).unwrap();
        {
            let steps = &mut session.active_mut().unwrap().action_timeline.steps;
            steps[1].command = None;
            steps[1].unsupported = Some("the import has no replay parameters".into());
        }
        let first = session.active().unwrap().action_timeline.steps[0].id;

        let result = session.execute("actionTimeline.setEnabled", json!({"step": first, "enabled": false}));

        assert!(result.is_err());
        assert!(session.active().unwrap().action_timeline.steps[0].enabled);
        assert_eq!(layer_names(&session), ["Background", "First", "Second"]);
    }

    #[test]
    fn a_failed_parameter_replay_restores_the_old_action_and_document() {
        let mut session = session();
        session.execute("layer.new.layer", json!({"name": "First"})).unwrap();
        let first = session.active().unwrap().action_timeline.steps[0].id;
        let previous = session.active().unwrap().action_timeline.steps[0].params.clone();

        let result = session.execute("actionTimeline.setParams", json!({"step": first, "params": {"name": 4}}));

        assert!(result.is_err());
        assert_eq!(session.active().unwrap().action_timeline.steps[0].params, previous);
        assert_eq!(layer_names(&session), ["Background", "First"]);
    }

    #[test]
    fn moving_a_marquee_edit_changes_the_original_action_and_replays_later_steps() {
        let mut session = session();
        session.execute("select.rect", json!({"x": 2, "y": 2, "width": 4, "height": 4})).unwrap();
        session.execute("select.modify.smooth", json!({"radius": 1})).unwrap();
        let marquee = session.active().unwrap().action_timeline.steps()[0].id;

        session.execute("actionTimeline.beginEdit", json!({"step": marquee})).unwrap();
        session.execute("select.transformSelection", json!({"dx": 3, "dy": 2})).unwrap();

        let timeline = &session.active().unwrap().action_timeline;
        assert_eq!(timeline.steps().len(), 2);
        assert_eq!(timeline.steps()[0].params["x"], 5.0);
        assert_eq!(timeline.steps()[0].params["y"], 4.0);
        assert_eq!(timeline.cursor(), 2);
    }

    #[test]
    fn a_suppressed_selection_cannot_start_canvas_editing() {
        let mut session = session();
        session.execute("select.rect", json!({"x": 2, "y": 2, "width": 4, "height": 4})).unwrap();
        let marquee = session.active().unwrap().action_timeline.steps()[0].id;
        session.execute("actionTimeline.setEnabled", json!({"step": marquee, "enabled": false})).unwrap();
        assert!(session.execute("actionTimeline.beginEdit", json!({"step": marquee})).is_err());
    }

    #[test]
    fn selection_add_and_subtract_are_folded_into_the_original_action() {
        let mut session = session();
        session.execute("select.rect", json!({"x": 2, "y": 2, "width": 4, "height": 4, "mode": "replace"})).unwrap();
        session.execute("select.modify.smooth", json!({"radius": 1})).unwrap();
        let marquee = session.active().unwrap().action_timeline.steps()[0].id;

        session.execute("actionTimeline.beginEdit", json!({"step": marquee})).unwrap();
        session.execute("select.rect", json!({"x": 4, "y": 2, "width": 4, "height": 4, "mode": "add"})).unwrap();
        session.execute("actionTimeline.beginEdit", json!({"step": marquee})).unwrap();
        session.execute("select.rect", json!({"x": 3, "y": 2, "width": 1, "height": 4, "mode": "subtract"})).unwrap();

        let timeline = &session.active().unwrap().action_timeline;
        assert_eq!(timeline.steps().len(), 2);
        assert_eq!(timeline.steps()[0].edits.len(), 2);
        assert_eq!(timeline.steps()[0].edits[0]["mode"], "add");
        assert_eq!(timeline.steps()[0].edits[1]["mode"], "subtract");
        assert_eq!(timeline.cursor(), 2);

        session.execute("actionTimeline.select", json!({"position": 1})).unwrap();
        let mask = session.active().unwrap().doc.selection.as_ref().unwrap();
        assert!(mask.sample_channel(2, 3, 0) > 0.5);
        assert!(mask.sample_channel(3, 3, 0) < 0.5);
        assert!(mask.sample_channel(6, 3, 0) > 0.5);

        session.execute("actionTimeline.beginEdit", json!({"step": marquee})).unwrap();
        session.execute("select.rect", json!({"x": 9, "y": 9, "width": 3, "height": 3, "mode": "replace"})).unwrap();
        session.execute("actionTimeline.select", json!({"position": 1})).unwrap();
        let st = session.active().unwrap();
        let mask = st.doc.selection.as_ref().unwrap();
        assert!(mask.sample_channel(10, 10, 0) > 0.5);
        assert!(mask.sample_channel(2, 3, 0) < 0.5);
        assert!(st.action_timeline.steps()[0].edits.is_empty());
    }

    #[test]
    fn moving_a_compound_selection_moves_every_gesture_and_replays_later_actions() {
        let mut session = session();
        session.execute("select.rect", json!({"x": 1, "y": 1, "width": 3, "height": 3})).unwrap();
        session.execute("layer.new.layer", json!({"name": "Later"})).unwrap();
        let marquee = session.active().unwrap().action_timeline.steps()[0].id;
        session.execute("actionTimeline.beginEdit", json!({"step": marquee})).unwrap();
        session.execute("select.rect", json!({"x": 5, "y": 1, "width": 3, "height": 3, "mode": "add"})).unwrap();
        session.execute("actionTimeline.beginEdit", json!({"step": marquee})).unwrap();
        session.execute("select.transformSelection", json!({"dx": 2, "dy": 3})).unwrap();

        let mask = session.active().unwrap().doc.selection.as_ref().unwrap();
        assert!(mask.sample_channel(3, 4, 0) > 0.5);
        assert!(mask.sample_channel(7, 4, 0) > 0.5);
        assert!(mask.sample_channel(1, 1, 0) < 0.5);
        assert_eq!(layer_names(&session), ["Background", "Later"]);
    }

    #[test]
    fn failed_canvas_replay_reports_the_error_and_restores_the_original_result() {
        let mut session = session();
        session.execute("select.rect", json!({"x": 1, "y": 1, "width": 3, "height": 3})).unwrap();
        session.execute("layer.new.layer", json!({"name": "Later"})).unwrap();
        let marquee = session.active().unwrap().action_timeline.steps()[0].id;
        session.active_mut().unwrap().action_timeline.steps[1].command = None;
        session.execute("actionTimeline.beginEdit", json!({"step": marquee})).unwrap();

        assert!(session.execute("select.transformSelection", json!({"dx": 2, "dy": 3})).is_err());
        let st = session.active().unwrap();
        assert_eq!(st.action_timeline.cursor(), 2);
        assert_eq!(st.action_timeline.steps()[0].params["x"], 1);
        assert!(st.doc.selection.as_ref().unwrap().sample_channel(1, 1, 0) > 0.5);
        assert_eq!(layer_names(&session), ["Background", "Later"]);
    }

    #[test]
    fn deleting_an_action_replays_later_actions_and_is_not_suppression() {
        let mut session = session();
        session.execute("layer.new.layer", json!({"name": "First"})).unwrap();
        session.execute("layer.new.layer", json!({"name": "Later"})).unwrap();
        let first = session.active().unwrap().action_timeline.steps()[0].id;
        session.execute("actionTimeline.delete", json!({"step": first})).unwrap();
        assert_eq!(layer_names(&session), ["Background", "Later"]);
        assert_eq!(session.active().unwrap().action_timeline.steps().len(), 1);
        assert!(session.execute("actionTimeline.setEnabled", json!({"step": first, "enabled": true})).is_err());
    }

    #[test]
    fn deleting_an_action_is_atomic_when_a_later_action_cannot_replay() {
        let mut session = session();
        session.execute("layer.new.layer", json!({"name": "First"})).unwrap();
        session.execute("layer.new.layer", json!({"name": "Later"})).unwrap();
        let first = session.active().unwrap().action_timeline.steps()[0].id;
        session.active_mut().unwrap().action_timeline.steps[1].command = None;
        assert!(session.execute("actionTimeline.delete", json!({"step": first})).is_err());
        assert_eq!(layer_names(&session), ["Background", "First", "Later"]);
        assert_eq!(session.active().unwrap().action_timeline.steps().len(), 2);
        assert!(session.active().unwrap().action_timeline.steps()[0].enabled);
    }
}
