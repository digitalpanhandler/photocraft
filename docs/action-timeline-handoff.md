# Action Timeline handoff

Snapshot: 2026-12-27. This describes the prototype at the time of writing, not a released
feature. The project goals and open decisions are in [the project plan](action-timeline-plan.md).

## Resume safely

- Branch: `feature/action-timeline`; the starting commit was `86d9f84f55`.
- The owner requested sharing this prototype on their fork, not submission to the official
  repository. Do not push to the official repository or open a pull request without permission.
- Do not discard working-tree changes. `git diff --stat` does not include untracked files; use
  `git status --short --branch` as well.
- Check the current status and diff before continuing: work may have changed since this snapshot.
  The working environment may be shared; do not stop unrelated processes.

## What exists

The prototype records document-changing actions per open document. Each step holds a command and
parameters when replayable, an enabled flag, and before/after document and layer checkpoints.
Moving the timeline to a step restores its checkpoint; editing, suppression, and deletion recompute
later supported commands. Replay failures are reported, with restoration covered by focused engine tests.

The Action Timeline panel appears under **Window > Action Timeline** and is included in the
default bottom dock. Its compact action buttons use existing icons where mapped, with a fallback.
Clicking selects an action without moving the timeline. Double-clicking opens its saved dialog if
the timeline supports it; it does not start marquee editing. Some existing app dialogs are not
yet connected. The context menu includes edit,
suppress/unsuppress, move to here, and delete; deletion opens a confirmation popup without
expanding the strip. Use Edit Feature for canvas editing of a marquee, or Move Timeline to Here
to restore an action's result. The vertical marker shows the timeline position. A changed document
or timeline invalidates an outstanding confirmation.

Selection edits can fold an additional marquee gesture into the original selection action.
Replace clears the added gestures; add and subtract append them. Moving a compound selection
translates its recorded rectangles before replay. A gesture completes the current canvas-edit
session; choose Edit Feature again for another gesture. A suppressed selection must
be restored before canvas editing.

The timeline is session-scoped, not saved with the document. Its step count follows the History
States setting, and its checkpoints are included in existing memory accounting. It is not a
general dependency graph. Not every action has a replayable command or an editable dialog;
unsupported later actions can block recomputation. A regular new edit at a rolled-back position
creates a new branch by dropping later timeline steps.

## Changed files

Paths are relative to the repository root. These files contain the prototype changes.

### Engine

| File | Purpose |
|---|---|
| `crates/engine-core/src/action_timeline.rs` | New timeline data, checkpoints, replay, selection-edit capture, engine commands, and focused tests. |
| `crates/engine-core/src/actions_record.rs` | Captures the pre-command document, layer target, and history identity used by the timeline; shares existing portable action parameters. |
| `crates/engine-core/src/doc_state.rs` | Stores the per-document timeline and includes its checkpoints in memory accounting. |
| `crates/engine-core/src/jobs.rs` | Hooks timeline capture into synchronous and job command bookkeeping and propagates capture/replay errors. |
| `crates/engine-core/src/install.rs` | Installs the timeline command table. |
| `crates/engine-core/src/lib.rs` | Exposes the module and holds session replay/canvas-edit state. |
| `crates/engine/src/install/command_ids.txt` | Registers timeline command IDs in engine order. |

### Interface

| File | Purpose |
|---|---|
| `crates/ui-egui/src/panels/action_timeline.rs` | New action strip, icons, context menu, delete confirmation, editor routing, and focused UI tests. |
| `crates/ui-egui/src/panels.rs` | Registers the panel module. |
| `crates/ui-egui/src/panels/registry.rs` | Registers the panel and adds it to the bottom dock layout. |
| `crates/ui-egui/src/state.rs` | Holds transient panel and editor state. |
| `crates/ui-egui/src/menus/view_cmds/dispatch.rs` | Routes the panel's Window command. |
| `crates/ui-base/src/menu_catalog.rs` | Adds the Window menu item. |
| `crates/ui-egui/src/panels/actions/runner.rs` | Integrates timeline-owned editors with existing recorded-action editor validation. |
| `crates/ui-egui/src/dialogs.rs` | Routes the hosted delete confirmation even when the panel is hidden. |
| `crates/ui-egui/src/dialogs/adjust_dialog.rs` | Routes adjustment confirmation/cancellation to the timeline editor. |
| `crates/ui-egui/src/dialogs/filter_dialog.rs` | Routes filter and parameter dialog confirmation/cancellation to the timeline editor. |

### Documentation

| File | Purpose |
|---|---|
| `docs/feature-names.md` | Records the Action Timeline name. |
| `docs/parity-checklist.md` | Updates panel parity information. |
| `docs/ui-design.md` | Describes the action strip and its current limitations. |
| `docs/action-timeline-plan.md` | Project goals, milestones, and unresolved decisions. |
| `docs/action-timeline-handoff.md` | This snapshot and resume guide. |

## Commands and verification

Last checks performed during implementation:

- `cargo test -p photocraft-engine-core --lib action_timeline::tests`: **12 passed**, including
  replay failure, suppression, deletion, and compound selection cases.
- `cargo test -p photocraft-ui-egui --lib panels::action_timeline::tests`: **5 passed**. The tests
  exercise selection without moving the timeline, double-click with and without a supported
  dialog, context-menu marquee editing with Shift/Alt and a later Smooth action, suppression,
  and delete confirmation, cancellation and stale confirmations.
- `cargo test -p photocraft-engine --lib every_command_has_its_place_in_the_registry_order`:
  **1 passed**.
- `cargo clippy -p photocraft-engine-core -p photocraft-ui-egui --lib -- -D warnings`:
  **passed** for library targets before the latest UI changes. After those changes,
  `cargo clippy -p photocraft-ui-egui --lib -- -D warnings` also **passed**.
- `cargo xtask layers`, `cargo xtask panel-commands`, and `git diff --check`: **passed**.

These are focused checks, not a full release gate. The engine, layer, and panel-command checks
listed above predate the popup and marquee routing fixes. Full crate test suites,
all-targets Clippy, the current WASM check, parity generation, command sweep, and corpus checks
were not rerun on this final version. No release app was rebuilt after the latest changes, and no
new visual or screen-reader validation was performed for them. Earlier successful checks on
older versions do not establish that the current tree passes.

To try the current code, the owner can rebuild and launch with:

```powershell
cargo run --release -p photocraft
```

The previous release build took a long time. Do not start another expensive build without
considering the owner's current work.

## Suggested next steps

### Native action crash investigation (2026-12-27)

The owner reports that completing a marquee or brush action crashes while Action Timeline is
open; closing the panel avoids the crash. The Windows log reports an AccessKit `TreeUpdate`
with an orphan node. Simulated marquee gestures, including the compact saved docking layout,
did not reproduce the native crash, and automated interaction with the release app also did
not reproduce it before the owner took over.

A correction removes the extra `Response::widget_info` call on timeline
`IconButton`s. The shared button already reports its accessible name and selected state.
Single-click selection, supported double-click editors and the context menu are unchanged.
After testing the rebuilt app with native mouse input, the owner confirmed that it works
and requested uploading this correction to their fork.

- `cargo test -p photocraft-ui-egui --lib panels::action_timeline::tests`: **5 passed** after
  this correction, including accessible selected state and single/double-click behavior.
- `cargo clippy -p photocraft-ui-egui --lib -- -D warnings`: **passed** after this correction.
- `cargo build --release -p photocraft`: **passed** after this correction in 38 minutes
  2 seconds. The rebuilt executable is `target/release/photocraft.exe`.
- Native mouse validation: **owner confirmed working** on the rebuilt app.

1. Rebuild and manually verify the new panel with a marquee > Smooth > Fill sequence, then test a
   blur, selection add/subtract/replace, suppression/restore, deletion, and failure messages.
2. Implement and test the owner's requested ordinary undo/redo synchronization and branching.
   Undo/redo are currently excluded from timeline capture; the document and timeline can diverge.
   Account for History state trimming, document switching, replayed checkpoints, and memory.
3. Exercise switching documents, cancelling editors, unsupported actions, long paint sessions,
   memory pressure, and selections near canvas boundaries.
4. Check keyboard navigation, focus, accessibility tree, contrast, and the delete confirmation in
   the running UI. The focused UI tests do not establish full accessibility.
5. Agree on the brush-grouping, dependency, persistence, and memory policies in the project plan
   before expanding scope. Then run the applicable checks in `AGENTS.md` and report any not run.
