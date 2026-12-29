//! A per-document, replayable timeline of commands that changed the document.

use std::sync::Arc;

use photocraft_doc::{Document, LayerContent};
use photocraft_ops::LayerTarget;
use serde_json::{Value, json};

use crate::commands::CommandSpec;
use crate::{EngineError, Result, Session};

#[derive(Clone, Debug, Default, craft_ui_macros::PlainData)]
pub struct ActionTimeline {
    steps: Arc<Vec<ActionTimelineStep>>,
    cursor: usize,
    next_id: u64,
    generation: u64,
    selection_source: Option<u64>,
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
    /// Why this action was not evaluated in the latest replay.
    pub broken: Option<String>,
    pub selection_source: Option<u64>,
    sketch_text: Option<photocraft_doc::sketch::SketchText>,
    before: Arc<Document>,
    before_layers: LayerTarget,
    after: Arc<Document>,
    after_layers: LayerTarget,
}

impl ActionTimelineStep {
    fn is_sketch_geometry(&self) -> bool {
        self.command.as_deref().is_some_and(|command| {
            command.starts_with("sketch.")
                && !matches!(command, "sketch.selection" | "sketch.finish" | "sketch.list" | "sketch.rename" | "sketch.setVisible" | "sketch.reorder")
        })
    }

    fn changes_selection(&self) -> bool {
        self.command.as_deref().is_some_and(|command| command.starts_with("select.") || matches!(command, "sketch.selection" | "sketch.finish"))
    }

    fn selection_output_source(&self) -> Option<u64> {
        if matches!(self.command.as_deref(), Some("sketch.selection" | "sketch.finish")) {
            return Some(self.id);
        }
        self.selection_source.map(|source| {
            if self.changes_selection() || self.before.selection != self.after.selection || self.before.bounds() != self.after.bounds() {
                self.id
            } else {
                source
            }
        })
    }

    pub fn is_selection_action(&self) -> bool {
        let Some(command) = self.command.as_deref() else { return false };
        if command.starts_with("select.") || matches!(command, "sketch.selection" | "sketch.finish") {
            return true;
        }
        if !self.is_sketch_geometry() {
            return false;
        }
        let Some(id) = self.params.get("sketch").and_then(Value::as_str) else { return false };
        crate::sketch::find(&self.after, id).and_then(|sketch| crate::sketch::path(sketch).map_err(|message| bad(command, message))).is_ok()
    }

    pub fn selection_was_active(&self) -> bool {
        self.before.selection.is_some()
    }

    pub fn sketch_output(&self) -> Option<&photocraft_doc::sketch::Sketch> {
        let id = self.params.get("sketch")?.as_str()?;
        self.after.sketches.iter().find(|sketch| sketch.id == id)
    }
}

pub fn canvas_editing(session: &Session) -> bool {
    session.action_timeline_edit.is_some()
}

impl ActionTimeline {
    fn saved(&self, layers: LayerTarget) -> photocraft_doc::action_timeline::SavedTimeline {
        use photocraft_doc::action_timeline::{SavedAction, SavedLayers, SavedStep, SavedTimeline, VERSION};
        let target = |layers: &LayerTarget| SavedLayers { active: layers.active, selected: layers.selected.clone() };
        SavedTimeline {
            version: VERSION,
            cursor: self.cursor,
            next_id: self.next_id,
            selection_source: self.selection_source,
            layers: target(&layers),
            steps: self
                .steps
                .iter()
                .map(|step| SavedStep {
                    action: SavedAction {
                        id: step.id,
                        label: step.label.clone(),
                        command: step.command.clone(),
                        params: step.params.clone(),
                        edits: step.edits.clone(),
                        enabled: step.enabled,
                        unsupported: step.unsupported.clone().or_else(|| persistence_limitation(step.command.as_deref(), &step.params, &step.before)),
                        broken: step.broken.clone(),
                        selection_source: step.selection_source,
                        sketch_text: step.sketch_text.clone(),
                        before_layers: target(&step.before_layers),
                        after_layers: target(&step.after_layers),
                    },
                    before: step.before.clone(),
                    after: step.after.clone(),
                })
                .collect(),
        }
    }

    pub(crate) fn from_saved(saved: &photocraft_doc::action_timeline::SavedTimeline, id: photocraft_doc::DocId) -> Self {
        let target = |layers: &photocraft_doc::action_timeline::SavedLayers| LayerTarget { active: layers.active, selected: layers.selected.clone() };
        let checkpoint = |doc: &Arc<Document>| {
            let mut doc = doc.clone();
            if doc.id != id {
                Arc::make_mut(&mut doc).id = id;
            }
            doc
        };
        Self {
            cursor: saved.cursor,
            next_id: saved.next_id,
            generation: 1,
            selection_source: saved.selection_source,
            steps: Arc::new(
                saved
                    .steps
                    .iter()
                    .map(|step| ActionTimelineStep {
                        id: step.action.id,
                        label: step.action.label.clone(),
                        command: step.action.command.clone(),
                        params: step.action.params.clone(),
                        edits: step.action.edits.clone(),
                        enabled: step.action.enabled,
                        unsupported: step
                            .action
                            .unsupported
                            .clone()
                            .or_else(|| persistence_limitation(step.action.command.as_deref(), &step.action.params, &step.before)),
                        broken: step.action.broken.clone(),
                        selection_source: step.action.selection_source,
                        sketch_text: step.action.sketch_text.clone(),
                        before: checkpoint(&step.before),
                        after: checkpoint(&step.after),
                        before_layers: target(&step.action.before_layers),
                        after_layers: target(&step.action.after_layers),
                    })
                    .collect(),
            ),
        }
    }

    pub fn steps(&self) -> &[ActionTimelineStep] {
        &self.steps
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn selection_source(&self) -> Option<u64> {
        self.selection_source
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn documents(&self) -> impl Iterator<Item = &Document> {
        self.steps.iter().flat_map(|step| [step.before.as_ref(), step.after.as_ref()])
    }

    pub fn supported(&self, index: usize) -> bool {
        self.steps.get(index).is_some_and(|step| step.command.is_some() && step.unsupported.is_none())
    }

    fn changed(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    fn steps_mut(&mut self) -> &mut Vec<ActionTimelineStep> {
        Arc::make_mut(&mut self.steps)
    }

    fn trim(&mut self, limit: usize) {
        let overflow = self.steps.len().saturating_sub(limit.max(1));
        if overflow > 0 {
            let discarded: std::collections::HashSet<_> = self.steps[..overflow].iter().map(|step| step.id).collect();
            self.steps_mut().drain(..overflow);
            self.cursor = self.cursor.saturating_sub(overflow);
            for step in self.steps_mut() {
                if step.selection_source.is_some_and(|id| discarded.contains(&id)) {
                    step.unsupported =
                        Some("The selection source is no longer in the retained Action Timeline. Only this action's checkpoint is available.".into());
                }
            }
            self.selection_source = self.selection_source.filter(|id| !discarded.contains(id));
        }
    }

    fn record(
        &mut self,
        label: String,
        command: Option<String>,
        params: Value,
        checkpoints: (Arc<Document>, LayerTarget, Arc<Document>, LayerTarget),
        unsupported: Option<String>,
    ) {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let (before, before_layers, after, after_layers) = checkpoints;
        let sketch_text = if command.as_deref() == Some("sketch.text") {
            params["sketch"]
                .as_str()
                .and_then(|id| after.sketches.iter().find(|sketch| sketch.id == id))
                .and_then(|sketch| params["textId"].as_u64().and_then(|id| sketch.texts.iter().find(|text| text.id == id)))
                .cloned()
        } else {
            None
        };
        let at = self.cursor;
        let selection_source = self.selection_source.filter(|_| {
            !command.as_deref().is_some_and(|command| command.starts_with("sketch."))
                && command.as_deref() != Some("select.all")
                && !(command.as_deref() == Some("select.rect") && params.get("mode").and_then(Value::as_str).is_none_or(|mode| mode == "replace"))
        });
        self.steps_mut().insert(
            at,
            ActionTimelineStep {
                id,
                label,
                command,
                params,
                edits: Vec::new(),
                enabled: true,
                unsupported,
                broken: None,
                selection_source,
                sketch_text,
                before,
                before_layers,
                after,
                after_layers,
            },
        );
        if self.selection_source.is_some() || matches!(self.steps[at].command.as_deref(), Some("sketch.selection" | "sketch.finish")) {
            let step = &self.steps[at];
            self.selection_source = if step.changes_selection() || step.before.selection != step.after.selection || step.before.bounds() != step.after.bounds()
            {
                Some(id)
            } else if step.is_sketch_geometry() {
                self.selection_source
            } else {
                selection_source
            };
        }
        self.cursor = at + 1;
        self.changed();
    }
}

impl crate::DocState {
    /// A native-save/recovery snapshot, not an edit or a timeline checkpoint.
    pub fn save_snapshot(&self) -> Arc<Document> {
        if self.action_timeline.steps.is_empty() {
            return self.doc.clone();
        }
        let mut doc = (*self.doc).clone();
        doc.action_timeline = Some(Arc::new(self.action_timeline.saved(self.layer_target())));
        Arc::new(doc)
    }
}

pub(crate) fn restore_saved(st: &mut crate::DocState, saved: Option<&photocraft_doc::action_timeline::SavedTimeline>) {
    let generation = st.action_timeline.generation.wrapping_add(1);
    st.action_timeline = saved.map_or_else(Default::default, |saved| ActionTimeline::from_saved(saved, st.doc.id));
    st.action_timeline.generation = generation;
    if let Some(saved) = saved {
        crate::session::restore_target(st, LayerTarget { active: saved.layers.active, selected: saved.layers.selected.clone() });
    }
}

fn persistence_limitation(command: Option<&str>, params: &Value, before: &Document) -> Option<String> {
    let command = command?;
    let portable = command.starts_with("select.")
        || command.starts_with("sketch.")
        || command.starts_with("filter.")
        || command.starts_with("image.adjustments.")
        || command.starts_with("image.mode.")
        || command.starts_with("image.imageRotation.")
        || command.starts_with("layer.newFillLayer.")
        || command.starts_with("layer.newAdjustmentLayer.")
        || matches!(command, "edit.fill" | "edit.clear" | "layer.new.layer" | "layer.new.group" | "layer.setProps" | "layer.delete" | "layer.duplicate");
    if !portable || crate::commands::find(command).is_none() {
        return Some("This action is checkpoint-only after reopening; portable replay is not supported for this command.".into());
    }
    if command == "edit.fill" {
        match params.get("contents").and_then(Value::as_str) {
            None | Some("foreground" | "background") => {
                return Some("This action uses session toolbox colors. Saved checkpoints remain available, but portable replay is unavailable.".into());
            }
            Some("history") => {
                return Some(
                    "History Fill's source is session-only. Saved checkpoints remain available, but this action cannot replay after reopening.".into(),
                );
            }
            Some("pattern") => {
                let id = params.get("pattern").and_then(Value::as_str).unwrap_or("");
                let name = params.get("patternName").and_then(Value::as_str).unwrap_or(id);
                if photocraft_doc::pattern::find(&before.patterns, id, name).is_none() {
                    return Some(
                        "This pattern is not embedded in the document. Saved checkpoints remain available, but this action cannot replay after reopening."
                            .into(),
                    );
                }
            }
            _ => {}
        }
    }
    None
}

/// Timeline versions keyed by ordinary document-history states, never by other history snapshots.
#[derive(Clone, Debug, Default, craft_ui_macros::PlainData)]
pub(crate) struct TimelineHistory(Vec<(u64, ActionTimeline)>);

impl TimelineHistory {
    pub(crate) fn remember(&mut self, id: u64, timeline: ActionTimeline) {
        if let Some((_, saved)) = self.0.iter_mut().find(|(state, _)| *state == id) {
            *saved = timeline;
        } else {
            self.0.push((id, timeline));
        }
    }

    pub(crate) fn retain(&mut self, history: &photocraft_ops::History) {
        let ids: std::collections::HashSet<_> = history.kept_ids().collect();
        self.0.retain(|(id, _)| ids.contains(id));
    }

    pub(crate) fn documents(&self) -> impl Iterator<Item = &Document> {
        self.0.iter().flat_map(|(_, timeline)| timeline.documents())
    }
}

pub(crate) fn restore_history(st: &mut crate::DocState) {
    if let Some((_, saved)) = st.timeline_history.0.iter().find(|(id, _)| *id == st.history.current_id()) {
        let next_id = st.action_timeline.next_id.max(saved.next_id);
        let generation = st.action_timeline.generation.wrapping_add(1);
        st.action_timeline = saved.clone();
        st.action_timeline.next_id = next_id;
        st.action_timeline.generation = generation;
    }
}

pub(crate) fn purge(st: &mut crate::DocState) {
    let timeline = &mut st.action_timeline;
    let next_id = timeline.next_id;
    let generation = timeline.generation.wrapping_add(1);
    *timeline = ActionTimeline { next_id, generation, ..Default::default() };
    st.timeline_history = Default::default();
}

/// Rollback browsing is not an edit; history must retain the evaluated image for Redo.
pub(crate) fn prepare_history_move(st: &mut crate::DocState) {
    if let Some((_, saved)) = st.timeline_history.0.iter().find(|(id, _)| *id == st.history.current_id())
        && st.action_timeline.cursor != saved.cursor
    {
        let checkpoint = if saved.cursor == 0 {
            saved.steps.first().map(|step| (step.before.clone(), step.before_layers.clone()))
        } else {
            saved.steps.get(saved.cursor - 1).map(|step| (step.after.clone(), step.after_layers.clone()))
        };
        if let Some((doc, layers)) = checkpoint {
            let keep_clean = st.keeps_clean(&doc);
            *st.doc_mut() = doc;
            crate::session::restore_target(st, layers);
            st.finish_history_move(false, keep_clean, None);
        }
    }
}

fn bad(cmd: &str, message: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: cmd.to_string(), msg: message.into() }
}

fn has_document(s: &Session) -> std::result::Result<(), String> {
    s.active().map(|_| ()).ok_or_else(|| "no document open".into())
}

fn can_modify(s: &Session) -> std::result::Result<(), String> {
    has_document(s)?;
    match s.job_conflict("actionTimeline.select", true) {
        Some(why) => Err(why),
        None => Ok(()),
    }
}

fn can_activate_selection(s: &Session) -> std::result::Result<(), String> {
    can_modify(s)?;
    if s.active().is_some_and(|st| crate::float_cmds::floating(st).is_some()) {
        return Err("place or cancel the floating selection before activating a timeline selection".into());
    }
    Ok(())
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
    if s.action_timeline_replaying
        || matches!(
            command,
            "edit.undo"
                | "edit.redo"
                | "edit.toggleLastState"
                | "history.undo"
                | "history.redo"
                | "history.stepForward"
                | "history.stepBackward"
                | "history.deleteState"
                | "edit.purge.undo"
                | "edit.purge.histories"
                | "edit.purge.all"
        )
    {
        return Ok(());
    }
    capture_step(s, command, params, replayable, before)?;
    if !matches!(command, "actionTimeline.select" | "actionTimeline.beginEdit" | "actionTimeline.cancelEdit")
        && let Some((doc, _, id)) = before.timeline()
        && let Some(st) = s.active()
        && st.doc.id == doc.id
        && let Some(timeline) = before.action_timeline()
        && (id != st.history.current_id() || timeline.generation != st.action_timeline.generation)
    {
        let st = s.active_mut().ok_or(EngineError::NoDocument)?;
        if id != st.history.current_id() {
            st.timeline_history.remember(id, timeline.clone());
        }
        st.timeline_history.remember(st.history.current_id(), st.action_timeline.clone());
        st.trim_history();
    }
    Ok(())
}

fn capture_step(s: &mut Session, command: &str, params: Value, replayable: bool, before: &crate::actions_record::Before) -> Result<()> {
    if command.starts_with("actionTimeline.") || matches!(command, "edit.undo" | "edit.redo" | "file.revert") {
        return Ok(());
    }
    if capture_canvas_edit(s, command, &params, before)? {
        return Ok(());
    }
    if !before.kept(s) {
        s.action_timeline_edit = None;
    }
    let Some((before_doc, before_layers, before_history)) = before.timeline() else { return Ok(()) };
    let Some(st) = s.active() else { return Ok(()) };
    if st.doc.id != before_doc.id || st.history.current_id() == before_history && Arc::ptr_eq(&st.doc, &before_doc) {
        return Ok(());
    }
    let (command, mut params) = fill_command(s, command, params)?;
    if command == "sketch.text" && params.get("textId").is_none() {
        let sketch = params.get("sketch").and_then(Value::as_str).ok_or_else(|| bad(command, "choose a sketch"))?;
        let id = crate::sketch::find(&before_doc, sketch)?.next_text_id().ok_or_else(|| bad(command, "no available text identity"))?;
        params["textId"] = json!(id);
    }
    let st = s.active_mut().ok_or(EngineError::NoDocument)?;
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
    st.action_timeline.record(label, replayable.then(|| command.to_string()), params, (before_doc, before_layers, after, after_layers), unsupported);
    let cursor = st.action_timeline.cursor;
    if let Some(start) = place_sketch_definition(&mut st.action_timeline) {
        recompute_from(s, start, "Edit Sketch", before.timeline_state(), true)?;
    } else if cursor < st.action_timeline.steps.len() {
        let checkpoint = st.doc.clone();
        let layers = st.layer_target();
        let next = &mut st.action_timeline.steps_mut()[cursor];
        next.before = checkpoint;
        next.before_layers = layers;
        recompute_from(s, cursor, "Action Timeline Insert", before.timeline_state(), false)?;
    }
    let st = s.active_mut().ok_or(EngineError::NoDocument)?;
    st.action_timeline.trim(st.history.max_states);
    Ok(())
}

fn place_sketch_definition(timeline: &mut ActionTimeline) -> Option<usize> {
    let edited = timeline.steps.get(timeline.cursor.checked_sub(1)?)?;
    if !edited.is_sketch_geometry() || edited.command.as_deref() == Some("sketch.create") {
        return None;
    }
    let sketch = edited.params["sketch"].as_str()?.to_owned();
    let belongs = |step: &ActionTimelineStep| step.params["sketch"] == sketch && step.is_sketch_geometry();
    let start = timeline.steps.iter().position(|step| {
        step.params["sketch"] == sketch && matches!(step.command.as_deref(), Some("sketch.finish" | "sketch.selection"))
            || step.selection_source.is_some_and(|id| timeline.steps.iter().any(|source| source.id == id && belongs(source)))
    })?;
    if !timeline.steps[start..].iter().any(belongs) {
        return None;
    }
    let checkpoint = timeline.steps[start].before.clone();
    let layers = timeline.steps[start].before_layers.clone();
    let (definition, consumers): (Vec<_>, Vec<_>) = timeline.steps_mut().split_off(start).into_iter().partition(belongs);
    timeline.steps_mut().extend(definition);
    timeline.steps_mut().extend(consumers);
    timeline.steps_mut()[start].before = checkpoint;
    timeline.steps_mut()[start].before_layers = layers;
    Some(start)
}

/// Freeze toolbox colors in pixel/channel fills; shortcut recoloring of live text/shapes stays live.
fn fill_command<'a>(s: &Session, command: &'a str, params: Value) -> Result<(&'a str, Value)> {
    let (role, preserve) = match command {
        "edit.fillForeground" => (Some(0), false),
        "edit.fillBackground" => (Some(1), false),
        "edit.fillForegroundPreserve" => (Some(0), true),
        "edit.fillBackgroundPreserve" => (Some(1), true),
        "edit.fillHistory" => (None, false),
        "edit.fill" => match params.get("contents").and_then(Value::as_str).unwrap_or("foreground") {
            "foreground" => (Some(0), false),
            "background" => (Some(1), false),
            _ => return Ok((command, params)),
        },
        _ => return Ok((command, params)),
    };
    let st = s.active().ok_or(EngineError::NoDocument)?;
    let layer = crate::commands::explicit_layer(s, &params)?.or(st.active_layer);
    let pixels = crate::channel_cmds::target_of(&params) == crate::channel_cmds::Target::Pixels;
    if role.is_some()
        && pixels
        && layer.and_then(|id| st.doc.layer(id)).is_some_and(|layer| matches!(layer.content, LayerContent::Text(_) | LayerContent::Shape(_)))
    {
        return Ok((command, params));
    }
    let readable = crate::channel_cmds::read_target_surface(&st.doc, layer, &params).is_ok();
    let inks = st.doc.is_multichannel_inks_only() && pixels;
    if !readable && !inks {
        return Ok((command, params));
    }
    let mut params = match params {
        Value::Object(params) => params,
        Value::Null => Default::default(),
        _ => return Err(bad(command, "fill parameters must be an object")),
    };
    for key in ["contents", "color", "pattern"] {
        params.remove(key);
    }
    if let Some(role) = role {
        let [r, g, b, _] = if role == 0 { s.tools.foreground } else { s.tools.background };
        params.insert("contents".into(), json!("color"));
        params.insert("color".into(), json!([r, g, b]));
        params.remove("colorCmyk");
        if let Some(inks) = s.tools.picked_role_cmyk(role) {
            params.insert("colorCmyk".into(), json!(inks));
        }
        if command != "edit.fill" {
            params.insert("opacity".into(), json!(100.0));
            params.insert("preserveTransparency".into(), json!(preserve && pixels));
        }
    } else {
        params.insert("contents".into(), json!("history"));
    }
    Ok(("edit.fill", Value::Object(params)))
}

/// Fold a canvas gesture into the action it was opened to edit.
fn capture_canvas_edit(s: &mut Session, command: &str, params: &Value, before: &crate::actions_record::Before) -> Result<bool> {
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
    st.action_timeline.steps_mut()[at].params = replacement;
    if moving {
        st.action_timeline.steps_mut()[at].edits = edits;
    }
    if selection_action {
        if params.get("mode").and_then(Value::as_str).is_none_or(|mode| mode == "replace") {
            st.action_timeline.steps_mut()[at].edits.clear();
        } else {
            st.action_timeline.steps_mut()[at].edits.push(params.clone());
        }
    }
    s.action_timeline_edit = None;
    if let Err(error) = recompute_from(s, at, "Action Timeline Canvas Edit", before.timeline_state(), true) {
        let st = s.active_mut().ok_or(EngineError::NoDocument)?;
        st.action_timeline.steps_mut()[at].params = previous.0;
        st.action_timeline.steps_mut()[at].edits = previous.1;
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

fn selection_result(step: &ActionTimelineStep, document: &Document) -> Result<Option<photocraft_raster::Surface>> {
    const CMD: &str = "actionTimeline.activateSelection";
    if !step.enabled || step.broken.is_some() {
        return Err(bad(CMD, "restore or repair this action before using its selection"));
    }
    if step.after.bounds() != document.bounds() {
        return Err(bad(CMD, "the canvas dimensions changed; this selection cannot be reused without a coordinate mapping"));
    }
    if step.is_sketch_geometry() {
        let id = step.params.get("sketch").and_then(Value::as_str).ok_or_else(|| bad(CMD, "the sketch reference is missing"))?;
        return crate::sketch::selection(&step.after, id, 0.0);
    }
    if matches!(step.command.as_deref(), Some("sketch.selection" | "sketch.finish")) && step.after.selection.is_none() {
        return Err(bad(CMD, "the sketch selects no pixels inside the canvas; repair its geometry before using this selection"));
    }
    Ok(step.after.selection.clone())
}

fn activate_selection(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "actionTimeline.activateSelection";
    let at = index(s, CMD, p)?;
    if s.action_timeline_edit.is_some() {
        return Err(bad(CMD, "finish the current canvas edit before activating another selection"));
    }
    let st = s.active().ok_or(EngineError::NoDocument)?;
    if at >= st.action_timeline.cursor {
        return Err(bad(CMD, "move the timeline after this action before using its selection"));
    }
    let step = &st.action_timeline.steps[at];
    if !step.is_selection_action() {
        return Err(bad(CMD, "this action does not define a pixel selection"));
    }
    let id = step.id;
    let selection = selection_result(step, &st.doc)?;
    let selected = selection.is_some();
    if st.action_timeline.selection_source == Some(id) && st.doc.selection == selection {
        return Ok(json!({"step": id, "selected": selected}));
    }
    s.edit_with("Activate Timeline Selection", false, |doc, _| {
        doc.selection = selection;
        Ok(())
    })?;
    let timeline = &mut s.active_mut().ok_or(EngineError::NoDocument)?.action_timeline;
    timeline.selection_source = Some(id);
    timeline.changed();
    Ok(json!({"step": id, "selected": selected}))
}

fn replay_step(s: &mut Session, step: &ActionTimelineStep, earlier: &[ActionTimelineStep]) -> Result<(Arc<Document>, LayerTarget)> {
    if let Some(reason) = &step.unsupported {
        return Err(EngineError::Other(reason.clone()));
    }
    if let Some(id) = step.selection_source {
        let source = earlier.iter().find(|source| source.id == id).ok_or_else(|| bad("actionTimeline.recompute", "the selection source is missing"))?;
        let document = &s.active().ok_or(EngineError::NoDocument)?.doc;
        let selection = if source.is_sketch_geometry() && source.enabled && source.broken.is_none() {
            let sketch = source.params["sketch"].as_str().ok_or_else(|| bad("actionTimeline.recompute", "the sketch reference is missing"))?;
            crate::sketch::selection(document, sketch, 0.0)?
        } else {
            selection_result(source, document)?
        };
        s.edit_with("Activate Timeline Selection", false, |doc, _| {
            doc.selection = selection;
            Ok(())
        })?;
    }
    let st = s.active().ok_or(EngineError::NoDocument)?;
    let before = (st.doc.clone(), st.layer_target());
    let command = step.command.as_deref().ok_or_else(|| EngineError::Other(format!("`{}` cannot be replayed", step.label)))?;
    if command == "sketch.text" {
        let source = step.sketch_text.as_ref().ok_or_else(|| bad(command, "the recorded text font resource is missing"))?;
        if step.params["textId"].as_u64() != Some(source.id) {
            return Err(bad(command, "the recorded text identity does not match its font resource"));
        }
        crate::sketch::edit_with_source(s, &step.params, command, "Sketch Text", Some(source))?;
    } else {
        s.execute(command, step.params.clone())?;
    }
    for edit in &step.edits {
        s.execute(command, edit.clone())?;
    }
    Ok(before)
}

fn recompute_from(s: &mut Session, start: usize, label: &str, baseline: Option<&crate::DocState>, strict_first: bool) -> Result<()> {
    let (checkpoint, layers, mut steps) = {
        let timeline = &s.active().ok_or(EngineError::NoDocument)?.action_timeline;
        let step = timeline.steps.get(start).ok_or_else(|| bad("actionTimeline.recompute", "invalid timeline step"))?;
        (step.before.clone(), step.before_layers.clone(), timeline.steps.as_ref().clone())
    };
    let active = s.active.ok_or(EngineError::NoDocument)?;
    let saved = baseline.cloned().unwrap_or_else(|| (*s.docs[active]).clone());
    let journal_mark = s.journal.len();
    let owns_history = crate::action_history::begin_timeline_history(s, label, &saved);
    s.action_timeline_replaying = true;
    let result = (|| {
        restore_checkpoint(s, label, checkpoint, layers)?;
        let mut blocked: Option<String> = None;
        for at in start..steps.len() {
            let (earlier, remaining) = steps.split_at_mut(at);
            let step = &mut remaining[0];
            let mut before = s.active().ok_or(EngineError::NoDocument)?.doc.clone();
            let mut before_layers = s.active().ok_or(EngineError::NoDocument)?.layer_target();
            step.broken = None;
            if step.enabled {
                if let Some(reason) = &blocked {
                    step.broken = Some(reason.clone());
                } else {
                    let state = s.docs[active].clone();
                    let mark = s.journal.len();
                    match replay_step(s, step, earlier) {
                        Ok((document, layers)) => {
                            before = document;
                            before_layers = layers;
                        }
                        Err(error) => {
                            let mut state = state.into_inner();
                            state.history.reserve_ids_from(&s.docs[active].history);
                            *s.docs[active] = state;
                            s.journal.truncate(mark);
                            if at == start && strict_first {
                                return Err(error);
                            }
                            step.broken = Some(error.to_string());
                            blocked = Some(format!("Blocked by action `{}`: {error}", step.label));
                        }
                    }
                }
            }
            let st = s.active().ok_or(EngineError::NoDocument)?;
            if step.enabled && step.broken.is_none() && step.command.as_deref() == Some("sketch.text") {
                step.sketch_text = step.params["sketch"]
                    .as_str()
                    .and_then(|id| st.doc.sketches.iter().find(|sketch| sketch.id == id))
                    .and_then(|sketch| step.params["textId"].as_u64().and_then(|id| sketch.texts.iter().find(|text| text.id == id)))
                    .cloned();
            }
            step.before = before;
            step.before_layers = before_layers;
            step.after = st.doc.clone();
            step.after_layers = st.layer_target();
        }
        Ok(())
    })();
    s.action_timeline_replaying = false;
    if result.is_err() {
        let mut saved = saved;
        saved.history.reserve_ids_from(&s.docs[active].history);
        *s.docs[active] = saved;
        s.journal.truncate(journal_mark);
    } else if let Some(st) = s.active_mut() {
        st.action_timeline.selection_source = steps
            .iter()
            .rev()
            .filter(|step| step.enabled)
            .find(|step| !step.is_sketch_geometry() || step.broken.is_some())
            .filter(|step| step.broken.is_none())
            .and_then(ActionTimelineStep::selection_output_source);
        st.action_timeline.steps = Arc::new(steps);
        st.action_timeline.cursor = st.action_timeline.steps.len();
        st.action_timeline.changed();
    }
    if owns_history {
        crate::actions_cmds::finish_document_history(s);
    }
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
    let st = s.active_mut().ok_or(EngineError::NoDocument)?;
    let damage = crate::damage::step_damage(&st.doc, &document);
    let keep_clean = st.keeps_clean(&document);
    *st.doc_mut() = document;
    crate::session::restore_target(st, layers);
    st.coalesce = None;
    st.finish_history_move(false, keep_clean, damage);
    st.action_timeline.cursor = position;
    st.action_timeline.selection_source = None;
    st.action_timeline.changed();
    s.action_timeline_edit = None;
    Ok(json!({ "position": position }))
}

fn set_enabled(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "actionTimeline.setEnabled";
    let at = index(s, CMD, p)?;
    let enabled = p.get("enabled").and_then(Value::as_bool).ok_or_else(|| bad(CMD, "`enabled` must be a boolean"))?;
    let id = s.active().ok_or(EngineError::NoDocument)?.action_timeline.steps[at].id;
    let baseline = s.active().ok_or(EngineError::NoDocument)?.clone();
    s.active_mut().ok_or(EngineError::NoDocument)?.action_timeline.steps_mut()[at].enabled = enabled;
    recompute_from(s, at, "Action Timeline Suppression", Some(&baseline), false)?;
    Ok(json!({ "step": id, "enabled": enabled, "replay": replay_status(s) }))
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "actionTimeline.delete";
    let at = index(s, CMD, p)?;
    let id = s.active().ok_or(EngineError::NoDocument)?.action_timeline.steps[at].id;
    set_enabled(s, &json!({"step": id, "enabled": false}))?;
    let timeline = &mut s.active_mut().ok_or(EngineError::NoDocument)?.action_timeline;
    timeline.steps_mut().remove(at);
    timeline.cursor = timeline.steps.len();
    timeline.changed();
    s.action_timeline_edit = None;
    Ok(json!({"step": id, "replay": replay_status(s)}))
}

fn set_params(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "actionTimeline.setParams";
    let at = index(s, CMD, p)?;
    let mut params = p.get("params").cloned().ok_or_else(|| bad(CMD, "`params` is required"))?;
    let supported = s.active().ok_or(EngineError::NoDocument)?.action_timeline.supported(at);
    if !supported {
        return Err(bad(CMD, "this action cannot be replayed with edited parameters"));
    }
    let id = s.active().ok_or(EngineError::NoDocument)?.action_timeline.steps[at].id;
    let step = &s.active().ok_or(EngineError::NoDocument)?.action_timeline.steps[at];
    let mut disabled_text = None;
    if step.command.as_deref() == Some("sketch.text") {
        let text_id = step.params.get("textId").cloned().ok_or_else(|| bad(CMD, "the recorded text identity is missing"))?;
        let object = params.as_object_mut().ok_or_else(|| bad(CMD, "`params` must be an object"))?;
        if object.get("textId").is_some_and(|id| *id != text_id) {
            return Err(bad(CMD, "a text action's identity cannot be changed"));
        }
        object.insert("textId".into(), text_id);
        if !step.enabled {
            let id = params["textId"].as_u64().ok_or_else(|| bad(CMD, "the recorded text identity is invalid"))?;
            let source = step.sketch_text.as_ref().ok_or_else(|| bad(CMD, "the recorded text font resource is missing"))?;
            disabled_text = Some(crate::sketch_text::evaluate(&params, id, Some(source))?);
        }
    }
    let baseline = s.active().ok_or(EngineError::NoDocument)?.clone();
    let step = &mut s.active_mut().ok_or(EngineError::NoDocument)?.action_timeline.steps_mut()[at];
    step.params = params.clone();
    if let Some(text) = disabled_text {
        step.sketch_text = Some(text);
    }
    recompute_from(s, at, "Action Timeline Edit", Some(&baseline), true)?;
    Ok(json!({ "step": id, "params": params, "replay": replay_status(s) }))
}

fn replay_status(s: &Session) -> Value {
    let broken: Vec<_> = s
        .active()
        .into_iter()
        .flat_map(|st| st.action_timeline.steps())
        .filter_map(|step| step.broken.as_ref().map(|message| json!({"step": step.id, "message": message})))
        .collect();
    json!({"complete": broken.is_empty(), "broken": broken})
}

fn translate_sketch_params(command: &str, params: &mut Value, delta: [f64; 2]) -> Result<()> {
    const CMD: &str = "actionTimeline.moveSketch";
    let shifted = |value: &Value, by: f64| {
        value
            .as_f64()
            .map(|value| value + by)
            .filter(|value| value.is_finite() && value.abs() <= 1_000_000.0)
            .map(Value::from)
            .ok_or_else(|| bad(CMD, "moving the sketch exceeds the supported coordinate range"))
    };
    if matches!(command, "sketch.create" | "sketch.movePoint" | "sketch.moveVertex" | "sketch.text") {
        for (key, by) in [("x", delta[0]), ("y", delta[1])] {
            if let Some(value) = params.get_mut(key) {
                *value = shifted(value, by)?;
            }
        }
    }
    if command == "sketch.create"
        && let Some(points) = params.get_mut("points")
    {
        for point in points.as_array_mut().ok_or_else(|| bad(CMD, "the recorded sketch points are invalid"))? {
            let point = point.as_array_mut().filter(|point| point.len() == 2).ok_or_else(|| bad(CMD, "a recorded sketch point is invalid"))?;
            for (coordinate, by) in point.iter_mut().zip(delta) {
                *coordinate = shifted(coordinate, by)?;
            }
        }
    }
    let fields: &[&str] = match command {
        "sketch.line" | "sketch.rectangle" => &["from", "to"],
        "sketch.circle" => &["center"],
        "sketch.arc" => &["from", "to", "center", "middle"],
        "sketch.trim" => &["at"],
        "sketch.create"
        | "sketch.movePoint"
        | "sketch.moveVertex"
        | "sketch.moveEntity"
        | "sketch.corner"
        | "sketch.deleteEntity"
        | "sketch.text"
        | "sketch.deleteText"
        | "sketch.removeCorner"
        | "sketch.rename"
        | "sketch.setVisible"
        | "sketch.reorder"
        | "sketch.finish"
        | "sketch.selection" => &[],
        _ => return Err(bad(CMD, format!("moving the recorded command `{command}` is not supported"))),
    };
    for field in fields {
        if let Some(point) = params.get_mut(*field) {
            let point = point.as_array_mut().filter(|point| point.len() == 2).ok_or_else(|| bad(CMD, "a recorded construction point is invalid"))?;
            for (coordinate, by) in point.iter_mut().zip(delta) {
                *coordinate = shifted(coordinate, by)?;
            }
        }
    }
    Ok(())
}

fn move_sketch(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "actionTimeline.moveSketch";
    if s.action_timeline_edit.is_some() {
        return Err(bad(CMD, "finish the current canvas edit before moving a sketch"));
    }
    let id = p["sketch"].as_str().ok_or_else(|| bad(CMD, "choose a sketch"))?;
    let number = |key: &str| p[key].as_f64().filter(|value| value.is_finite()).ok_or_else(|| bad(CMD, "movement needs finite dx and dy"));
    let delta = [number("dx")?, number("dy")?];
    let st = s.active().ok_or(EngineError::NoDocument)?;
    let sketch = crate::sketch::find(&st.doc, id)?;
    if sketch.normalised().points.is_empty() && sketch.texts.is_empty() {
        return Err(bad(CMD, "the sketch has no geometry to move"));
    }
    crate::sketch::translated(sketch, delta).map_err(|error| bad(CMD, error))?;
    let start = st
        .action_timeline
        .steps
        .iter()
        .position(|step| step.command.as_deref() == Some("sketch.create") && step.params["sketch"] == id)
        .ok_or_else(|| bad(CMD, "the original sketch creation is no longer in the retained timeline"))?;
    if !st.action_timeline.supported(start) || !st.action_timeline.steps[start].enabled {
        return Err(bad(CMD, "restore a replayable sketch creation before moving the sketch"));
    }
    if delta == [0.0, 0.0] {
        return Ok(json!({"sketch":id,"replay":replay_status(s)}));
    }
    let baseline = st.clone();
    let mut steps = st.action_timeline.steps.as_ref().clone();
    for step in &mut steps[start..] {
        if step.params["sketch"] == id
            && let Some(command) = step.command.as_deref().filter(|command| command.starts_with("sketch."))
        {
            translate_sketch_params(command, &mut step.params, delta)?;
            for edit in &mut step.edits {
                translate_sketch_params(command, edit, delta)?;
            }
        }
    }
    s.active_mut().ok_or(EngineError::NoDocument)?.action_timeline.steps = Arc::new(steps);
    recompute_from(s, start, "Move Sketch", Some(&baseline), true)?;
    Ok(json!({"sketch":id,"dx":delta[0],"dy":delta[1],"replay":replay_status(s)}))
}

pub(crate) fn report_replay(s: &Session, before: &crate::actions_record::Before, result: &mut Value) {
    if !s.action_timeline_replaying
        && let (Some(timeline), Some(st)) = (before.action_timeline(), s.active())
        && before.timeline().is_some_and(|(doc, _, _)| doc.id == st.doc.id)
        && timeline.generation != st.action_timeline.generation
        && st.action_timeline.steps().iter().any(|step| step.broken.is_some())
    {
        if !result.is_object() {
            *result = json!({"result": std::mem::take(result)});
        }
        result["actionTimeline"] = replay_status(s);
    }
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
                "replayable": timeline.supported(position),
                "unsupported": step.unsupported,
                "broken": step.broken,
                "selectionSource": step.selection_source,
                "current": timeline.cursor == position + 1,
            })
        })
        .collect();
    Ok(json!({ "cursor": timeline.cursor, "selectionSource": timeline.selection_source, "steps": steps }))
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
            id: "actionTimeline.activateSelection",
            label: "Activate Action Timeline Selection",
            menu: &[],
            shortcut: None,
            params: r#"{"step":id} → {step,selected}: activate this action's output selection without rolling back pixels or adding a timeline/history step"#,
            enabled: can_activate_selection,
            run: activate_selection,
            journal: false,
        },
        CommandSpec {
            id: "actionTimeline.beginEdit",
            label: "Edit Action Timeline on Canvas",
            menu: &[],
            shortcut: None,
            params: r#"{"step":id} → {step,position}: roll before one action and fold the next compatible canvas gesture into it"#,
            enabled: can_modify,
            run: begin_edit,
            journal: false,
        },
        CommandSpec {
            id: "actionTimeline.cancelEdit",
            label: "Cancel Action Timeline Canvas Edit",
            menu: &[],
            shortcut: None,
            params: "{} → {step?}: restore the end of the original timeline",
            enabled: can_modify,
            run: cancel_edit,
            journal: false,
        },
        CommandSpec {
            id: "actionTimeline.delete",
            label: "Delete Action Timeline Step",
            menu: &[],
            shortcut: None,
            params: r#"{"step":id} → {step}: remove one action and recompute later actions"#,
            enabled: can_modify,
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
            enabled: can_modify,
            run: select,
            journal: false,
        },
        CommandSpec {
            id: "actionTimeline.setEnabled",
            label: "Suppress Action Timeline Step",
            menu: &[],
            shortcut: None,
            params: r#"{"step":id,"enabled":bool} → {step,enabled}: suppress or restore one replayable action and recompute later actions"#,
            enabled: can_modify,
            run: set_enabled,
            journal: false,
        },
        CommandSpec {
            id: "actionTimeline.setParams",
            label: "Edit Action Timeline Parameters",
            menu: &[],
            shortcut: None,
            params: r#"{"step":id,"params":object} → {step,params}: replace a replayable action's parameters and recompute later actions"#,
            enabled: can_modify,
            run: set_params,
            journal: false,
        },
        CommandSpec {
            id: "actionTimeline.moveSketch",
            label: "Move Sketch",
            menu: &[],
            shortcut: None,
            params: r#"{"sketch":text,"dx":number,"dy":number} → {sketch,replay}: move an entire sketch and replay its dependent actions"#,
            enabled: can_activate_selection,
            run: move_sketch,
            journal: false,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sketch_list_order_survives_replay_movement_and_native_reopen() {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":100,"height":100,"background":"white"})).unwrap();
        s.execute("sketch.create", json!({"sketch":"source","x":10,"y":10,"width":30,"height":30})).unwrap();
        s.execute("sketch.finish", json!({"sketch":"source"})).unwrap();
        s.execute("image.adjustments.invert", json!({})).unwrap();
        let consumer = s.active().unwrap().action_timeline.steps().last().unwrap().id;
        s.execute("sketch.create", json!({"sketch":"second"})).unwrap();
        let before = s.active().unwrap().doc.clone();
        s.execute("sketch.reorder", json!({"sketch":"source","index":0})).unwrap();
        let step = s.active().unwrap().action_timeline.steps().last().unwrap().id;
        s.execute("actionTimeline.setEnabled", json!({"step":step,"enabled":false})).unwrap();
        assert_eq!(s.active().unwrap().doc, before);
        s.execute("actionTimeline.setEnabled", json!({"step":step,"enabled":true})).unwrap();
        assert_eq!(s.active().unwrap().doc.sketches.last().unwrap().id, "source");
        s.execute("sketch.create", json!({"sketch":"newest"})).unwrap();
        let mut s = reopen(&s);
        assert_eq!(s.active().unwrap().doc.sketches.iter().rev().map(|sketch| sketch.id.as_str()).collect::<Vec<_>>(), ["newest", "source", "second"]);
        s.execute("actionTimeline.moveSketch", json!({"sketch":"source","dx":5,"dy":5})).unwrap();
        let state = s.active().unwrap();
        assert_eq!(state.doc.sketches.iter().rev().map(|sketch| sketch.id.as_str()).collect::<Vec<_>>(), ["newest", "source", "second"]);
        assert!(state.action_timeline.steps().iter().all(|step| step.broken.is_none()));
        assert!(state.action_timeline.steps().iter().any(|step| step.id == consumer));
        let pixels = state.doc.layer(state.active_layer.unwrap()).unwrap().surface().unwrap();
        assert!(pixels.rgba(42, 25)[0] < pixels.rgba(12, 25)[0], "the existing consumer follows the moved sketch after reordering and reopening");
    }

    #[test]
    fn renamed_sketch_references_and_visibility_survive_definition_edits_movement_and_native_reopen() {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":128,"height":128,"background":"white"})).unwrap();
        s.execute("sketch.create", json!({"sketch":"source","x":10,"y":10,"width":30,"height":30})).unwrap();
        s.execute("sketch.finish", json!({"sketch":"source"})).unwrap();
        s.execute("image.adjustments.invert", json!({})).unwrap();
        let consumer = s.active().unwrap().action_timeline.steps().last().unwrap().id;
        s.execute("sketch.rename", json!({"sketch":"source","name":"Filled outline"})).unwrap();
        s.execute("sketch.setVisible", json!({"sketch":"source","visible":true})).unwrap();
        s.execute("sketch.rectangle", json!({"sketch":"source","from":[60,10],"to":[90,40]})).unwrap();
        let mut s = reopen(&s);
        s.execute("actionTimeline.moveSketch", json!({"sketch":"source","dx":5,"dy":5})).unwrap();
        let state = s.active().unwrap();
        assert_eq!(state.doc.sketches[0].display_name(), "Filled outline");
        assert_eq!(state.doc.sketches[0].id, "source");
        assert!(state.doc.sketches[0].visible);
        assert!(state.action_timeline.steps().iter().all(|step| step.broken.is_none()));
        assert!(state.action_timeline.steps().iter().any(|step| step.id == consumer));
        let pixels = state.doc.layer(state.active_layer.unwrap()).unwrap().surface().unwrap();
        assert!(pixels.rgba(75, 25)[0] < pixels.rgba(55, 55)[0]);
    }

    #[test]
    fn extending_a_finished_sketch_updates_its_existing_consumers_and_survives_reopen() {
        for finish in [false, true] {
            let mut s = crate::session();
            s.execute("file.new", json!({"width":100,"height":100,"background":"white"})).unwrap();
            s.execute("sketch.create", json!({"sketch":"shape","x":10,"y":10,"width":30,"height":30})).unwrap();
            if finish {
                s.execute("sketch.finish", json!({"sketch":"shape"})).unwrap();
            } else {
                let source = s.active().unwrap().action_timeline.steps()[0].id;
                s.execute("actionTimeline.activateSelection", json!({"step":source})).unwrap();
            }
            s.execute("image.adjustments.invert", json!({})).unwrap();
            let layer = s.active().unwrap().active_layer.unwrap();
            let consumer = s.active().unwrap().action_timeline.steps().last().unwrap().id;
            let before = s.active().unwrap().doc.clone();
            let reply = s.execute("sketch.rectangle", json!({"sketch":"shape","from":[60,10],"to":[90,40]})).unwrap();
            assert_ne!(reply["actionTimeline"]["complete"], false, "{reply}");
            let st = s.active().unwrap();
            assert!(st.doc.layer(layer).unwrap().surface().unwrap().rgba(70, 20)[0] < before.layer(layer).unwrap().surface().unwrap().rgba(70, 20)[0]);
            assert_eq!(st.action_timeline.steps().last().unwrap().id, consumer, "the same consumer remains downstream");
            assert!(s.undo());
            assert_eq!(s.active().unwrap().doc.as_ref(), before.as_ref());
            assert!(s.redo());
            let mut reopened = reopen(&s);
            reopened.execute("sketch.circle", json!({"sketch":"shape","center":[75,75],"radius":10})).unwrap();
            let st = reopened.active().unwrap();
            assert!(st.action_timeline.steps().iter().all(|step| step.broken.is_none()));
            let pixels = st.doc.layer(st.active_layer.unwrap()).unwrap().surface().unwrap();
            assert!(pixels.rgba(75, 75)[0] < pixels.rgba(50, 75)[0], "later construction still updates the saved consumer");
        }
    }

    #[test]
    fn opening_and_repairing_a_filled_sketch_blocks_then_restores_its_consumer() {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":100,"height":100,"background":"white"})).unwrap();
        s.execute("sketch.create", json!({"sketch":"shape","x":10,"y":10,"width":80,"height":80})).unwrap();
        s.execute("sketch.corner", json!({"sketch":"shape","firstEdge":1,"secondEdge":2,"kind":"fillet","size":20})).unwrap();
        s.execute("sketch.finish", json!({"sketch":"shape"})).unwrap();
        s.execute("image.adjustments.invert", json!({})).unwrap();
        let reply = s.execute("sketch.deleteEntity", json!({"sketch":"shape","entity":2})).unwrap();
        assert_eq!(reply["actionTimeline"]["complete"], false, "{reply}");
        let st = s.active().unwrap();
        assert_eq!(st.doc.sketches.len(), 1, "an open sketch is retained");
        assert!(st.action_timeline.steps().last().unwrap().broken.is_some());
        let layer = st.active_layer.unwrap();
        assert!(st.doc.layer(layer).unwrap().surface().unwrap().rgba(50, 50)[0] > 0.9, "a missing profile never broadens the fill to the whole layer");
        s.execute("sketch.line", json!({"sketch":"shape","from":[70,10],"to":[90,10]})).unwrap();
        s.execute("sketch.line", json!({"sketch":"shape","from":[90,10],"to":[90,90]})).unwrap();
        let st = s.active().unwrap();
        assert!(st.action_timeline.steps().iter().all(|step| step.broken.is_none()));
        let pixels = st.doc.layer(layer).unwrap().surface().unwrap();
        assert!(pixels.rgba(50, 50)[0] < pixels.rgba(5, 5)[0], "closing the replacement geometry restores the original pixel edit");
    }

    #[test]
    fn moving_a_whole_sketch_replays_trim_corners_and_pixels_in_one_undo() {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":128,"height":128,"background":"white"})).unwrap();
        s.execute("sketch.create", json!({"sketch":"moving"})).unwrap();
        s.execute("sketch.rectangle", json!({"sketch":"moving","from":[10,10],"to":[40,50]})).unwrap();
        s.execute("sketch.corner", json!({"sketch":"moving","firstEdge":1,"secondEdge":2,"kind":"fillet","size":3})).unwrap();
        s.execute("sketch.rectangle", json!({"sketch":"moving","from":[30,25],"to":[55,35]})).unwrap();
        s.execute("sketch.trim", json!({"sketch":"moving","entity":2,"at":[40,30]})).unwrap();
        s.execute("sketch.finish", json!({"sketch":"moving"})).unwrap();
        s.execute("image.adjustments.invert", json!({})).unwrap();
        s.execute("sketch.create", json!({"sketch":"stationary","x":4,"y":80,"width":11,"height":15})).unwrap();
        let before = s.active().unwrap().doc.sketches.clone();
        let count = s.active().unwrap().action_timeline.steps().len();
        let layer = s.active().unwrap().active_layer.unwrap();
        let reply = s.execute("actionTimeline.moveSketch", json!({"sketch":"moving","dx":50,"dy":10})).unwrap();
        assert_eq!(reply["replay"]["complete"], true, "{reply}");
        let state = s.active().unwrap();
        assert_eq!(state.action_timeline.steps().len(), count);
        assert_eq!(state.doc.sketches[0], crate::sketch::translated(&before[0], [50.0, 10.0]).unwrap());
        assert_eq!(state.doc.sketches[1], before[1], "another sketch stays in place");
        let pixels = state.doc.layer(layer).unwrap().surface().unwrap();
        assert!(pixels.rgba(20, 20)[0] > pixels.rgba(70, 30)[0], "the original pixels are restored and the later edit follows the moved selection");
        assert!(s.undo());
        assert_eq!(s.active().unwrap().doc.sketches, before);
        assert!(s.redo());
        assert_eq!(s.active().unwrap().doc.sketches[0], crate::sketch::translated(&before[0], [50.0, 10.0]).unwrap());
    }

    #[test]
    fn whole_sketch_movement_retains_curves_and_reopens_with_editable_sources() {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":128,"height":128})).unwrap();
        s.execute("sketch.create", json!({"sketch":"mixed","points":[[10,10],[40,10],[40,40],[10,40]]})).unwrap();
        s.execute("sketch.circle", json!({"sketch":"mixed","center":[25,25],"radius":3})).unwrap();
        s.execute("sketch.moveEntity", json!({"sketch":"mixed","entity":5,"dx":1,"dy":2})).unwrap();
        s.execute("sketch.movePoint", json!({"sketch":"mixed","point":1,"x":12,"y":11})).unwrap();
        s.execute("sketch.arc", json!({"sketch":"mixed","from":[70,10],"middle":[80,20],"to":[70,30]})).unwrap();
        s.execute("sketch.line", json!({"sketch":"mixed","from":[70,30],"to":[60,30]})).unwrap();
        s.execute("sketch.line", json!({"sketch":"mixed","from":[60,30],"to":[60,10]})).unwrap();
        s.execute("sketch.line", json!({"sketch":"mixed","from":[60,10],"to":[70,10]})).unwrap();
        let before = s.active().unwrap().doc.sketches[0].normalised();
        let reply = s.execute("actionTimeline.moveSketch", json!({"sketch":"mixed","dx":5,"dy":7})).unwrap();
        assert_eq!(reply["replay"]["complete"], true, "{reply}");
        assert_eq!(s.active().unwrap().doc.sketches[0], crate::sketch::translated(&before, [5.0, 7.0]).unwrap());
        let mut reopened = reopen(&s);
        let reply = reopened.execute("actionTimeline.moveSketch", json!({"sketch":"mixed","dx":-2,"dy":3})).unwrap();
        assert_eq!(reply["replay"]["complete"], true, "{reply}");
        assert_eq!(reopened.active().unwrap().doc.sketches[0], crate::sketch::translated(&before, [3.0, 10.0]).unwrap());
    }

    #[test]
    fn a_whole_sketch_move_refuses_invalid_or_missing_sources_without_changes() {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":128,"height":128})).unwrap();
        s.execute("sketch.create", json!({"sketch":"move","x":10,"y":10,"width":30,"height":30})).unwrap();
        let before = s.active().unwrap().doc.sketches.clone();
        let history = s.active().unwrap().history.current_id();
        assert!(s.execute("actionTimeline.moveSketch", json!({"sketch":"move","dx":1_000_000,"dy":0})).is_err());
        assert!(s.execute("actionTimeline.moveSketch", json!({"sketch":"move","dx":1})).is_err());
        assert_eq!(s.active().unwrap().doc.sketches, before);
        assert_eq!(s.active().unwrap().history.current_id(), history);
        s.active_mut().unwrap().action_timeline.steps_mut().clear();
        assert!(s.execute("actionTimeline.moveSketch", json!({"sketch":"move","dx":10,"dy":10})).is_err());
        assert_eq!(s.active().unwrap().doc.sketches, before);
    }

    fn session() -> Session {
        crate::install().unwrap();
        let mut session = Session::new();
        session.execute("file.new", json!({"width": 16, "height": 16})).unwrap();
        session
    }

    fn layer_names(session: &Session) -> Vec<String> {
        session.active().unwrap().doc.layers.iter().map(|layer| layer.name.clone()).collect()
    }

    fn reusable_selection() -> (Session, u64) {
        let mut s = session();
        s.execute("select.rect", json!({"x": 2, "y": 2, "width": 4, "height": 8})).unwrap();
        s.execute("select.modify.smooth", json!({"radius": 1})).unwrap();
        let source = s.active().unwrap().action_timeline.steps()[1].id;
        s.execute("select.deselect", json!({})).unwrap();
        s.execute("image.adjustments.invert", json!({})).unwrap();
        (s, source)
    }

    fn reopen(s: &Session) -> Session {
        let bytes = photocraft_io::export(&s.active().unwrap().save_snapshot(), "pcraft", &Default::default()).unwrap().bytes;
        let doc = photocraft_io::import("selection.pcraft", &bytes).unwrap().document;
        let mut reopened = Session::new();
        reopened.add_document(doc, None);
        reopened
    }

    #[test]
    fn activating_a_selection_preserves_pixels_targets_cursor_and_history() {
        let (mut s, source) = reusable_selection();
        let st = s.active().unwrap();
        let doc = st.doc.clone();
        let target = st.layer_target();
        let cursor = st.action_timeline.cursor();
        let history = st.history.current_id();
        let expected = st.action_timeline.steps()[1].after.selection.clone();
        for _ in 0..2 {
            s.execute("actionTimeline.activateSelection", json!({"step": source})).unwrap();
            let st = s.active().unwrap();
            let mut expected_doc = (*doc).clone();
            expected_doc.selection = expected.clone();
            assert_eq!(st.doc.as_ref(), &expected_doc);
            assert_eq!(st.layer_target(), target);
            assert_eq!(st.action_timeline.cursor(), cursor);
            assert_eq!(st.action_timeline.steps().len(), cursor);
            assert_eq!(st.history.current_id(), history);
        }
        let deselect = s.active().unwrap().action_timeline.steps()[2].id;
        s.execute("actionTimeline.activateSelection", json!({"step": deselect})).unwrap();
        assert!(s.active().unwrap().doc.selection.is_none());
    }

    #[test]
    fn reused_selection_replays_from_its_source_and_persists_before_and_after_use() {
        let (mut s, source) = reusable_selection();
        s.execute("actionTimeline.activateSelection", json!({"step": source})).unwrap();
        let mut s = reopen(&s);
        assert_eq!(s.active().unwrap().action_timeline.selection_source, Some(source));
        s.execute("image.adjustments.invert", json!({})).unwrap();
        assert_eq!(s.active().unwrap().action_timeline.steps().last().unwrap().selection_source, Some(source));
        let mut s = reopen(&s);
        let layer = s.active().unwrap().active_layer.unwrap();
        assert!(s.active().unwrap().doc.layer(layer).unwrap().surface().unwrap().rgba(10, 5)[0] < 0.1);
        let first = s.active().unwrap().action_timeline.steps()[0].id;
        let result = s.execute("actionTimeline.setParams", json!({"step": first, "params": {"x": 2, "y": 2, "width": 10, "height": 8}})).unwrap();
        assert_eq!(result["replay"]["complete"], true);
        let st = s.active().unwrap();
        assert!(
            st.doc.layer(layer).unwrap().surface().unwrap().rgba(10, 5)[0] > 0.9,
            "the later adjustment follows the newly smoothed selection, not the intervening deselect"
        );
        assert!(st.action_timeline.steps().last().unwrap().before.selection.is_some(), "the effect editor receives its effective selected input");
        s.execute("edit.undo", json!({})).unwrap();
        assert!(s.active().unwrap().doc.layer(layer).unwrap().surface().unwrap().rgba(10, 5)[0] < 0.1);
        s.execute("edit.redo", json!({})).unwrap();
        assert!(s.active().unwrap().doc.layer(layer).unwrap().surface().unwrap().rgba(10, 5)[0] > 0.9);
    }

    #[test]
    fn unavailable_selection_sources_fail_without_changing_the_document() {
        let (mut s, source) = reusable_selection();
        let adjustment = s.active().unwrap().action_timeline.steps().last().unwrap().id;
        for id in [adjustment, u64::MAX] {
            let before = s.active().unwrap().clone();
            assert!(s.execute("actionTimeline.activateSelection", json!({"step": id})).is_err());
            assert!(Arc::ptr_eq(&s.active().unwrap().doc, &before.doc));
            assert_eq!(s.active().unwrap().action_timeline.generation(), before.action_timeline.generation());
        }
        s.execute("actionTimeline.select", json!({"position": 1})).unwrap();
        assert!(s.execute("actionTimeline.activateSelection", json!({"step": source})).is_err(), "a forward reference would create a cycle on insertion");
        s.execute("actionTimeline.select", json!({"position": 4})).unwrap();
        s.execute("actionTimeline.setEnabled", json!({"step": source, "enabled": false})).unwrap();
        assert!(s.execute("actionTimeline.activateSelection", json!({"step": source})).is_err());
        s.execute("actionTimeline.setEnabled", json!({"step": source, "enabled": true})).unwrap();
        s.execute("image.canvasSize", json!({"width": 32, "height": 16})).unwrap();
        let before = s.active().unwrap().doc.clone();
        assert!(s.execute("actionTimeline.activateSelection", json!({"step": source})).is_err());
        assert!(Arc::ptr_eq(&s.active().unwrap().doc, &before));
    }

    #[test]
    fn deleting_a_reused_source_blocks_its_consumer_instead_of_affecting_the_whole_layer() {
        let (mut s, source) = reusable_selection();
        s.execute("actionTimeline.activateSelection", json!({"step": source})).unwrap();
        s.execute("image.adjustments.invert", json!({})).unwrap();
        let result = s.execute("actionTimeline.delete", json!({"step": source})).unwrap();
        assert_eq!(result["replay"]["complete"], false);
        let reopened = reopen(&s);
        let st = reopened.active().unwrap();
        assert!(st.action_timeline.steps().last().unwrap().broken.is_some());
        let pixels = st.doc.layer(st.active_layer.unwrap()).unwrap().surface().unwrap();
        assert!(pixels.rgba(4, 5)[0] < 0.1 && pixels.rgba(14, 14)[0] < 0.1);
    }

    #[test]
    fn activating_a_selection_does_not_commit_a_floating_pixel_move() {
        let (mut s, source) = reusable_selection();
        s.execute("actionTimeline.activateSelection", json!({"step": source})).unwrap();
        s.execute("select.float", json!({"dx": 1, "dy": 0})).unwrap();
        assert!(crate::float_cmds::floating(s.active().unwrap()).is_some());
        let before = s.active().unwrap().doc.clone();
        let history = s.active().unwrap().history.current_id();
        assert!(s.execute("actionTimeline.activateSelection", json!({"step": source})).is_err());
        let st = s.active().unwrap();
        assert!(Arc::ptr_eq(&st.doc, &before));
        assert_eq!(st.history.current_id(), history);
        assert!(crate::float_cmds::floating(st).is_some(), "the command is refused before automatic floating-selection commit");
    }

    #[test]
    fn suppressing_one_consumer_does_not_broaden_the_next_consumers_selection() {
        let (mut s, source) = reusable_selection();
        s.execute("actionTimeline.activateSelection", json!({"step": source})).unwrap();
        s.execute("image.adjustments.invert", json!({})).unwrap();
        let first = s.active().unwrap().action_timeline.steps().last().unwrap().id;
        s.execute("image.adjustments.invert", json!({})).unwrap();
        let result = s.execute("actionTimeline.setEnabled", json!({"step": first, "enabled": false})).unwrap();
        assert_eq!(result["replay"]["complete"], true);
        let st = s.active().unwrap();
        let pixels = st.doc.layer(st.active_layer.unwrap()).unwrap().surface().unwrap();
        assert!(pixels.rgba(4, 5)[1] > 0.9 && pixels.rgba(14, 14)[1] < 0.1);
        assert_eq!(st.action_timeline.selection_source, Some(source));
    }

    #[test]
    fn native_roundtrip_retains_rollback_suppression_and_editable_actions() {
        let mut original = session();
        original.execute("layer.new.layer", json!({"name": "First"})).unwrap();
        original.execute("layer.new.layer", json!({"name": "Later"})).unwrap();
        let first = original.active().unwrap().action_timeline.steps()[0].id;
        original.execute("actionTimeline.setEnabled", json!({"step": first, "enabled": false})).unwrap();
        original.execute("actionTimeline.select", json!({"position": 0})).unwrap();
        let state = original.active().unwrap();
        let revision = state.revision;
        let bytes = photocraft_io::export(&state.save_snapshot(), "pcraft", &Default::default()).unwrap().bytes;
        assert_eq!(original.active().unwrap().revision, revision);
        assert!(original.active().unwrap().doc.action_timeline.is_none());
        let imported = photocraft_io::import("reopened.pcraft", &bytes).unwrap().document;
        let mut reopened = Session::new();
        reopened.add_document(imported, None);
        let state = reopened.active().unwrap();
        assert_eq!(state.action_timeline.cursor(), 0);
        assert!(!state.action_timeline.steps()[0].enabled);
        assert_eq!(layer_names(&reopened), ["Background"]);
        reopened.execute("actionTimeline.select", json!({"position": 2})).unwrap();
        assert_eq!(layer_names(&reopened), ["Background", "Later"]);
        reopened.execute("actionTimeline.setEnabled", json!({"step": first, "enabled": true})).unwrap();
        reopened.execute("actionTimeline.setParams", json!({"step": first, "params": {"name": "Edited after reopening"}})).unwrap();
        assert_eq!(layer_names(&reopened), ["Background", "Edited after reopening", "Later"]);
        assert!(reopened.undo());
        assert_eq!(layer_names(&reopened), ["Background", "First", "Later"]);
        reopened.execute("layer.new.layer", json!({"name": "New"})).unwrap();
        let steps = reopened.active().unwrap().action_timeline.steps();
        assert!(steps.last().unwrap().id > steps[1].id);
    }

    #[test]
    fn native_roundtrip_rekeys_checkpoints_when_opened_twice_and_warns_on_flat_export() {
        let mut original = session();
        original.execute("layer.new.layer", json!({"name": "First"})).unwrap();
        let snapshot = original.active().unwrap().save_snapshot();
        let png = photocraft_io::export(&snapshot, "png", &Default::default()).unwrap();
        assert!(png.warnings.iter().any(|w| w.contains("action timeline")));
        let native = photocraft_io::export(&snapshot, "pcraft", &Default::default()).unwrap();
        assert!(!native.warnings.iter().any(|w| w.contains("action timeline")));
        let reopened = photocraft_io::import("reopened.pcraft", &native.bytes).unwrap().document;
        let old_id = original.active().unwrap().doc.id;
        original.add_document(reopened, None);
        let new_id = original.active().unwrap().doc.id;
        assert_ne!(old_id, new_id);
        original.execute("actionTimeline.select", json!({"position": 0})).unwrap();
        assert_eq!(original.active().unwrap().doc.id, new_id);
        assert_eq!(layer_names(&original), ["Background"]);
        original.execute("actionTimeline.select", json!({"position": 1})).unwrap();
        assert_eq!(layer_names(&original), ["Background", "First"]);
        assert_eq!(original.active().unwrap().doc.id, new_id);
    }

    #[test]
    fn restored_timeline_does_not_treat_external_commands_as_portable_edits() {
        let mut original = session();
        original.execute("layer.new.layer", json!({"name": "First"})).unwrap();
        let mut doc = (*original.active().unwrap().save_snapshot()).clone();
        let timeline = Arc::make_mut(doc.action_timeline.as_mut().unwrap());
        timeline.steps[0].action.command = Some("file.scripts.browse".into());
        let bytes = photocraft_io::export(&doc, "pcraft", &Default::default()).unwrap().bytes;
        let imported = photocraft_io::import("reopened.pcraft", &bytes).unwrap().document;
        let mut reopened = Session::new();
        reopened.add_document(imported, None);
        let listed = reopened.execute("actionTimeline.list", json!({})).unwrap();
        assert_eq!(listed["steps"][0]["replayable"], false);
        assert!(listed["steps"][0]["unsupported"].as_str().unwrap().contains("checkpoint-only"));
        let id = listed["steps"][0]["step"].as_u64().unwrap();
        assert!(reopened.execute("actionTimeline.setParams", json!({"step": id, "params": {}})).is_err());
        assert_eq!(layer_names(&reopened), ["Background", "First"]);
        reopened.execute("actionTimeline.select", json!({"position": 0})).unwrap();
        assert_eq!(layer_names(&reopened), ["Background"]);
    }

    #[test]
    fn revert_restores_the_saved_timeline_and_undo_restores_the_unsaved_one() {
        let mut original = session();
        original.execute("layer.new.layer", json!({"name": "Saved"})).unwrap();
        let doc = original.active().unwrap().save_snapshot();
        let path = std::env::temp_dir().join(format!("photocraft-timeline-revert-{}-{}.pcraft", std::process::id(), doc.id.0));
        let bytes = photocraft_io::export(&doc, "pcraft", &Default::default()).unwrap().bytes;
        std::fs::write(&path, bytes).unwrap();
        original.active_mut().unwrap().path = Some(path.to_string_lossy().into_owned());
        original.execute("layer.new.layer", json!({"name": "Unsaved"})).unwrap();
        let result = original.execute("file.revert", json!({}));
        std::fs::remove_file(path).unwrap();
        result.unwrap();
        assert_eq!(layer_names(&original), ["Background", "Saved"]);
        assert_eq!(original.active().unwrap().action_timeline.steps().len(), 1);
        assert!(original.active().unwrap().doc.action_timeline.is_none());
        assert!(original.undo());
        assert_eq!(layer_names(&original), ["Background", "Saved", "Unsaved"]);
        assert_eq!(original.active().unwrap().action_timeline.steps().len(), 2);
        assert!(original.redo());
        assert_eq!(original.active().unwrap().action_timeline.steps().len(), 1);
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
    fn rollback_and_a_new_edit_preserve_and_replay_the_later_branch() {
        let mut session = session();
        session.execute("layer.new.layer", json!({"name": "First"})).unwrap();
        session.execute("layer.new.layer", json!({"name": "Second"})).unwrap();

        session.execute("actionTimeline.select", json!({"position": 1})).unwrap();
        assert_eq!(layer_names(&session), ["Background", "First"]);
        session.execute("layer.new.layer", json!({"name": "Branch"})).unwrap();

        let timeline = &session.active().unwrap().action_timeline;
        assert_eq!(timeline.steps().len(), 3);
        assert_eq!(timeline.cursor(), 3);
        assert_eq!(timeline.steps()[2].params["name"], "Second");
        assert_eq!(layer_names(&session), ["Background", "First", "Branch", "Second"]);
        assert!(session.undo());
        assert_eq!(layer_names(&session), ["Background", "First"]);
        assert_eq!(session.active().unwrap().action_timeline.cursor(), 1);
        assert_eq!(session.active().unwrap().action_timeline.steps().len(), 2);
        assert!(session.redo());
        assert_eq!(layer_names(&session), ["Background", "First", "Branch", "Second"]);
        assert_eq!(session.active().unwrap().action_timeline.steps().len(), 3);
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
    fn an_unreplayable_later_action_is_retained_and_explained_after_suppression() {
        let mut session = session();
        session.execute("layer.new.layer", json!({"name": "First"})).unwrap();
        session.execute("layer.new.layer", json!({"name": "Second"})).unwrap();
        {
            let steps = session.active_mut().unwrap().action_timeline.steps_mut();
            steps[1].command = None;
            steps[1].unsupported = Some("the import has no replay parameters".into());
        }
        let first = session.active().unwrap().action_timeline.steps[0].id;

        let result = session.execute("actionTimeline.setEnabled", json!({"step": first, "enabled": false}));

        let result = result.unwrap();
        assert_eq!(result["replay"]["complete"], false);
        assert!(!session.active().unwrap().action_timeline.steps[0].enabled);
        assert!(session.active().unwrap().action_timeline.steps[1].broken.as_ref().unwrap().contains("import"));
        assert_eq!(layer_names(&session), ["Background"]);
        assert!(session.undo());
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
    fn canvas_edit_keeps_the_edit_and_reports_broken_downstream_actions() {
        let mut session = session();
        session.execute("select.rect", json!({"x": 1, "y": 1, "width": 3, "height": 3})).unwrap();
        session.execute("layer.new.layer", json!({"name": "Later"})).unwrap();
        let marquee = session.active().unwrap().action_timeline.steps()[0].id;
        session.active_mut().unwrap().action_timeline.steps_mut()[1].command = None;
        session.execute("actionTimeline.beginEdit", json!({"step": marquee})).unwrap();

        let result = session.execute("select.transformSelection", json!({"dx": 2, "dy": 3})).unwrap();
        assert_eq!(result["actionTimeline"]["complete"], false);
        let st = session.active().unwrap();
        assert_eq!(st.action_timeline.cursor(), 2);
        assert_eq!(st.action_timeline.steps()[0].params["x"], 3.0);
        assert!(st.doc.selection.as_ref().unwrap().sample_channel(3, 4, 0) > 0.5);
        assert_eq!(layer_names(&session), ["Background"]);
        assert!(st.action_timeline.steps()[1].broken.is_some());
        assert!(session.undo());
        let st = session.active().unwrap();
        assert_eq!(st.action_timeline.steps()[0].params["x"], 1);
        assert!(st.doc.selection.as_ref().unwrap().sample_channel(1, 1, 0) > 0.5);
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
    fn deleting_an_action_retains_broken_later_actions_and_can_be_undone() {
        let mut session = session();
        session.execute("layer.new.layer", json!({"name": "First"})).unwrap();
        session.execute("layer.new.layer", json!({"name": "Later"})).unwrap();
        let first = session.active().unwrap().action_timeline.steps()[0].id;
        session.active_mut().unwrap().action_timeline.steps_mut()[1].command = None;
        let result = session.execute("actionTimeline.delete", json!({"step": first})).unwrap();
        assert_eq!(result["replay"]["complete"], false);
        assert_eq!(layer_names(&session), ["Background"]);
        assert_eq!(session.active().unwrap().action_timeline.steps().len(), 1);
        assert!(session.active().unwrap().action_timeline.steps()[0].broken.is_some());
        assert!(session.undo());
        assert_eq!(layer_names(&session), ["Background", "First", "Later"]);
        assert_eq!(session.active().unwrap().action_timeline.steps().len(), 2);
        assert!(session.active().unwrap().action_timeline.steps()[0].enabled);
    }

    #[test]
    fn undo_redo_and_branching_restore_matching_timeline_versions() {
        let mut session = session();
        session.execute("layer.new.layer", json!({"name": "First"})).unwrap();
        session.execute("layer.new.layer", json!({"name": "Second"})).unwrap();
        let removed = session.active().unwrap().action_timeline.steps()[1].id;
        session.execute("edit.undo", json!({})).unwrap();
        assert_eq!(layer_names(&session), ["Background", "First"]);
        assert_eq!(session.active().unwrap().action_timeline.steps().len(), 1);
        session.execute("edit.redo", json!({})).unwrap();
        assert_eq!(layer_names(&session), ["Background", "First", "Second"]);
        assert_eq!(session.active().unwrap().action_timeline.steps()[1].id, removed);
        assert!(session.undo());
        session.execute("layer.new.layer", json!({"name": "Branch"})).unwrap();
        assert!(!session.redo());
        assert_eq!(layer_names(&session), ["Background", "First", "Branch"]);
        assert!(session.active().unwrap().action_timeline.steps().iter().all(|step| step.id != removed));
    }

    #[test]
    fn rollback_navigation_is_not_an_undo_step_and_redo_restores_the_evaluated_image() {
        let mut session = session();
        session.execute("layer.new.layer", json!({"name": "First"})).unwrap();
        session.execute("layer.new.layer", json!({"name": "Second"})).unwrap();
        let history = session.active().unwrap().history.current_id();
        session.execute("actionTimeline.select", json!({"position": 0})).unwrap();
        assert_eq!(session.active().unwrap().history.current_id(), history);
        assert!(session.undo());
        assert_eq!(layer_names(&session), ["Background", "First"]);
        assert_eq!(session.active().unwrap().action_timeline.steps().len(), 1);
        assert!(session.redo());
        assert_eq!(layer_names(&session), ["Background", "First", "Second"]);
        assert_eq!(session.active().unwrap().action_timeline.cursor(), 2);
    }

    #[test]
    fn parameter_edits_undo_with_their_document_and_recover_blocked_dependents() {
        let mut session = session();
        session.execute("layer.new.layer", json!({"name": "Target"})).unwrap();
        session.execute("layer.setProps", json!({"layer": "Target", "opacity": 0.5})).unwrap();
        session.execute("layer.new.layer", json!({"name": "Later"})).unwrap();
        // Keep the named dependency explicit; a normal one-layer edit records an active-layer target.
        session.active_mut().unwrap().action_timeline.steps_mut()[1].params["layer"] = json!("Target");
        let first = session.active().unwrap().action_timeline.steps()[0].id;
        let result = session.execute("actionTimeline.setParams", json!({"step": first, "params": {"name": "Renamed"}})).unwrap();
        assert_eq!(result["replay"]["complete"], false);
        let timeline = &session.active().unwrap().action_timeline;
        assert!(timeline.steps()[1].broken.is_some());
        assert!(timeline.steps()[2].broken.as_ref().unwrap().contains("Blocked"));
        assert_eq!(layer_names(&session), ["Background", "Renamed"]);
        assert!(session.undo());
        assert_eq!(layer_names(&session), ["Background", "Target", "Later"]);
        assert_eq!(session.active().unwrap().action_timeline.steps()[0].params["name"], "Target");
        assert!(session.redo());
        assert_eq!(layer_names(&session), ["Background", "Renamed"]);
        session.execute("actionTimeline.setParams", json!({"step": first, "params": {"name": "Target"}})).unwrap();
        assert_eq!(layer_names(&session), ["Background", "Target", "Later"]);
        assert!(session.active().unwrap().action_timeline.steps().iter().all(|step| step.broken.is_none()));
    }

    #[test]
    fn insertion_keeps_a_failed_dependent_and_undo_restores_the_original_result() {
        let mut session = session();
        session.execute("layer.new.layer", json!({"name": "Target"})).unwrap();
        session.execute("layer.new.layer", json!({"name": "Other"})).unwrap();
        session.execute("layer.setProps", json!({"layer": "Target", "opacity": 0.5})).unwrap();
        let dependent = session.active().unwrap().action_timeline.steps()[2].id;
        session.execute("actionTimeline.select", json!({"position": 2})).unwrap();
        // A query while browsing must not replace the history state's evaluated checkpoint.
        session.execute("actionTimeline.list", json!({})).unwrap();
        let result = session.execute("layer.delete", json!({"layer": "Target"})).unwrap();
        assert_eq!(layer_names(&session), ["Background", "Other"]);
        assert!(result["result"].is_null());
        assert_eq!(result["actionTimeline"]["broken"][0]["step"], dependent);
        assert_eq!(session.active().unwrap().action_timeline.steps()[3].id, dependent);
        assert!(session.undo());
        assert_eq!(layer_names(&session), ["Background", "Target", "Other"]);
        assert_eq!(session.active().unwrap().action_timeline.steps().len(), 3);
    }

    #[test]
    fn timeline_edits_are_one_history_step_even_without_single_state_actions() {
        let mut session = session();
        session.execute("actions.setHistory", json!({"singleState": false})).unwrap();
        session.execute("layer.new.layer", json!({"name": "First"})).unwrap();
        session.execute("layer.new.layer", json!({"name": "Second"})).unwrap();
        let first = session.active().unwrap().action_timeline.steps()[0].id;
        session.execute("actionTimeline.setEnabled", json!({"step": first, "enabled": false})).unwrap();
        assert_eq!(layer_names(&session), ["Background", "Second"]);
        assert!(session.undo());
        assert_eq!(layer_names(&session), ["Background", "First", "Second"]);
        assert!(session.active().unwrap().action_timeline.steps()[0].enabled);
        assert!(session.redo());
        assert_eq!(layer_names(&session), ["Background", "Second"]);
        assert!(!session.active().unwrap().action_timeline.steps()[0].enabled);
    }

    #[test]
    fn a_broken_unreplayable_action_can_be_deleted_to_unblock_later_work() {
        let mut session = session();
        for name in ["First", "Unreplayable", "Later"] {
            session.execute("layer.new.layer", json!({"name": name})).unwrap();
        }
        let first = session.active().unwrap().action_timeline.steps()[0].id;
        let second = session.active().unwrap().action_timeline.steps()[1].id;
        session.active_mut().unwrap().action_timeline.steps_mut()[1].command = None;
        session.execute("actionTimeline.setEnabled", json!({"step": first, "enabled": false})).unwrap();
        assert!(session.active().unwrap().action_timeline.steps()[2].broken.is_some());
        let result = session.execute("actionTimeline.delete", json!({"step": second})).unwrap();
        assert_eq!(result["replay"]["complete"], true);
        assert_eq!(layer_names(&session), ["Background", "Later"]);
        assert!(session.active().unwrap().action_timeline.steps().iter().all(|step| step.broken.is_none()));
    }

    #[test]
    fn history_panel_moves_and_limits_keep_timeline_versions_document_local() {
        let mut session = session();
        session.active_mut().unwrap().history.max_states = 2;
        for name in ["First", "Second", "Third", "Fourth"] {
            session.execute("layer.new.layer", json!({"name": name})).unwrap();
        }
        {
            let st = session.active().unwrap();
            assert!(st.timeline_history.0.len() <= st.history.kept_ids().count());
            assert!(st.action_timeline.steps().len() <= st.history.max_states);
        }
        let original = session.active().unwrap().doc.id;
        session.execute("file.new", json!({"width": 8, "height": 8})).unwrap();
        session.execute("layer.new.layer", json!({"name": "Separate"})).unwrap();
        session.execute("history.stepBackward", json!({})).unwrap();
        assert!(session.active().unwrap().action_timeline.steps().is_empty());
        session.execute("history.stepForward", json!({})).unwrap();
        assert_eq!(session.active().unwrap().action_timeline.steps().len(), 1);
        session.execute("document.activate", json!({"document": 0})).unwrap();
        assert_eq!(session.active().unwrap().doc.id, original);
        assert_eq!(session.active().unwrap().action_timeline.steps().len(), 2);
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_running_document_job_allows_listing_but_refuses_timeline_mutation() {
        let mut session = session();
        session.execute("layer.new.layer", json!({"name": "First"})).unwrap();
        let crate::jobs::Started::Job(job) =
            session.start_job("test.timeline.lock", json!({}), "Timeline test", true, |_| Ok(()), |_, ()| Ok(json!({}))).unwrap()
        else {
            panic!("expected a background job");
        };
        assert!(session.execute("actionTimeline.select", json!({"position": 0})).is_err());
        assert_eq!(layer_names(&session), ["Background", "First"]);
        assert_eq!(session.execute("actionTimeline.list", json!({})).unwrap()["cursor"], 1);
        session.wait_job(job).unwrap();
        session.execute("actionTimeline.select", json!({"position": 0})).unwrap();
        assert_eq!(layer_names(&session), ["Background"]);
    }
}
