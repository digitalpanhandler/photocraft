//! Editable sketch text: shaping uses PhotoCraft's text engine, not raster text.

use std::sync::Arc;

use photocraft_doc::sketch::{Sketch, SketchText};
use photocraft_doc::text::{CharStyle, TextRun};
use photocraft_doc::{FillRule, Knot, Path, PathOp, Subpath, TextLayer};
use photocraft_geom::{Affine, Point};
use photocraft_text::render::PathEl;
use serde_json::Value;

use crate::{EngineError, Result};

const CMD: &str = "sketch.text";
const ALIAS: &str = "PhotoCraft Sketch Captured Face";
const MAX_FONT_BYTES: usize = 64 * 1024 * 1024;

fn bad(message: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: CMD.into(), msg: message.into() }
}

fn layer(text: &str, family: &str, style: &photocraft_text::FaceInfo, size: f64) -> TextLayer {
    let style = CharStyle {
        font_family: family.into(),
        font_style: style.style.clone(),
        postscript_name: style.postscript_name.clone(),
        weight: style.weight.round().clamp(1.0, 1000.0) as u16,
        italic: style.italic,
        size_pt: size as f32,
        ..Default::default()
    };
    TextLayer { text: text.into(), font_family: family.into(), size_pt: size as f32, runs: vec![TextRun { len: text.len(), style }], ..Default::default() }
}

fn face(engine: &mut photocraft_text::TextEngine, family: &str, style: &str) -> Result<photocraft_text::FaceInfo> {
    if !engine.has_family(family) {
        return Err(bad(format!("font family '{family}' is unavailable")));
    }
    if !style.is_empty() {
        return engine.fonts.named_face(family, style).ok_or_else(|| bad(format!("font style '{style}' is unavailable")));
    }
    engine
        .fonts
        .faces(family)
        .into_iter()
        .min_by_key(|face| (face.italic, (face.weight - 400.0).abs() as u32))
        .ok_or_else(|| bad("the font has no usable face"))
}

fn contours(elements: &[PathEl]) -> Result<Vec<Subpath>> {
    let mut result = Vec::new();
    let mut knots: Vec<Knot> = Vec::new();
    let point = |p: [f64; 2]| Point::new(p[0], p[1]);
    for element in elements {
        match *element {
            PathEl::MoveTo(p) if knots.is_empty() => knots.push(Knot::corner(p[0], p[1])),
            PathEl::LineTo(p) if !knots.is_empty() => knots.push(Knot::corner(p[0], p[1])),
            PathEl::QuadTo(c, p) if !knots.is_empty() => {
                let last = knots.last_mut().ok_or_else(|| bad("invalid glyph contour"))?;
                let a = last.anchor;
                last.out_ctrl = Point::new(a.x + (c[0] - a.x) * (2.0 / 3.0), a.y + (c[1] - a.y) * (2.0 / 3.0));
                let b = point(p);
                knots.push(Knot {
                    anchor: b,
                    in_ctrl: Point::new(p[0] + (c[0] - p[0]) * (2.0 / 3.0), p[1] + (c[1] - p[1]) * (2.0 / 3.0)),
                    out_ctrl: b,
                    smooth: false,
                });
            }
            PathEl::CurveTo(a, b, p) if !knots.is_empty() => {
                knots.last_mut().ok_or_else(|| bad("invalid glyph contour"))?.out_ctrl = point(a);
                let anchor = point(p);
                knots.push(Knot { anchor, in_ctrl: point(b), out_ctrl: anchor, smooth: false });
            }
            PathEl::Close if knots.len() >= 2 => {
                if knots.first().map(|k| k.anchor) == knots.last().map(|k| k.anchor) {
                    let last = knots.pop().ok_or_else(|| bad("invalid glyph contour"))?;
                    knots[0].in_ctrl = last.in_ctrl;
                }
                if knots.len() < 2 {
                    return Err(bad("the font contains a degenerate outline"));
                }
                result.push(Subpath { closed: true, knots: std::mem::take(&mut knots), op: if result.is_empty() { PathOp::Combine } else { PathOp::Join } });
            }
            _ => return Err(bad("the font contains an open or invalid outline")),
        }
    }
    if !knots.is_empty() {
        return Err(bad("the font contains an open outline"));
    }
    Ok(result)
}

fn shape(engine: &mut photocraft_text::TextEngine, layer: &TextLayer, origin: [f64; 2]) -> Result<(photocraft_text::TextLayout, Path)> {
    let layout = engine.layout(layer, 72.0);
    if layout.glyphs.iter().any(|g| g.id == 0) {
        return Err(bad("the font cannot shape every character"));
    }
    let baseline = layout.lines.first().ok_or_else(|| bad("the text has no baseline"))?.baseline;
    let transform = Affine { m: [1.0, 0.0, 0.0, 1.0, origin[0], origin[1] - f64::from(baseline)] };
    let glyphs = photocraft_text::render::glyph_outlines(&layout, &transform, None);
    let mut has_outline = vec![false; layout.glyphs.len()];
    for glyph in &glyphs {
        if let Some(found) = has_outline.get_mut(glyph.glyph_index) {
            *found = true;
        }
    }
    for (i, _) in layout.glyphs.iter().enumerate() {
        if !has_outline[i]
            && layout
                .glyph_ranges
                .get(i)
                .and_then(|range| layer.text.get(range.clone()))
                .is_some_and(|s| s.chars().any(|c| !c.is_whitespace() && !c.is_control()))
        {
            return Err(bad("the font has no usable outline for a character"));
        }
    }
    let mut subpaths = Vec::new();
    for glyph in glyphs {
        subpaths.extend(contours(&glyph.elements)?);
    }
    if subpaths.is_empty() {
        return Err(bad("the text has no drawable outlines"));
    }
    let path = Path { subpaths, fill_rule: FillRule::EvenOdd, inverted: false };
    photocraft_vector::flatten::validate_path(&path).map_err(bad)?;
    Ok((layout, path))
}

fn checked(text: SketchText) -> Result<SketchText> {
    let sketch = Sketch {
        id: "text-preview".into(),
        name: String::new(),
        visible: false,
        points: Vec::new(),
        entities: Vec::new(),
        texts: vec![text],
        text_id_high_water: 0,
        vertices: Vec::new(),
        corners: Vec::new(),
    };
    sketch.validate().map_err(bad)?;
    sketch.texts.into_iter().next().ok_or_else(|| bad("the text could not be evaluated"))
}

/// Lay out the live editor's text, including an empty insertion point, using its captured face.
pub fn layout(params: &Value, previous: Option<&SketchText>) -> Result<photocraft_text::TextLayout> {
    let string = |key| params.get(key).and_then(Value::as_str).ok_or_else(|| bad(format!("{key} must be text")));
    let text = string("text")?;
    let font = string("font")?;
    let style = params.get("fontStyle").map_or(Ok(""), |v| v.as_str().ok_or_else(|| bad("fontStyle must be text")))?;
    let size = params.get("size").and_then(Value::as_f64).ok_or_else(|| bad("size must be finite"))?;
    if text.len() > 4096 || font.trim().is_empty() || font.len() > 256 || style.len() > 256 || !(0.01..=10000.0).contains(&size) {
        return Err(bad("invalid text, font or size"));
    }
    if let Some(old) = previous.filter(|old| old.font == font && old.style == style) {
        let mut engine = photocraft_text::TextEngine::new();
        if old.font_data.is_empty() || old.font_data.len() > MAX_FONT_BYTES || engine.register_font_data_as(old.font_data.as_ref().clone(), ALIAS).is_empty() {
            return Err(bad("the captured font cannot be loaded"));
        }
        let selected = face(&mut engine, ALIAS, style)?;
        return Ok(engine.layout(&layer(text, ALIAS, &selected, size), 72.0));
    }
    let mut engine = photocraft_text::shared().lock().unwrap_or_else(|e| e.into_inner());
    let selected = face(&mut engine, font, style)?;
    Ok(engine.layout(&layer(text, font, &selected, size), 72.0))
}

/// Evaluate an editable text object for command validation or a canvas preview.
/// `previous` supplies the exact captured font when its family and style are unchanged.
pub fn evaluate(params: &Value, id: u64, previous: Option<&SketchText>) -> Result<SketchText> {
    let get = |key| params.get(key).and_then(Value::as_str).ok_or_else(|| bad(format!("{key} must be text")));
    let text = get("text")?;
    let font = get("font")?;
    let style = params.get("fontStyle").map_or(Ok(""), |v| v.as_str().ok_or_else(|| bad("fontStyle must be text")))?;
    let number = |key| params.get(key).and_then(Value::as_f64).filter(|n| n.is_finite()).ok_or_else(|| bad(format!("{key} must be finite")));
    let size = number("size")?;
    let origin = [number("x")?, number("y")?];
    if id == 0
        || id > u64::from(u32::MAX)
        || text.trim().is_empty()
        || text.len() > 4096
        || font.trim().is_empty()
        || font.len() > 256
        || style.len() > 256
        || !(0.01..=10000.0).contains(&size)
        || origin.iter().any(|n| n.abs() > 1_000_000.0)
    {
        return Err(bad("invalid text, font, size, origin or text identity"));
    }
    let previous = previous.filter(|old| old.font == font && old.style == style);
    if let Some(old) = previous.filter(|old| old.text == text && old.size == size) {
        let mut result = old.clone();
        let delta = [origin[0] - old.origin[0], origin[1] - old.origin[1]];
        result.origin = origin;
        result.outline = old.outline.transform(&Affine { m: [1.0, 0.0, 0.0, 1.0, delta[0], delta[1]] });
        result.id = id;
        return checked(result);
    }
    let (bytes, index) = if let Some(old) = previous {
        (old.font_data.clone(), old.font_index)
    } else {
        let mut engine = photocraft_text::shared().lock().unwrap_or_else(|e| e.into_inner());
        let selected = face(&mut engine, font, style)?;
        let (layout, _) = shape(&mut engine, &layer(text, font, &selected, size), origin)?;
        let first = layout.glyphs.first().and_then(|glyph| layout.faces.get(glyph.face as usize)).ok_or_else(|| bad("the text has no font face"))?;
        let bytes: &[u8] = first.font.data.as_ref();
        if bytes.len() > MAX_FONT_BYTES || photocraft_text::cjk::face_index_for_family_checked(bytes, font).is_none() {
            return Err(bad("the requested face cannot be captured without font substitution"));
        }
        if layout
            .glyphs
            .iter()
            .any(|glyph| layout.faces.get(glyph.face as usize).is_none_or(|f| f.font.index != first.font.index || f.font.data.as_ref() != bytes))
        {
            return Err(bad("the text needs a fallback font; choose a font that covers it"));
        }
        (Arc::new(bytes.to_vec()), first.font.index)
    };
    if bytes.is_empty() || bytes.len() > MAX_FONT_BYTES {
        return Err(bad("the captured font is missing or too large"));
    }
    let mut engine = photocraft_text::TextEngine::new();
    if engine.register_font_data_as(bytes.as_ref().clone(), ALIAS).is_empty() {
        return Err(bad("the captured font cannot be loaded"));
    }
    let selected = face(&mut engine, ALIAS, style)?;
    let (layout, outline) = shape(&mut engine, &layer(text, ALIAS, &selected, size), origin)?;
    if layout.glyphs.iter().any(|glyph| layout.faces.get(glyph.face as usize).is_none_or(|f| f.font.index != index || f.font.data.as_ref() != bytes.as_slice()))
    {
        return Err(bad("the captured face cannot shape this text without substitution"));
    }
    checked(SketchText { id, text: text.into(), font: font.into(), style: style.into(), size, origin, outline, font_data: bytes, font_index: index })
}
