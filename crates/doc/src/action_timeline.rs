//! Native-file data for the editable action timeline; evaluation belongs to the engine.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Document, LayerId};

pub const VERSION: u32 = 3;

#[derive(Clone, Debug, PartialEq, craft_ui_macros::PlainData)]
pub struct SavedTimeline {
    pub version: u32,
    pub cursor: usize,
    pub next_id: u64,
    pub selection_source: Option<u64>,
    pub layers: SavedLayers,
    pub steps: Vec<SavedStep>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, craft_ui_macros::PlainData)]
pub struct SavedLayers {
    pub active: Option<LayerId>,
    pub selected: Vec<LayerId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, craft_ui_macros::PlainData)]
pub struct SavedAction {
    pub id: u64,
    pub label: String,
    pub command: Option<String>,
    #[plain_data(assume = "JSON values: plain data")]
    pub params: Value,
    #[plain_data(assume = "JSON values: plain data")]
    pub edits: Vec<Value>,
    pub enabled: bool,
    pub unsupported: Option<String>,
    pub broken: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_source: Option<u64>,
    /// The text recipe's frozen font and contours, retained even while its step is suppressed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sketch_text: Option<crate::sketch::SketchText>,
    pub before_layers: SavedLayers,
    pub after_layers: SavedLayers,
}

#[derive(Clone, Debug, PartialEq, craft_ui_macros::PlainData)]
pub struct SavedStep {
    pub action: SavedAction,
    pub before: Arc<Document>,
    pub after: Arc<Document>,
}
