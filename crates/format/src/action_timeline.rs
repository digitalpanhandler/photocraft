use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use photocraft_doc::Document;
use photocraft_doc::action_timeline::{SavedAction, SavedLayers, SavedStep, SavedTimeline, VERSION};

use crate::convert::{self, Loader, Sink};
use crate::manifest::{ActionStepM, ActionTimelineM};
use crate::{FormatError, Result};

pub(crate) fn check_version(version: u64) -> Result<()> {
    if !(1..=u64::from(VERSION)).contains(&version) {
        return Err(FormatError::Unsupported(format!("action timeline version {version}; this build supports version {VERSION}")));
    }
    Ok(())
}

fn validate(version: u32, cursor: usize, next_id: u64, ids: impl Iterator<Item = u64>, len: usize) -> Result<()> {
    check_version(u64::from(version))?;
    if cursor > len || next_id == u64::MAX {
        return Err(FormatError::corrupt("invalid action timeline cursor or next id"));
    }
    let mut seen = HashSet::new();
    for id in ids {
        if id >= next_id || !seen.insert(id) {
            return Err(FormatError::corrupt("invalid or duplicate action timeline step id"));
        }
    }
    Ok(())
}

fn check_layers(layers: &SavedLayers, doc: &Document) -> Result<()> {
    if layers.active.is_some_and(|id| doc.layer(id).is_none()) || layers.selected.iter().any(|id| doc.layer(*id).is_none()) {
        return Err(FormatError::corrupt("action timeline target references a missing layer"));
    }
    Ok(())
}

fn check_selection_sources<'a>(actions: impl Iterator<Item = &'a SavedAction>, pending: Option<u64>, cursor: usize, version: u32) -> Result<()> {
    let actions: Vec<_> = actions.collect();
    if version < 2 && (pending.is_some() || actions.iter().any(|action| action.selection_source.is_some())) {
        return Err(FormatError::corrupt("selection-source links require action timeline version 2"));
    }
    let all: HashSet<_> = actions.iter().map(|action| action.id).collect();
    let mut earlier = HashSet::new();
    let mut evaluated = HashSet::new();
    for (position, action) in actions.into_iter().enumerate() {
        if action
            .selection_source
            .is_some_and(|id| all.contains(&id) && !earlier.contains(&id) || !earlier.contains(&id) && action.broken.is_none() && action.unsupported.is_none())
        {
            return Err(FormatError::corrupt("action timeline selection source is missing or not earlier than its consumer"));
        }
        earlier.insert(action.id);
        if position < cursor {
            evaluated.insert(action.id);
        }
    }
    if pending.is_some_and(|id| !evaluated.contains(&id)) {
        return Err(FormatError::corrupt("active action timeline selection source is not evaluated"));
    }
    Ok(())
}

pub(crate) fn save(timeline: &SavedTimeline, root: &Document, sink: &mut dyn Sink) -> Result<ActionTimelineM> {
    validate(timeline.version, timeline.cursor, timeline.next_id, timeline.steps.iter().map(|s| s.action.id), timeline.steps.len())?;
    check_selection_sources(timeline.steps.iter().map(|s| &s.action), timeline.selection_source, timeline.cursor, timeline.version)?;
    check_layers(&timeline.layers, root)?;
    let text_fonts: Vec<_> = timeline.steps.iter().map(|step| step.action.sketch_text.as_ref().map(|text| sink.blob(&text.font_data))).collect();
    let mut checkpoints = Vec::new();
    let mut indices = HashMap::new();
    let mut checkpoint = |doc: &Arc<Document>| -> Result<usize> {
        if doc.action_timeline.is_some() || doc.id != root.id {
            return Err(FormatError::corrupt("nested action timeline or mismatched checkpoint document"));
        }
        if let Some(&index) = indices.get(&Arc::as_ptr(doc)) {
            return Ok(index);
        }
        let index = checkpoints.len();
        checkpoints.push(convert::doc_m(doc, sink)?);
        indices.insert(Arc::as_ptr(doc), index);
        Ok(index)
    };
    let steps = timeline
        .steps
        .iter()
        .zip(text_fonts)
        .map(|(s, sketch_text_font)| {
            check_layers(&s.action.before_layers, &s.before)?;
            check_layers(&s.action.after_layers, &s.after)?;
            if (s.action.command.as_deref() == Some("sketch.text")) != sketch_text_font.is_some() {
                return Err(FormatError::corrupt("missing or unexpected timeline sketch text resource"));
            }
            Ok(ActionStepM { action: s.action.clone(), before: checkpoint(&s.before)?, after: checkpoint(&s.after)?, sketch_text_font })
        })
        .collect::<Result<_>>()?;
    Ok(ActionTimelineM {
        version: timeline.version,
        cursor: timeline.cursor,
        next_id: timeline.next_id,
        selection_source: timeline.selection_source,
        layers: timeline.layers.clone(),
        steps,
        checkpoints,
    })
}

pub(crate) fn load(m: &ActionTimelineM, doc: &Document, loader: &mut Loader<'_>) -> Result<Arc<SavedTimeline>> {
    validate(m.version, m.cursor, m.next_id, m.steps.iter().map(|s| s.action.id), m.steps.len())?;
    check_selection_sources(m.steps.iter().map(|s| &s.action), m.selection_source, m.cursor, m.version)?;
    check_layers(&m.layers, doc)?;
    if !loader.preserve_ids {
        return Err(FormatError::Unsupported("opening an action timeline requires preserved document and layer identifiers".into()));
    }
    let mut checkpoints = Vec::with_capacity(m.checkpoints.len());
    for checkpoint in &m.checkpoints {
        if checkpoint.action_timeline.is_some() || checkpoint.id != doc.id.0 {
            return Err(FormatError::corrupt("nested action timeline or mismatched checkpoint document"));
        }
        let loaded = loader.document(checkpoint)?;
        if !loader.preserve_ids {
            return Err(FormatError::corrupt("action timeline checkpoint identifiers are out of range"));
        }
        checkpoints.push(Arc::new(loaded));
    }
    let steps = m
        .steps
        .iter()
        .map(|step| {
            let get = |index: usize| checkpoints.get(index).cloned().ok_or_else(|| FormatError::corrupt("missing action timeline checkpoint"));
            let before = get(step.before)?;
            let after = get(step.after)?;
            check_layers(&step.action.before_layers, &before)?;
            check_layers(&step.action.after_layers, &after)?;
            let mut action = step.action.clone();
            match (&mut action.sketch_text, &step.sketch_text_font) {
                (Some(text), Some(hash)) if action.command.as_deref() == Some("sketch.text") => {
                    text.font_data = loader.fetch.blob_bounded(hash, 64 * 1024 * 1024)?;
                    if action.params["textId"].as_u64() != Some(text.id) {
                        return Err(FormatError::corrupt("timeline sketch text identity does not match its resource"));
                    }
                    let sketch = photocraft_doc::sketch::Sketch {
                        id: "text-resource".into(),
                        name: String::new(),
                        visible: false,
                        points: Vec::new(),
                        entities: Vec::new(),
                        texts: vec![text.clone()],
                        text_id_high_water: 0,
                        vertices: Vec::new(),
                        corners: Vec::new(),
                    };
                    sketch.validate().map_err(FormatError::corrupt)?;
                }
                (None, None) if action.command.as_deref() != Some("sketch.text") => {}
                _ => return Err(FormatError::corrupt("missing or unexpected timeline sketch text resource")),
            }
            Ok(SavedStep { action, before, after })
        })
        .collect::<Result<_>>()?;
    Ok(Arc::new(SavedTimeline {
        version: m.version,
        cursor: m.cursor,
        next_id: m.next_id,
        selection_source: m.selection_source,
        layers: m.layers.clone(),
        steps,
    }))
}
