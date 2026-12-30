# Action Timeline and editable sketches: development handoff

Snapshot: 2026-12-28. Branch: `feature/action-timeline`, fork:
`digitalpanhandler/photocraft`. Goals and future work live in the
[project plan](action-timeline-plan.md).

> **EARLY DEVELOPMENT: unfinished experimental prototype.** This is not an official
> PhotoCraft release, a production-ready workflow or a complete parametric/constraint
> system. Bugs, unsupported actions and changing file compatibility are expected.
> Test on disposable projects or Save As copies, preserve originals and keep backups.
> Focused automated passes do not certify every replay, native interaction or file.

## Select Subject with BiRefNet lite (2026-12-30, branch `feature/click-subject`)

The only model integration is **BiRefNet lite in Select › Subject**. **It is not bundled:** each
user has to install it on their own computer with `scripts/setup-subject-model.ps1` (Windows;
other platforms are untested). Without it, Select Subject uses the built-in method, as do Remove
Background, Select and Mask and the web build. Install steps and limits:
[subject-model.md](subject-model.md). The app shows a progress bar and Cancel while it runs.


- The owner requested committing/sharing the current work on their fork, not submission
  upstream. Push only to `origin` (`digitalpanhandler/photocraft`); do not push to
  `upstream` (`storytold/photocraft`) or open a PR without permission.
- Starting base: `86d9f84f55`. Earlier fork commits: timeline prototype `0b2ea89284`,
  native accessibility crash fix `3ee2265400`. Use `git log` and remote refs to identify
  the exact published snapshot; this document does not predict its own commit hash.
- Check `git status --short --branch`, diffs and untracked files before editing.
  Never discard other work. The environment may be shared; do not stop unrelated processes.
- Routine builds use `cargo build -p photocraft`, not release mode or changed Cargo profiles.
  If PhotoCraft is running, ask the owner to save and close it before rebuilding; do not kill it.
- The original duplicate-work search found no matching local `main` sketch changes.
  GitHub search hit an anonymous rate limit and stopped; that is incomplete discovery,
  not proof that no upstream work exists.
- This is a core/format/UI implementation, not a standalone plugin. No new dependencies,
  bundled fonts or third-party assets were added in these local iterations. Code-drawn
  sketch glyph provenance is recorded in [ATTRIBUTION.md](../ATTRIBUTION.md).

## Current development build

| Item | Last verified value |
|---|---|
| Command | `cargo build -p photocraft` |
| Executable | `target/debug/photocraft.exe` |
| Modified | 2026-12-28 21:34:52 -07:00 |
| Size | 417,612,288 bytes |
| Build result | Passed in 7m 57s |
| Contents | All features below, including true independent chamfer-end fillets |

This supersedes earlier form-first text and neighbour-only chamfer builds. Only test
matrices were expanded after this build; no production implementation changed.
Documentation was subsequently consolidated for the fork snapshot.

The owner has been testing earlier development builds and reporting native issues.
**Native confirmation of this latest chamfer-end follow-up is still pending.**
Native screen-reader and broad long-session testing are also outstanding. The old release
executable predates much of this work; do not use it to assess the current source.

## Implemented behaviour

### Timeline and replay contract

- Per-document compact strip under **Window > Action Timeline**, included in the bottom dock.
  Icons/badges distinguish selection operations; accessible names retain their meaning.
- Single-clicking a selection action activates its output mask on current pixels without
  moving rollback, changing layer targets or appending history. Other clicks highlight only.
  Double-click/Edit Feature edits supported actions; marquees use canvas editing.
- Context controls edit, suppress/restore, move rollback and confirm deletion. Stale
  confirmations are invalidated. Not every app dialog/command has an editor or replay recipe.
- Timeline/document history versions move together through Undo/Redo. Mutations are single
  history transactions. Browsing rollback is not an Undo step. Editing at rollback inserts
  and replays the suffix; ordinary Undo followed by a new edit still branches normally.
- Accepted upstream edits remain when a downstream feature fails. The failed feature is
  retained as broken; later enabled features remain blocked, not evaluated against doubtful
  input. Repairing the cause and replaying can clear failures.
- Muted downstream buttons indicate an active edit/rollback boundary, not suppression.
  Broken states use visible text/tooltips, accessible labels and error outlines.
- Mutation responses expose `replay: {complete, broken: [{step, message}]}`. Ordinary edits
  expose incomplete replay under `actionTimeline`; non-object results are then wrapped as
  `{result: <original>, actionTimeline: ...}`. Check completeness, not just command success.
- Selection consumers retain source links across Deselect. Missing/suppressed sources block
  consumers rather than silently filling the whole layer. This is a narrow dependency
  mechanism, not a general graph or automatic reference repair.
- Active document jobs prevent timeline mutation. History States limits retained steps;
  checkpoint/history versions participate in memory accounting. Purge Undo/Histories also
  releases those timelines and is irreversible.

### Native persistence

- The action-timeline payload in native `.pcraft` files uses **version 3**, reading
  versions 1 and 2. It retains actions, ids, parameters, compound gestures, suppression,
  diagnostics, selection links, cursor, layer targets, sketches and exact checkpoints.
- Checkpoints share content-addressed tiles/blobs and are not nested timelines. Opening
  restores saved results without executing recipes and rekeys document identities per tab.
- `DocState::save_snapshot` is used by interactive/worker/automation saves, Save a Copy,
  batch, periodic recovery and emergency recovery. Native copies must retain layers and
  alpha channels so saved pixels and checkpoints agree.
- Ordinary session Undo stacks, live dialogs and uncommitted canvas gestures are not saved.
  Revert restores the file's timeline; Undo can restore the previous unsaved state.
- Unsupported commands reopen as **checkpoint-only**: results remain browsable, but replay
  through them is explicitly broken/blocked. History Fill's transient source is not durable;
  pattern Fill needs its pattern embedded in the input document for portable replay.
- Invalid versions, ids, targets, references, nested timelines and resource budgets fail
  explicitly. Loading a timeline with `preserve_ids: false` is unsupported.
- Non-native export warns that editable timeline/sketch data is omitted. Older/upstream
  builds may reject files or discard optional sketch metadata; keep separate test copies.

### Fill and selection editing

- Marquee Edit Feature supports move/replace/add/subtract; compound gestures replay from the
  original recipe. Suppressed selections must be restored before canvas editing.
- Supported recorded pixel fills open the full Fill dialog, including frozen shortcut
  colours/CMYK inks/targets instead of whatever colours the toolbox now contains.
- Embedded and child colour pickers preview locally without changing toolbox colours.
  Preview starts from committed input, never accumulates and commits once on OK.
  Cancel restores the prior state, including timeline position.
- Pattern, Content-Aware, History and gradient creation preview on canvas. Scripted patterns
  preview their actual fill in the subsequent parameter dialog. Full-resolution previews
  may be expensive, especially on the web.
- Gradient creation makes an editable fill layer, with selection as mask. A saved pixel
  Fill cannot switch command type to a gradient layer. Scripted-pattern steps and recorded
  colours with alpha remain refused by the full recorded-Fill editor where it cannot
  represent their settings faithfully.

### Sketch workspace and panel

- Persistent points/shared endpoints, line/circle/arc entities, stable treatment references
  and retained text live separately from raster selections. Legacy polygon input migrates
  when edited.
- Canvas-first Line/Rectangle/Circle/Arc tools, compact ribbon, movable properties, endpoint
  snaps and optional visible-grid snapping. Finish generates an antialiased selection and
  exits editing without deleting source geometry.
- Closed disconnected regions/holes are supported. Open chains are not implicitly closed;
  dangling construction does not hide otherwise valid closed profiles.
- Whole-sketch movement translates recorded construction coordinates before replaying
  consumers, including existing fills. Numeric offsets are a keyboard alternative.
  The original enabled/replayable creation must remain retained. This does not move arbitrary
  painted content.
- Point/edge movement can merge compatible open line/arc endpoints without another segment.
  Shared junctions, circle centres and joining a curve to itself are excluded.
  Shift constrains line drawing and point/edge/whole-sketch movement horizontally/vertically;
  this is temporary placement, not a stored geometric constraint.
- Straight-section Trim splits supported line intersections onto shared points. Treatments
  follow surviving fragments at their original corners. Removing support removes its
  treatment while retaining other visible tangent endpoints. Invalid trims fail atomically.
- Reopened-sketch geometry edits precede its existing selection/consumers. Opening the last
  usable closed boundary breaks dependent Finish/Fill until repaired; the sketch stays editable.
- **Sketches** is a separate dockable tab beside Layers, available from **Window > Sketches**.
  Older layouts gain it without changing their active Layers-group tab; explicit closure persists.
- Compact eye/geometry-preview/name rows; New/Delete in the fixed footer. Stable ids are
  independent of display names. Construction visibility never suppresses fills/pixels.
- Newest-first default, drag reorder and Ctrl+[ / Ctrl+] stacking keys. Stored order affects
  the list only, not recipe execution. Names/order/visibility survive saving and Undo/Redo.
- Enter or preview double-click edits; F2 or name double-click renames. Enter accepts rename,
  Escape cancels to real row focus, Space toggles construction, Shift+F10 opens row actions.
  Deletion confirms removal of the creation action and retains broken dependent actions.

### Corner geometry, including the latest correction

- Fillet/Chamfer picks connected straight supports. Second pick applies immediately, initially
  at 5 px; later corners reuse the session size. Direct arrow drag previews and commits on
  release; numeric/keyboard edits update the same action, not duplicate it.
- Selecting a visible treatment reopens its controls, including from whole-sketch movement
  or an idle drawing tool. Picking/highlighting/previews use evaluated geometry.
- On supported closed line profiles, rounds can consume the remaining straight span and
  trim neighbouring fillets tangentially without silently shrinking their requested radii.
  GUI fitting stops at valid geometry; strict headless requests reject invalid sizes atomically.
- With Fillet and one straight support picked, a visible neighbouring fillet/chamfer can
  stand in for a fully consumed original support. Ambiguous choices are not guessed.
- **Latest fix: the two actual chamfer endpoints are independently roundable**, not merely
  neighbouring original polygon corners. Choose Fillet, pick the straight line meeting the
  desired endpoint, then the bevel; repeat at the other end. Fully consumed supports retain
  the neighbouring-corner blend path.
- `Corner.end_radii: [f64; 2]` is keyed by original support ids (`edges`), not contour order.
  Zero arrays are omitted; older documents default to zero. Parent chamfer kind/distance and
  original construction identities remain. Both rounds share one remaining bevel budget.
- Each endpoint has a separate timeline recipe. Clicking its arc restores its radius/handle;
  changing it does not edit the opposite endpoint or parent distance. Nearest evaluated
  treatment wins picking; endpoint arcs win exact-distance ties.
- Restore Sharp Corner clears only that endpoint radius. Deleting only an endpoint arc into
  an open gap is unsupported and not offered. Whole-treatment deletion retains its existing
  behaviour. Unsupported partial trim/removal of blended treatments is refused.
- Earlier maximum-chamfer tests covered neighbouring original corners, not both created
  endpoints. The latest regressions cover normal/maximal, convex/concave profiles, reversed
  parent references and both operation orders. Do not equate older passes with this correction.

Endpoint automation uses existing command ids:

```json
[
  {"command":"sketch.corner","params":{"sketch":"Outline","firstEdge":1,"secondEdge":2,"kind":"fillet","size":13,"chamferEnd":1}},
  {"command":"sketch.removeCorner","params":{"sketch":"Outline","vertex":2,"chamferEnd":1,"reconnect":true}}
]
```

The first/second edges identify the existing parent chamfer; `chamferEnd` selects one of its
supports. Ordinary corner requests omit that optional selector. The removal example's
`vertex` must be the actual shared original corner identity, not assumed from the edge ids.

### Editable sketch text and cancellation

- Text retains wording/font/style/size, baseline, outlines with counters/holes and captured
  font bytes/index. It is not raster text or an explosion into individually editable edges.
- Choose Text, click canvas and type with the shared editor: live outlines/caret/selection,
  clipboard, input methods, local draft Undo/Redo and font/size/placement properties.
- Done, Ctrl+Enter or background click commits one text recipe. The committing background
  click does not start a second insertion. Properties remain keyboard alternatives.
- Selecting text restores its source; timeline editing targets that recorded recipe even
  if a later update/deletion exists. Stable text ids are not reused after deletion.
- Commands: `sketch.text {sketch,textId?,text,font,fontStyle?,size,x,y}` returns
  `{sketch,textId}`; `sketch.deleteText {sketch,textId}` returns `{sketch}`.
  Coordinates are the first baseline in document pixels.
- Font changes capture a replacement face, limited to 64 MiB. Missing outlines or required
  fallback faces error explicitly; no silent substitution.
- Escape/right-click cancels pending drawing, edge picks or text editing and returns to
  point/edge selection without removing completed geometry or closing the sketch.
- Zoom/Hand/Rotate View navigate while construction stays visible. Selecting a sketch tool
  resumes editing. Preview fill uses the existing unfeathered concave mesh beneath the
  antialiased outline to avoid the reported diagonal dotted seam.

## Known limits and next attention

1. **Native validation first:** latest endpoint rounding still needs the owner's confirmation.
   Repeat both endpoint orders, maximum/concave cases, selecting and resizing each round,
   independent sharp restoration, Undo/Redo and Save As/reopen.
2. **Broader hardening:** multiple documents, cancellation/jobs/coalesced history, memory
   pressure, docking/small windows, zoom/rotation, long sessions and real keyboard/screen-reader
   access. Earlier passing synthetic tests do not establish native accessibility.
3. **Geometry:** no global dimensions/constraints, construction/reference entities, tangent
   continuation, general curve intersections or arbitrary curve-pair fillets/trim. Supported
   line splitting is not a general intersection solver. Open-chain overlapping treatments
   do not blend; rounds cannot cross/reverse remaining boundaries or exhaust all anchors.
   Nested holes have accurate hit-testing, but construction tint can still appear filled
   because closed contours are tinted separately.
4. **Transforms:** canvas resize/rotation/flips, crop, trim, perspective crop and straighten
   are explicitly blocked while sketches exist to avoid pixel/geometry divergence.
5. **Limits:** 128 sketches/document, 256 points/sketch, 2,048 curves/sketch; selection
   evaluation is clipped to the document with a 16-megapixel evaluation-window limit.
6. **Timeline backlog:** general dependencies/repair, complete portable resources/random
   seeds, expandable brush groups, measured replay/memory policies and warning-review UI.
   Timeline action drag-reordering remains proposed; sketch-list dragging does not implement it.

Continue the owner's priority order in the [plan](action-timeline-plan.md#continuing-development-priorities).
Do not broaden scope or present these limits as supported behaviour.

## Source map

Paths are relative to the repository root; consult the commit diff for the complete file list.

| Area | Main files |
|---|---|
| Persistent model | [doc/sketch.rs](../crates/doc/src/sketch.rs), [doc/action_timeline.rs](../crates/doc/src/action_timeline.rs), [doc/lib.rs](../crates/doc/src/lib.rs) |
| Sketch evaluation/commands/tests | [engine-core/sketch.rs](../crates/engine-core/src/sketch.rs), [sketch_text.rs](../crates/engine-core/src/sketch_text.rs) |
| Replay, source edits, history | [engine-core/action_timeline.rs](../crates/engine-core/src/action_timeline.rs), [action_history.rs](../crates/engine-core/src/action_history.rs), [doc_state.rs](../crates/engine-core/src/doc_state.rs), [actions_record.rs](../crates/engine-core/src/actions_record.rs) |
| Capture/history/save integration | `engine-core/src/jobs.rs`, `session/history.rs`, `cmd/edit_menu_cmds/purge.rs`, `cmd/file_cmds/`, `ui-egui/src/app/files.rs`, `jobs_ui.rs`, `gpu_status.rs`, `prefs/prefs_ui/save.rs` |
| Native serialization/resources | [format/action_timeline.rs](../crates/format/src/action_timeline.rs), [convert.rs](../crates/format/src/convert.rs), [manifest.rs](../crates/format/src/manifest.rs), [store.rs](../crates/format/src/store.rs), [corruption tests](../crates/format/tests/it/corruption.rs) |
| Sketch canvas/editor | [sketch_ui.rs](../crates/ui-egui/src/sketch_ui.rs), [text_editor.rs](../crates/ui-egui/src/sketch_ui/text_editor.rs), [canvas/tools/dialog.rs](../crates/ui-egui/src/canvas/tools/dialog.rs) |
| Panels and docking | [panels/sketches.rs](../crates/ui-egui/src/panels/sketches.rs), [panels/action_timeline.rs](../crates/ui-egui/src/panels/action_timeline.rs), `panels/{registry,panel_docking,region_versions}.rs` |
| Fill/editor/preview | [fill_ui.rs](../crates/ui-egui/src/dialogs/fill_ui.rs), [filter_preview.rs](../crates/ui-egui/src/canvas/filter_preview.rs), `dialogs/fill_script_ui.rs`, `panels/actions/runner.rs`, `engine-paint/src/cmd/fill_key_cmds.rs` |
| Registry, warnings, docs | [command_ids.txt](../crates/engine/src/install/command_ids.txt), [menu_catalog.rs](../crates/ui-base/src/menu_catalog.rs), [io/lib.rs](../crates/io/src/lib.rs), [feature names](feature-names.md), [parity](parity-checklist.md), [UI design](ui-design.md) |

## Verification evidence

### Fork-snapshot verification (2026-12-28)

After consolidating the docs, this combined serial regression batch passed:
**77 engine-core + 18 engine-paint + 450 UI tests = 545 passed, 0 failed**.
One existing engine-paint test (`fill_keys_24mp`) remained ignored; it was not newly ignored.
The batch covers timeline/history, sketches/text, Fill/dialogs/previews, saves, navigation,
panel registration, docking and frame integration. It is not the full crate/workspace suite.

```powershell
cargo test -p photocraft-engine-core -p photocraft-engine-paint -p photocraft-ui-egui --lib -- `
  action_timeline::tests sketch fill_key_cmds::tests dialogs::fill_ui:: fill_script_ui `
  task_bar_selection_fill_tests canvas::filter_preview::tests panels::actions:: `
  save_identity_tests:: momentary_zoom_scrubby_tests control_ui_pointer_zoom_tests `
  window_menu_preset_panels_tests panels::registry:: dock::tests `
  panels::panel_docking::tests app::frame::tests --test-threads=1
```

`cargo fmt --all -- --check`, patch whitespace, local documentation links,
`.\target\debug\xtask.exe layers` and `.\target\debug\xtask.exe panel-commands`
also passed. No production code was changed during this documentation/publication task.

### Latest implementation checks (before documentation consolidation)

| Command | Result |
|---|---|
| `cargo test -p photocraft-engine-core sketch::tests --lib` | 39 passed |
| `cargo test -p photocraft-ui-egui --lib -- sketch panels::action_timeline::tests canvas::tools::momentary_zoom_scrubby_tests control_ui_pointer_zoom_tests` | 71 passed |
| `cargo test -p photocraft-doc` | 102 unit + 2 integration passed |
| `cargo test -p photocraft-format --test it corruption::` | 33 passed |
| `cargo clippy -p photocraft-doc -p photocraft-format -p photocraft-engine-core -p photocraft-ui-egui --all-targets -- -D warnings` | Passed |
| Engine-core/UI all-target Clippy after the final test-matrix expansion | Passed again |
| Formatting, patch whitespace, `xtask.exe layers`, `xtask.exe panel-commands` | Passed; layers covers 30 crates |
| Development desktop build | Passed; see build identification above |

Latest endpoint coverage includes tangency, radius limits and atomic rejection, stable parent
recipes, independent endpoint edits/restoration, both operation orders, convex/concave maximum
chamfers, suppression, Undo/Redo and native reopen. UI tests route synthetic canvas/keyboard
events and query accessibility; they are not native mouse/screen-reader sessions.

### Earlier evidence: useful context, not a current release gate

- Native persistence/Fill batch: 24 engine-core, 18 engine-paint and 357 UI tests passed;
  one existing paint test remained ignored. A later selection-link milestone passed 30
  engine timeline tests and 10 UI timeline tests.
- Earlier full doc/format serial run: 102 doc unit + 2 integration, 101 format unit +
  141 integration passed. Text-resource work later passed 83 format roundtrip tests.
- Native IO: 16 `pcraft` integration tests passed. Command registry order, sketch list
  ordering, docking and generated parity were also checked during their respective changes.
- Earlier all-target Clippy included engine, engine-paint, io and ui-base in addition to
  the latest checked crates.
- Earlier WASM checks passed for 22 selected crates plus IO HEIF; latest sketches were
  not rechecked on WASM. Parity was regenerated to 717/721 live menu entries; later changes
  added no command ids.
- Earlier full engine-core serial suite: 7,953 passed, 11 existing ignored. The parallel
  run had one font-related failure, passing in isolation/serial. An existing canvas-preview
  test and some format scratch/CRC tests also failed parallel runs but passed serially.
  None was established as an upstream `main` failure; do not report a green parallel suite.
- An older release build passed, and the owner confirmed the native AccessKit crash fix:
  avoid duplicate `widget_info` on shared timeline IconButtons. That predates current sketches.

**Not established for the current snapshot:** full workspace/UI/native-format suites, fresh
WASM, corpus sweep (corpus not installed), ignored engine command sweep, release rebuild,
native screen-reader validation or long-session performance. No tests were removed, weakened
or newly ignored to obtain the focused passes. Existing unused-dependency/patch, CRLF and
delay-load linker warnings were not fixed as unrelated work.

Follow [AGENTS.md](../AGENTS.md) for applicable checks before the next implementation milestone.
Use current results, not accumulated historical totals, when reporting validation.
