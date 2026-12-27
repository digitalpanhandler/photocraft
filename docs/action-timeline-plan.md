# Action Timeline project plan

Status: experimental prototype, 2026-12-26. For the current implementation, changed files, and
verification results, see [the handoff](action-timeline-handoff.md).

## Goal

Provide a compact timeline of editing actions. A person should be able to return to an earlier
action, edit or suppress it, and see compatible later actions recomputed from the changed result.
For example, moving an earlier selection should cause a later selection-based fill or filter to
run against the updated selection when both actions can be replayed.

The Action Timeline is separate from the existing History panel and the video Timeline. It is not
yet a general parametric dependency system, and replay cannot be assumed to work for every command.

## Desired interaction

- Show actions as compact buttons using existing matching icons where possible.
- Click an action to select it without moving the timeline. Double-click an action with a
  supported dialog to open it; double-clicking an action without one does nothing beyond selecting
  it. Some existing app dialogs are not yet connected to the timeline.
- Offer Edit Feature, Suppress/Unsuppress Feature, Move Timeline to Here, and Delete Feature in a
  context menu. Suppression is reversible and does not delete the action. Deletion requires
  confirmation and currently cannot be undone through the Action Timeline.
- Use the context menu's Edit Feature to edit a marquee on the canvas: move the outline, add
  with Shift-drag, subtract with Alt-drag, or replace it by drawing a new selection.
- Clearly report unsupported actions and failed replay; never present partial replay as success.

## Milestones

1. **Prototype (in progress):** record session-scoped actions and checkpoints; restore a prior
   result; replay supported later commands after editing, suppression, or deletion. The current
   prototype and its focused tests are described in the handoff.
2. **Verify real workflows:** rebuild the app and manually test marquee, selection modification,
   fill, and blur sequences; exercise the menu, dialog values, error paths, undo/redo, and
   multiple documents. Confirm behavior and usability with the project owner.
3. **Reliability and scale:** define supported actions, dependency behavior, failure recovery,
   memory limits, long sessions, and interaction with ordinary History. Expand automated tests
   around the agreed behavior and edge cases.
4. **Future design decisions:** decide whether and how to persist a timeline with a document,
   organize dense paint work, and expose more editable action types. Do not treat these as already
   implemented or approved.

## Open questions and edge cases

- **Brush-heavy work:** the project owner suggested grouping a drawing session into one expandable
  action containing individual strokes. This is brainstorming, not an implemented feature or a
  settled design. Decide how grouping starts and ends, whether strokes remain independently
  editable, and how replay and memory use behave with thousands of strokes.
- **Dependencies:** decide what happens when later actions refer to deleted layers, selections,
  masks, external files, or other changed inputs. Some replay attempts already fail and report an
  error; there is no general dependency graph or automatic repair.
- **History and branching:** decide how ordinary undo/redo, rolling back then making a new edit,
  timeline deletion, and cancellation interact. The prototype currently truncates later actions
  when a new edit is made from a rolled-back position. The owner wants ordinary undo/redo to
  synchronize document edits and their timeline actions; this is not implemented yet.
- **Selection editing:** verify compound selections, movement near document boundaries, modifier
  combinations, empty selections, repeated edits, and switching documents or tools mid-edit.
- **Storage and performance:** the current step count follows History States and checkpoints hold
  document references. Measure memory and replay cost with large documents and long sessions
  before deciding on independent limits, checkpoint policies, or persistence.
- **Accessibility:** verify keyboard and assistive-technology access, focus, announcements, and
  contrast for the action strip, menu, dialogs, and delete confirmation.

## Acceptance direction

Consider a milestone complete only when its agreed workflows work in the running app and focused
tests cover the important success and failure cases. Keep limitations visible to users. Follow the
repository's accessibility, clean-room, command-routing, and validation rules before expanding the
feature.
