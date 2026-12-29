# Action Timeline and editable sketches: project plan

Updated: 2026-12-28. Development branch: `feature/action-timeline` on
`digitalpanhandler/photocraft`.

> **Early development / experimental prototype.** This is an unfinished fork feature,
> not an official PhotoCraft release or a production-ready parametric editor. Expect
> bugs, unsupported operations, changing interactions and file-compatibility changes.
> Use disposable projects or Save As copies; keep original work and backups outside
> this testing workflow. Passing focused tests does not establish release readiness.

This document records goals, current scope and remaining work. The
[handoff](action-timeline-handoff.md) owns implementation details, build identification,
test commands and resume instructions. Older incremental build notes have been consolidated
so that superseded behaviour is not mistaken for the current implementation.

## Goal and boundaries

Provide a compact timeline of image-editing actions. A person can return to an earlier
action, edit or suppress it, and recompute compatible later actions. For example, changing
an earlier sketch or selection should update an existing dependent Fill rather than
leaving its old pixels behind.

Keep three concepts separate:

- **History** is ordinary Undo/Redo.
- **Action Timeline** retains editable recipes and checkpoints, with explicit rollback,
  suppression and replay.
- **Sketches** are persistent editable geometry that can generate raster selections.
  Clearing a selection must not delete its source sketch.

This is not a general dependency graph, a dimensional constraint solver, a complete CAD
environment, an automatic raster-to-vector tracer or arbitrary raster-object movement.
The implementation changes PhotoCraft's core, native format and UI; it is not currently
a standalone plugin.

## Implemented prototype scope

"Implemented" below means code and focused automated coverage exist. It does not mean
all native interactions, accessibility paths, file combinations or long sessions are verified.

### Timeline, history and persistence

- Per-document compact action strip, action icons/selection-operation badges, rollback marker,
  contextual editing, suppression/restoration and confirmed deletion.
- Selection actions can reactivate their output on the current image without rolling back
  pixels or adding history. Later consumers retain a specific selection-source link.
- Double-click/Edit Feature edits supported actions; marquee selections edit on canvas.
  Not every existing app dialog or recorded command is supported.
- A new edit at explicit rollback inserts there and replays the later suffix. Ordinary
  Undo followed by an edit retains normal branching behaviour.
- Undo/Redo restores document and timeline versions together. Timeline mutations are single
  history transactions; rollback browsing itself is not a history step.
- Accepted upstream edits survive downstream failures. Failed features stay broken and
  later enabled features stay blocked, with visible diagnostics rather than false success.
- Native `.pcraft` files and recovery snapshots retain actions, resources supported so far,
  selection links, sketches and exact checkpoints. The timeline schema is version 3 and
  reads versions 1 and 2. Some commands reopen as checkpoint-only, not replayable recipes.
- Actions beyond an active edit/rollback boundary are muted but remain inspectable.
  Muting is distinct from suppression, deletion and ordinary highlight selection.

### Fill editing and previews

- Full Fill dialog for supported recorded/timeline pixel fills, including captured shortcut
  fill colours rather than later toolbox colours.
- Embedded colour picker and child picker with temporary canvas preview, Preview toggle,
  non-accumulating edits, one commit on OK and discard on Cancel.
- Pattern, Content-Aware, History and gradient creation previews; scripted patterns preview
  their actual result in the later script-parameter dialog.
- Gradient creation makes a separate editable fill layer and uses the selection as its mask.
  It does not silently convert a recorded pixel Fill into a different layer command.
- Preview is full resolution; performance on large images is still a development concern.

### Sketch construction and management

- Canvas-first workspace from **Select > Sketch > New Sketch** or the timeline toolbar,
  with compact options-bar tools and a movable **Sketch Properties** window.
- Connected lines; two-point/centre rectangles; centre-radius, diameter and three-point
  circles; three-point and centre arcs. Geometry retains stable points/entity identities
  and analytic circle/arc definitions, not just flattened display curves.
- Whole-sketch movement by interior/edge dragging or numeric offsets; point/edge movement;
  open-endpoint joining without adding a connecting line; optional grid snapping; Shift
  horizontal/vertical placement and movement.
- Straight-section Trim, shared-point splitting at supported line intersections, open
  construction, treatment removal and boundary repair. General curved intersections/trim
  are not implemented.
- Finish Sketch creates an antialiased raster selection while retaining editable geometry.
  Disconnected closed regions and nested holes work; an open chain is not silently closed.
- Reopened geometry edits join the original sketch definition before its existing consumers.
  Compatible selections/fills replay from the changed geometry.
- Separate dockable **Sketches** tab beside Layers: compact eye/preview/name rows,
  inline/contextual rename and edit, dependent-action links, and bottom New/Delete controls.
- Construction visibility does not suppress geometry recipes or image content.
- Newest sketches appear at the top. Drag reordering and Ctrl+[ / Ctrl+] provide custom
  list order, persisted through save/reopen, Undo/Redo and replay. This changes presentation,
  not timeline execution order.

### Fillets and chamfers

- Independently retained corner recipes, direct canvas picking, live handles and numeric
  radius/distance controls in document pixels. Selecting a treatment reopens its controls.
- The second valid edge pick applies immediately, initially at 5 pixels; subsequent corners
  reuse the last size in that sketch session. Adjustments edit the existing recipe.
- Supported closed line-profile fillets can consume a short intervening straight span and
  trim neighbouring fillets tangentially while preserving their requested radii.
- A fully consumed support edge remains pickable through its visible fillet/chamfer when
  constructing a compatible neighbouring round.
- **Both actual endpoints created by a chamfer can have independent fillets.** Pick the
  meeting straight line, then the chamfer, and repeat at the other end. This is not merely
  replacing the chamfer at its original corner.
- Endpoint rounds keep separate recipes and controls while the original chamfer kind and
  distance remain. Both rounds share the available bevel; invalid geometry is fitted in
  the GUI or refused by strict commands.
- Restore Sharp Corner can remove one selected endpoint round without removing the other.
  Deleting only an endpoint arc to create an open gap is not supported.

### Sketch text and cancellation

- Text is retained editable letter-outline geometry, including counters/holes, not painted
  pixels or single-stroke engraving. Wording/font/size and captured font data survive replay
  and native saving.
- Choose Text, click the canvas and type with the shared canvas text editor: live outlines,
  caret/selection, clipboard, input methods and properties. Done, Ctrl+Enter or a background
  click commits; that click does not also insert another object.
- Properties provide keyboard alternatives. Draft Undo/Redo is local before commit.
- Escape/right-click cancels pending drawing, edge picks or a live text edit, returns to
  point/edge selection and keeps completed geometry and the sketch itself.
- Zoom, Hand and Rotate View remain available inside sketch mode; choosing a sketch tool
  resumes editing. Concave fill-preview seams have a targeted painting correction.

## Work still needing attention

### Immediate: validate and harden what exists

1. **Native regression pass.** Retest the latest executable, especially both actual chamfer
   ends on convex/concave and maximum-size profiles in both operation orders. Earlier native
   feedback exposed gaps that passing geometry-only tests missed.
2. **Saved-project roundtrips.** Use copies to test text/font capture, names/order/visibility,
   independent corner controls, suppressed/broken features, Undo/Redo after reopening,
   multiple documents and recovery saves.
3. **Geometry edge cases.** Exercise tiny remaining spans, fitted maximum radii, mixed
   fillet/chamfer chains, trim/reconnect sequences, holes, open fragments and self-crossing
   boundaries. Preview, picking, committed paths and dependent pixels must agree.
4. **Interaction and accessibility.** Native keyboard and screen-reader testing is outstanding:
   real focus, announcements, icon-only controls, cancellation, dialog switching, docking,
   small windows and zoomed/rotated views. Synthetic accessibility queries are not a substitute.
5. **Current-tree validation.** Rerun broader checks before calling this stable. Earlier WASM,
   full-suite and release results predate the latest sketch changes; consult the handoff for
   exact evidence and omissions.

### Continuing development priorities

The owner's agreed order remains:

1. **Persistence completeness:** the first milestone exists; extend durable replay resources
   and compatibility without losing checkpoint-only results.
2. **Dependencies and broken actions:** general target/reference tracking, semantic validity
   and repair beyond the current narrow selection/sketch links.
3. **Undo/Redo and rollback:** harden coalescing, jobs, cancellation, legacy history,
   document switching and memory-pressure behaviour.
4. **Expandable brush groups:** requested, not implemented. Define grouping boundaries,
   individual stroke editing and stroke-level Undo before implementing. Grouping alone does
   not reduce storage.
5. **Predictable replay:** durable assets/settings/seeds independent of later toolbox,
   library and external-file changes. History/pattern resource limitations remain.
6. **Performance and memory:** measure large images, long histories and many strokes;
   decide checkpoint, caching, replay and storage policies from measurements.

Native testing and bug fixes run alongside this order. The sketch work does not mean the
original timeline foundations or these priorities are finished.

### Design decisions and deferred features

- **Timeline action reordering:** proposed, not implemented. Unlike sketch-list order, this
  changes evaluation. Define dependencies, cycle/input checks, repair and selection/fill scope
  before allowing it. Moving a fill must not silently change which region it affects.
- **Warning review:** retain concise hover diagnostics; a contextual Review Warnings interface
  with repair options remains deferred. Do not hijack single-click selection/double-click edit.
- **Sketch expansion:** dimensions/global constraints, construction/reference geometry, tangent
  continuation/constructions, oriented/rounded rectangle modes, general curve-pair fillets and
  curved trim boundaries remain outside implemented scope.
- **Coordinate transforms:** crop/resize/canvas rotation/flips and related image-coordinate
  operations are blocked while sketches exist. Define a coherent geometry/timeline transform
  policy before lifting the guard.
- **Text expansion:** glyphs remain retained text objects, not individually editable ordinary
  sketch edges. Exploding text, engraving paths and fallback-face handling are separate work.
- **Layer effects:** general dependencies for masked effect layers/styles are not supplied by
  selection activation.

## Guardrails and acceptance

- Preserve stable references; never repair a feature by silently binding it to nearby geometry.
- Unsupported/partial replay must stay explicit in GUI and automation results.
- Preview must not mutate committed pixels, history or action recipes.
- Keep core changes reachable through registered commands, with keyboard-accessible UI,
  translated labels, actual focus changes and theme tokens.
- Do not infer native, accessibility, performance or release success from a small test batch.
  A milestone requires agreed running-app workflows, focused regression coverage and a record
  of checks not run.
- Follow repository rules for naming, clean-room work, dependencies and validation. Public
  behaviour references used during design were SolidCraft's
  [sketching guide](https://docs.solidcraft.io/guide/sketching.html) and
  [tool-panel documentation](https://github.com/tangency-labs/solidcraft/blob/155bd76de12c08a36b16b2ca5d41a4ed065dee95/docs/sketch-tool-panel-review.md).
  They informed behaviour only; no implementation source or artwork was imported.

## Testing builds

Use the existing development profile for routine interactive work:

```powershell
cargo build -p photocraft
.\target\debug\photocraft.exe
```

Ask the owner to save and close a running PhotoCraft before rebuilding its executable.
Do not terminate their app or unrelated processes. Release-mode verification is still needed
at a later milestone, but an expensive release build is not the routine test loop.

The [handoff](action-timeline-handoff.md#current-development-build) identifies the latest
verified executable and distinguishes current checks from historical evidence.
