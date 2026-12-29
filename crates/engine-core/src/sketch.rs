//! Sketch construction and selection generation. Geometry never lives in the active pixel mask.

use photocraft_color::PixelFormat;
use photocraft_doc::sketch::{Corner, CornerKind, Sketch, SketchEntity, SketchPoint, Vertex};
use photocraft_doc::{Document, FillRule, Knot, Path, PathOp, Subpath};
use photocraft_raster::Surface;
use serde_json::{Value, json};

use crate::commands::CommandSpec;
use crate::{EngineError, Result, Session};

fn bad(command: &str, message: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: command.into(), msg: message.into() }
}

type EdgeEndpoints = ([[f64; 2]; 2], bool);

fn number(command: &str, p: &Value, key: &str) -> Result<f64> {
    p.get(key)
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && v.abs() <= 1_000_000.0)
        .ok_or_else(|| bad(command, format!("{key} must be a finite number within 1000000 pixels")))
}

fn edge(command: &str, p: &Value, key: &str) -> Result<u64> {
    p.get(key).and_then(Value::as_u64).ok_or_else(|| bad(command, format!("{key} must identify an edge or vertex")))
}

fn point(command: &str, p: &Value, key: &str) -> Result<[f64; 2]> {
    let values = p.get(key).and_then(Value::as_array).ok_or_else(|| bad(command, format!("{key} must be an [x,y] point")))?;
    if values.len() != 2 {
        return Err(bad(command, format!("{key} must contain two coordinates")));
    }
    let value = [values[0].as_f64(), values[1].as_f64()];
    value
        .map(|v| v.filter(|v| v.is_finite() && v.abs() <= 1_000_000.0))
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .and_then(|v| v.try_into().ok())
        .ok_or_else(|| bad(command, format!("{key} must be a finite point within 1000000 pixels")))
}

fn identifier<'a>(command: &str, p: &'a Value) -> Result<&'a str> {
    p.get("sketch").and_then(Value::as_str).ok_or_else(|| bad(command, "choose a sketch"))
}

pub fn find<'a>(doc: &'a Document, id: &str) -> Result<&'a Sketch> {
    doc.sketches.iter().find(|sketch| sketch.id == id).ok_or_else(|| bad("sketch", format!("sketch \"{id}\" is missing")))
}

pub fn is_open_endpoint(sketch: &Sketch, id: u64) -> bool {
    !sketch.entities.iter().any(|entity| matches!(entity, SketchEntity::Circle { center, .. } if *center == id))
        && sketch.entities.iter().filter_map(SketchEntity::endpoints).flatten().filter(|point| *point == id).count() == 1
}

fn join_coincident_endpoint(sketch: &mut Sketch, id: u64, command: &str) -> Result<()> {
    if !is_open_endpoint(sketch, id) {
        return Ok(());
    }
    let coordinate = sketch.point(id).ok_or_else(|| bad(command, "the referenced point is missing"))?.point;
    let target = sketch
        .points
        .iter()
        .find(|point| point.id != id && (point.point[0] - coordinate[0]).hypot(point.point[1] - coordinate[1]) < 1e-6 && is_open_endpoint(sketch, point.id))
        .map(|point| point.id);
    let Some(target) = target else { return Ok(()) };
    if sketch.entities.iter().filter_map(SketchEntity::endpoints).any(|ends| ends.contains(&id) && ends.contains(&target)) {
        return Err(bad(command, "joining the ends of the same curve would collapse it"));
    }
    for entity in &mut sketch.entities {
        if let SketchEntity::Line { from, to, .. } | SketchEntity::Arc { from, to, .. } = entity {
            if *from == id {
                *from = target;
            }
            if *to == id {
                *to = target;
            }
        }
    }
    sketch.points.retain(|point| point.id != id);
    Ok(())
}

pub fn translated(sketch: &Sketch, delta: [f64; 2]) -> std::result::Result<Sketch, String> {
    if !delta.iter().all(|value| value.is_finite()) {
        return Err("sketch movement needs finite offsets".into());
    }
    let mut sketch = sketch.normalised();
    for point in &mut sketch.points {
        point.point = [point.point[0] + delta[0], point.point[1] + delta[1]];
    }
    for entity in &mut sketch.entities {
        if let SketchEntity::Arc { center, .. } = entity {
            *center = [center[0] + delta[0], center[1] + delta[1]];
        }
    }
    let transform = photocraft_geom::Affine { m: [1.0, 0.0, 0.0, 1.0, delta[0], delta[1]] };
    for text in &mut sketch.texts {
        text.origin = [text.origin[0] + delta[0], text.origin[1] + delta[1]];
        text.outline = text.outline.transform(&transform);
    }
    sketch.validate().map_err(str::to_owned)?;
    Ok(sketch)
}

fn cross(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn line_intersection(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> Option<([f64; 2], f64, f64)> {
    let r = [b[0] - a[0], b[1] - a[1]];
    let s = [d[0] - c[0], d[1] - c[1]];
    let denominator = r[0] * s[1] - r[1] * s[0];
    if denominator.abs() < 1e-9 {
        return None;
    }
    let delta = [c[0] - a[0], c[1] - a[1]];
    let t = (delta[0] * s[1] - delta[1] * s[0]) / denominator;
    let u = (delta[0] * r[1] - delta[1] * r[0]) / denominator;
    if !(-1e-9..=1.0 + 1e-9).contains(&t) || !(-1e-9..=1.0 + 1e-9).contains(&u) {
        return None;
    }
    Some(([a[0] + t * r[0], a[1] + t * r[1]], t, u))
}

fn segments_cross(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2], strict: bool) -> bool {
    let (u, v) = (cross(a, b, c) * cross(a, b, d), cross(c, d, a) * cross(c, d, b));
    (if strict { u < 0.0 && v < 0.0 } else { u <= 0.0 && v <= 0.0 })
        && a[0].min(b[0]) <= c[0].max(d[0])
        && c[0].min(d[0]) <= a[0].max(b[0])
        && a[1].min(b[1]) <= c[1].max(d[1])
        && c[1].min(d[1]) <= a[1].max(b[1])
}

fn at(sketch: &Sketch, id: u64) -> std::result::Result<[f64; 2], String> {
    sketch.point(id).map(|point| point.point).ok_or_else(|| format!("sketch point {id} is missing"))
}

fn cubic_arc(start: [f64; 2], end: [f64; 2], center: [f64; 2], clockwise: bool) -> std::result::Result<Vec<photocraft_doc::Knot>, String> {
    let radius = (start[0] - center[0]).hypot(start[1] - center[1]);
    let end_radius = (end[0] - center[0]).hypot(end[1] - center[1]);
    if radius <= 1e-9 || (radius - end_radius).abs() > 1e-6 * radius.max(1.0) {
        return Err("arc endpoints must lie at the same distance from its centre".into());
    }
    let a0 = (start[1] - center[1]).atan2(start[0] - center[0]);
    let mut delta = (end[1] - center[1]).atan2(end[0] - center[0]) - a0;
    const TAU: f64 = std::f64::consts::TAU;
    if clockwise {
        while delta <= 0.0 {
            delta += TAU;
        }
    } else {
        while delta >= 0.0 {
            delta -= TAU;
        }
    }
    let segments = (delta.abs() / std::f64::consts::FRAC_PI_2).ceil() as usize;
    let mut knots = Vec::with_capacity(segments + 1);
    for i in 0..segments {
        let from_angle = a0 + delta * i as f64 / segments as f64;
        let to_angle = a0 + delta * (i + 1) as f64 / segments as f64;
        let step = to_angle - from_angle;
        let k = 4.0 / 3.0 * (step / 4.0).tan();
        let from = [center[0] + radius * from_angle.cos(), center[1] + radius * from_angle.sin()];
        let to = [center[0] + radius * to_angle.cos(), center[1] + radius * to_angle.sin()];
        let out = [from[0] - k * radius * from_angle.sin(), from[1] + k * radius * from_angle.cos()];
        let incoming = [to[0] + k * radius * to_angle.sin(), to[1] - k * radius * to_angle.cos()];
        if knots.is_empty() {
            knots.push(Knot::smooth(
                photocraft_geom::Point::new(from[0], from[1]),
                photocraft_geom::Point::new(from[0], from[1]),
                photocraft_geom::Point::new(out[0], out[1]),
            ));
        } else {
            let Some(last) = knots.last_mut() else { return Err("the circular arc could not be constructed".into()) };
            last.out_ctrl = photocraft_geom::Point::new(out[0], out[1]);
        }
        knots.push(Knot::smooth(
            photocraft_geom::Point::new(to[0], to[1]),
            photocraft_geom::Point::new(incoming[0], incoming[1]),
            photocraft_geom::Point::new(to[0], to[1]),
        ));
    }
    Ok(knots)
}

#[derive(Clone, Copy)]
struct FilletArc {
    center: [f64; 2],
    radius: f64,
    start: [f64; 2],
    end: [f64; 2],
    direction: f64,
}

fn unit(vector: [f64; 2]) -> Option<[f64; 2]> {
    let length = vector[0].hypot(vector[1]);
    (length.is_finite() && length > 1e-9).then_some([vector[0] / length, vector[1] / length])
}

fn left(vector: [f64; 2]) -> [f64; 2] {
    [-vector[1], vector[0]]
}

fn dot(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn directed_sweep(from: [f64; 2], to: [f64; 2], center: [f64; 2], direction: f64) -> f64 {
    let a = (from[1] - center[1]).atan2(from[0] - center[0]);
    let b = (to[1] - center[1]).atan2(to[0] - center[0]);
    if direction > 0.0 { (b - a).rem_euclid(std::f64::consts::TAU) } else { (a - b).rem_euclid(std::f64::consts::TAU) }
}

fn line_fillet(prev: [f64; 2], vertex: [f64; 2], next: [f64; 2], radius: f64) -> std::result::Result<(FilletArc, f64), String> {
    let incoming = unit([vertex[0] - prev[0], vertex[1] - prev[1]]).ok_or_else(|| "a corner edge has no length".to_owned())?;
    let outgoing = unit([next[0] - vertex[0], next[1] - vertex[1]]).ok_or_else(|| "a corner edge has no length".to_owned())?;
    let turn = incoming[0] * outgoing[1] - incoming[1] * outgoing[0];
    let angle = turn.atan2(dot(incoming, outgoing));
    if !angle.is_finite() || angle.abs() < 1e-9 || (std::f64::consts::PI - angle.abs()).abs() < 1e-9 {
        return Err("these edges do not form a corner that can be rounded".into());
    }
    let tangent = radius * (angle * 0.5).tan().abs();
    let direction = angle.signum();
    let start = [vertex[0] - incoming[0] * tangent, vertex[1] - incoming[1] * tangent];
    let end = [vertex[0] + outgoing[0] * tangent, vertex[1] + outgoing[1] * tangent];
    let normal = left(incoming);
    let center = [start[0] + normal[0] * direction * radius, start[1] + normal[1] * direction * radius];
    Ok((FilletArc { center, radius, start, end, direction }, tangent))
}

fn arc_knots(arc: FilletArc) -> std::result::Result<Vec<Knot>, String> {
    cubic_arc(arc.start, arc.end, arc.center, arc.direction > 0.0)
}

fn point_on_arc(arc: FilletArc, point: [f64; 2]) -> bool {
    let radius_error = (point[0] - arc.center[0]).hypot(point[1] - arc.center[1]) - arc.radius;
    if radius_error.abs() > 1e-6 * arc.radius.max(1.0) {
        return false;
    }
    let whole = directed_sweep(arc.start, arc.end, arc.center, arc.direction);
    let partial = directed_sweep(arc.start, point, arc.center, arc.direction);
    partial <= whole + 1e-7
}

fn arc_line_blend(previous: FilletArc, vertex: [f64; 2], next: [f64; 2], radius: f64) -> std::result::Result<FilletArc, String> {
    let line = unit([next[0] - vertex[0], next[1] - vertex[1]]).ok_or_else(|| "a corner edge has no length".to_owned())?;
    let normal = left(line);
    let mut candidates = Vec::new();
    for direction in [-1.0, 1.0] {
        let separation = if direction == previous.direction { (radius - previous.radius).abs() } else { radius + previous.radius };
        let offset = [vertex[0] + normal[0] * direction * radius - previous.center[0], vertex[1] + normal[1] * direction * radius - previous.center[1]];
        let projection = dot(offset, line);
        let discriminant = projection * projection - (dot(offset, offset) - separation * separation);
        if discriminant < -1e-8 {
            continue;
        }
        let root = discriminant.max(0.0).sqrt();
        for along in [-projection - root, -projection + root] {
            if along <= 1e-8 || along > (next[0] - vertex[0]).hypot(next[1] - vertex[1]) + 1e-7 {
                continue;
            }
            let center = [vertex[0] + line[0] * along + normal[0] * direction * radius, vertex[1] + line[1] * along + normal[1] * direction * radius];
            let distance = (center[0] - previous.center[0]).hypot(center[1] - previous.center[1]);
            if distance <= 1e-9 {
                continue;
            }
            let delta = [center[0] - previous.center[0], center[1] - previous.center[1]];
            let contact = if direction == previous.direction {
                let factor = if previous.radius >= radius { previous.radius / distance } else { -previous.radius / distance };
                [previous.center[0] + delta[0] * factor, previous.center[1] + delta[1] * factor]
            } else {
                [previous.center[0] + delta[0] * previous.radius / distance, previous.center[1] + delta[1] * previous.radius / distance]
            };
            if !point_on_arc(previous, contact) {
                continue;
            }
            let previous_radial = [(contact[0] - previous.center[0]) / previous.radius, (contact[1] - previous.center[1]) / previous.radius];
            let new_radial = [(contact[0] - center[0]) / radius, (contact[1] - center[1]) / radius];
            let old_tangent = left(previous_radial).map(|value| value * previous.direction);
            let new_tangent = left(new_radial).map(|value| value * direction);
            if dot(old_tangent, new_tangent) < 1.0 - 1e-6 {
                continue;
            }
            let end = [vertex[0] + line[0] * along, vertex[1] + line[1] * along];
            let sweep = directed_sweep(contact, end, center, direction);
            let retained_sweep = directed_sweep(previous.start, contact, previous.center, previous.direction);
            let previous_sweep = directed_sweep(previous.start, previous.end, previous.center, previous.direction);
            if sweep <= 1e-8 || sweep >= std::f64::consts::PI - 1e-8 || retained_sweep <= 1e-8 || retained_sweep > previous_sweep + 1e-7 {
                continue;
            }
            candidates.push((sweep, FilletArc { center, radius, start: contact, end, direction }));
        }
    }
    candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
    candidates
        .into_iter()
        .next()
        .map(|(_, arc)| arc)
        .ok_or_else(|| "the neighbouring fillet cannot blend tangentially without reversing the remaining geometry".into())
}

fn chamfer_line_blend(cuts: [[f64; 2]; 2], vertex: [f64; 2], next: [f64; 2], radius: f64) -> std::result::Result<FilletArc, String> {
    let bevel = unit([cuts[1][0] - cuts[0][0], cuts[1][1] - cuts[0][1]]).ok_or_else(|| "the chamfer has no remaining straight section".to_owned())?;
    let line = unit([next[0] - vertex[0], next[1] - vertex[1]]).ok_or_else(|| "a corner edge has no length".to_owned())?;
    let denominator = cross([0.0, 0.0], bevel, line);
    if denominator.abs() < 1e-9 {
        return Err("the chamfer and neighbouring line do not form a roundable corner".into());
    }
    // Intersect the supporting lines, not just their visible segments.
    let delta = [vertex[0] - cuts[1][0], vertex[1] - cuts[1][1]];
    let along = cross([0.0, 0.0], delta, line) / denominator;
    let intersection = [cuts[1][0] + bevel[0] * along, cuts[1][1] + bevel[1] * along];
    if dot([intersection[0] - cuts[0][0], intersection[1] - cuts[0][1]], bevel) <= 0.0
        || dot([next[0] - intersection[0], next[1] - intersection[1]], line) <= 0.0
    {
        return Err("the neighbouring fillet would reverse the chamfer or its connected line".into());
    }
    let (arc, _) = line_fillet(cuts[0], intersection, next, radius)?;
    if !(-1e-7..=1.0 + 1e-7).contains(&line_parameter(cuts[0], cuts[1], arc.start)) || !(-1e-7..=1.0 + 1e-7).contains(&line_parameter(vertex, next, arc.end)) {
        return Err("the neighbouring fillet does not fit the remaining chamfer and line".into());
    }
    Ok(arc)
}

type ChamferGeometry = ([[f64; 2]; 2], [Option<FilletArc>; 2]);

fn round_chamfer_ends(prev: [f64; 2], mut cuts: [[f64; 2]; 2], next: [f64; 2], radii: [f64; 2]) -> std::result::Result<ChamferGeometry, String> {
    let mut arcs = [None; 2];
    if radii[0] > 0.0 {
        let (arc, tangent) = line_fillet(prev, cuts[0], cuts[1], radii[0])?;
        if tangent > (cuts[0][0] - prev[0]).hypot(cuts[0][1] - prev[1]) + 1e-8 || tangent > (cuts[1][0] - cuts[0][0]).hypot(cuts[1][1] - cuts[0][1]) + 1e-8 {
            return Err("the endpoint fillet does not fit the remaining chamfer and line".into());
        }
        cuts[0] = arc.end;
        arcs[0] = Some(arc);
    }
    if radii[1] > 0.0 {
        let (arc, tangent) = line_fillet(cuts[0], cuts[1], next, radii[1])?;
        if tangent > (cuts[1][0] - cuts[0][0]).hypot(cuts[1][1] - cuts[0][1]) + 1e-8 || tangent > (next[0] - cuts[1][0]).hypot(next[1] - cuts[1][1]) + 1e-8 {
            return Err("the endpoint fillets do not fit the remaining chamfer and line".into());
        }
        cuts[1] = arc.start;
        arcs[1] = Some(arc);
    }
    Ok((cuts, arcs))
}

fn chamfer_knots(cuts: [[f64; 2]; 2], arcs: [Option<FilletArc>; 2]) -> std::result::Result<Vec<Knot>, String> {
    let mut knots = Vec::new();
    if let Some(arc) = arcs[0] {
        append_curve_knots(&mut knots, &arc_knots(arc)?);
    }
    append_curve_knots(&mut knots, &[Knot::corner(cuts[0][0], cuts[0][1]), Knot::corner(cuts[1][0], cuts[1][1])]);
    if let Some(arc) = arcs[1] {
        append_curve_knots(&mut knots, &arc_knots(arc)?);
    }
    Ok(knots)
}

fn entity_subpath(sketch: &Sketch, entity: &SketchEntity) -> std::result::Result<Subpath, String> {
    match entity {
        SketchEntity::Line { from, to, .. } => {
            let from = at(sketch, *from)?;
            let to = at(sketch, *to)?;
            Ok(Subpath { closed: false, knots: vec![Knot::corner(from[0], from[1]), Knot::corner(to[0], to[1])], op: Default::default() })
        }
        SketchEntity::Circle { center, radius, .. } => {
            let center = at(sketch, *center)?;
            Ok(photocraft_vector::shapes::ellipse(center[0] - radius, center[1] - radius, radius * 2.0, radius * 2.0).subpaths[0].clone())
        }
        SketchEntity::Arc { from, to, center, clockwise, .. } => {
            Ok(Subpath { closed: false, knots: cubic_arc(at(sketch, *from)?, at(sketch, *to)?, *center, *clockwise)?, op: Default::default() })
        }
    }
}

/// The sketch as drawn, including open chains and unfilled construction geometry.
pub fn display_path(sketch: &Sketch) -> std::result::Result<Path, String> {
    let sketch = sketch.normalised();
    sketch.validate().map_err(str::to_owned)?;
    let mut subpaths = sketch.entities.iter().map(|entity| entity_subpath(&sketch, entity)).collect::<std::result::Result<Vec<_>, _>>()?;
    subpaths.extend(sketch.texts.iter().flat_map(|text| text.outline.subpaths.clone()));
    Ok(Path::new(subpaths))
}

/// The replacement between the two tangent points, without the original sharp corner.
pub fn corner_path(sketch: &Sketch, corner: &Corner) -> std::result::Result<Path, String> {
    if let Some((legacy, index)) = legacy_for_corner(sketch, corner)? {
        let evaluated = evaluate_legacy(&legacy)?;
        let knots = evaluated.corner_knots.get(index).and_then(Clone::clone).ok_or_else(|| "the corner treatment could not be evaluated".to_owned())?;
        return Ok(Path::new(vec![Subpath { closed: false, knots, ..Default::default() }]));
    }

    let vertex = sketch.shared_vertex(corner.edges).and_then(|i| sketch.points.get(i)).ok_or_else(|| "the corner is missing".to_owned())?;
    let mut ends = Vec::new();
    for id in corner.edges {
        let Some(SketchEntity::Line { from, to, .. }) = sketch.entity(id) else {
            return Err("fillets and chamfers require two straight sketch lines".into());
        };
        ends.push(at(sketch, if *from == vertex.id { *to } else { *from })?);
    }
    let v = vertex.point;
    let knots = if corner.kind == CornerKind::Fillet {
        let (arc, tangent) = line_fillet(ends[0], v, ends[1], corner.size)?;
        if tangent > (ends[0][0] - v[0]).hypot(ends[0][1] - v[1]) + 1e-7 || tangent > (ends[1][0] - v[0]).hypot(ends[1][1] - v[1]) + 1e-7 {
            return Err("the corner treatment crosses or reverses its remaining open edges".into());
        }
        arc_knots(arc)?
    } else {
        let cuts = ends
            .iter()
            .map(|end| {
                let length = (end[0] - v[0]).hypot(end[1] - v[1]);
                if length <= 1e-9 {
                    return Err("a corner edge has no length".to_owned());
                }
                if corner.size > length + 1e-10 {
                    return Err("the chamfer distance does not fit within the connected edge".into());
                }
                Ok(Knot::corner(v[0] + (end[0] - v[0]) * corner.size / length, v[1] + (end[1] - v[1]) * corner.size / length))
            })
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let cuts = [[cuts[0].anchor.x, cuts[0].anchor.y], [cuts[1].anchor.x, cuts[1].anchor.y]];
        let (cuts, arcs) = round_chamfer_ends(ends[0], cuts, ends[1], corner.end_radii)?;
        chamfer_knots(cuts, arcs)?
    };
    Ok(Path::new(vec![Subpath { closed: false, knots, ..Default::default() }]))
}

/// One retained endpoint fillet, identified by its chamfer and original support edge.
pub fn chamfer_end_path(sketch: &Sketch, corner: &Corner, edge: u64) -> std::result::Result<Path, String> {
    if let Some((legacy, index)) = legacy_for_corner(sketch, corner)? {
        let evaluated = evaluate_legacy(&legacy)?;
        let knots = evaluated.end_knots.get(&(index, edge)).cloned().ok_or_else(|| "the chamfer endpoint fillet is missing".to_owned())?;
        return Ok(Path::new(vec![Subpath { closed: false, knots, ..Default::default() }]));
    }
    let index = corner.edges.iter().position(|id| *id == edge).ok_or_else(|| "the edge does not belong to this chamfer".to_owned())?;
    if corner.end_radii[index] <= 0.0 {
        return Err("the chamfer endpoint fillet is missing".into());
    }
    let vertex = sketch.shared_vertex(corner.edges).and_then(|i| sketch.points.get(i)).ok_or_else(|| "the corner is missing".to_owned())?;
    let mut ends = [[0.0; 2]; 2];
    let mut cuts = ends;
    for (i, edge) in corner.edges.into_iter().enumerate() {
        let [from, to] = sketch.entity(edge).and_then(SketchEntity::endpoints).ok_or_else(|| "the chamfer support is missing".to_owned())?;
        ends[i] = at(sketch, if from == vertex.id { to } else { from })?;
        let direction = unit([ends[i][0] - vertex.point[0], ends[i][1] - vertex.point[1]]).ok_or_else(|| "the chamfer support has no length".to_owned())?;
        cuts[i] = [vertex.point[0] + direction[0] * corner.size, vertex.point[1] + direction[1] * corner.size];
    }
    let (_, arcs) = round_chamfer_ends(ends[0], cuts, ends[1], corner.end_radii)?;
    let arc = arcs[index].ok_or_else(|| "the chamfer endpoint fillet is missing".to_owned())?;
    Ok(Path::new(vec![Subpath { closed: false, knots: arc_knots(arc)?, ..Default::default() }]))
}

/// One visible construction entity, shortened at its retained corner treatments.
pub fn entity_path(sketch: &Sketch, id: u64) -> std::result::Result<Path, String> {
    let entity = sketch.entity(id).ok_or_else(|| "the sketch curve is missing".to_owned())?;
    let mut segment = entity_subpath(sketch, entity)?;
    if let SketchEntity::Line { from, to, .. } = entity {
        if let Some((ends, forward)) = evaluated_edge_ends(sketch, id)? {
            let (first, last) = if forward { (ends[0], ends[1]) } else { (ends[1], ends[0]) };
            segment.knots[0] = Knot::corner(first[0], first[1]);
            segment.knots[1] = Knot::corner(last[0], last[1]);
            return Ok(Path::new(vec![segment]));
        }
        let original = [at(sketch, *from)?, at(sketch, *to)?];
        let mut visible = original;
        for corner in sketch.corners.iter().filter(|corner| corner.edges.contains(&id)) {
            let vertex = sketch.shared_vertex(corner.edges).and_then(|i| sketch.points.get(i)).ok_or_else(|| "the corner is missing".to_owned())?;
            let replacement = corner_path(sketch, corner)?;
            let tangent = if corner.edges[0] == id { replacement.subpaths[0].knots.first() } else { replacement.subpaths[0].knots.last() };
            if let Some(tangent) = tangent {
                let index = if *from == vertex.id {
                    0
                } else if *to == vertex.id {
                    1
                } else {
                    continue;
                };
                visible[index] = [tangent.anchor.x, tangent.anchor.y];
            }
        }
        if line_parameter(original[0], original[1], visible[0]) > line_parameter(original[0], original[1], visible[1]) + 1e-10 {
            return Err("overlapping treatments on an open chain cannot be blended without reversing the remaining line".into());
        }
        segment.knots[0] = Knot::corner(visible[0][0], visible[0][1]);
        segment.knots[1] = Knot::corner(visible[1][0], visible[1][1]);
    }
    Ok(Path::new(vec![segment]))
}

#[derive(Clone, Copy)]
struct DirectedEdge {
    entity: u64,
    from: u64,
    to: u64,
}

fn cycle_area(sketch: &Sketch, cycle: &[DirectedEdge]) -> f64 {
    let mut area = 0.0;
    for edge in cycle {
        let Some(a) = sketch.point(edge.from) else { continue };
        let Some(b) = sketch.point(edge.to) else { continue };
        area += a.point[0] * b.point[1] - a.point[1] * b.point[0];
    }
    area * 0.5
}

fn cycles(sketch: &Sketch) -> std::result::Result<Vec<Vec<DirectedEdge>>, String> {
    let mut outgoing: Vec<(u64, u64, u64)> = Vec::new();
    for entity in &sketch.entities {
        if let Some([from, to]) = entity.endpoints() {
            outgoing.push((entity.id(), from, to));
            outgoing.push((entity.id(), to, from));
        }
    }
    // Open branches must not consume the directed edges of a closed face.
    loop {
        let mut degree = std::collections::BTreeMap::new();
        for &(_, from, _) in &outgoing {
            *degree.entry(from).or_insert(0usize) += 1;
        }
        let before = outgoing.len();
        outgoing.retain(|(_, from, to)| degree.get(from).is_some_and(|degree| *degree > 1) && degree.get(to).is_some_and(|degree| *degree > 1));
        if outgoing.len() == before {
            break;
        }
    }
    let mut visited = std::collections::BTreeSet::new();
    let mut result = Vec::new();
    for &(entity, from, to) in &outgoing {
        if !visited.insert((entity, from)) {
            continue;
        }
        let start = from;
        let mut cycle = vec![DirectedEdge { entity, from, to }];
        let mut previous = from;
        let mut here = to;
        loop {
            if here == start {
                if cycle_area(sketch, &cycle) > 1e-9 {
                    result.push(cycle);
                }
                break;
            }
            let incoming = sketch.point(previous).ok_or_else(|| "a sketch endpoint is missing".to_owned())?.point;
            let here_point = sketch.point(here).ok_or_else(|| "a sketch endpoint is missing".to_owned())?.point;
            let reverse_angle = (incoming[1] - here_point[1]).atan2(incoming[0] - here_point[0]);
            let choices = outgoing.iter().filter(|(_, candidate_from, candidate_to)| *candidate_from == here && *candidate_to != previous);
            let mut choices: Vec<_> = choices
                .map(|&(candidate_entity, candidate_from, candidate_to)| {
                    let end = sketch.point(candidate_to).ok_or_else(|| "a sketch endpoint is missing".to_owned());
                    end.map(|point| {
                        let angle = (point.point[1] - here_point[1]).atan2(point.point[0] - here_point[0]);
                        ((reverse_angle - angle).rem_euclid(std::f64::consts::TAU), candidate_entity, candidate_from, candidate_to)
                    })
                })
                .collect::<std::result::Result<_, _>>()?;
            choices.sort_by(|a, b| a.0.total_cmp(&b.0));
            let Some((_, next_entity, _, next)) = choices.into_iter().find(|choice| !visited.contains(&(choice.1, choice.2))) else {
                break;
            };
            visited.insert((next_entity, here));
            cycle.push(DirectedEdge { entity: next_entity, from: here, to: next });
            previous = here;
            here = next;
        }
    }
    Ok(result)
}

fn legacy_for_cycle(sketch: &Sketch, edges: &[DirectedEdge], corners: &[Corner]) -> std::result::Result<Sketch, String> {
    let mut vertices = Vec::with_capacity(edges.len());
    for edge in edges {
        vertices.push(Vertex { id: edge.entity, point: at(sketch, edge.from)? });
    }
    Ok(Sketch {
        id: sketch.id.clone(),
        name: sketch.name.clone(),
        visible: sketch.visible,
        points: Vec::new(),
        entities: Vec::new(),
        texts: Vec::new(),
        text_id_high_water: 0,
        vertices,
        corners: corners
            .iter()
            .filter(|corner| edges.iter().any(|edge| edge.entity == corner.edges[0]) && edges.iter().any(|edge| edge.entity == corner.edges[1]))
            .cloned()
            .collect(),
    })
}

fn legacy_for_corner(sketch: &Sketch, corner: &Corner) -> std::result::Result<Option<(Sketch, usize)>, String> {
    let sketch = sketch.normalised();
    for cycle in cycles(&sketch)? {
        if !corner.edges.iter().all(|id| cycle.iter().any(|edge| edge.entity == *id))
            || !cycle.iter().all(|edge| sketch.entity(edge.entity).is_some_and(|entity| matches!(entity, SketchEntity::Line { .. })))
        {
            continue;
        }
        let legacy = legacy_for_cycle(&sketch, &cycle, &sketch.corners)?;
        let index = legacy.shared_vertex(corner.edges).ok_or_else(|| "the corner is missing from its closed boundary".to_owned())?;
        return Ok(Some((legacy, index)));
    }
    Ok(None)
}

fn evaluated_edge_ends(sketch: &Sketch, id: u64) -> std::result::Result<Option<EdgeEndpoints>, String> {
    let sketch = sketch.normalised();
    for cycle in cycles(&sketch)? {
        let Some(directed) = cycle.iter().find(|edge| edge.entity == id) else { continue };
        if !cycle.iter().all(|edge| sketch.entity(edge.entity).is_some_and(|entity| matches!(entity, SketchEntity::Line { .. }))) {
            continue;
        }
        let legacy = legacy_for_cycle(&sketch, &cycle, &sketch.corners)?;
        let evaluation = evaluate_legacy(&legacy)?;
        let Some((from, to)) = evaluation.edge_ends.get(&id).copied() else { continue };
        let forward = matches!(sketch.entity(id), Some(SketchEntity::Line { from, .. }) if *from == directed.from);
        return Ok(Some(([from, to], forward)));
    }
    Ok(None)
}

fn oriented_subpath(sketch: &Sketch, edges: &[DirectedEdge], corners: &[Corner]) -> std::result::Result<Subpath, String> {
    let first = sketch.entity(edges[0].entity).ok_or_else(|| "a sketch entity is missing".to_owned())?;
    first.endpoints().ok_or_else(|| "a boundary entity has no endpoints".to_owned())?;
    if edges.iter().all(|edge| sketch.entity(edge.entity).is_some_and(|entity| matches!(entity, SketchEntity::Line { .. }))) {
        let mut vertices = Vec::with_capacity(edges.len());
        for edge in edges {
            vertices.push(Vertex { id: edge.entity, point: at(sketch, edge.from)? });
        }
        let legacy = Sketch {
            id: sketch.id.clone(),
            name: sketch.name.clone(),
            visible: sketch.visible,
            points: Vec::new(),
            entities: Vec::new(),
            texts: Vec::new(),
            text_id_high_water: 0,
            vertices,
            corners: corners
                .iter()
                .filter(|corner| edges.iter().any(|edge| edge.entity == corner.edges[0]) && edges.iter().any(|edge| edge.entity == corner.edges[1]))
                .cloned()
                .collect(),
        };
        return legacy_polygon_path(&legacy)?.subpaths.into_iter().next().ok_or_else(|| "the line boundary could not be evaluated".to_owned());
    }
    let mut knots: Vec<Knot> = Vec::new();
    for (at, directed) in edges.iter().enumerate() {
        let entity = sketch.entity(directed.entity).ok_or_else(|| "a sketch entity is missing".to_owned())?;
        let ends = entity.endpoints().ok_or_else(|| "a boundary entity has no endpoints".to_owned())?;
        let reverse = directed.from != ends[0];
        let end = directed.to;
        let single = entity_subpath(sketch, entity)?;
        let mut segment = single.knots;
        if reverse {
            segment.reverse();
            for knot in &mut segment {
                std::mem::swap(&mut knot.in_ctrl, &mut knot.out_ctrl);
            }
        }
        if !knots.is_empty() && !segment.is_empty() {
            let start = segment.remove(0);
            if let Some(previous) = knots.last_mut() {
                previous.out_ctrl = start.out_ctrl;
            }
        }
        knots.extend(segment);
        let next_id = edges[(at + 1) % edges.len()].entity;
        let current_corner = corners.iter().find(|corner| {
            (corner.edges == [directed.entity, next_id] || corner.edges == [next_id, directed.entity])
                && sketch.shared_vertex(corner.edges).and_then(|i| sketch.points.get(i)).is_some_and(|p| p.id == end)
        });
        if current_corner.is_some() && !matches!(entity, SketchEntity::Line { .. }) {
            return Err("fillets and chamfers currently require a corner made by two straight sketch lines".into());
        }
    }
    Ok(Subpath { closed: true, knots, op: Default::default() })
}

/// Evaluate each retained treatment against the original contour, so suppressing an earlier
/// treatment never shifts the identity of a later corner.
pub fn path(sketch: &Sketch) -> std::result::Result<Path, String> {
    let sketch = sketch.normalised();
    sketch.validate().map_err(str::to_owned)?;
    if sketch.entities.is_empty() && sketch.texts.is_empty() {
        return Err("a sketch needs closed geometry before it can make a selection".into());
    }
    let mut subpaths: Vec<Subpath> = sketch
        .entities
        .iter()
        .filter(|entity| matches!(entity, SketchEntity::Circle { .. }))
        .map(|entity| entity_subpath(&sketch, entity))
        .collect::<std::result::Result<_, _>>()?;
    let cycles = cycles(&sketch)?;
    for cycle in &cycles {
        subpaths.push(oriented_subpath(&sketch, cycle, &sketch.corners)?);
    }
    if !sketch.corners.is_empty() {
        for corner in &sketch.corners {
            if !corner.entities_are_lines(&sketch) {
                return Err("fillets and chamfers currently require two straight sketch lines".into());
            }
        }
    }
    for subpath in subpaths.iter_mut().skip(1) {
        subpath.op = PathOp::Join;
    }
    for text in &sketch.texts {
        subpaths.extend(text.outline.subpaths.clone());
    }
    if subpaths.is_empty() {
        return Err("a sketch needs a closed line/arc loop, circle or text before it can make a selection".into());
    }
    Ok(Path { subpaths, fill_rule: FillRule::EvenOdd, inverted: false })
}

/// Closed, treated profiles and every remaining open construction entity, drawn only once.
pub fn outline(sketch: &Sketch) -> std::result::Result<Path, String> {
    let sketch = sketch.normalised();
    sketch.validate().map_err(str::to_owned)?;
    let cycles = cycles(&sketch)?;
    let used: std::collections::BTreeSet<_> = cycles.iter().flatten().map(|edge| edge.entity).collect();
    let mut subpaths = cycles.iter().map(|cycle| oriented_subpath(&sketch, cycle, &sketch.corners)).collect::<std::result::Result<Vec<_>, _>>()?;
    for entity in &sketch.entities {
        if !used.contains(&entity.id()) {
            subpaths.extend(entity_path(&sketch, entity.id())?.subpaths);
        }
    }
    for corner in &sketch.corners {
        if !cycles.iter().any(|cycle| corner.edges.iter().all(|id| cycle.iter().any(|edge| edge.entity == *id))) {
            subpaths.extend(corner_path(&sketch, corner)?.subpaths);
        }
    }
    subpaths.extend(sketch.texts.iter().flat_map(|text| text.outline.subpaths.clone()));
    Ok(Path::new(subpaths))
}

trait CornerEntities {
    fn entities_are_lines(&self, sketch: &Sketch) -> bool;
}

impl CornerEntities for Corner {
    fn entities_are_lines(&self, sketch: &Sketch) -> bool {
        self.edges.iter().all(|id| sketch.entity(*id).is_some_and(|entity| matches!(entity, SketchEntity::Line { .. })))
    }
}

struct LegacyEvaluation {
    path: Path,
    corner_knots: Vec<Option<Vec<Knot>>>,
    edge_ends: std::collections::BTreeMap<u64, ([f64; 2], [f64; 2])>,
    end_knots: std::collections::BTreeMap<(usize, u64), Vec<Knot>>,
}

fn evaluate_legacy(sketch: &Sketch) -> std::result::Result<LegacyEvaluation, String> {
    let n = sketch.vertices.len();
    let points: Vec<_> = sketch.vertices.iter().map(|v| v.point).collect();
    let mut area = 0.0;
    for i in 0..n {
        let (a, b) = (points[i], points[(i + 1) % n]);
        if (b[0] - a[0]).hypot(b[1] - a[1]) < 1e-6 {
            return Err("a sketch has a zero-length edge".into());
        }
        area += a[0] * b[1] - a[1] * b[0];
        let prev = points[(i + n - 1) % n];
        if cross(prev, a, b).abs() < 1e-9 && (prev[0] - a[0]) * (b[0] - a[0]) + (prev[1] - a[1]) * (b[1] - a[1]) > 0.0 {
            return Err("a sketch edge must not fold back over its neighbor".into());
        }
        for j in i + 1..n {
            if j == i + 1 || i == 0 && j == n - 1 {
                continue;
            }
            let (c, d) = (points[j], points[(j + 1) % n]);
            if segments_cross(a, b, c, d, false) {
                return Err("a sketch boundary must not cross or touch itself".into());
            }
        }
    }
    if area.abs() < 1e-6 {
        return Err("a sketch must enclose an area".into());
    }
    let mut corner_at = vec![None; n];
    for corner in &sketch.corners {
        let index = sketch.shared_vertex(corner.edges).ok_or_else(|| "the corner is missing".to_owned())?;
        corner_at[index] = Some(corner);
    }

    let mut arcs = vec![None; n];
    let mut chamfers = vec![None; n];
    let mut incoming = vec![0.0; n];
    let mut outgoing = vec![0.0; n];
    for i in 0..n {
        let (prev, v, next) = (points[(i + n - 1) % n], points[i], points[(i + 1) % n]);
        let Some(corner) = corner_at[i] else {
            continue;
        };
        if corner.kind == CornerKind::Fillet {
            let (arc, tangent) = line_fillet(prev, v, next, corner.size)?;
            incoming[i] = tangent;
            outgoing[i] = tangent;
            arcs[i] = Some(arc);
        } else {
            let previous_length = (prev[0] - v[0]).hypot(prev[1] - v[1]);
            let next_length = (next[0] - v[0]).hypot(next[1] - v[1]);
            if corner.size > previous_length + 1e-10 || corner.size > next_length + 1e-10 {
                return Err("the chamfer distance does not fit within the connected edge".into());
            }
            incoming[i] = corner.size;
            outgoing[i] = corner.size;
            chamfers[i] = Some([
                [v[0] + (prev[0] - v[0]) * corner.size / previous_length, v[1] + (prev[1] - v[1]) * corner.size / previous_length],
                [v[0] + (next[0] - v[0]) * corner.size / next_length, v[1] + (next[1] - v[1]) * corner.size / next_length],
            ]);
        }
    }

    let mut overlap = vec![false; n];
    for edge_index in 0..n {
        let length = (points[(edge_index + 1) % n][0] - points[edge_index][0]).hypot(points[(edge_index + 1) % n][1] - points[edge_index][1]);
        overlap[edge_index] = outgoing[edge_index] + incoming[(edge_index + 1) % n] > length;
    }
    if let Some(break_edge) = (0..n).find(|edge| !overlap[*edge]) {
        let start = (break_edge + 1) % n;
        for step in 1..=n {
            let i = (start + step) % n;
            if !overlap[(i + n - 1) % n] || corner_at[i].is_none() {
                continue;
            }
            let previous_index = (i + n - 1) % n;
            if let (Some(cuts), Some(corner)) = (chamfers[previous_index], corner_at[i])
                && corner.kind == CornerKind::Fillet
            {
                let blended = chamfer_line_blend(cuts, points[i], points[(i + 1) % n], corner.size)?;
                chamfers[previous_index] = Some([cuts[0], blended.start]);
                arcs[i] = Some(blended);
                outgoing[i] = (blended.end[0] - points[i][0]).hypot(blended.end[1] - points[i][1]);
                continue;
            }
            if let (Some(cuts), Some(corner)) = (chamfers[i], corner_at[previous_index])
                && corner.kind == CornerKind::Fillet
            {
                let reversed = chamfer_line_blend([cuts[1], cuts[0]], points[previous_index], points[(i + n - 2) % n], corner.size)?;
                chamfers[i] = Some([reversed.start, cuts[1]]);
                arcs[previous_index] = Some(FilletArc { start: reversed.end, end: reversed.start, direction: -reversed.direction, ..reversed });
                incoming[previous_index] = (reversed.end[0] - points[previous_index][0]).hypot(reversed.end[1] - points[previous_index][1]);
                continue;
            }
            let Some(previous_arc) = arcs[previous_index] else {
                return Err("overlapping treatments cannot blend through a chamfer or sharp corner".into());
            };
            let Some(corner) = corner_at[i] else { continue };
            if corner.kind != CornerKind::Fillet {
                return Err("overlapping chamfers cannot blend tangentially into a fillet".into());
            }
            let vertex = points[i];
            let available = (vertex[0] - previous_arc.end[0]).hypot(vertex[1] - previous_arc.end[1]);
            if incoming[i] <= available + 1e-7 {
                continue;
            }
            let next = points[(i + 1) % n];
            let blended = arc_line_blend(previous_arc, vertex, next, corner.size)?;
            arcs[previous_index].as_mut().ok_or_else(|| "the preceding fillet is missing".to_owned())?.end = blended.start;
            arcs[i] = Some(blended);
            incoming[i] = available;
            outgoing[i] = (blended.end[0] - vertex[0]).hypot(blended.end[1] - vertex[1]);
        }
    } else if overlap.iter().any(|overlaps| *overlaps) {
        return Err("every edge is consumed by neighbouring corner treatments; no non-reversing blend order exists".into());
    }

    let mut endpoint_arcs = vec![[None; 2]; n];
    for i in 0..n {
        let (Some(corner), Some(cuts)) = (corner_at[i], chamfers[i]) else { continue };
        let previous = (i + n - 1) % n;
        let next = (i + 1) % n;
        let incoming_edge = sketch.vertices[previous].id;
        let radii = if corner.edges[0] == incoming_edge { corner.end_radii } else { [corner.end_radii[1], corner.end_radii[0]] };
        if radii == [0.0; 2] {
            continue;
        }
        if overlap[previous] && radii[0] > 0.0 || overlap[i] && radii[1] > 0.0 {
            return Err("this chamfer endpoint is already blended into a neighbouring fillet".into());
        }
        let prev = arcs[previous].map_or_else(|| chamfers[previous].map_or(points[previous], |ends| ends[1]), |arc| arc.end);
        let next = arcs[next].map_or_else(|| chamfers[next].map_or(points[next], |ends| ends[0]), |arc| arc.start);
        let (cuts, rounds) = round_chamfer_ends(prev, cuts, next, radii)?;
        chamfers[i] = Some(cuts);
        endpoint_arcs[i] = rounds;
    }

    let mut edge_ends = std::collections::BTreeMap::new();
    for i in 0..n {
        let next = (i + 1) % n;
        let from = endpoint_arcs[i][1].or(arcs[i]).map_or_else(|| chamfers[i].map_or(points[i], |cuts| cuts[1]), |arc| arc.end);
        let to = endpoint_arcs[next][0].or(arcs[next]).map_or_else(|| chamfers[next].map_or(points[next], |cuts| cuts[0]), |arc| arc.start);
        if !overlap[i] {
            let direction =
                unit([points[next][0] - points[i][0], points[next][1] - points[i][1]]).ok_or_else(|| "a sketch has a zero-length edge".to_owned())?;
            let start_t = dot([from[0] - points[i][0], from[1] - points[i][1]], direction);
            let end_t = dot([to[0] - points[i][0], to[1] - points[i][1]], direction);
            if start_t > end_t + 1e-10 {
                return Err("the corner treatments cross or reverse their remaining edge".into());
            }
        } else if (from[0] - to[0]).hypot(from[1] - to[1]) > 1e-6 {
            let direction =
                unit([points[next][0] - points[i][0], points[next][1] - points[i][1]]).ok_or_else(|| "a sketch has a zero-length edge".to_owned())?;
            let start_t = dot([from[0] - points[i][0], from[1] - points[i][1]], direction);
            let end_t = dot([to[0] - points[i][0], to[1] - points[i][1]], direction);
            if start_t > end_t + 1e-10 {
                return Err("the corner treatments cross or reverse their remaining edge".into());
            }
        }
        edge_ends.insert(sketch.vertices[i].id, (from, to));
    }

    let mut knots = Vec::with_capacity(n * 3);
    let mut corner_knots = vec![None; n];
    let mut end_knots = std::collections::BTreeMap::new();
    for i in 0..n {
        if let Some(arc) = arcs[i] {
            let replacement = arc_knots(arc)?;
            append_curve_knots(&mut knots, &replacement);
            corner_knots[i] = Some(replacement);
        } else if let Some(cuts) = chamfers[i] {
            let replacement = chamfer_knots(cuts, endpoint_arcs[i])?;
            for (end, edge) in [sketch.vertices[(i + n - 1) % n].id, sketch.vertices[i].id].into_iter().enumerate() {
                if let Some(arc) = endpoint_arcs[i][end] {
                    end_knots.insert((i, edge), arc_knots(arc)?);
                }
            }
            append_curve_knots(&mut knots, &replacement);
            corner_knots[i] = Some(replacement);
        } else {
            let replacement = vec![Knot::corner(points[i][0], points[i][1])];
            append_curve_knots(&mut knots, &replacement);
            corner_knots[i] = Some(replacement);
        }
    }
    if knots.len() > 1 {
        let first = knots[0].anchor;
        let last = knots[knots.len() - 1].anchor;
        if (first.x - last.x).hypot(first.y - last.y) < 1e-7 {
            let last = knots.pop().ok_or_else(|| "the treated boundary could not be assembled".to_owned())?;
            knots[0].in_ctrl = last.in_ctrl;
        }
    }
    let path = Path::new(vec![Subpath { closed: true, knots, ..Default::default() }]);
    validate_treated_boundary(&path)?;
    Ok(LegacyEvaluation { path, corner_knots, edge_ends, end_knots })
}

fn append_curve_knots(output: &mut Vec<Knot>, curve: &[Knot]) {
    if output.is_empty() {
        output.extend_from_slice(curve);
        return;
    }
    let Some(first) = curve.first() else { return };
    let Some(last) = output.last_mut() else { return };
    if (last.anchor.x - first.anchor.x).hypot(last.anchor.y - first.anchor.y) < 1e-7 {
        last.out_ctrl = first.out_ctrl;
        output.extend_from_slice(&curve[1..]);
    } else {
        last.out_ctrl = last.anchor;
        output.extend_from_slice(curve);
    }
}

fn validate_treated_boundary(path: &Path) -> std::result::Result<(), String> {
    let polylines = photocraft_vector::flatten_path(path, 0.05);
    for polyline in polylines {
        let count = polyline.pts.len();
        if count < 4 {
            continue;
        }
        let segments: Vec<_> = (0..count)
            .map(|i| {
                let (a, b) = (polyline.pts[i], polyline.pts[(i + 1) % count]);
                (a, b, a.0.min(b.0), a.0.max(b.0), a.1.min(b.1), a.1.max(b.1))
            })
            .collect();
        let mut order: Vec<_> = (0..segments.len()).collect();
        order.sort_by(|a, b| segments[*a].2.total_cmp(&segments[*b].2));
        for at in 0..order.len() {
            let first = order[at];
            let (_, _, _, max_x, min_y, max_y) = segments[first];
            for &second in order.iter().skip(at + 1) {
                if segments[second].2 > max_x + 1e-10 {
                    break;
                }
                if segments[second].5 < min_y - 1e-10 || segments[second].4 > max_y + 1e-10 {
                    continue;
                }
                let adjacent = (first + 1) % segments.len() == second || (second + 1) % segments.len() == first;
                if adjacent {
                    continue;
                }
                let (a, b) = (segments[first].0, segments[first].1);
                let (c, d) = (segments[second].0, segments[second].1);
                if segments_cross([a.0, a.1], [b.0, b.1], [c.0, c.1], [d.0, d.1], false) {
                    return Err("the corner treatment crosses or reverses the remaining sketch boundary".into());
                }
            }
        }
    }
    Ok(())
}

fn legacy_polygon_path(sketch: &Sketch) -> std::result::Result<Path, String> {
    Ok(evaluate_legacy(sketch)?.path)
}

pub fn proposed(sketch: &Sketch, command: &str, params: &Value) -> Result<Sketch> {
    proposed_with_source(sketch, command, params, None)
}

fn proposed_with_source(sketch: &Sketch, command: &str, params: &Value, source: Option<&photocraft_doc::sketch::SketchText>) -> Result<Sketch> {
    let mut sketch = sketch.normalised();
    if command == "sketch.text" {
        let id = match params.get("textId") {
            Some(_) => edge(command, params, "textId")?,
            None => sketch.next_text_id().ok_or_else(|| bad(command, "the sketch has no available text identities"))?,
        };
        let at = sketch.texts.iter().position(|text| text.id == id);
        if at.is_none() && sketch.next_text_id().is_none_or(|next| id < next) {
            return Err(bad(command, "a deleted or previously issued text identity cannot be reused"));
        }
        let previous = source.or_else(|| at.map(|i| &sketch.texts[i]));
        let text = crate::sketch_text::evaluate(params, id, previous)?;
        if let Some(at) = at {
            sketch.texts[at] = text;
        } else {
            sketch.texts.push(text);
        }
        sketch.text_id_high_water = sketch.text_id_high_water.max(id);
    } else if command == "sketch.deleteText" {
        let id = edge(command, params, "textId")?;
        let at = sketch.texts.iter().position(|text| text.id == id).ok_or_else(|| bad(command, "the referenced text is missing"))?;
        sketch.texts.remove(at);
    } else if command == "sketch.deleteEntity" {
        let entity = edge(command, params, "entity")?;
        if sketch.entity(entity).is_none() {
            return Err(bad(command, "the referenced curve is missing"));
        }
        let corners: Vec<_> = sketch.corners.iter().filter(|corner| corner.edges.contains(&entity)).cloned().collect();
        remove_corners(&mut sketch, command, &corners, false)?;
        sketch.entities.retain(|candidate| candidate.id() != entity);
        prune_points(&mut sketch);
    } else if command == "sketch.removeCorner" {
        let vertex = edge(command, params, "vertex")?;
        let corner = sketch
            .corners
            .iter()
            .find(|corner| sketch.shared_vertex(corner.edges).and_then(|at| sketch.points.get(at)).is_some_and(|point| point.id == vertex))
            .cloned()
            .ok_or_else(|| bad(command, "the referenced fillet or chamfer is missing"))?;
        let reconnect = match params.get("reconnect") {
            None => false,
            Some(value) => value.as_bool().ok_or_else(|| bad(command, "reconnect must be true or false"))?,
        };
        if let Some(value) = params.get("chamferEnd") {
            let end =
                value.as_u64().and_then(|edge| corner.edges.iter().position(|id| *id == edge)).ok_or_else(|| bad(command, "choose a chamfer endpoint"))?;
            if corner.kind != CornerKind::Chamfer || corner.end_radii[end] == 0.0 || !reconnect {
                return Err(bad(command, "restore the sharp chamfer endpoint to remove its fillet"));
            }
            let retained = sketch.corners.iter_mut().find(|candidate| **candidate == corner).ok_or_else(|| bad(command, "the chamfer is missing"))?;
            retained.end_radii[end] = 0.0;
        } else {
            remove_corners(&mut sketch, command, &[corner], reconnect)?;
        }
    } else if command == "sketch.rename" {
        let name = params.get("name").and_then(Value::as_str).ok_or_else(|| bad(command, "name must be text"))?;
        if name.trim().is_empty() {
            return Err(bad(command, "a sketch name cannot be empty"));
        }
        sketch.name = name.to_owned();
    } else if command == "sketch.setVisible" {
        sketch.visible = params.get("visible").and_then(Value::as_bool).ok_or_else(|| bad(command, "visible must be true or false"))?;
    } else if matches!(command, "sketch.moveVertex" | "sketch.movePoint") {
        let id = edge(command, params, if command == "sketch.moveVertex" { "vertex" } else { "point" })?;
        let point = [number(command, params, "x")?, number(command, params, "y")?];
        sketch.points.iter_mut().find(|candidate| candidate.id == id).ok_or_else(|| bad(command, "the referenced point is missing"))?.point = point;
        join_coincident_endpoint(&mut sketch, id, command)?;
    } else if command == "sketch.moveEntity" {
        let id = edge(command, params, "entity")?;
        let delta = [number(command, params, "dx")?, number(command, params, "dy")?];
        let entity = sketch.entity(id).cloned().ok_or_else(|| bad(command, "the referenced curve is missing"))?;
        let points: Vec<_> = match entity {
            SketchEntity::Line { from, to, .. } | SketchEntity::Arc { from, to, .. } => vec![from, to],
            SketchEntity::Circle { center, .. } => vec![center],
        };
        for id in points {
            let point = sketch.points.iter_mut().find(|point| point.id == id).ok_or_else(|| bad(command, "the referenced point is missing"))?;
            point.point = [point.point[0] + delta[0], point.point[1] + delta[1]];
        }
    } else if matches!(command, "sketch.line" | "sketch.rectangle" | "sketch.circle" | "sketch.arc") {
        add_geometry(&mut sketch, command, params)?;
    } else {
        let edges = [edge(command, params, "firstEdge")?, edge(command, params, "secondEdge")?];
        let at = sketch.shared_vertex(edges).ok_or_else(|| bad(command, "choose two distinct connected edges of the same sketch"))?;
        let kind = match params.get("kind").and_then(Value::as_str) {
            Some("fillet") => CornerKind::Fillet,
            Some("chamfer") => CornerKind::Chamfer,
            _ => return Err(bad(command, "kind must be fillet or chamfer")),
        };
        let existing_at = sketch.corners.iter().position(|corner| sketch.shared_vertex(corner.edges) == Some(at));
        if let Some(value) = params.get("chamferEnd") {
            let endpoint = value.as_u64().ok_or_else(|| bad(command, "chamferEnd must identify an original chamfer support edge"))?;
            let existing = existing_at.and_then(|at| sketch.corners.get_mut(at)).ok_or_else(|| bad(command, "the original chamfer is missing"))?;
            if kind != CornerKind::Fillet || existing.kind != CornerKind::Chamfer {
                return Err(bad(command, "endpoint fillets require an existing chamfer"));
            }
            let end = existing.edges.iter().position(|id| *id == endpoint).ok_or_else(|| bad(command, "the endpoint edge does not belong to this chamfer"))?;
            let radius = number(command, params, "size")?;
            if radius <= 0.0 {
                return Err(bad(command, "size must be greater than zero"));
            }
            existing.end_radii[end] = radius;
        } else {
            let mut corner = Corner { edges, kind, size: number(command, params, "size")?, end_radii: [0.0; 2] };
            if let Some(existing) = existing_at.and_then(|at| sketch.corners.get_mut(at)) {
                if kind == CornerKind::Chamfer && existing.kind == kind {
                    corner.end_radii = if existing.edges == edges { existing.end_radii } else { [existing.end_radii[1], existing.end_radii[0]] };
                }
                *existing = corner;
            } else {
                sketch.corners.push(corner);
            }
        }
    }
    if command != "sketch.corner" {
        display_path(&sketch).map_err(|message| bad(command, message))?;
    }
    if command == "sketch.text" {
        let profile = path(&sketch).map_err(|message| bad(command, message))?;
        photocraft_vector::flatten::validate_path(&profile).map_err(|message| bad(command, message))?;
    }
    if command == "sketch.corner" || !sketch.corners.is_empty() {
        outline(&sketch).map_err(|message| bad(command, message))?;
    }
    Ok(sketch)
}

/// Return the requested fillet/chamfer size when it fits, or the largest fitting size below it.
/// Invalid references and parameters remain errors so UI sizing cannot hide a bad recipe.
pub fn fitted_corner_size(sketch: &Sketch, params: &Value) -> Result<f64> {
    const CMD: &str = "sketch.corner";
    let sketch = sketch.normalised();
    sketch.validate().map_err(|message| bad(CMD, message))?;
    let id = identifier(CMD, params)?;
    if id != sketch.id {
        return Err(bad(CMD, "the requested corner belongs to a different sketch"));
    }
    let edges = [edge(CMD, params, "firstEdge")?, edge(CMD, params, "secondEdge")?];
    sketch.shared_vertex(edges).ok_or_else(|| bad(CMD, "choose two distinct connected edges of the same sketch"))?;
    if !edges.iter().all(|id| sketch.entity(*id).is_some_and(|entity| matches!(entity, SketchEntity::Line { .. }))) {
        return Err(bad(CMD, "fillets and chamfers require two straight sketch lines"));
    }
    match params.get("kind").and_then(Value::as_str) {
        Some("fillet" | "chamfer") => {}
        _ => return Err(bad(CMD, "kind must be fillet or chamfer")),
    }
    let requested = number(CMD, params, "size")?;
    if requested <= 0.0 {
        return Err(bad(CMD, "size must be greater than zero"));
    }
    let high = requested.min(10_000.0);
    let test = |size: f64| {
        let mut candidate = params.clone();
        candidate["size"] = json!(size);
        proposed(&sketch, CMD, &candidate).map(|_| ())
    };
    if test(high).is_ok() {
        return Ok(high);
    }
    let low_start = high * 1e-10;
    if test(low_start).is_err() {
        return Err(bad(CMD, "this corner has no usable positive treatment size"));
    }
    let mut low = low_start;
    let mut upper = high;
    for _ in 0..36 {
        let middle = low + (upper - low) * 0.5;
        if middle <= low || middle >= upper {
            break;
        }
        if test(middle).is_ok() {
            low = middle;
        } else {
            upper = middle;
        }
    }
    Ok((low * (1.0 - 1e-12)).max(low_start))
}

fn prune_points(sketch: &mut Sketch) {
    let live: std::collections::BTreeSet<_> = sketch
        .entities
        .iter()
        .flat_map(|entity| match entity {
            SketchEntity::Line { from, to, .. } | SketchEntity::Arc { from, to, .. } => vec![*from, *to],
            SketchEntity::Circle { center, .. } => vec![*center],
        })
        .collect();
    sketch.points.retain(|point| live.contains(&point.id));
}

fn remove_corners(sketch: &mut Sketch, command: &str, corners: &[Corner], reconnect: bool) -> Result<()> {
    let mut ends = Vec::new();
    if !reconnect {
        for corner in corners {
            let vertex =
                sketch.shared_vertex(corner.edges).and_then(|at| sketch.points.get(at)).ok_or_else(|| bad(command, "the corner vertex is missing"))?.id;
            for id in corner.edges {
                let Some(SketchEntity::Line { from, .. }) = sketch.entity(id) else {
                    return Err(bad(command, "the corner needs two straight edges"));
                };
                let visible = visible_line(sketch, id).map_err(|error| bad(command, error))?;
                ends.push((id, vertex, visible[usize::from(*from != vertex)]));
            }
        }
    }
    sketch.corners.retain(|corner| !corners.contains(corner));
    for (id, vertex, coordinate) in ends {
        let replacement = use_point(sketch, command, coordinate)?;
        let Some(SketchEntity::Line { from, to, .. }) = sketch.entities.iter_mut().find(|entity| entity.id() == id) else {
            return Err(bad(command, "a corner's edge is missing"));
        };
        if *from == vertex {
            *from = replacement;
        } else if *to == vertex {
            *to = replacement;
        }
    }
    prune_points(sketch);
    Ok(())
}

fn use_point(sketch: &mut Sketch, command: &str, value: [f64; 2]) -> Result<u64> {
    if let Some(point) = sketch.points.iter().find(|point| (point.point[0] - value[0]).hypot(point.point[1] - value[1]) < 1e-6) {
        return Ok(point.id);
    }
    if sketch.points.len() >= Sketch::MAX_VERTICES {
        return Err(bad(command, "the sketch has reached its point limit"));
    }
    let id = sketch.next_point_id().ok_or_else(|| bad(command, "the sketch has no available point identities"))?;
    sketch.points.push(SketchPoint { id, point: value });
    Ok(id)
}

fn use_entity_id(sketch: &Sketch, command: &str) -> Result<u64> {
    if sketch.entities.len() >= Sketch::MAX_ENTITIES {
        return Err(bad(command, "the sketch has reached its curve limit"));
    }
    sketch.next_entity_id().ok_or_else(|| bad(command, "the sketch has no available curve identities"))
}

struct TrimSection {
    bounds: [f64; 2],
    ends: [[f64; 2]; 2],
}

fn visible_line(sketch: &Sketch, id: u64) -> std::result::Result<[[f64; 2]; 2], String> {
    let path = entity_path(sketch, id)?;
    let knots = &path.subpaths.first().ok_or_else(|| "a sketch line is missing".to_owned())?.knots;
    let first = knots.first().ok_or_else(|| "a sketch line has no start".to_owned())?.anchor;
    let last = knots.last().ok_or_else(|| "a sketch line has no end".to_owned())?.anchor;
    Ok([[first.x, first.y], [last.x, last.y]])
}

fn line_parameter(a: [f64; 2], b: [f64; 2], point: [f64; 2]) -> f64 {
    let delta = [b[0] - a[0], b[1] - a[1]];
    ((point[0] - a[0]) * delta[0] + (point[1] - a[1]) * delta[1]) / (delta[0] * delta[0] + delta[1] * delta[1])
}

fn line_trim_section(sketch: &Sketch, target: u64, picked: [f64; 2]) -> std::result::Result<TrimSection, String> {
    let target_line = sketch
        .entity(target)
        .and_then(|entity| match *entity {
            SketchEntity::Line { from, to, .. } => Some((from, to)),
            _ => None,
        })
        .ok_or_else(|| "Trim currently needs a straight sketch line".to_owned())?;
    let a = at(sketch, target_line.0)?;
    let b = at(sketch, target_line.1)?;
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let length_squared = dx * dx + dy * dy;
    if length_squared <= 1e-12 {
        return Err("a sketch line has no length".into());
    }
    let visible = visible_line(sketch, target)?.map(|point| line_parameter(a, b, point));
    if visible[1] - visible[0] <= 1e-9 {
        return Err("the selected line has been fully consumed by a blended corner treatment".into());
    }
    let picked_t = (((picked[0] - a[0]) * dx + (picked[1] - a[1]) * dy) / length_squared).clamp(0.0, 1.0);
    let mut boundaries = vec![0.0, 1.0];
    for entity in &sketch.entities {
        let SketchEntity::Line { id, .. } = *entity else { continue };
        if id == target {
            continue;
        }
        let [c, d] = visible_line(sketch, id)?;
        if let Some((_, t, _)) = line_intersection(a, b, c, d) {
            if t > visible[0] + 1e-6 && t < visible[1] - 1e-6 {
                boundaries.push(t);
            }
        } else {
            // Collinear live endpoints also bound a section; orphan points never do.
            for coordinate in [c, d] {
                let t = ((coordinate[0] - a[0]) * dx + (coordinate[1] - a[1]) * dy) / length_squared;
                let nearest = [a[0] + t * dx, a[1] + t * dy];
                if t > visible[0] + 1e-6 && t < visible[1] - 1e-6 && (coordinate[0] - nearest[0]).hypot(coordinate[1] - nearest[1]) < 1e-6 {
                    boundaries.push(t);
                }
            }
        }
    }
    boundaries.sort_by(f64::total_cmp);
    boundaries.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    let section = boundaries.windows(2).position(|pair| picked_t < pair[1] - 1e-9).unwrap_or(boundaries.len() - 2);
    let removed = [boundaries[section], boundaries[section + 1]];
    for corner in &sketch.corners {
        if corner.edges.contains(&target) {
            continue;
        }
        let replacement = corner_path(sketch, corner)?;
        if photocraft_vector::flatten_path(&replacement, 0.01).iter().flat_map(|line| line.pts.windows(2)).any(|pair| {
            line_intersection(a, b, [pair[0].0, pair[0].1], [pair[1].0, pair[1].1]).is_some_and(|(_, t, _)| t > removed[0] + 1e-6 && t < removed[1] - 1e-6)
        }) {
            return Err("trimming through a fillet or chamfer replacement is not supported yet; trim the straight sections beside it".into());
        }
    }
    let ends = removed.map(|t| {
        let t = t.clamp(visible[0], visible[1]);
        [a[0] + t * dx, a[1] + t * dy]
    });
    Ok(TrimSection { bounds: removed, ends })
}

fn trim_cuts(sketch: &Sketch, target: u64, section: &TrimSection) -> std::result::Result<Vec<(u64, f64, [f64; 2])>, String> {
    let lines = sketch
        .entities
        .iter()
        .filter_map(|entity| {
            if let SketchEntity::Line { id, from, to } = entity {
                Some(at(sketch, *from).and_then(|a| at(sketch, *to).and_then(|b| visible_line(sketch, *id).map(|visible| (*id, a, b, visible)))))
            } else {
                None
            }
        })
        .collect::<std::result::Result<Vec<_>, String>>()?;
    let mut parents: Vec<usize> = (0..lines.len()).collect();
    fn root(parents: &[usize], mut at: usize) -> usize {
        while parents[at] != at {
            at = parents[at];
        }
        at
    }
    for (i, &(_, a, b, _)) in lines.iter().enumerate() {
        for (j, &(_, c, d, _)) in lines.iter().enumerate().skip(i + 1) {
            if segments_cross(a, b, c, d, false) {
                let first = root(&parents, i);
                parents[first] = root(&parents, j);
            }
        }
    }
    let target_index = lines.iter().position(|(id, _, _, _)| *id == target).ok_or_else(|| "the trim target is missing".to_owned())?;
    let component = root(&parents, target_index);
    let retained = |t: f64| (section.bounds[0] > 1e-6 && t <= section.bounds[0] + 1e-9) || (section.bounds[1] < 1.0 - 1e-6 && t >= section.bounds[1] - 1e-9);
    let mut cuts = Vec::new();
    for (i, &(first, a, b, first_visible)) in lines.iter().enumerate().filter(|(i, _)| root(&parents, *i) == component) {
        for &(second, c, d, second_visible) in lines.iter().skip(i + 1) {
            let Some((coordinate, _, _)) = line_intersection(first_visible[0], first_visible[1], second_visible[0], second_visible[1]) else { continue };
            let t = line_parameter(a, b, coordinate);
            let u = line_parameter(c, d, coordinate);
            if first == target && !retained(t) || second == target && !retained(u) {
                continue;
            }
            for (id, t) in [(first, t), (second, u)] {
                if t > 1e-6 && t < 1.0 - 1e-6 {
                    cuts.push((id, t, coordinate));
                }
            }
        }
    }
    Ok(cuts)
}

/// Exactly the section that `sketch.trim` removes, for canvas targeting.
pub fn trim_path(sketch: &Sketch, target: u64, picked: [f64; 2]) -> std::result::Result<Path, String> {
    let sketch = sketch.normalised();
    let section = line_trim_section(&sketch, target, picked)?;
    trim(&sketch, "sketch.trim", &json!({"entity":target,"at":picked})).map_err(|error| error.to_string())?;
    Ok(Path::new(vec![Subpath { closed: false, knots: section.ends.map(|at| Knot::corner(at[0], at[1])).to_vec(), ..Default::default() }]))
}

fn trim(sketch: &Sketch, command: &str, p: &Value) -> Result<Sketch> {
    let mut sketch = sketch.normalised();
    let target = edge(command, p, "entity")?;
    let section = line_trim_section(&sketch, target, point(command, p, "at")?).map_err(|message| bad(command, message))?;
    let corners: Vec<_> = sketch
        .corners
        .iter()
        .filter(|corner| {
            if !corner.edges.contains(&target) {
                return false;
            }
            let Some(vertex) = sketch.shared_vertex(corner.edges).and_then(|at| sketch.points.get(at)) else { return false };
            matches!(sketch.entity(target), Some(SketchEntity::Line { from, to, .. })
            if *from == vertex.id && section.bounds[0] <= 1e-6 || *to == vertex.id && section.bounds[1] >= 1.0 - 1e-6)
        })
        .cloned()
        .collect();
    if !corners.is_empty() {
        remove_corners(&mut sketch, command, &corners, false)?;
        return trim(&sketch, command, p);
    }
    let cuts = trim_cuts(&sketch, target, &section).map_err(|message| bad(command, message))?;
    let corner_vertices = sketch
        .corners
        .iter()
        .map(|corner| {
            sketch
                .shared_vertex(corner.edges)
                .and_then(|i| sketch.points.get(i))
                .map(|point| point.id)
                .ok_or_else(|| bad(command, "a corner's shared vertex is missing"))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut endpoint_pieces = std::collections::BTreeMap::new();
    let mut next_id = sketch.entities.iter().map(SketchEntity::id).max().unwrap_or(0);
    let entities = std::mem::take(&mut sketch.entities);
    for entity in entities {
        let SketchEntity::Line { id, from, to } = entity else {
            sketch.entities.push(entity);
            continue;
        };
        let entity_cuts: Vec<_> = cuts.iter().filter(|(candidate, _, _)| *candidate == id).collect();
        if id != target && entity_cuts.is_empty() {
            sketch.entities.push(SketchEntity::Line { id, from, to });
            endpoint_pieces.insert((id, from), id);
            endpoint_pieces.insert((id, to), id);
            continue;
        }
        let mut pieces = vec![(0.0, from), (1.0, to)];
        if id == target {
            for (t, coordinate) in section.bounds.into_iter().zip(section.ends) {
                pieces.push((t, use_point(&mut sketch, command, coordinate)?));
            }
        }
        for (_, t, coordinate) in entity_cuts {
            pieces.push((*t, use_point(&mut sketch, command, *coordinate)?));
        }
        pieces.sort_by(|a, b| a.0.total_cmp(&b.0));
        pieces.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-6);
        let mut retained_id = Some(id);
        for pair in pieces.windows(2) {
            let middle = (pair[0].0 + pair[1].0) / 2.0;
            if id == target && middle >= section.bounds[0] && middle <= section.bounds[1] {
                continue;
            }
            let piece_id = if let Some(id) = retained_id.take() {
                id
            } else {
                next_id = next_id.checked_add(1).filter(|id| *id <= u64::from(u32::MAX)).ok_or_else(|| bad(command, "no curve identities remain"))?;
                next_id
            };
            sketch.entities.push(SketchEntity::Line { id: piece_id, from: pair[0].1, to: pair[1].1 });
            if pair[0].1 == from {
                endpoint_pieces.insert((id, from), piece_id);
            }
            if pair[1].1 == to {
                endpoint_pieces.insert((id, to), piece_id);
            }
        }
    }
    for (corner, vertex) in sketch.corners.iter_mut().zip(corner_vertices) {
        for edge in &mut corner.edges {
            *edge = endpoint_pieces
                .get(&(*edge, vertex))
                .copied()
                .ok_or_else(|| bad(command, "this section would remove a corner's adjoining edge; trim away from the treated corner"))?;
        }
    }
    prune_points(&mut sketch);
    sketch.validate().map_err(|message| bad(command, message))?;
    if !sketch.corners.is_empty() {
        outline(&sketch).map_err(|message| bad(command, message))?;
    }
    Ok(sketch)
}

fn add_geometry(sketch: &mut Sketch, command: &str, p: &Value) -> Result<()> {
    let entity = match command {
        "sketch.line" => {
            let from_value = point(command, p, "from")?;
            let to_value = point(command, p, "to")?;
            if (to_value[0] - from_value[0]).hypot(to_value[1] - from_value[1]) < 1e-6 {
                return Err(bad(command, "a sketch line needs distinct endpoints"));
            }
            let from = use_point(sketch, command, from_value)?;
            let to = use_point(sketch, command, to_value)?;
            SketchEntity::Line { id: use_entity_id(sketch, command)?, from, to }
        }
        "sketch.rectangle" => {
            let from = point(command, p, "from")?;
            let to = point(command, p, "to")?;
            if (to[0] - from[0]).abs() < 1e-6 || (to[1] - from[1]).abs() < 1e-6 {
                return Err(bad(command, "a sketch rectangle needs nonzero width and height"));
            }
            let corners = [from, [to[0], from[1]], to, [from[0], to[1]]];
            let points = corners.into_iter().map(|point| use_point(sketch, command, point)).collect::<Result<Vec<_>>>()?;
            for at in 0..4 {
                sketch.entities.push(SketchEntity::Line { id: use_entity_id(sketch, command)?, from: points[at], to: points[(at + 1) % 4] });
            }
            return Ok(());
        }
        "sketch.circle" => {
            let center = use_point(sketch, command, point(command, p, "center")?)?;
            let radius = number(command, p, "radius")?;
            if radius <= 0.0 || radius > 10_000.0 {
                return Err(bad(command, "radius must be greater than zero and at most 10000 pixels"));
            }
            SketchEntity::Circle { id: use_entity_id(sketch, command)?, center, radius }
        }
        "sketch.arc" => {
            let from_value = point(command, p, "from")?;
            let to_value = point(command, p, "to")?;
            let (center, clockwise) = if p.get("center").is_some() {
                let center = point(command, p, "center")?;
                let radius = (from_value[0] - center[0]).hypot(from_value[1] - center[1]);
                let end_radius = (to_value[0] - center[0]).hypot(to_value[1] - center[1]);
                if radius <= 1e-9 || (radius - end_radius).abs() > 1e-6 * radius.max(1.0) {
                    return Err(bad(command, "arc endpoints must share the centre's radius"));
                }
                (center, p.get("clockwise").and_then(Value::as_bool).unwrap_or(true))
            } else {
                let middle = point(command, p, "middle")?;
                let (ax, ay) = (middle[0] - from_value[0], middle[1] - from_value[1]);
                let (bx, by) = (to_value[0] - from_value[0], to_value[1] - from_value[1]);
                let divisor = 2.0 * (ax * by - ay * bx);
                if divisor.abs() < 1e-9 {
                    return Err(bad(command, "the three arc points must not be collinear"));
                }
                let a2 = ax * ax + ay * ay;
                let b2 = bx * bx + by * by;
                let center = [from_value[0] + (by * a2 - ay * b2) / divisor, from_value[1] + (ax * b2 - bx * a2) / divisor];
                let cross_mid = (middle[0] - from_value[0]) * (to_value[1] - from_value[1]) - (middle[1] - from_value[1]) * (to_value[0] - from_value[0]);
                (center, cross_mid > 0.0)
            };
            let from = use_point(sketch, command, from_value)?;
            let to = use_point(sketch, command, to_value)?;
            SketchEntity::Arc { id: use_entity_id(sketch, command)?, from, to, center, clockwise }
        }
        _ => return Err(bad(command, "unknown sketch geometry command")),
    };
    sketch.entities.push(entity);
    Ok(())
}

pub fn selection(doc: &Document, id: &str, feather: f64) -> Result<Option<Surface>> {
    const CMD: &str = "sketch.selection";
    if !feather.is_finite() || !(0.0..=1000.0).contains(&feather) {
        return Err(bad(CMD, "feather must be in 0..1000 pixels"));
    }
    let path = path(find(doc, id)?).map_err(|message| bad(CMD, message))?;
    photocraft_vector::flatten::validate_path(&path).map_err(|message| bad(CMD, message))?;
    let raster = photocraft_vector::fill_rasterizer(&path, photocraft_vector::DEFAULT_TOLERANCE);
    let bounds = raster.pixel_bounds().map_or(photocraft_geom::Rect::EMPTY, |r| r.intersect(&doc.bounds()));
    let window = crate::selection_cmds::feather_window(bounds, doc.bounds(), feather as f32);
    if window.size().area() > 16_777_216 {
        return Err(bad(CMD, "this sketch selection exceeds the current 16-megapixel evaluation limit"));
    }
    let mut mask = photocraft_vector::coverage_surface(&raster, PixelFormat::GRAY8, doc.bounds());
    if feather > 0.0 {
        let values = photocraft_algo::selection::mask_from_surface(Some(&mask), window);
        let values = photocraft_algo::selection::feather(&values, window.width() as usize, window.height() as usize, feather as f32);
        mask = crate::selection_cmds::combine_band(None, &values, window, photocraft_algo::selection::SelectionMode::Replace)
            .unwrap_or_else(|| Surface::new(PixelFormat::GRAY8));
    }
    if mask.content_bounds().is_empty() {
        return Err(bad(CMD, "the sketch selects no pixels inside the canvas; move or enlarge it before generating a selection"));
    }
    Ok(Some(mask))
}

fn has_doc(s: &Session) -> std::result::Result<(), String> {
    s.active().map(|_| ()).ok_or_else(|| "no document open".into())
}

fn has_sketch(s: &Session) -> std::result::Result<(), String> {
    s.active().filter(|st| !st.doc.sketches.is_empty()).map(|_| ()).ok_or_else(|| "create a sketch first".into())
}

pub(crate) fn admit(s: &Session, command: &str, _: &Value) -> Result<()> {
    if s.active().is_some_and(|st| !st.doc.sketches.is_empty())
        && (command.starts_with("image.imageRotation.")
            || matches!(
                command,
                "image.imageSize"
                    | "image.canvasSize"
                    | "image.crop"
                    | "image.trim"
                    | "image.perspectiveCrop"
                    | "image.revealAll"
                    | "image.analysis.straightenLayer"
            ))
    {
        return Err(EngineError::Disabled(
            command.into(),
            "Canvas resizing, cropping and rotation with sketches are not supported yet; do these before creating the sketch.".into(),
        ));
    }
    Ok(())
}

fn created(doc: &Document, p: &Value) -> Result<Sketch> {
    const CMD: &str = "sketch.create";
    let id = identifier(CMD, p)?.to_owned();
    if doc.sketches.len() >= Sketch::MAX_SKETCHES || doc.sketches.iter().any(|sketch| sketch.id == id) {
        return Err(bad(CMD, "the sketch identifier is already used, or the document has reached its sketch limit"));
    }
    let points: Option<Vec<[f64; 2]>> = if let Some(points) = p.get("points") {
        Some(serde_json::from_value(points.clone()).map_err(|_| bad(CMD, "points must be an array of [x,y] pairs"))?)
    } else if p.get("width").is_some() || p.get("height").is_some() || p.get("x").is_some() || p.get("y").is_some() {
        let (x, y, w, h) = (number(CMD, p, "x")?, number(CMD, p, "y")?, number(CMD, p, "width")?, number(CMD, p, "height")?);
        if w <= 0.0 || h <= 0.0 {
            return Err(bad(CMD, "width and height must be greater than zero"));
        }
        Some(vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]])
    } else {
        None
    };
    let mut sketch = Sketch {
        id: id.clone(),
        name: String::new(),
        visible: false,
        points: Vec::new(),
        entities: Vec::new(),
        texts: Vec::new(),
        text_id_high_water: 0,
        vertices: Vec::new(),
        corners: Vec::new(),
    };
    if let Some(points) = points {
        sketch.vertices = points.into_iter().zip(1..).map(|(point, id)| Vertex { id, point }).collect();
        sketch = sketch.normalised();
    }
    display_path(&sketch).map_err(|message| bad(CMD, message))?;
    Ok(sketch)
}

fn reorder_positions(doc: &Document, p: &Value) -> Result<(usize, usize)> {
    const CMD: &str = "sketch.reorder";
    let id = identifier(CMD, p)?;
    let from = doc.sketches.iter().position(|sketch| sketch.id == id).ok_or_else(|| bad(CMD, "the sketch is missing"))?;
    let index = p
        .get("index")
        .and_then(Value::as_u64)
        .and_then(|index| usize::try_from(index).ok())
        .filter(|&index| index < doc.sketches.len())
        .ok_or_else(|| bad(CMD, "index must be a whole number within the sketch list (0 is the top)"))?;
    // Storage is bottom-to-top: appending a new sketch keeps it above the customized order.
    Ok((from, doc.sketches.len() - 1 - index))
}

pub fn validate_params(doc: &Document, command: &str, p: &Value) -> Result<()> {
    match command {
        "sketch.create" => {
            created(doc, p)?;
        }
        "sketch.corner"
        | "sketch.moveVertex"
        | "sketch.movePoint"
        | "sketch.moveEntity"
        | "sketch.line"
        | "sketch.rectangle"
        | "sketch.circle"
        | "sketch.arc"
        | "sketch.deleteEntity"
        | "sketch.text"
        | "sketch.deleteText"
        | "sketch.removeCorner"
        | "sketch.rename"
        | "sketch.setVisible" => {
            proposed(find(doc, identifier(command, p)?)?, command, p)?;
        }
        "sketch.trim" => {
            trim(find(doc, identifier(command, p)?)?, command, p)?;
        }
        "sketch.reorder" => {
            reorder_positions(doc, p)?;
        }
        "sketch.finish" => {
            selection(doc, identifier(command, p)?, 0.0)?;
        }
        "sketch.selection" => {
            let feather = if p.get("feather").is_some() { number(command, p, "feather")? } else { 0.0 };
            selection(doc, identifier(command, p)?, feather)?;
        }
        _ => return Err(bad(command, "unknown sketch command")),
    }
    Ok(())
}

fn create(s: &mut Session, p: &Value) -> Result<Value> {
    let sketch = created(&s.active().ok_or(EngineError::NoDocument)?.doc, p)?;
    let id = sketch.id.clone();
    s.edit("Create Sketch", |doc, _| {
        doc.sketches.push(sketch);
        Ok(())
    })?;
    Ok(json!({"sketch": id}))
}

fn edit(s: &mut Session, p: &Value, command: &str, label: &str) -> Result<Value> {
    edit_with_source(s, p, command, label, None)
}

pub(crate) fn edit_with_source(s: &mut Session, p: &Value, command: &str, label: &str, source: Option<&photocraft_doc::sketch::SketchText>) -> Result<Value> {
    let id = identifier(command, p)?;
    let before = find(&s.active().ok_or(EngineError::NoDocument)?.doc, id)?;
    let text_id = if command == "sketch.text" { Some(p.get("textId").and_then(Value::as_u64).or_else(|| before.next_text_id()).unwrap_or(0)) } else { None };
    let sketch = proposed_with_source(before, command, p, source)?;
    let at =
        s.active().ok_or(EngineError::NoDocument)?.doc.sketches.iter().position(|old| old.id == id).ok_or_else(|| bad(command, "the sketch is missing"))?;
    s.edit(label, |doc, _| {
        doc.sketches[at] = sketch;
        Ok(())
    })?;
    Ok(if let Some(text_id) = text_id { json!({"sketch": id, "textId":text_id}) } else { json!({"sketch": id}) })
}

fn reorder(s: &mut Session, p: &Value) -> Result<Value> {
    let (from, to) = reorder_positions(&s.active().ok_or(EngineError::NoDocument)?.doc, p)?;
    if from != to {
        s.edit("Reorder Sketch", |doc, _| {
            let sketch = doc.sketches.remove(from);
            doc.sketches.insert(to, sketch);
            Ok(())
        })?;
    }
    Ok(json!({"sketch":p["sketch"],"index":p["index"]}))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "sketch.text",
            label: "Sketch Text",
            menu: &[],
            shortcut: None,
            params: r#"{"sketch":text,"textId":u32?,"text":text,"font":family,"fontStyle":style?,"size":px,"x":px,"y":px}: upsert editable outlined text at the first baseline"#,
            enabled: has_sketch,
            run: |s, p| edit(s, p, "sketch.text", "Sketch Text"),
            journal: true,
        },
        CommandSpec {
            id: "sketch.deleteText",
            label: "Delete Sketch Text",
            menu: &[],
            shortcut: None,
            params: r#"{"sketch":text,"textId":u32}"#,
            enabled: has_sketch,
            run: |s, p| edit(s, p, "sketch.deleteText", "Delete Sketch Text"),
            journal: true,
        },
        CommandSpec {
            id: "sketch.reorder",
            label: "Reorder Sketch",
            menu: &[],
            shortcut: None,
            params: r#"{"sketch":text,"index":uint}: move a sketch to a zero-based list position (0 is the top), without changing action execution order"#,
            enabled: has_sketch,
            run: reorder,
            journal: true,
        },
        CommandSpec {
            id: "sketch.rename",
            label: "Rename Sketch",
            menu: &[],
            shortcut: None,
            params: r#"{"sketch":text,"name":text}: change a display name without changing sketch references"#,
            enabled: has_sketch,
            run: |s, p| edit(s, p, "sketch.rename", "Rename Sketch"),
            journal: true,
        },
        CommandSpec {
            id: "sketch.setVisible",
            label: "Show Sketch Construction",
            menu: &[],
            shortcut: None,
            params: r#"{"sketch":text,"visible":bool}: show or hide construction geometry without changing selections or pixels"#,
            enabled: has_sketch,
            run: |s, p| edit(s, p, "sketch.setVisible", "Sketch Construction Visibility"),
            journal: true,
        },
        CommandSpec {
            id: "sketch.create",
            label: "Create Sketch",
            menu: &[],
            shortcut: None,
            params: r#"{"sketch":text,"x":px?,"y":px?,"width":px?,"height":px?,"points":[[x,y],...]?} (omit geometry for a new sketch session)"#,
            enabled: has_doc,
            run: create,
            journal: true,
        },
        CommandSpec {
            id: "sketch.line",
            label: "Sketch Line",
            menu: &[],
            shortcut: None,
            params: r#"{"sketch":text,"from":[x,y],"to":[x,y]}"#,
            enabled: has_sketch,
            run: |s, p| edit(s, p, "sketch.line", "Sketch Line"),
            journal: true,
        },
        CommandSpec {
            id: "sketch.rectangle",
            label: "Sketch Rectangle",
            menu: &[],
            shortcut: None,
            params: r#"{"sketch":text,"from":[x,y],"to":[x,y]}"#,
            enabled: has_sketch,
            run: |s, p| edit(s, p, "sketch.rectangle", "Sketch Rectangle"),
            journal: true,
        },
        CommandSpec {
            id: "sketch.circle",
            label: "Sketch Circle",
            menu: &[],
            shortcut: None,
            params: r#"{"sketch":text,"center":[x,y],"radius":0.01..10000 px}"#,
            enabled: has_sketch,
            run: |s, p| edit(s, p, "sketch.circle", "Sketch Circle"),
            journal: true,
        },
        CommandSpec {
            id: "sketch.arc",
            label: "Sketch Arc",
            menu: &[],
            shortcut: None,
            params: r#"{"sketch":text,"from":[x,y],"middle":[x,y]?,"to":[x,y],"center":[x,y]?,"clockwise":bool=true?}"#,
            enabled: has_sketch,
            run: |s, p| edit(s, p, "sketch.arc", "Sketch Arc"),
            journal: true,
        },
        CommandSpec {
            id: "sketch.corner",
            label: "Sketch Corner",
            menu: &[],
            shortcut: None,
            params: r#"{"sketch":text,"firstEdge":u32=1,"secondEdge":u32=2,"kind":"fillet|chamfer"="fillet","size":0.01..10000 px=5,"chamferEnd":u32?}"#,
            enabled: has_sketch,
            run: |s, p| {
                edit(
                    s,
                    p,
                    "sketch.corner",
                    if p.get("kind").and_then(Value::as_str) == Some("chamfer") { "Chamfer Sketch Corner" } else { "Fillet Sketch Corner" },
                )
            },
            journal: true,
        },
        CommandSpec {
            id: "sketch.moveEntity",
            label: "Move Sketch Curve",
            menu: &[],
            shortcut: None,
            params: r#"{"sketch":text,"entity":u32,"dx":px,"dy":px}"#,
            enabled: has_sketch,
            run: |s, p| edit(s, p, "sketch.moveEntity", "Move Sketch Curve"),
            journal: true,
        },
        CommandSpec {
            id: "sketch.movePoint",
            label: "Move Sketch Point",
            menu: &[],
            shortcut: None,
            params: r#"{"sketch":text,"point":u32,"x":px,"y":px}"#,
            enabled: has_sketch,
            run: |s, p| edit(s, p, "sketch.movePoint", "Move Sketch Point"),
            journal: true,
        },
        CommandSpec {
            id: "sketch.moveVertex",
            label: "Move Sketch Vertex",
            menu: &[],
            shortcut: None,
            params: r#"{"sketch":text,"vertex":u32=1,"x":px=20,"y":px=20}"#,
            enabled: has_sketch,
            run: |s, p| edit(s, p, "sketch.moveVertex", "Move Sketch Vertex"),
            journal: true,
        },
        CommandSpec {
            id: "sketch.trim",
            label: "Trim Sketch Curve",
            menu: &[],
            shortcut: None,
            params: r#"{"sketch":text,"entity":u32,"at":[x,y]}"#,
            enabled: has_sketch,
            run: |s, p| {
                let command = "sketch.trim";
                let id = identifier(command, p)?;
                let sketch = trim(find(&s.active().ok_or(EngineError::NoDocument)?.doc, id)?, command, p)?;
                let at = s
                    .active()
                    .and_then(|state| state.doc.sketches.iter().position(|candidate| candidate.id == id))
                    .ok_or_else(|| bad(command, "the sketch is missing"))?;
                s.edit("Trim Sketch Curve", |doc, _| {
                    doc.sketches[at] = sketch;
                    Ok(())
                })?;
                Ok(json!({"sketch":id,"entity":p["entity"]}))
            },
            journal: true,
        },
        CommandSpec {
            id: "sketch.deleteEntity",
            label: "Delete Sketch Curve",
            menu: &[],
            shortcut: None,
            params: r#"{"sketch":text,"entity":u32}"#,
            enabled: has_sketch,
            run: |s, p| edit(s, p, "sketch.deleteEntity", "Delete Sketch Curve"),
            journal: true,
        },
        CommandSpec {
            id: "sketch.removeCorner",
            label: "Remove Sketch Corner",
            menu: &[],
            shortcut: None,
            params: r#"{"sketch":text,"vertex":u32,"reconnect":bool=false,"chamferEnd":u32?}: remove a treatment; use reconnect=true with chamferEnd to restore only that sharp chamfer endpoint"#,
            enabled: has_sketch,
            run: |s, p| edit(s, p, "sketch.removeCorner", if p["reconnect"] == true { "Restore Sharp Sketch Corner" } else { "Delete Sketch Corner Curve" }),
            journal: true,
        },
        CommandSpec {
            id: "sketch.finish",
            label: "Finish Sketch",
            menu: &[],
            shortcut: None,
            params: r#"{"sketch":text,"feather":0..1000 px=0?}"#,
            enabled: has_sketch,
            run: |s, p| {
                let id = identifier("sketch.finish", p)?;
                let feather = if p.get("feather").is_some() { number("sketch.finish", p, "feather")? } else { 0.0 };
                let mask = selection(&s.active().ok_or(EngineError::NoDocument)?.doc, id, feather)?;
                s.edit("Finish Sketch", |doc, _| {
                    doc.selection = mask;
                    Ok(())
                })?;
                Ok(json!({"sketch":id,"selected":true}))
            },
            journal: true,
        },
        CommandSpec {
            id: "sketch.selection",
            label: "Selection from Sketch",
            menu: &[],
            shortcut: None,
            params: r#"{"sketch":text,"feather":0..1000 px=0}"#,
            enabled: has_sketch,
            run: |s, p| {
                let id = identifier("sketch.selection", p)?;
                let feather = match p.get("feather") {
                    None => 0.0,
                    Some(_) => number("sketch.selection", p, "feather")?,
                };
                let mask = selection(&s.active().ok_or(EngineError::NoDocument)?.doc, id, feather)?;
                let selected = mask.is_some();
                s.edit("Selection from Sketch", |doc, _| {
                    doc.selection = mask;
                    Ok(())
                })?;
                Ok(json!({"sketch":id,"selected":selected}))
            },
            journal: true,
        },
        CommandSpec {
            id: "sketch.list",
            label: "List Sketches",
            menu: &[],
            shortcut: None,
            params: "{} → {sketches}: sketches in top-to-bottom panel order; new sketches start at the top",
            enabled: has_doc,
            run: |s, _| Ok(json!({"sketches":s.active().ok_or(EngineError::NoDocument)?.doc.sketches.iter().rev().collect::<Vec<_>>()})),
            journal: false,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_session() -> Session {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":180,"height":120,"background":"white"})).unwrap();
        s.execute("sketch.create", json!({"sketch":"letters"})).unwrap();
        s
    }

    fn text_params(text: &str) -> Value {
        json!({"sketch":"letters","text":text,"font":"Inter","size":70,"x":10,"y":90})
    }

    #[test]
    fn sketch_text_closed_counters_and_replayed_edit_survive_native_reopen() {
        for letter in ["O", "A"] {
            let mut s = text_session();
            let result = s.execute("sketch.text", text_params(letter)).unwrap();
            let id = result["textId"].as_u64().unwrap();
            let step = s.active().unwrap().action_timeline.steps().iter().find(|step| step.command.as_deref() == Some("sketch.text")).unwrap();
            assert_eq!(step.params["textId"], id);
            let step_id = step.id;
            let text = &find(&s.active().unwrap().doc, "letters").unwrap().texts[0];
            assert_eq!(text.text, letter);
            assert!(text.outline.subpaths.len() >= 2 && text.outline.subpaths.iter().all(|p| p.closed));
            let before_outline = text.outline.clone();
            let font_bytes = text.font_data.clone();
            s.execute("sketch.finish", json!({"sketch":"letters"})).unwrap();
            let mask = s.active().unwrap().doc.selection.as_ref().unwrap();
            let has_counter = (0..100).any(|y| {
                let mut runs = 0;
                let mut ink = false;
                for x in 0..100 {
                    let now = mask.rgba(x, y)[0] > 0.5;
                    if now && !ink {
                        runs += 1;
                    }
                    ink = now;
                }
                runs >= 2
            });
            assert!(has_counter, "{letter} must have an unselected counter");
            s.execute("image.adjustments.invert", json!({})).unwrap();
            let before_pixels = s.active().unwrap().doc.layers.clone();
            let mut edited = text_params("H");
            edited["textId"] = json!(id);
            s.execute("actionTimeline.setParams", json!({"step":step_id,"params":edited})).unwrap();
            let changed = s.active().unwrap();
            let changed_text = &find(&changed.doc, "letters").unwrap().texts[0];
            assert_eq!(changed_text.text, "H");
            assert_ne!(changed_text.outline, before_outline);
            assert_eq!(changed_text.font_data, font_bytes);
            assert_ne!(changed.doc.layers, before_pixels);
            assert!(s.undo());
            assert_eq!(find(&s.active().unwrap().doc, "letters").unwrap().texts[0].text, letter);
            assert!(s.redo());
            let restored = find(&s.active().unwrap().doc, "letters").unwrap().texts[0].clone();
            s.execute("actionTimeline.setEnabled", json!({"step":step_id,"enabled":false})).unwrap();
            let saved = s.active().unwrap().save_snapshot();
            let bytes = photocraft_io::export(&saved, "pcraft", &Default::default()).unwrap().bytes;
            let doc = photocraft_io::import("text.pcraft", &bytes).unwrap().document;
            let mut reopened = Session::new();
            reopened.add_document(doc, None);
            assert!(find(&reopened.active().unwrap().doc, "letters").unwrap().texts.is_empty());
            reopened.execute("actionTimeline.setEnabled", json!({"step":step_id,"enabled":true})).unwrap();
            assert_eq!(find(&reopened.active().unwrap().doc, "letters").unwrap().texts[0], restored);
        }
    }

    #[test]
    fn sketch_text_move_and_invalid_inputs_are_atomic() {
        let mut s = text_session();
        for params in [
            json!({"sketch":"letters","text":" ","font":"Inter","size":30,"x":0,"y":50}),
            json!({"sketch":"letters","text":"O","font":"no such PhotoCraft font","size":30,"x":0,"y":50}),
        ] {
            let before = s.active().unwrap().doc.clone();
            assert!(s.execute("sketch.text", params).is_err());
            assert_eq!(s.active().unwrap().doc, before);
        }
        s.execute("sketch.text", text_params("O")).unwrap();
        let before = find(&s.active().unwrap().doc, "letters").unwrap().texts[0].clone();
        s.execute("actionTimeline.moveSketch", json!({"sketch":"letters","dx":15,"dy":5})).unwrap();
        let after = &find(&s.active().unwrap().doc, "letters").unwrap().texts[0];
        assert_eq!(after.origin, [before.origin[0] + 15.0, before.origin[1] + 5.0]);
        assert_eq!(after.outline, before.outline.transform(&photocraft_geom::Affine { m: [1.0, 0.0, 0.0, 1.0, 15.0, 5.0] }));
        assert!(s.active().unwrap().action_timeline.steps().iter().all(|step| step.broken.is_none()));
        assert!(s.undo());
        assert_eq!(find(&s.active().unwrap().doc, "letters").unwrap().texts[0], before);
        assert!(s.redo());
    }

    #[test]
    fn sketch_text_style_change_captures_the_new_face_for_replay() {
        let mut s = text_session();
        s.execute("sketch.text", text_params("O")).unwrap();
        let original = find(&s.active().unwrap().doc, "letters").unwrap().texts[0].clone();
        let step = s.active().unwrap().action_timeline.steps().iter().find(|step| step.command.as_deref() == Some("sketch.text")).unwrap().id;
        let mut params = text_params("O");
        params["fontStyle"] = json!("Medium");
        s.execute("actionTimeline.setParams", json!({"step":step,"params":params})).unwrap();
        let changed = find(&s.active().unwrap().doc, "letters").unwrap().texts[0].clone();
        assert_eq!(changed.id, original.id);
        assert_ne!(changed.font_data, original.font_data);
        assert_ne!(changed.outline, original.outline);
        s.execute("actionTimeline.setEnabled", json!({"step":step,"enabled":false})).unwrap();
        let mut params = text_params("A");
        params["fontStyle"] = json!("Medium");
        s.execute("actionTimeline.setParams", json!({"step":step,"params":params})).unwrap();
        let saved = s.active().unwrap().save_snapshot();
        let bytes = photocraft_io::export(&saved, "pcraft", &Default::default()).unwrap().bytes;
        let doc = photocraft_io::import("suppressed.pcraft", &bytes).unwrap().document;
        let mut s = Session::new();
        s.add_document(doc, None);
        s.execute("actionTimeline.setEnabled", json!({"step":step,"enabled":true})).unwrap();
        let restored = &find(&s.active().unwrap().doc, "letters").unwrap().texts[0];
        assert_eq!(restored.text, "A");
        assert_eq!(restored.font_data, changed.font_data);
        let prior = restored.clone();
        let mut params = text_params("A");
        params["font"] = json!("JetBrains Mono");
        s.execute("actionTimeline.setParams", json!({"step":step,"params":params})).unwrap();
        let replaced = &find(&s.active().unwrap().doc, "letters").unwrap().texts[0];
        assert_eq!(replaced.id, prior.id);
        assert_eq!(replaced.font, "JetBrains Mono");
        assert_ne!(replaced.font_data, prior.font_data);
        assert_ne!(replaced.outline, prior.outline);
    }

    #[test]
    fn sketch_text_upsert_and_delete_keep_other_geometry() {
        let mut s = text_session();
        s.execute("sketch.circle", json!({"sketch":"letters","center":[140,60],"radius":10})).unwrap();
        let id = s.execute("sketch.text", text_params("O")).unwrap()["textId"].as_u64().unwrap();
        let before = find(&s.active().unwrap().doc, "letters").unwrap().texts[0].clone();
        let mut params = text_params("A");
        params["textId"] = json!(id);
        params["size"] = json!(55);
        s.execute("sketch.text", params).unwrap();
        let sketch = find(&s.active().unwrap().doc, "letters").unwrap();
        assert_eq!(sketch.texts.len(), 1);
        assert_eq!(sketch.texts[0].id, id);
        assert_eq!(sketch.texts[0].text, "A");
        assert_ne!(sketch.texts[0].outline, before.outline);
        assert_eq!(sketch.texts[0].font_data, before.font_data);
        let updated = sketch.clone();
        s.execute("sketch.deleteText", json!({"sketch":"letters","textId":id})).unwrap();
        let sketch = find(&s.active().unwrap().doc, "letters").unwrap();
        assert!(sketch.texts.is_empty());
        assert_eq!(sketch.entities, updated.entities);
        assert!(s.undo());
        assert_eq!(find(&s.active().unwrap().doc, "letters").unwrap(), &updated);
    }

    #[test]
    fn sketch_text_deleted_id_is_not_reused_when_deletion_is_suppressed() {
        let mut s = text_session();
        let first = s.execute("sketch.text", text_params("A")).unwrap()["textId"].as_u64().unwrap();
        s.execute("sketch.deleteText", json!({"sketch":"letters","textId":first})).unwrap();
        let deletion = s.active().unwrap().action_timeline.steps().iter().find(|step| step.command.as_deref() == Some("sketch.deleteText")).unwrap().id;
        let mut reused = text_params("B");
        reused["textId"] = json!(first);
        assert!(s.execute("sketch.text", reused).is_err());
        let bytes = photocraft_io::export(&s.active().unwrap().save_snapshot(), "pcraft", &Default::default()).unwrap().bytes;
        let doc = photocraft_io::import("deleted-text.pcraft", &bytes).unwrap().document;
        let mut reopened = Session::new();
        reopened.add_document(doc, None);
        let second = reopened.execute("sketch.text", text_params("B")).unwrap()["textId"].as_u64().unwrap();
        assert_ne!(first, second);
        reopened.execute("actionTimeline.setEnabled", json!({"step":deletion,"enabled":false})).unwrap();
        let texts = &find(&reopened.active().unwrap().doc, "letters").unwrap().texts;
        assert!(texts.iter().any(|text| text.id == first && text.text == "A"));
        assert!(texts.iter().any(|text| text.id == second && text.text == "B"));
        assert!(reopened.active().unwrap().action_timeline.steps().iter().all(|step| step.broken.is_none()));
    }

    #[test]
    fn cubic_arc_controls_follow_both_directions_and_remain_smooth_between_segments() {
        for (clockwise, direction) in [(true, 1.0), (false, -1.0)] {
            let knots = cubic_arc([10.0, 0.0], [-10.0, 0.0], [0.0, 0.0], clockwise).unwrap();
            assert_eq!(knots.len(), 3);
            assert!(knots[0].out_ctrl.y * direction > 0.0);
            let middle = &knots[1];
            let incoming = [middle.in_ctrl.x - middle.anchor.x, middle.in_ctrl.y - middle.anchor.y];
            let outgoing = [middle.out_ctrl.x - middle.anchor.x, middle.out_ctrl.y - middle.anchor.y];
            assert!(incoming[0].hypot(incoming[1]) > 0.0);
            assert!(outgoing[0].hypot(outgoing[1]) > 0.0);
            assert!(dot(incoming, outgoing) < 0.0);
            assert!((incoming[0] * outgoing[1] - incoming[1] * outgoing[0]).abs() < 1e-8);
        }
    }

    fn setup() -> Session {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":100,"height":100,"background":"white"})).unwrap();
        s.execute("sketch.create", json!({"sketch":"outline","x":10,"y":10,"width":80,"height":80})).unwrap();
        s
    }

    #[test]
    fn joining_open_corner_endpoints_repairs_the_profile_and_consumer_without_adding_a_line() {
        for kind in ["fillet", "chamfer"] {
            let mut s = setup();
            s.execute("sketch.corner", json!({"sketch":"outline","firstEdge":1,"secondEdge":2,"kind":kind,"size":20})).unwrap();
            s.execute("sketch.finish", json!({"sketch":"outline"})).unwrap();
            s.execute("image.adjustments.invert", json!({})).unwrap();
            s.execute("sketch.removeCorner", json!({"sketch":"outline","vertex":2,"reconnect":false})).unwrap();
            let before = s.active().unwrap().doc.clone();
            let sketch = find(&before, "outline").unwrap();
            let source = sketch.entity(1).unwrap().endpoints().unwrap()[1];
            let target = sketch.entity(2).unwrap().endpoints().unwrap()[0];
            let at = sketch.point(target).unwrap().point;
            assert!(is_open_endpoint(sketch, source) && is_open_endpoint(sketch, target));
            assert!(path(sketch).is_err());
            assert!(s.active().unwrap().action_timeline.steps().iter().any(|step| step.broken.is_some()));
            s.execute("sketch.movePoint", json!({"sketch":"outline","point":source,"x":at[0],"y":at[1]})).unwrap();
            let state = s.active().unwrap();
            let joined = find(&state.doc, "outline").unwrap();
            assert!(path(joined).is_ok());
            assert_eq!(joined.entities.len(), sketch.entities.len());
            assert_eq!(joined.shared_vertex([1, 2]).map(|index| joined.points[index].id), Some(target));
            assert!(joined.points.len() < sketch.points.len());
            assert!(state.action_timeline.steps().iter().all(|step| step.broken.is_none()));
            assert_ne!(state.doc.layers, before.layers, "closing the profile repairs its existing pixel consumer");
            assert!(s.undo());
            assert_eq!(s.active().unwrap().doc, before);
            assert!(s.redo());
            let bytes = photocraft_io::export(&s.active().unwrap().save_snapshot(), "pcraft", &Default::default()).unwrap().bytes;
            let doc = photocraft_io::import("joined.pcraft", &bytes).unwrap().document;
            let mut reopened = Session::new();
            reopened.add_document(doc, None);
            reopened.execute("actionTimeline.moveSketch", json!({"sketch":"outline","dx":5,"dy":5})).unwrap();
            assert!(reopened.active().unwrap().action_timeline.steps().iter().all(|step| step.broken.is_none()));
            assert!(path(find(&reopened.active().unwrap().doc, "outline").unwrap()).is_ok());
        }
    }

    #[test]
    fn endpoint_joining_cannot_collapse_a_curve_or_join_a_circle_center() {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":100,"height":100})).unwrap();
        s.execute("sketch.create", json!({"sketch":"line"})).unwrap();
        s.execute("sketch.line", json!({"sketch":"line","from":[10,10],"to":[40,10]})).unwrap();
        let before = s.active().unwrap().doc.clone();
        let history = s.active().unwrap().history.current_id();
        assert!(s.execute("sketch.movePoint", json!({"sketch":"line","point":2,"x":10,"y":10})).is_err());
        assert_eq!(s.active().unwrap().doc, before);
        assert_eq!(s.active().unwrap().history.current_id(), history);
        s.execute("sketch.circle", json!({"sketch":"line","center":[60,10],"radius":10})).unwrap();
        s.execute("sketch.movePoint", json!({"sketch":"line","point":2,"x":60,"y":10})).unwrap();
        let sketch = find(&s.active().unwrap().doc, "line").unwrap();
        assert!(sketch.point(2).is_some());
        assert_eq!(sketch.points.len(), 3, "a circle center is not an open endpoint to weld");
    }

    #[test]
    fn sketch_reordering_is_undoable_without_changing_geometry_pixels_or_selection() {
        let mut s = setup();
        s.execute("sketch.finish", json!({"sketch":"outline"})).unwrap();
        s.execute("image.adjustments.invert", json!({})).unwrap();
        for id in ["middle", "latest"] {
            s.execute("sketch.create", json!({"sketch":id})).unwrap();
        }
        let before = s.active().unwrap().doc.clone();
        let steps: Vec<_> = s.active().unwrap().action_timeline.steps().iter().map(|step| step.id).collect();
        let order = |s: &mut Session| {
            s.execute("sketch.list", json!({})).unwrap()["sketches"]
                .as_array()
                .unwrap()
                .iter()
                .map(|sketch| sketch["id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(order(&mut s), ["latest", "middle", "outline"]);
        s.execute("sketch.reorder", json!({"sketch":"outline","index":0})).unwrap();
        assert_eq!(order(&mut s), ["outline", "latest", "middle"]);
        let state = s.active().unwrap();
        assert_eq!(state.doc.layers, before.layers);
        assert_eq!(state.doc.selection, before.selection);
        assert_eq!(find(&state.doc, "outline").unwrap(), find(&before, "outline").unwrap());
        assert_eq!(state.action_timeline.steps().iter().take(steps.len()).map(|step| step.id).collect::<Vec<_>>(), steps);
        assert!(!state.action_timeline.steps().last().unwrap().is_selection_action());
        assert!(s.undo());
        assert_eq!(s.active().unwrap().doc, before);
        assert!(s.redo());
        assert_eq!(order(&mut s), ["outline", "latest", "middle"]);
        let history = s.active().unwrap().history.current_id();
        s.execute("sketch.reorder", json!({"sketch":"outline","index":0})).unwrap();
        for params in [
            json!({"sketch":"missing","index":0}),
            json!({"sketch":"outline"}),
            json!({"sketch":"outline","index":-1}),
            json!({"sketch":"outline","index":0.5}),
            json!({"sketch":"outline","index":3}),
            json!({"sketch":"outline","index":"0"}),
        ] {
            assert!(s.execute("sketch.reorder", params).is_err());
        }
        assert_eq!(s.active().unwrap().history.current_id(), history);
        assert_eq!(order(&mut s), ["outline", "latest", "middle"]);
        s.execute("sketch.reorder", json!({"sketch":"outline","index":2})).unwrap();
        assert_eq!(order(&mut s), ["latest", "middle", "outline"]);
    }

    #[test]
    fn sketch_names_and_visibility_are_undoable_without_changing_geometry_or_image_content() {
        let mut s = setup();
        s.execute("sketch.finish", json!({"sketch":"outline"})).unwrap();
        s.execute("image.adjustments.invert", json!({})).unwrap();
        let before = s.active().unwrap().doc.clone();
        s.execute("sketch.rename", json!({"sketch":"outline","name":"Outer profile"})).unwrap();
        s.execute("sketch.setVisible", json!({"sketch":"outline","visible":true})).unwrap();
        let state = s.active().unwrap();
        assert_eq!(state.doc.sketches[0].id, before.sketches[0].id);
        assert_eq!(state.doc.sketches[0].points, before.sketches[0].points);
        assert_eq!(state.doc.layers, before.layers);
        assert_eq!(state.doc.selection, before.selection);
        assert_eq!(state.doc.sketches[0].display_name(), "Outer profile");
        assert!(state.doc.sketches[0].visible);
        assert!(!state.action_timeline.steps().last().unwrap().is_selection_action());
        assert!(s.undo());
        assert!(!s.active().unwrap().doc.sketches[0].visible);
        assert!(s.undo());
        assert_eq!(s.active().unwrap().doc.as_ref(), before.as_ref());
        assert!(s.redo());
        assert!(s.redo());
        let history = s.active().unwrap().history.current_id();
        for name in ["".to_owned(), " ".to_owned(), "bad\nname".to_owned(), "x".repeat(129)] {
            assert!(s.execute("sketch.rename", json!({"sketch":"outline","name":name})).is_err());
        }
        assert!(s.execute("sketch.setVisible", json!({"sketch":"outline","visible":"false"})).is_err());
        assert_eq!(s.active().unwrap().history.current_id(), history);
    }

    #[test]
    fn deleting_or_trimming_a_treated_line_preserves_the_remaining_visible_edges() {
        for kind in ["fillet", "chamfer"] {
            for command in ["sketch.deleteEntity", "sketch.trim"] {
                let mut s = setup();
                for edges in [[1, 2], [2, 3]] {
                    s.execute("sketch.corner", json!({"sketch":"outline","firstEdge":edges[0],"secondEdge":edges[1],"kind":kind,"size":20})).unwrap();
                }
                let before = s.active().unwrap().doc.sketches[0].clone();
                let mut params = json!({"sketch":"outline","entity":2});
                if command == "sketch.trim" {
                    params["at"] = json!([90, 50]);
                }
                s.execute(command, params).unwrap();
                let after = &s.active().unwrap().doc.sketches[0];
                assert!(after.entity(2).is_none());
                assert!(after.corners.is_empty());
                assert!(path(after).is_err(), "deletion can leave an open sketch");
                assert!(outline(after).is_ok(), "open geometry remains drawable");
                for id in [1, 3] {
                    let old = entity_path(&before, id).unwrap();
                    let new = entity_path(after, id).unwrap();
                    for (a, b) in old.subpaths[0].knots.iter().zip(&new.subpaths[0].knots) {
                        assert!((a.anchor.x - b.anchor.x).hypot(a.anchor.y - b.anchor.y) < 1e-6, "unremoved lines keep their visible endpoints");
                    }
                }
                assert!(s.undo());
                assert_eq!(s.active().unwrap().doc.sketches[0], before);
            }
        }
    }

    #[test]
    fn corner_curves_can_be_removed_open_or_restored_to_the_original_sharp_corner() {
        for kind in ["fillet", "chamfer"] {
            let mut s = setup();
            s.execute("sketch.corner", json!({"sketch":"outline","firstEdge":1,"secondEdge":2,"kind":kind,"size":20})).unwrap();
            let before = s.active().unwrap().doc.sketches[0].clone();
            s.execute("sketch.removeCorner", json!({"sketch":"outline","vertex":2,"reconnect":true})).unwrap();
            let sharp = &s.active().unwrap().doc.sketches[0];
            assert!(sharp.corners.is_empty());
            assert!(sharp.shared_vertex([1, 2]).is_some());
            assert!(path(sharp).is_ok());
            assert!(s.undo());
            assert_eq!(s.active().unwrap().doc.sketches[0], before);
            s.execute("sketch.removeCorner", json!({"sketch":"outline","vertex":2})).unwrap();
            let open = &s.active().unwrap().doc.sketches[0];
            assert!(open.corners.is_empty());
            assert!(open.shared_vertex([1, 2]).is_none());
            assert!(path(open).is_err());
            assert!(outline(open).is_ok());
            s.execute("sketch.line", json!({"sketch":"outline","from":[70,10],"to":[90,10]})).unwrap();
            s.execute("sketch.line", json!({"sketch":"outline","from":[90,10],"to":[90,30]})).unwrap();
            assert!(path(&s.active().unwrap().doc.sketches[0]).is_ok(), "replacement lines reconnect the retained tangent endpoints");
        }
    }

    #[test]
    fn a_retained_corner_stays_editable_while_another_edge_is_missing() {
        let mut s = setup();
        s.execute("sketch.corner", json!({"sketch":"outline","firstEdge":1,"secondEdge":2,"kind":"fillet","size":10})).unwrap();
        s.execute("sketch.deleteEntity", json!({"sketch":"outline","entity":4})).unwrap();
        s.execute("sketch.corner", json!({"sketch":"outline","firstEdge":1,"secondEdge":2,"kind":"fillet","size":20})).unwrap();
        let sketch = &s.active().unwrap().doc.sketches[0];
        assert!(path(sketch).is_err());
        assert!(outline(sketch).is_ok());
        assert_eq!(sketch.corners[0].size, 20.0);
    }

    #[test]
    fn line_chains_circles_and_arcs_are_persistent_and_generate_one_selection() {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":200,"height":200})).unwrap();
        s.execute("sketch.create", json!({"sketch":"mixed"})).unwrap();
        s.execute("sketch.line", json!({"sketch":"mixed","from":[20,20],"to":[100,20]})).unwrap();
        s.execute("sketch.arc", json!({"sketch":"mixed","from":[100,20],"middle":[120,40],"to":[100,60]})).unwrap();
        s.execute("sketch.line", json!({"sketch":"mixed","from":[100,60],"to":[20,60]})).unwrap();
        s.execute("sketch.line", json!({"sketch":"mixed","from":[20,60],"to":[20,20]})).unwrap();
        s.execute("sketch.circle", json!({"sketch":"mixed","center":[160,40],"radius":12})).unwrap();
        s.execute("sketch.finish", json!({"sketch":"mixed"})).unwrap();
        let sketch = &s.active().unwrap().doc.sketches[0];
        assert_eq!(sketch.entities.len(), 5);
        assert!(matches!(sketch.entities[1], SketchEntity::Arc { .. }));
        let selection = s.active().unwrap().doc.selection.as_ref().unwrap();
        assert!(selection.rgba(50, 40)[0] > 0.0);
        assert!(selection.rgba(160, 40)[0] > 0.0);
        assert_eq!(selection.rgba(140, 100)[0], 0.0);
    }

    #[test]
    fn drawing_an_open_chain_refuses_finish_without_adding_a_false_closing_edge() {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":100,"height":100})).unwrap();
        s.execute("sketch.create", json!({"sketch":"open"})).unwrap();
        s.execute("sketch.line", json!({"sketch":"open","from":[10,10],"to":[90,10]})).unwrap();
        let entities = s.active().unwrap().doc.sketches[0].entities.clone();
        assert!(!s.active().unwrap().action_timeline.steps().last().unwrap().is_selection_action());
        assert!(s.execute("sketch.finish", json!({"sketch":"open"})).is_err());
        assert_eq!(s.active().unwrap().doc.sketches[0].entities, entities);
        assert!(s.active().unwrap().doc.selection.is_none());
    }

    #[test]
    fn nested_circle_is_an_unselected_hole_in_the_finished_profile() {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":100,"height":100})).unwrap();
        s.execute("sketch.create", json!({"sketch":"plate"})).unwrap();
        s.execute("sketch.rectangle", json!({"sketch":"plate","from":[10,10],"to":[90,90]})).unwrap();
        s.execute("sketch.circle", json!({"sketch":"plate","center":[50,50],"radius":15})).unwrap();
        s.execute("sketch.finish", json!({"sketch":"plate"})).unwrap();
        let selection = s.active().unwrap().doc.selection.as_ref().unwrap();
        assert!(selection.rgba(20, 20)[0] > 0.0);
        assert_eq!(selection.rgba(50, 50)[0], 0.0);
    }

    #[test]
    fn trim_splits_crossing_lines_into_shared_endpoints_and_keeps_closed_faces() {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":100,"height":100})).unwrap();
        s.execute("sketch.create", json!({"sketch":"crossings"})).unwrap();
        for (from, to) in [
            ([10, 20], [90, 20]),
            ([90, 20], [90, 80]),
            ([90, 80], [10, 80]),
            ([10, 80], [10, 20]),
            ([30, 10], [70, 10]),
            ([70, 10], [70, 90]),
            ([70, 90], [30, 90]),
            ([30, 90], [30, 10]),
        ] {
            s.execute("sketch.line", json!({"sketch":"crossings","from":from,"to":to})).unwrap();
        }
        let top = s.active().unwrap().doc.sketches[0].entities[0].id();
        s.execute("sketch.trim", json!({"sketch":"crossings","entity":top,"at":[50,20]})).unwrap();
        let sketch = &s.active().unwrap().doc.sketches[0];
        assert_eq!(sketch.points.iter().filter(|point| point.point == [30.0, 20.0]).count(), 1);
        assert!(
            sketch.entities.iter().any(|entity| matches!(entity, SketchEntity::Line { from, to, .. } if sketch.point(*from).unwrap().point == [10.0,20.0]))
        );
        let cycles = super::cycles(sketch).unwrap();
        assert!(!cycles.is_empty(), "the remaining geometry exposes bounded closed faces");
        assert!(super::path(sketch).is_ok(), "closed faces remain usable even when trimming leaves other open construction edges");
    }

    #[test]
    fn trim_can_continue_from_the_shared_endpoints_left_by_an_earlier_trim() {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":100,"height":100})).unwrap();
        s.execute("sketch.create", json!({"sketch":"t"})).unwrap();
        for (from, to) in [([10, 50], [90, 50]), ([40, 10], [40, 90]), ([60, 10], [60, 90])] {
            s.execute("sketch.line", json!({"sketch":"t","from":from,"to":to})).unwrap();
        }
        s.execute("sketch.trim", json!({"sketch":"t","entity":1,"at":[50,50]})).unwrap();
        let right = s.active().unwrap().doc.sketches[0]
            .entities
            .iter()
            .find_map(|entity| match entity {
                SketchEntity::Line { id, from, to }
                    if s.active().unwrap().doc.sketches[0].point(*from).unwrap().point == [60.0, 50.0]
                        || s.active().unwrap().doc.sketches[0].point(*to).unwrap().point == [60.0, 50.0] =>
                {
                    Some(*id)
                }
                _ => None,
            })
            .unwrap();
        assert!(s.execute("sketch.trim", json!({"sketch":"t","entity":right,"at":[60,70]})).is_ok());
    }

    #[test]
    fn repeated_trim_preserves_unrelated_crossings_and_removes_exactly_the_highlighted_sections() {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":200,"height":200})).unwrap();
        s.execute("sketch.create", json!({"sketch":"trim"})).unwrap();
        for (from, to) in [([10, 50], [90, 50]), ([30, 20], [30, 80]), ([70, 20], [70, 80]), ([110, 50], [190, 50]), ([150, 20], [150, 80])] {
            s.execute("sketch.line", json!({"sketch":"trim","from":from,"to":to})).unwrap();
        }
        let before = s.active().unwrap().doc.sketches[0].clone();
        let highlighted = trim_path(&before, 1, [50.0, 50.0]).unwrap();
        let pts = &highlighted.subpaths[0].knots;
        assert_eq!([pts[0].anchor.x, pts[1].anchor.x], [30.0, 70.0]);
        s.execute("sketch.trim", json!({"sketch":"trim","entity":1,"at":[50,50]})).unwrap();
        let sketch = &s.active().unwrap().doc.sketches[0];
        for id in [4, 5] {
            assert_eq!(sketch.entity(id), before.entity(id), "an unrelated crossing must not be duplicated or renumbered");
        }
        assert!(sketch.entities.iter().filter_map(|entity| entity.endpoints()).all(|[a, b]| {
            let (a, b) = (sketch.point(a).unwrap().point, sketch.point(b).unwrap().point);
            !(a[1] == 50.0 && b[1] == 50.0 && a[0].min(b[0]) < 50.0 && a[0].max(b[0]) > 50.0)
        }));
        s.execute("sketch.trim", json!({"sketch":"trim","entity":1,"at":[20,50]})).unwrap();
        assert!(s.active().unwrap().doc.sketches[0].entity(1).is_none());
        let vertical = s.active().unwrap().doc.sketches[0]
            .entities
            .iter()
            .find_map(|entity| {
                let [from, to] = entity.endpoints()?;
                let sketch = &s.active().unwrap().doc.sketches[0];
                let (a, b) = (sketch.point(from)?.point, sketch.point(to)?.point);
                (a == [30.0, 50.0] && b == [30.0, 80.0]).then_some(entity.id())
            })
            .unwrap();
        s.execute("sketch.trim", json!({"sketch":"trim","entity":vertical,"at":[30,70]})).unwrap();
        assert!(s.active().unwrap().doc.sketches[0].entity(vertical).is_none(), "shared endpoints from earlier trims remain usable");
    }

    #[test]
    fn trim_uses_live_t_junctions_not_orphans_and_can_remove_the_last_line() {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":100,"height":100})).unwrap();
        s.execute("sketch.create", json!({"sketch":"t"})).unwrap();
        for (from, to) in [([10, 50], [90, 50]), ([40, 50], [40, 90])] {
            s.execute("sketch.line", json!({"sketch":"t","from":from,"to":to})).unwrap();
        }
        let sketch = &s.active().unwrap().doc.sketches[0];
        let highlighted = trim_path(sketch, 1, [20.0, 50.0]).unwrap();
        assert_eq!(highlighted.subpaths[0].knots.last().unwrap().anchor.x, 40.0);
        s.execute("sketch.trim", json!({"sketch":"t","entity":2,"at":[40,70]})).unwrap();
        s.execute("sketch.trim", json!({"sketch":"t","entity":1,"at":[20,50]})).unwrap();
        let sketch = &s.active().unwrap().doc.sketches[0];
        assert!(sketch.entities.is_empty() && sketch.points.is_empty(), "deleted geometry's orphan points must not leave invisible trim boundaries");
        assert!(outline(sketch).unwrap().subpaths.is_empty());
        s.execute("edit.undo", json!({})).unwrap();
        assert!(!s.active().unwrap().doc.sketches[0].entities.is_empty());
    }

    #[test]
    fn trim_on_a_treated_edge_preserves_both_corners_and_their_replay() {
        for kind in ["fillet", "chamfer"] {
            let mut s = crate::session();
            s.execute("file.new", json!({"width":160,"height":160})).unwrap();
            s.execute("sketch.create", json!({"sketch":"trim"})).unwrap();
            s.execute("sketch.rectangle", json!({"sketch":"trim","from":[10,10],"to":[100,100]})).unwrap();
            s.execute("sketch.corner", json!({"sketch":"trim","firstEdge":1,"secondEdge":2,"kind":kind,"size":5})).unwrap();
            let step = s.active().unwrap().action_timeline.steps().last().unwrap().id;
            s.execute("sketch.corner", json!({"sketch":"trim","firstEdge":2,"secondEdge":3,"kind":kind,"size":5})).unwrap();
            s.execute("sketch.rectangle", json!({"sketch":"trim","from":[60,40],"to":[130,70]})).unwrap();
            let before = s.active().unwrap().doc.sketches[0].clone();
            let paths: Vec<_> = before.corners.iter().map(|corner| corner_path(&before, corner).unwrap()).collect();
            let highlighted = trim_path(&before, 2, [100.0, 55.0]).unwrap();
            assert!(highlighted.subpaths[0].knots.iter().all(|knot| knot.anchor.y > 10.0 && knot.anchor.y < 100.0));
            s.execute("sketch.trim", json!({"sketch":"trim","entity":2,"at":[100,55]})).unwrap();
            let after = &s.active().unwrap().doc.sketches[0];
            assert_eq!(after.corners.len(), before.corners.len());
            assert_ne!(after.corners[0].edges[1], after.corners[1].edges[0], "the split edge's treatments follow their own endpoint pieces");
            for (corner, original) in after.corners.iter().zip(paths) {
                let current = corner_path(after, corner).unwrap();
                for (a, b) in current.subpaths[0].knots.iter().zip(&original.subpaths[0].knots) {
                    assert!((a.anchor.x - b.anchor.x).hypot(a.anchor.y - b.anchor.y) < 1e-6, "trimming straight geometry must not move its retained corner");
                }
            }
            s.execute("edit.undo", json!({})).unwrap();
            assert_eq!(s.active().unwrap().doc.sketches[0], before);
            s.execute("edit.redo", json!({})).unwrap();
            let reply = s
                .execute("actionTimeline.setParams", json!({"step":step,"params":{"sketch":"trim","firstEdge":1,"secondEdge":2,"kind":kind,"size":6}}))
                .unwrap();
            assert_eq!(reply["replay"]["complete"], true, "editing the earlier corner replays the later trim: {reply}");
            s.execute("sketch.selection", json!({"sketch":"trim"})).unwrap();
            assert!(s.active().unwrap().doc.selection.as_ref().unwrap().rgba(20, 20)[0] > 0.0);
        }
    }

    #[test]
    fn trimming_a_replacement_curve_is_refused_without_losing_its_recipe() {
        let mut s = setup();
        s.execute("sketch.corner", json!({"sketch":"outline","firstEdge":1,"secondEdge":2,"kind":"fillet","size":10})).unwrap();
        s.execute("sketch.line", json!({"sketch":"outline","from":[60,12],"to":[95,12]})).unwrap();
        let before = s.active().unwrap().doc.sketches[0].clone();
        let target = before.entities.last().unwrap().id();
        assert!(trim_path(&before, target, [75.0, 12.0]).is_err());
        assert!(s.execute("sketch.trim", json!({"sketch":"outline","entity":target,"at":[75,12]})).is_err());
        assert_eq!(s.active().unwrap().doc.sketches[0], before);
    }

    #[test]
    fn trimming_an_overlap_keeps_closed_profiles_and_corners_while_spurs_remain() {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":200,"height":200})).unwrap();
        s.execute("sketch.create", json!({"sketch":"trim"})).unwrap();
        s.execute("sketch.rectangle", json!({"sketch":"trim","from":[50,10],"to":[150,190]})).unwrap();
        s.execute("sketch.corner", json!({"sketch":"trim","firstEdge":1,"secondEdge":2,"kind":"fillet","size":10})).unwrap();
        s.execute("sketch.rectangle", json!({"sketch":"trim","from":[25,60],"to":[75,140]})).unwrap();
        s.execute("sketch.trim", json!({"sketch":"trim","entity":6,"at":[75,100]})).unwrap();
        let sketch = &s.active().unwrap().doc.sketches[0];
        let outline = outline(sketch).unwrap();
        assert!(outline.subpaths.iter().any(|subpath| !subpath.closed), "the protruding construction segments remain editable");
        assert!(
            outline.subpaths.iter().any(|subpath| subpath.knots.iter().any(|knot| knot.in_ctrl != knot.anchor || knot.out_ctrl != knot.anchor)),
            "the rounded corner remains visible without deleting protrusions"
        );
        s.execute("sketch.selection", json!({"sketch":"trim"})).unwrap();
        let selection = s.active().unwrap().doc.selection.as_ref().unwrap();
        assert!(selection.rgba(100, 100)[0] > 0.0, "the larger closed profile remains available while open spurs remain");
        assert!(selection.rgba(30, 100)[0] > 0.0);
        assert_eq!(selection.rgba(149, 10)[0], 0.0, "the preserved profile still evaluates its fillet");
    }

    #[test]
    fn each_rectangle_line_keeps_its_identity_when_a_point_moves() {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":100,"height":100})).unwrap();
        s.execute("sketch.create", json!({"sketch":"rectangle"})).unwrap();
        s.execute("sketch.rectangle", json!({"sketch":"rectangle","from":[10,10],"to":[80,80]})).unwrap();
        assert!(s.active().unwrap().action_timeline.steps().last().unwrap().is_selection_action());
        let sketch = &s.active().unwrap().doc.sketches[0];
        let ids: Vec<_> = sketch.entities.iter().map(SketchEntity::id).collect();
        let point = sketch.points[0].id;
        s.execute("sketch.movePoint", json!({"sketch":"rectangle","point":point,"x":20,"y":15})).unwrap();
        assert_eq!(s.active().unwrap().doc.sketches[0].entities.iter().map(SketchEntity::id).collect::<Vec<_>>(), ids);
        s.execute("sketch.finish", json!({"sketch":"rectangle"})).unwrap();
        assert!(s.active().unwrap().doc.selection.is_some());
    }

    #[test]
    fn independent_corners_regenerate_selection_and_survive_native_reopen() {
        let mut s = setup();
        s.execute("sketch.corner", json!({"sketch":"outline","firstEdge":4,"secondEdge":1,"kind":"fillet","size":20})).unwrap();
        let fillet = s.active().unwrap().action_timeline.steps().last().unwrap().id;
        s.execute("sketch.corner", json!({"sketch":"outline","firstEdge":2,"secondEdge":3,"kind":"chamfer","size":12})).unwrap();
        assert!(s.active().unwrap().doc.selection.is_none(), "geometry is independent of the pixel selection");
        s.execute("sketch.selection", json!({"sketch":"outline"})).unwrap();
        assert!(s.active().unwrap().doc.selection.as_ref().unwrap().rgba(11, 11)[0] < 0.1);
        let params = json!({"sketch":"outline","firstEdge":4,"secondEdge":1,"kind":"fillet","size":2});
        s.execute("actionTimeline.setParams", json!({"step":fillet,"params":params})).unwrap();
        assert!(s.active().unwrap().doc.selection.as_ref().unwrap().rgba(11, 11)[0] > 0.5);
        s.execute("actionTimeline.setEnabled", json!({"step":fillet,"enabled":false})).unwrap();
        let sketch = &s.active().unwrap().doc.sketches[0];
        assert_eq!(sketch.corners.len(), 1);
        assert_eq!(sketch.corners[0].kind, CornerKind::Chamfer);
        let bytes = photocraft_format::save_to_bytes(&s.active().unwrap().save_snapshot(), &Default::default()).unwrap();
        let restored = photocraft_format::load_from_bytes(&bytes).unwrap();
        assert_eq!(restored.sketches, s.active().unwrap().doc.sketches);
        let mut reopened = Session::new();
        reopened.add_document(restored, None);
        let reply = reopened.execute("actionTimeline.setEnabled", json!({"step":fillet,"enabled":true})).unwrap();
        assert_eq!(reply["replay"]["complete"], true, "the persisted construction recipe remains editable: {reply}");
        assert_eq!(reopened.active().unwrap().doc.sketches[0].corners.len(), 2);
        assert!(reopened.active().unwrap().doc.selection.as_ref().unwrap().rgba(11, 11)[0] > 0.5);
    }

    #[test]
    fn applying_the_same_corner_again_updates_its_treatment_without_duplication() {
        let mut s = setup();
        s.execute("sketch.corner", json!({"sketch":"outline","firstEdge":1,"secondEdge":2,"kind":"fillet","size":10})).unwrap();
        s.execute("sketch.corner", json!({"sketch":"outline","firstEdge":1,"secondEdge":2,"kind":"fillet","size":20})).unwrap();
        let sketch = &s.active().unwrap().doc.sketches[0];
        assert_eq!(sketch.corners.len(), 1);
        assert_eq!(sketch.corners[0].size, 20.0);
    }

    #[test]
    fn disconnected_edges_and_excessive_sizes_are_atomic_and_undo_keeps_geometry() {
        let mut s = setup();
        let before = s.active().unwrap().doc.clone();
        let history = s.active().unwrap().history.past_len();
        for (a, b, size) in [(1, 3, 5), (1, 1, 5), (1, 9, 5), (1, 2, 100), (1, 2, 0)] {
            assert!(s.execute("sketch.corner", json!({"sketch":"outline","firstEdge":a,"secondEdge":b,"kind":"fillet","size":size})).is_err());
            assert_eq!(s.active().unwrap().doc, before);
            assert_eq!(s.active().unwrap().history.past_len(), history);
        }
        s.execute("sketch.selection", json!({"sketch":"outline"})).unwrap();
        s.execute("select.deselect", json!({})).unwrap();
        assert_eq!(s.active().unwrap().doc.sketches, before.sketches);
        s.execute("edit.undo", json!({})).unwrap();
        assert!(s.active().unwrap().doc.selection.is_some());
        assert_eq!(s.active().unwrap().doc.sketches, before.sketches);
    }

    #[test]
    fn concave_corner_and_vertex_movement_keep_the_same_topological_references() {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":100,"height":100})).unwrap();
        s.execute("sketch.create", json!({"sketch":"L","points":[[10,10],[90,10],[90,40],[40,40],[40,90],[10,90]]})).unwrap();
        s.execute("sketch.selection", json!({"sketch":"L"})).unwrap();
        let before = s.active().unwrap().doc.selection.clone().unwrap();
        s.execute("sketch.corner", json!({"sketch":"L","firstEdge":3,"secondEdge":4,"kind":"fillet","size":10})).unwrap();
        s.execute("sketch.selection", json!({"sketch":"L"})).unwrap();
        assert!(
            s.active().unwrap().doc.selection.as_ref().unwrap().rgba(41, 41)[0] > before.rgba(41, 41)[0],
            "rounding the inward corner adds coverage into the notch"
        );
        let ids: Vec<_> = s.active().unwrap().doc.sketches[0].vertices.iter().map(|v| v.id).collect();
        s.execute("sketch.moveVertex", json!({"sketch":"L","vertex":2,"x":60,"y":10})).unwrap();
        s.execute("sketch.selection", json!({"sketch":"L"})).unwrap();
        let st = s.active().unwrap();
        assert!(st.doc.selection.as_ref().unwrap().rgba(85, 20)[0] < before.rgba(85, 20)[0], "the moved vertex changes the generated outline");
        assert_eq!(st.doc.sketches[0].vertices.iter().map(|v| v.id).collect::<Vec<_>>(), ids);
        assert_eq!(st.doc.sketches[0].corners[0].edges, [3, 4]);
        let moved = st.doc.sketches.clone();
        s.execute("edit.undo", json!({})).unwrap();
        s.execute("edit.undo", json!({})).unwrap();
        assert_ne!(s.active().unwrap().doc.sketches, moved);
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(s.active().unwrap().doc.sketches, moved);
    }

    #[test]
    fn browsing_geometry_drives_pixel_edits_and_missing_roots_block_dependents_until_repaired() {
        let mut s = setup();
        let root = s.active().unwrap().action_timeline.steps()[0].id;
        s.execute("sketch.corner", json!({"sketch":"outline","firstEdge":4,"secondEdge":1,"kind":"fillet","size":20})).unwrap();
        let corner = s.active().unwrap().action_timeline.steps()[1].id;
        let before = s.active().unwrap();
        let (history, cursor, geometry) = (before.history.current_id(), before.action_timeline.cursor(), before.doc.sketches.clone());
        s.execute("actionTimeline.activateSelection", json!({"step":corner})).unwrap();
        let st = s.active().unwrap();
        assert_eq!((st.history.current_id(), st.action_timeline.cursor(), st.doc.sketches.clone()), (history, cursor, geometry));
        s.execute("image.adjustments.invert", json!({})).unwrap();
        let st = s.active().unwrap();
        let layer = st.active_layer.unwrap();
        let old = st.doc.layer(layer).unwrap().surface().unwrap().rgba(11, 11)[0];
        let reply = s
            .execute("actionTimeline.setParams", json!({"step":corner,"params":{"sketch":"outline","firstEdge":4,"secondEdge":1,"kind":"fillet","size":2}}))
            .unwrap();
        assert_eq!(reply["replay"]["complete"], true, "{reply}");
        assert!(s.active().unwrap().doc.layer(layer).unwrap().surface().unwrap().rgba(11, 11)[0] < old, "the existing pixel edit follows the edited radius");
        let reply = s.execute("actionTimeline.setEnabled", json!({"step":root,"enabled":false})).unwrap();
        assert_eq!(reply["replay"]["complete"], false, "{reply}");
        assert!(s.active().unwrap().doc.sketches.is_empty());
        assert!(s.active().unwrap().action_timeline.steps()[1].broken.is_some());
        let reply = s.execute("actionTimeline.setEnabled", json!({"step":root,"enabled":true})).unwrap();
        assert_eq!(reply["replay"]["complete"], true, "{reply}");
        assert_eq!(s.active().unwrap().doc.sketches[0].corners.len(), 1);
        let reply = s.execute("actionTimeline.setParams", json!({"step":root,"params":{"sketch":"outline","x":200,"y":10,"width":80,"height":80}})).unwrap();
        assert_eq!(reply["replay"]["complete"], false, "an empty generated region must block its consumer, not fill the whole canvas");
        assert!(s.active().unwrap().doc.layer(layer).unwrap().surface().unwrap().rgba(50, 50)[0] > 0.5);
    }

    #[test]
    fn treatments_cannot_cross_remote_edges_and_unsupported_canvas_transforms_are_atomic() {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":100,"height":100})).unwrap();
        s.execute("sketch.create", json!({"sketch":"U","points":[[0,0],[90,0],[90,90],[80,90],[80,10],[10,10],[10,90],[0,90]]})).unwrap();
        s.execute("sketch.corner", json!({"sketch":"U","firstEdge":1,"secondEdge":2,"kind":"fillet","size":2})).unwrap();
        let mut requested = json!({"sketch":"U","firstEdge":1,"secondEdge":2,"kind":"fillet","size":60});
        let fitted = fitted_corner_size(&s.active().unwrap().doc.sketches[0], &requested).unwrap();
        assert!(fitted > 2.0 && fitted <= 60.0, "the remote edge should constrain but not eliminate the fit: {fitted}");
        requested["size"] = json!(fitted);
        assert!(proposed(&s.active().unwrap().doc.sketches[0], "sketch.corner", &requested).is_ok());
        s.execute("sketch.corner", requested).unwrap();
        let before = s.active().unwrap().doc.clone();
        let history = s.active().unwrap().history.current_id();
        assert!(s.execute("sketch.corner", json!({"sketch":"U","firstEdge":1,"secondEdge":2,"kind":"fillet","size":60})).is_err());
        for (command, p) in [
            ("image.imageSize", json!({"width":50,"height":50})),
            ("image.canvasSize", json!({"width":50,"height":50})),
            ("image.imageRotation.180", json!({})),
        ] {
            assert!(s.precheck(command, &p).is_err());
            assert!(s.execute(command, p).is_err());
        }
        assert_eq!(s.active().unwrap().doc, before);
        assert_eq!(s.active().unwrap().history.current_id(), history);
    }

    #[test]
    fn geometry_and_selection_generation_do_not_depend_on_the_previous_pixel_mask() {
        let mut s = setup();
        s.execute("select.rect", json!({"x":30,"y":30,"width":20,"height":20})).unwrap();
        let mask = s.active().unwrap().action_timeline.steps().last().unwrap().id;
        s.execute("actionTimeline.activateSelection", json!({"step":mask})).unwrap();
        s.execute("sketch.create", json!({"sketch":"second","x":5,"y":5,"width":80,"height":80})).unwrap();
        s.execute("sketch.corner", json!({"sketch":"second","firstEdge":1,"secondEdge":2,"kind":"chamfer","size":10})).unwrap();
        s.execute("sketch.selection", json!({"sketch":"second"})).unwrap();
        let before = s.active().unwrap().doc.selection.clone();
        let reply = s.execute("actionTimeline.setEnabled", json!({"step":mask,"enabled":false})).unwrap();
        assert_eq!(reply["replay"]["complete"], true, "the generated region must not inherit the unrelated mask's dependency: {reply}");
        assert_eq!(s.active().unwrap().doc.selection, before);
        assert_eq!(s.active().unwrap().doc.sketches.len(), 2);
    }

    #[test]
    fn full_edge_treatments_and_fit_helper_use_the_available_span() {
        for kind in ["fillet", "chamfer"] {
            let mut s = crate::session();
            s.execute("file.new", json!({"width":120,"height":120})).unwrap();
            s.execute("sketch.create", json!({"sketch":"square","points":[[10,10],[110,10],[110,110],[10,110]]})).unwrap();
            let params = json!({"sketch":"square","firstEdge":1,"secondEdge":2,"kind":kind,"size":80});
            let fitted = fitted_corner_size(&s.active().unwrap().doc.sketches[0], &params).unwrap();
            assert!(fitted > 50.0 && fitted <= 100.0, "{kind}: {fitted}");
            s.execute("sketch.corner", json!({"sketch":"square","firstEdge":1,"secondEdge":2,"kind":kind,"size":fitted})).unwrap();
            assert!(path(&s.active().unwrap().doc.sketches[0]).is_ok());

            let mut oversized = params.clone();
            oversized["size"] = json!(500.0);
            let clamped = fitted_corner_size(&s.active().unwrap().doc.sketches[0], &oversized).unwrap();
            assert!(clamped > 50.0 && clamped <= 100.0, "{kind}: {clamped}");
            let invalid = json!({"sketch":"square","firstEdge":99,"secondEdge":2,"kind":kind,"size":80});
            assert!(fitted_corner_size(&s.active().unwrap().doc.sketches[0], &invalid).is_err());
        }
    }

    #[test]
    fn adjacent_treatments_can_meet_at_a_full_shared_edge_without_crossing() {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":120,"height":120})).unwrap();
        s.execute("sketch.create", json!({"sketch":"square","points":[[10,10],[110,10],[110,110],[10,110]]})).unwrap();
        s.execute("sketch.corner", json!({"sketch":"square","firstEdge":1,"secondEdge":2,"kind":"fillet","size":50})).unwrap();
        s.execute("sketch.corner", json!({"sketch":"square","firstEdge":2,"secondEdge":3,"kind":"fillet","size":50})).unwrap();
        let sketch = &s.active().unwrap().doc.sketches[0];
        let edge = entity_path(sketch, 2).unwrap();
        assert!(
            (edge.subpaths[0].knots[0].anchor.x - edge.subpaths[0].knots[1].anchor.x)
                .hypot(edge.subpaths[0].knots[0].anchor.y - edge.subpaths[0].knots[1].anchor.y)
                < 1e-6
        );
        assert!(path(sketch).is_ok());
    }

    #[test]
    fn a_larger_neighbouring_fillet_blends_into_and_trims_the_existing_arc() {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":140,"height":140,"background":"white"})).unwrap();
        s.execute("sketch.create", json!({"sketch":"step","points":[[0,0],[120,0],[120,120],[100,120],[100,110],[110,110],[110,100],[0,100]]})).unwrap();
        s.execute("sketch.corner", json!({"sketch":"step","firstEdge":4,"secondEdge":5,"kind":"fillet","size":8})).unwrap();
        let earlier = s.active().unwrap().doc.sketches[0].corners[0].clone();
        let before = corner_path(&s.active().unwrap().doc.sketches[0], &earlier).unwrap();
        let earlier_end_before = before.subpaths[0].knots.last().unwrap().anchor;
        s.execute("sketch.corner", json!({"sketch":"step","firstEdge":5,"secondEdge":6,"kind":"fillet","size":12})).unwrap();
        let sketch = &s.active().unwrap().doc.sketches[0];
        let earlier = sketch.corners.iter().find(|corner| corner.edges == [4, 5]).unwrap();
        let later = sketch.corners.iter().find(|corner| corner.edges == [5, 6]).unwrap();
        let earlier_path = corner_path(sketch, earlier).unwrap();
        let later_path = corner_path(sketch, later).unwrap();
        let earlier_end = earlier_path.subpaths[0].knots.last().unwrap();
        let later_start = later_path.subpaths[0].knots.first().unwrap();
        let join_a = [earlier_end.anchor.x, earlier_end.anchor.y];
        let join_b = [later_start.anchor.x, later_start.anchor.y];
        assert!((join_a[0] - join_b[0]).hypot(join_a[1] - join_b[1]) < 1e-6);
        assert!((join_a[0] - earlier_end_before.x).hypot(join_a[1] - earlier_end_before.y) > 1e-3, "the first arc is trimmed back");
        let incoming = [earlier_end.anchor.x - earlier_end.in_ctrl.x, earlier_end.anchor.y - earlier_end.in_ctrl.y];
        let outgoing = [later_start.out_ctrl.x - later_start.anchor.x, later_start.out_ctrl.y - later_start.anchor.y];
        assert!(dot(incoming, outgoing) > 0.0, "the adjacent arcs meet with the same tangent direction");
        let line = entity_path(sketch, 5).unwrap();
        let ends = &line.subpaths[0].knots;
        assert!((ends[0].anchor.x - ends[1].anchor.x).hypot(ends[0].anchor.y - ends[1].anchor.y) < 1e-6);
        assert!(path(sketch).is_ok());
        assert!(outline(sketch).is_ok());
        let before = s.active().unwrap().doc.clone();
        let history = s.active().unwrap().history.current_id();
        for (command, params) in [
            ("sketch.removeCorner", json!({"sketch":"step","vertex":5})),
            ("sketch.deleteEntity", json!({"sketch":"step","entity":4})),
            ("sketch.trim", json!({"sketch":"step","entity":5,"at":[105,110]})),
        ] {
            assert!(s.execute(command, params).is_err(), "{command} must refuse an unsupported partial blend edit");
            assert_eq!(s.active().unwrap().doc, before, "{command} must be atomic");
            assert_eq!(s.active().unwrap().history.current_id(), history);
        }
    }

    #[test]
    fn a_concave_step_fillet_blends_with_new_fillet_neighbors_on_both_ends() {
        let mut s = crate::session();
        s.execute("file.new", json!({"width":140,"height":140,"background":"white"})).unwrap();
        s.execute("sketch.create", json!({"sketch":"step","points":[[20,30],[20,10],[30,10],[30,0],[100,0],[100,100],[0,100],[0,60],[20,60]]})).unwrap();
        s.execute("sketch.corner", json!({"sketch":"step","firstEdge":2,"secondEdge":3,"kind":"fillet","size":8})).unwrap();
        let sketch = &s.active().unwrap().doc.sketches[0];
        let central = sketch.corners.iter().find(|corner| corner.edges == [2, 3]).unwrap();
        let central_before = corner_path(sketch, central).unwrap();
        let before_knots = &central_before.subpaths[0].knots;
        assert!(((before_knots[0].anchor.x - 20.0).hypot(before_knots[0].anchor.y - 10.0) - 2.0).abs() < 1e-6);
        assert!(((before_knots.last().unwrap().anchor.x - 30.0).hypot(before_knots.last().unwrap().anchor.y) - 2.0).abs() < 1e-6);

        s.execute("sketch.corner", json!({"sketch":"step","firstEdge":1,"secondEdge":2,"kind":"fillet","size":12})).unwrap();
        s.execute("sketch.corner", json!({"sketch":"step","firstEdge":3,"secondEdge":4,"kind":"fillet","size":12})).unwrap();
        let sketch = &s.active().unwrap().doc.sketches[0];
        let previous = sketch.corners.iter().find(|corner| corner.edges == [1, 2]).unwrap();
        let central = sketch.corners.iter().find(|corner| corner.edges == [2, 3]).unwrap();
        let next = sketch.corners.iter().find(|corner| corner.edges == [3, 4]).unwrap();
        assert_eq!((previous.size, central.size, next.size), (12.0, 8.0, 12.0));

        let previous_path = corner_path(sketch, previous).unwrap();
        let central_path = corner_path(sketch, central).unwrap();
        let next_path = corner_path(sketch, next).unwrap();
        let previous_end = previous_path.subpaths[0].knots.last().unwrap();
        let central_start = central_path.subpaths[0].knots.first().unwrap();
        let central_end = central_path.subpaths[0].knots.last().unwrap();
        let next_start = next_path.subpaths[0].knots.first().unwrap();
        assert!((previous_end.anchor.x - central_start.anchor.x).hypot(previous_end.anchor.y - central_start.anchor.y) < 1e-6);
        assert!((central_end.anchor.x - next_start.anchor.x).hypot(central_end.anchor.y - next_start.anchor.y) < 1e-6);
        assert!((central_start.anchor.x - before_knots[0].anchor.x).hypot(central_start.anchor.y - before_knots[0].anchor.y) > 1e-3);
        assert!((central_end.anchor.x - before_knots.last().unwrap().anchor.x).hypot(central_end.anchor.y - before_knots.last().unwrap().anchor.y) > 1e-3);

        let tangent_pair_is_smooth = |incoming: &Knot, outgoing: &Knot| {
            let a = [incoming.anchor.x - incoming.in_ctrl.x, incoming.anchor.y - incoming.in_ctrl.y];
            let b = [outgoing.out_ctrl.x - outgoing.anchor.x, outgoing.out_ctrl.y - outgoing.anchor.y];
            let scale = a[0].hypot(a[1]) * b[0].hypot(b[1]);
            dot(a, b) > 0.0 && (a[0] * b[1] - a[1] * b[0]).abs() < scale * 1e-6
        };
        assert!(tangent_pair_is_smooth(previous_end, central_start));
        assert!(tangent_pair_is_smooth(central_end, next_start));

        let cubic_start_radius = |path: &Path| {
            let knots = &path.subpaths[0].knots;
            let p = knots[0].anchor;
            let a = knots[0].out_ctrl;
            let b = knots[1].in_ctrl;
            let derivative = [3.0 * (a.x - p.x), 3.0 * (a.y - p.y)];
            let second = [6.0 * (p.x - 2.0 * a.x + b.x), 6.0 * (p.y - 2.0 * a.y + b.y)];
            derivative[0].hypot(derivative[1]).powi(3) / (derivative[0] * second[1] - derivative[1] * second[0]).abs()
        };
        assert!((cubic_start_radius(&central_path) - central.size).abs() < 0.1);
        assert!((cubic_start_radius(&previous_path) - previous.size).abs() < 0.1);
        assert!((cubic_start_radius(&next_path) - next.size).abs() < 0.1);
        assert!(path(sketch).is_ok(), "the treated selection boundary must be non-crossing");
        assert!(outline(sketch).is_ok());
    }

    #[test]
    fn maximum_chamfer_junctions_round_tangentially_without_changing_the_chamfer_recipe() {
        for (chamfer_edges, fillet_edges, bevel_first) in [([2, 3], [3, 4], true), ([3, 4], [2, 3], false)] {
            let mut s = crate::session();
            s.execute("file.new", json!({"width":240,"height":220})).unwrap();
            s.execute("sketch.create", json!({"sketch":"step","points":[[20,20],[220,20],[220,100],[200,100],[200,200],[20,200]]})).unwrap();
            s.execute("sketch.corner", json!({"sketch":"step","firstEdge":chamfer_edges[0],"secondEdge":chamfer_edges[1],"kind":"chamfer","size":20})).unwrap();
            let before = s.active().unwrap().doc.clone();
            let requested = json!({"sketch":"step","firstEdge":fillet_edges[0],"secondEdge":fillet_edges[1],"kind":"fillet","size":13});
            s.execute("sketch.corner", requested.clone()).unwrap();
            let sketch = &s.active().unwrap().doc.sketches[0];
            let chamfer = sketch.corners.iter().find(|corner| corner.edges == chamfer_edges).unwrap();
            assert_eq!(chamfer, &before.sketches[0].corners[0]);
            let fillet = sketch.corners.iter().find(|corner| corner.edges == fillet_edges).unwrap();
            let bevel = corner_path(sketch, chamfer).unwrap();
            let rounded = corner_path(sketch, fillet).unwrap();
            let bevel = &bevel.subpaths[0].knots;
            let rounded = &rounded.subpaths[0].knots;
            let contact = if bevel_first { rounded.first().unwrap() } else { rounded.last().unwrap() };
            let straight = if bevel_first { bevel.last().unwrap() } else { bevel.first().unwrap() };
            assert!((contact.anchor.x - straight.anchor.x).hypot(contact.anchor.y - straight.anchor.y) < 1e-6);
            let tangent = if bevel_first {
                [contact.out_ctrl.x - contact.anchor.x, contact.out_ctrl.y - contact.anchor.y]
            } else {
                [contact.anchor.x - contact.in_ctrl.x, contact.anchor.y - contact.in_ctrl.y]
            };
            let direction = [bevel[1].anchor.x - bevel[0].anchor.x, bevel[1].anchor.y - bevel[0].anchor.y];
            let scale = tangent[0].hypot(tangent[1]) * direction[0].hypot(direction[1]);
            assert!(scale > 0.0 && dot(tangent, direction) > 0.0 && cross([0.0, 0.0], tangent, direction).abs() < scale * 1e-6);
            assert!(path(sketch).is_ok() && outline(sketch).is_ok());
            let mut oversize = requested;
            oversize["size"] = json!(1000);
            let fitted = fitted_corner_size(sketch, &oversize).unwrap();
            assert!(fitted > fillet.size && fitted < 1000.0, "the round grows up to the remaining bevel, not past it");
            let committed = s.active().unwrap().doc.clone();
            assert!(s.execute("sketch.corner", oversize).is_err());
            assert_eq!(s.active().unwrap().doc, committed, "an oversized round is atomic");
            assert!(s.undo());
            assert_eq!(s.active().unwrap().doc.sketches, before.sketches);
            assert!(s.redo());
            assert_eq!(s.active().unwrap().doc.sketches, committed.sketches);
        }
    }

    #[test]
    fn both_chamfer_endpoints_round_without_replacing_the_chamfer_and_survive_replay() {
        for edges in [[1, 2], [2, 1]] {
            for order in [[1, 2], [2, 1]] {
                let mut s = crate::session();
                s.execute("file.new", json!({"width":360,"height":540,"background":"white"})).unwrap();
                s.execute("sketch.create", json!({"sketch":"ends","points":[[20,20],[320,20],[320,500],[20,500]]})).unwrap();
                s.execute("sketch.corner", json!({"sketch":"ends","firstEdge":edges[0],"secondEdge":edges[1],"kind":"chamfer","size":40})).unwrap();
                let original = s.active().unwrap().doc.sketches[0].clone();
                for endpoint in order {
                    s.execute(
                        "sketch.corner",
                        json!({"sketch":"ends","firstEdge":edges[0],"secondEdge":edges[1],"kind":"fillet","size":13,"chamferEnd":endpoint}),
                    )
                    .unwrap();
                }
                let rounded = s.active().unwrap().doc.sketches[0].clone();
                assert_eq!(rounded.points, original.points);
                assert_eq!(rounded.entities, original.entities);
                assert_eq!(rounded.corners[0].kind, CornerKind::Chamfer);
                assert_eq!(rounded.corners[0].size, original.corners[0].size);
                for endpoint in order {
                    let path = chamfer_end_path(&rounded, &rounded.corners[0], endpoint).unwrap();
                    let knots = &path.subpaths[0].knots;
                    assert!(knots.len() >= 2 && knots.first().unwrap().anchor != knots.last().unwrap().anchor);
                }
                let replacement = corner_path(&rounded, &rounded.corners[0]).unwrap();
                for segments in replacement.subpaths[0].segments().windows(2) {
                    let [start, _, control, end] = segments[0];
                    let [next_start, next_control, _, next_end] = segments[1];
                    assert!((end.x - next_start.x).hypot(end.y - next_start.y) < 1e-6);
                    let incoming = unit([end.x - control.x, end.y - control.y]).or_else(|| unit([end.x - start.x, end.y - start.y])).unwrap();
                    let outgoing = unit([next_control.x - next_start.x, next_control.y - next_start.y])
                        .or_else(|| unit([next_end.x - next_start.x, next_end.y - next_start.y]))
                        .unwrap();
                    let scale = incoming[0].hypot(incoming[1]) * outgoing[0].hypot(outgoing[1]);
                    assert!(
                        scale > 0.0 && dot(incoming, outgoing) > 0.0 && cross([0.0, 0.0], incoming, outgoing).abs() < scale * 1e-6,
                        "both rounds must join the bevel without a gap or kink"
                    );
                }
                let too_large = json!({"sketch":"ends","firstEdge":edges[0],"secondEdge":edges[1],"kind":"fillet","size":1000,"chamferEnd":order[1]});
                assert!(fitted_corner_size(&rounded, &too_large).unwrap() > 13.0);
                assert!(s.execute("sketch.corner", too_large).is_err());
                assert_eq!(s.active().unwrap().doc.sketches[0], rounded);
                assert!(s.undo() && s.redo());
                assert_eq!(s.active().unwrap().doc.sketches[0], rounded);
                let step = s.active().unwrap().action_timeline.steps().last().unwrap().id;
                let bytes = photocraft_format::save_to_bytes(&s.active().unwrap().save_snapshot(), &Default::default()).unwrap();
                let restored = photocraft_format::load_from_bytes(&bytes).unwrap();
                let mut reopened = Session::new();
                reopened.add_document(restored, None);
                assert_eq!(reopened.active().unwrap().doc.sketches[0], rounded);
                for enabled in [false, true] {
                    let reply = reopened.execute("actionTimeline.setEnabled", json!({"step":step,"enabled":enabled})).unwrap();
                    assert_eq!(reply["replay"]["complete"], true, "{reply}");
                }
                assert_eq!(reopened.active().unwrap().doc.sketches[0], rounded);
                reopened.execute("sketch.removeCorner", json!({"sketch":"ends","vertex":2,"chamferEnd":order[1],"reconnect":true})).unwrap();
                let corner = &reopened.active().unwrap().doc.sketches[0].corners[0];
                let restored = corner.edges.iter().position(|edge| *edge == order[1]).unwrap();
                assert_eq!(corner.end_radii[restored], 0.0);
                assert!(corner.end_radii[1 - restored] > 0.0);
            }
        }
    }

    #[test]
    fn a_maximum_chamfer_rounds_its_supported_end_and_consumed_end_in_either_order() {
        for parent in [[2, 3], [3, 4]] {
            for supported_first in [true, false] {
                let mut s = crate::session();
                s.execute("file.new", json!({"width":400,"height":600})).unwrap();
                s.execute("sketch.create", json!({"sketch":"step","points":[[48,65],[362,65],[362,242],[329,242],[329,557],[48,557]]})).unwrap();
                s.execute("sketch.corner", json!({"sketch":"step","firstEdge":parent[0],"secondEdge":parent[1],"kind":"chamfer","size":33})).unwrap();
                let endpoint = if parent[0] == 2 { 2 } else { 4 };
                let neighbour = if parent[0] == 2 { [3, 4] } else { [2, 3] };
                let supported = json!({"sketch":"step","firstEdge":parent[0],"secondEdge":parent[1],"kind":"fillet","size":13,"chamferEnd":endpoint});
                let consumed = json!({"sketch":"step","firstEdge":neighbour[0],"secondEdge":neighbour[1],"kind":"fillet","size":13});
                for params in if supported_first { [supported, consumed] } else { [consumed, supported] } {
                    s.execute("sketch.corner", params).unwrap();
                }
                let sketch = &s.active().unwrap().doc.sketches[0];
                assert_eq!(sketch.corners[0].kind, CornerKind::Chamfer);
                assert!(chamfer_end_path(sketch, &sketch.corners[0], endpoint).is_ok());
                assert!(path(sketch).is_ok());
            }
        }
    }

    #[test]
    fn blended_corner_replay_undo_and_native_reopen_keep_pixel_dependents() {
        for kind in ["fillet", "chamfer"] {
            let mut s = crate::session();
            s.execute("file.new", json!({"width":140,"height":140,"background":"white"})).unwrap();
            s.execute("sketch.create", json!({"sketch":"step","points":[[0,0],[120,0],[120,120],[100,120],[100,110],[110,110],[110,100],[0,100]]})).unwrap();
            s.execute("sketch.corner", json!({"sketch":"step","firstEdge":4,"secondEdge":5,"kind":kind,"size":8})).unwrap();
            let first = s.active().unwrap().action_timeline.steps().last().unwrap().id;
            s.execute("sketch.corner", json!({"sketch":"step","firstEdge":5,"secondEdge":6,"kind":"fillet","size":12})).unwrap();
            let second = s.active().unwrap().action_timeline.steps().last().unwrap().id;
            s.execute("sketch.finish", json!({"sketch":"step"})).unwrap();
            s.execute("image.adjustments.invert", json!({})).unwrap();
            let before = s.active().unwrap().doc.clone();
            let reply = s
                .execute("actionTimeline.setParams", json!({"step":first,"params":{"sketch":"step","firstEdge":4,"secondEdge":5,"kind":kind,"size":9}}))
                .unwrap();
            assert_eq!(reply["replay"]["complete"], true, "{reply}");
            let changed = s.active().unwrap().doc.clone();
            assert_ne!(changed.layers, before.layers, "the dependent pixel action follows the evaluated blend");
            assert!(s.undo());
            assert_eq!(s.active().unwrap().doc.layers, before.layers);
            assert!(s.redo());
            assert_eq!(s.active().unwrap().doc.layers, changed.layers);
            let bytes = photocraft_format::save_to_bytes(&s.active().unwrap().save_snapshot(), &Default::default()).unwrap();
            let restored = photocraft_format::load_from_bytes(&bytes).unwrap();
            let mut reopened = Session::new();
            reopened.add_document(restored, None);
            assert!(path(find(&reopened.active().unwrap().doc, "step").unwrap()).is_ok());
            let reply = reopened.execute("actionTimeline.setEnabled", json!({"step":second,"enabled":false})).unwrap();
            assert_eq!(reply["replay"]["complete"], true, "{reply}");
            let reply = reopened.execute("actionTimeline.setEnabled", json!({"step":second,"enabled":true})).unwrap();
            assert_eq!(reply["replay"]["complete"], true, "{reply}");
            assert!(path(find(&reopened.active().unwrap().doc, "step").unwrap()).is_ok());
            assert_eq!(reopened.active().unwrap().doc.layers, changed.layers);
        }
    }
}
