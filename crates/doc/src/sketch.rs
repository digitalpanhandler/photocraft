//! Persistent construction geometry, independent of the active raster selection.

use serde::{Deserialize, Serialize};

/// Editable text and the exact font data and evaluated contours that produced it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, craft_ui_macros::PlainData)]
pub struct SketchText {
    pub id: u64,
    pub text: String,
    pub font: String,
    pub style: String,
    pub size: f64,
    /// Origin of the first baseline in document pixels.
    pub origin: [f64; 2],
    pub outline: crate::Path,
    /// The selected font file, stored as a native-file resource.
    #[serde(skip)]
    pub font_data: std::sync::Arc<Vec<u8>>,
    pub font_index: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, craft_ui_macros::PlainData)]
pub struct Vertex {
    /// Legacy sketch point, retained so version-3 polygon documents remain readable.
    pub id: u64,
    pub point: [f64; 2],
}

/// A persistent construction point. Curves share point identities at joined ends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, craft_ui_macros::PlainData)]
pub struct SketchPoint {
    pub id: u64,
    pub point: [f64; 2],
}

/// A sketch curve. Analytic circle and arc values are retained rather than flattened.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, craft_ui_macros::PlainData)]
#[serde(rename_all = "camelCase")]
pub enum SketchEntity {
    Line { id: u64, from: u64, to: u64 },
    Circle { id: u64, center: u64, radius: f64 },
    Arc { id: u64, from: u64, to: u64, center: [f64; 2], clockwise: bool },
}

impl SketchEntity {
    pub fn id(&self) -> u64 {
        match *self {
            Self::Line { id, .. } | Self::Circle { id, .. } | Self::Arc { id, .. } => id,
        }
    }

    pub fn endpoints(&self) -> Option<[u64; 2]> {
        match *self {
            Self::Line { from, to, .. } | Self::Arc { from, to, .. } => Some([from, to]),
            Self::Circle { .. } => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, craft_ui_macros::PlainData)]
#[serde(rename_all = "camelCase")]
pub enum CornerKind {
    Fillet,
    Chamfer,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, craft_ui_macros::PlainData)]
pub struct Corner {
    pub edges: [u64; 2],
    pub kind: CornerKind,
    pub size: f64,
    /// Optional fillet radii at the chamfer ends, keyed by `edges`.
    #[serde(default, skip_serializing_if = "no_end_radii")]
    pub end_radii: [f64; 2],
}

fn no_end_radii(radii: &[f64; 2]) -> bool {
    *radii == [0.0; 2]
}

/// Persistent construction geometry, independent of the active raster selection.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, craft_ui_macros::PlainData)]
pub struct Sketch {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default)]
    pub visible: bool,
    #[serde(default)]
    pub points: Vec<SketchPoint>,
    #[serde(default)]
    pub entities: Vec<SketchEntity>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub texts: Vec<SketchText>,
    /// Largest text identity issued in this sketch, including deleted objects.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub text_id_high_water: u64,
    /// Version-3 polygon input. `normalised()` migrates it to points and entities.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vertices: Vec<Vertex>,
    pub corners: Vec<Corner>,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

impl Sketch {
    pub const MAX_VERTICES: usize = 256;
    pub const MAX_ENTITIES: usize = 2048;
    pub const MAX_SKETCHES: usize = 128;

    pub fn display_name(&self) -> &str {
        if self.name.is_empty() { &self.id } else { &self.name }
    }

    /// A canonical entity-based copy of a legacy polygon sketch.
    pub fn normalised(&self) -> Self {
        if !self.entities.is_empty() || self.vertices.len() < 3 {
            return self.clone();
        }
        let mut sketch = self.clone();
        sketch.points = self.vertices.iter().map(|v| SketchPoint { id: v.id, point: v.point }).collect();
        sketch.entities = self
            .vertices
            .iter()
            .zip(self.vertices.iter().cycle().skip(1))
            .map(|(from, to)| SketchEntity::Line { id: from.id, from: from.id, to: to.id })
            .collect();
        sketch.vertices.clear();
        sketch
    }

    pub fn point(&self, id: u64) -> Option<&SketchPoint> {
        self.points.iter().find(|point| point.id == id)
    }

    pub fn entity(&self, id: u64) -> Option<&SketchEntity> {
        self.entities.iter().find(|entity| entity.id() == id)
    }

    pub fn next_entity_id(&self) -> Option<u64> {
        (1..=u32::MAX as u64).find(|id| !self.entities.iter().any(|entity| entity.id() == *id))
    }

    pub fn next_point_id(&self) -> Option<u64> {
        (1..=u32::MAX as u64).find(|id| !self.points.iter().any(|point| point.id == *id))
    }

    pub fn next_text_id(&self) -> Option<u64> {
        let highest = self.texts.iter().map(|text| text.id).max().unwrap_or(0).max(self.text_id_high_water);
        highest.checked_add(1).filter(|id| *id <= u64::from(u32::MAX))
    }

    /// The common vertex of two distinct, topologically adjacent edges.
    pub fn shared_vertex(&self, edges: [u64; 2]) -> Option<usize> {
        if edges[0] == edges[1] {
            return None;
        }
        if !self.entities.is_empty() {
            let a = self.entity(edges[0])?.endpoints()?;
            let b = self.entity(edges[1])?.endpoints()?;
            let shared = if a[0] == b[0] || a[0] == b[1] {
                a[0]
            } else if a[1] == b[0] || a[1] == b[1] {
                a[1]
            } else {
                return None;
            };
            return self.points.iter().position(|point| point.id == shared);
        }
        if self.vertices.len() < 3 {
            return None;
        }
        let a = self.vertices.iter().position(|v| v.id == edges[0])?;
        let b = self.vertices.iter().position(|v| v.id == edges[1])?;
        let n = self.vertices.len();
        if (a + 1) % n == b {
            Some(b)
        } else if (b + 1) % n == a {
            Some(a)
        } else {
            None
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.id.trim().is_empty() || self.id.len() > 128 || self.id.chars().any(char::is_control) {
            return Err("a sketch needs an identifier of 1..128 bytes without control characters");
        }
        if !self.name.is_empty() && (self.name.trim().is_empty() || self.name.len() > 128 || self.name.chars().any(char::is_control)) {
            return Err("a sketch name needs 1..128 bytes without control characters");
        }
        let mut text_ids = std::collections::BTreeSet::new();
        if self.texts.len() > Self::MAX_ENTITIES || self.text_id_high_water > u64::from(u32::MAX) {
            return Err("the sketch exceeds its text limit");
        }
        for text in &self.texts {
            if !(1..=u64::from(u32::MAX)).contains(&text.id)
                || !text_ids.insert(text.id)
                || text.text.trim().is_empty()
                || text.text.len() > 4096
                || text.font.trim().is_empty()
                || text.font.len() > 256
                || text.style.len() > 256
                || !text.size.is_finite()
                || !(0.01..=10000.0).contains(&text.size)
                || !text.origin.iter().all(|v| v.is_finite() && v.abs() <= 1_000_000.0)
                || text.font_data.is_empty()
                || text.font_data.len() > 64 * 1024 * 1024
                || text.outline.is_empty()
                || text.outline.inverted
                || text.outline.fill_rule != crate::FillRule::EvenOdd
                || text.outline.subpaths.len() > 4096
                || text.outline.subpaths.iter().map(|s| s.knots.len()).sum::<usize>() > 4096
                || text.outline.subpaths.iter().any(|s| {
                    !s.closed
                        || !matches!(s.op, crate::PathOp::Combine | crate::PathOp::Join)
                        || s.knots.len() < 2
                        || s.knots.iter().any(|k| {
                            [k.anchor, k.in_ctrl, k.out_ctrl]
                                .iter()
                                .any(|p| !p.x.is_finite() || !p.y.is_finite() || p.x.abs() > 1_000_000.0 || p.y.abs() > 1_000_000.0)
                        })
                })
            {
                return Err("invalid editable sketch text");
            }
        }
        if self.entities.is_empty() && self.vertices.is_empty() && self.points.is_empty() {
            return Ok(());
        }
        if self.entities.is_empty() && !(3..=Self::MAX_VERTICES).contains(&self.vertices.len()) {
            return Err("a sketch polygon needs 3..256 vertices");
        }
        if self.points.len() > Self::MAX_VERTICES || self.entities.len() > Self::MAX_ENTITIES {
            return Err("the sketch exceeds its geometry limit");
        }
        let mut point_ids = std::collections::BTreeSet::new();
        for point in &self.points {
            if !(1..=u64::from(u32::MAX)).contains(&point.id)
                || !point_ids.insert(point.id)
                || !point.point.iter().all(|v| v.is_finite() && v.abs() <= 1_000_000.0)
            {
                return Err("sketch points need unique positive 32-bit identities and finite coordinates within 1000000 pixels");
            }
        }
        let mut ids = std::collections::BTreeSet::new();
        for vertex in &self.vertices {
            if !(1..=u64::from(u32::MAX)).contains(&vertex.id)
                || !ids.insert(vertex.id)
                || !vertex.point.iter().all(|v| v.is_finite() && v.abs() <= 1_000_000.0)
            {
                return Err("sketch vertices need unique positive 32-bit identities and finite coordinates within 1000000 pixels");
            }
        }
        for entity in &self.entities {
            if !(1..=u64::from(u32::MAX)).contains(&entity.id()) || !ids.insert(entity.id()) {
                return Err("sketch entities need unique positive 32-bit identities");
            }
            match entity {
                SketchEntity::Line { from, to, .. } => {
                    if from == to || !point_ids.contains(from) || !point_ids.contains(to) {
                        return Err("a sketch line needs two distinct existing points");
                    }
                }
                SketchEntity::Circle { center, radius, .. } => {
                    if !point_ids.contains(center) || !radius.is_finite() || !(0.0..=10_000.0).contains(radius) || *radius == 0.0 {
                        return Err("a sketch circle needs an existing centre and positive radius");
                    }
                }
                SketchEntity::Arc { from, to, center, .. } => {
                    if from == to
                        || !point_ids.contains(from)
                        || !point_ids.contains(to)
                        || !center.iter().all(|value| value.is_finite() && value.abs() <= 1_000_000.0)
                    {
                        return Err("a sketch arc needs distinct existing ends and a finite centre");
                    }
                }
            }
        }
        let mut treated = std::collections::BTreeSet::new();
        for corner in &self.corners {
            let vertex = self.shared_vertex(corner.edges).ok_or("choose two distinct connected edges of the same sketch")?;
            if !treated.insert(vertex) || !corner.size.is_finite() || !(0.0..=10_000.0).contains(&corner.size) || corner.size == 0.0 {
                return Err("each corner can have one treatment with a size greater than zero and at most 10000 pixels");
            }
            if corner.end_radii.iter().any(|radius| !radius.is_finite() || !(0.0..=10_000.0).contains(radius))
                || corner.kind != CornerKind::Chamfer && !no_end_radii(&corner.end_radii)
            {
                return Err("endpoint fillets require a chamfer and radii within 0..10000 pixels");
            }
        }
        Ok(())
    }
}
