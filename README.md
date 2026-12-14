# ordo

Ordo is an AGPL-3.0-only scheduling engine for a single person's calendar. It plans projects, recurring activities, and study sessions around deadlines, dependencies, and fixed commitments, then repairs the plan as conditions change.

## Architecture

The library targets Rust edition 2024 with `rust-version = "1.100"`. It uses `good_lp` with HiGHS for mixed-integer linear programming (MILP), `rayon` for parallel search and Monte Carlo replay, and `rand`, `rand_distr`, and `statrs` for seeded randomness, duration distributions, and analytical normal probabilities. The library has nine modules in `src/`:

| Module | Responsibility |
|---|---|
| [`model`](src/model.rs) | Integer-minute tasks, calendars, dependencies, recurrence, study plans, and schedules. |
| [`propagate`](src/propagate.rs) | Temporal bounds, calendar projection, and infeasibility diagnostics. |
| [`uncertainty`](src/uncertainty.rs) | Duration sampling, critical-chain buffers, analytical risk, and stochastic replay. |
| [`objective`](src/objective.rs) | Hard-constraint validation, multi-objective scoring, and a bounded Pareto archive. |
| [`milp`](src/milp.rs) | HiGHS-backed disjunctive scheduling and fix-and-optimize windows. |
| [`solver`](src/solver.rs) | Parallel constructive heuristics, adaptive search, and exact subset refinement. |
| [`reschedule`](src/reschedule.rs) | Event application, history preservation, and right-shift or adaptive repair. |
| [`baselines`](src/baselines.rs) | Tabu Search, Simulated Annealing, and a Genetic Algorithm using Ordo's calendar-aware decoder and objective. |
| [`scenarios`](src/scenarios.rs) | Reproducible realistic and adversarial workloads. |

## Scheduling algorithms

- **Constraint propagation:** Bellman–Ford on a Simple Temporal Network (STN) handles minimum and maximum lags for finish-to-start, start-to-start, and finish-to-finish dependencies. Calendar projection and bidirectional $O(n^2)$ unary edge-finding per pass tighten bounds and detect overloads.
- **Uncertainty:** PERT duration estimates inform root-sum-of-squares (RSS) buffers along precedence and resource chains, accounting for intervening slack. The analytical objective estimates expected positive tardiness. Parallel Monte Carlo replay draws PERT-Beta or lognormal stress durations, then aggregates in rollout order for reproducible on-time probability and CVaR-90 (mean weighted tardiness in the worst decile).
- **Optimization:** A parallel calendar-aware portfolio seeds the search with EDF, MSF, WSPT, ATCS-inspired, and regret-2 schedules. Adaptive large neighborhood search (ALNS) uses five destroy and four repair operators, late acceptance hill climbing (LAHC), and simulated-annealing escapes. Local search, branch-and-bound, and time-bounded HiGHS fix-and-optimize refine subsets. Optional parallel ALNS restarts merge their non-dominated trade-offs into a bounded Pareto archive.
- **Rolling-horizon repair:** Overruns, arrivals, cancellations, deadline changes, and calendar blocks trigger an order-preserving right shift. Adaptive repair can warm-start from that plan and improve it under a stability penalty while preserving completed and in-progress history.
- **MILP:** HiGHS, via `good_lp`, optimizes a deterministic linear objective over weighted tardiness, window-average energy loss, stability, and makespan. This proof of optimality does not cover Ordo's full objective. Movable tasks must be contiguous; fix-and-optimize can keep existing split placements outside the free set.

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
| Multi-project workweek | 44 | 0.997030 / 0.0 (400 ms; Pareto 2) | 0.997308 / 0.0 (9 ms; Optimal, fixed splits) | 0.997308 / 0.0 (400 ms; 2175 evals) | 0.997308 / 0.0 (400 ms; 3245 evals) | 0.997308 / 0.0 (400 ms; 10474 evals) |
| University study plan | 38 | 0.997359 / 0.0 (400 ms; Pareto 22) | 0.999893 / 0.0 (417 ms; Feasible) | 0.999836 / 0.0 (400 ms; 4438 evals) | 0.999836 / 0.0 (400 ms; 4434 evals) | 0.999836 / 0.0 (406 ms; 10451 evals) |
| Tight zero-slack bottleneck | 9 | 0.218750 / 0.0 (257 ms; Pareto 1) | 0.218750 / 0.0 (13 ms; Optimal) | 0.218750 / 0.0 (400 ms; 36985 evals) | 0.218750 / 0.0 (107 ms; 10001 evals) | 0.218750 / 0.0 (405 ms; 58610 evals) |
| Large-scale month | 219 | 0.999247 / 0.0 (400 ms; Pareto 13) | — (434 ms; TimeLimitNoSolution, fixed splits) | 0.999860 / 0.0 (400 ms; 223 evals) | 0.999862 / 0.0 (400 ms; 216 evals) | 0.999857 / 0.0 (400 ms; 977 evals) |

Cells report full Ordo scalar score / weighted tardiness; lower is better. Each solver has a 400 ms wall-clock target. Parallel methods can use multiple cores, and some runs finish slightly over the target. HiGHS optimality applies to its linear objective, not Ordo's full score. On split-task fixtures, HiGHS pins the split placements from earliest-deadline-first scheduling and spends the remaining budget optimizing contiguous tasks.

### Uncertainty, dynamic repair, and conflicts

| Scenario | Policy / case | Runtime (ms) | Result |
|---|---|---:|---|
| High uncertainty / fat tail | Risk off | 1 | 300 draws; 14.3% on-time; 3834.5 CVaR-90; 1 infeasible draws |
| High uncertainty / fat tail | Risk on | 0 | 300 draws; 77.3% on-time; 3771.9 CVaR-90; 1 infeasible draws |
| Rolling horizon disruptions | Right shift only | 0 | Cumulative tardiness 4750.0; stability 902.5; 4/4 feasible checkpoints; history preserved |
| Rolling horizon disruptions | Adaptive Ordo | 180 | Cumulative tardiness 120.0; stability 915.0; 4/4 feasible checkpoints; history preserved |
| Infeasible cycle | Ordo | 0 | negative cycle in temporal constraints: [1, 2, 3] |
| Collective overload | Ordo | 0 | unary resource overload: [11, 12, 13] |

The uncertainty policies use the same 300 seeded draws; runtime excludes the Monte Carlo replay. The rolling-horizon runtime includes all four repair checkpoints.
