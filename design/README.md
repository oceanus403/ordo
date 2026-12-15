# Ordo Atelier — desktop design review

Open [ordo-redesign.fig](ordo-redesign.fig) in OpenPencil. The seven pages contain
14 editable 1440 × 900 desktop frames. All text, controls, rows, timeline blocks
and dividers are native layers; the document has local color variables, text
styles, and reusable actions. The PNGs are 2× previews, not source art.

## Review sequence

| Surface | Main frame | Alternate states |
| --- | --- | --- |
| Design system | [01-design-system](previews/01-design-system.png) | Typography, color, states and sizing samples |
| Onboarding | [02-onboarding](previews/02-onboarding.png) | [Guardrails](previews/02b-onboarding-guardrails.png) |
| Today and Focus | [03-today-focus](previews/03-today-focus.png) | [Empty workspace](previews/03b-today-empty.png) |
| Calendar | [04-calendar-7day](previews/04-calendar-7day.png) | [Waking hours and block inspector](previews/04b-calendar-inspector.png) |
| Tasks and Projects | [05-tasks-projects](previews/05-tasks-projects.png) | [Task editor](previews/05b-task-editor.png) |
| Routines and Study | [06-routines-study](previews/06-routines-study.png) | Routine editing and study-plan preview share one frame |
| Settings | [07-settings-states](previews/07-settings-states.png) | [Command palette](previews/07b-command-palette.png), [Overload triage](previews/07c-overload-triage.png), [Blocked replan](previews/07d-replan-blocked.png) |

## Design decisions

- [Linear display options](https://linear.app/docs/display-options): keep the
  dense all-tasks table scannable, with stable columns and filters that don't
  replace the view. Put PERT and dependency editing in a drawer.
- [Things 3](https://culturedcode.com/things/features/): make Today the
  action surface, rather than a metrics dashboard. Put the active task and
  its next action before the timeline; keep the plan readable while editing.
- [Notion Calendar](https://www.notion.com/product/calendar): keep time positions
  spatially stable. Use a clear now line, consistent hourly scale and a separate
  inspector; give restorative blocks and fixed commitments their own treatments.
- [Raycast](https://manual.raycast.com/quicklinks): put action names, search and
  keyboard feedback ahead of ornament; the palette searches commands and tasks.

The near-black ink, warm paper and hairline grid carry the hierarchy. Navy is
for actions and selection. Color reinforces text labels rather than replacing
them. Liberation Sans uses equal-width digits with an unadorned **0** in both
regular and bold. There is no slashed or dotted zero.

## Interaction notes for approval

- **First run:** pick a chronotype, review guardrails, then start empty or
  explicitly load editable sample data. Empty Today offers these same next steps.
- **Execution:** open an active session or calendar block to log effective
  effort, extra time, or completion. Keep times visible while editing.
- **Task and study editing:** retain the originating list or calendar context.
  Validate estimates and spacing inline before saving. Study sessions appear
  in the calendar and use the same execution logging as tasks.
- **Disruption:** preview the proposed moves, deferrals and protected slots
  before applying. If there is no valid plan, preserve the existing plan and
  show which constraint to adjust. This approval flow is a proposed interaction,
  not a claim about the current backend contract.
- **Keyboard:** Cmd+K on macOS, Ctrl+K elsewhere. Up/down selects, Enter runs,
  and Escape closes and returns focus to the opener. For drawers and dialogs,
  open on the first meaningful control; keep visible focus distinct from hover.
  Checkbox targets are 24 px, independent of the 16 px indicator.

The alternate frames and these notes specify the flows for review. They are
not a click-through prototype or a frontend implementation.

## Regenerate

Install OpenPencil CLI 0.18.0 and Liberation Sans (Regular and Bold), then run:

```sh
node design/build_openpencil.mjs
openpencil info design/ordo-redesign.fig
openpencil lint design/ordo-redesign.fig
```

The generator creates the editable design through OpenPencil's Figma plugin
API, then exports each top-level frame. Layout frames deliberately use explicit
desktop coordinates for the calendar grid, anchored overlays, and review artboards.
