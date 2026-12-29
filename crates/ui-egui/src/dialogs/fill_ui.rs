//! Edit › Fill… (Shift+F5, Shift+Backspace): Photoshop's Fill dialog in front of `edit.fill`.
//!
//! Contents (Foreground, Background, Color, Content-Aware, Pattern, History, Black, 50% Gray,
//! White) with the content's own options, then Blending: Mode, Opacity and Preserve
//! Transparency. A local colour picker edits this fill without changing the toolbox colours.
//! Fills preview on the canvas without editing the document. Gradient creates a separate
//! editable fill layer. OK remembers successful pixel-fill choices.

use craft::color_ui::CmykModel;
use craft::color_ui::ui::{ColorPicker, PickedColor};
use craft::theme::{ColorModel, FloatRgbModel, Srgba, builtin_models};
use craft::ui::contract::Bind;
use craft::ui::dialog::DialogId;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::Label;
use craft::ui::runtime::memory::{MemoryStage, SaveKey, saved_value, set_saved_value};
use craft::ui::runtime::requests::ColorRequest;
use craft::ui::value_drag::SliderScale;
use photocraft_color::BlendMode;
use photocraft_engine::color_cmds::ColorExt;
use photocraft_engine::fill_cmds::REMEMBERED_COLOR;
use serde_json::{Value, json};

use crate::PhotocraftApp;
use crate::dialogs::blend_options::{
    BEHIND, CLEAR, blending_params, blending_rows, forced_preserve_transparency, opening_fields, remember_blending, with_painting_modes,
};
use crate::dialogs::params::{captured, open_param};

/// The command of the dialog, which is also its dialog key.
pub const COMMAND: &str = "edit.fill";
const REMEMBER: &str = "photocraft.dialog.edit.fill";
const REMEMBER_INKS: &str = "photocraft.dialog.edit.fill.inks";
const CONTEXT: &str = "__fillContext";
const GRADIENT: &str = "layer.newFillLayer.gradient";

/// The Contents menu: (param, label), in Photoshop's order. Color… opens the Color Picker on every choice (#17470).
pub const CONTENTS: [(&str, &str); 9] = [
    ("foreground", "Foreground Color"),
    ("background", "Background Color"),
    ("color", "Color…"),
    ("contentAware", "Content-Aware"),
    ("pattern", "Pattern"),
    ("history", "History"),
    ("black", "Black"),
    ("gray", "50% Gray"),
    ("white", "White"),
];

/// The Contents Fill opens on and Alt+Reset restores: Content-Aware, as in the reference (#14642).
const DEFAULT_CONTENTS: &str = "contentAware";
/// The Contents that stands in for Content-Aware where it can't fill.
const NO_SELECTION_CONTENTS: &str = "foreground";

/// Whether Content-Aware can fill `target`: it fills a selection from around it, and only on layer pixels (the engine
/// refuses masks, alpha channels and Quick Mask).
fn surroundings_available(app: &PhotocraftApp, target: &Value) -> bool {
    let pixels = !matches!(target.as_str(), Some("mask" | "filterMask" | "vectorMask" | "quickMask")) && target.get("channel").is_none();
    // An 8-bit Multichannel document whose pixels live only in the ink channels writes every ink
    // channel; `edit.fill` refuses Content-Aware there, so Foreground is the supported default for
    // open and reset (#17479). A real layer keeps the ordinary layer path.
    let layerless_inks = pixels && target.as_str() == Some("pixels") && app.session.active().is_some_and(|st| st.doc.is_multichannel_inks_only());
    pixels && !layerless_inks && app.session.active().is_some_and(|st| st.doc.selection.is_some())
}

/// The Contents the dialog opens on when nothing is remembered, which Alt+Reset also restores: where Content-Aware
/// can't fill (no selection, #17461; a mask, alpha channel or Quick Mask) Foreground Color, whatever the default is. A
/// remembered Content-Aware is dropped there too, as the entry is greyed; neither is saved, so the next open where it
/// can fill shows the remembered or default Contents again.
fn opening_contents(surroundings: bool) -> &'static str {
    if surroundings { DEFAULT_CONTENTS } else { NO_SELECTION_CONTENTS }
}

/// Marks the Fill that Delete / Backspace opens with a selection on the Background (#18438).
fn delete_key_id() -> egui::Id {
    egui::Id::unique("photocraft.fill.deleteKeyBackground")
}

/// Runs `f`, which opens Fill for Delete / Backspace with a selection on the Background (#18438): that Fill starts on
/// Content-Aware, Color Adaptation on, Normal, 100 % and Preserve Transparency off, whatever an earlier Fill
/// remembered, and doesn't remember its own values. Edit › Fill and its other keys are unchanged.
pub(crate) fn opened_by_delete_key<R>(ctx: &egui::Context, f: impl FnOnce() -> R) -> R {
    ctx.data_mut(|d| d.insert_temp(delete_key_id(), true));
    let r = f();
    ctx.data_mut(|d| d.remove::<bool>(delete_key_id()));
    r
}

/// The blend modes Fill greys on a mask or a single channel (#17488, #27910): the colour-only modes, which one channel
/// can't take, and Behind and Clear.
const CHANNEL_GREYED_MODES: [BlendMode; 6] =
    [BlendMode::DarkerColor, BlendMode::LighterColor, BlendMode::Hue, BlendMode::Saturation, BlendMode::Color, BlendMode::Luminosity];

/// The target Fill edits: a layer mask or channel the panels target, else the paint target.
fn fill_target(app: &PhotocraftApp) -> Value {
    let target = app.with_mask_target(COMMAND, json!({}));
    if let Some(target) = target.get("target") {
        return target.clone();
    }
    // Every ink of a Multichannel document targeted (#19850): Fill writes every ink through the layer pixels' path, as
    // `edit.fill` reads that target, not the first ink alone that the canvas paints first.
    if app.session.active().is_some_and(|st| st.channel_view.all_inks && st.doc.mode == photocraft_doc::ColorMode::Multichannel) {
        return json!("pixels");
    }
    crate::canvas::paint_target(app)
}

/// Whether Fill opens on the Quick Mask channel.
fn quick_mask(app: &PhotocraftApp) -> bool {
    fill_target(app).as_str() == Some("quickMask")
}

/// Whether Fill's `target` (as `edit.fill` takes it) is one channel: a mask, the Quick Mask, an alpha or spot channel, or
/// a colour channel targeted alone (#27910). Two or more colour channels together are not measured and keep every option.
fn single_channel(target: &Value) -> bool {
    photocraft_engine::channel_cmds::gray_target(&json!({ "target": target })).is_some()
        || target.get("color").is_some()
        || target.get("colors").and_then(Value::as_array).is_some_and(|colors| colors.len() == 1)
}

/// The keys of the Mode entries greyed on a [`single_channel`].
fn channel_greyed_keys() -> impl Iterator<Item = String> {
    CHANNEL_GREYED_MODES.iter().map(|m| m.key().to_string()).chain(["behind".to_string(), "clear".to_string()])
}

/// Whether Fill's `target` (as `edit.fill` takes it) has transparency for Behind and Clear: not the Background
/// layer, a mask, a channel, or an Indexed Color or Bitmap document.
fn has_transparency(app: &PhotocraftApp, target: &Value) -> bool {
    let Some(st) = app.session.active() else { return false };
    if photocraft_engine::fill_cmds::normal_is_threshold(st.doc.mode) {
        return false;
    }
    if st.active_layer.is_some_and(|id| st.doc.is_background(id)) && target.as_str() == Some("pixels") {
        return false;
    }
    photocraft_engine::channel_cmds::read_target_surface(&st.doc, st.active_layer, &json!({ "target": target })).is_ok_and(|s| s.format().alpha)
}

/// The Contents entries Fill greys now: the dialog's list and the selection bar's fill menu (#29038).
pub(crate) fn greyed_contents(app: &PhotocraftApp) -> Vec<&'static str> {
    let target = fill_target(app);
    let mut greyed = greyed_on(app, quick_mask(app), surroundings_available(app, &target));
    if !gradient_available(app, &target) {
        greyed.push("gradient");
    }
    greyed
}

fn gradient_available(app: &PhotocraftApp, target: &Value) -> bool {
    target.as_str() == Some("pixels") && photocraft_engine::commands::find(GRADIENT).is_some_and(|command| (command.enabled)(&app.session).is_ok())
}
/// Content-Aware is listed greyed where it can't fill, as in the reference without a selection (#17462).
/// History is greyed whenever `edit.fill` would refuse its source, by the engine's own check (#17464). On the Quick
/// Mask channel the fill from surroundings and History are greyed too (#17488). Indexed Color and Bitmap documents
/// also grey the entries `edit.fill` refuses there (#17476).
fn greyed_on(app: &PhotocraftApp, quick_mask: bool, surroundings: bool) -> Vec<&'static str> {
    let st = app.session.active();
    let mut greyed = st.map_or(&[][..], |st| photocraft_engine::fill_cmds::greyed_contents(st.doc.mode)).to_vec();
    if !surroundings {
        greyed.push("contentAware");
    }
    if quick_mask || st.is_none_or(|st| !photocraft_engine::history_source::fill_source_usable(st)) {
        greyed.push("history");
    }
    greyed.sort_unstable();
    greyed.dedup();
    greyed
}

/// The Preserve Transparency `target` forces, `None` where the user sets it. It has no meaning on a mask or a channel:
/// greyed off there (#17488, #27910).
fn forced_preserve(app: &PhotocraftApp, target: &Value) -> Option<bool> {
    if single_channel(target) { Some(false) } else { forced_preserve_transparency(app, target) }
}

/// The dialog's rows, with the Preserve Transparency the target forces; `surroundings` is [`surroundings_available`].
fn rows(app: &PhotocraftApp, first_pattern: Option<String>, preserve: Option<bool>, surroundings: bool) -> Vec<Param> {
    rows_on(app, first_pattern, preserve, surroundings, &fill_target(app))
}

fn rows_on(app: &PhotocraftApp, first_pattern: Option<String>, preserve: Option<bool>, surroundings: bool, target: &Value) -> Vec<Param> {
    let quick_mask = target.as_str() == Some("quickMask");
    let mut contents: Vec<_> = CONTENTS.iter().map(|(k, l)| (k.to_string(), Label::from(tl!(l)))).collect();
    contents.push(("gradient".into(), Label::from(tl!("Gradient (new layer)"))));
    // Three groups, as in the reference: the colours, then Content-Aware, Pattern and History, then Black, 50% Gray and
    // White, each below a separator (#14643). The indexes are positions in `CONTENTS`.
    let mut contents =
        Param::new("contents", tl!("Contents:"), ParamKind::choice(contents, Some(opening_contents(surroundings).into()))).separated_at(3).separated_at(6);
    let mut greyed = greyed_on(app, quick_mask, surroundings);
    if !gradient_available(app, target) {
        greyed.push("gradient");
    }
    if !greyed.is_empty() {
        contents = contents.disabled_options(greyed);
    }
    // Each choice of Color…, also while it is the current one, opens "Color Picker (Fill Color)" at the colour under
    // `color`, which has no row of its own (#17470).
    contents = contents.option_picks_color("color", "color", tl!("Fill Color"));
    let mut rows = vec![
        contents,
        color_row(app).visible_when_in("contents", ["foreground", "background", "color", "black", "gray", "white"]),
        Param::new("pattern", tl!("Custom Pattern:"), ParamKind::pattern(first_pattern)).visible_when("contents", "pattern"),
        // Script lays the pattern out tile by tile in the chosen script's own dialog, opened by OK (#17428).
        Param::new("script", tl!("Script"), ParamKind::bool(false)).visible_when("contents", "pattern"),
        Param::new("scriptName", tl!("Script"), ParamKind::choice(super::fill_script_ui::script_options(), Some("brickFill".into())))
            .visible_when("contents", "pattern")
            .enabled_when("script", true)
            .hide_caption()
            .beside_previous(),
        Param::new("colorAdaptation", tl!("Color Adaptation"), ParamKind::bool(true)).visible_when("contents", "contentAware"),
        Param::content_line("__scriptPreviewNote", tl!("Scripted patterns preview in the next dialog.")).visible_when("contents", "pattern"),
    ];
    let [r, g, b, _] = app.session.tools.foreground;
    let [br, bg, bb, _] = app.session.tools.background;
    rows.extend(
        [
            Param::content_line(
                "__gradientNote",
                tl!("Creates an editable gradient layer above the active layer. A selection becomes its mask; the original pixels stay unchanged."),
            ),
            Param::new("from", tl!("Start color:"), ParamKind::color(Some([r, g, b]))),
            Param::new("to", tl!("End color:"), ParamKind::color(Some([br, bg, bb]))),
            Param::new(
                "style",
                tl!("Style:"),
                ParamKind::choice(
                    [("linear", "Linear"), ("radial", "Radial"), ("angle", "Angle"), ("reflected", "Reflected"), ("diamond", "Diamond")]
                        .into_iter()
                        .map(|(key, label)| (key.into(), Label::from(tl!(label))))
                        .collect(),
                    Some("linear".into()),
                ),
            ),
            Param::new("angle", tl!("Angle:"), ParamKind::angle(90.0)),
            Param::new("scale", tl!("Scale (%):"), ParamKind::range(1.0, 1000.0, 100.0, SliderScale::Linear)),
            Param::new("reverse", tl!("Reverse"), ParamKind::bool(false)),
            Param::new("dither", tl!("Dither"), ParamKind::bool(true)),
        ]
        .into_iter()
        .map(|row| row.visible_when("contents", "gradient")),
    );
    // A lock forces Preserve Transparency on. An editable checkbox keeps its value
    // when the user switches back from Behind or Clear (#16707).
    let transparency = preserve.is_none() && has_transparency(app, target);
    rows.extend(blending_rows(app, preserve, true).into_iter().map(|row| match row.key.as_str() {
        "mode" => with_painting_modes(row, transparency).visible_when_in("contents", CONTENTS.map(|(key, _)| key)),
        "preserveTransparency" => {
            row.enabled_when_in("mode", BlendMode::LAYER_MODES.map(|m| m.key())).visible_when_in("contents", CONTENTS.map(|(key, _)| key))
        }
        _ => row.visible_when_in("contents", CONTENTS.map(|(key, _)| key)),
    }));
    if single_channel(target) {
        // The modes the document greys stay greyed; the channel adds its own (#17488, #27910).
        for row in rows.iter_mut().filter(|row| row.key == "mode") {
            let greyed: Vec<String> =
                BlendMode::LAYER_MODES.iter().map(|m| m.key().to_string()).filter(|k| !row.option_enabled(k)).chain(channel_greyed_keys()).collect();
            *row = row.clone().disabled_options(greyed);
        }
    }
    // Enter on a closed list is the dialog's OK, as in the reference application; Space and Alt+Down open the list.
    rows.into_iter().map(|row| if matches!(row.key.as_str(), "contents" | "scriptName" | "mode") { row.choice_submits_on_enter(true) } else { row }).collect()
}

fn color_row(app: &PhotocraftApp) -> Param {
    let exact = app.session.active().is_some_and(|st| st.doc.depth == photocraft_doc::SampleType::F32);
    let converter = crate::color_picker_ui::document_converter(app).unwrap_or_else(|| app.session.color().working_cmyk_converter());
    Param::custom("color", tl!("Fill Color"), move |ui, fields, cx| {
        let color = Srgba::from_rgb_array(fields.color("color").unwrap_or([0.0; 3]));
        let inks = crate::color_picker_ui::request_inks(fields, "color", color);
        let picked = inks.map_or_else(|| PickedColor::rgb(color), |inks| PickedColor::in_model(color, crate::color_picker_ui::inks_model(inks)));
        let cmyk = CmykModel::new(converter.clone());
        let rgb = FloatRgbModel::raw();
        let mut models: Vec<&dyn ColorModel> = builtin_models().into_iter().filter(|model| model.default_on().compact).collect();
        if exact {
            for model in &mut models {
                if model.id() == "rgb" {
                    *model = &rgb;
                }
            }
        }
        models.push(&cmyk);
        let out = ColorPicker::new(tl!("Fill Color"), Bind::given(picked)).models(models).hex_unfocused(true).show(ui);
        cx.gesture(&out.events);
        for event in &out.events {
            if let Some(picked) = event.landed() {
                fields.set("color", FieldValue::Color(picked.color.to_rgb_array()));
                fields
                    .set(crate::color_picker_ui::ink_field("color"), crate::color_picker_ui::ink_value(picked.color, crate::color_picker_ui::inks_of(picked)));
                fields.set("contents", "color");
            }
        }
        out.response
    })
    .full_width()
    .companions(["colorCmyk"])
    .on_set(|fields, key, value| {
        if key == "colorCmyk" {
            let inks: [f32; 4] = serde_json::from_value(value).map_err(|error| error.to_string())?;
            if !inks.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)) {
                return Err(tl!("CMYK values must be between 0 and 1.").into());
            }
            let rgb = fields.color("color").ok_or_else(|| tl!("Choose a fill color first.").to_string())?;
            fields.set(key, crate::color_picker_ui::ink_value(Srgba::from_rgb_array(rgb), Some(inks)));
        } else {
            let color = value.as_str().and_then(crate::color_picker_ui::parse_hex).or_else(|| serde_json::from_value::<[f32; 3]>(value).ok());
            let color = color.filter(|color| color.iter().all(|v| v.is_finite())).ok_or_else(|| tl!("A fill color must be RGB or a hex color.").to_string())?;
            fields.set(key, FieldValue::Color(color));
            fields.set("colorCmyk", crate::color_picker_ui::ink_value(Srgba::from_rgb_array(color), None));
        }
        Ok(())
    })
}

/// Photoshop's Fill defaults, which Alt+Reset restores instead of the last-used values; a forced Preserve Transparency
/// keeps its state.
fn defaults(foreground: [f32; 3], first_pattern: Option<String>, inks: Option<[f32; 4]>, preserve: Option<bool>) -> DialogFields {
    let mut f = DialogFields::new();
    f.set("contents", DEFAULT_CONTENTS);
    f.set("color", FieldValue::Color(foreground));
    f.set(crate::color_picker_ui::ink_field("color"), crate::color_picker_ui::ink_value(craft::theme::Srgba::from_rgb_array(foreground), inks));
    if let Some(id) = first_pattern {
        f.set("pattern", id);
    }
    f.set("colorAdaptation", true);
    f.set("mode", BlendMode::Normal.key().to_string());
    f.set("opacity", 100.0);
    f.set("preserveTransparency", preserve.unwrap_or(false));
    f
}

/// Open Fill with the current editing target captured, so live UI changes cannot redirect confirmation.
pub fn open(app: &mut PhotocraftApp) -> DialogId {
    open_with(app, None)
}

/// Opens the full Fill form on a recorded step, never on the last-used dialog settings.
pub(crate) fn open_recorded(app: &mut PhotocraftApp, values: &Value) -> Result<DialogId, String> {
    if !values.is_object() && !values.is_null() {
        return Err(tl!("Fill parameters must be an object.").into());
    }
    if values.get("script").is_some_and(|value| !value.is_null() && value != &json!(false)) {
        return Err(tl!("Scripted pattern fills cannot yet be edited in this dialog.").into());
    }
    app.session.precheck(COMMAND, values).map_err(|error| error.to_string())?;
    let mut values = values.clone();
    if let Some(color) = values.get("color").filter(|color| !color.is_null()) {
        let rgba = color
            .as_str()
            .and_then(crate::color_picker_ui::parse_hex)
            .or_else(|| serde_json::from_value::<[f32; 3]>(color.clone()).ok())
            .map(|[r, g, b]| [r, g, b, 1.0])
            .or_else(|| serde_json::from_value::<[f32; 4]>(color.clone()).ok())
            .filter(|color| color.iter().all(|v| v.is_finite()))
            .ok_or_else(|| tl!("This recorded fill color cannot be represented in the Fill dialog.").to_string())?;
        if rgba[3] != 1.0 {
            return Err(tl!("Recorded fills with color alpha cannot yet be edited in this dialog.").into());
        }
        values["color"] = json!([rgba[0], rgba[1], rgba[2]]);
    }
    Ok(open_with(app, Some(&values)))
}

fn open_with(app: &mut PhotocraftApp, recorded: Option<&Value>) -> DialogId {
    let target = fill_target(app);
    let target = recorded.and_then(|values| values.get("target")).cloned().unwrap_or(target);
    // Alpha and Quick Mask belong to the document, independently of its active layer.
    let layer_bound = target.as_str() != Some("quickMask") && target.get("channel").is_none();
    let preserve = forced_preserve(app, &target);
    let surroundings = surroundings_available(app, &target);
    let mut held = json!({ "target": target });
    if let Some(st) = app.session.active() {
        held["document"] = json!(st.doc.id.0);
        held["exactRgb"] = json!(st.doc.depth == photocraft_doc::SampleType::F32);
        if layer_bound {
            held["layer"] = json!(st.active_layer);
        }
    }
    let [r, g, b, _] = app.session.tools.foreground;
    let first = app.session.patterns.items.first().map(|p| p.id.clone());
    let patterns = crate::panels::preset_browser::pattern_swatches(app);
    let mut rows =
        if recorded.is_some() { rows_on(app, first.clone(), preserve, surroundings, &target) } else { rows(app, first.clone(), preserve, surroundings) };
    if recorded.is_some() {
        for row in &mut rows {
            match row.key.as_str() {
                "contents" => *row = row.clone().disabled_options(["gradient"]),
                "script" | "scriptName" => *row = row.clone().visible_when("__scriptEditor", true),
                _ => {}
            }
        }
    }
    let inks = crate::color_picker_ui::ink_value(craft::theme::Srgba::rgb(r, g, b), app.session.tools.picked_role_cmyk(0));
    let mut reset = defaults([r, g, b], first.clone(), app.session.tools.picked_role_cmyk(0), preserve);
    reset.set("contents", opening_contents(surroundings));
    let delete_key = app.ctx().data(|d| d.get_temp::<bool>(delete_key_id())).unwrap_or(false);
    let mut fields = opening_fields(app.ctx(), COMMAND);
    // The picker starts on the remembered fill colour, which the dialog keeps over this one; the foreground until then.
    fields.set("color", FieldValue::Color([r, g, b]));
    let remembered: Option<DialogFields> = MemoryStage::peek_saved(app.ctx(), &SaveKey::named(REMEMBER_INKS));
    let remembered_inks = remembered.as_ref().and_then(|saved| saved.get(&crate::color_picker_ui::ink_field("color"))).cloned();
    fields.set(crate::color_picker_ui::ink_field("color"), remembered_inks.unwrap_or(inks));
    if recorded.is_none() {
        remembered_color(app, &mut fields);
    }
    if let Some(values) = recorded {
        fields = defaults([r, g, b], first, None, preserve);
        fields.set("contents", values.get("contents").and_then(Value::as_str).unwrap_or("color"));
        for key in ["contents", "pattern", "colorAdaptation", "mode", "opacity", "preserveTransparency"] {
            if let Some(value) = values.get(key).filter(|value| !value.is_null()) {
                let field = match value {
                    Value::String(value) => FieldValue::Text(value.clone()),
                    Value::Bool(value) => FieldValue::Bool(*value),
                    _ => value.as_f64().map(FieldValue::Number).unwrap_or_else(|| FieldValue::Json(value.clone())),
                };
                fields.set(key, field);
            }
        }
        let rgb = values
            .get("color")
            .and_then(|value| value.as_str().and_then(crate::color_picker_ui::parse_hex).or_else(|| serde_json::from_value::<[f32; 3]>(value.clone()).ok()));
        if let Some(rgb) = rgb {
            fields.set("color", FieldValue::Color(rgb));
        }
        let inks = values.get("colorCmyk").and_then(|value| serde_json::from_value::<[f32; 4]>(value.clone()).ok());
        let color = Srgba::from_rgb_array(rgb.unwrap_or([r, g, b]));
        fields.set("colorCmyk", crate::color_picker_ui::ink_value(color, inks));
        held["recorded"] = values.clone();
    }
    fields.set(CONTEXT, FieldValue::Json(held.clone()));
    reset.set(CONTEXT, FieldValue::Json(held.clone()));
    let title = Label::from(tl!("Fill"));
    if delete_key || recorded.is_some() {
        if delete_key && recorded.is_none() {
            fields.set("contents", "contentAware");
            fields.set("colorAdaptation", true);
            fields.set("mode", BlendMode::Normal.key().to_string());
            fields.set("opacity", 100.0);
            fields.set("preserveTransparency", preserve.unwrap_or(false));
        }
        return crate::dialogs::params::open_param_unsaved(app, COMMAND, fields, held, move |fields| {
            let preview = previews(fields);
            ParamDialog::new(COMMAND, title.clone(), rows.clone())
                .values(Bind::bound(fields))
                .previews(preview)
                .reset_to(reset.clone())
                .patterns(crate::panels::preset_browser::pattern_source(patterns.clone()))
        });
    }
    open_param(app, COMMAND, fields, held, move |fields| {
        let preview = previews(fields);
        ParamDialog::new(COMMAND, title.clone(), rows.clone())
            .values(Bind::bound(fields))
            .previews(preview)
            .remember(SaveKey::named(REMEMBER))
            .reset_to(reset.clone())
            .patterns(crate::panels::preset_browser::pattern_source(patterns.clone()))
    })
}

/// Opens Fill on `contents`, a [`CONTENTS`] key, for the selection bar's fill menu (#29038): Color Adaptation on, Script
/// off, Normal, 100 % and Preserve Transparency off (on where a transparency lock forces it), whatever an earlier Fill
/// remembered. The colour and the pattern stay the last used ones, and OK remembers the choices as for Edit › Fill.
/// `color` also opens the Color Picker over the dialog, as choosing Color… in its list does; its Cancel leaves Fill open.
pub(crate) fn open_on(app: &mut PhotocraftApp, contents: &'static str) -> DialogId {
    let preserve = forced_preserve(app, &fill_target(app)).unwrap_or(false);
    let id = open(app);
    let Some(dialog) = app.framework.dialogs.get_mut_by_id::<HostedParamDialog>(id) else { return id };
    dialog.set_field("contents", contents.into());
    dialog.set_field("colorAdaptation", true.into());
    dialog.set_field("script", false.into());
    dialog.set_field("mode", BlendMode::Normal.key().to_string().into());
    dialog.set_field("opacity", 100.0.into());
    dialog.set_field("preserveTransparency", preserve.into());
    if contents == "color" {
        let color = dialog.fields().color("color").map(craft::theme::Srgba::from_rgb_array);
        crate::color_picker_ui::open_for_request(app, id, ColorRequest::new("color", color).title(tl!("Fill Color")));
    }
    id
}

/// The `edit.fill` params that fill what the dialog would fill, with `contents` and no dialog.
pub(crate) fn params_for(app: &PhotocraftApp, contents: &str) -> Value {
    json!({ "contents": contents, "target": fill_target(app) })
}

/// The colour of the last successful Color fill, from the dialog or a script ([`REMEMBERED_COLOR`]): Color starts on it,
/// with its inks when the fill gave some (#17471). The dialog opens with its remembered values over `fields`, so the
/// colour goes into them; Contents and the other choices stay as remembered.
fn remembered_color(app: &PhotocraftApp, fields: &mut DialogFields) {
    let Some(entry) = app.session.prefs().dialogs.get(REMEMBERED_COLOR) else { return };
    let exact = app
        .session
        .active()
        .filter(|st| st.doc.depth == photocraft_doc::SampleType::F32)
        .and_then(|_| entry.get("exactRgb"))
        .and_then(|value| serde_json::from_value::<[f32; 3]>(value.clone()).ok())
        .filter(|rgb| rgb.iter().all(|value| value.is_finite()));
    let Some(color) = exact.or_else(|| entry.get("color").and_then(Value::as_str).and_then(crate::color_picker_ui::parse_hex)) else { return };
    // The opener's key, which replaces REMEMBER: the one the dialog reads and OK writes.
    let key = SaveKey::named(crate::dialogs::params::memory_scope(COMMAND));
    let mut saved = MemoryStage::peek_saved::<Option<DialogFields>>(app.ctx(), &key).unwrap_or_default();
    if saved.color("color") != Some(color) {
        saved.set("color", FieldValue::Color(color));
        set_saved_value(app.ctx(), &key, Some(saved));
    }
    fields.set("color", FieldValue::Color(color));
    // Always replaced: inks an earlier fill of the same RGB left behind must not ride along with an RGB-only fill.
    let inks: Option<[f32; 4]> = entry.get("colorCmyk").and_then(|v| serde_json::from_value(v.clone()).ok());
    fields.set(crate::color_picker_ui::ink_field("color"), crate::color_picker_ui::ink_value(craft::theme::Srgba::from_rgb_array(color), inks));
}

/// The `edit.fill` params of the dialog's fields: only the options of the chosen contents, and the captured target.
pub fn params(f: &DialogFields, held: &Value) -> Value {
    let contents = f.text("contents").unwrap_or("foreground");
    let mut p = blending_params(f);
    if matches!(f.text("mode"), Some(BEHIND | CLEAR)) {
        // The disabled box keeps its value in the dialog only.
        p.remove("preserveTransparency");
    }
    p.insert("contents".into(), json!(contents));
    match contents {
        "color" => {
            if let Some(c) = f.color("color") {
                p.insert("color".into(), crate::color_picker_ui::PickerDomain::for_form(held).color_value(craft::theme::Srgba::from_rgb_array(c)));
                if let Some(inks) = crate::color_picker_ui::request_inks(f, "color", craft::theme::Srgba::from_rgb_array(c)) {
                    p.insert("colorCmyk".into(), json!(inks));
                }
            }
        }
        "pattern" => {
            if let Some(id) = f.text("pattern") {
                p.insert("pattern".into(), json!(id));
            }
            if f.bool("script") == Some(true) {
                p.insert("script".into(), json!(f.text("scriptName").unwrap_or("brickFill")));
            }
        }
        "contentAware" => {
            if let Some(on) = f.bool("colorAdaptation") {
                p.insert("colorAdaptation".into(), json!(on));
            }
        }
        _ => {}
    }
    if let Some(target) = held.get("target") {
        p.insert("target".into(), target.clone());
    }
    Value::Object(p)
}

/// Recorded editors use the same content-specific conversion and captured target as ordinary Fill.
pub(crate) fn recorded_params(fields: &DialogFields) -> Value {
    let held = match fields.get(CONTEXT) {
        Some(FieldValue::Json(held)) => held.clone(),
        _ => Value::Null,
    };
    let mut result = held.get("recorded").and_then(Value::as_object).cloned().unwrap_or_default();
    for key in ["contents", "color", "colorCmyk", "pattern", "script", "colorAdaptation", "mode", "opacity", "preserveTransparency", "target"] {
        result.remove(key);
    }
    if let Value::Object(params) = params(fields, &held) {
        result.extend(params);
    }
    Value::Object(result)
}

fn previews(fields: &DialogFields) -> bool {
    !(fields.text("contents") == Some("pattern") && fields.bool("script") == Some(true))
}

/// Preview the same command and captured target as OK.
pub(crate) fn preview_params(app: &PhotocraftApp, dialog: DialogId, fields: &DialogFields) -> Option<(String, Value)> {
    if !previews(fields) {
        return None;
    }
    let held = captured(app, COMMAND);
    let st = app.session.active()?;
    if held.get("document").and_then(Value::as_u64) != Some(st.doc.id.0) || held.get("layer").is_some_and(|layer| layer != &json!(st.active_layer)) {
        return None;
    }
    if fields.text("contents") == Some("gradient") {
        let mut params = gradient_params(fields).ok()?;
        if let Some(picker) = crate::color_picker_ui::top(app)
            && let Some(crate::color_picker_ui::PickTarget::Request { parent, key, domain }) = crate::color_picker_ui::target(app, picker)
            && *parent == dialog
            && matches!(key.as_str(), "from" | "to")
            && let Some(picked) = app.framework.dialogs.get_by_id::<craft::color_ui::ui::ColorPickerDialog>(picker).and_then(|picker| picker.current())
        {
            params[key] = domain.color_value(picked.color);
        }
        return Some((GRADIENT.to_owned(), params));
    }
    let mut params = recorded_params(fields);
    if fields.text("contents") == Some("color")
        && let Some(picker) = crate::color_picker_ui::top(app)
        && let Some(crate::color_picker_ui::PickTarget::Request { parent, key, domain }) = crate::color_picker_ui::target(app, picker)
        && *parent == dialog
        && key == "color"
        && let Some(picked) = app.framework.dialogs.get_by_id::<craft::color_ui::ui::ColorPickerDialog>(picker).and_then(|picker| picker.current())
    {
        params["color"] = domain.color_value(picked.color);
        params.as_object_mut()?.remove("colorCmyk");
        if let Some(inks) = crate::color_picker_ui::inks_of(&picked) {
            params["colorCmyk"] = json!(inks);
        }
    }
    let role = match fields.text("contents") {
        Some("foreground") => Some(0),
        Some("background") => Some(1),
        _ => None,
    };
    if let Some(role) = role {
        let color = if role == 0 { app.session.tools.foreground } else { app.session.tools.background };
        params["contents"] = json!("color");
        params["color"] = json!(color);
        if color[3] >= 1.0
            && let Some(inks) = app.session.tools.picked_role_cmyk(role)
        {
            params["colorCmyk"] = json!(inks);
        }
    }
    Some((COMMAND.to_owned(), params))
}

fn gradient_params(fields: &DialogFields) -> Result<Value, String> {
    let from = fields.color("from").ok_or_else(|| tl!("Choose the gradient start color.").to_string())?;
    let to = fields.color("to").ok_or_else(|| tl!("Choose the gradient end color.").to_string())?;
    Ok(json!({
        "from": from, "to": to,
        "style": fields.text("style").unwrap_or("linear"),
        "angle": fields.number("angle").unwrap_or(90.0),
        "scale": fields.number("scale").unwrap_or(100.0) / 100.0,
        "reverse": fields.bool("reverse").unwrap_or(false),
        "dither": fields.bool("dither").unwrap_or(true),
        "align": true,
    }))
}

/// Whether the dialog `key` is the Fill dialog.
pub(crate) fn owns(key: &str) -> bool {
    key == COMMAND
}

/// OK is held until the document and layer are the ones the dialog opened on.
pub(crate) fn check(app: &mut PhotocraftApp, result: &ParamResult) -> Result<(), Label> {
    if crate::panels::action_timeline::owns_dialog(app, result.id) {
        crate::panels::action_timeline::check(app, result.id, COMMAND, &recorded_params(&result.fields)).map_err(Label::from)?;
    }
    let captured = &captured(app, &result.key);
    let st = app.session.active().ok_or_else(|| Label::from(tl!("The document is closed")))?;
    if captured.get("document").and_then(Value::as_u64) != Some(st.doc.id.0) || captured.get("layer").is_some_and(|layer| layer != &json!(st.active_layer)) {
        return Err(Label::from(tl!("The document or active layer changed. Open Fill again.")));
    }
    if result.fields.text("contents") == Some("gradient") {
        if captured.get("recorded").is_some() || captured.get("target").and_then(Value::as_str) != Some("pixels") {
            return Err(Label::from(tl!("Create a gradient layer from a pixel-layer Fill dialog, not by changing a recorded pixel fill.")));
        }
        let params = gradient_params(&result.fields).map_err(Label::from)?;
        app.session.precheck(GRADIENT, &params).map_err(|error| Label::from(error.to_string()))?;
    }
    Ok(())
}

/// Fill with the confirmed choices; they are remembered only when the fill succeeded.
pub(crate) fn run(app: &mut PhotocraftApp, ctx: &egui::Context, result: ParamResult) {
    app.filter_preview = None;
    if crate::panels::action_timeline::owns_dialog(app, result.id) || crate::actions::is_editor(app, result.id) {
        if let Err(error) = crate::filter_dialog::run_command(app, ctx, COMMAND, result) {
            report_error(app, error);
        }
        return;
    }
    if result.fields.text("contents") == Some("gradient") {
        if let Err(error) = gradient_params(&result.fields).and_then(|params| app.run(GRADIENT, params)) {
            report_error(app, error);
        }
        return;
    }
    let captured = captured(app, &result.key);
    // The Mode entries the dialog greyed on a mask or a channel: the channel's and the document's.
    let greyed: Vec<String> = if captured.get("target").is_some_and(single_channel) {
        let document = app.session.active().map_or(&[][..], |st| photocraft_engine::fill_cmds::greyed_modes(st.doc.mode, st.doc.depth));
        channel_greyed_keys().chain(document.iter().map(|m| m.key().to_string())).collect()
    } else {
        Vec::new()
    };
    let p = params(&result.fields, &captured);
    // With Script on, OK opens the script's dialog, whose OK fills; Cancel there fills nothing. The choice of script is
    // remembered either way, as the reference application reopens on the last script.
    if let Some(script) = p.get("script").and_then(Value::as_str).map(str::to_owned) {
        remember_choices(ctx, &result, &greyed);
        if super::fill_script_ui::open(app, &script, p.clone(), &captured).is_some() {
            return;
        }
    }
    match app.run(COMMAND, p) {
        Ok(_) => {
            remember_choices(ctx, &result, &greyed);
            // The framework remembers visible parameter rows only; keep their ink companion in the same saved tier.
            let mut inks = DialogFields::new();
            if let Some(value) = result.fields.get(&crate::color_picker_ui::ink_field("color")) {
                inks.set(crate::color_picker_ui::ink_field("color"), value.clone());
            }
            set_saved_value(ctx, &SaveKey::named(REMEMBER_INKS), Some(inks));
        }
        Err(e) => report_error(app, e),
    }
}

/// Reports a failed `edit.fill` from the Fill dialog or its script dialog: a pattern Indexed Color can't take is an
/// alert with OK, as in the reference (#17476); anything else goes to the status notice.
pub(crate) fn report_error(app: &mut PhotocraftApp, e: String) {
    if e == photocraft_engine::fill_cmds::PATTERN_MODE_REFUSAL {
        let _ = crate::dialogs::alerts::alert(app, tl!(photocraft_engine::fill_cmds::PATTERN_MODE_REFUSAL));
    } else {
        crate::notices::error(app, e);
    }
}

/// Remembers the choices of `result`. A Mode remembered before that the dialog `greyed` on a mask or a channel is
/// kept for the next fill elsewhere (#17488, #27910).
fn remember_choices(ctx: &egui::Context, result: &ParamResult, greyed: &[String]) {
    let kept_mode = (!greyed.is_empty()).then(|| remembered_mode(ctx, &result.key)).flatten();
    remember_blending(ctx, result);
    if let Some(mode) = kept_mode.filter(|mode| greyed.contains(mode)) {
        keep_mode(ctx, &result.key, mode);
    }
}

/// The Mode the dialog `key` remembers.
fn remembered_mode(ctx: &egui::Context, key: &str) -> Option<String> {
    let saved = saved_value::<Option<DialogFields>>(ctx, &SaveKey::named(super::params::memory_scope(key)))?;
    saved.text("mode").map(str::to_owned)
}

/// Puts `mode` back as the Mode the dialog `key` remembers.
fn keep_mode(ctx: &egui::Context, key: &str, mode: String) {
    let save = SaveKey::named(super::params::memory_scope(key));
    if let Some(mut saved) = saved_value::<Option<DialogFields>>(ctx, &save) {
        saved.set("mode", mode);
        set_saved_value(ctx, &save, Some(saved));
    }
}

#[cfg(test)]
mod color_entry_tests;
#[cfg(test)]
mod content_aware_greyed_tests;
#[cfg(test)]
mod enter_confirms_tests;
#[cfg(test)]
#[path = "fill_history_greyed_tests.rs"]
mod fill_history_greyed_tests;
#[cfg(test)]
#[path = "fill_quick_mask_greyed_tests.rs"]
mod fill_quick_mask_greyed_tests;
#[cfg(test)]
mod fill_threshold_mode_tests;
#[cfg(test)]
mod list_separators_tests;
#[cfg(test)]
mod mask_channel_greyed_tests;
#[cfg(test)]
mod no_selection_fallback_tests;
#[cfg(test)]
mod opacity_alert_tests;
#[cfg(test)]
mod opacity_fraction_tests;
#[cfg(test)]
mod opacity_separator_tests;
#[cfg(test)]
mod preserve_transparency_state_tests;
#[cfg(test)]
mod reset_contents_tests;
#[cfg(test)]
mod scripted_color_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod eyedropper_tests;
