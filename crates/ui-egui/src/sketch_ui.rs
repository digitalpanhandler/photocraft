//! A canvas-first sketch workspace. Drawing is committed through sketch commands; the older
//! hosted parameter editors remain available for recorded timeline values.

use craft::behavior::DocKey;
use craft::behavior::geometry::{Directions, lock_direction};
use craft::behavior::kurbo::{BezPath, CubicBez, ParamCurve as _, Point, Shape as _};
use craft::font_manager::picker::FontPicker;
use craft::ui::canvas::{ToolAccess, ToolContext};
use craft::ui::contract::{Bind, Entry, MemoProps, Props as _, Show as _, Trigger};
use craft::ui::dialog::{DialogId, StackDialog};
use craft::ui::menu::Menu;
use craft::ui::patterns::form_dialogs::{FieldValue, HostedParamDialog, Param};
use craft::ui::pickers::Select;
use craft::ui::primitives::{Draw, Glyph, IconSpec, PaintShape, StrokeColor, StrokeWidth};
use craft::ui::runtime::env::{Env, Label};
use craft::ui::runtime::focus::{self, FocusTarget};
use craft::ui::style::DataColor;
use craft::ui::style::UiTokens;
use craft::ui::text::{NumberField, TextField};
use photocraft_doc::sketch::{Sketch, SketchText};
use serde_json::{Value, json};

use crate::PhotocraftApp;

mod text_editor;
pub(crate) use text_editor::history as text_history;
pub(crate) use text_editor::history_enabled as text_history_enabled;
pub(crate) use text_editor::show as canvas_text;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum SketchTool {
    #[default]
    Line,
    Rectangle,
    Circle,
    Arc,
    Move,
    Trim,
    Fillet,
    Chamfer,
    Text,
}

#[derive(MemoProps)]
struct SketchGlyph(#[memo_props(hash = "a field-less enum: its derived Hash is its variant")] SketchTool);

impl Glyph for SketchGlyph {
    fn paint(&self, painter: &egui::Painter, tokens: &UiTokens, rect: egui::Rect, color: egui::Color32, _mirrored: bool) {
        let at = |x: f32, y: f32| egui::pos2(rect.left() + x * rect.width(), rect.top() + y * rect.height());
        let stroke = egui::Stroke::new(tokens.stroke.thin.max(1.0), color);
        match self.0 {
            SketchTool::Line => {
                painter.line_segment([at(0.15, 0.85), at(0.85, 0.15)], stroke);
            }
            SketchTool::Rectangle => {
                painter.rect_stroke(egui::Rect::from_two_pos(at(0.18, 0.18), at(0.82, 0.82)), 0.0, stroke, egui::StrokeKind::Middle);
            }
            SketchTool::Circle => {
                painter.circle_stroke(rect.center(), rect.width() * 0.34, stroke);
            }
            SketchTool::Arc => {
                let points = (0..=10)
                    .map(|i| {
                        let angle = std::f32::consts::PI * (0.15 + 0.7 * i as f32 / 10.0);
                        at(0.5 + angle.cos() * 0.35, 0.58 + angle.sin() * 0.35)
                    })
                    .collect();
                painter.add(egui::Shape::line(points, stroke));
            }
            SketchTool::Move => {
                painter.line_segment([at(0.18, 0.5), at(0.82, 0.5)], stroke);
                painter.line_segment([at(0.5, 0.18), at(0.5, 0.82)], stroke);
                for (tip, a, b) in [
                    (at(0.82, 0.5), at(0.65, 0.33), at(0.65, 0.67)),
                    (at(0.18, 0.5), at(0.35, 0.33), at(0.35, 0.67)),
                    (at(0.5, 0.18), at(0.33, 0.35), at(0.67, 0.35)),
                    (at(0.5, 0.82), at(0.33, 0.65), at(0.67, 0.65)),
                ] {
                    painter.line_segment([tip, a], stroke);
                    painter.line_segment([tip, b], stroke);
                }
            }
            SketchTool::Trim => {
                painter.circle_stroke(at(0.24, 0.72), rect.width() * 0.12, stroke);
                painter.circle_stroke(at(0.24, 0.28), rect.width() * 0.12, stroke);
                painter.line_segment([at(0.33, 0.64), at(0.84, 0.17)], stroke);
                painter.line_segment([at(0.33, 0.36), at(0.84, 0.83)], stroke);
            }
            SketchTool::Fillet => {
                painter.line_segment([at(0.18, 0.2), at(0.18, 0.48)], stroke);
                painter.line_segment([at(0.52, 0.82), at(0.82, 0.82)], stroke);
                let points = (0..=8)
                    .map(|i| {
                        let t = i as f32 / 8.0;
                        let angle = std::f32::consts::PI - t * std::f32::consts::FRAC_PI_2;
                        at(0.52 + angle.cos() * 0.34, 0.48 + angle.sin() * 0.34)
                    })
                    .collect();
                painter.add(egui::Shape::line(points, stroke));
            }
            SketchTool::Chamfer => {
                painter.line_segment([at(0.18, 0.18), at(0.18, 0.56)], stroke);
                painter.line_segment([at(0.18, 0.56), at(0.58, 0.82)], stroke);
                painter.line_segment([at(0.58, 0.82), at(0.82, 0.82)], stroke);
            }
            SketchTool::Text => {
                painter.line_segment([at(0.2, 0.2), at(0.8, 0.2)], stroke);
                painter.line_segment([at(0.5, 0.2), at(0.5, 0.82)], stroke);
                painter.line_segment([at(0.35, 0.82), at(0.65, 0.82)], stroke);
            }
        }
    }
}

static SKETCH_GLYPHS: [SketchGlyph; 9] = [
    SketchGlyph(SketchTool::Line),
    SketchGlyph(SketchTool::Rectangle),
    SketchGlyph(SketchTool::Circle),
    SketchGlyph(SketchTool::Arc),
    SketchGlyph(SketchTool::Move),
    SketchGlyph(SketchTool::Trim),
    SketchGlyph(SketchTool::Fillet),
    SketchGlyph(SketchTool::Chamfer),
    SketchGlyph(SketchTool::Text),
];

pub(crate) fn action_icon(command: &str, params: &Value) -> Option<IconSpec<'static>> {
    let tool = match command {
        "sketch.create" | "sketch.rectangle" | "sketch.finish" | "sketch.selection" => SketchTool::Rectangle,
        "sketch.line" => SketchTool::Line,
        "sketch.circle" => SketchTool::Circle,
        "sketch.arc" => SketchTool::Arc,
        "sketch.text" => SketchTool::Text,
        "sketch.deleteText" => SketchTool::Trim,
        "sketch.trim" | "sketch.deleteEntity" => SketchTool::Trim,
        "sketch.removeCorner" if params["reconnect"] == true => SketchTool::Line,
        "sketch.removeCorner" => SketchTool::Trim,
        "sketch.corner" if params["kind"] == "chamfer" => SketchTool::Chamfer,
        "sketch.corner" => SketchTool::Fillet,
        "sketch.moveEntity" | "sketch.movePoint" | "sketch.moveVertex" | "actionTimeline.moveSketch" => SketchTool::Move,
        _ => return None,
    };
    Some(IconSpec::glyph(&SKETCH_GLYPHS[tool as usize]))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum SketchVariant {
    #[default]
    TwoPoint,
    Center,
    Diameter,
    ThreePoint,
    WholeSketch,
}

fn snap_grid_point(app: &PhotocraftApp, at: [f64; 2], enabled: bool) -> [f64; 2] {
    if !enabled || !app.ui.extras.grid {
        return at;
    }
    let Some(state) = app.session.active() else { return at };
    let prefs = app.session.prefs();
    let grid = &prefs.guides_grid_and_slices;
    let ppi = prefs.units_and_rulers.point_size.per_inch();
    let size = [state.doc.size.width as f64, state.doc.size.height as f64];
    let spacing = crate::rulers::grid_major_px(grid, state.doc.resolution_dpi.max(1.0) as f64, size, ppi).map(|step| step / grid.subdivisions.max(1) as f64);
    [
        if spacing[0] > 0.0 { (at[0] / spacing[0]).round() * spacing[0] } else { at[0] },
        if spacing[1] > 0.0 { (at[1] / spacing[1]).round() * spacing[1] } else { at[1] },
    ]
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SketchUi {
    pub(crate) workspace: Option<Workspace>,
    pub(crate) selected: Option<(u64, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SketchTextDraft {
    id: Option<u64>,
    step: Option<u64>,
    content: String,
    font: String,
    style: String,
    size: f64,
    origin: [f64; 2],
    source: Option<Value>,
    focus: bool,
    error: Option<String>,
    inline: bool,
    canvas_focus: bool,
    selection: craft::text::ui::editor::TextSelection,
    click: Option<[f64; 2]>,
    preview: Option<std::sync::Arc<SketchText>>,
    undo: Vec<(String, craft::text::ui::editor::TextSelection)>,
    redo: Vec<(String, craft::text::ui::editor::TextSelection)>,
}

impl Default for SketchTextDraft {
    fn default() -> Self {
        Self {
            id: None,
            step: None,
            content: String::new(),
            font: photocraft_text::fonts::DEFAULT_FAMILY.into(),
            style: "Regular".into(),
            size: 48.0,
            origin: [0.0, 48.0],
            source: None,
            focus: false,
            error: None,
            inline: false,
            canvas_focus: false,
            selection: Default::default(),
            click: None,
            preview: None,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }
}

impl SketchTextDraft {
    fn reset(&mut self, focus: bool) {
        *self = Self {
            font: std::mem::take(&mut self.font),
            style: std::mem::take(&mut self.style),
            size: self.size,
            origin: self.origin,
            focus,
            ..Default::default()
        };
    }

    fn params(&self, sketch: &str) -> Value {
        let mut params = json!({
            "sketch": sketch, "text": self.content, "font": self.font, "fontStyle": self.style,
            "size": self.size, "x": self.origin[0], "y": self.origin[1]
        });
        if let Some(id) = self.id {
            params["textId"] = json!(id);
        }
        params
    }

    fn retained(text: &SketchText, sketch: &str, step: Option<u64>) -> Self {
        let mut draft = Self {
            id: Some(text.id),
            step,
            content: text.text.clone(),
            font: text.font.clone(),
            style: text.style.clone(),
            size: text.size,
            origin: text.origin,
            source: None,
            focus: true,
            error: None,
            preview: Some(std::sync::Arc::new(text.clone())),
            ..Default::default()
        };
        draft.source = Some(draft.params(sketch));
        draft
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Workspace {
    pub(crate) document: u64,
    pub(crate) sketch: String,
    pub(crate) tool: SketchTool,
    pub(crate) variant: SketchVariant,
    pub(crate) points: Vec<[f64; 2]>,
    pub(crate) picked_entities: Vec<u64>,
    pub(crate) picked_point: Option<u64>,
    pub(crate) dragged_entity: Option<u64>,
    pub(crate) drag_start: Option<[f64; 2]>,
    pub(crate) hover: Option<[f64; 2]>,
    pub(crate) hovered_entity: Option<u64>,
    pub(crate) chain_start: Option<[f64; 2]>,
    pub(crate) corner_size: f64,
    pub(crate) chamfer_end: Option<u64>,
    pub(crate) corner_step: Option<u64>,
    pub(crate) corner_drag_start: Option<f64>,
    pub(crate) corner_error: Option<String>,
    pub(crate) corner_limited: bool,
    pub(crate) snap_grid: bool,
    pub(crate) text: SketchTextDraft,
    pub(crate) move_offset: [f64; 2],
}

pub(crate) fn view_key(app: &PhotocraftApp) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut key = std::collections::hash_map::DefaultHasher::new();
    if let Some(w) = &app.ui.sketch.workspace {
        (w.document, &w.sketch, w.tool, w.variant, &w.picked_entities, w.picked_point, w.dragged_entity, w.corner_step, w.snap_grid).hash(&mut key);
        w.points.len().hash(&mut key);
        for at in &w.points {
            at.map(f64::to_bits).hash(&mut key);
        }
        (w.hover.map(|at| at.map(f64::to_bits)), w.drag_start.map(|at| at.map(f64::to_bits)), w.chain_start.map(|at| at.map(f64::to_bits))).hash(&mut key);
        (w.corner_size.to_bits(), w.hovered_entity, &w.corner_error, w.corner_limited).hash(&mut key);
        w.chamfer_end.hash(&mut key);
        w.move_offset.map(f64::to_bits).hash(&mut key);
        w.text.id.hash(&mut key);
        w.text.origin.map(f64::to_bits).hash(&mut key);
        (&w.text.content, &w.text.font, &w.text.style, w.text.size.to_bits(), w.text.inline).hash(&mut key);
    }
    key.finish()
}

pub(crate) fn feed(app: &PhotocraftApp) {
    if armed(app)
        && let Some(idx) = app.session.active_index()
    {
        let host = crate::canvas::document_display::CanvasHost::primary(app, idx);
        // Cached canvas passes do not renew the tool's modal input permission.
        craft::ui::runtime::sampler::pass_tool_gesture(app.ctx(), host.canvas_id(), craft::ui::runtime::sampler::CanvasGesture::PRIMARY);
    }
}
pub(crate) fn options_bar(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    if app.ui.sketch.workspace.as_ref().is_some_and(|workspace| app.session.active().is_none_or(|state| state.doc.id.0 != workspace.document)) {
        app.ui.sketch.workspace = None;
    }
    let mut command = None;
    let mut tool_chosen = false;
    let was_inline = app.ui.sketch.workspace.as_ref().is_some_and(|workspace| workspace.text.inline);
    ui.scope(|ui| {
        let tokens = Env::of(ui).tokens.clone();
        ui.spacing_mut().interact_size.y = tokens.size.icon.md * 1.5 + tokens.space.pad.control * 2.0;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = Env::of(ui).tokens.space.gap.section;
            if let Some(workspace) = app.ui.sketch.workspace.as_mut() {
                let name = app
                    .session
                    .active()
                    .and_then(|state| state.doc.sketches.iter().find(|sketch| sketch.id == workspace.sketch))
                    .map_or(workspace.sketch.as_str(), Sketch::display_name);
                ui.strong(name);
                tool_chosen |= tool_group(ui, workspace, [SketchTool::Line, SketchTool::Rectangle, SketchTool::Circle, SketchTool::Arc, SketchTool::Text]);
                ui.separator();
                tool_chosen |= tool_group(ui, workspace, [SketchTool::Move, SketchTool::Trim, SketchTool::Fillet, SketchTool::Chamfer]);
                ui.separator();
                if ui.button(tl!("Finish Sketch")).clicked() {
                    command = Some("sketch.finish");
                }
                if ui.button(tl!("Exit Sketch")).clicked() {
                    command = Some("__exitSketch");
                }
            }
        });
        if tool_chosen {
            let chosen = app.ui.sketch.workspace.as_ref().map(|workspace| workspace.tool);
            if was_inline && !text_editor::commit(app) {
                if let Some(workspace) = app.ui.sketch.workspace.as_mut() {
                    workspace.tool = SketchTool::Text;
                }
                return;
            }
            if let Some(workspace) = app.ui.sketch.workspace.as_mut()
                && let Some(chosen) = chosen
            {
                workspace.tool = chosen;
            }
            resume_editing(app);
        }
    });
    if let Some(command) = command {
        if app.dialog_open() || photocraft_engine::action_timeline::canvas_editing(&app.session) {
            crate::notices::error(app, tl!("Finish the current editor before opening a sketch.").to_owned());
            return;
        }
        match command {
            "sketch.create" => start_new(app),
            "sketch.finish" => {
                if was_inline && !text_editor::commit(app) {
                    return;
                }
                let Some(workspace) = app.ui.sketch.workspace.clone() else { return };
                if let Some(error) = workspace.corner_error {
                    crate::notices::error(app, error);
                    return;
                }
                match app.run("sketch.finish", json!({"sketch":workspace.sketch})) {
                    Ok(_) => app.ui.sketch.workspace = None,
                    Err(error) => crate::notices::error(app, error.to_string()),
                }
            }
            "__exitSketch" => app.ui.sketch.workspace = None,
            _ => {}
        }
    }
}

fn tool_group<const N: usize>(ui: &mut egui::Ui, workspace: &mut Workspace, tools: [SketchTool; N]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let tokens = Env::of(ui).tokens.clone();
        ui.spacing_mut().item_spacing.x = tokens.space.gap.row;
        for tool in tools {
            let label = sketch_tool_label(tool);
            let variants = sketch_variants(tool);
            let env = Env::of(ui);
            let side = env.tokens.size.icon.md * 1.5;
            let width = side + env.tokens.space.pad.regular * 3.0;
            let shown = ui.add_sized([width, side + env.tokens.space.pad.control * 2.0], egui::Button::new("").selected(workspace.tool == tool));
            shown.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, workspace.tool == tool, label));
            let rect = egui::Rect::from_center_size(shown.rect.center(), egui::Vec2::splat(side));
            let color = ui.style().interact(&shown).text_color();
            SKETCH_GLYPHS[tool as usize].paint(ui.painter(), &env.tokens, rect, color, false);
            if !variants.is_empty() {
                let at = shown.rect.right_bottom() - egui::vec2(5.0, 5.0);
                ui.painter().add(egui::Shape::convex_polygon(
                    vec![at - egui::vec2(4.0, 2.0), at + egui::vec2(0.0, -2.0), at - egui::vec2(2.0, 0.0)],
                    color,
                    egui::Stroke::NONE,
                ));
            }
            let shown = shown.on_hover_text(label);
            let mut selected = shown.clicked().then_some((tool, default_variant(tool)));
            if !variants.is_empty() {
                let entries = variants.into_iter().map(|(value, label)| Entry::new((tool, value), label)).collect::<Vec<_>>();
                if let Some(picked) = Menu::new(label.to_owned()).opened_by(&shown, Trigger::Click).pick(ui, &entries).picked {
                    selected = Some(picked);
                }
            }
            if let Some((tool, variant)) = selected {
                changed = true;
                workspace.tool = tool;
                workspace.variant = variant;
                workspace.points.clear();
                workspace.picked_entities.clear();
                workspace.chamfer_end = None;
                workspace.picked_point = None;
                workspace.dragged_entity = None;
                workspace.drag_start = None;
                workspace.hovered_entity = None;
                workspace.corner_step = None;
                workspace.corner_drag_start = None;
                workspace.corner_error = None;
                workspace.corner_limited = false;
                workspace.text.focus = false;
            }
        }
    });
    changed
}

pub(crate) fn properties(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    if app.ui.sketch.workspace.is_none() {
        return;
    }
    let canvas =
        crate::canvas::active_view(app).map(|view| view.rect).unwrap_or_else(|| egui::Rect::from_min_size(egui::pos2(24.0, 80.0), egui::vec2(220.0, 180.0)));
    let at = egui::pos2((canvas.right() - 232.0).max(canvas.left() + 8.0), canvas.top() + 12.0);
    let mut changed_corner = false;
    let mut move_sketch = false;
    let mut corner_action = None;
    let mut delete_entity = None;
    let text_mode = app.ui.sketch.workspace.as_ref().is_some_and(|workspace| workspace.tool == SketchTool::Text);
    egui::Window::new(tl!("Sketch Properties"))
        .id(egui::Id::unique("sketch-canvas-properties"))
        .constrain_to(canvas)
        .collapsible(false)
        .resizable(false)
        .vscroll(text_mode)
        .max_height(if text_mode { (canvas.height() - ui.spacing().interact_size.y * 2.0).max(ui.spacing().interact_size.y) } else { f32::INFINITY })
        .default_width(220.0)
        .default_pos(at)
        .show(ui.ctx(), |ui| {
            ui.set_width(220.0);
            let grid_shown = app.ui.extras.grid;
            let Some(workspace) = app.ui.sketch.workspace.as_mut() else { return };
            ui.label(crate::i18n::fmt(tl!("Tool: {tool}"), &[("tool", sketch_tool_label(workspace.tool))]));
            let variants = sketch_variants(workspace.tool);
            if !variants.is_empty() {
                let entries = variants.into_iter().map(|(value, label)| Entry::new(value, label)).collect::<Vec<_>>();
                let previous = workspace.variant;
                let label = if workspace.tool == SketchTool::Move { tl!("Move") } else { tl!("Construction") };
                Select::new(label, Bind::bound(&mut workspace.variant), &entries).show(ui);
                if previous != workspace.variant {
                    workspace.points.clear();
                    workspace.chain_start = None;
                }
                if workspace.tool == SketchTool::Move && workspace.variant == SketchVariant::WholeSketch {
                    ui.label(tl!("Drag inside the blue profile or on an edge to move the entire sketch. Later actions are recomputed."));
                    for (axis, label) in [tl!("Horizontal offset"), tl!("Vertical offset")].into_iter().enumerate() {
                        ui.label(label);
                        let shown = NumberField::new(label, Bind::given(Some(workspace.move_offset[axis])))
                            .id_salt(("sketch-move", axis))
                            .range(-1_000_000.0..=1_000_000.0)
                            .unit("px")
                            .show(ui);
                        if let Some(value) = shown.value().copied().flatten() {
                            workspace.move_offset[axis] = value;
                        }
                    }
                    if let Some(sketch) = app.session.active().and_then(|state| state.doc.sketches.iter().find(|sketch| sketch.id == workspace.sketch))
                        && let Err(error) = photocraft_engine::sketch::translated(sketch, move_delta(workspace))
                    {
                        ui.colored_label(ui.visuals().error_fg_color, format!("{}: {error}", tl!("Move unavailable")));
                    }
                    move_sketch = ui.button(tl!("Move Sketch")).clicked();
                }
            }
            if matches!(workspace.tool, SketchTool::Fillet | SketchTool::Chamfer) {
                changed_corner = corner_size_field(ui, workspace, true);
                ui.label(if workspace.corner_limited {
                    tl!("At the available boundary. Pick another pair to continue.")
                } else if workspace.picked_entities.len() == 2 {
                    tl!("Changes are applied automatically. Pick another pair to continue.")
                } else if workspace.tool == SketchTool::Fillet && workspace.picked_entities.len() == 1 {
                    tl!("Pick a connected edge or an adjacent fillet/chamfer to blend into.")
                } else {
                    tl!("Pick two connected edges, or a treated corner to edit it.")
                });
                if let Some(error) = &workspace.corner_error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                if workspace.picked_entities.len() == 2 {
                    if ui.button(tl!("Restore Sharp Corner")).clicked() {
                        corner_action = Some(true);
                    }
                    if workspace.chamfer_end.is_none() && ui.button(tl!("Delete Corner Curve")).clicked() {
                        corner_action = Some(false);
                    }
                }
            }
            if workspace.tool == SketchTool::Trim {
                ui.label(tl!("Click the purple section to remove it. Lines without intersections are removed whole."));
                ui.label(tl!(
                    "Removing an adjoining line also removes its treatment. Click a fillet/chamfer to remove its curve. Open geometry stays editable."
                ));
            }
            if matches!(workspace.tool, SketchTool::Trim | SketchTool::Move)
                && !(workspace.tool == SketchTool::Move && workspace.variant == SketchVariant::WholeSketch)
                && let Some(entity) = workspace.picked_entities.first().filter(|_| workspace.picked_entities.len() == 1).or(workspace.hovered_entity.as_ref())
                && ui.button(tl!("Delete Highlighted Curve")).clicked()
            {
                delete_entity = Some(*entity);
            }
            if workspace.tool == SketchTool::Move {
                ui.label(tl!("Hold Shift for horizontal/vertical movement. Drag endpoints together to join."));
            } else if workspace.tool == SketchTool::Line {
                ui.label(tl!("Hold Shift to draw horizontally or vertically."));
            }
            if let Some(sketch) = app.session.active().and_then(|state| state.doc.sketches.iter().find(|sketch| sketch.id == workspace.sketch))
                && let Err(error) = photocraft_engine::sketch::outline(sketch)
            {
                ui.colored_label(ui.visuals().error_fg_color, format!("{}: {error}", tl!("Profile unavailable")));
            }
            ui.add_enabled(grid_shown, egui::Checkbox::new(&mut workspace.snap_grid, tl!("Snap to Grid")));
            if workspace.tool != SketchTool::Text && ui.button(tl!("End Chain")).clicked() {
                workspace.points.clear();
                workspace.chain_start = None;
            }
            if workspace.tool == SketchTool::Text {
                text_properties(app, ui);
            }
        });
    if changed_corner {
        sync_corner(app);
    }
    if move_sketch && let Some(delta) = app.ui.sketch.workspace.as_ref().map(|workspace| workspace.move_offset) {
        move_entire_sketch(app, delta);
    }
    if let Some(reconnect) = corner_action {
        remove_picked_corner(app, reconnect);
    }
    if let Some(entity) = delete_entity
        && let Some(sketch) = app.ui.sketch.workspace.as_ref().map(|workspace| workspace.sketch.clone())
        && app.run("sketch.deleteEntity", json!({"sketch":sketch,"entity":entity})).is_ok()
        && let Some(workspace) = app.ui.sketch.workspace.as_mut()
    {
        workspace.picked_entities.clear();
        workspace.hovered_entity = None;
        workspace.chamfer_end = None;
    }
    corner_controls(app, ui);
}

fn text_properties(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    refresh_text_draft(app);
    let mut fonts = crate::type_tool::font_state(app);
    let mut entries = vec![Entry::new(None, tl!("New text"))];
    if let Some(workspace) = app.ui.sketch.workspace.as_ref()
        && let Some(sketch) = app.session.active().and_then(|state| state.doc.sketches.iter().find(|sketch| sketch.id == workspace.sketch))
    {
        entries.extend(sketch.texts.iter().map(|text| Entry::new(Some(text.id), text.text.replace('\n', " "))));
    }
    let mut apply = false;
    let mut delete = false;
    let mut new = false;
    let mut unparsed = false;
    let mut selection = None;
    if let Some(workspace) = app.ui.sketch.workspace.as_mut() {
        let draft = &mut workspace.text;
        let mut selected = draft.id;
        Select::new(tl!("Text object"), Bind::bound(&mut selected), &entries).show(ui);
        if selected != draft.id {
            if let Some(id) = selected {
                selection = Some(id);
            } else {
                new = true;
            }
        }
        const CONTENT: DocKey = DocKey::new("photocraft.sketch-text.content");
        ui.label(tl!("Text"));
        let shown = TextField::new(tl!("Text"), Bind::bound(&mut draft.content))
            .doc_key(CONTENT)
            .edit_target((workspace.document, workspace.sketch.clone(), draft.id, draft.source.as_ref().and_then(|source| source["text"].as_str())))
            .limit(None)
            .select_on_focus()
            .select_all(draft.focus && !ui.is_sizing_pass())
            .submits()
            .show(ui);
        if draft.focus && !ui.is_sizing_pass() {
            let _ = focus::request(ui.ctx(), FocusTarget::Doc(CONTENT));
            draft.focus = false;
        }
        apply |= shown.submitted;
        ui.label(tl!("Font"));
        let picked = {
            let source = fonts.source();
            let mut field = FontPicker::new(tl!("Font"), Bind::bound(&mut draft.font), source.catalog)
                .served(source.served)
                .scripts(source.scripts)
                .preview_text(&draft.content)
                .search_styles(true);
            if let Some(settings) = source.settings {
                field = field.settings(settings);
            }
            if let Some(filters) = source.filters {
                field = field.filters(filters);
            }
            field.show(ui)
        };
        let styles = crate::type_tool::styles_unless_scanning(&draft.font);
        if picked.picked.is_some() {
            if let Some(style) = picked.picked_style.filter(|style| styles.contains(style)) {
                draft.style = style;
            } else if !styles.contains(&draft.style)
                && let Some(style) = styles.first()
            {
                draft.style = style.clone();
            }
        }
        let entries = styles.iter().map(|style| Entry::new(style.clone(), style.clone())).collect::<Vec<_>>();
        ui.label(tl!("Font style"));
        Select::new(tl!("Font style"), Bind::bound(&mut draft.style), &entries).show(ui);
        for (index, label) in [tl!("Font size"), tl!("Baseline X"), tl!("Baseline Y")].into_iter().enumerate() {
            let value = match index {
                0 => &mut draft.size,
                1 => &mut draft.origin[0],
                _ => &mut draft.origin[1],
            };
            ui.label(label);
            let range = if index == 0 { 0.1..=10_000.0 } else { -1_000_000.0..=1_000_000.0 };
            let shown = NumberField::new(label, Bind::given(Some(*value))).id_salt(("sketch-text", index)).range(range).unit("px").show(ui);
            unparsed |= shown.unparsed;
            if let Some(next) = shown.value().copied().flatten() {
                *value = next;
            }
        }
        ui.label(tl!("Click the canvas and type. Finish with Ctrl+Enter or Done; Escape cancels."));
        if ui.button(if draft.inline { tl!("Done") } else { tl!("Edit on Canvas") }).clicked() {
            if draft.inline {
                apply = true;
            } else {
                text_editor::begin(draft, None);
            }
        }
        apply |= ui
            .add_enabled(
                !draft.content.trim().is_empty() && !unparsed,
                egui::Button::new(if draft.id.is_some() { tl!("Update Text") } else { tl!("Place Text") }),
            )
            .clicked();
        if draft.id.is_some() {
            ui.horizontal(|ui| {
                new |= ui.button(tl!("New Text")).clicked();
                delete = ui.button(tl!("Delete Text")).clicked();
            });
        }
        if let Some(error) = &draft.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
    }
    crate::type_tool::finish_font_state(app, fonts);
    if let Some(id) = selection {
        if app.ui.sketch.workspace.as_ref().is_some_and(|workspace| workspace.text.inline) && !text_editor::commit(app) {
            return;
        }
        if let Err(error) = select_text(app, id) {
            crate::notices::error(app, error);
        }
        return;
    }
    if apply && unparsed {
        let error = tl!("Enter a valid font size and baseline position before applying text.").to_owned();
        if let Some(workspace) = app.ui.sketch.workspace.as_mut() {
            workspace.text.error = Some(error.clone());
        }
        crate::notices::error(app, error);
        return;
    }
    if new {
        if app.ui.sketch.workspace.as_ref().is_some_and(|workspace| workspace.text.inline) && !text_editor::commit(app) {
            return;
        }
        if let Some(workspace) = app.ui.sketch.workspace.as_mut() {
            workspace.text.reset(true);
        }
    } else if delete {
        delete_text(app);
    } else if apply {
        text_editor::commit(app);
    }
}

fn refresh_text_draft(app: &mut PhotocraftApp) {
    let Some(workspace) = app.ui.sketch.workspace.as_ref() else { return };
    let Some(id) = workspace.text.id else { return };
    let has_step = text_step(app, &workspace.sketch, id, None).is_some();
    let has_text = app
        .session
        .active()
        .and_then(|state| state.doc.sketches.iter().find(|sketch| sketch.id == workspace.sketch))
        .is_some_and(|sketch| sketch.texts.iter().any(|text| text.id == id));
    if !has_text && !has_step {
        if let Some(workspace) = app.ui.sketch.workspace.as_mut() {
            workspace.text.id = None;
            workspace.text.step = None;
            workspace.text.source = None;
            workspace.text.error = None;
            workspace.text.focus = false;
        }
        let message = tl!("Selected sketch text was removed. Choose Place Text to create a new text object.");
        craft::ui::runtime::access::announce(app.ctx(), message, craft::ui::runtime::access::Politeness::Polite);
        return;
    }
    let mut current = match text_draft(app, id, workspace.text.step) {
        Ok(draft) => draft,
        Err(error) => {
            if workspace.text.error.as_ref() != Some(&error) {
                if let Some(workspace) = app.ui.sketch.workspace.as_mut() {
                    workspace.text.error = Some(error.clone());
                }
                crate::notices::error(app, error);
            }
            return;
        }
    };
    if current.source == workspace.text.source {
        return;
    }
    current.focus = false;
    if let Some(workspace) = app.ui.sketch.workspace.as_mut() {
        workspace.text = current;
    }
}

fn text_step<'a>(app: &'a PhotocraftApp, sketch: &str, id: u64, selected: Option<u64>) -> Option<&'a photocraft_engine::action_timeline::ActionTimelineStep> {
    let state = app.session.active()?;
    state.action_timeline.steps()[..state.action_timeline.cursor()].iter().rev().find(|step| {
        step.enabled
            && step.broken.is_none()
            && step.command.as_deref() == Some("sketch.text")
            && step.params["sketch"] == sketch
            && step.params["textId"].as_u64() == Some(id)
            && selected.is_none_or(|selected| selected == step.id)
    })
}

fn activate_text(app: &mut PhotocraftApp, draft: SketchTextDraft) -> Result<(), String> {
    let workspace = app.ui.sketch.workspace.as_mut().ok_or_else(|| tl!("Open a sketch first.").to_owned())?;
    workspace.tool = SketchTool::Text;
    workspace.points.clear();
    workspace.chain_start = None;
    workspace.picked_entities.clear();
    workspace.picked_point = None;
    workspace.chamfer_end = None;
    workspace.dragged_entity = None;
    workspace.drag_start = None;
    workspace.corner_step = None;
    workspace.corner_error = None;
    workspace.text = draft;
    app.ctx().request_repaint();
    Ok(())
}

fn recorded_text(step: &photocraft_engine::action_timeline::ActionTimelineStep) -> Result<(String, SketchTextDraft), String> {
    let sketch = step.sketch_output().ok_or_else(|| tl!("The recorded sketch text is unavailable.").to_owned())?;
    let id = step.params["textId"].as_u64().ok_or_else(|| tl!("The recorded text has no stable identifier.").to_owned())?;
    let text = sketch.texts.iter().find(|text| text.id == id).ok_or_else(|| tl!("The recorded sketch text is unavailable.").to_owned())?;
    let draft = SketchTextDraft::retained(text, &sketch.id, Some(step.id));
    Ok((sketch.id.clone(), draft))
}

fn text_draft(app: &PhotocraftApp, id: u64, selected: Option<u64>) -> Result<SketchTextDraft, String> {
    let workspace = app.ui.sketch.workspace.as_ref().ok_or_else(|| tl!("Open a sketch first.").to_owned())?;
    if let Some(step) = text_step(app, &workspace.sketch, id, selected) {
        return recorded_text(step).map(|(_, draft)| draft);
    }
    if selected.is_some() {
        return Err(tl!("The original text action is no longer available for editing.").to_owned());
    }
    let state = app.session.active().ok_or_else(|| tl!("Open a document first.").to_owned())?;
    let sketch = photocraft_engine::sketch::find(&state.doc, &workspace.sketch).map_err(|error| error.to_string())?;
    let text = sketch.texts.iter().find(|text| text.id == id).ok_or_else(|| tl!("The selected sketch text no longer exists.").to_owned())?;
    Ok(SketchTextDraft::retained(text, &sketch.id, None))
}

fn load_text(app: &mut PhotocraftApp, id: u64, selected: Option<u64>) -> Result<(), String> {
    let draft = text_draft(app, id, selected)?;
    activate_text(app, draft)
}

fn select_text(app: &mut PhotocraftApp, id: u64) -> Result<(), String> {
    load_text(app, id, None)?;
    app.ui.status = tl!("Sketch text selected. Edit its wording, font, size or position, then choose Update Text.").to_owned();
    app.ui.status_error = false;
    craft::ui::runtime::access::announce(app.ctx(), app.ui.status.clone(), craft::ui::runtime::access::Politeness::Polite);
    Ok(())
}

pub(crate) fn edit_text(app: &mut PhotocraftApp, step: &photocraft_engine::action_timeline::ActionTimelineStep) {
    let result = (|| {
        let (sketch, draft) = recorded_text(step)?;
        let state = app.session.active().ok_or_else(|| tl!("Open a document first.").to_owned())?;
        photocraft_engine::sketch::find(&state.doc, &sketch).map_err(|error| error.to_string())?;
        edit_sketch(app, sketch);
        activate_text(app, draft)
    })();
    match result {
        Ok(()) => {
            app.ui.status = tl!("Editing recorded sketch text. Later actions replay when you choose Update Text.").to_owned();
            app.ui.status_error = false;
            craft::ui::runtime::access::announce(app.ctx(), app.ui.status.clone(), craft::ui::runtime::access::Politeness::Polite);
        }
        Err(error) => crate::notices::error(app, error),
    }
}

fn sync_text(app: &mut PhotocraftApp) -> bool {
    let Some(workspace) = app.ui.sketch.workspace.clone() else { return false };
    let params = workspace.text.params(&workspace.sketch);
    let result = (|| {
        let state = app.session.active().ok_or_else(|| tl!("Open a document first.").to_owned())?;
        if state.doc.id.0 != workspace.document {
            return Err(tl!("Return to the document that owns this sketch.").to_owned());
        }
        let step = workspace.text.id.and_then(|id| text_step(app, &workspace.sketch, id, workspace.text.step));
        if step.is_none()
            && let Some(id) = workspace.text.id
        {
            text_draft(app, id, workspace.text.step)?;
        }
        let (id, selected, incomplete) = if let Some(step) = step {
            let step_id = step.id;
            let mut recorded = step.params.clone();
            let fields = params.as_object().ok_or_else(|| tl!("Sketch text parameters must be an object.").to_owned())?;
            for (key, value) in fields {
                recorded[key] = value.clone();
            }
            let reply = app.run("actionTimeline.setParams", json!({"step":step_id,"params":recorded})).map_err(|error| error.to_string())?;
            (workspace.text.id.ok_or_else(|| tl!("Select sketch text first.").to_owned())?, Some(step_id), reply["replay"]["complete"] == false)
        } else {
            let reply = app.run("sketch.text", params).map_err(|error| error.to_string())?;
            let id = reply["textId"].as_u64().ok_or_else(|| tl!("Text was placed, but its identifier was not returned.").to_owned())?;
            (id, None, reply["actionTimeline"]["complete"] == false)
        };
        load_text(app, id, selected)?;
        if workspace.text.inline
            && let Some(workspace) = app.ui.sketch.workspace.as_mut()
        {
            workspace.text.focus = false;
        }
        Ok(incomplete)
    })();
    match result {
        Ok(incomplete) => {
            app.ui.status = if incomplete {
                tl!("The text changed, but later timeline actions need repair.")
            } else {
                tl!("Sketch text updated. Its outlines remain editable as text.")
            }
            .to_owned();
            app.ui.status_error = incomplete;
            craft::ui::runtime::access::announce(app.ctx(), app.ui.status.clone(), craft::ui::runtime::access::Politeness::Polite);
            true
        }
        Err(error) => {
            if let Some(workspace) = app.ui.sketch.workspace.as_mut() {
                workspace.text.error = Some(error.clone());
            }
            crate::notices::error(app, error);
            false
        }
    }
}

fn delete_text(app: &mut PhotocraftApp) {
    let Some(workspace) = app.ui.sketch.workspace.as_ref() else { return };
    let Some(id) = workspace.text.id else {
        crate::notices::error(app, tl!("Select sketch text first.").to_owned());
        return;
    };
    let params = json!({"sketch":workspace.sketch,"textId":id});
    match app.run("sketch.deleteText", params) {
        Ok(reply) => {
            if let Some(workspace) = app.ui.sketch.workspace.as_mut() {
                workspace.text.reset(true);
            }
            let incomplete = reply["actionTimeline"]["complete"] == false;
            app.ui.status =
                if incomplete { tl!("The text was deleted, but later timeline actions need repair.") } else { tl!("Sketch text deleted.") }.to_owned();
            app.ui.status_error = incomplete;
            craft::ui::runtime::access::announce(app.ctx(), app.ui.status.clone(), craft::ui::runtime::access::Politeness::Polite);
        }
        Err(error) => crate::notices::error(app, error.to_string()),
    }
}

fn remove_picked_corner(app: &mut PhotocraftApp, reconnect: bool) {
    let Some(workspace) = app.ui.sketch.workspace.as_ref() else { return };
    let [first, second] = workspace.picked_entities.as_slice() else { return };
    let Some(sketch) = app.session.active().and_then(|state| state.doc.sketches.iter().find(|sketch| sketch.id == workspace.sketch)) else { return };
    let Some(vertex) = sketch.shared_vertex([*first, *second]).and_then(|at| sketch.points.get(at)).map(|point| point.id) else { return };
    let mut params = json!({"sketch":workspace.sketch,"vertex":vertex,"reconnect":reconnect});
    if let Some(edge) = workspace.chamfer_end {
        params["chamferEnd"] = json!(edge);
    }
    if app.run("sketch.removeCorner", params).is_ok()
        && let Some(workspace) = app.ui.sketch.workspace.as_mut()
    {
        workspace.picked_entities.clear();
        workspace.chamfer_end = None;
        workspace.corner_step = None;
        workspace.corner_error = None;
        workspace.corner_limited = false;
        workspace.hovered_entity = None;
    }
}

fn corner_size_field(ui: &mut egui::Ui, workspace: &mut Workspace, show_label: bool) -> bool {
    ui.horizontal(|ui| {
        let label = if workspace.tool == SketchTool::Fillet { tl!("Radius") } else { tl!("Distance") };
        if show_label {
            ui.label(label);
        }
        let shown = NumberField::new(label, Bind::given(Some(workspace.corner_size)))
            .id_salt("corner-size")
            .range(0.01..=10_000.0)
            .step(0.25)
            .commit_decimals(2)
            .unit("px")
            .show(ui);
        if let Some(size) = shown.value().copied().flatten()
            && size != workspace.corner_size
        {
            workspace.corner_size = size;
            workspace.corner_limited = false;
            true
        } else {
            false
        }
    })
    .inner
}

fn corner_handle(sketch: &Sketch, workspace: &Workspace, view: craft::behavior::CanvasView) -> Option<(egui::Pos2, egui::Vec2, f64)> {
    let [first, second] = workspace.picked_entities.as_slice() else { return None };
    let vertex = sketch.points.get(sketch.shared_vertex([*first, *second])?)?;
    let mut origin = view.to_screen(Point::new(vertex.point[0], vertex.point[1]));
    let mut inward = egui::Vec2::ZERO;
    let mut ends = Vec::new();
    for id in [first, second] {
        let [a, b] = sketch.entity(*id)?.endpoints()?;
        let end = sketch.point(if a == vertex.id { b } else { a })?.point;
        let end = view.to_screen(Point::new(end[0], end[1]));
        ends.push(end);
        let edge = (end - origin).normalized();
        inward += edge;
    }
    if let Some(edge) = workspace.chamfer_end {
        let index = usize::from(edge == *second);
        let corner = sketch.corners.iter().find(|corner| sketch.shared_vertex(corner.edges) == sketch.shared_vertex([*first, *second]))?;
        let cuts = ends.iter().map(|end| origin + (*end - origin).normalized() * (corner.size * view.zoom) as f32).collect::<Vec<_>>();
        origin = cuts[index];
        inward = (ends[index] - origin).normalized() + (cuts[1 - index] - origin).normalized();
    }
    if inward.length_sq() < 1e-6 {
        return None;
    }
    let cos_half = f64::from(inward.length() * 0.5).clamp(0.0, 1.0);
    let inward = inward.normalized();
    let sin_half = (1.0 - cos_half * cos_half).sqrt();
    if sin_half < 1e-6 {
        return None;
    }
    let distance_per_size = if workspace.tool == SketchTool::Fillet { 1.0 / sin_half - 1.0 } else { cos_half };
    if distance_per_size < 1e-6 {
        return None;
    }
    let preview = workspace_preview(sketch, workspace);
    let shown = preview.as_ref().unwrap_or(sketch);
    let corner = shown.corners.iter().find(|corner| shown.shared_vertex(corner.edges) == shown.shared_vertex([*first, *second]))?;
    let path = if let Some(edge) = workspace.chamfer_end {
        photocraft_engine::sketch::chamfer_end_path(shown, corner, edge)
    } else {
        photocraft_engine::sketch::corner_path(shown, corner)
    }
    .ok()?;
    let subpath = path.subpaths.first()?;
    let points = subpath.segments().into_iter().nth(subpath.knots.len().saturating_sub(2) / 2)?;
    let [a, b, c, d] = points.map(|p| Point::new(p.x, p.y));
    let midpoint = view.to_screen(CubicBez::new(a, b, c, d).eval(0.5));
    let at = midpoint - inward * 20.0;
    Some((at, -inward, distance_per_size))
}

fn corner_controls(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    let Some(view) = crate::canvas::active_view(app) else { return };
    let Some(workspace) = app.ui.sketch.workspace.as_ref().filter(|w| matches!(w.tool, SketchTool::Fillet | SketchTool::Chamfer)) else { return };
    let Some(sketch) = app.session.active().and_then(|state| state.doc.sketches.iter().find(|sketch| sketch.id == workspace.sketch)).map(Sketch::normalised)
    else {
        return;
    };
    let Some((at, direction, distance_per_size)) = corner_handle(&sketch, workspace, view) else { return };
    if !view.rect.contains(at) {
        return;
    }
    let mut commit = false;
    egui::Area::new(egui::Id::unique("sketch-corner-handle"))
        .order(egui::Order::Foreground)
        .movable(false)
        .fixed_pos(at - egui::vec2(16.0, 16.0))
        .constrain_to(view.rect)
        .show(ui.ctx(), |ui| {
            let Some(workspace) = app.ui.sketch.workspace.as_mut() else { return };
            let response = ui
                .add_sized([32.0, 32.0], egui::Button::new("").frame(false).sense(egui::Sense::click_and_drag()))
                .on_hover_text(tl!("Drag to adjust the corner, or focus the handle and use the arrow keys."));
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tl!("Corner size handle")));
            let center = response.rect.center();
            let normal = egui::vec2(-direction.y, direction.x);
            let tip = center - direction * 13.0;
            let head = tip + direction * 10.0;
            let tail = center + direction * 12.0;
            let points =
                vec![tip, head + normal * 8.0, head + normal * 3.0, tail + normal * 3.0, tail - normal * 3.0, head - normal * 3.0, head - normal * 8.0];
            let visuals = ui.visuals();
            ui.painter().add(egui::Shape::convex_polygon(
                vec![head + normal * 3.0, tail + normal * 3.0, tail - normal * 3.0, head - normal * 3.0],
                visuals.selection.bg_fill,
                egui::Stroke::NONE,
            ));
            ui.painter().add(egui::Shape::convex_polygon(vec![tip, head + normal * 8.0, head - normal * 8.0], visuals.selection.bg_fill, egui::Stroke::NONE));
            ui.painter().add(egui::Shape::Path(egui::epaint::PathShape {
                points,
                closed: true,
                fill: egui::Color32::TRANSPARENT,
                stroke: egui::Stroke::new(1.5, visuals.text_color()).into(),
            }));
            if response.has_focus() {
                ui.painter().rect_stroke(response.rect.expand(2.0), 2.0, visuals.selection.stroke, egui::StrokeKind::Outside);
            }
            if response.drag_started() {
                workspace.corner_drag_start = Some(workspace.corner_size);
            }
            if let Some(delta) = response.total_drag_delta()
                && let Some(start) = workspace.corner_drag_start
            {
                workspace.corner_size = (start - f64::from(delta.dot(direction)) / (view.zoom * distance_per_size)).clamp(0.01, 10_000.0);
                fit_corner_request(&sketch, workspace);
                ui.ctx().request_repaint();
            }
            if response.drag_stopped() {
                workspace.corner_drag_start = None;
                commit = true;
            }
            if response.has_focus() {
                let delta = ui.input(|input| {
                    (input.num_presses(egui::Key::ArrowUp) + input.num_presses(egui::Key::ArrowRight)) as f64
                        - (input.num_presses(egui::Key::ArrowDown) + input.num_presses(egui::Key::ArrowLeft)) as f64
                });
                if delta != 0.0 {
                    workspace.corner_size = (workspace.corner_size + delta).clamp(0.01, 10_000.0);
                    workspace.corner_limited = false;
                    commit = true;
                }
            }
        });
    egui::Area::new(egui::Id::unique("sketch-corner-value"))
        .order(egui::Order::Foreground)
        .movable(false)
        .fixed_pos(at + egui::vec2(40.0, 12.0))
        .constrain_to(view.rect)
        .show(ui.ctx(), |ui| {
            let Some(workspace) = app.ui.sketch.workspace.as_mut() else { return };
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                commit |= corner_size_field(ui, workspace, false);
            });
        });
    if commit {
        sync_corner(app);
    }
}

fn sketch_tool_label(tool: SketchTool) -> &'static str {
    match tool {
        SketchTool::Line => tl!("Line"),
        SketchTool::Rectangle => tl!("Rectangle"),
        SketchTool::Circle => tl!("Circle"),
        SketchTool::Arc => tl!("Arc"),
        SketchTool::Move => tl!("Move"),
        SketchTool::Trim => tl!("Trim"),
        SketchTool::Fillet => tl!("Fillet"),
        SketchTool::Chamfer => tl!("Chamfer"),
        SketchTool::Text => tl!("Text"),
    }
}

fn sketch_variants(tool: SketchTool) -> Vec<(SketchVariant, &'static str)> {
    match tool {
        SketchTool::Rectangle => vec![(SketchVariant::TwoPoint, tl!("Two points")), (SketchVariant::Center, tl!("Center"))],
        SketchTool::Circle => vec![
            (SketchVariant::Center, tl!("Center + radius")),
            (SketchVariant::Diameter, tl!("Diameter ends")),
            (SketchVariant::ThreePoint, tl!("Three points")),
        ],
        SketchTool::Arc => vec![(SketchVariant::ThreePoint, tl!("Three points")), (SketchVariant::Center, tl!("Center"))],
        SketchTool::Move => vec![(SketchVariant::WholeSketch, tl!("Whole sketch")), (SketchVariant::TwoPoint, tl!("Point or edge"))],
        _ => Vec::new(),
    }
}

fn start_new(app: &mut PhotocraftApp) {
    if let Err(error) = start_from_menu(app) {
        crate::notices::error(app, error);
    }
}

pub(crate) fn start_from_menu(app: &mut PhotocraftApp) -> Result<String, String> {
    let Some(st) = app.session.active() else {
        return Err(tl!("Open a document first.").to_owned());
    };
    let name = (1..=Sketch::MAX_SKETCHES + 1)
        .map(|i| format!("{} {i}", tl!("Sketch")))
        .find(|name| !st.doc.sketches.iter().any(|sketch| sketch.id == *name || sketch.display_name() == *name));
    let Some(name) = name else {
        return Err(tl!("The document has reached its sketch limit.").to_owned());
    };
    app.run("sketch.create", json!({"sketch":name})).map_err(|error| error.to_string())?;
    edit_sketch(app, name.clone());
    Ok(name)
}

fn default_variant(tool: SketchTool) -> SketchVariant {
    match tool {
        SketchTool::Circle => SketchVariant::Center,
        SketchTool::Arc => SketchVariant::ThreePoint,
        SketchTool::Move => SketchVariant::WholeSketch,
        _ => SketchVariant::TwoPoint,
    }
}

pub(crate) fn edit_sketch(app: &mut PhotocraftApp, sketch: String) {
    let Some(document) = app.session.active().map(|state| state.doc.id.0) else { return };
    app.ui.sketch.selected = Some((document, sketch.clone()));
    app.ui.sketch.workspace = Some(Workspace {
        document,
        sketch,
        tool: SketchTool::Line,
        variant: SketchVariant::TwoPoint,
        points: Vec::new(),
        picked_entities: Vec::new(),
        picked_point: None,
        dragged_entity: None,
        drag_start: None,
        hover: None,
        hovered_entity: None,
        chain_start: None,
        corner_size: 5.0,
        chamfer_end: None,
        corner_step: None,
        corner_drag_start: None,
        corner_error: None,
        corner_limited: false,
        snap_grid: false,
        text: SketchTextDraft::default(),
        move_offset: [0.0, 0.0],
    });
    resume_editing(app);
}

fn navigating(app: &PhotocraftApp) -> bool {
    matches!(app.ui.tool, crate::state::Tool::Zoom | crate::state::Tool::Hand | crate::state::Tool::RotateView)
}

fn resume_editing(app: &mut PhotocraftApp) {
    if navigating(app) {
        crate::tool_memory::select(app, crate::state::Tool::Move);
    }
}

fn recorded_corner_vertex(step: &photocraft_engine::action_timeline::ActionTimelineStep) -> Option<u64> {
    let edges = [step.params["firstEdge"].as_u64()?, step.params["secondEdge"].as_u64()?];
    let sketch = step.sketch_output()?.normalised();
    sketch.shared_vertex(edges).and_then(|i| sketch.points.get(i)).map(|point| point.id)
}

pub(crate) fn edit_corner(app: &mut PhotocraftApp, step: &photocraft_engine::action_timeline::ActionTimelineStep) {
    let Some(sketch) = step.params["sketch"].as_str() else { return };
    let vertex = recorded_corner_vertex(step);
    let corner = app.session.active().and_then(|state| state.doc.sketches.iter().find(|candidate| candidate.id == sketch)).and_then(|sketch| {
        sketch.corners.iter().find(|corner| sketch.shared_vertex(corner.edges).and_then(|i| sketch.points.get(i)).map(|point| point.id) == vertex).cloned()
    });
    let Some(corner) = corner else {
        crate::notices::error(app, tl!("Restore this corner in the timeline before editing it.").to_owned());
        return;
    };
    edit_sketch(app, sketch.to_owned());
    if let Some(workspace) = app.ui.sketch.workspace.as_mut() {
        workspace.tool = if corner.kind == photocraft_doc::sketch::CornerKind::Chamfer { SketchTool::Chamfer } else { SketchTool::Fillet };
        workspace.corner_size = corner.size;
        workspace.chamfer_end = step.params["chamferEnd"].as_u64();
        if let Some(edge) = workspace.chamfer_end
            && let Some(index) = corner.edges.iter().position(|id| *id == edge)
        {
            workspace.tool = SketchTool::Fillet;
            workspace.corner_size = corner.end_radii[index];
        }
        workspace.picked_entities = corner.edges.to_vec();
        workspace.corner_step = Some(step.id);
    }
}

fn open(app: &mut PhotocraftApp, command: &str, selected: Option<&str>) -> Result<DialogId, String> {
    let st = app.session.active().ok_or_else(|| tl!("Open a document first.").to_owned())?;
    let mut fixed = serde_json::Map::new();
    if command == "sketch.create" {
        let id = (1..=Sketch::MAX_SKETCHES + 1)
            .map(|i| format!("{} {i}", tl!("Sketch")))
            .find(|id| !st.doc.sketches.iter().any(|sketch| &sketch.id == id || sketch.display_name() == *id))
            .ok_or_else(|| tl!("The document has reached its sketch limit.").to_owned())?;
        fixed.insert("sketch".into(), json!(id));
        fixed.insert("width".into(), json!((st.doc.size.width as f64 * 0.6).max(1.0)));
        fixed.insert("height".into(), json!((st.doc.size.height as f64 * 0.6).max(1.0)));
        fixed.insert("x".into(), json!(st.doc.size.width as f64 * 0.2));
        fixed.insert("y".into(), json!(st.doc.size.height as f64 * 0.2));
        // An explicitly chosen geometric selection can seed a sketch without tracing pixels.
        let source = st
            .action_timeline
            .selection_source()
            .and_then(|id| st.action_timeline.steps().iter().find(|step| step.id == id))
            .or_else(|| st.action_timeline.steps().get(..st.action_timeline.cursor())?.iter().rev().find(|step| step.is_selection_action()));
        if let Some(step) = source.filter(|step| step.enabled && step.broken.is_none()) {
            if step.command.as_deref() == Some("select.rect")
                && step.edits.is_empty()
                && step.params.get("ellipse").and_then(Value::as_bool) != Some(true)
                && step.params.get("mode").and_then(Value::as_str).is_none_or(|mode| mode == "replace")
            {
                for key in ["x", "y", "width", "height"] {
                    if let Some(value) = step.params.get(key) {
                        fixed.insert(key.into(), value.clone());
                    }
                }
            } else if step.command.as_deref() == Some("select.lasso")
                && step.edits.is_empty()
                && step.params.get("polygonal").and_then(Value::as_bool) == Some(true)
                && step.params.get("mode").and_then(Value::as_str).is_none_or(|mode| mode == "replace")
                && let Some(points) = step.params.get("points")
            {
                let mut points: Vec<[f64; 2]> =
                    serde_json::from_value(points.clone()).map_err(|error| format!("{}: {error}", tl!("The recorded polygon could not seed a sketch.")))?;
                points.dedup();
                if points.first() == points.last() {
                    points.pop();
                }
                fixed.insert("points".into(), json!(points));
            }
        }
    } else {
        let id = selected.ok_or_else(|| tl!("Choose a sketch first.").to_owned())?;
        let sketch = photocraft_engine::sketch::find(&st.doc, id).map_err(|error| error.to_string())?;
        fixed.insert("sketch".into(), json!(id));
        if command == "sketch.corner" {
            fixed.insert("firstEdge".into(), json!(0));
            fixed.insert("secondEdge".into(), json!(0));
        } else if command == "sketch.moveVertex"
            && let Some(vertex) = sketch.normalised().points.into_iter().next()
        {
            fixed.insert("vertex".into(), json!(vertex.id));
            fixed.insert("x".into(), json!(vertex.point[0]));
            fixed.insert("y".into(), json!(vertex.point[1]));
        }
    }
    open_recorded(app, command, &Value::Object(fixed))
}

pub(crate) fn open_default(app: &mut PhotocraftApp, command: &str) -> Result<DialogId, String> {
    let selected = app.session.active().and_then(|st| st.doc.sketches.last()).map(|sketch| sketch.id.clone());
    open(app, command, selected.as_deref())
}

pub(crate) fn open_recorded(app: &mut PhotocraftApp, command: &str, values: &Value) -> Result<DialogId, String> {
    let mut fixed = values.as_object().cloned().ok_or_else(|| tl!("Sketch parameters must be an object.").to_owned())?;
    let document = app.session.active().ok_or_else(|| tl!("Open a document first.").to_owned())?.doc.id.0;
    fixed.insert("__sketchDocument".into(), json!(document));
    if command == "sketch.create" && fixed.contains_key("points") {
        for key in ["x", "y", "width", "height"] {
            fixed.remove(key);
        }
    }
    let spec = photocraft_engine::commands::find(command).ok_or_else(|| tl!("The sketch command is unavailable.").to_owned())?;
    let schema = if command == "sketch.create" && fixed.contains_key("points") { r#"{"sketch":text}"# } else { spec.params };
    Ok(crate::filter_dialog::open_with_spec(app, command, spec.label, schema, fixed))
}

pub(crate) fn params(app: &PhotocraftApp, command: &str, spec: &str) -> Vec<Param> {
    let mut rows: Vec<_> = Param::parse_list(spec)
        .into_iter()
        .filter(|row| row.key != "chamferEnd")
        .map(|mut row| {
            let label = match row.key.as_str() {
                "firstEdge" => Some(tl!("First edge")),
                "secondEdge" => Some(tl!("Second edge")),
                "vertex" => Some(tl!("Vertex")),
                "sketch" => Some(tl!("Sketch")),
                "kind" => Some(tl!("Corner treatment")),
                "size" => Some(tl!("Size")),
                _ => None,
            };
            if let Some(label) = label {
                row.label = Label::from(label);
            }
            row
        })
        .collect();
    if command == "sketch.create" {
        rows.retain(|row| row.key != "points");
        rows.push(
            Param::custom("__sketchLimit", Label::Empty, |ui, _, _| {
                ui.label(tl!("Sketches currently support one closed contour. Resize or rotate the canvas before creating a sketch."))
            })
            .not_remembered(),
        );
        return rows;
    }
    rows = rows.into_iter().map(|row| if row.key == "sketch" { row.disabled() } else { row }).collect();
    let sketches = app.session.active().map(|st| st.doc.sketches.clone()).unwrap_or_default();
    let command = command.to_owned();
    rows.push(
        Param::custom("__sketchFeedback", Label::Empty, move |ui, fields, _| {
            let result = fields
                .text("sketch")
                .and_then(|id| sketches.iter().find(|sketch| sketch.id == id))
                .ok_or_else(|| tl!("The sketch is missing.").to_owned())
                .and_then(|sketch| {
                    if command == "sketch.corner" {
                        let a = fields.int("firstEdge").and_then(|id| u64::try_from(id).ok()).unwrap_or(0);
                        let b = fields.int("secondEdge").and_then(|id| u64::try_from(id).ok()).unwrap_or(0);
                        if a == 0 || b == 0 {
                            return Ok(tl!("Pick two connected edges on the canvas, or enter their edge numbers.").to_owned());
                        }
                        let at = sketch.shared_vertex([a, b]).ok_or_else(|| tl!("Choose two distinct connected edges of the same sketch.").to_owned())?;
                        let params = crate::filter_dialog::command_params(&command, fields);
                        photocraft_engine::sketch::proposed(sketch, &command, &params).map_err(|e| e.to_string())?;
                        Ok(corner_label(sketch, at))
                    } else if command == "sketch.moveVertex" {
                        let params = crate::filter_dialog::command_params(&command, fields);
                        photocraft_engine::sketch::proposed(sketch, &command, &params).map_err(|e| e.to_string())?;
                        Ok(tl!("Pick a vertex on the canvas, then edit its coordinates.").to_owned())
                    } else {
                        Ok(tl!("The sketch stays editable after making or clearing a pixel selection.").to_owned())
                    }
                });
            ui.label(match result {
                Ok(message) => message,
                Err(error) => format!("{}: {error}", tl!("Preview unavailable")),
            })
        })
        .not_remembered(),
    );
    rows
}

fn corner_label(sketch: &Sketch, at: usize) -> String {
    let points = if sketch.points.is_empty() {
        sketch.vertices.iter().map(|point| point.point).collect::<Vec<_>>()
    } else {
        sketch.points.iter().map(|point| point.point).collect()
    };
    if points.len() == 4 {
        let v = points[at];
        let left = points.iter().all(|other| v[0] <= other[0]);
        let right = points.iter().all(|other| v[0] >= other[0]);
        let top = points.iter().all(|other| v[1] <= other[1]);
        let bottom = points.iter().all(|other| v[1] >= other[1]);
        match (left, right, top, bottom) {
            (true, _, true, _) => return tl!("Top-left corner").to_owned(),
            (_, true, true, _) => return tl!("Top-right corner").to_owned(),
            (_, true, _, true) => return tl!("Bottom-right corner").to_owned(),
            (true, _, _, true) => return tl!("Bottom-left corner").to_owned(),
            _ => {}
        }
    }
    let id = sketch.points.get(at).map(|p| p.id).or_else(|| sketch.vertices.get(at).map(|v| v.id)).unwrap_or_default();
    crate::i18n::fmt(tl!("Corner at vertex {id}"), &[("id", &id.to_string())])
}

fn editing(app: &PhotocraftApp) -> Option<(DialogId, String, Value)> {
    let id = app.framework.dialogs.stack().top()?;
    let dialog = app.framework.dialogs.get_by_id::<HostedParamDialog>(id)?;
    if !matches!(dialog.fields().get("__sketchDocument"),Some(FieldValue::Json(value)) if value.as_u64()==app.session.active().map(|st|st.doc.id.0)) {
        return None;
    }
    let key = dialog.key()?;
    matches!(key, "sketch.corner" | "sketch.moveVertex").then(|| (id, key.to_owned(), crate::filter_dialog::command_params(key, dialog.fields())))
}

pub(crate) fn armed(app: &PhotocraftApp) -> bool {
    (!navigating(app) && active_workspace(app).is_some()) || editing(app).is_some()
}

fn active_workspace(app: &PhotocraftApp) -> Option<&Workspace> {
    let document = app.session.active()?.doc.id.0;
    app.ui.sketch.workspace.as_ref().filter(|workspace| workspace.document == document)
}

pub(crate) fn pick(app: &mut PhotocraftApp, at: [f64; 2], reach: f64, shift: bool) -> bool {
    if app.ui.sketch.workspace.is_some() {
        return workspace_pick(app, at, reach, shift);
    }
    let Some((id, command, params)) = editing(app) else { return false };
    let found = (|| {
        let doc = &app.session.active().ok_or_else(|| tl!("Open a document first.").to_owned())?.doc;
        let found = photocraft_engine::sketch::find(doc, params["sketch"].as_str().unwrap_or_default()).map_err(|error| error.to_string())?;
        let sketch = found.normalised();
        if command == "sketch.moveVertex" {
            return sketch
                .points
                .iter()
                .map(|v| (v, (v.point[0] - at[0]).hypot(v.point[1] - at[1])))
                .filter(|(_, distance)| *distance <= reach)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(v, _)| vec![("vertex", json!(v.id)), ("x", json!(v.point[0])), ("y", json!(v.point[1]))])
                .ok_or_else(|| tl!("Click a sketch vertex.").to_owned());
        }
        let chosen = nearest_entity(&sketch, at, reach).ok_or_else(|| tl!("Click a sketch edge.").to_owned())?;
        let first = params["firstEdge"].as_u64().unwrap_or(0);
        let second = params["secondEdge"].as_u64().unwrap_or(0);
        if first == 0 || sketch.shared_vertex([first, second]).is_some() {
            return Ok(vec![("firstEdge", json!(chosen)), ("secondEdge", json!(0))]);
        }
        let vertex = sketch
            .shared_vertex([first, chosen])
            .ok_or_else(|| tl!("Those edges are not connected. Choose another edge; the first edge is still selected.").to_owned())?;
        let feedback = corner_label(&sketch, vertex);
        Ok(vec![("secondEdge", json!(chosen)), ("__cornerLabel", json!(feedback))])
    })();
    match found {
        Ok(values) => {
            let ctx = app.ctx().clone();
            for (key, value) in values {
                if key == "__cornerLabel" {
                    app.ui.status = value.as_str().unwrap_or_default().to_owned();
                    app.ui.status_error = false;
                    craft::ui::runtime::access::announce(&ctx, app.ui.status.clone(), craft::ui::runtime::access::Politeness::Polite);
                    continue;
                }
                if let Err(error) = app.framework.dialogs.set_json_field(&ctx, id, key, value) {
                    crate::notices::error(app, error.to_string());
                    break;
                }
            }
        }
        Err(error) => crate::notices::error(app, error),
    }
    true
}

pub(crate) fn begin_drag(app: &mut PhotocraftApp, at: [f64; 2], reach: f64) -> bool {
    let Some(workspace) = app.ui.sketch.workspace.as_mut().filter(|workspace| workspace.tool == SketchTool::Move) else { return false };
    let Some(sketch) = app.session.active().and_then(|state| photocraft_engine::sketch::find(&state.doc, &workspace.sketch).ok()).map(Sketch::normalised)
    else {
        return false;
    };
    if corner_at(&sketch, at, reach).is_some() || text_at(&sketch, at, reach).is_some() {
        return false;
    }
    if workspace.variant == SketchVariant::WholeSketch {
        let Ok(shown) = photocraft_engine::sketch::translated(&sketch, workspace.move_offset) else { return false };
        if !profile_contains(&shown, at) && nearest_entity(&shown, at, reach).is_none() && corner_at(&shown, at, reach).is_none() {
            return false;
        }
        workspace.picked_point = None;
        workspace.dragged_entity = None;
        workspace.picked_entities.clear();
        workspace.chamfer_end = None;
    } else if let Some(point) = sketch
        .points
        .iter()
        .filter(|point| (point.point[0] - at[0]).hypot(point.point[1] - at[1]) <= reach)
        .min_by(|a, b| (a.point[0] - at[0]).hypot(a.point[1] - at[1]).total_cmp(&(b.point[0] - at[0]).hypot(b.point[1] - at[1])))
    {
        workspace.picked_point = Some(point.id);
        workspace.dragged_entity = None;
    } else if let Some(entity) = nearest_entity(&sketch, at, reach) {
        workspace.picked_point = None;
        workspace.dragged_entity = Some(entity);
        workspace.picked_entities = vec![entity];
    } else {
        return false;
    }
    workspace.drag_start = Some(at);
    workspace.hover = Some(workspace.picked_point.and_then(|id| sketch.point(id)).map_or(at, |point| point.point));
    true
}

pub(crate) fn drag(app: &mut PhotocraftApp, at: [f64; 2], reach: f64, shift: bool) {
    hover(app, at, reach, shift);
}

pub(crate) fn finish_drag(app: &mut PhotocraftApp, at: [f64; 2], reach: f64, shift: bool) {
    hover(app, at, reach, shift);
    let Some(workspace) = app.ui.sketch.workspace.clone() else { return };
    let Some(at) = workspace.hover else { return };
    let Some(start) = workspace.drag_start else { return };
    let delta = [at[0] - start[0], at[1] - start[1]];
    if workspace.variant == SketchVariant::WholeSketch {
        move_entire_sketch(app, [delta[0] + workspace.move_offset[0], delta[1] + workspace.move_offset[1]]);
    } else {
        let result = if let Some(point) = workspace.picked_point {
            app.run("sketch.movePoint", json!({"sketch":workspace.sketch,"point":point,"x":at[0],"y":at[1]}))
        } else if let Some(entity) = workspace.dragged_entity {
            app.run("sketch.moveEntity", json!({"sketch":workspace.sketch,"entity":entity,"dx":delta[0],"dy":delta[1]}))
        } else {
            return;
        };
        match result {
            Ok(reply) => {
                if reply["actionTimeline"]["complete"] != false
                    && workspace.picked_point.is_some_and(|id| {
                        app.session
                            .active()
                            .and_then(|state| photocraft_engine::sketch::find(&state.doc, &workspace.sketch).ok())
                            .is_some_and(|sketch| sketch.point(id).is_none())
                    })
                {
                    app.ui.status = tl!("Sketch endpoints joined. No line was added.").to_owned();
                    app.ui.status_error = false;
                    craft::ui::runtime::access::announce(app.ctx(), app.ui.status.clone(), craft::ui::runtime::access::Politeness::Polite);
                }
            }
            Err(error) => crate::notices::error(app, error.to_string()),
        }
    }
    if let Some(workspace) = app.ui.sketch.workspace.as_mut() {
        workspace.picked_point = None;
        workspace.dragged_entity = None;
        workspace.drag_start = None;
    }
}

fn move_entire_sketch(app: &mut PhotocraftApp, delta: [f64; 2]) {
    let Some(sketch) = app.ui.sketch.workspace.as_ref().map(|workspace| workspace.sketch.clone()) else { return };
    match app.run("actionTimeline.moveSketch", json!({"sketch":sketch,"dx":delta[0],"dy":delta[1]})) {
        Ok(reply) => {
            if let Some(workspace) = app.ui.sketch.workspace.as_mut() {
                workspace.move_offset = [0.0, 0.0];
            }
            if reply["replay"]["complete"] == false {
                crate::notices::error(app, tl!("The sketch moved, but later timeline actions need repair.").to_owned());
            } else {
                app.ui.status = tl!("Sketch moved. Later actions were recomputed.").to_owned();
                app.ui.status_error = false;
                craft::ui::runtime::access::announce(app.ctx(), app.ui.status.clone(), craft::ui::runtime::access::Politeness::Polite);
            }
        }
        Err(error) => crate::notices::error(app, error.to_string()),
    }
}

pub(crate) fn cancel_drag(app: &mut PhotocraftApp) {
    if let Some(workspace) = app.ui.sketch.workspace.as_mut() {
        workspace.picked_point = None;
        workspace.dragged_entity = None;
        workspace.drag_start = None;
    }
}

pub(crate) fn cancel_tool(app: &mut PhotocraftApp) -> bool {
    let Some(workspace) = app.ui.sketch.workspace.as_mut() else { return false };
    if app.session.active().is_none_or(|state| state.doc.id.0 != workspace.document) {
        return false;
    }
    workspace.tool = SketchTool::Move;
    workspace.variant = SketchVariant::TwoPoint;
    workspace.points.clear();
    workspace.picked_entities.clear();
    workspace.chamfer_end = None;
    workspace.picked_point = None;
    workspace.dragged_entity = None;
    workspace.drag_start = None;
    workspace.hover = None;
    workspace.hovered_entity = None;
    workspace.chain_start = None;
    workspace.corner_step = None;
    workspace.corner_drag_start = None;
    workspace.corner_error = None;
    workspace.corner_limited = false;
    workspace.move_offset = [0.0, 0.0];
    workspace.text.reset(false);
    app.ui.status = tl!("Sketch tool cancelled. Select geometry or choose a drawing tool.").to_owned();
    app.ui.status_error = false;
    craft::ui::runtime::access::announce(app.ctx(), app.ui.status.clone(), craft::ui::runtime::access::Politeness::Polite);
    true
}

fn placement(app: &PhotocraftApp, sketch: &Sketch, workspace: &Workspace, raw: [f64; 2], reach: f64, shift: bool) -> [f64; 2] {
    if matches!(workspace.tool, SketchTool::Trim | SketchTool::Fillet | SketchTool::Chamfer) {
        return raw;
    }
    let moving = (workspace.tool == SketchTool::Move && workspace.variant != SketchVariant::WholeSketch)
        .then(|| workspace.picked_point.and_then(|id| sketch.point(id)))
        .flatten();
    let raw = match (moving, workspace.drag_start) {
        (Some(point), Some(start)) => [point.point[0] + raw[0] - start[0], point.point[1] + raw[1] - start[1]],
        _ => raw,
    };
    let anchor = match workspace.tool {
        SketchTool::Move => moving.map(|point| point.point).or(workspace.drag_start),
        SketchTool::Line => workspace.points.first().copied(),
        _ => None,
    };
    let mut at = snap_grid_point(app, raw, workspace.snap_grid);
    let locked = anchor.filter(|_| shift);
    if let Some(anchor) = locked {
        let delta = lock_direction(Point::new(at[0], at[1]) - Point::new(anchor[0], anchor[1]), None, Directions::Four);
        at = [anchor[0] + delta.x, anchor[1] + delta.y];
    }
    if workspace.tool == SketchTool::Move && moving.is_none_or(|source| !photocraft_engine::sketch::is_open_endpoint(sketch, source.id)) {
        return at;
    }
    let near = if locked.is_some() { at } else { raw };
    sketch
        .points
        .iter()
        .filter(|point| (point.point[0] - near[0]).hypot(point.point[1] - near[1]) <= reach)
        .filter(|point| {
            if let Some(source) = moving
                && (source.id == point.id
                    || !photocraft_engine::sketch::is_open_endpoint(sketch, point.id)
                    || sketch
                        .entities
                        .iter()
                        .filter_map(photocraft_doc::sketch::SketchEntity::endpoints)
                        .any(|ends| ends.contains(&source.id) && ends.contains(&point.id)))
            {
                return false;
            }
            locked.is_none_or(|anchor| {
                if (at[0] - anchor[0]).abs() < 1e-9 { (point.point[0] - anchor[0]).abs() < 1e-6 } else { (point.point[1] - anchor[1]).abs() < 1e-6 }
            })
        })
        .min_by(|a, b| (a.point[0] - near[0]).hypot(a.point[1] - near[1]).total_cmp(&(b.point[0] - near[0]).hypot(b.point[1] - near[1])))
        .map_or(at, |point| point.point)
}

pub(crate) fn hover(app: &mut PhotocraftApp, at: [f64; 2], reach: f64, shift: bool) {
    let document = app.session.active().map(|state| state.doc.clone());
    let Some(sketch) = app
        .ui
        .sketch
        .workspace
        .as_ref()
        .and_then(|workspace| document.as_ref()?.sketches.iter().find(|sketch| sketch.id == workspace.sketch))
        .map(Sketch::normalised)
    else {
        return;
    };
    let Some(workspace) = app.ui.sketch.workspace.as_ref() else { return };
    let snapped = placement(app, &sketch, workspace, at, reach, shift);
    let hovered = blending_edge(&sketch, workspace, at, reach).or_else(|| nearest_entity(&sketch, at, reach));
    if let Some(workspace) = app.ui.sketch.workspace.as_mut() {
        workspace.hover = Some(snapped);
        workspace.hovered_entity = hovered;
    }
}

fn workspace_pick(app: &mut PhotocraftApp, raw: [f64; 2], reach: f64, shift: bool) -> bool {
    if text_editor::took_commit_press(app.ctx()) {
        return true;
    }
    let Some(mut workspace) = app.ui.sketch.workspace.clone() else { return false };
    let Some(state) = app.session.active() else { return false };
    let Ok(sketch) = photocraft_engine::sketch::find(&state.doc, &workspace.sketch).map(|sketch| sketch.normalised()) else {
        return false;
    };
    if matches!(workspace.tool, SketchTool::Move | SketchTool::Text)
        && let Some(id) = text_at(&sketch, raw, reach).map(|text| text.id)
    {
        if let Err(error) = select_text(app, id) {
            crate::notices::error(app, error);
        } else if let Some(workspace) = app.ui.sketch.workspace.as_mut() {
            text_editor::begin(&mut workspace.text, Some(raw));
        }
        return true;
    }
    if let Some((corner, endpoint)) = chamfer_end_pick(&sketch, &workspace, raw, reach) {
        workspace.picked_entities = corner.edges.to_vec();
        workspace.chamfer_end = Some(endpoint);
        workspace.corner_step = None;
        workspace.corner_error = None;
        app.ui.sketch.workspace = Some(workspace);
        sync_corner(app);
        return true;
    }
    let blend_edge = blending_edge(&sketch, &workspace, raw, reach);
    if blend_edge.is_none()
        && (matches!(workspace.tool, SketchTool::Move | SketchTool::Fillet | SketchTool::Chamfer | SketchTool::Trim)
            || workspace.points.is_empty() && workspace.tool != SketchTool::Text)
        && let Some((corner, endpoint)) = corner_hit(&sketch, raw, reach)
    {
        workspace.picked_entities = corner.edges.to_vec();
        workspace.corner_size = corner.size;
        workspace.chamfer_end = endpoint;
        if let Some(edge) = endpoint
            && let Some(index) = corner.edges.iter().position(|id| *id == edge)
        {
            workspace.corner_size = corner.end_radii[index];
        }
        workspace.tool = if corner.kind == photocraft_doc::sketch::CornerKind::Fillet { SketchTool::Fillet } else { SketchTool::Chamfer };
        if endpoint.is_some() {
            workspace.tool = SketchTool::Fillet;
        }
        workspace.corner_step = None;
        workspace.corner_error = None;
        workspace.corner_limited = false;
        workspace.points.clear();
        workspace.chain_start = None;
        workspace.picked_point = None;
        workspace.dragged_entity = None;
        workspace.drag_start = None;
        let trim = app.ui.sketch.workspace.as_ref().is_some_and(|workspace| workspace.tool == SketchTool::Trim);
        if !trim {
            app.ui.status = crate::i18n::fmt(tl!("{tool} selected. Drag the handle or edit its value."), &[("tool", sketch_tool_label(workspace.tool))]);
            app.ui.status_error = false;
            craft::ui::runtime::access::announce(app.ctx(), app.ui.status.clone(), craft::ui::runtime::access::Politeness::Polite);
        }
        app.ui.sketch.workspace = Some(workspace);
        if trim {
            remove_picked_corner(app, false);
        }
        return true;
    }
    let placement = placement(app, &sketch, &workspace, raw, reach, shift);
    let result = match workspace.tool {
        SketchTool::Text => {
            workspace.text.reset(false);
            workspace.text.origin = placement;
            text_editor::begin(&mut workspace.text, None);
            app.ui.status = tl!("Type on the canvas. Text properties are available in Sketch Properties.").to_owned();
            app.ui.status_error = false;
            craft::ui::runtime::access::announce(app.ctx(), app.ui.status.clone(), craft::ui::runtime::access::Politeness::Polite);
            Ok(Value::Null)
        }
        SketchTool::Line => {
            if let Some(from) = workspace.points.first().copied() {
                let result = app.run("sketch.line", json!({"sketch":workspace.sketch,"from":from,"to":placement}));
                if result.is_ok() {
                    if workspace.chain_start.is_some_and(|start| start == placement) {
                        workspace.points.clear();
                        workspace.chain_start = None;
                    } else {
                        workspace.points = vec![placement];
                        workspace.chain_start.get_or_insert(from);
                    }
                }
                result
            } else {
                workspace.points = vec![placement];
                workspace.chain_start = Some(placement);
                Ok(Value::Null)
            }
        }
        SketchTool::Rectangle | SketchTool::Circle => {
            let needed = if workspace.tool == SketchTool::Circle && workspace.variant == SketchVariant::ThreePoint { 3 } else { 2 };
            workspace.points.push(placement);
            if workspace.points.len() >= needed {
                let from = workspace.points[0];
                let command = if workspace.tool == SketchTool::Rectangle { "sketch.rectangle" } else { "sketch.circle" };
                let params = match (workspace.tool, workspace.variant) {
                    (SketchTool::Rectangle, SketchVariant::Center) => {
                        let from = [2.0 * from[0] - placement[0], 2.0 * from[1] - placement[1]];
                        json!({"sketch":workspace.sketch,"from":from,"to":placement})
                    }
                    (SketchTool::Rectangle, _) => json!({"sketch":workspace.sketch,"from":from,"to":placement}),
                    (SketchTool::Circle, SketchVariant::Diameter) => {
                        let center = [(from[0] + placement[0]) / 2.0, (from[1] + placement[1]) / 2.0];
                        json!({"sketch":workspace.sketch,"center":center,"radius":(from[0]-placement[0]).hypot(from[1]-placement[1]) / 2.0})
                    }
                    (SketchTool::Circle, SketchVariant::ThreePoint) => {
                        let Some((center, radius)) = circumcircle(workspace.points[0], workspace.points[1], workspace.points[2]) else {
                            crate::notices::error(app, tl!("Circle points must not be collinear.").to_owned());
                            workspace.points.clear();
                            return true;
                        };
                        json!({"sketch":workspace.sketch,"center":center,"radius":radius})
                    }
                    (SketchTool::Circle, _) => {
                        json!({"sketch":workspace.sketch,"center":from,"radius":(from[0]-placement[0]).hypot(from[1]-placement[1])})
                    }
                    _ => return true,
                };
                let result = app.run(command, params);
                if result.is_ok() {
                    workspace.points.clear();
                }
                result
            } else {
                Ok(Value::Null)
            }
        }
        SketchTool::Arc => {
            workspace.points.push(placement);
            if workspace.points.len() == 3 {
                let params = if workspace.variant == SketchVariant::Center {
                    json!({
                        "sketch":workspace.sketch,
                        "center":workspace.points[0],
                        "from":workspace.points[1],
                        "to":workspace.points[2],
                        "clockwise":true
                    })
                } else {
                    json!({"sketch":workspace.sketch,"from":workspace.points[0],"middle":workspace.points[1],"to":workspace.points[2]})
                };
                let result = app.run("sketch.arc", params);
                if result.is_ok() {
                    workspace.points.clear();
                }
                result
            } else {
                Ok(Value::Null)
            }
        }
        SketchTool::Move => {
            if workspace.variant == SketchVariant::WholeSketch {
                return true;
            }
            if let Some(point) = workspace.picked_point.take() {
                let result = app.run("sketch.movePoint", json!({"sketch":workspace.sketch,"point":point,"x":placement[0],"y":placement[1]}));
                if result.is_ok() {
                    workspace.points.clear();
                }
                result
            } else {
                let Some(point) = sketch
                    .points
                    .iter()
                    .filter(|point| (point.point[0] - raw[0]).hypot(point.point[1] - raw[1]) <= reach)
                    .min_by(|a, b| (a.point[0] - raw[0]).hypot(a.point[1] - raw[1]).total_cmp(&(b.point[0] - raw[0]).hypot(b.point[1] - raw[1])))
                else {
                    crate::notices::error(app, tl!("Click a sketch point.").to_owned());
                    return true;
                };
                workspace.picked_point = Some(point.id);
                workspace.points = vec![point.point];
                Ok(Value::Null)
            }
        }
        SketchTool::Trim => {
            let Some(entity) = nearest_entity(&sketch, raw, reach) else {
                crate::notices::error(app, tl!("Click a sketch curve section.").to_owned());
                return true;
            };
            app.run("sketch.trim", json!({"sketch":workspace.sketch,"entity":entity,"at":raw}))
        }
        SketchTool::Fillet | SketchTool::Chamfer => {
            let Some(entity) = blend_edge.or_else(|| nearest_entity(&sketch, raw, reach)) else {
                crate::notices::error(app, tl!("Click a sketch curve.").to_owned());
                return true;
            };
            if workspace.picked_entities.len() == 2 {
                workspace.picked_entities.clear();
                workspace.chamfer_end = None;
                workspace.corner_step = None;
                workspace.corner_error = None;
                workspace.corner_limited = false;
            }
            if let Some(first) = workspace.picked_entities.first()
                && sketch.shared_vertex([*first, entity]).is_none()
            {
                crate::notices::error(app, tl!("Those edges are not connected. Choose another edge; the first edge is still selected.").to_owned());
                return true;
            }
            workspace.picked_entities.push(entity);
            if workspace.picked_entities.len() == 2 {
                app.ui.sketch.workspace = Some(workspace.clone());
                sync_corner(app);
                return true;
            } else {
                if workspace.tool == SketchTool::Fillet {
                    app.ui.status = tl!("First edge selected. Pick a connected edge or an adjacent fillet/chamfer to blend into.").to_owned();
                    app.ui.status_error = false;
                    craft::ui::runtime::access::announce(app.ctx(), app.ui.status.clone(), craft::ui::runtime::access::Politeness::Polite);
                }
                Ok(Value::Null)
            }
        }
    };
    if let Err(error) = result {
        crate::notices::error(app, error.to_string());
        return true;
    }
    workspace.hover = Some(if matches!(workspace.tool, SketchTool::Trim | SketchTool::Fillet | SketchTool::Chamfer) { raw } else { placement });
    app.ui.sketch.workspace = Some(workspace);
    true
}

fn corner_params(workspace: &Workspace) -> Value {
    let kind = if workspace.tool == SketchTool::Fillet { "fillet" } else { "chamfer" };
    let mut params = json!({"sketch":workspace.sketch,"firstEdge":workspace.picked_entities.first(),"secondEdge":workspace.picked_entities.get(1),"kind":kind,"size":workspace.corner_size});
    if let Some(edge) = workspace.chamfer_end {
        params["chamferEnd"] = json!(edge);
    }
    params
}

fn fit_corner_request(sketch: &Sketch, workspace: &mut Workspace) {
    let requested = workspace.corner_size;
    match photocraft_engine::sketch::fitted_corner_size(sketch, &corner_params(workspace)) {
        Ok(size) => {
            workspace.corner_size = size;
            workspace.corner_limited = size < requested - requested.max(1.0) * 1e-9;
            workspace.corner_error = None;
        }
        Err(error) => {
            workspace.corner_error = Some(error.to_string());
            workspace.corner_limited = false;
        }
    }
}

fn sync_corner(app: &mut PhotocraftApp) {
    if let Some(workspace) = app.ui.sketch.workspace.as_mut().filter(|w| w.picked_entities.len() == 2)
        && let Some(sketch) = app.session.active().and_then(|state| state.doc.sketches.iter().find(|sketch| sketch.id == workspace.sketch))
    {
        let limited = workspace.corner_limited;
        fit_corner_request(sketch, workspace);
        workspace.corner_limited |= limited;
    }
    let Some(workspace) = app.ui.sketch.workspace.clone().filter(|w| w.picked_entities.len() == 2) else { return };
    let params = corner_params(&workspace);
    let mut incomplete = false;
    let result = (|| {
        let state = app.session.active().ok_or_else(|| tl!("Open a document first.").to_owned())?;
        let sketch = photocraft_engine::sketch::find(&state.doc, &workspace.sketch).map_err(|error| error.to_string())?.normalised();
        photocraft_engine::sketch::proposed(&sketch, "sketch.corner", &params).map_err(|error| error.to_string())?;
        let shared =
            sketch.shared_vertex([workspace.picked_entities[0], workspace.picked_entities[1]]).and_then(|i| sketch.points.get(i)).map(|point| point.id);
        let retained =
            sketch.corners.iter().any(|corner| sketch.shared_vertex(corner.edges).and_then(|i| sketch.points.get(i)).map(|point| point.id) == shared);
        let existing = state.action_timeline.steps()[..state.action_timeline.cursor()].iter().rev().find(|step| {
            step.enabled
                && step.broken.is_none()
                && step.command.as_deref() == Some("sketch.corner")
                && step.params["sketch"] == workspace.sketch
                && step.params["chamferEnd"].as_u64() == workspace.chamfer_end
                && retained
                && (workspace.corner_step == Some(step.id) || recorded_corner_vertex(step) == shared)
        });
        if let Some(step) = existing {
            let id = step.id;
            if step.params["size"].as_f64() != Some(workspace.corner_size) || step.params["kind"] != params["kind"] {
                let mut recorded = step.params.clone();
                recorded["size"] = params["size"].clone();
                recorded["kind"] = params["kind"].clone();
                let result = app.run("actionTimeline.setParams", json!({"step":id,"params":recorded})).map_err(|error| error.to_string())?;
                if result["replay"]["complete"] == false {
                    incomplete = true;
                    crate::notices::error(app, tl!("The corner changed, but later timeline actions need repair.").to_owned());
                }
            }
            Ok(id)
        } else {
            let reply = app.run("sketch.corner", params).map_err(|error| error.to_string())?;
            incomplete = reply["actionTimeline"]["complete"] == false;
            app.session
                .active()
                .and_then(|state| {
                    state.action_timeline.steps().iter().rev().find(|step| {
                        step.command.as_deref() == Some("sketch.corner")
                            && step.params["sketch"] == workspace.sketch
                            && step.params["chamferEnd"].as_u64() == workspace.chamfer_end
                            && recorded_corner_vertex(step) == shared
                    })
                })
                .map(|step| step.id)
                .ok_or_else(|| tl!("The corner was not recorded in the timeline.").to_owned())
        }
    })();
    match result {
        Ok(step) => {
            if let Some(workspace) = app.ui.sketch.workspace.as_mut() {
                workspace.corner_step = Some(step);
                workspace.corner_error = None;
            }
            app.ui.status = if incomplete {
                tl!("The corner changed, but later timeline actions need repair.")
            } else if workspace.corner_limited {
                tl!("Corner stopped at the available boundary.")
            } else {
                tl!("Corner updated. Drag the outside arrow or edit its value; pick another pair to continue.")
            }
            .to_owned();
            app.ui.status_error = incomplete;
            craft::ui::runtime::access::announce(app.ctx(), app.ui.status.clone(), craft::ui::runtime::access::Politeness::Polite);
        }
        Err(error) => {
            if let Some(workspace) = app.ui.sketch.workspace.as_mut() {
                workspace.corner_error = Some(error.clone());
            }
            crate::notices::error(app, error);
        }
    }
    app.ctx().request_repaint();
}

fn circumcircle(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> Option<([f64; 2], f64)> {
    let ab = [b[0] - a[0], b[1] - a[1]];
    let ac = [c[0] - a[0], c[1] - a[1]];
    let divisor = 2.0 * (ab[0] * ac[1] - ab[1] * ac[0]);
    if divisor.abs() < 1e-9 {
        return None;
    }
    let ab2 = ab[0] * ab[0] + ab[1] * ab[1];
    let ac2 = ac[0] * ac[0] + ac[1] * ac[1];
    let center = [a[0] + (ac[1] * ab2 - ab[1] * ac2) / divisor, a[1] + (ab[0] * ac2 - ac[0] * ab2) / divisor];
    Some((center, (center[0] - a[0]).hypot(center[1] - a[1])))
}

fn nearest_entity(sketch: &photocraft_doc::sketch::Sketch, at: [f64; 2], reach: f64) -> Option<u64> {
    sketch
        .entities
        .iter()
        .filter_map(|entity| {
            let distance = match entity {
                photocraft_doc::sketch::SketchEntity::Line { .. } => path_distance(&photocraft_engine::sketch::entity_path(sketch, entity.id()).ok()?, at),
                photocraft_doc::sketch::SketchEntity::Circle { center, radius, .. } => {
                    let center = sketch.point(*center)?.point;
                    ((at[0] - center[0]).hypot(at[1] - center[1]) - radius).abs()
                }
                photocraft_doc::sketch::SketchEntity::Arc { from, to, center, clockwise, .. } => {
                    let start = sketch.point(*from)?.point;
                    let end = sketch.point(*to)?.point;
                    let radius = (start[0] - center[0]).hypot(start[1] - center[1]);
                    if !arc_contains(start, end, *center, *clockwise, at) {
                        return None;
                    }
                    let radial = (at[0] - center[0]).hypot(at[1] - center[1]);
                    (radial - radius).abs()
                }
            };
            (distance <= reach).then_some((entity.id(), distance))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(id, _)| id)
}

fn corner_at(sketch: &Sketch, at: [f64; 2], reach: f64) -> Option<&photocraft_doc::sketch::Corner> {
    corner_hit(sketch, at, reach).map(|(corner, _)| corner)
}

fn corner_hit(sketch: &Sketch, at: [f64; 2], reach: f64) -> Option<(&photocraft_doc::sketch::Corner, Option<u64>)> {
    sketch
        .corners
        .iter()
        .flat_map(|corner| {
            corner
                .edges
                .into_iter()
                .zip(corner.end_radii)
                .filter(|(_, radius)| *radius > 0.0)
                .map(|(edge, _)| Some(edge))
                .chain(std::iter::once(None))
                .filter_map(move |endpoint| {
                    let path = if let Some(edge) = endpoint {
                        photocraft_engine::sketch::chamfer_end_path(sketch, corner, edge)
                    } else {
                        photocraft_engine::sketch::corner_path(sketch, corner)
                    }
                    .ok()?;
                    let distance = path_distance(&path, at);
                    (distance <= reach).then_some((corner, endpoint, distance))
                })
        })
        .min_by(|a, b| a.2.total_cmp(&b.2).then_with(|| a.1.is_none().cmp(&b.1.is_none())))
        .map(|(corner, endpoint, _)| (corner, endpoint))
}

fn chamfer_end_pick<'a>(sketch: &'a Sketch, workspace: &Workspace, at: [f64; 2], reach: f64) -> Option<(&'a photocraft_doc::sketch::Corner, u64)> {
    if workspace.tool != SketchTool::Fillet {
        return None;
    }
    let [first] = workspace.picked_entities.as_slice() else { return None };
    let corner = corner_at(sketch, at, reach)?;
    (corner.kind == photocraft_doc::sketch::CornerKind::Chamfer && corner.edges.contains(first)).then_some((corner, *first))
}

fn blending_edge(sketch: &Sketch, workspace: &Workspace, at: [f64; 2], reach: f64) -> Option<u64> {
    if workspace.tool != SketchTool::Fillet {
        return None;
    }
    let [first] = workspace.picked_entities.as_slice() else { return None };
    let corner = corner_at(sketch, at, reach)?;
    if corner.edges.contains(first) {
        return (corner.kind == photocraft_doc::sketch::CornerKind::Chamfer).then(|| corner.edges[usize::from(corner.edges[0] == *first)]);
    }
    let treated_vertex = sketch.shared_vertex(corner.edges)?;
    let mut adjacent = corner.edges.into_iter().filter(|edge| sketch.shared_vertex([*first, *edge]).is_some_and(|vertex| vertex != treated_vertex));
    let edge = adjacent.next()?;
    adjacent.next().is_none().then_some(edge)
}

fn profile_contains(sketch: &Sketch, at: [f64; 2]) -> bool {
    let Ok(path) = photocraft_engine::sketch::path(sketch) else { return false };
    path_contains(&path, at)
}

fn path_contains(path: &photocraft_doc::Path, at: [f64; 2]) -> bool {
    let mut region = BezPath::new();
    for subpath in &path.subpaths {
        let Some(first) = subpath.knots.first() else { continue };
        region.move_to((first.anchor.x, first.anchor.y));
        for segment in subpath.segments() {
            region.curve_to((segment[1].x, segment[1].y), (segment[2].x, segment[2].y), (segment[3].x, segment[3].y));
        }
        region.close_path();
    }
    // Sketch selections join their contours with the even-odd fill rule.
    region.winding(Point::new(at[0], at[1])).rem_euclid(2) != 0
}

fn text_at(sketch: &Sketch, at: [f64; 2], reach: f64) -> Option<&SketchText> {
    sketch.texts.iter().rev().find(|text| path_contains(&text.outline, at) || path_distance(&text.outline, at) <= reach)
}

pub(crate) fn access(app: &PhotocraftApp) -> Option<ToolAccess> {
    let workspace = active_workspace(app).filter(|workspace| workspace.tool == SketchTool::Text)?;
    let sketch = app.session.active()?.doc.sketches.iter().find(|sketch| sketch.id == workspace.sketch)?;
    let text = sketch.texts.iter().find(|text| Some(text.id) == workspace.text.id)?;
    let (x0, y0, x1, y1) = text.outline.control_bounds()?;
    Some(
        ToolAccess::new(crate::i18n::fmt(tl!("{text} (Sketch text)"), &[("text", &text.text)]))
            .value(crate::i18n::fmt(tl!("{font} {style}, {size} px"), &[("font", &text.font), ("style", &text.style), ("size", &text.size.to_string())]))
            .description(tl!("Editable text outlines. Use Sketch Properties to change the wording, font, size or position."))
            .bounds(craft::behavior::kurbo::Rect::new(x0, y0, x1, y1)),
    )
}

fn path_distance(path: &photocraft_doc::Path, at: [f64; 2]) -> f64 {
    photocraft_vector::flatten_path(path, 0.1)
        .iter()
        .flat_map(|line| line.pts.windows(2))
        .map(|pair| {
            let [(ax, ay), (bx, by)] = [pair[0], pair[1]];
            let (dx, dy) = (bx - ax, by - ay);
            let length = dx * dx + dy * dy;
            let t = if length > 1e-12 { (((at[0] - ax) * dx + (at[1] - ay) * dy) / length).clamp(0.0, 1.0) } else { 0.0 };
            (at[0] - ax - t * dx).hypot(at[1] - ay - t * dy)
        })
        .fold(f64::INFINITY, f64::min)
}

fn arc_contains(start: [f64; 2], end: [f64; 2], center: [f64; 2], clockwise: bool, at: [f64; 2]) -> bool {
    let positive_angle = |point: [f64; 2]| {
        let angle = (point[1] - center[1]).atan2(point[0] - center[0]);
        if angle < 0.0 { angle + std::f64::consts::TAU } else { angle }
    };
    let start = positive_angle(start);
    let end = positive_angle(end);
    let at = positive_angle(at);
    if clockwise {
        (at - start).rem_euclid(std::f64::consts::TAU) <= (end - start).rem_euclid(std::f64::consts::TAU)
    } else {
        (start - at).rem_euclid(std::f64::consts::TAU) <= (start - end).rem_euclid(std::f64::consts::TAU)
    }
}

pub(crate) fn paint(app: &PhotocraftApp, draw: &Draw<'_>, cx: &ToolContext<'_>) {
    paint_visible(app, draw, cx);
    if let Some(workspace) = active_workspace(app)
        && let Some(state) = app.session.active()
        && let Ok(sketch) = photocraft_engine::sketch::find(&state.doc, &workspace.sketch).map(Sketch::normalised)
    {
        let (Some(space), Some(style)) = (cx.space(), cx.style()) else { return };
        let screen = |p: [f64; 2]| space.view.to_screen(Point::new(p[0], p[1]));
        let ink = StrokeColor::Theme(style.color(style.tokens.color.overlay.stroke));
        let halo = StrokeColor::Theme(style.color(style.tokens.color.overlay.halo));
        let picked_ink = StrokeColor::Data(DataColor::new(egui::Color32::from_rgb(174, 76, 238)));
        let preview = workspace_preview(&sketch, workspace);
        let shown = preview.as_ref().unwrap_or(&sketch);
        let inline = workspace.text.inline.then(|| {
            let mut shown = shown.clone();
            shown.texts.retain(|text| Some(text.id) != workspace.text.id);
            if let Some(text) = &workspace.text.preview {
                shown.texts.push(text.as_ref().clone());
            }
            shown
        });
        let shown = inline.as_ref().unwrap_or(shown);
        let whole = workspace.tool == SketchTool::Move && workspace.variant == SketchVariant::WholeSketch;
        if let Ok(path) = workspace_path(shown) {
            paint_path(path, draw, cx, halo, ink, whole);
        }
        for entity in workspace.picked_entities.iter().chain(workspace.hovered_entity.iter()).filter(|_| !whole) {
            let path = if workspace.tool == SketchTool::Trim {
                workspace.hover.and_then(|at| photocraft_engine::sketch::trim_path(shown, *entity, at).ok())
            } else {
                photocraft_engine::sketch::entity_path(shown, *entity).ok()
            };
            if let Some(path) = path {
                paint_path(path, draw, cx, halo, picked_ink, false);
            }
        }
        for corner in &shown.corners {
            if !whole && corner.edges.iter().all(|edge| workspace.picked_entities.contains(edge)) {
                let path = if let Some(edge) = workspace.chamfer_end {
                    photocraft_engine::sketch::chamfer_end_path(shown, corner, edge)
                } else {
                    photocraft_engine::sketch::corner_path(shown, corner)
                };
                if let Ok(path) = path {
                    paint_path(path, draw, cx, halo, picked_ink, false);
                }
            }
        }
        if workspace.tool == SketchTool::Text
            && let Some(text) = shown.texts.iter().find(|text| Some(text.id) == workspace.text.id)
        {
            paint_path(text.outline.clone(), draw, cx, halo, picked_ink, false);
        }
        for point in &shown.points {
            if whole
                || shown
                    .corners
                    .iter()
                    .any(|corner| shown.shared_vertex(corner.edges).and_then(|at| shown.points.get(at)).is_some_and(|vertex| vertex.id == point.id))
            {
                continue;
            }
            let p = screen(point.point);
            let joining = workspace.picked_point.is_some_and(|id| shown.point(id).is_none()) && workspace.hover == Some(point.point);
            let r = if workspace.picked_point == Some(point.id) || joining { 6.0 } else { 3.0 };
            let marker = PaintShape::Polygon(vec![egui::pos2(p.x - r, p.y), egui::pos2(p.x, p.y - r), egui::pos2(p.x + r, p.y), egui::pos2(p.x, p.y + r)]);
            draw.stroke(&marker, StrokeWidth::Thick, halo);
            draw.stroke(&marker, StrokeWidth::Hairline, ink);
        }
        if matches!(workspace.tool, SketchTool::Move)
            && workspace.dragged_entity.is_some()
            && let Some(cursor) = workspace.hover
        {
            let p = screen(cursor);
            draw.stroke(
                &PaintShape::Polygon(vec![egui::pos2(p.x - 7.0, p.y), egui::pos2(p.x, p.y - 7.0), egui::pos2(p.x + 7.0, p.y), egui::pos2(p.x, p.y + 7.0)]),
                StrokeWidth::Medium,
                picked_ink,
            );
        }
        return;
    }
    let Some((_, command, params)) = editing(app) else { return };
    let Some(st) = app.session.active() else { return };
    let Some(id) = params["sketch"].as_str() else { return };
    let Ok(sketch) = photocraft_engine::sketch::find(&st.doc, id) else { return };
    let (Some(space), Some(style)) = (cx.space(), cx.style()) else { return };
    let screen = |p: [f64; 2]| space.view.to_screen(Point::new(p[0], p[1]));
    let ink = StrokeColor::Theme(style.color(style.tokens.color.overlay.stroke));
    let halo = StrokeColor::Theme(style.color(style.tokens.color.overlay.halo));
    let proposed = photocraft_engine::sketch::proposed(sketch, &command, &params);
    let shown = proposed.as_ref().unwrap_or(sketch);
    if let Ok(path) = photocraft_engine::sketch::path(shown) {
        for line in photocraft_vector::flatten_path(&path, 0.1) {
            let shape = PaintShape::Polygon(line.pts.into_iter().map(|(x, y)| screen([x, y])).collect());
            draw.stroke(&shape, StrokeWidth::Thick, halo);
            draw.stroke(&shape, StrokeWidth::Hairline, ink);
        }
    }
    paint_marks(shown, &params, draw, cx);
}

fn move_delta(workspace: &Workspace) -> [f64; 2] {
    match (workspace.drag_start, workspace.hover) {
        (Some(start), Some(hover)) => [workspace.move_offset[0] + hover[0] - start[0], workspace.move_offset[1] + hover[1] - start[1]],
        _ => workspace.move_offset,
    }
}

fn workspace_preview(sketch: &Sketch, workspace: &Workspace) -> Option<Sketch> {
    if workspace.tool == SketchTool::Move && workspace.variant == SketchVariant::WholeSketch {
        return photocraft_engine::sketch::translated(sketch, move_delta(workspace)).ok();
    }
    if matches!(workspace.tool, SketchTool::Fillet | SketchTool::Chamfer) && workspace.picked_entities.len() == 2 {
        return photocraft_engine::sketch::proposed(sketch, "sketch.corner", &corner_params(workspace)).ok();
    }
    let hover = workspace.hover?;
    if matches!(workspace.tool, SketchTool::Line | SketchTool::Rectangle | SketchTool::Circle) && workspace.points.is_empty() {
        return None;
    }
    let params = match workspace.tool {
        SketchTool::Line => json!({"sketch":workspace.sketch,"from":workspace.points[0],"to":hover}),
        SketchTool::Rectangle if workspace.variant == SketchVariant::Center => {
            let from = [2.0 * workspace.points[0][0] - hover[0], 2.0 * workspace.points[0][1] - hover[1]];
            json!({"sketch":workspace.sketch,"from":from,"to":hover})
        }
        SketchTool::Rectangle => json!({"sketch":workspace.sketch,"from":workspace.points[0],"to":hover}),
        SketchTool::Circle if workspace.variant == SketchVariant::Diameter => {
            let from = workspace.points[0];
            let center = [(from[0] + hover[0]) / 2.0, (from[1] + hover[1]) / 2.0];
            json!({"sketch":workspace.sketch,"center":center,"radius":(from[0]-hover[0]).hypot(from[1]-hover[1]) / 2.0})
        }
        SketchTool::Circle if workspace.variant == SketchVariant::ThreePoint && workspace.points.len() == 2 => {
            let (center, radius) = circumcircle(workspace.points[0], workspace.points[1], hover)?;
            json!({"sketch":workspace.sketch,"center":center,"radius":radius})
        }
        SketchTool::Circle if workspace.variant == SketchVariant::ThreePoint => return None,
        SketchTool::Circle => {
            let center = workspace.points[0];
            json!({"sketch":workspace.sketch,"center":center,"radius":(center[0]-hover[0]).hypot(center[1]-hover[1])})
        }
        SketchTool::Arc if workspace.points.len() == 2 && workspace.variant == SketchVariant::Center => {
            json!({"sketch":workspace.sketch,"center":workspace.points[0],"from":workspace.points[1],"to":hover,"clockwise":true})
        }
        SketchTool::Arc if workspace.points.len() == 2 => {
            json!({"sketch":workspace.sketch,"from":workspace.points[0],"middle":workspace.points[1],"to":hover})
        }
        SketchTool::Move if workspace.picked_point.is_some() => {
            json!({"sketch":workspace.sketch,"point":workspace.picked_point?,"x":hover[0],"y":hover[1]})
        }
        SketchTool::Move => {
            let start = workspace.drag_start?;
            json!({"sketch":workspace.sketch,"entity":workspace.dragged_entity?,"dx":hover[0]-start[0],"dy":hover[1]-start[1]})
        }
        SketchTool::Fillet | SketchTool::Chamfer => {
            if workspace.picked_entities.len() == 1
                && let Some((corner, edge)) = chamfer_end_pick(sketch, workspace, hover, 8.0)
            {
                return photocraft_engine::sketch::proposed(sketch, "sketch.corner",
                    &json!({"sketch":workspace.sketch,"firstEdge":corner.edges[0],"secondEdge":corner.edges[1],"kind":"fillet","size":workspace.corner_size,"chamferEnd":edge})).ok();
            }
            let (first, second) = match workspace.picked_entities.as_slice() {
                [first] => (*first, blending_edge(sketch, workspace, hover, 8.0).or_else(|| nearest_entity(sketch, hover, 8.0))?),
                [first, second] => (*first, *second),
                _ => return None,
            };
            json!({
                "sketch": workspace.sketch,
                "firstEdge": first,
                "secondEdge": second,
                "kind": if workspace.tool == SketchTool::Fillet {"fillet"} else {"chamfer"},
                "size": workspace.corner_size
            })
        }
        _ => return None,
    };
    let command = match workspace.tool {
        SketchTool::Line => "sketch.line",
        SketchTool::Rectangle => "sketch.rectangle",
        SketchTool::Circle => "sketch.circle",
        SketchTool::Arc => "sketch.arc",
        SketchTool::Fillet | SketchTool::Chamfer => "sketch.corner",
        SketchTool::Move if workspace.picked_point.is_some() => "sketch.movePoint",
        SketchTool::Move => "sketch.moveEntity",
        SketchTool::Trim | SketchTool::Text => return None,
    };
    photocraft_engine::sketch::proposed(sketch, command, &params).ok()
}

/// The workspace draws closed profiles with their committed corner treatments. Open chains are
/// still visible as construction geometry while the user is drawing them.
fn workspace_path(sketch: &Sketch) -> std::result::Result<photocraft_doc::Path, String> {
    // Keep invalid profiles editable; Properties reports why the evaluated profile is unavailable.
    photocraft_engine::sketch::outline(sketch).or_else(|_| photocraft_engine::sketch::display_path(sketch))
}

fn paint_path(path: photocraft_doc::Path, draw: &Draw<'_>, cx: &ToolContext<'_>, halo: StrokeColor, ink: StrokeColor, selected: bool) {
    let Some(space) = cx.space() else { return };
    let screen = |p: (f64, f64)| space.view.to_screen(Point::new(p.0, p.1));
    for line in photocraft_vector::flatten_path(&path, 0.1) {
        if line.closed && line.pts.len() >= 3 {
            // The outline supplies antialiasing; don't inset the densely sampled concave fill.
            draw.data_fill_tiled(
                &[line.pts.iter().copied().map(screen).collect()],
                DataColor::new(egui::Color32::from_rgba_unmultiplied(70, 145, 255, if selected { 52 } else { 28 })),
            );
        }
        let shape = sketch_shape(line.closed, line.pts.into_iter().map(screen).collect());
        draw.stroke(&shape, StrokeWidth::Thick, halo);
        draw.stroke(&shape, if selected { StrokeWidth::Medium } else { StrokeWidth::Hairline }, ink);
    }
}

fn sketch_shape(closed: bool, points: Vec<egui::Pos2>) -> PaintShape {
    if closed && points.len() >= 3 { PaintShape::Polygon(points) } else { PaintShape::Path(points) }
}

pub(crate) fn paint_browsed(app: &PhotocraftApp, draw: &Draw<'_>, cx: &ToolContext<'_>) {
    if app.dialog_open() {
        return;
    }
    if active_workspace(app).is_some() {
        paint(app, draw, cx);
        return;
    }
    paint_visible(app, draw, cx);
    if let Some((sketch, params)) = crate::panels::action_timeline::selected_sketch(app) {
        paint_marks(&sketch, &params, draw, cx);
    }
}

fn paint_visible(app: &PhotocraftApp, draw: &Draw<'_>, cx: &ToolContext<'_>) {
    let (Some(state), Some(style)) = (app.session.active(), cx.style()) else { return };
    let ink = StrokeColor::Theme(style.color(style.tokens.color.overlay.stroke));
    let halo = StrokeColor::Theme(style.color(style.tokens.color.overlay.halo));
    for sketch in &state.doc.sketches {
        let editing = app.ui.sketch.workspace.as_ref().is_some_and(|workspace| workspace.document == state.doc.id.0 && workspace.sketch == sketch.id);
        if sketch.visible
            && !editing
            && let Ok(path) = workspace_path(sketch)
        {
            paint_path(path, draw, cx, halo, ink, false);
        }
    }
}

fn paint_marks(sketch: &Sketch, params: &Value, draw: &Draw<'_>, cx: &ToolContext<'_>) {
    let sketch = sketch.normalised();
    let (Some(space), Some(style)) = (cx.space(), cx.style()) else { return };
    let screen = |p: [f64; 2]| space.view.to_screen(Point::new(p[0], p[1]));
    let ink = StrokeColor::Theme(style.color(style.tokens.color.overlay.stroke));
    let halo = StrokeColor::Theme(style.color(style.tokens.color.overlay.halo));
    let a = params["firstEdge"].as_u64().unwrap_or(0);
    let b = params["secondEdge"].as_u64().unwrap_or(0);
    let common = sketch.shared_vertex([a, b]);
    for entity in &sketch.entities {
        if entity.id() == a || entity.id() == b {
            let mut selected = sketch.clone();
            selected.entities = vec![entity.clone()];
            if let Ok(path) = photocraft_engine::sketch::display_path(&selected) {
                for line in photocraft_vector::flatten_path(&path, 0.1) {
                    let line = sketch_shape(line.closed, line.pts.into_iter().map(|(x, y)| screen([x, y])).collect());
                    draw.stroke(&line, StrokeWidth::Medium, ink);
                }
            }
        }
    }
    for (i, v) in sketch.points.iter().enumerate() {
        if common == Some(i) || params.get("vertex").is_some() {
            let p = screen(v.point);
            let r = if common == Some(i) || params["vertex"].as_u64() == Some(v.id) { 6.0 } else { 3.0 };
            let marker = PaintShape::Polygon(vec![egui::pos2(p.x - r, p.y), egui::pos2(p.x, p.y - r), egui::pos2(p.x + r, p.y), egui::pos2(p.x, p.y + r)]);
            draw.stroke(&marker, StrokeWidth::Thick, halo);
            draw.stroke(&marker, StrokeWidth::Hairline, ink);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::framework::BuildApp as _;
    use egui::accesskit::Role;
    use egui_kittest::{
        Harness,
        kittest::{NodeT as _, Queryable},
    };

    #[test]
    fn escape_and_right_click_cancel_drawing_without_erasing_completed_geometry() {
        for right_click in [false, true] {
            for tool in [SketchTool::Line, SketchTool::Rectangle, SketchTool::Text] {
                let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
                app.background_jobs = false;
                app.run("file.new", json!({"width":300,"height":240})).unwrap();
                start_new(&mut app);
                app.run("sketch.line", json!({"sketch":"Sketch 1","from":[20,20],"to":[90,20]})).unwrap();
                let before = app.session.active().unwrap().doc.clone();
                let history = app.session.active().unwrap().history.current_id();
                app.ui.sketch.workspace.as_mut().unwrap().tool = tool;
                let at = [50.0, 100.0];
                crate::canvas::testing::clear_of_dialogs(&mut app, at);
                crate::canvas::testing::click(&mut app, at, egui::Modifiers::NONE);
                if right_click {
                    crate::canvas::testing::secondary_click(&mut app, at, egui::Modifiers::NONE);
                } else {
                    crate::canvas::testing::key(&mut app, egui::Key::Escape, egui::Modifiers::NONE);
                }
                let workspace = app.ui.sketch.workspace.as_ref().unwrap();
                assert_eq!(workspace.tool, SketchTool::Move, "{tool:?}, right click: {right_click}");
                assert!(workspace.points.is_empty() && workspace.picked_entities.is_empty() && !workspace.text.inline);
                crate::canvas::testing::click(&mut app, [80.0, 140.0], egui::Modifiers::NONE);
                assert_eq!(app.session.active().unwrap().doc, before, "the next click selects instead of drawing");
                assert_eq!(app.session.active().unwrap().history.current_id(), history);
                assert!(app.ui.canvas_tool_menu.is_none(), "right click cancels instead of opening the unrelated tool menu");
            }
        }
    }

    #[test]
    fn sketch_text_click_and_type_previews_outlines_and_commits_one_undoable_source() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.background_jobs = false;
        app.run("file.new", json!({"width":300,"height":240})).unwrap();
        start_new(&mut app);
        app.ui.sketch.workspace.as_mut().unwrap().tool = SketchTool::Text;
        crate::canvas::testing::clear_of_dialogs(&mut app, [50.0, 100.0]);
        crate::canvas::testing::click(&mut app, [50.0, 100.0], egui::Modifiers::NONE);
        let context = app.ctx().clone();
        let mut h = Harness::builder().with_context(context).with_size(egui::vec2(1200.0, 900.0)).build_app(
            |ui, app| {
                options_bar(app, ui);
                egui::CentralPanel::default().show(ui, |ui| crate::canvas::testing::document_area(app, ui));
                properties(app, ui);
            },
            app,
        );
        h.run_steps(4);
        assert!(h.get_by_role_and_label(Role::MultilineTextInput, "Sketch text editor").is_focused());
        assert!(h.query_by_role_and_label(Role::Window, "Sketch Properties").is_some());
        let draft = &h.state().ui.sketch.workspace.as_ref().unwrap().text;
        let layout = photocraft_engine::sketch_text::layout(&draft.params("Sketch 1"), None).unwrap();
        let (_, top, bottom) = layout.caret(0);
        assert!(bottom > top, "empty text has a visible insertion caret using real font metrics");
        let count = h.state().session.active().unwrap().action_timeline.steps().len();
        h.event(egui::Event::Text("OA".into()));
        h.run_steps(3);
        let draft = &h.state().ui.sketch.workspace.as_ref().unwrap().text;
        assert_eq!(draft.content, "OA");
        let outline = draft.preview.as_ref().unwrap().outline.clone();
        assert!(outline.subpaths.len() > 2, "typing produces live outlines with counters");
        assert!(h.state().session.active().unwrap().doc.sketches[0].texts.is_empty(), "the editor has not committed a recipe yet");
        h.state_mut().run("edit.undo", json!({})).unwrap();
        h.run_steps(2);
        assert!(h.state().ui.sketch.workspace.as_ref().unwrap().text.content.is_empty());
        assert_eq!(h.state().session.active().unwrap().action_timeline.steps().len(), count);
        h.state_mut().run("edit.redo", json!({})).unwrap();
        h.run_steps(2);
        h.get_by_role_and_label(Role::SpinButton, "Font size").focus();
        h.run_steps(1);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text("72".into()));
        h.run_steps(1);
        h.key_press(egui::Key::Tab);
        h.run_steps(3);
        assert_ne!(h.state().ui.sketch.workspace.as_ref().unwrap().text.preview.as_ref().unwrap().outline, outline, "properties update the canvas preview");
        let background = crate::canvas::testing::to_screen(h.state(), [250.0, 200.0]);
        h.event(egui::Event::PointerMoved(background));
        h.event(egui::Event::PointerButton { pos: background, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
        h.event(egui::Event::PointerButton { pos: background, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
        h.run_steps(4);
        assert!(!h.state().ui.status_error, "{}", h.state().ui.status);
        assert_eq!(h.state().session.active().unwrap().doc.sketches[0].texts[0].text, "OA");
        assert_eq!(h.state().session.active().unwrap().action_timeline.steps().len(), count + 1);
        let draft = &h.state().ui.sketch.workspace.as_ref().unwrap().text;
        assert!(!draft.inline && draft.id.is_some(), "the finishing click must not start another insertion");
        let before = h.state().session.active().unwrap().doc.clone();
        let history = h.state().session.active().unwrap().history.current_id();
        let id = before.sketches[0].texts[0].id;
        load_text(h.state_mut(), id, None).unwrap();
        text_editor::begin(&mut h.state_mut().ui.sketch.workspace.as_mut().unwrap().text, None);
        h.run_steps(4);
        h.event(egui::Event::Text("O".into()));
        h.run_steps(3);
        assert_eq!(h.state().ui.sketch.workspace.as_ref().unwrap().text.content, "O");
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        assert_eq!(h.state().ui.sketch.workspace.as_ref().unwrap().tool, SketchTool::Move);
        assert_eq!(h.state().session.active().unwrap().doc, before, "Escape discards the edited preview, not the retained source");
        assert_eq!(h.state().session.active().unwrap().history.current_id(), history);
        h.state_mut().run("edit.undo", json!({})).unwrap();
        assert!(h.state().session.active().unwrap().doc.sketches[0].texts.is_empty(), "one document Undo removes the committed insertion");
    }

    #[test]
    fn rounded_concave_sketch_fill_has_uniform_opacity_without_an_internal_feather_ring() {
        fn meshes<'a>(shape: &'a egui::Shape, output: &mut Vec<&'a egui::epaint::Mesh>) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| meshes(shape, output)),
                egui::Shape::PaintChunk(shapes) => shapes.iter().for_each(|clipped| meshes(&clipped.shape, output)),
                egui::Shape::Mesh(mesh) => output.push(mesh),
                _ => {}
            }
        }
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.background_jobs = false;
        app.run("file.new", json!({"width":320,"height":300})).unwrap();
        start_new(&mut app);
        let points = [[30, 30], [290, 30], [290, 150], [180, 150], [180, 270], [30, 270], [30, 30]];
        for edge in points.windows(2) {
            app.run("sketch.line", json!({"sketch":"Sketch 1","from":edge[0],"to":edge[1]})).unwrap();
        }
        app.run("sketch.corner", json!({"sketch":"Sketch 1","firstEdge":3,"secondEdge":4,"kind":"fillet","size":80})).unwrap();
        let mut h = Harness::builder().with_size(egui::vec2(900.0, 700.0)).build_app(
            |ui, app| {
                egui::CentralPanel::default().show(ui, |ui| crate::canvas::testing::document_area(app, ui));
            },
            app,
        );
        h.run_steps(4);
        let mut painted = Vec::new();
        for clipped in &h.output().shapes {
            meshes(&clipped.shape, &mut painted);
        }
        let fill = egui::Color32::from_rgba_unmultiplied(70, 145, 255, 28);
        let fills: Vec<_> = painted.into_iter().filter(|mesh| mesh.vertices.iter().any(|vertex| vertex.color == fill)).collect();
        assert!(!fills.is_empty(), "the concave rounded profile is filled");
        for mesh in fills {
            assert!(
                mesh.vertices.iter().all(|vertex| vertex.color == fill),
                "the translucent interior must not contain transparent inset vertices that create diagonal speckles"
            );
            assert!(!mesh.indices.is_empty());
        }
    }

    #[test]
    fn sketch_text_can_be_placed_and_updated_by_keyboard_without_baking_pixels_or_an_extra_recipe() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.background_jobs = false;
        app.run("file.new", json!({"width":260,"height":180,"background":"white"})).unwrap();
        start_new(&mut app);
        let layer = app.session.active().unwrap().active_layer.unwrap();
        let before = app.session.active().unwrap().doc.layer(layer).unwrap().clone();
        let mut h = Harness::builder().with_size(egui::vec2(1200.0, 900.0)).build_app(
            |ui, app| {
                options_bar(app, ui);
                egui::CentralPanel::default().show(ui, |ui| crate::canvas::testing::document_area(app, ui));
                properties(app, ui);
            },
            app,
        );
        h.run_steps(4);
        h.get_by_role_and_label(Role::Button, "Text").focus();
        h.run_steps(1);
        h.key_press(egui::Key::Enter);
        h.run_steps(4);
        h.get_by_role_and_label(Role::TextInput, "Text").focus();
        h.run_steps(1);
        h.event(egui::Event::Text("OA".into()));
        h.run_steps(2);
        for (label, text) in [("Font size", "64"), ("Baseline X", "20"), ("Baseline Y", "110")] {
            h.get_by_role_and_label(Role::SpinButton, label).focus();
            h.run_steps(1);
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
            h.event(egui::Event::Text(text.into()));
            h.run_steps(1);
            h.key_press(egui::Key::Tab);
            h.run_steps(2);
        }
        h.get_by_role_and_label(Role::Button, "Place Text").focus();
        h.run_steps(1);
        h.key_press(egui::Key::Enter);
        h.run_steps(5);
        assert!(!h.state().ui.status_error, "{}", h.state().ui.status);
        let state = h.state().session.active().unwrap();
        let text = &state.doc.sketches[0].texts[0];
        let id = text.id;
        let outline = text.outline.clone();
        assert_eq!(text.text, "OA");
        assert!(text.outline.subpaths.len() > 2, "letter counters remain separate closed contours");
        let count = state.action_timeline.steps().len();
        assert_eq!(state.doc.layer(layer).unwrap(), &before, "placing text creates geometry, not painted pixels");
        assert!(h.query_all_by_role(Role::GraphicsObject).any(|node| node.accesskit_node().label().is_some_and(|label| label.starts_with("OA"))));
        h.get_by_role_and_label(Role::TextInput, "Text").focus();
        h.run_steps(1);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text("OO".into()));
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, "Update Text").focus();
        h.run_steps(1);
        h.key_press(egui::Key::Enter);
        h.run_steps(5);
        assert!(!h.state().ui.status_error, "{}", h.state().ui.status);
        let state = h.state().session.active().unwrap();
        assert_eq!(state.doc.sketches[0].texts[0].id, id);
        assert_eq!(state.doc.sketches[0].texts[0].text, "OO");
        assert_ne!(state.doc.sketches[0].texts[0].outline, outline);
        assert_eq!(state.action_timeline.steps().len(), count);
        assert_eq!(state.doc.layer(layer).unwrap(), &before);
        h.state_mut().run("edit.undo", json!({})).unwrap();
        h.run_steps(4);
        assert_eq!(h.state().session.active().unwrap().doc.sketches[0].texts[0].text, "OA");
        assert_eq!(h.get_by_role_and_label(Role::TextInput, "Text").accesskit_node().value().as_deref(), Some("OA"));
        h.state_mut().run("edit.undo", json!({})).unwrap();
        h.run_steps(4);
        assert!(h.state().session.active().unwrap().doc.sketches[0].texts.is_empty());
        assert!(h.state().ui.sketch.workspace.as_ref().unwrap().text.id.is_none());
        assert!(h.query_by_role_and_label(Role::Button, "Place Text").is_some());
    }

    #[test]
    fn editing_an_earlier_text_recipe_keeps_its_source_when_later_updates_or_deletion_hide_it() {
        for deleted in [false, true] {
            let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
            app.background_jobs = false;
            app.run("file.new", json!({"width":260,"height":180})).unwrap();
            start_new(&mut app);
            let reply = app
                .run("sketch.text", json!({"sketch":"Sketch 1","text":"OA","font":photocraft_text::fonts::DEFAULT_FAMILY,"size":64,"x":20,"y":110}))
                .unwrap();
            let id = reply["textId"].as_u64().unwrap();
            let original = app.session.active().unwrap().action_timeline.steps().last().unwrap().clone();
            app.run(
                "sketch.text",
                json!({"sketch":"Sketch 1","textId":id,"text":"OO","font":photocraft_text::fonts::DEFAULT_FAMILY,"size":48,"x":120,"y":110}),
            )
            .unwrap();
            if deleted {
                app.run("sketch.deleteText", json!({"sketch":"Sketch 1","textId":id})).unwrap();
            }
            let count = app.session.active().unwrap().action_timeline.steps().len();
            edit_text(&mut app, &original);
            refresh_text_draft(&mut app);
            let draft = &mut app.ui.sketch.workspace.as_mut().unwrap().text;
            assert_eq!(draft.content, "OA");
            draft.content = "AA".into();
            sync_text(&mut app);
            assert!(!app.ui.status_error, "{}", app.ui.status);
            refresh_text_draft(&mut app);
            let draft = &app.ui.sketch.workspace.as_ref().unwrap().text;
            assert_eq!(draft.content, "AA");
            assert_eq!(draft.step, Some(original.id));
            let state = app.session.active().unwrap();
            assert_eq!(state.action_timeline.steps().len(), count);
            if deleted {
                assert!(state.doc.sketches[0].texts.is_empty());
            } else {
                assert_eq!(state.doc.sketches[0].texts[0].text, "OO");
            }
            app.run("edit.undo", json!({})).unwrap();
            refresh_text_draft(&mut app);
            assert_eq!(app.ui.sketch.workspace.as_ref().unwrap().text.content, "OA");
        }
    }

    #[test]
    fn clicking_sketch_text_from_whole_move_selects_its_source_without_moving_or_adding_history() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.background_jobs = false;
        app.run("file.new", json!({"width":260,"height":180})).unwrap();
        start_new(&mut app);
        app.run("sketch.text", json!({"sketch":"Sketch 1","text":"OA","font":photocraft_text::fonts::DEFAULT_FAMILY,"size":64,"x":20,"y":110})).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        let history = app.session.active().unwrap().history.current_id();
        let text = &before.sketches[0].texts[0];
        let curve = photocraft_vector::flatten_path(&text.outline, 0.1);
        let at = [curve[0].pts[0].0, curve[0].pts[0].1];
        let workspace = app.ui.sketch.workspace.as_mut().unwrap();
        workspace.tool = SketchTool::Move;
        workspace.variant = SketchVariant::WholeSketch;
        crate::canvas::testing::clear_of_dialogs(&mut app, at);
        crate::canvas::testing::click(&mut app, at, egui::Modifiers::NONE);
        assert_eq!(app.session.active().unwrap().doc, before);
        assert_eq!(app.session.active().unwrap().history.current_id(), history);
        let workspace = app.ui.sketch.workspace.as_ref().unwrap();
        assert_eq!(workspace.tool, SketchTool::Text);
        assert_eq!(workspace.text.id, Some(text.id));
        assert_eq!(workspace.text.content, text.text);
        assert_eq!(workspace.text.font, text.font);
        let mut h = Harness::builder().with_context(app.ctx().clone()).with_size(egui::vec2(1200.0, 900.0)).build_ui_state(|ui, app| properties(app, ui), app);
        h.run_steps(4);
        assert!(h.state().ui.sketch.workspace.as_ref().unwrap().text.inline);
        h.get_by_role_and_label(Role::Button, "Delete Text").focus();
        h.run_steps(1);
        h.key_press(egui::Key::Enter);
        h.run_steps(4);
        assert!(!h.state().ui.status_error, "{}", h.state().ui.status);
        assert!(h.state().session.active().unwrap().doc.sketches[0].texts.is_empty());
        h.state_mut().run("edit.undo", json!({})).unwrap();
        assert_eq!(h.state().session.active().unwrap().doc, before);
    }

    #[test]
    fn open_sketch_lines_use_a_drawable_path_instead_of_a_polygon() {
        assert!(matches!(sketch_shape(false, vec![egui::pos2(1.0, 1.0), egui::pos2(2.0, 2.0)]), PaintShape::Path(_)));
        assert!(matches!(sketch_shape(true, vec![egui::pos2(1.0, 1.0), egui::pos2(2.0, 2.0)]), PaintShape::Path(_)));
        assert!(matches!(sketch_shape(true, vec![egui::pos2(0.0, 0.0), egui::pos2(2.0, 0.0), egui::pos2(1.0, 2.0)]), PaintShape::Polygon(_)));
    }

    #[test]
    fn committed_corner_uses_the_evaluated_workspace_outline() {
        let mut sketch = Sketch {
            id: "Outline".into(),
            name: String::new(),
            visible: false,
            points: Vec::new(),
            entities: Vec::new(),
            vertices: Vec::new(),
            corners: Vec::new(),
            texts: Vec::new(),
            text_id_high_water: 0,
        };
        let params = json!({"sketch":"Outline","from":[10,10],"to":[90,90]});
        sketch = photocraft_engine::sketch::proposed(&sketch, "sketch.rectangle", &params).unwrap();
        sketch =
            photocraft_engine::sketch::proposed(&sketch, "sketch.corner", &json!({"sketch":"Outline","firstEdge":3,"secondEdge":4,"kind":"chamfer","size":10}))
                .unwrap();
        let shown = workspace_path(&sketch).unwrap();
        assert_eq!(shown.subpaths.len(), 1);
        assert!(shown.subpaths[0].knots.len() >= 5, "the evaluated chamfer replaces the sharp corner immediately");
        let points = photocraft_vector::flatten_path(&shown, 0.01)[0].pts.clone();
        assert!(
            points.iter().all(|point| (point.0 - 10.0).hypot(point.1 - 90.0) > 0.01),
            "the treated rectangle no longer passes through its original bottom-left vertex"
        );
    }

    #[test]
    fn canvas_fillet_commits_and_the_workspace_uses_the_evaluated_path() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.background_jobs = false;
        app.run("file.new", json!({"width":200,"height":200,"background":"white"})).unwrap();
        start_new(&mut app);
        app.ui.sketch.workspace.as_mut().unwrap().tool = SketchTool::Rectangle;
        for at in [[20.0, 20.0], [100.0, 100.0]] {
            crate::canvas::testing::clear_of_dialogs(&mut app, at);
            crate::canvas::testing::click(&mut app, at, egui::Modifiers::NONE);
        }
        app.ui.sketch.workspace.as_mut().unwrap().tool = SketchTool::Fillet;
        app.ui.sketch.workspace.as_mut().unwrap().corner_size = 20.0;
        for at in [[100.0, 60.0], [60.0, 100.0]] {
            crate::canvas::testing::clear_of_dialogs(&mut app, at);
            crate::canvas::testing::click(&mut app, at, egui::Modifiers::NONE);
        }
        let workspace = app.ui.sketch.workspace.clone().unwrap();
        let sketch = app.session.active().unwrap().doc.sketches[0].normalised();
        assert_eq!(sketch.corners.len(), 1, "the second edge applies the default treatment without an Apply button");
        let preview = workspace_preview(&sketch, &workspace).unwrap();
        let shown = workspace_path(&preview).unwrap();
        assert!(shown.subpaths[0].knots.len() > 4, "the routed fillet is evaluated without Finish Sketch");
        assert!(
            !photocraft_vector::flatten_path(&shown, 0.01)[0].pts.iter().any(|point| (point.0 - 100.0).hypot(point.1 - 100.0) < 0.01),
            "the rounded bottom-right vertex is absent immediately"
        );
    }

    #[test]
    fn canvas_fillet_on_top_and_right_edges_removes_the_top_right_vertex_immediately() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.background_jobs = false;
        app.run("file.new", json!({"width":200,"height":200})).unwrap();
        start_new(&mut app);
        app.ui.sketch.workspace.as_mut().unwrap().tool = SketchTool::Rectangle;
        for at in [[20.0, 20.0], [100.0, 100.0]] {
            crate::canvas::testing::clear_of_dialogs(&mut app, at);
            crate::canvas::testing::click(&mut app, at, egui::Modifiers::NONE);
        }
        app.ui.sketch.workspace.as_mut().unwrap().tool = SketchTool::Fillet;
        app.ui.sketch.workspace.as_mut().unwrap().corner_size = 20.0;
        for at in [[60.0, 20.0], [100.0, 60.0]] {
            crate::canvas::testing::clear_of_dialogs(&mut app, at);
            crate::canvas::testing::click(&mut app, at, egui::Modifiers::NONE);
        }
        let workspace = app.ui.sketch.workspace.clone().unwrap();
        let sketch = app.session.active().unwrap().doc.sketches[0].normalised();
        let preview = workspace_preview(&sketch, &workspace).unwrap();
        let shown = workspace_path(&preview).unwrap();
        assert!(!photocraft_vector::flatten_path(&shown, 0.01)[0].pts.iter().any(|point| (point.0 - 100.0).hypot(point.1 - 20.0) < 0.01));
    }

    #[test]
    fn sketch_grid_snap_is_local_and_only_active_with_a_visible_grid() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width":200,"height":200})).unwrap();
        assert_eq!(snap_grid_point(&app, [23.4, 27.8], true), [23.4, 27.8]);
        app.ui.extras.grid = true;
        let snapped = snap_grid_point(&app, [23.4, 27.8], true);
        assert_ne!(snapped, [23.4, 27.8]);
        assert_eq!(snap_grid_point(&app, [23.4, 27.8], false), [23.4, 27.8]);
    }

    #[test]
    fn sketch_tools_move_to_the_options_bar_and_properties_open_on_the_right() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width":200,"height":200})).unwrap();
        start_new(&mut app);
        app.ui.extras.grid = true;
        let mut options = Harness::builder()
            .with_context(app.ctx().clone())
            .with_size(egui::vec2(828.0, 64.0))
            .build_ui_state(|ui, app| crate::panels::options_bar(app, ui), app);
        options.run_steps(2);
        let line = options.get_by_role_and_label(Role::Button, "Line").rect();
        let rectangle = options.get_by_role_and_label(Role::Button, "Rectangle").rect();
        assert!(rectangle.left() > line.right(), "neighbouring tools have breathing room");
        for label in ["Line", "Rectangle", "Circle", "Arc", "Text", "Move", "Trim", "Fillet", "Chamfer", "Draw", "Modify"] {
            assert!(options.query_all_by_role_and_label(Role::Label, label).next().is_none(), "tools retain accessible names without visible captions");
        }
        for label in ["Circle", "Arc", "Text", "Move", "Trim", "Fillet", "Chamfer", "Finish Sketch", "Exit Sketch"] {
            let rect = options.get_by_role_and_label(Role::Button, label).rect();
            assert!(rect.right() <= 828.0 && rect.bottom() <= 64.0, "the single-row ribbon keeps {label} visible");
        }
        options.get_by_role_and_label(Role::Button, "Line").click();
        options.run_steps(1);
        options.get_by_role_and_label(Role::Button, "Trim").click();
        options.run_steps(1);
        assert_eq!(options.state().ui.sketch.workspace.as_ref().unwrap().tool, SketchTool::Trim);
        options.get_by_role_and_label(Role::Button, "Fillet").click();
        options.run_steps(1);
        assert_eq!(options.state().ui.sketch.workspace.as_ref().unwrap().tool, SketchTool::Fillet);
        options.get_by_label("Finish Sketch");
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width":200,"height":200})).unwrap();
        start_new(&mut app);
        app.ui.extras.grid = true;
        let mut properties =
            Harness::builder().with_context(app.ctx().clone()).with_size(egui::vec2(1200.0, 800.0)).build_ui_state(|ui, app| properties(app, ui), app);
        properties.run_steps(2);
        properties.get_by_label("Sketch Properties");
        properties.get_by_role_and_label(Role::CheckBox, "Snap to Grid").click();
        properties.run_steps(1);
        assert!(properties.state().ui.sketch.workspace.as_ref().unwrap().snap_grid);
    }

    fn check_sketch_renaming(h: &mut Harness<'_, Box<PhotocraftApp>>) {
        assert!(h.query_by_role_and_label(Role::Button, "Rename Sketch").is_none(), "sketch controls are no longer part of Layers");
        h.get_by_role_and_label(Role::Tab, "Sketches").click();
        h.run_steps(4);
        h.get_by_role_and_label(Role::TabPanel, "Sketches");
        assert!(h.query_by_role_and_label(Role::TabPanel, "Layers").is_none());
        h.get_by_role_and_label(Role::ListItem, "Sketch 1 (editing)").focus();
        h.run_steps(2);
        h.key_press(egui::Key::F2);
        h.run_steps(3);
        assert!(h.get_by_role_and_label(Role::TextInput, "Sketch 1").is_focused());
        h.event(egui::Event::Text("Discarded name".into()));
        h.run_steps(2);
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        assert!(h.query_by_role_and_label(Role::TextInput, "Sketch 1").is_none());
        assert!(h.state().ui.sketch.workspace.is_some(), "cancelling a name must not exit sketch editing");
        assert_eq!(h.state().session.active().unwrap().doc.sketches[0].display_name(), "Sketch 1");
        assert!(h.get_by_role_and_label(Role::ListItem, "Sketch 1 (editing)").is_focused());
        h.key_press(egui::Key::F2);
        h.run_steps(3);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text("Rounded outline".into()));
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert_eq!(h.state().session.active().unwrap().doc.sketches[0].id, "Sketch 1");
        assert_eq!(h.state().session.active().unwrap().doc.sketches[0].display_name(), "Rounded outline");
    }

    #[test]
    fn live_corner_controls_update_the_rendered_canvas_and_reuse_the_size_without_extra_actions() {
        fn click(h: &mut Harness<'_, Box<PhotocraftApp>>, at: egui::Pos2) {
            h.hover_at(at);
            h.run_steps(1);
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
                h.run_steps(2);
            }
        }
        fn canvas_click(h: &mut Harness<'_, Box<PhotocraftApp>>, at: [f64; 2]) {
            let view = crate::canvas::active_view(h.state()).unwrap();
            click(h, view.to_screen(Point::new(at[0], at[1])));
        }
        fn path_points(shape: &egui::Shape, result: &mut Vec<egui::Pos2>) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| path_points(shape, result)),
                egui::Shape::PaintChunk(shapes) => shapes.iter().for_each(|shape| path_points(&shape.shape, result)),
                egui::Shape::Path(path) => result.extend(&path.points),
                egui::Shape::LineSegment { points, .. } => result.extend(points),
                _ => {}
            }
        }
        let snapshots = std::env::var_os("PHOTOCRAFT_SKETCH_SNAPSHOTS");
        let builder = Harness::builder().with_size(egui::vec2(1600.0, 1000.0));
        let builder = if snapshots.is_some() { builder.wgpu() } else { builder };
        let mut h = builder.build_eframe(|cc| {
            PhotocraftApp::setup_context(&cc.egui_ctx, Default::default());
            let mut app = PhotocraftApp::with_context(cc.egui_ctx.clone(), photocraft_engine::Session::new(), Default::default());
            app.background_jobs = false;
            app.run("file.new", json!({"width":400,"height":400,"background":"white"})).unwrap();
            start_new(&mut app);
            app.run("sketch.rectangle", json!({"sketch":"Sketch 1","from":[80,80],"to":[200,200]})).unwrap();
            app
        });
        h.run_steps(8);
        let button = h.get_by_role_and_label(Role::Button, "Fillet");
        let normal_control = h.get_by_role_and_label(Role::Button, "Finish Sketch").rect();
        assert!(button.rect().height() >= normal_control.height(), "sketch icons retain at least the inline buttons' target height");
        assert!(button.rect().height() < normal_control.height() * 2.0, "the compact ribbon avoids oversized tool tiles");
        let options = h.query_all_by_role_and_label(Role::Group, "Options").next().unwrap();
        assert!(
            options.rect().contains_rect(button.rect()),
            "the shell reserves the full ribbon height instead of clipping the icons: {:?}, {:?}",
            options.rect(),
            button.rect()
        );
        button.click();
        h.run_steps(3);
        for at in [[140.0, 80.0], [200.0, 140.0]] {
            canvas_click(&mut h, at);
        }
        assert_eq!(h.state().session.active().unwrap().doc.sketches[0].corners.len(), 1);
        assert!(h.query_by_label("Apply Corner").is_none());
        let actions = h.state().session.active().unwrap().action_timeline.steps().len();
        let field = h.query_all_by_role_and_label(Role::SpinButton, "Radius").last().unwrap();
        let handle = h.get_by_role_and_label(Role::Button, "Corner size handle");
        assert!(!field.rect().intersects(handle.rect()), "the on-canvas numeric field is separate from the direct arrow handle");
        field.focus();
        h.run_steps(1);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run_steps(1);
        h.event(egui::Event::Text("12".into()));
        h.run_steps(1);
        h.key_press(egui::Key::Tab);
        h.run_steps(4);
        assert_eq!(h.state().session.active().unwrap().doc.sketches[0].corners[0].size, 12.0);
        assert_eq!(h.state().session.active().unwrap().action_timeline.steps().len(), actions);
        if let Some(dir) = &snapshots {
            h.get_by_label("Sketch Properties");
            h.get_by_role_and_label(Role::Button, "Corner size handle");
            h.render().unwrap().save(std::path::Path::new(dir).join("sketch-live-corner.png")).unwrap();
        }
        let view = crate::canvas::active_view(h.state()).unwrap();
        let mut painted = Vec::new();
        for shape in &h.output().shapes {
            path_points(&shape.shape, &mut painted);
        }
        let sharp = view.to_screen(Point::new(200.0, 80.0));
        let tangent = view.to_screen(Point::new(188.0, 80.0));
        assert!(painted.iter().any(|at| at.distance(tangent) < 0.1), "the new tangent reaches the actual canvas paint");
        assert!(!painted.iter().any(|at| at.distance(sharp) < 0.1), "neither the base path nor purple edges redraw the old sharp corner");

        let start = h.get_by_role_and_label(Role::Button, "Corner size handle").rect().center();
        let end = start + egui::vec2(-6.0, 6.0);
        h.hover_at(start);
        h.run_steps(1);
        h.event(egui::Event::PointerButton { pos: start, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
        h.hover_at(end);
        h.run_steps(3);
        let size = h.state().ui.sketch.workspace.as_ref().unwrap().corner_size;
        assert!(size > 12.0, "dragging the outside arrow previews a larger corner");
        assert_eq!(h.state().session.active().unwrap().doc.sketches[0].corners[0].size, 12.0, "a drag previews before recording one update on release");
        h.event(egui::Event::PointerButton { pos: end, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
        h.run_steps(4);
        assert_eq!(h.state().session.active().unwrap().doc.sketches[0].corners[0].size, size);
        for at in [[140.0, 200.0], [80.0, 140.0]] {
            canvas_click(&mut h, at);
        }
        let state = h.state().session.active().unwrap();
        assert_eq!(state.doc.sketches[0].corners.len(), 2);
        assert_eq!(state.doc.sketches[0].corners[1].size, size, "the next corner inherits the last-used value");
        assert_eq!(state.action_timeline.steps().len(), actions + 1, "each corner has one editable timeline action");
        crate::tool_memory::select(h.state_mut(), crate::state::Tool::Zoom);
        h.run_steps(3);
        assert!(overlay_drawn(&h), "the active sketch remains painted while navigation owns the canvas");
        h.get_by_role_and_label(Role::Button, "Move").click();
        h.run_steps(2);
        h.get_by_role_and_label(Role::MenuItem, "Whole sketch").click();
        h.run_steps(3);
        assert_eq!(h.state().ui.sketch.workspace.as_ref().unwrap().variant, SketchVariant::WholeSketch);
        check_sketch_renaming(&mut h);
        if let Some(dir) = &snapshots {
            h.hover_at(egui::pos2(800.0, 800.0));
            h.run_steps(3);
            h.get_by_label("Sketch Properties");
            h.get_by_role_and_label(Role::SpinButton, "Horizontal offset");
            h.get_by_role_and_label(Role::Button, "Move Sketch");
            h.render().unwrap().save(std::path::Path::new(dir).join("sketch-whole-move.png")).unwrap();
        }
        h.get_by_role_and_label(Role::Button, "Exit Sketch").click();
        h.run_steps(3);
        fn overlay_drawn(h: &Harness<'_, Box<PhotocraftApp>>) -> bool {
            let at = crate::canvas::active_view(h.state()).unwrap().to_screen(Point::new(80.0, 80.0));
            let mut points = Vec::new();
            for shape in &h.output().shapes {
                path_points(&shape.shape, &mut points);
            }
            points.iter().any(|point| point.distance(at) < 0.5)
        }
        assert!(!overlay_drawn(&h), "construction is hidden outside editing by default");
        h.get_by_role_and_label(Role::Switch, "Show construction: Rounded outline").click();
        h.run_steps(3);
        assert!(overlay_drawn(&h), "the eye exposes the actual sketch construction outside editing");
        h.get_by_role_and_label(Role::Switch, "Show construction: Rounded outline").click();
        h.run_steps(3);
        assert!(!overlay_drawn(&h), "hiding removes the overlay without discarding the sketch");
    }

    #[test]
    fn new_sketch_from_a_rectangle_stays_available_after_deselect() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width":100,"height":100})).unwrap();
        app.run("select.rect", json!({"x":10,"y":10,"width":80,"height":80})).unwrap();
        let original = app.session.active().unwrap().doc.selection.clone().unwrap();
        let dialog = open_default(&mut app, "sketch.create").unwrap();
        crate::dialogs::testing::show(&mut app);
        crate::dialogs::testing::confirm(&mut app, dialog).unwrap();
        let sketch = app.session.active().unwrap().doc.sketches[0].id.clone();
        app.run("select.deselect", json!({})).unwrap();
        app.run("sketch.selection", json!({"sketch":sketch})).unwrap();
        assert_eq!(
            app.session.active().unwrap().doc.selection.as_ref().unwrap().content_bounds(),
            original.content_bounds(),
            "the sketch keeps the original geometric outline, not the creation dialog's default rectangle"
        );
    }

    #[test]
    fn dragging_open_corner_endpoints_snaps_and_joins_without_a_new_line() {
        for kind in ["fillet", "chamfer"] {
            let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
            app.run("file.new", json!({"width":180,"height":180})).unwrap();
            start_new(&mut app);
            app.run("sketch.rectangle", json!({"sketch":"Sketch 1","from":[20,20],"to":[120,120]})).unwrap();
            app.run("sketch.corner", json!({"sketch":"Sketch 1","firstEdge":1,"secondEdge":2,"kind":kind,"size":20})).unwrap();
            app.run("sketch.removeCorner", json!({"sketch":"Sketch 1","vertex":2,"reconnect":false})).unwrap();
            let original = app.session.active().unwrap().doc.sketches[0].clone();
            let source = original.entity(1).unwrap().endpoints().unwrap()[1];
            let target = original.entity(2).unwrap().endpoints().unwrap()[0];
            let from = original.point(source).unwrap().point;
            let to = original.point(target).unwrap().point;
            let workspace = app.ui.sketch.workspace.as_mut().unwrap();
            workspace.tool = SketchTool::Move;
            workspace.variant = SketchVariant::TwoPoint;
            crate::canvas::testing::clear_of_dialogs(&mut app, from);
            let zoom = crate::canvas::active_view(&app).unwrap().zoom;
            let near = [to[0] + 1.0 / zoom, to[1] + 1.0 / zoom];
            crate::canvas::testing::press(&mut app, from, egui::Modifiers::NONE);
            crate::canvas::testing::move_to(&mut app, near, egui::Modifiers::NONE);
            let preview = workspace_preview(&original, app.ui.sketch.workspace.as_ref().unwrap()).unwrap();
            assert_eq!(preview.shared_vertex([1, 2]).map(|index| preview.points[index].id), Some(target));
            assert_eq!(app.session.active().unwrap().doc.sketches[0], original, "joining previews without changing the document");
            crate::canvas::testing::release(&mut app, near, egui::Modifiers::NONE);
            let joined = &app.session.active().unwrap().doc.sketches[0];
            assert!(photocraft_engine::sketch::path(joined).is_ok());
            assert_eq!(joined.entities.len(), original.entities.len());
            assert_eq!(joined.shared_vertex([1, 2]).map(|index| joined.points[index].id), Some(target));
            assert!(!app.ui.status_error);
            assert_eq!(app.ui.status, "Sketch endpoints joined. No line was added.");
        }
    }

    #[test]
    fn shift_constrains_point_edge_and_whole_moves_using_live_release_modifiers() {
        for (variant, point) in [(SketchVariant::TwoPoint, true), (SketchVariant::TwoPoint, false), (SketchVariant::WholeSketch, false)] {
            let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
            app.run("file.new", json!({"width":200,"height":200})).unwrap();
            start_new(&mut app);
            app.run("sketch.rectangle", json!({"sketch":"Sketch 1","from":[20,20],"to":[100,100]})).unwrap();
            let original = app.session.active().unwrap().doc.sketches[0].clone();
            let workspace = app.ui.sketch.workspace.as_mut().unwrap();
            workspace.tool = SketchTool::Move;
            workspace.variant = variant;
            let from = if variant == SketchVariant::WholeSketch {
                [60.0, 60.0]
            } else if point {
                [20.0, 20.0]
            } else {
                [60.0, 20.0]
            };
            crate::canvas::testing::clear_of_dialogs(&mut app, from);
            crate::canvas::testing::press(&mut app, from, egui::Modifiers::NONE);
            crate::canvas::testing::move_to(&mut app, [from[0] + 30.0, from[1] + 9.0], egui::Modifiers::SHIFT);
            let preview = workspace_preview(&original, app.ui.sketch.workspace.as_ref().unwrap()).unwrap();
            assert_eq!(preview.point(1).unwrap().point, [50.0, 20.0], "late Shift constrains the preview horizontally");
            crate::canvas::testing::move_to(&mut app, [from[0] + 30.0, from[1] + 9.0], egui::Modifiers::NONE);
            let preview = workspace_preview(&original, app.ui.sketch.workspace.as_ref().unwrap()).unwrap();
            assert_eq!(preview.point(1).unwrap().point, [50.0, 29.0], "releasing Shift restores free movement");
            assert_eq!(app.session.active().unwrap().doc.sketches[0], original);
            crate::canvas::testing::release(&mut app, [from[0] + 8.0, from[1] + 40.0], egui::Modifiers::SHIFT);
            assert_eq!(
                app.session.active().unwrap().doc.sketches[0].point(1).unwrap().point,
                [20.0, 60.0],
                "the release's own position and Shift state constrain the committed move vertically"
            );
        }
    }

    #[test]
    fn shift_line_drawing_uses_the_same_axis_constraint_for_preview_and_click() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width":200,"height":200})).unwrap();
        start_new(&mut app);
        crate::canvas::testing::clear_of_dialogs(&mut app, [20.0, 20.0]);
        crate::canvas::testing::click(&mut app, [20.0, 20.0], egui::Modifiers::NONE);
        crate::canvas::testing::move_to(&mut app, [80.0, 31.0], egui::Modifiers::SHIFT);
        assert_eq!(app.ui.sketch.workspace.as_ref().unwrap().hover, Some([80.0, 20.0]));
        crate::canvas::testing::click(&mut app, [85.0, 33.0], egui::Modifiers::SHIFT);
        let sketch = &app.session.active().unwrap().doc.sketches[0];
        assert_eq!(sketch.point(2).unwrap().point, [85.0, 20.0]);
        crate::canvas::testing::click(&mut app, [110.0, 90.0], egui::Modifiers::NONE);
        let sketch = &app.session.active().unwrap().doc.sketches[0];
        assert_eq!(sketch.point(3).unwrap().point, [110.0, 90.0], "the next line is not locked after Shift is released");
    }

    #[test]
    fn endpoint_snap_respects_the_locked_axis_and_takes_priority_over_grid_placement() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width":200,"height":200})).unwrap();
        start_new(&mut app);
        app.run("sketch.line", json!({"sketch":"Sketch 1","from":[20,20],"to":[20,80]})).unwrap();
        app.run("sketch.line", json!({"sketch":"Sketch 1","from":[60,27],"to":[100,80]})).unwrap();
        let sketch = app.session.active().unwrap().doc.sketches[0].clone();
        let workspace = app.ui.sketch.workspace.as_mut().unwrap();
        workspace.tool = SketchTool::Move;
        workspace.variant = SketchVariant::TwoPoint;
        workspace.picked_point = Some(1);
        workspace.drag_start = Some([20.0, 20.0]);
        let workspace = workspace.clone();
        assert_eq!(placement(&app, &sketch, &workspace, [59.0, 25.0], 10.0, true), [59.0, 20.0], "nearby endpoints cannot pull a Shift move off its axis");
        assert_eq!(placement(&app, &sketch, &workspace, [59.0, 25.0], 10.0, false), [60.0, 27.0]);
        app.ui.extras.grid = true;
        let mut workspace = workspace;
        workspace.snap_grid = true;
        assert_ne!(snap_grid_point(&app, [60.0, 27.0], true), [60.0, 27.0]);
        assert_eq!(placement(&app, &sketch, &workspace, [60.0, 27.0], 0.01, false), [60.0, 27.0], "an endpoint under the pointer wins over the grid");
    }

    #[test]
    fn zoom_preserves_the_sketch_and_selecting_a_sketch_tool_resumes_editing() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("prefs.set", json!({"path":"general.animatedZoom","value":false})).unwrap();
        app.run("file.new", json!({"width":200,"height":200})).unwrap();
        start_new(&mut app);
        app.run("sketch.rectangle", json!({"sketch":"Sketch 1","from":[20,20],"to":[100,100]})).unwrap();
        crate::canvas::testing::clear_of_dialogs(&mut app, [60.0, 60.0]);
        let before = app.session.active().unwrap().doc.clone();
        let history = app.session.active().unwrap().history.current_id();
        let zoom = crate::canvas::active_view(&app).unwrap().zoom;
        crate::tool_memory::select(&mut app, crate::state::Tool::Zoom);
        app.ui.tool_options.zoom_in = true;
        app.ui.tool_options.zoom_scrubby = false;
        assert!(!armed(&app), "navigation must not be intercepted by the sketch picker");
        crate::canvas::testing::click(&mut app, [60.0, 60.0], egui::Modifiers::NONE);
        crate::canvas::testing::shown(&mut app);
        let zoomed = crate::canvas::active_view(&app).unwrap().zoom;
        assert!(zoomed > zoom, "the selected Zoom tool changes the displayed camera: {zoom} -> {zoomed}");
        assert_eq!(app.session.active().unwrap().doc, before);
        assert_eq!(app.session.active().unwrap().history.current_id(), history);
        assert!(app.ui.sketch.workspace.is_some());
        let mut h = Harness::builder().with_context(app.ctx().clone()).with_size(egui::vec2(1200.0, 800.0)).build_ui_state(|ui, app| options_bar(app, ui), app);
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "Line").click();
        h.run_steps(3);
        assert!(armed(h.state()), "choosing a sketch tool resumes editing after navigation");
        assert_eq!(h.state().session.active().unwrap().doc, before);
    }

    #[test]
    fn move_tool_drags_an_edge_as_one_curve() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width":200,"height":200})).unwrap();
        start_new(&mut app);
        app.run("sketch.rectangle", json!({"sketch":"Sketch 1","from":[20,20],"to":[100,100]})).unwrap();
        app.ui.sketch.workspace.as_mut().unwrap().tool = SketchTool::Move;
        assert!(begin_drag(&mut app, [60.0, 20.0], 5.0));
        drag(&mut app, [60.0, 40.0], 5.0, false);
        finish_drag(&mut app, [60.0, 40.0], 5.0, false);
        let sketch = app.session.active().unwrap().doc.sketches[0].normalised();
        let points: Vec<_> = sketch.points.iter().map(|point| point.point).collect();
        assert!(points.contains(&[20.0, 40.0]));
        assert!(points.contains(&[100.0, 40.0]));
    }

    #[test]
    fn whole_sketch_drag_previews_all_geometry_and_recomputes_an_existing_fill() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width":160,"height":160,"background":"white"})).unwrap();
        start_new(&mut app);
        app.run("sketch.rectangle", json!({"sketch":"Sketch 1","from":[20,20],"to":[60,60]})).unwrap();
        app.run("sketch.corner", json!({"sketch":"Sketch 1","firstEdge":1,"secondEdge":2,"kind":"fillet","size":5})).unwrap();
        app.run("sketch.finish", json!({"sketch":"Sketch 1"})).unwrap();
        app.run("edit.fill", json!({"contents":"black"})).unwrap();
        let before = app.session.active().unwrap().doc.sketches[0].clone();
        let count = app.session.active().unwrap().action_timeline.steps().len();
        let workspace = app.ui.sketch.workspace.as_mut().unwrap();
        workspace.tool = SketchTool::Move;
        workspace.variant = default_variant(SketchTool::Move);
        workspace.move_offset = [10.0, 0.0];
        crate::canvas::testing::clear_of_dialogs(&mut app, [50.0, 40.0]);
        crate::canvas::testing::press(&mut app, [50.0, 40.0], egui::Modifiers::NONE);
        crate::canvas::testing::move_to(&mut app, [90.0, 50.0], egui::Modifiers::NONE);
        let expected = photocraft_engine::sketch::translated(&before, [50.0, 10.0]).unwrap();
        assert_eq!(workspace_preview(&before, app.ui.sketch.workspace.as_ref().unwrap()).unwrap(), expected);
        assert_eq!(app.session.active().unwrap().doc.sketches[0], before, "dragging previews before committing");
        crate::canvas::testing::release(&mut app, [90.0, 50.0], egui::Modifiers::NONE);
        let state = app.session.active().unwrap();
        assert_eq!(state.doc.sketches[0], expected);
        assert_eq!(state.action_timeline.steps().len(), count);
        let pixels = state.doc.layer(state.active_layer.unwrap()).unwrap().surface().unwrap();
        assert!(pixels.rgba(30, 30)[0] > pixels.rgba(80, 40)[0], "the existing fill moves rather than leaving pixels behind");
    }

    #[test]
    fn whole_sketch_picking_respects_holes_and_the_evaluated_rounded_boundary() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width":100,"height":100})).unwrap();
        start_new(&mut app);
        app.run("sketch.rectangle", json!({"sketch":"Sketch 1","from":[10,10],"to":[90,90]})).unwrap();
        app.run("sketch.corner", json!({"sketch":"Sketch 1","firstEdge":1,"secondEdge":2,"kind":"fillet","size":20})).unwrap();
        app.run("sketch.circle", json!({"sketch":"Sketch 1","center":[50,50],"radius":10})).unwrap();
        let workspace = app.ui.sketch.workspace.as_mut().unwrap();
        workspace.tool = SketchTool::Move;
        workspace.variant = SketchVariant::WholeSketch;
        assert!(!begin_drag(&mut app, [50.0, 50.0], 1.0), "an unfilled hole is not part of the movable interior");
        assert!(!begin_drag(&mut app, [89.0, 11.0], 1.0), "the removed sharp corner is outside the profile");
        assert!(!begin_drag(&mut app, [5.0, 5.0], 1.0));
        assert!(begin_drag(&mut app, [30.0, 50.0], 1.0), "a filled interior can be grabbed far from any edge");
    }

    #[test]
    fn clicking_a_treatment_from_whole_move_or_idle_drawing_exposes_its_keyboard_handle() {
        for kind in ["fillet", "chamfer"] {
            for whole_move in [true, false] {
                let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
                app.run("file.new", json!({"width":180,"height":180})).unwrap();
                start_new(&mut app);
                app.run("sketch.rectangle", json!({"sketch":"Sketch 1","from":[20,20],"to":[120,120]})).unwrap();
                app.run("sketch.corner", json!({"sketch":"Sketch 1","firstEdge":1,"secondEdge":2,"kind":kind,"size":20})).unwrap();
                let before = app.session.active().unwrap().doc.clone();
                let history = app.session.active().unwrap().history.current_id();
                let count = app.session.active().unwrap().action_timeline.steps().len();
                let sketch = &before.sketches[0];
                let curve = photocraft_vector::flatten_path(&photocraft_engine::sketch::corner_path(sketch, &sketch.corners[0]).unwrap(), 0.1);
                let pair = curve[0].pts.windows(2).nth((curve[0].pts.len() - 2) / 2).unwrap();
                let at = [(pair[0].0 + pair[1].0) * 0.5, (pair[0].1 + pair[1].1) * 0.5];
                let workspace = app.ui.sketch.workspace.as_mut().unwrap();
                workspace.tool = if whole_move { SketchTool::Move } else { SketchTool::Line };
                workspace.variant = if whole_move { SketchVariant::WholeSketch } else { SketchVariant::TwoPoint };
                crate::canvas::testing::clear_of_dialogs(&mut app, at);
                crate::canvas::testing::click(&mut app, at, egui::Modifiers::NONE);
                assert_eq!(app.session.active().unwrap().doc, before, "selecting a corner must not move the profile or draw a line");
                assert_eq!(app.session.active().unwrap().history.current_id(), history);
                assert_eq!(app.ui.sketch.workspace.as_ref().unwrap().picked_entities, vec![1, 2]);
                let mut h =
                    Harness::builder().with_context(app.ctx().clone()).with_size(egui::vec2(1200.0, 800.0)).build_ui_state(|ui, app| properties(app, ui), app);
                h.run_steps(3);
                let handle = h.get_by_role_and_label(Role::Button, "Corner size handle");
                handle.focus();
                h.run_steps(1);
                assert!(h.get_by_role_and_label(Role::Button, "Corner size handle").is_focused());
                h.key_press(egui::Key::ArrowUp);
                h.run_steps(3);
                let state = h.state().session.active().unwrap();
                assert!(state.doc.sketches[0].corners[0].size > sketch.corners[0].size);
                assert_eq!(state.action_timeline.steps().len(), count, "adjusting the handle edits the existing recipe");
                assert!(!h.state().ui.status_error);
            }
        }
    }

    #[test]
    fn both_ends_of_a_chamfer_can_be_picked_rounded_and_edited_without_replacing_it() {
        for order in [[1, 2], [2, 1]] {
            let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
            app.background_jobs = false;
            app.run("file.new", json!({"width":360,"height":540})).unwrap();
            app.run("sketch.create", json!({"sketch":"ends","points":[[20,20],[320,20],[320,500],[20,500]]})).unwrap();
            app.run("sketch.corner", json!({"sketch":"ends","firstEdge":1,"secondEdge":2,"kind":"chamfer","size":40})).unwrap();
            edit_sketch(&mut app, "ends".into());
            let workspace = app.ui.sketch.workspace.as_mut().unwrap();
            workspace.tool = SketchTool::Fillet;
            workspace.corner_size = 13.0;
            let steps = app.session.active().unwrap().action_timeline.steps().len();
            for (index, edge) in order.into_iter().enumerate() {
                let at = if edge == 1 { [150.0, 20.0] } else { [320.0, 300.0] };
                crate::canvas::testing::clear_of_dialogs(&mut app, at);
                crate::canvas::testing::click(&mut app, at, egui::Modifiers::NONE);
                assert_eq!(app.ui.sketch.workspace.as_ref().unwrap().picked_entities, vec![edge]);
                let at = [300.0, 40.0];
                crate::canvas::testing::clear_of_dialogs(&mut app, at);
                crate::canvas::testing::move_to(&mut app, [at[0] + 20.0, at[1]], egui::Modifiers::NONE);
                crate::canvas::testing::move_to(&mut app, at, egui::Modifiers::NONE);
                let state = app.session.active().unwrap();
                let preview = workspace_preview(&state.doc.sketches[0], app.ui.sketch.workspace.as_ref().unwrap()).unwrap();
                assert_eq!(preview.corners[0].kind, photocraft_doc::sketch::CornerKind::Chamfer);
                assert!(preview.corners[0].end_radii[(edge - 1) as usize] > 0.0);
                crate::canvas::testing::click(&mut app, at, egui::Modifiers::NONE);
                assert!(!app.ui.status_error, "{}", app.ui.status);
                let state = app.session.active().unwrap();
                assert_eq!(state.doc.sketches[0].corners.len(), 1);
                assert_eq!(state.doc.sketches[0].corners[0].kind, photocraft_doc::sketch::CornerKind::Chamfer);
                assert_eq!(state.action_timeline.steps().len(), steps + index + 1);
            }
            let other = order[0];
            let selected = order[1];
            cancel_tool(&mut app);
            let sketch = &app.session.active().unwrap().doc.sketches[0];
            let path = photocraft_engine::sketch::chamfer_end_path(sketch, &sketch.corners[0], selected).unwrap();
            let points = path.subpaths[0].segments()[0];
            let [a, b, c, d] = points.map(|p| Point::new(p.x, p.y));
            let at = CubicBez::new(a, b, c, d).eval(0.5);
            crate::canvas::testing::clear_of_dialogs(&mut app, [at.x, at.y]);
            crate::canvas::testing::click(&mut app, [at.x, at.y], egui::Modifiers::NONE);
            assert_eq!(app.ui.sketch.workspace.as_ref().unwrap().chamfer_end, Some(selected));
            let mut h =
                Harness::builder().with_context(app.ctx().clone()).with_size(egui::vec2(1200.0, 800.0)).build_ui_state(|ui, app| properties(app, ui), app);
            h.run_steps(3);
            h.query_all_by_role_and_label(Role::SpinButton, "Radius").last().unwrap().focus();
            h.run_steps(1);
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
            h.event(egui::Event::Text("17".into()));
            h.key_press(egui::Key::Enter);
            h.run_steps(3);
            let state = h.state().session.active().unwrap();
            let corner = &state.doc.sketches[0].corners[0];
            assert_eq!(corner.size, 40.0);
            assert!(corner.end_radii[(selected - 1) as usize] > corner.end_radii[(other - 1) as usize]);
            assert_eq!(state.action_timeline.steps().len(), steps + 2, "editing an endpoint reuses its own recipe");
            h.get_by_role_and_label(Role::Button, "Restore Sharp Corner").focus();
            h.run_steps(1);
            assert!(h.get_by_role_and_label(Role::Button, "Restore Sharp Corner").is_focused());
            h.key_press(egui::Key::Enter);
            h.run_steps(3);
            assert!(!h.state().ui.status_error, "{}", h.state().ui.status);
            let corner = &h.state().session.active().unwrap().doc.sketches[0].corners[0];
            assert_eq!(corner.end_radii[(selected - 1) as usize], 0.0, "{}", h.state().ui.status);
            assert!(corner.end_radii[(other - 1) as usize] > 0.0);
            h.state_mut().run("edit.undo", json!({})).unwrap();
            assert!(h.state().session.active().unwrap().doc.sketches[0].corners[0].end_radii.iter().all(|radius| *radius > 0.0));
        }
    }

    #[test]
    fn a_maximum_chamfer_can_round_both_actual_visible_junctions_from_the_canvas() {
        for parent in [[2, 3], [3, 4]] {
            for order in [[2, 4], [4, 2]] {
                let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
                app.background_jobs = false;
                app.run("file.new", json!({"width":400,"height":600})).unwrap();
                app.run("sketch.create", json!({"sketch":"step","points":[[48,65],[362,65],[362,242],[329,242],[329,557],[48,557]]})).unwrap();
                app.run("sketch.corner", json!({"sketch":"step","firstEdge":parent[0],"secondEdge":parent[1],"kind":"chamfer","size":33})).unwrap();
                edit_sketch(&mut app, "step".into());
                let workspace = app.ui.sketch.workspace.as_mut().unwrap();
                workspace.tool = SketchTool::Fillet;
                workspace.corner_size = 13.0;
                for edge in order {
                    let at = if edge == 2 { [362.0, 120.0] } else { [329.0, 450.0] };
                    crate::canvas::testing::clear_of_dialogs(&mut app, at);
                    crate::canvas::testing::click(&mut app, at, egui::Modifiers::NONE);
                    assert_eq!(app.ui.sketch.workspace.as_ref().unwrap().picked_entities, vec![edge]);
                    let sketch = &app.session.active().unwrap().doc.sketches[0];
                    let path = photocraft_engine::sketch::corner_path(sketch, &sketch.corners[0]).unwrap();
                    let [a, _, _, b] = path.subpaths[0]
                        .segments()
                        .into_iter()
                        .find(|[a, b, c, d]| (a.x - b.x).hypot(a.y - b.y) < 1e-6 && (c.x - d.x).hypot(c.y - d.y) < 1e-6 && (a.x - d.x).hypot(a.y - d.y) > 1e-6)
                        .unwrap();
                    let at = [(a.x + b.x) * 0.5, (a.y + b.y) * 0.5];
                    crate::canvas::testing::clear_of_dialogs(&mut app, at);
                    crate::canvas::testing::move_to(&mut app, [at[0] + 20.0, at[1]], egui::Modifiers::NONE);
                    crate::canvas::testing::move_to(&mut app, at, egui::Modifiers::NONE);
                    crate::canvas::testing::click(&mut app, at, egui::Modifiers::NONE);
                    assert!(!app.ui.status_error, "edge {edge}, order {order:?}: {}", app.ui.status);
                }
                let sketch = &app.session.active().unwrap().doc.sketches[0];
                assert_eq!(sketch.corners[0].kind, photocraft_doc::sketch::CornerKind::Chamfer);
                assert!(sketch.corners[0].end_radii.iter().any(|radius| *radius > 0.0));
                assert_eq!(sketch.corners.len(), 2);
                assert!(photocraft_engine::sketch::outline(sketch).is_ok());
            }
        }
    }

    #[test]
    fn adjacent_lines_blend_into_a_treatment_even_when_it_consumes_a_complete_edge() {
        for kind in ["fillet", "chamfer"] {
            for inner_radius in [39.0, 40.0] {
                for bottom_first in [true, false] {
                    let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
                    app.background_jobs = false;
                    app.run("file.new", json!({"width":260,"height":220,"background":"white"})).unwrap();
                    app.run("sketch.create", json!({"sketch":"step","points":[[20,20],[220,20],[220,140],[170,140],[170,180],[20,180]]})).unwrap();
                    app.run("sketch.corner", json!({"sketch":"step","firstEdge":3,"secondEdge":4,"kind":kind,"size":inner_radius})).unwrap();
                    edit_sketch(&mut app, "step".into());
                    let workspace = app.ui.sketch.workspace.as_mut().unwrap();
                    workspace.tool = SketchTool::Fillet;
                    workspace.corner_size = inner_radius;
                    let original = app.session.active().unwrap().doc.sketches[0].clone();
                    let steps = app.session.active().unwrap().action_timeline.steps().len();
                    let bottom = (5, 4, [80.0, 180.0]);
                    let right = (2, 3, [220.0, 60.0]);
                    for (index, (first, second, line_at)) in if bottom_first { [bottom, right] } else { [right, bottom] }.into_iter().enumerate() {
                        let before = app.session.active().unwrap().doc.clone();
                        crate::canvas::testing::clear_of_dialogs(&mut app, line_at);
                        crate::canvas::testing::click(&mut app, line_at, egui::Modifiers::NONE);
                        assert_eq!(app.ui.sketch.workspace.as_ref().unwrap().picked_entities, vec![first]);
                        assert_eq!(app.session.active().unwrap().doc, before, "the first pick must not alter either radius");
                        let sketch = &before.sketches[0];
                        let inner = sketch.corners.iter().find(|corner| corner.edges == [3, 4]).unwrap();
                        let curve = photocraft_vector::flatten_path(&photocraft_engine::sketch::corner_path(sketch, inner).unwrap(), 0.1);
                        let pair = curve[0].pts.windows(2).nth((curve[0].pts.len() - 2) / 2).unwrap();
                        let arc_at = [(pair[0].0 + pair[1].0) * 0.5, (pair[0].1 + pair[1].1) * 0.5];
                        crate::canvas::testing::clear_of_dialogs(&mut app, arc_at);
                        // Panning can put the target at the previous pointer's screen position.
                        crate::canvas::testing::move_to(&mut app, [arc_at[0] + 20.0, arc_at[1]], egui::Modifiers::NONE);
                        crate::canvas::testing::move_to(&mut app, arc_at, egui::Modifiers::NONE);
                        let workspace = app.ui.sketch.workspace.as_ref().unwrap();
                        assert_eq!(
                            workspace.hovered_entity,
                            Some(second),
                            "the visible treatment must stand in for its consumed supporting edge: {kind}, size {inner_radius}, bottom-first {bottom_first}, pick {index}, at {arc_at:?}"
                        );
                        let preview = workspace_preview(sketch, workspace).expect("hovering the arc previews the new neighbouring fillet");
                        assert_eq!(preview.corners.len(), index + 2);
                        crate::canvas::testing::click(&mut app, arc_at, egui::Modifiers::NONE);
                        let workspace = app.ui.sketch.workspace.as_ref().unwrap();
                        assert_eq!(workspace.picked_entities, vec![first, second]);
                        assert!(workspace.corner_error.is_none(), "{:?}", workspace.corner_error);
                        assert!(!app.ui.status_error, "{}", app.ui.status);
                        let state = app.session.active().unwrap();
                        let sketch = &state.doc.sketches[0];
                        assert_eq!(sketch.corners.len(), index + 2);
                        assert_eq!(sketch.corners.iter().find(|corner| corner.edges == [3, 4]).unwrap(), &original.corners[0]);
                        assert!(photocraft_engine::sketch::outline(sketch).is_ok());
                        assert_eq!(state.action_timeline.steps().len(), steps + index + 1, "each new round needs its own recipe");
                    }
                    app.run("edit.undo", json!({})).unwrap();
                    app.run("edit.undo", json!({})).unwrap();
                    assert_eq!(app.session.active().unwrap().doc.sketches[0], original, "Undo preserves the original maximum-radius treatment");
                }
            }
        }
    }

    #[test]
    fn corner_drag_stops_at_the_boundary_without_losing_its_preview_or_recording_an_invalid_size() {
        for kind in ["fillet", "chamfer"] {
            let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
            app.run("file.new", json!({"width":180,"height":180})).unwrap();
            start_new(&mut app);
            app.run("sketch.rectangle", json!({"sketch":"Sketch 1","from":[20,20],"to":[120,120]})).unwrap();
            app.run("sketch.corner", json!({"sketch":"Sketch 1","firstEdge":1,"secondEdge":2,"kind":kind,"size":20})).unwrap();
            let original = app.session.active().unwrap().doc.sketches[0].clone();
            let count = app.session.active().unwrap().action_timeline.steps().len();
            let workspace = app.ui.sketch.workspace.as_mut().unwrap();
            workspace.tool = if kind == "fillet" { SketchTool::Fillet } else { SketchTool::Chamfer };
            workspace.corner_size = 20.0;
            workspace.picked_entities = vec![1, 2];
            crate::canvas::testing::clear_of_dialogs(&mut app, [110.0, 30.0]);
            let view = crate::canvas::active_view(&app).unwrap();
            let (_, direction, per_size) = corner_handle(&original, app.ui.sketch.workspace.as_ref().unwrap(), view).unwrap();
            let mut h =
                Harness::builder().with_context(app.ctx().clone()).with_size(egui::vec2(1200.0, 800.0)).build_ui_state(|ui, app| properties(app, ui), app);
            h.run_steps(3);
            let start = h.get_by_role_and_label(Role::Button, "Corner size handle").rect().center();
            let end = start - direction * (130.0 * view.zoom * per_size) as f32;
            h.hover_at(start);
            h.run_steps(1);
            h.event(egui::Event::PointerButton { pos: start, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
            h.run_steps(1);
            h.hover_at(end);
            h.run_steps(3);
            let workspace = h.state().ui.sketch.workspace.as_ref().unwrap();
            let size = workspace.corner_size;
            assert!(size > 50.0 && size <= 100.0 + 1e-6, "a lone corner can use a whole edge, never run past it: {size}");
            assert!(workspace.corner_limited);
            assert!(workspace.corner_error.is_none());
            let preview = workspace_preview(&original, workspace).unwrap();
            assert!(photocraft_engine::sketch::outline(&preview).is_ok());
            assert_eq!(h.state().session.active().unwrap().doc.sketches[0], original, "dragging only previews");
            h.event(egui::Event::PointerButton { pos: end, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
            h.run_steps(3);
            let state = h.state().session.active().unwrap();
            assert_eq!(state.doc.sketches[0].corners[0].size, size);
            assert_eq!(state.action_timeline.steps().len(), count);
            assert!(!h.state().ui.status_error);
            assert_eq!(h.state().ui.status, "Corner stopped at the available boundary.");
        }
    }

    #[test]
    fn a_treated_corner_is_selectable_and_its_properties_restore_or_delete_the_curve() {
        for kind in ["fillet", "chamfer"] {
            for reconnect in [false, true] {
                let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
                app.run("file.new", json!({"width":160,"height":160})).unwrap();
                start_new(&mut app);
                app.run("sketch.rectangle", json!({"sketch":"Sketch 1","from":[20,20],"to":[120,120]})).unwrap();
                app.run("sketch.corner", json!({"sketch":"Sketch 1","firstEdge":1,"secondEdge":2,"kind":kind,"size":30})).unwrap();
                let sketch = &app.session.active().unwrap().doc.sketches[0];
                let curve = photocraft_vector::flatten_path(&photocraft_engine::sketch::corner_path(sketch, &sketch.corners[0]).unwrap(), 0.1);
                let pair = curve[0].pts.windows(2).nth((curve[0].pts.len() - 2) / 2).unwrap();
                let point = ((pair[0].0 + pair[1].0) * 0.5, (pair[0].1 + pair[1].1) * 0.5);
                let workspace = app.ui.sketch.workspace.as_mut().unwrap();
                workspace.tool = SketchTool::Move;
                workspace.variant = SketchVariant::TwoPoint;
                crate::canvas::testing::clear_of_dialogs(&mut app, [point.0, point.1]);
                crate::canvas::testing::click(&mut app, [point.0, point.1], egui::Modifiers::NONE);
                assert_eq!(app.ui.sketch.workspace.as_ref().unwrap().picked_entities.len(), 2);
                let mut h =
                    Harness::builder().with_context(app.ctx().clone()).with_size(egui::vec2(1200.0, 800.0)).build_ui_state(|ui, app| properties(app, ui), app);
                h.run_steps(3);
                let label = if reconnect { "Restore Sharp Corner" } else { "Delete Corner Curve" };
                h.get_by_role_and_label(Role::Button, label).focus();
                h.run_steps(1);
                h.key_press(egui::Key::Enter);
                h.run_steps(3);
                let sketch = &h.state().session.active().unwrap().doc.sketches[0];
                assert!(sketch.corners.is_empty());
                assert_eq!(photocraft_engine::sketch::path(sketch).is_ok(), reconnect);
                assert!(workspace_path(sketch).is_ok(), "an open result remains visible and editable");
            }
        }
    }

    #[test]
    fn whole_sketch_offsets_can_be_applied_by_keyboard() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width":200,"height":200})).unwrap();
        start_new(&mut app);
        app.run("sketch.rectangle", json!({"sketch":"Sketch 1","from":[20,20],"to":[60,60]})).unwrap();
        let original = app.session.active().unwrap().doc.sketches[0].clone();
        let workspace = app.ui.sketch.workspace.as_mut().unwrap();
        workspace.tool = SketchTool::Move;
        workspace.variant = default_variant(SketchTool::Move);
        let mut h = Harness::builder().with_context(app.ctx().clone()).with_size(egui::vec2(1200.0, 800.0)).build_ui_state(|ui, app| properties(app, ui), app);
        h.run_steps(3);
        h.get_by_role_and_label(Role::SpinButton, "Horizontal offset").focus();
        h.run_steps(1);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text("25".into()));
        h.run_steps(2);
        assert_eq!(h.state().session.active().unwrap().doc.sketches[0], original, "typed offsets preview without committing");
        h.get_by_role_and_label(Role::Button, "Move Sketch").focus();
        h.run_steps(1);
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert_eq!(h.state().session.active().unwrap().doc.sketches[0], photocraft_engine::sketch::translated(&original, [25.0, 0.0]).unwrap());
    }

    #[test]
    fn canvas_trim_repeats_after_a_fillet_without_panning_and_keeps_untrimmed_edges_visible() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.background_jobs = false;
        app.run("file.new", json!({"width":400,"height":400,"background":"white"})).unwrap();
        start_new(&mut app);
        app.run("sketch.rectangle", json!({"sketch":"Sketch 1","from":[10,10],"to":[90,70]})).unwrap();
        app.run("sketch.corner", json!({"sketch":"Sketch 1","firstEdge":1,"secondEdge":2,"kind":"fillet","size":5})).unwrap();
        app.run("sketch.rectangle", json!({"sketch":"Sketch 1","from":[50,40],"to":[130,100]})).unwrap();
        app.ui.sketch.workspace.as_mut().unwrap().tool = SketchTool::Trim;
        crate::canvas::testing::clear_of_dialogs(&mut app, [10.0, 10.0]);
        let view = crate::canvas::active_view(&app).unwrap();
        for at in [[70.0, 70.0], [90.0, 55.0], [70.0, 40.0], [50.0, 55.0]] {
            crate::canvas::testing::move_to(&mut app, at, egui::Modifiers::NONE);
            let sketch = app.session.active().unwrap().doc.sketches[0].normalised();
            let entity = app.ui.sketch.workspace.as_ref().unwrap().hovered_entity.expect("the visible line is targetable");
            let highlighted = photocraft_engine::sketch::trim_path(&sketch, entity, at).unwrap();
            assert!(path_distance(&highlighted, at) < 0.1);
            crate::canvas::testing::click(&mut app, at, egui::Modifiers::NONE);
            assert_eq!(crate::canvas::active_view(&app).unwrap(), view, "consecutive trims use the same viewport");
            let sketch = app.session.active().unwrap().doc.sketches[0].normalised();
            assert!(nearest_entity(&sketch, at, 1.0).is_none(), "the highlighted section is actually gone");
        }
        let sketch = &app.session.active().unwrap().doc.sketches[0];
        let outline = workspace_path(sketch).unwrap();
        assert!(outline.subpaths.iter().any(|path| path.closed), "the joined outer boundary remains a closed profile");
        app.run("sketch.finish", json!({"sketch":"Sketch 1"})).unwrap();
        let selection = app.session.active().unwrap().doc.selection.as_ref().unwrap();
        assert!(selection.rgba(20, 20)[0] > 0.0 && selection.rgba(120, 90)[0] > 0.0);
    }

    #[test]
    fn a_corner_on_a_split_edge_reopens_and_edits_its_original_recipe() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width":160,"height":160})).unwrap();
        start_new(&mut app);
        app.run("sketch.rectangle", json!({"sketch":"Sketch 1","from":[10,10],"to":[100,100]})).unwrap();
        for edges in [[1, 2], [2, 3]] {
            app.run("sketch.corner", json!({"sketch":"Sketch 1","firstEdge":edges[0],"secondEdge":edges[1],"kind":"fillet","size":5})).unwrap();
        }
        let step = app.session.active().unwrap().action_timeline.steps().last().unwrap().clone();
        app.run("sketch.rectangle", json!({"sketch":"Sketch 1","from":[60,40],"to":[130,70]})).unwrap();
        app.run("sketch.trim", json!({"sketch":"Sketch 1","entity":2,"at":[100,55]})).unwrap();
        let count = app.session.active().unwrap().action_timeline.steps().len();
        let edges = app.session.active().unwrap().doc.sketches[0].corners[1].edges;
        edit_corner(&mut app, &step);
        let workspace = app.ui.sketch.workspace.as_mut().unwrap();
        assert_eq!(workspace.picked_entities, edges);
        workspace.corner_size = 6.0;
        sync_corner(&mut app);
        let state = app.session.active().unwrap();
        assert_eq!(state.action_timeline.steps().len(), count);
        assert!(state.action_timeline.steps().iter().all(|step| step.broken.is_none()));
        assert_eq!(state.action_timeline.steps().iter().find(|candidate| candidate.id == step.id).unwrap().params["firstEdge"], step.params["firstEdge"]);
        assert_eq!(state.doc.sketches[0].corners[1].size, 6.0);
    }

    #[test]
    fn canvas_workspace_draws_a_connected_line_loop_and_finishes_to_selection() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.background_jobs = false;
        app.run("file.new", json!({"width":100,"height":100,"background":"white"})).unwrap();
        start_new(&mut app);
        assert!(armed(&app));
        for at in [[10.0, 10.0], [90.0, 10.0], [90.0, 90.0], [10.0, 90.0], [10.0, 10.0]] {
            crate::canvas::testing::clear_of_dialogs(&mut app, at);
            crate::canvas::testing::click(&mut app, at, egui::Modifiers::NONE);
        }
        assert_eq!(app.session.active().unwrap().doc.sketches[0].entities.len(), 4);
        let name = app.ui.sketch.workspace.as_ref().unwrap().sketch.clone();
        app.run("sketch.finish", json!({"sketch":name})).unwrap();
        let selection = app.session.active().unwrap().doc.selection.clone().unwrap();
        assert!(selection.rgba(50, 50)[0] > 0.0);
        assert_eq!(selection.rgba(5, 5)[0], 0.0);
    }

    #[test]
    fn two_edge_picking_rejects_disconnected_edges_and_cancel_preserves_the_document() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.background_jobs = false;
        app.run("file.new", json!({"width":100,"height":100,"background":"white"})).unwrap();
        app.run("sketch.create", json!({"sketch":"Outline","x":10,"y":10,"width":80,"height":80})).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        let history = app.session.active().unwrap().history.current_id();
        let dialog = open(&mut app, "sketch.corner", Some("Outline")).unwrap();
        let click = |app: &mut PhotocraftApp, at| {
            crate::canvas::testing::clear_of_dialogs(app, at);
            crate::canvas::testing::click(app, at, egui::Modifiers::NONE);
        };
        click(&mut app, [50.0, 10.0]);
        assert!(armed(&app));
        click(&mut app, [50.0, 90.0]);
        let fields = app.framework.dialogs.get_by_id::<HostedParamDialog>(dialog).unwrap().fields();
        assert_eq!(fields.int("firstEdge"), Some(1));
        assert_eq!(fields.int("secondEdge"), Some(0));
        assert!(
            crate::notices::shown(&app, app.ctx())
                .iter()
                .any(|(title, _, tone)| title.contains("Those edges are not connected") && *tone == crate::notices::Tone::Bad),
            "an invalid second pick must explain the problem while keeping the first edge: status={}, notices={:?}",
            app.ui.status,
            crate::notices::shown(&app, app.ctx())
        );
        click(&mut app, [10.0, 50.0]);
        let fields = app.framework.dialogs.get_by_id::<HostedParamDialog>(dialog).unwrap().fields();
        assert_eq!((fields.int("firstEdge"), fields.int("secondEdge")), (Some(1), Some(4)));
        assert_eq!(app.session.active().unwrap().doc, before);
        assert_eq!(app.session.active().unwrap().history.current_id(), history);
        crate::dialogs::testing::cancel(&mut app, dialog).unwrap();
        assert!(!armed(&app));
        assert_eq!(app.session.active().unwrap().doc, before);
    }

    #[test]
    fn keyboard_corner_parameters_commit_one_action_and_feed_an_actual_fill() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width":100,"height":100,"background":"white"})).unwrap();
        app.run("sketch.create", json!({"sketch":"Outline","x":10,"y":10,"width":80,"height":80})).unwrap();
        let dialog = open(&mut app, "sketch.corner", Some("Outline")).unwrap();
        let mut h = Harness::builder()
            .with_context(app.ctx().clone())
            .with_size(egui::vec2(1200.0, 800.0))
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(|ui, app| crate::dialogs::run(app, ui), app);
        h.run_steps(4);
        for (label, text) in [("First edge", "1"), ("Second edge", "4"), ("Size", "20")] {
            let node = h.get_by_role_and_label(Role::SpinButton, label);
            node.focus();
            h.run_steps(1);
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
            h.run_steps(1);
            h.event(egui::Event::Text(text.into()));
            h.run_steps(1);
            h.key_press(egui::Key::Tab);
            h.run_steps(3);
        }
        h.get_by_role(Role::Dialog).get_by_label("Top-left corner");
        let before = h.state().session.active().unwrap().action_timeline.steps().len();
        h.get_by_role_and_label(Role::Button, "OK").click();
        h.run_steps(4);
        assert!(h.state().framework.dialogs.get_by_id::<HostedParamDialog>(dialog).is_none());
        let app = h.state_mut();
        assert_eq!(app.session.active().unwrap().action_timeline.steps().len(), before + 1);
        assert!(app.session.active().unwrap().doc.selection.is_none());
        app.run("sketch.selection", json!({"sketch":"Outline"})).unwrap();
        app.run("edit.fill", json!({"contents":"black"})).unwrap();
        let st = app.session.active().unwrap();
        let pixels = st.doc.layer(st.active_layer.unwrap()).unwrap().surface().unwrap();
        assert!(pixels.rgba(11, 11)[0] > pixels.rgba(50, 50)[0], "the rounded corner stays outside the actual fill");
    }

    #[test]
    fn polygon_editor_preserves_its_points_and_refuses_a_document_switch() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width":100,"height":100})).unwrap();
        let params = json!({"sketch":"Triangle","points":[[10,10],[80,10],[10,80]]});
        let dialog = crate::actions::open_recorded_editor(&mut app, "sketch.create", &params).unwrap();
        crate::dialogs::testing::show(&mut app);
        let fields = app.framework.dialogs.get_by_id::<HostedParamDialog>(dialog).unwrap().fields();
        let recorded = crate::filter_dialog::command_params("sketch.create", fields);
        assert_eq!(recorded, params, "a polygon edit never acquires irrelevant rectangle parameters or loses its points");
        app.run("file.new", json!({"width":100,"height":100})).unwrap();
        assert!(crate::dialogs::testing::confirm(&mut app, dialog).is_err(), "OK must not redirect a sketch into another document");
        assert!(app.session.documents().iter().all(|st| st.doc.sketches.is_empty()));
    }
}
