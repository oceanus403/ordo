# ordo

Ordo is an AGPL-3.0-only scheduling engine for a single person's calendar. It plans projects, recurring activities, and study sessions around deadlines, dependencies, and fixed commitments, then repairs the plan as conditions change.

## Desktop application

The Tauri 2 desktop app runs the Rust scheduler locally and stores its workspace
in the app-local data directory. Its interface uses Svelte 5, TypeScript, and
Tailwind CSS. The browser preview uses a separate localStorage mock, not the
Rust scheduler or the desktop workspace.

Install Rust 1.100+, Node.js and pnpm, the [Tauri platform prerequisites](https://v2.tauri.app/start/prerequisites/),
and the HiGHS native build tools listed in the [backend README](app/src-tauri/README.md).
Install the Tauri 2 CLI with `cargo install tauri-cli --version '^2' --locked`.
Then, from `app/`:

```sh
pnpm install
cargo tauri dev                     # Starts Vite and opens the native window
pnpm dev --port 5173               # Browser-only preview
pnpm build && pnpm test:a11y       # Playwright and axe-core checks
cargo tauri build                  # Builds the frontend and packages the desktop app
```

## Library quick start

```rust
use ordo::{EngineConfig, OrdoEngine, scenarios::tight_zero_slack_bottleneck};

fn main() -> Result<(), ordo::Conflict> {
    // Replace the bundled fixture with a Problem for your own calendar.
    let mut engine = OrdoEngine::new(tight_zero_slack_bottleneck(), EngineConfig::default());
    let plan = engine.plan()?;
    println!("Scheduled {} tasks", plan.schedule.tasks.len());
    Ok(())
}
```

During execution, pass actual intervals to `record_execution`, then use `apply_events_and_replan` for changes such as a new calendar block. Use `suggest_gap_dispatch` to find work that fits in an idle gap without displacing bookings or protected breaks. See the [engine lifecycle example](src/engine.rs) for the full sequence.

## Architecture

The library targets Rust edition 2024 and supports Rust 1.100 and newer (`rust-version = "1.100"`). Development uses the latest stable toolchain without a patch pin; the current checks were verified on `rustc 1.100.1 (20ddd0171 2026-11-25)`.

Ordo uses `good_lp` with HiGHS for mixed-integer linear programming (MILP), `rayon` for parallel search and Monte Carlo replay, and `rand`, `rand_distr`, and `statrs` for seeded randomness, duration distributions, and analytical normal probabilities. The library's public modules are:

| Module | Responsibility |
|---|---|
| [`engine`](src/engine.rs) | Stateful public API for planning, recording execution, adaptive replanning, and idle-gap dispatch. |
| [`model`](src/model.rs) | Integer-minute tasks, calendars, dependencies, recurrence, study plans, and schedules. |
| [`propagate`](src/propagate.rs) | Temporal bounds, calendar projection, and infeasibility diagnostics. |
| [`uncertainty`](src/uncertainty.rs) | Duration sampling, critical-chain buffers, analytical risk, and stochastic replay. |
| [`objective`](src/objective.rs) | Hard-constraint validation, multi-objective scoring, and a bounded Pareto archive. |
| [`physiology`](src/physiology.rs) | Sleep debt, circadian alignment, meals, fatigue, and expected productivity. |
| [`milp`](src/milp.rs) | HiGHS-backed disjunctive scheduling and fix-and-optimize windows. |
| [`solver`](src/solver.rs) | Parallel constructive heuristics, adaptive search, and exact subset refinement. |
| [`reschedule`](src/reschedule.rs) | Event application, history preservation, and right-shift or adaptive repair. |
| [`baselines`](src/baselines.rs) | Tabu Search, Simulated Annealing, and a Genetic Algorithm using Ordo's calendar-aware decoder and objective. |
| [`scenarios`](src/scenarios.rs) | Reproducible realistic and adversarial workloads. |

## Scheduling algorithms

- **Constraint propagation:** Bellman–Ford on a Simple Temporal Network (STN) handles minimum and maximum lags for finish-to-start, start-to-start, and finish-to-finish dependencies. Calendar projection and bidirectional $O(n^2)$ unary edge-finding per pass tighten bounds and detect overloads.
- **Uncertainty and proactive slack:** PERT duration estimates inform root-sum-of-squares (RSS) buffers along precedence and resource chains, accounting for intervening slack. The analytical objective (`risk_cvar` in the API) estimates expected positive tardiness, not conditional CVaR. Calibration normalizes that cost by the scale of duration uncertainty, and search considers placements that finish ahead of deadlines by a confidence-based buffer alongside the usual placements. These are soft preferences, not guarantees. Separately, parallel Monte Carlo replay draws PERT-Beta or lognormal stress durations for reproducible estimates of on-time probability and CVaR-90 (mean weighted tardiness in the worst decile).
- **Optimization:** A parallel calendar-aware portfolio seeds the search with EDF, MSF, WSPT, ATCS-inspired, and regret-2 schedules. Adaptive large neighborhood search (ALNS) uses five destroy and four repair operators, late acceptance hill climbing (LAHC), and simulated-annealing escapes. Local search, branch-and-bound, and time-bounded HiGHS fix-and-optimize refine subsets. Optional parallel ALNS restarts merge their non-dominated trade-offs into a bounded Pareto archive.
- **Rolling-horizon repair:** Overruns, arrivals, cancellations, deadline changes, and calendar blocks can trigger an order-preserving right shift. Adaptive repair can warm-start from that plan and improve it under a stability penalty while preserving completed and in-progress history. [`BiasTracker`](src/reschedule.rs) learns an exponential moving average of observed durations divided by their original estimates. Adaptive replay applies the bounded factor (0.85–1.5) to unstarted work, retains uncertainty where it still applies, and keeps calibrated fatigue, fragmentation, and workload-balance costs active.
- **MILP:** HiGHS, via `good_lp`, optimizes a deterministic linear objective over weighted tardiness, window-average energy loss, stability, and makespan. This proof of optimality does not cover Ordo's full objective. Movable tasks must be contiguous; fix-and-optimize can keep existing split placements outside the free set. For movable non-preemptible tasks with `duration_bounds`, HiGHS optimizes the remaining duration within those bounds. Calendar fit, non-overlap, dependencies, tardiness, and makespan use the chosen duration, and integer-minute endpoints keep the decoded chunks feasible.

## Human execution

Each problem carries a [`HumanExecutionProfile`](src/model.rs). Defaults are a 75-minute deep-work target, a 105-minute threshold for faster fatigue buildup, and a minimum effective session of 25 minutes for deep work (15 for light work). Idle time decays fatigue with a 15-minute half-life. The default attention-residue decay time is 30 minutes, and the daily cognitive-load target is 75% of available time. These are configurable planning assumptions, not physiological limits or additional hard constraints.

Ordo scores four human-execution costs:

- **Fatigue and recovery:** Sustained cognitive work raises fatigue nonlinearly. Breaks reduce it exponentially, and light work can allow partial recovery.
- **Fragmentation:** An inherently short task done in one contiguous session is not fragmented. The model penalizes avoidably short pieces, extra chunks beyond what the task's maximum chunk size requires, and long uninterrupted deep-work sessions. The solver can propose balanced chunks with recovery time while respecting hard split bounds. The independent audit reports one-chunk tasks under 25 minutes separately from potentially pathological split episodes; an episode forced by an interruption is not necessarily avoidable.
- **Workload balance:** The objective penalizes uneven cognitive work across available days and load above each day's capacity-adjusted target.
- **Context switching:** Changing project or context costs more when both tasks are demanding and the gap is short. The modeled attention residue fades as the gap grows.

[`ObjectiveWeights::calibrate`](src/objective.rs) scales objectives using the problem's available time, work and cognitive demand, deadline density and slack, context diversity, study spacing, and duration uncertainty. Use `SolverConfig::for_problem(&problem)` to start with calibrated weights, then override individual weights if needed.

For opt-in hard limits, set `problem.execution_profile.hard_constraints` to a [`HardHumanConstraints`](src/model.rs) value. By default, neither cap is set and the minimum recovery gap is zero.

| Setting | Meaning | `HardHumanConstraints::sustainable()` |
|---|---|---:|
| `max_continuous_work_min` | Maximum work minutes accumulated without a qualifying recovery gap | 120 min |
| `min_recovery_break_min` | Minimum idle time that resets a work stretch | 15 min |
| `max_daily_work_ratio` | Maximum fraction of available calendar minutes that movable work may use on each day | 85% |

[`src/workload.rs`](src/workload.rs) contains the shared workload accounting and slot construction. Gaps shorter than the required break do not reset the stretch. Fixed and locked work counts toward a continuous stretch but cannot cause a violation on its own; it is excluded from the daily quota. The native placer and right-shift repair seek placements with enough recovery time and remaining daily capacity. Excess minutes count as hard objective violations. Replay applies the limits to actual work, including overruns, and carries work that does not fit into replanning. HiGHS enforces the daily quota as `floor(max_daily_work_ratio × available calendar minutes)` for each day. It counts movable tasks and routines with cognitive load of at least 0.5, excludes restorative activities, and charges a placement that crosses midnight only for its minutes on each side. HiGHS does not encode the continuous-work limit or recovery-break requirement.

### Holistic personal scheduling

With `problem.holistic = Some(HolisticProfile::default())`, Ordo can place the whole day jointly rather than scheduling work around fixed personal blocks. [`ActivityKind`](src/model.rs) distinguishes tasks, sleep, meals, recovery, routines, and discretionary time. `ProtectionTier` distinguishes essential, committed, flexible, and discretionary activities. Essential blocks and nightly sleep minima are hard requirements. Under overload, eligible flexible work can be deferred at a cost instead of displacing essential activities; fixed, committed, hard-deadline work and dependency-linked work are not silently dropped. Only tasks and high-load routines consume work capacity.

[`HolisticProfile`](src/model.rs) and [`src/physiology.rs`](src/physiology.rs) model the interaction of sleep and waking activities across multiple days. Inspired by [Borbély et al.'s two-process sleep model](https://doi.org/10.1111/jsr.12371), the model carries sleep debt across nights (Process S), lets catch-up sleep pay it down, and shifts the circadian alertness curve in response to irregular bedtimes (Process C). Expected task productivity combines circadian alignment, sleep debt, waking time since the last meal, and acute fatigue. Fatigue decays during breaks, faster during scheduled recovery, and resets on sleep. The objective scores expected productive minutes lost alongside bedtime regularity, wind-down, meal cadence, and discretionary shortfalls.

Task duration measures baseline human effort; sleep, meals, and other non-task activities use elapsed minutes. Rested, fed, circadian-aligned work starts at productivity **1.0**, so 60 minutes of baseline effort can take exactly 60 wall-clock minutes. The default sleep-debt multiplier is about 0.95 at one hour of debt, 0.85 at three, and 0.71 at seven; circadian alertness bottoms out at about 0.77 in biological night. [Van Dongen et al.](https://doi.org/10.1093/sleep/26.2.117) and [Belenky et al.](https://doi.org/10.1046/j.1365-2869.2003.00337.x) support dose-dependent sleep-restriction effects, not a universal mapping from sleep debt to task throughput. Meal-gap and fatigue losses are bounded planning assumptions; the [fasting](https://doi.org/10.1037/bul0000492) and [micro-break](https://doi.org/10.1371/journal.pone.0272460) meta-analyses do not establish a universal loss of cognitive performance.

The calibrated holistic objective scores sleep debt, bedtime, wind-down, meal cadence, and discretionary shortfalls separately from lost work output; it does not also charge legacy energy alignment or fatigue. Hard feasibility still comes first. Among feasible schedules, the default `protect_work_deadlines` tier prefers meeting all nominal work deadlines in the horizon to missing any. Within each tier, weighted tardiness, including forecast delay, still trades off with well-being and other soft costs. This controls which schedules the search prefers, not whether it can find every feasible schedule.

Personalize the profile with `sleep_debt_sensitivity`, `circadian_rigidity`, and `meal_sensitivity`. The `early_bird()` preset peaks at 09:00 with a 21:30–22:45 bedtime window; `night_owl()` peaks at 14:30 with a 00:00–01:30 window. `Calendar::full_24h_with_circadian` creates a full-day calendar with the chosen alertness curve. `materialize_daily_needs` creates sleep, meal, recovery, and leisure activities with flexible start times.

Set `Task::duration_bounds = Some((min_minutes, max_minutes))` to make an activity elastic. Ordo can, for example, extend sleep from a 420-minute minimum to 540 minutes to repay debt, or adjust recovery or leisure to fit around fixed commitments. Local search changes timing and duration together and evaluates each move against the coupled objective. Bounds are hard; exact durations remain the default. The direct HiGHS backend supports elastic durations, but it does not optimize the coupled physiological objective. Holistic scheduling is off by default. The physiological coefficients and productivity scores are planning approximations, not clinical predictions or medical advice.

The holistic search also tries starts that put sleep or a meal one preferred maximum waking meal gap before or after a neighboring meal or sleep block. After the main search, a budgeted relocation pass revisits movable sleep and meals, trying preferred bedtime and meal-gap boundaries while holding the other activities fixed. It keeps a move only if it improves the full objective, which still prioritizes hard feasibility and protects work deadlines.

For closed-loop planning, `PhysiologicalState` carries sleep debt, circadian shift, waking minutes since the last meal, and acute fatigue. `evaluate_physiology_from(problem, schedule, initial)` forecasts from the supplied state at the start of the horizon and returns the resulting summary and end state. Set `Problem::initial_physiology` to the state updated from actual execution before replanning; `None` starts the forecast from rest. `effective_progress_rate(productivity, cognitive_load)` converts wall-clock minutes to effective task minutes: lower productivity slows high-load work more than low-load work. The planner uses this forecast to score expected soft-deadline delays, while the simulator uses realized progress to decide when work actually completes.

The longitudinal simulator's closed-loop policies also reserve capacity before scheduling. At completion, [`BiasTracker`](src/reschedule.rs) updates its exponential moving average using realized **effective effort** divided by the original nominal effort, not elapsed wall-clock time. At the next replan, the policy applies that bias to the original effort distribution. If a PERT task is still unfinished, the remaining-effort estimate conditions on the tail above observed progress rather than repeatedly subtracting progress from the original estimate. The planner reserves `ceil(estimated remaining effort / expected progress rate)` wall-clock minutes for each duration estimate. The rate is estimated from live physiology and the likely execution window. `Problem::reserved_effort` keeps the remaining baseline-effort estimate separate from the booked wall time. The lateness forecast compares expected progress during that booking against effort, not against the inflated reservation, so it does not charge physiological slowdown twice. Open Loop uses neither live-state nor learned-bias reservations.

Under overload, the closed-loop policies use deadline-count triage: construction and repair favor work that can still finish on time instead of spending scarce capacity on work whose deadline is already out of reach. During execution, idle-gap dispatch can finish short remainders without moving existing bookings or cutting into required recovery breaks; it checks releases, dependency lags, calendar availability, and work limits before dispatching. When sleep debt reaches an hour, the planner raises the minimum for eligible upcoming elastic sleep toward the usual target plus up to an hour, bounded by the sleep window and the activity's duration bounds.

## Run

Building HiGHS from source requires CMake, a C++ compiler, and libclang for Rust bindings. Set `LIBCLANG_PATH` if libclang is not installed in a standard location.

```sh
cargo test
cargo run --release --bin ordo-bench
```

## Benchmark results

These tables show one release run of `ordo-bench` on the bundled fixtures. Runtime and results from wall-clock-limited searches can vary across runs.

### Scheduling quality and runtime

| Scenario | Tasks | Ordo | HiGHS MILP | Tabu Search | Simulated Annealing | Genetic Algorithm |
|---|---:|---|---|---|---|---|
| Multi-project workweek | 44 | 0.914080 / 0.0 (400 ms; Pareto 6) | 0.920546 / 0.0 (14 ms; Optimal, fixed splits) | 0.920103 / 0.0 (402 ms; 2303 evals) | 0.920103 / 0.0 (400 ms; 2438 evals) | 0.920103 / 0.0 (407 ms; 3631 evals) |
| University study plan | 38 | 0.947406 / 0.0 (400 ms; Pareto 32) | 0.977115 / 0.0 (446 ms; Feasible) | 0.969873 / 0.0 (400 ms; 2410 evals) | 0.969927 / 0.0 (400 ms; 2455 evals) | 0.969916 / 0.0 (400 ms; 5656 evals) |
| Tight zero-slack bottleneck | 9 | 0.103530 / 0.0 (230 ms; Pareto 1) | 0.103530 / 0.0 (16 ms; Optimal) | 0.103530 / 0.0 (400 ms; 29800 evals) | 0.103530 / 0.0 (118 ms; 10001 evals) | 0.103530 / 0.0 (400 ms; 43650 evals) |
| Large-scale month | 219 | 0.977550 / 0.0 (403 ms; Pareto 32) | — (496 ms; TimeLimitNoSolution, fixed splits) | 0.985281 / 0.0 (400 ms; 205 evals) | 0.984928 / 0.0 (400 ms; 196 evals) | 0.984623 / 0.0 (400 ms; 780 evals) |

Cells report full Ordo scalar score / weighted tardiness; lower is better. Each solver has a 400 ms wall-clock target. Parallel methods can use multiple cores, and some runs finish slightly over the target. HiGHS optimality applies to its linear objective, not Ordo's full score. On split-task fixtures, HiGHS pins the split placements from earliest-deadline-first scheduling and spends the remaining budget optimizing contiguous tasks.

### Uncertainty, dynamic repair, and conflicts

| Scenario | Policy / case | Runtime (ms) | Result |
|---|---|---:|---|
| High uncertainty / fat tail | Risk off | 3 | 300 draws; 14.3% on-time; 3834.5 CVaR-90; 1 infeasible draws |
| High uncertainty / fat tail | Risk on | 1 | 300 draws; 77.3% on-time; 3771.9 CVaR-90; 1 infeasible draws |
| Rolling horizon disruptions | Right shift only | 1 | Cumulative tardiness 4750.0; stability 902.5; 4/4 feasible checkpoints; history preserved |
| Rolling horizon disruptions | Adaptive Ordo | 226 | Cumulative tardiness 120.0; stability 872.5; 4/4 feasible checkpoints; history preserved |
| Infeasible cycle | Ordo | 0 | negative cycle in temporal constraints: [1, 2, 3] |
| Collective overload | Ordo | 0 | unary resource overload: [11, 12, 13] |

The uncertainty policies use the same 300 seeded draws; runtime excludes the Monte Carlo replay. The rolling-horizon runtime includes all four repair checkpoints.

### Human Execution & Sensitivity Analysis

| Scenario | Recovery half-life (min) | Daily load target | Fatigue | Fragmentation | Workload balance | Context switching |
|---|---:|---:|---:|---:|---:|---:|
| Multi-project workweek | 10 | 65% | 3.15 → 3.15 | 8.47 → 0.00 | 16.14 → 16.14 | 6.60 → 3.66 |
| Multi-project workweek | 15 | 75% | 3.15 → 3.15 | 8.47 → 0.00 | 16.14 → 16.14 | 6.60 → 3.66 |
| Multi-project workweek | 25 | 85% | 3.15 → 3.15 | 8.47 → 0.00 | 16.14 → 16.14 | 6.60 → 3.65 |
| University study plan | 10 | 65% | 10.83 → 0.00 | 0.00 → 0.00 | 206.58 → 60.36 | 16.75 → 0.48 |
| University study plan | 15 | 75% | 18.64 → 0.00 | 0.00 → 0.00 | 206.58 → 54.54 | 16.75 → 0.55 |
| University study plan | 25 | 85% | 36.59 → 0.00 | 0.00 → 0.00 | 206.58 → 54.54 | 16.75 → 0.56 |

Cells show raw modeled costs (EDF → Ordo; lower is better). EDF is earliest deadline first. Both schedules are feasible and scored under the same profile. Ordo uses calibrated weights, 16 iterations, and a fixed seed. The profiles vary both settings together; the table does not isolate either setting's effect or measure human outcomes.

### Independent schedule-quality inspection

```sh
cargo run --release --bin ordo-bench -- --inspect-schedules
```

This command prints complete default schedules and per-day totals to stderr, and structural summaries and sensitivity sweeps to stdout. The [inspection](src/scenarios/inspection.rs) measures scheduled chunks, calendar capacity, and deadlines directly, independently of the modeled objective costs above. These results use `SolverConfig::for_problem(&problem)` without overrides.

| Scenario | Chunk min / median / p90 / max (min) | Chunks <25 min | Breaks ≥10 min (count / mean min) | Longest continuous work (min) | Daily workload CV (all / available days) | Quick context switches | On time / tardy / min slack (min) |
|---|---|---:|---|---:|---|---:|---|
| Multi-project workweek | 18 / 25 / 80 / 80 | 10 | 25 / 82.8 | 120 | 0.467 / 0.467 | 1 | 39 / 0 / 0 |
| University study plan | 35 / 40 / 75 / 75 | 0 | 19 / 115.0 | 90 | 0.358 / 0.358 | 0 | 30 / 0 / 120 |
| Large-scale month | 18 / 35 / 60 / 60 | 50 | 156 / 54.1 | 60 | 0.094 / 0.094 | 12 | 209 / 0 / 0 |

Breaks are idle gaps between work chunks on the same day. A quick switch is a same-day project or context change with a gap under 15 minutes. Daily workload CV is the standard deviation of daily work minutes divided by their mean; available days are days with positive calendar capacity. Deadline counts include only tasks with deadlines. None of these schedules had split chunks under 15 minutes or high-load streaks over 120 minutes without a qualifying break. The month includes ten 40-minute maintenance tasks with a 30-minute chunk cap; each uses two adjacent 20-minute chunks, counted as continuous work rather than a break.

### Unseen workloads and 12-day execution replay

```sh
cargo run --release --bin ordo-bench -- --generalization
```

Six seeded 10-day workloads span 42–74% target utilization and mix project dependencies, routines, study sessions, fixed meetings, and varied energy patterns. Default Ordo beat earliest-deadline-first (EDF) on the same calibrated objective for all six:

| Seed | Target utilization | Calibrated score (EDF → Ordo; lower is better) |
|---:|---:|---:|
| 101 | 42% | 0.676391 → 0.430176 |
| 307 | 50% | 0.658665 → 0.482115 |
| 509 | 58% | 0.677756 → 0.550782 |
| 701 | 63% | 0.680276 → 0.531922 |
| 907 | 69% | 0.729445 → 0.572015 |
| 1103 | 74% | 0.719406 → 0.613582 |

All six default plans were feasible with zero tardy tasks and zero pathological split episodes, but minimum deadline slack was still zero on every fixture. Previously, the unseen workload estimates were deterministic and replay discarded any remaining duration uncertainty, so risk calibration could not reward positive slack. The new risk term changes that trade-off, but taking the minimum over all deadlines still reveals at least one unbuffered deadline per workload.

The 12-day paired replay uses the same seed and utilization pairs. Online policies share underlying durations and disruption times: biased estimates, overruns, interruptions with urgent arrivals, missed sessions, and tighter deadlines. A missed-session shock skips the next eligible session, so it can affect a different task under each policy.

- **RightShiftOnly:** After planning once, repair by shifting existing work later.
- **BufferedRightShift:** Reserve critical-chain buffers in the initial plan, then use right-shift repair.
- **PeriodicReopt:** Reoptimize at the start of each day without a stability penalty or online bias learning; use right-shift repair for interruptions between daily solves.
- **AdaptiveOrdo:** Reoptimize during rolling execution with calibrated uncertainty and human-execution costs, stability regularization, and online bias learning.
- **ClairvoyantBound:** Ordo finds a feasible hindsight schedule knowing actual durations, calendar interruptions, urgent arrivals at their realized release times, and tightened deadlines. It does not simulate policy-dependent missed sessions. Separately, HiGHS maximizes the on-time count under necessary calendar-capacity constraints; by relaxing dependency and chunk constraints, this gives an upper bound on on-time completions and a lower bound on unavoidable misses.

The following five-way table is the **legacy AdaptiveOrdo** benchmark, retained as a baseline. The current `--generalization` command runs the updated AdaptiveOrdo policy.

| Policy | Weighted tardiness | Mean on-time rate | Mean deadline slack (min) | Completed / unfinished | Inherently short tasks | Pathological split episodes | Mean daily workload CV | Days above 80% capacity | Longest continuous work (min) | Stability cost | History preserved |
|---|---:|---:|---:|---|---:|---:|---:|---:|---:|---:|---|
| RightShiftOnly | 5448776 | 19.5% | -2043 | 305 / 186 | 49 | 515 | 0.361 | 1 | 266 | 1255735 | 6/6 |
| BufferedRightShift | 5175115 | 18.6% | -1815 | 303 / 188 | 54 | 499 | 0.378 | 3 | 210 | 1356960 | 6/6 |
| PeriodicReopt | 3975447 | 25.2% | -1555 | 364 / 127 | 67 | 577 | 0.284 | 4 | 266 | 2201576 | 6/6 |
| AdaptiveOrdo | 2930934 | 36.4% | -1101 | 396 / 95 | 103 | 429 | 0.337 | 11 | 264 | 1780836 | 6/6 |
| ClairvoyantBound | 14288 | 99.0% | 809 | 490 / 1 | 191 | 4 | 0.099 | 35 | 285 | — | 6/6 |

**Overload vs. online gap:** HiGHS certified at least **2 unavoidable misses** among **461 deadline-bearing tasks**, so at most **459** could finish on time. The feasible hindsight schedule completed **456** on time versus **162** for AdaptiveOrdo: **294** additional on-time completions in hindsight, with **3** still between hindsight and the certified ceiling. That gap is not purely an algorithm deficit: the offline schedule knows future events and does not face policy-dependent missed sessions. The earlier 33.1% result is not a controlled before/after comparison because planning visibility, deadline updates, and the treatment of observed overruns changed.

AdaptiveOrdo had the best on-time rate and fewest pathological split episodes among online policies. Compared with daily reoptimization, it reduced weighted tardiness by **26.3%**, but produced more high-utilization days and a higher daily workload CV. It still ran continuous stretches of up to 264 minutes. Means are across seeds; longest work is the maximum. Weighted tardiness includes time accrued by unfinished tasks through the cutoff, and slack is measured only for completed tasks with deadlines. The seeds fix the workloads and disruptions, but totals can vary because the solver uses time-limited HiGHS refinements.

### Fairness audit and adaptive-policy ablation

```sh
cargo run --release --bin ordo-bench -- --ablation
```

This opt-in study takes several minutes. First it replays the six original 12-day workloads with legacy AdaptiveOrdo, removing one source of disruption at a time. The original task cohort excludes urgent arrivals so its denominator stays fixed. The recorded run produced:

| Counterfactual | On time | On time (original cohort) | Weighted tardiness | Dependency-blocked minutes |
|---|---:|---:|---:|---:|
| Legacy online, all disruptions | 164/461 | 149/438 | 2,918,812 | 8,238 |
| No duration error | 441/461 | 421/438 | 87,840 | 174 |
| No missed sessions | 191/461 | 175/438 | 2,498,664 | 7,331 |
| No interruptions or urgent arrivals | 144/438 | 144/438 | 3,171,024 | 9,931 |
| No deadline tightening | 164/461 | 147/438 | 2,970,526 | 8,696 |
| No disruptions | 438/438 | 438/438 | 0 | 0 |
| Full hindsight | 456/461 | 433/438 | 14,288 | — |
| Matched-capacity hindsight | 454/461 | 432/438 | 16,880 | — |

**Duration error was the dominant tested driver.** The legacy schedule lost 8,238 planned work minutes because a predecessor was still unfinished when a successor's session began. Setting realized durations equal to the estimates reduced this loss to 174 minutes and recovered 277 on-time completions. The effects are not additive: changing one disruption also changes the schedule exposed to the others.

**Fairness:** Both hindsight variants use the same reporting cutoff and final deadlines as the online replay. The matched-capacity variant also blocks the exact 600 minutes of skipped sessions from that legacy replay, lowering feasible hindsight from 456/461 to **454/461**. HiGHS certified at least two unavoidable misses in either variant. The remaining gap is not a measure of what an online policy could necessarily recover: both hindsight variants know actual durations and future events, and the matched blocks are specific to the legacy schedule.

The controlled ablation uses the same six original workloads and four fresh held-out workloads (2047 at 46%, 3253 at 56%, 4787 at 66%, and 6131 at 76%). Time-limited exact refinement is disabled in every arm. Each ablation removes one component from Full; differences are not additive. The carried-bias arm also changes whether urgent tasks contribute to bias learning, so it does not isolate PERT continuation alone.

| Adaptive variant | Original: on time | Original: weighted tardiness | Held out: on time | Held out: weighted tardiness |
|---|---:|---:|---:|---:|
| Legacy | 194/461 | 2,727,260 | 103/328 | 3,196,993 |
| No bias EMA | 168/461 | 2,298,405 | 93/328 | 2,733,118 |
| No dynamic stability relaxation | 249/461 | 1,639,636 | 120/328 | 2,228,790 |
| No anticipatory reserve | 251/461 | 1,563,768 | 127/328 | 1,961,745 |
| No midday recovery replan | 185/461 | 2,582,797 | 115/328 | 2,898,707 |
| No carried bias / PERT continuation | 222/461 | 1,849,359 | 112/328 | 2,402,870 |
| Full AdaptiveOrdo | 230/461 | 1,604,718 | 144/328 | 1,911,669 |

Full cut weighted tardiness by **41.2% on the original workloads** and **40.2% on the held-out workloads** versus legacy. On-time completions improved on all four held-out seeds (29→35, 35→36, 24→40, and 15→33), from **103 to 144 out of 328** overall. Midday recovery improved deadline outcomes in both cohorts; the benefits of reserve and stability relaxation varied by cohort.

| Workload quality (Legacy → Full) | Original | Held out |
|---|---:|---:|
| Mean daily workload CV | 0.322 → 0.240 | 0.334 → 0.277 |
| Pathological split episodes | 428 → 453 | 273 → 294 |
| Longest continuous work (min) | 285 → 277 | 221 → 261 |

Full made daily loads more even but did not preserve every workload metric: both cohorts had more split episodes, and the longest held-out stretch grew by 40 minutes. No tested variant avoided all workload regressions in both cohorts.

### Factorial interactions and fresh out-of-sample replay

```sh
cargo run --release --bin ordo-bench -- --factorial
```

The 2³ design runs all eight combinations of **anticipatory reserve**, **dynamic stability relaxation**, and **duration-bias EMA** on the six original and four held-out workloads. Midday recovery and continuation of PERT estimates for in-progress work stay enabled, and time-limited exact refinement is disabled. Main effects are on-minus-off averages; interactions measure how one effect changes when another mechanism is enabled. The table shows changes per workload; lower tardiness and fewer splits are better.

| Effect | Original: Δ on time | Original: Δ weighted tardiness | Original: Δ splits | Held-out: Δ on time | Held-out: Δ weighted tardiness | Held-out: Δ splits |
|---|---:|---:|---:|---:|---:|---:|
| Reserve | −0.75 | −9,415 | −0.83 | +1.00 | +14,877 | −3.00 |
| Stability | −2.50 | +1,394 | −1.42 | +1.25 | −14,845 | −1.13 |
| Bias EMA | **+13.25** | **−125,965** | **−45.25** | **+8.38** | **−182,836** | **−47.00** |
| Reserve × Stability | −0.67 | +14,009 | +3.00 | +1.75 | −36,685 | +4.50 |
| Reserve × Bias EMA | −5.17 | +49,136 | +7.33 | +1.00 | +47,133 | −6.25 |
| Stability × Bias EMA | −1.00 | +2,229 | +6.83 | +4.00 | −26,945 | −1.50 |

**Bias EMA was the strongest and most consistent driver of deadline satisfaction and fewer pathological splits.** Reserve × Bias EMA was antagonistic on tardiness in both cohorts: adding reserve weakened the EMA's tardiness benefit by about 49,136 weighted minutes per original workload and 47,133 per held-out workload. The contrasts are positive because the metric is tardiness, a cost. The on-time-count interaction changed sign, so the result does not imply that reserve always hurts deadlines. The CLI also reports daily workload CV, longest continuous work, and the three-way interaction.

The paired policy comparison adds four fresh workloads: seed 10037 at 44% utilization, 12239 at 53%, 15413 at 67%, and 18217 at 78%. `Legacy` is the pre-recovery adaptive replay, `StaticFull` is the full policy from the preceding ablation, and `StateAdaptive` tapers reserve as capacity fills, shrinks early bias estimates toward 1.0, relaxes stability under deadline pressure, and checks midday repairs against a feasible right-shift alternative for fragmentation and insufficient breaks.

| Cohort | Policy | On time | Weighted tardiness | Pathological split episodes | Mean daily workload CV | Longest continuous work (min) |
|---|---|---:|---:|---:|---:|---:|
| Original | Legacy | 194/461 | 2,727,259 | 428 | .322 | 285 |
| Original | StaticFull | 230/461 | 1,604,719 | 453 | .240 | 277 |
| Original | StateAdaptive | 241/461 | 1,623,974 | 451 | .218 | 271 |
| Held-out | Legacy | 103/328 | 3,196,993 | 273 | .334 | 221 |
| Held-out | StaticFull | 144/328 | 1,911,669 | 294 | .277 | 261 |
| Held-out | StateAdaptive | 120/328 | 2,063,039 | 300 | .315 | 285 |
| Fresh out-of-sample | Legacy | 123/318 | 2,193,180 | 262 | .289 | 207 |
| Fresh out-of-sample | StaticFull | 171/318 | 1,468,477 | 215 | .259 | 272 |
| Fresh out-of-sample | StateAdaptive | 151/318 | 1,556,968 | 270 | .265 | 200 |

**StaticFull remains the default AdaptiveOrdo replay policy.** It had lower weighted tardiness in all three cohorts and more on-time completions in both out-of-sample cohorts than StateAdaptive. StateAdaptive improved on Legacy's deadline outcomes in every cohort and shortened the longest fresh stretch by 72 minutes versus StaticFull, but produced more splits on both out-of-sample cohorts and lengthened the longest held-out stretch. It remains available for paired evaluation through `--factorial`.

### Sustainable workload: planned vs. realized

```sh
cargo run --release --bin ordo-bench -- --sustainable
```

This comparison uses StaticFull in both arms, with paired 12-day disruptions on the six original and four fresh out-of-sample workloads. Both arms are measured against the sustainable thresholds, but only Sustainable enforces them. Planned maxima span all emitted plans; a violation carried across replans can be counted more than once. Realized metrics come from executed history. Maxima are per cohort; counts and tardiness are pooled.

| Cohort | StaticFull configuration | Planned / realized max (min) | Planned / realized continuous violations | Planned / realized daily-cap violations | On time | Weighted tardiness | Pathological split episodes |
|---|---|---:|---:|---:|---:|---:|---:|
| Original | Unconstrained | 285 / 279 | 1,309 / 64 | 291 / 6 | 230/461 | 1,604,719 | 453 |
| Original | Sustainable | 120 / 120 | 0 / 0 | 0 / 0 | 235/461 | 1,921,959 | 409 |
| Fresh out-of-sample | Unconstrained | 285 / 274 | 1,044 / 37 | 267 / 2 | 171/318 | 1,468,477 | 215 |
| Fresh out-of-sample | Sustainable | 120 / 120 | 0 / 0 | 0 / 0 | 132/318 | 2,439,686 | 212 |

The unconstrained planner already produced stretches of up to 285 minutes, so overruns were not the sole cause of marathon work. Overruns could also create violations absent from the plan by consuming a scheduled break. The sustainable preset eliminated continuous-work and daily-cap violations in both plans and replay and reduced pathological split episodes in both cohorts. The trade-off was about **20% higher weighted tardiness** on the original workloads despite five more on-time completions, and **66% higher weighted tardiness** with 39 fewer on-time completions on the fresh workloads. StaticFull remains the default with the hard limits disabled.

### Seven-day, 24-hour holistic schedule audit

```sh
cargo run --release --bin ordo-bench -- --holistic
```

The [professional week](src/scenarios/holistic.rs) combines two project dependency graphs, fixed meetings, recurring exercise, and daily needs. The overloaded week adds more Sunday work than can fit, a late-afternoon outage, and urgent incident triage. The disrupted/irregular week adds three staggered midweek commitments that limit sleep to seven hours, with elastic sleep, recovery, and leisure through the week. The night-owl week uses the professional workload with a later chronotype and meal windows shifted two hours later.

EDF and Ordo use the same hard constraints and protection tiers within each scenario. The audit measures scheduled intervals directly and evaluates the same physiological model on each schedule. Mean expected productivity is weighted by the duration of scheduled task chunks; it is not measured output and does not count deferred work. Bedtime compliance excludes a first sleep block that starts at the horizon boundary.

| Scenario | Solver | Nightly sleep min / mean (h) | Nights ≥7 h | Bedtimes in window | Essential meals | Essential violations | Max waking meal gap (min) | Wind-down violations | Mean discretionary (min/day) | Max continuous work (min) | Work on time / due | Work deferred / total | Mean expected productivity | Max / final sleep debt (min) | Max circadian shift (min) |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Professional | EDF | 8.0 / 8.0 | 7/7 | 0/6 | 21/21 | 0 | 390 | 0 | 60.0 | 120 | 8/8 | 0/11 | 98.4% | 0 / 0 | 136 |
| Professional | Ordo | 8.0 / 8.0 | 7/7 | 6/6 | 21/21 | 0 | 360 | 0 | 60.0 | 110 | 8/8 | 0/11 | 98.0% | 0 / 0 | 14 |
| Overloaded | EDF | 8.0 / 8.0 | 7/7 | 0/6 | 21/21 | 0 | 360 | 0 | 60.0 | 120 | 12/19 | 5/22 | 94.4% | 0 / 0 | 136 |
| Overloaded | Ordo | 8.0 / 8.0 | 7/7 | 6/6 | 21/21 | 0 | 360 | 0 | 60.0 | 110 | 12/19 | 5/22 | 95.6% | 0 / 0 | 16 |
| Disrupted/Irregular | EDF | 7.0 / 7.0 | 7/7 | 0/6 | 21/21 | 0 | 465 | 0 | 45.0 | 120 | 12/19 | 5/22 | 77.4% | 420 / 420 | 73 |
| Disrupted/Irregular | Ordo | 7.0 / 8.1 | 7/7 | 3/6 | 21/21 | 0 | 360 | 0 | 60.0 | 110 | 11/19 | 5/22 | 91.7% | 180 / 0 | 73 |
| Night-Owl | EDF | 8.0 / 8.0 | 7/7 | 0/6 | 21/21 | 0 | 300 | 0 | 60.0 | 120 | 8/8 | 0/11 | 99.6% | 0 / 0 | 136 |
| Night-Owl | Ordo | 8.0 / 8.0 | 7/7 | 6/6 | 21/21 | 0 | 360 | 0 | 60.0 | 115 | 8/8 | 0/11 | 99.6% | 0 / 0 | 37 |

Both solvers protected all seven nights and 21 essential meals in every fixture. Ordo meets all eight work deadlines and all six observed bedtimes in the Professional and Night-Owl weeks, with shorter uninterrupted work than EDF. The longest waking meal gap is 360 minutes in all four Ordo schedules: shorter than EDF's in Professional and Disrupted/Irregular, but longer in Night-Owl. Ordo still finishes one fewer item on time in the disrupted week, though it repays all 180 minutes of its peak sleep debt and yields 91.7% modeled productivity versus EDF's 77.4%. Meal cadence and wind-down remain soft preferences, not guarantees.

### 14-day closed-loop hindsight comparison

```sh
cargo run --release --bin ordo-bench -- --closed-loop
```

The [longitudinal simulation](src/scenarios/holistic/closed_loop.rs) compares three online policies on paired interruptions, delayed meals, urgent arrivals, and uncertain task effort. It updates physiology and progress from execution and replans at checkpoints. Deadline First replans without the live physiological state and gives physiology little weight. Balanced and Recovery First carry live state; Recovery First gives well-being more weight. The held-out workload adds two project chains with finish-to-start lags and fixed commitments.

**Hindsight** knows realized effort, arrivals, and disruptions in advance, but respects release times, calendar availability and fixed commitments, nightly sleep of at least seven hours, three core meals per day, the 120-minute continuous-work cap, and the 15-minute recovery break. It is a feasible reference, not a proven ceiling: it still uses heuristic scheduling and forecasts the rate of work.

Counts and weighted tardiness are pooled; unfinished tasks accrue tardiness through day 14. Productivity, peak and final sleep debt, and discretionary time are means across seeds; circadian shift and continuous work are maxima. Placement misses were not booked to finish on time in the last plan before the deadline; execution misses were booked on time but still missed. Admission retries leave flexible leaf work out of the current plan to recover feasibility.

#### Original four-seed cohort

Seeds: `136431`, `408917`, `792271`, `936097`.

| Policy | On time / due | Weighted tardiness | Completed | Mean realized productivity | Mean peak / final sleep debt (min) | Max circadian shift (min) | Mean discretionary (min/day) | Essential violations | Max continuous work (min) | Placement misses | Execution misses | Dependency violations | Admission retries |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| OpenLoopDeadlineFirst | 110/306 | 499711 | 291 | 77.45% | 435 / 435 | 11.91 | 47.55 | 0 | 120 | 70 | 126 | 0 | 0 |
| ClosedLoopBalanced | 177/306 | 177128 | 297 | 90.90% | 135 / 45 | 34.15 | 51.50 | 0 | 120 | 50 | 79 | 0 | 0 |
| ClosedLoopRecoveryFirst | 181/306 | 160591 | 298 | 90.53% | 135 / 45 | 36.30 | 51.05 | 0 | 120 | 54 | 71 | 0 | 0 |
| Hindsight | 235/306 | 46260 | 306 | 91.24% | 135 / 45 | 34.15 | 51.39 | 0 | 120 | 52 | 19 | 0 | 0 |

#### Held-out four-seed dependency cohort

Seeds: `274619`, `519823`, `684757`, `893053`.

| Policy | On time / due | Weighted tardiness | Completed | Mean realized productivity | Mean peak / final sleep debt (min) | Max circadian shift (min) | Mean discretionary (min/day) | Essential violations | Max continuous work (min) | Placement misses | Execution misses | Dependency violations | Admission retries |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| OpenLoopDeadlineFirst | 47/306 | 1650961 | 241 | 71.88% | 750 / 750 | 35.97 | 10.21 | 0 | 120 | 199 | 60 | 0 | 46 |
| ClosedLoopBalanced | 156/306 | 206289 | 298 | 90.89% | 135 / 30 | 32.99 | 29.07 | 0 | 120 | 83 | 67 | 0 | 2 |
| ClosedLoopRecoveryFirst | 166/306 | 216221 | 296 | 91.51% | 120 / 15 | 31.29 | 27.34 | 0 | 120 | 77 | 63 | 0 | 2 |
| Hindsight | 213/306 | 73507 | 306 | 89.65% | 149 / 44 | 33.93 | 35.96 | 0 | 120 | 66 | 27 | 0 | 0 |

On the original cohort, Balanced improved from 156 to 177 on-time completions and cut weighted tardiness from 234,725 to 177,128, but completed five fewer tasks overall. Recovery First met the most deadlines among online policies on both cohorts: 181/306 on the original and 166/306 on the held-out cohort, versus 235/306 and 213/306 in Hindsight. No replay recorded an essential or dependency violation, and all stayed within 120 minutes of continuous work. The remaining deadline gap is substantial.

## Production-Readiness & Validation Summary

- **Toolchain and checks:** Rust 1.100+ (verified on 1.100.1), 92 library tests, 30 integration tests, and 2 rustdoc examples passing in release mode (five opt-in integration studies excluded), with zero Clippy warnings under `-D warnings`.
- **Six benchmark study modes:** `--generalization` (unseen workloads and disruptions), `--ablation` (component and hindsight comparisons), `--factorial` (policy and interaction comparisons), `--sustainable` (hard work limits), `--holistic` (seven-day personal scheduling), and `--closed-loop` (14-day execution and replanning). Run without a flag for the default solver comparisons, or use `--inspect-schedules` for placement diagnostics.
- **Scope:** These checks support correctness on the tested fixtures, not a general production-readiness guarantee. The online deadline gap, heuristic hindsight, and simulated physiology still limit what the results establish.
