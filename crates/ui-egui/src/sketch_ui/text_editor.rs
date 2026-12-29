use std::ops::Range;
use std::sync::Arc;

use craft::behavior::{CanvasView, DocKey, PointerButton};
use craft::text::ui::editor::{CaretAffinity, CaretLine, EditKind, EditorEnd, HostLine, HostRun, TextEditor, TextEditorHost, TextReplacement, TextSelection};
use craft::ui::canvas::canvas_space;
use photocraft_text::TextLayout;

use super::*;

const EDITOR: DocKey = DocKey::new("photocraft.sketch-text.editor");

#[derive(Clone)]
struct Layout {
    params: Value,
    revision: u64,
    text: Arc<TextLayout>,
    preview: Option<Arc<SketchText>>,
    origin: [f64; 2],
    document: u64,
    step: Option<u64>,
}

fn cache_id() -> egui::Id {
    egui::Id::unique("sketch-text-layout")
}

pub(super) fn begin(draft: &mut SketchTextDraft, click: Option<[f64; 2]>) {
    draft.inline = true;
    draft.canvas_focus = true;
    draft.focus = false;
    draft.click = click;
    draft.selection = TextSelection::new(0, draft.content.chars().count());
}

fn evaluated(app: &mut PhotocraftApp) -> Result<Layout, String> {
    let workspace = app.ui.sketch.workspace.as_ref().ok_or_else(|| tl!("Open a sketch first.").to_owned())?;
    let state = app.session.active().ok_or_else(|| tl!("Open a document first.").to_owned())?;
    let params = workspace.text.params(&workspace.sketch);
    let revision = state.revision;
    if let Some(cached) = app.ctx().data(|data| data.get_temp::<Layout>(cache_id()))
        && cached.params == params
        && cached.revision == revision
        && cached.document == workspace.document
        && cached.step == workspace.text.step
    {
        return Ok(cached);
    }
    let previous = workspace.text.preview.clone().or_else(|| {
        state
            .doc
            .sketches
            .iter()
            .find(|sketch| sketch.id == workspace.sketch)?
            .texts
            .iter()
            .find(|text| Some(text.id) == workspace.text.id)
            .cloned()
            .map(Arc::new)
    });
    let text = photocraft_engine::sketch_text::layout(&params, previous.as_deref()).map_err(|error| error.to_string())?;
    let preview = if workspace.text.content.trim().is_empty() {
        None
    } else {
        Some(Arc::new(
            photocraft_engine::sketch_text::evaluate(&params, workspace.text.id.unwrap_or(1), previous.as_deref()).map_err(|error| error.to_string())?,
        ))
    };
    let cached =
        Layout { params, revision, text: Arc::new(text), preview, origin: workspace.text.origin, document: workspace.document, step: workspace.text.step };
    app.ctx().data_mut(|data| data.insert_temp(cache_id(), cached.clone()));
    Ok(cached)
}

pub(super) fn commit(app: &mut PhotocraftApp) -> bool {
    let Some(draft) = app.ui.sketch.workspace.as_ref().map(|workspace| &workspace.text) else { return true };
    if draft.content.trim().is_empty() {
        if draft.id.is_some() {
            delete_text(app);
        } else if let Some(workspace) = app.ui.sketch.workspace.as_mut() {
            workspace.text.inline = false;
            workspace.text.preview = None;
            app.ui.status = tl!("Empty sketch text discarded.").to_owned();
            app.ui.status_error = false;
        }
    } else {
        return sync_text(app);
    }
    !app.ui.status_error
}

pub(crate) fn show(app: &mut PhotocraftApp, ui: &mut egui::Ui, view: &CanvasView) {
    if !active_workspace(app).is_some_and(|workspace| workspace.tool == SketchTool::Text && workspace.text.inline) {
        return;
    }
    refresh_text_draft(app);
    let layout = match evaluated(app) {
        Ok(layout) => layout,
        Err(error) => {
            if let Some(workspace) = app.ui.sketch.workspace.as_mut()
                && workspace.text.error.as_ref() != Some(&error)
            {
                workspace.text.error = Some(error.clone());
                crate::notices::error(app, error);
            }
            return;
        }
    };
    let Some(workspace) = app.ui.sketch.workspace.as_mut() else { return };
    workspace.text.preview = layout.preview.clone();
    let focus = std::mem::take(&mut workspace.text.canvas_focus);
    let click = workspace.text.click.take();
    let mut selection = workspace.text.selection;
    let (output, updated) = {
        let mut host = Host { app, layout };
        if let Some(click) = click {
            selection = TextSelection::caret_at(host.hit(Point::new(click[0], click[1])).0);
        }
        let bounds = host.layout.text.bounds().unwrap_or([0.0; 4]);
        let a = host.at(bounds[0], bounds[1]);
        let b = host.at(bounds[2], bounds[3]);
        let rect = egui::Rect::from_two_pos(view.to_screen(a), view.to_screen(b)).expand(6.0);
        let output = TextEditor::new(Label::from(&*tl!("Sketch text editor")), &mut host, Bind::bound(&mut selection))
            .doc_key(EDITOR)
            .esc_commits(false)
            .show_at(ui, rect);
        (output, host.layout)
    };
    if focus {
        let _ = focus::request(ui.ctx(), FocusTarget::Doc(EDITOR));
    }
    if let Some(workspace) = app.ui.sketch.workspace.as_mut() {
        workspace.text.selection = selection;
        workspace.text.preview = updated.preview;
    }
    if output.context.is_some() {
        cancel_tool(app);
        return;
    }
    match output.ended {
        Some(EditorEnd::Commit | EditorEnd::Next | EditorEnd::Previous) => {
            if canvas_space(&Env::of(ui).view()).is_some_and(|space| space.background().pressed == Some(PointerButton::Primary)) {
                let frame = ui.ctx().cumulative_frame_nr();
                ui.ctx().data_mut(|data| data.insert_temp(egui::Id::unique("sketch-text-commit-press"), frame));
            }
            commit(app);
        }
        Some(EditorEnd::Cancel) => {
            cancel_tool(app);
        }
        _ => {}
    }
}

pub(super) fn took_commit_press(ctx: &egui::Context) -> bool {
    ctx.data_mut(|data| data.remove_temp::<u64>(egui::Id::unique("sketch-text-commit-press"))).is_some_and(|frame| frame == ctx.cumulative_frame_nr())
}

struct Host<'a> {
    app: &'a mut PhotocraftApp,
    layout: Layout,
}

impl Host<'_> {
    fn at(&self, x: f32, y: f32) -> Point {
        let first = self.layout.text.lines.first().map_or(0.0, |line| line.baseline);
        Point::new(self.layout.origin[0] + f64::from(x), self.layout.origin[1] + f64::from(y - first))
    }

    fn byte(&self, index: usize) -> usize {
        photocraft_text::byte_index(self.text(), index)
    }

    fn chars(&self, range: Range<usize>) -> Range<usize> {
        self.text()[..range.start].chars().count()..self.text()[..range.end].chars().count()
    }
}

impl TextEditorHost for Host<'_> {
    fn text(&self) -> &str {
        self.app.ui.sketch.workspace.as_ref().map_or("", |workspace| workspace.text.content.as_str())
    }

    fn replace(&mut self, range: Range<usize>, text: &str, _kind: EditKind) -> Option<TextReplacement> {
        if range.start > range.end || range.end > self.text().chars().count() {
            crate::notices::error(self.app, tl!("The text selection is no longer available.").to_owned());
            return None;
        }
        let old = self.text().to_owned();
        let selection = TextSelection::new(range.start, range.end);
        let mut next = old.clone();
        next.replace_range(self.byte(range.start)..self.byte(range.end), text);
        self.app.ui.sketch.workspace.as_mut()?.text.content = next;
        match evaluated(self.app) {
            Ok(layout) => self.layout = layout,
            Err(error) => {
                let draft = &mut self.app.ui.sketch.workspace.as_mut()?.text;
                draft.content = old;
                draft.error = Some(error.clone());
                crate::notices::error(self.app, error);
                return None;
            }
        }
        self.app.ui.sketch.workspace.as_mut()?.text.error = None;
        let draft = &mut self.app.ui.sketch.workspace.as_mut()?.text;
        draft.undo.push((old, selection));
        draft.redo.clear();
        let end = range.start + text.chars().count();
        draft.selection = TextSelection::caret_at(end);
        Some(TextReplacement::new(range.start..end, TextSelection::caret_at(end)))
    }

    fn hit(&mut self, at: Point) -> (usize, usize) {
        let origin = self.at(0.0, 0.0);
        photocraft_text::hit_char(&self.layout.text, self.text(), (at.x - origin.x) as f32, (at.y - origin.y) as f32)
    }

    fn caret(&mut self, offset: usize, _affinity: CaretAffinity) -> Option<CaretLine> {
        let (x, top, bottom) = self.layout.text.caret(self.byte(offset));
        Some(CaretLine::new(self.at(x, top), self.at(x, bottom)))
    }

    fn selection_quads(&mut self, range: Range<usize>) -> Vec<[Point; 4]> {
        let (a, b) = (self.byte(range.start), self.byte(range.end));
        self.layout
            .text
            .lines
            .iter()
            .enumerate()
            .filter_map(|(i, line)| {
                let mut selected = self.layout.text.clusters.iter().filter(|c| c.line == i && c.range.start < b && c.range.end > a);
                let first = selected.next()?;
                let (left, right) = selected.fold((first.x, first.x + first.advance), |(lo, hi), c| (lo.min(c.x), hi.max(c.x + c.advance)));
                Some([
                    self.at(left, line.baseline - line.ascent),
                    self.at(right, line.baseline - line.ascent),
                    self.at(right, line.baseline + line.descent),
                    self.at(left, line.baseline + line.descent),
                ])
            })
            .collect()
    }

    fn underline_segments(&mut self, range: Range<usize>) -> Vec<[Point; 2]> {
        self.selection_quads(range).into_iter().map(|q| [q[3], q[2]]).collect()
    }

    fn lines(&mut self) -> Vec<HostLine> {
        self.layout
            .text
            .lines
            .iter()
            .enumerate()
            .map(|(i, line)| {
                let top = self.at(line.x0, line.baseline - line.ascent);
                let bottom = self.at(line.x1, line.baseline + line.descent);
                let text = &self.text()[line.range.clone()];
                let mut groups: Vec<(bool, Vec<&photocraft_text::ClusterInfo>)> = Vec::new();
                for cluster in self.layout.text.clusters.iter().filter(|c| c.line == i) {
                    match groups.last_mut() {
                        Some((rtl, members)) if *rtl == cluster.rtl => members.push(cluster),
                        _ => groups.push((cluster.rtl, vec![cluster])),
                    }
                }
                let runs = groups
                    .into_iter()
                    .map(|(rtl, members)| {
                        let start = members.iter().map(|c| c.range.start).min().unwrap_or(line.range.start);
                        let end = members.iter().map(|c| c.range.end).max().unwrap_or(start);
                        let mut positions = Vec::new();
                        let mut widths = Vec::new();
                        for c in members {
                            let n = self.text()[c.range.clone()].chars().count().max(1);
                            positions.extend((0..n).map(|j| c.x - line.x0 + c.advance * j as f32 / n as f32));
                            widths.extend(std::iter::repeat_n(c.advance / n as f32, n));
                        }
                        HostRun::new(start - line.range.start..end - line.range.start, rtl, positions, widths)
                    })
                    .collect();
                HostLine::new(
                    text.to_owned(),
                    self.chars(line.range.clone()),
                    egui::Rect::from_min_max(egui::pos2(top.x as f32, top.y as f32), egui::pos2(bottom.x as f32, bottom.y as f32)),
                    self.at(0.0, line.baseline).y as f32,
                    runs,
                )
            })
            .collect()
    }

    fn line_range(&mut self, line: usize) -> Range<usize> {
        self.layout.text.lines.get(line).map_or(0..0, |line| self.chars(line.range.clone()))
    }

    fn line_step(&mut self, offset: usize, affinity: CaretAffinity, lines: i32) -> (usize, CaretAffinity) {
        let x = self.layout.text.caret(self.byte(offset)).0;
        (photocraft_text::line_step(&self.layout.text, self.text(), offset, x, lines), affinity)
    }

    fn line_edge(&mut self, offset: usize, affinity: CaretAffinity, end: bool) -> (usize, CaretAffinity) {
        (photocraft_text::line_edge(&self.layout.text, self.text(), offset, end), affinity)
    }
}

pub(crate) fn history_enabled(app: &PhotocraftApp, command: &str) -> Option<bool> {
    let workspace = active_workspace(app).filter(|workspace| workspace.text.inline)?;
    match command {
        "edit.undo" | "history.stepBackward" => Some(!workspace.text.undo.is_empty()),
        "edit.redo" | "history.stepForward" => Some(!workspace.text.redo.is_empty()),
        _ => None,
    }
}

pub(crate) fn history(app: &mut PhotocraftApp, command: &str) -> Option<Result<Value, String>> {
    let back = match command {
        "edit.undo" | "history.stepBackward" => true,
        "edit.redo" | "history.stepForward" => false,
        _ => return None,
    };
    let workspace = app.ui.sketch.workspace.as_mut()?;
    if !workspace.text.inline || app.session.active().is_none_or(|state| state.doc.id.0 != workspace.document) {
        return None;
    }
    let draft = &mut workspace.text;
    let previous = if back { draft.undo.pop() } else { draft.redo.pop() };
    let Some((text, selection)) = previous else {
        app.ui.status = if back { tl!("No more sketch text edits to undo.") } else { tl!("No sketch text edits to redo.") }.to_owned();
        app.ui.status_error = false;
        return Some(Ok(json!({"sketchTextDraft":true,"changed":false})));
    };
    let old = (std::mem::replace(&mut draft.content, text), std::mem::replace(&mut draft.selection, selection));
    if back {
        draft.redo.push(old);
    } else {
        draft.undo.push(old);
    }
    draft.canvas_focus = true;
    app.ctx().request_repaint();
    Some(Ok(json!({"sketchTextDraft":true,"changed":true})))
}
