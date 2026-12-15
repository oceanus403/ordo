# Ordo desktop backend

The Tauri 2 backend runs the Ordo engine locally. It saves `workspace.json` in
Tauri's app-local data directory. Changes are submitted through IPC, serialized
to a temporary file in that directory, and atomically renamed into place.
Reopening restores observations, the last schedule, physiology, and duration
bias without replaying history against edited task definitions.

## Build and test

Use Rust 1.100 or newer. On Debian/Ubuntu, install the desktop prerequisites
and the native HiGHS build tools:

```sh
sudo apt install build-essential cmake libclang-dev pkg-config libssl-dev curl wget file \
  libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev \
  libsoup-3.0-dev libjavascriptcoregtk-4.1-dev
```

From `app/src-tauri`:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Without the desktop system libraries, run
`cargo clippy --no-default-features --all-targets -- -D warnings` and
`cargo test --no-default-features`. These still need the HiGHS build tools.
For desktop development the config expects an independently running frontend
at `http://localhost:5173`. The release build embeds `app/dist`, which contains
a placeholder until a real frontend is built there.

## Workspace conventions

- Times are absolute minutes from workspace day zero (Monday), not Unix
  timestamps. The configured horizon is 1–366 days from that origin; day zero
  starts at minute zero. The workspace clock advances on recorded execution
  or dynamic replanning.
- Task creation and study-plan creation assign IDs; use `id: 0` in the
  submitted Task or StudyPlan. On update, pass the existing task ID and the
  replacement list of incoming prerequisites. Generated schedule IDs can be
  resolved through `generated_tasks` in the workspace state.
- Data fields and engine enum variants use snake_case. Tauri command arguments
  follow its camelCase default (`nowMinute`, `untilMinute`).
- A `dynamic_replan` batch accepts engine events and uses the previous
  schedule as its stability baseline. `new_task` events use the workspace's
  `next_id` (consecutive IDs for multiple additions); use the recurrence
  and study-plan commands to edit generated activities. If valid events
  are applied but solving fails, the backend stores those events' effects,
  clears the stale schedule, and returns an error with `kind: "conflict"`.
- A successful schedule can omit flexible work when the engine defers it.
  Deferred tasks remain in the workspace.
- `load_sample_workspace` and `reset_workspace` replace the current workspace.

Licensed under AGPL-3.0-only; see [LICENSE](../../LICENSE).
