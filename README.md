# ordo

Ordo is an AGPL-3.0-only scheduling engine for a single person's calendar. It plans projects, recurring activities, and study sessions around deadlines, dependencies, and fixed commitments, then repairs the plan as conditions change.

## Architecture

The library targets Rust edition 2024 with `rust-version = "1.100"`. Its modules live in `src/`:

| Module | Responsibility |
|---|---|
| [`model`](src/model.rs) | Integer-minute tasks, calendars, dependencies, recurrence, study plans, and schedules. |
| [`propagate`](src/propagate.rs) | Temporal bounds, calendar projection, and infeasibility diagnostics. |
| [`uncertainty`](src/uncertainty.rs) | Duration sampling, critical-chain buffers, analytical risk, and stochastic replay. |
| [`objective`](src/objective.rs) | Hard-constraint validation, multi-objective scoring, and a bounded Pareto archive. |
| [`solver`](src/solver.rs) | Constructive heuristics, adaptive search, and exact subset refinement. |
| [`milp`](src/milp.rs) | HiGHS-backed disjunctive scheduling and fix-and-optimize windows. |
| [`reschedule`](src/reschedule.rs) | Event application, history preservation, and right-shift or adaptive repair. |
| [`scenarios`](src/scenarios.rs) | Reproducible realistic and adversarial workloads. |

## Scheduling algorithms

- **Constraint propagation:** Bellman–Ford on a Simple Temporal Network (STN) handles minimum and maximum lags for finish-to-start, start-to-start, and finish-to-finish dependencies. Calendar projection and bidirectional $O(n^2)$ unary edge-finding per pass tighten bounds and detect overloads.
- **Uncertainty:** PERT duration estimates inform root-sum-of-squares (RSS) buffers along precedence and resource chains, accounting for intervening slack. The analytical objective estimates expected positive tardiness; seeded Monte Carlo replay separately measures on-time probability and CVaR-90, the mean weighted tardiness in the worst decile.
- **Optimization:** A calendar-aware portfolio seeds the search with EDF, MSF, WSPT, ATCS-inspired, and regret-2 schedules. Adaptive large neighborhood search (ALNS) uses five destroy and four repair operators, late acceptance hill climbing (LAHC), and simulated-annealing (SA) escapes. Local search and exact branch-and-bound refine small subsets. The multi-objective ALNS perturbs search weights and records non-dominated trade-offs in a bounded Pareto archive.
- **Rolling-horizon repair:** Overruns, arrivals, cancellations, deadline changes, and calendar blocks trigger an order-preserving right shift. Adaptive repair can warm-start from that plan and improve it under a stability penalty while preserving completed and in-progress history.
- **MILP:** HiGHS, via `good_lp`, optimizes a deterministic linear objective over weighted tardiness, window-average energy loss, stability, and makespan. This proof of optimality does not cover Ordo's full objective. Movable tasks must be contiguous; fix-and-optimize can keep existing split placements outside the free set.

## Run

Building HiGHS from source requires CMake, a C++ compiler, and libclang for Rust bindings. Set `LIBCLANG_PATH` if libclang is not installed in a standard location.

```sh
cargo test
cargo run --release --bin ordo-bench
```

## Benchmark results

One release run on the bundled fixtures. Lower scalar scores and weighted tardiness (WT) are better. EDF is earliest deadline first, WSPT is weighted shortest processing time, and MSF is minimum slack first.

| Scenario | Tasks | EDF scalar / WT | WSPT scalar / WT | MSF scalar / WT | Ordo scalar / WT | Pareto | Ordo ms | Evaluation |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| Multi-project workweek | 44 | 0.997308 / 0.0 (0.20 ms) | 0.997308 / 0.0 (0.18 ms) | 0.997308 / 0.0 (0.18 ms) | 0.997030 / 0.0 | 2 | 15 | — |
| University study plan | 38 | 0.999842 / 0.0 (0.25 ms) | 0.999841 / 0.0 (0.22 ms) | 0.999841 / 0.0 (0.22 ms) | 0.997405 / 0.0 | 7 | 15 | — |
| Tight zero-slack bottleneck | 9 | infeasible (0.02 ms) | infeasible (0.02 ms) | infeasible (0.02 ms) | 0.218750 / 0.0 | 1 | 67 | — |
| Large-scale month | 219 | 0.999865 / 0.0 (3.03 ms) | 0.999865 / 0.0 (3.19 ms) | 0.999862 / 0.0 (3.38 ms) | 0.999250 / 0.0 | 3 | 93 | — |
| Infeasible cycle | 3 | — | — | — | conflict | — | 0 | negative cycle in temporal constraints: [1, 2, 3] |
| Collective overload | 3 | — | — | — | conflict | — | 0 | unary resource overload: [11, 12, 13] |
| High uncertainty / fat tail | 8 | 0.988755 / 0.0 (0.02 ms) | 0.988755 / 0.0 (0.02 ms) | 0.988755 / 0.0 (0.02 ms) | 0.988755 / 0.0 | 1 | 0 | 300 draws; on-time / CVaR-90: risk off 12.7% / 98.6; risk on 76.7% / 35.4 |
| Rolling horizon disruptions | 40 | — | — | — | — | — | 96 | Cumulative WT / stability: right shift 4750.0 / 902.5; adaptive 120.0 / 915.0; 4/4 feasible checkpoints, history preserved |

Timings cover each solve or the adaptive replay, excluding Monte Carlo. Runtime varies by machine. The CLI also prints a head-to-head comparison against HiGHS on two contiguous-task fixtures, scoring both schedules with the full Ordo objective and reporting the MILP's proof status separately.