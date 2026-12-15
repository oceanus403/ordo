use ordo::baselines::{
    BaselineResult, MetaheuristicConfig, solve_genetic_algorithm, solve_simulated_annealing,
    solve_tabu_search,
};
use ordo::milp::{MilpConfig, solve_milp, solve_milp_window};
use ordo::model::{Problem, SplitPolicy};
use ordo::objective::{ObjectiveVector, ObjectiveWeights, evaluate};
use ordo::propagate::Conflict;
use ordo::reschedule::ReschedulePolicy;
use ordo::scenarios::holistic::{
    ClosedLoopMode, ClosedLoopSummary, audit_holistic_schedule, holistic_disrupted_irregular_week,
    holistic_night_owl_week, holistic_overloaded_week, holistic_professional_week,
    simulate_closed_loop_holistic, simulate_dependency_closed_loop_holistic,
};
use ordo::scenarios::inspection::inspect;
use ordo::scenarios::simulation::{
    ExecutionOutcome, ExecutionSimConfig, generate_unseen_workload, simulate_long_running,
    study_adaptive_ablation, study_adaptive_controller, study_adaptive_factorial, study_execution,
    study_human_constraints,
};
use ordo::scenarios::{
    BENCHMARK_SEED, FAT_TAIL_ROLLOUTS, adaptive_benchmark_policy, high_uncertainty_fat_tail,
    infeasible_cycle_and_overload, large_scale_month, multi_project_workweek, replay_disruptions,
    rolling_horizon_disruptions, tight_zero_slack_bottleneck, uncertainty_config,
    university_study_plan,
};
use ordo::solver::{SolverConfig, solve, solve_edf};
use ordo::uncertainty::{DurationSampling, evaluate_robustness_with_sampling};
use rayon::prelude::*;
use std::process::ExitCode;
use std::time::{Duration, Instant};

const BUDGET_MS: u64 = 400;
const ITERATION_CAP: usize = 10_000;
const ORIGINAL_UTILIZATIONS: [u32; 6] = [42, 50, 58, 63, 69, 74];
const HELD_OUT_WORKLOADS: [(u64, u32); 4] = [(2047, 46), (3253, 56), (4787, 66), (6131, 76)];
const FRESH_WORKLOADS: [(u64, u32); 4] = [(10037, 44), (12239, 53), (15413, 67), (18217, 78)];

fn score(objective: &ObjectiveVector, weights: &ObjectiveWeights) -> String {
    format!(
        "{:.6} / {:.1}",
        objective.scalarize(weights),
        objective.weighted_tardiness
    )
}

fn meta_result(result: Result<BaselineResult, Conflict>, weights: &ObjectiveWeights) -> String {
    match result {
        Ok(result) => format!(
            "{} ({} ms; {} evals)",
            score(&result.objective, weights),
            result.elapsed_ms,
            result.evaluations
        ),
        Err(error) => error.message,
    }
}

fn milp_result(problem: &Problem, weights: ObjectiveWeights) -> String {
    let started = Instant::now();
    let cap = Duration::from_millis(BUDGET_MS);
    let free: Vec<_> = problem
        .tasks
        .iter()
        .filter(|t| t.split == SplitPolicy::NonPreemptible)
        .map(|t| t.id)
        .collect();
    let restricted = free.len() != problem.tasks.len();
    let config = |time: Duration| MilpConfig {
        time_limit_secs: time.as_secs_f64(),
        weights,
        baseline: None,
    };
    let result = if restricted {
        solve_edf(problem).and_then(|seed| {
            solve_milp_window(
                problem,
                &seed,
                &free,
                &config(cap.saturating_sub(started.elapsed())),
            )
        })
    } else {
        solve_milp(problem, &config(cap.saturating_sub(started.elapsed())))
    };
    let scope = if restricted { ", fixed splits" } else { "" };
    match result {
        Ok(result) => {
            let value = result
                .objective
                .map_or_else(|| "—".into(), |obj| score(&obj, &weights));
            format!(
                "{value} ({} ms; {:?}{scope})",
                started.elapsed().as_millis(),
                result.status
            )
        }
        Err(error) => format!("{}{scope}", error.message),
    }
}

fn run_head_to_head() -> Result<(), String> {
    let config = SolverConfig {
        seed: BENCHMARK_SEED,
        time_budget_ms: Some(BUDGET_MS),
        iterations: ITERATION_CAP,
        ..SolverConfig::default()
    };
    let weights = config.weights;
    let baseline = MetaheuristicConfig {
        iterations: ITERATION_CAP,
        time_budget_ms: Some(BUDGET_MS),
        seed: BENCHMARK_SEED,
        weights,
        baseline: None,
    };
    println!("### Scheduling quality and runtime");
    println!();
    println!(
        "| Scenario | Tasks | Ordo | HiGHS MILP | Tabu Search | Simulated Annealing | Genetic Algorithm |"
    );
    println!("|---|---:|---|---|---|---|---|");
    for (name, problem) in [
        ("Multi-project workweek", multi_project_workweek()),
        ("University study plan", university_study_plan()),
        ("Tight zero-slack bottleneck", tight_zero_slack_bottleneck()),
        ("Large-scale month", large_scale_month()),
    ] {
        let ordo = solve(&problem, &config).map_err(|err| format!("{name}: {err:?}"))?;
        let highs = milp_result(&problem, weights);
        let tabu = meta_result(solve_tabu_search(&problem, &baseline), &weights);
        let annealing = meta_result(solve_simulated_annealing(&problem, &baseline), &weights);
        let genetic = meta_result(solve_genetic_algorithm(&problem, &baseline), &weights);
        println!(
            "| {name} | {} | {} ({} ms; Pareto {}) | {highs} | {tabu} | {annealing} | {genetic} |",
            problem.tasks.len(),
            score(&ordo.objective, &weights),
            ordo.stats.elapsed_ms,
            ordo.pareto_front.len(),
        );
    }
    println!();
    println!(
        "Cells report full Ordo scalar / weighted tardiness (lower is better). Each method has a {BUDGET_MS} ms wall-clock budget; parallel methods may use multiple cores. HiGHS proof status refers to its linear objective. On split-task fixtures it optimizes only contiguous tasks with EDF split placements pinned; EDF seed time counts toward its budget."
    );
    Ok(())
}

fn run_specialized() -> Result<(), String> {
    println!();
    println!("### Uncertainty, dynamic repair, and conflicts");
    println!();
    println!("| Scenario | Policy / case | Runtime (ms) | Result |");
    println!("|---|---|---:|---|");
    let risk = high_uncertainty_fat_tail();
    for (name, aware) in [("Risk off", false), ("Risk on", true)] {
        let result = solve(&risk, &uncertainty_config(aware))
            .map_err(|err| format!("Fat tail ({name}): {err:?}"))?;
        let replay = evaluate_robustness_with_sampling(
            &risk,
            &result.schedule,
            FAT_TAIL_ROLLOUTS,
            BENCHMARK_SEED,
            DurationSampling::LognormalStress,
        );
        println!(
            "| High uncertainty / fat tail | {name} | {} | {FAT_TAIL_ROLLOUTS} draws; {:.1}% on-time; {:.1} CVaR-90; {} infeasible draws |",
            result.stats.elapsed_ms,
            replay.on_time_probability * 100.0,
            replay.cvar_90_tardiness,
            replay.infeasible_rollouts,
        );
    }
    let rolling = rolling_horizon_disruptions();
    let weights = ObjectiveWeights::default();
    for (name, policy) in [
        ("Right shift only", ReschedulePolicy::RightShiftOnly),
        ("Adaptive Ordo", adaptive_benchmark_policy()),
    ] {
        let start = Instant::now();
        let result = replay_disruptions(&rolling, policy, &weights, BENCHMARK_SEED)
            .map_err(|err| format!("Rolling horizon ({name}): {err:?}"))?;
        println!(
            "| Rolling horizon disruptions | {name} | {} | Cumulative tardiness {:.1}; stability {:.1}; {}/{} feasible checkpoints; history {} |",
            start.elapsed().as_millis(),
            result.cumulative_tardiness,
            result.cumulative_stability,
            result.feasible_checkpoints,
            rolling.checkpoints.len(),
            if result.history_preserved {
                "preserved"
            } else {
                "changed"
            },
        );
    }
    let (cycle, overload) = infeasible_cycle_and_overload();
    for (name, problem) in [
        ("Infeasible cycle", cycle),
        ("Collective overload", overload),
    ] {
        let start = Instant::now();
        let Err(conflict) = solve(&problem, &SolverConfig::default()) else {
            return Err(format!("{name}: unexpectedly feasible"));
        };
        let ids = conflict
            .involved_tasks
            .iter()
            .map(|id| id.0)
            .collect::<Vec<_>>();
        println!(
            "| {name} | Ordo | {} | {}: {ids:?} |",
            start.elapsed().as_millis(),
            conflict.message
        );
    }
    Ok(())
}

fn run_human_execution() -> Result<(), String> {
    println!();
    println!("### Human Execution & Sensitivity Analysis");
    println!();
    println!(
        "| Scenario | Recovery half-life (min) | Daily load target | Fatigue | Fragmentation | Workload balance | Context switching |"
    );
    println!("|---|---:|---:|---:|---:|---:|---:|");
    for (name, mut problem) in [
        ("Multi-project workweek", multi_project_workweek()),
        ("University study plan", university_study_plan()),
    ] {
        for (half_life, load_percent) in [(10, 65), (15, 75), (25, 85)] {
            problem.execution_profile.recovery_half_life_min = f64::from(half_life);
            problem.execution_profile.daily_load_target_ratio = f64::from(load_percent) / 100.0;
            let config = SolverConfig {
                weights: ObjectiveWeights::calibrate(&problem),
                iterations: 16,
                seed: BENCHMARK_SEED,
                ..SolverConfig::default()
            };
            let label = || format!("{name} ({half_life} min, {load_percent}%)");
            let edf = solve_edf(&problem).map_err(|error| format!("{} EDF: {error:?}", label()))?;
            let edf = evaluate(&problem, &edf, None);
            let ordo = solve(&problem, &config)
                .map_err(|error| format!("{} Ordo: {error:?}", label()))?
                .objective;
            if !edf.is_feasible() || !ordo.is_feasible() {
                return Err(format!(
                    "{}: sensitivity comparison requires two feasible schedules",
                    label()
                ));
            }
            let pair =
                |cost: fn(ObjectiveVector) -> f64| format!("{:.2} → {:.2}", cost(edf), cost(ordo));
            println!(
                "| {name} | {half_life} | {load_percent}% | {} | {} | {} | {} |",
                pair(|o| o.fatigue_cost),
                pair(|o| o.fragmentation_cost),
                pair(|o| o.workload_balance_cost),
                pair(|o| o.context_switch_cost),
            );
        }
    }
    println!();
    println!(
        "Cells show raw modeled costs (EDF → Ordo; lower is better). EDF is earliest deadline first. Both schedules are scored under the same profile; Ordo uses calibrated weights, 16 iterations, and a fixed seed."
    );
    Ok(())
}

fn run_structure(complete: bool) -> Result<(), String> {
    println!();
    println!("### Default schedule structure");
    println!();
    println!(
        "| Scenario | Chunk min/median/p90/max | Chunks <25 | Deep streaks >120 / max deep min | Breaks >=10 / mean min | Max continuous work min | Quick switches | Day min/max/mean/SD | CV all/available days | Days >80% | On-time/tardy/min slack | Split tasks/mean chunks | Extra/contiguous/short/micro split chunks |"
    );
    println!("|---|---|---:|---|---|---:|---:|---|---|---:|---|---|---|");
    let workloads = [
        ("Multi-project workweek", multi_project_workweek()),
        ("University study plan", university_study_plan()),
        ("Large-scale month", large_scale_month()),
    ];
    for (name, problem) in &workloads {
        let result = solve(problem, &SolverConfig::for_problem(problem))
            .map_err(|e| format!("{name}: {e:?}"))?;
        let audit = inspect(problem, &result.schedule);
        let s = &audit.structure;
        let [min, median, p90, max] = s.chunk_minutes;
        let [low, high, mean, sd] = s.daily_minutes;
        println!(
            "| {name} | {min}/{median}/{p90}/{max} | {} | {}/{} | {}/{:.1} | {} | {} | {low:.0}/{high:.0}/{mean:.1}/{sd:.1} | {:.3}/{:.3} | {} | {}/{}/{:?} | {}/{:.2} | {}/{}/{}/{} |",
            s.short_chunks,
            s.long_deep_streaks,
            s.longest_deep_streak,
            s.breaks,
            s.mean_break,
            s.longest_work,
            s.switches,
            s.daily_cv,
            s.active_daily_cv,
            s.high_capacity_days,
            s.on_time,
            s.tardy,
            s.min_slack,
            s.split_tasks,
            s.chunks_per_split,
            s.excess_chunks,
            s.contiguous_splits,
            s.split_short_chunks,
            s.split_micro_chunks,
        );
        if complete {
            eprintln!("\n{name}: complete default schedule (absolute minutes)");
            for c in &audit.chunks {
                eprintln!(
                    "  {}..{} ({} min) #{} {} load={:.2} project={:?} context={} due={:?}",
                    c.start,
                    c.end,
                    c.end - c.start,
                    c.task.id.0,
                    c.task.name,
                    c.task.cognitive_load,
                    c.task.project.map(|p| p.0),
                    c.task.context.0,
                    c.task.deadline.map(|d| d.time)
                );
            }
            for d in &audit.days {
                eprintln!(
                    "  Day {}: {}/{} min, {} breaks, {} quick switches",
                    d.number, d.minutes, d.capacity, d.breaks, d.switches
                );
            }
        }
    }
    println!();
    println!(
        "Deep = load ≥0.7; only an idle gap of ≥10 min resets a deep streak (reported in high-load minutes). Quick switches change project/context with a gap <15 min on the same day. Split extras are relative to the chunk-count lower bound from max_chunk, not proof a split was avoidable. Short/micro split chunks are <25/<15 min. Run with --inspect-schedules for full timelines and the weight and profile sweeps."
    );
    if complete {
        run_weight_sweep(&workloads[..2])?;
        run_profile_sweep(&workloads[..2])?;
    }
    Ok(())
}

fn run_weight_sweep(workloads: &[(&str, Problem)]) -> Result<(), String> {
    println!();
    println!("### Structural weight sensitivity");
    println!();
    println!(
        "| Scenario | Weight multiplier(s) | Deep streaks >120 / max deep min | Max continuous work min | Breaks >=10 | Available-day CV | Short split chunks | Quick switches | Tardy/min slack |"
    );
    println!("|---|---|---|---:|---:|---:|---:|---:|---|");
    type WeightChange = (&'static str, fn(&mut ObjectiveWeights));
    let cases: [WeightChange; 11] = [
        ("Calibrated", |_| {}),
        ("Fatigue ×0.5", |w| w.fatigue *= 0.5),
        ("Fatigue ×2", |w| w.fatigue *= 2.0),
        ("Balance ×0.5", |w| w.workload_balance *= 0.5),
        ("Balance ×2", |w| w.workload_balance *= 2.0),
        ("Switch ×0.5", |w| w.context_switch *= 0.5),
        ("Switch ×2", |w| w.context_switch *= 2.0),
        ("Tardiness ×0.5", |w| w.weighted_tardiness *= 0.5),
        ("Tardiness ×2", |w| w.weighted_tardiness *= 2.0),
        ("No makespan", |w| w.makespan = 0.0),
        ("No energy", |w| w.energy_loss = 0.0),
    ];
    for (name, problem) in workloads {
        let default = SolverConfig::for_problem(problem);
        for (label, change) in cases {
            let mut config = default.clone();
            change(&mut config.weights);
            let result = solve(problem, &config).map_err(|e| format!("{name} / {label}: {e:?}"))?;
            let s = inspect(problem, &result.schedule).structure;
            println!(
                "| {name} | {label} | {}/{} | {} | {} | {:.3} | {} | {} | {}/{:?} |",
                s.long_deep_streaks,
                s.longest_deep_streak,
                s.longest_work,
                s.breaks,
                s.active_daily_cv,
                s.split_short_chunks,
                s.switches,
                s.tardy,
                s.min_slack,
            );
        }
    }
    Ok(())
}

fn run_profile_sweep(workloads: &[(&str, Problem)]) -> Result<(), String> {
    println!("\n### Structural profile sensitivity\n");
    println!(
        "| Scenario | Recovery half-life | Daily load target | Deep streaks >120 / max deep min | Max continuous work min | Breaks >=10 | Available-day CV | Micro split chunks | Quick switches | Tardy/min slack |"
    );
    println!("|---|---:|---:|---|---:|---:|---:|---:|---:|---|");
    for (name, fixture) in workloads {
        let mut problem = fixture.clone();
        for half_life in [10, 15, 25] {
            for target in [65, 75, 85] {
                problem.execution_profile.recovery_half_life_min = f64::from(half_life);
                problem.execution_profile.daily_load_target_ratio = f64::from(target) / 100.0;
                let result = solve(&problem, &SolverConfig::for_problem(&problem))
                    .map_err(|e| format!("{name} / {half_life} min / {target}%: {e:?}"))?;
                let s = inspect(&problem, &result.schedule).structure;
                println!(
                    "| {name} | {half_life} | {target}% | {}/{} | {} | {} | {:.3} | {} | {} | {}/{:?} |",
                    s.long_deep_streaks,
                    s.longest_deep_streak,
                    s.longest_work,
                    s.breaks,
                    s.active_daily_cv,
                    s.split_micro_chunks,
                    s.switches,
                    s.tardy,
                    s.min_slack,
                );
            }
        }
    }
    Ok(())
}

fn run_generalization() -> Result<(), String> {
    let replay_config = ExecutionSimConfig::default();
    let mut policies = [
        ("RightShiftOnly", Vec::new()),
        ("BufferedRightShift", Vec::new()),
        ("PeriodicReopt", Vec::new()),
        ("AdaptiveOrdo", Vec::new()),
        ("ClairvoyantBound", Vec::new()),
    ];
    let (mut deadlines, mut unavoidable, mut adaptive_on_time, mut hindsight_on_time) =
        (0, 0, 0, 0);
    println!(
        "### Unseen 10-day plans and {}-day execution replays\n",
        replay_config.days
    );
    println!(
        "| Seed | Target utilization | Calibrated score: EDF → Ordo | Ordo tardy tasks | Ordo minimum slack (min) | Ordo pathological split episodes |"
    );
    println!("|---:|---:|---|---:|---:|---:|");
    for (&seed, percent) in replay_config.seeds.iter().zip(ORIGINAL_UTILIZATIONS) {
        let utilization = f64::from(percent) / 100.0;
        let problem = generate_unseen_workload(seed, 10, utilization);
        let config = SolverConfig::for_problem(&problem);
        let edf = solve_edf(&problem).map_err(|e| format!("seed {seed}, EDF: {e:?}"))?;
        let edf = evaluate(&problem, &edf, None);
        let ordo = solve(&problem, &config).map_err(|e| format!("seed {seed}, Ordo: {e:?}"))?;
        let s = inspect(&problem, &ordo.schedule).structure;
        let slack = s.min_slack.map_or_else(|| "—".into(), |n| n.to_string());
        let replay = simulate_long_running(seed, utilization, &replay_config);
        println!(
            "| {seed} | {percent}% | {:.6} → {:.6} | {} | {slack} | {} |",
            edf.scalarize(&config.weights),
            ordo.objective.scalarize(&config.weights),
            s.tardy,
            s.pathological_short_splits,
        );
        let bound = replay.clairvoyant;
        let count = |outcome: &ExecutionOutcome| {
            (outcome.on_time_completion_rate * bound.deadlined_tasks as f64).round() as usize
        };
        deadlines += bound.deadlined_tasks;
        unavoidable += bound.unavoidable_misses;
        adaptive_on_time += count(&replay.adaptive);
        if let Some(hindsight) = bound.hindsight {
            hindsight_on_time += count(&hindsight);
            policies[4].1.push(hindsight);
        }
        for ((_, outcomes), outcome) in policies.iter_mut().zip([
            replay.right_shift,
            replay.buffered,
            replay.periodic,
            replay.adaptive,
        ]) {
            outcomes.push(outcome);
        }
    }
    println!("\n### Realized execution summary\n");
    println!(
        "| Policy | Weighted tardiness | Mean on-time rate | Mean deadline slack (min) | Completed / unfinished | Inherently short tasks | Pathological split episodes | Mean daily workload CV | Days above 80% capacity | Longest continuous work (min) | Stability cost | History preserved |"
    );
    println!("|---|---:|---:|---:|---|---:|---:|---:|---:|---:|---:|---|");
    let seed_count = policies[0].1.len();
    let hindsight_complete = policies[4].1.len() == seed_count && seed_count > 0;
    for (index, (policy, outcomes)) in policies.iter().enumerate() {
        if index == 4 && !hindsight_complete {
            println!("| {policy} | — | — | — | — | — | — | — | — | — | — | — |");
        } else {
            print_execution_summary(policy, outcomes, index != 4);
        }
    }
    println!(
        "\nMeans are across seeds; longest work is the maximum across seeds. Weighted tardiness includes time accrued by unfinished tasks through the cutoff. Slack is measured only on completed tasks with deadlines."
    );
    println!(
        "\nHiGHS certifies at least {unavoidable} unavoidable misses out of {deadlines} deadlines (at most {} on-time completions). This capacity relaxation omits dependencies, chunk rules and policy-dependent missed sessions.",
        deadlines - unavoidable,
    );
    if hindsight_complete {
        println!(
            "AdaptiveOrdo completed {adaptive_on_time} deadlines on time; the feasible hindsight schedule completed {hindsight_on_time}. The gap is {} additional on-time completions in hindsight, with {} completions between hindsight and the certified ceiling. Hindsight uses future information and does not replay policy-dependent missed sessions.",
            hindsight_on_time as i128 - adaptive_on_time as i128,
            deadlines - unavoidable - hindsight_on_time,
        );
    } else {
        println!(
            "A feasible hindsight schedule was not found for every seed; aggregate hindsight metrics are unavailable."
        );
    }
    Ok(())
}

fn print_execution_summary(policy: &str, outcomes: &[ExecutionOutcome], online: bool) {
    let total = |value: fn(&ExecutionOutcome) -> usize| outcomes.iter().map(value).sum::<usize>();
    let sum = |value: fn(&ExecutionOutcome) -> f64| outcomes.iter().map(value).sum::<f64>();
    let n = outcomes.len() as f64;
    let slack = outcomes.iter().filter_map(|o| o.average_deadline_slack);
    let slack_count = slack.clone().count();
    let slack = if slack_count == 0 {
        "—".into()
    } else {
        format!("{:.0}", slack.sum::<f64>() / slack_count as f64)
    };
    let longest = outcomes
        .iter()
        .map(|o| o.longest_continuous_work)
        .max()
        .unwrap_or_default();
    let histories = outcomes.iter().filter(|o| o.history_preserved).count();
    let stability = if online {
        format!("{:.0}", sum(|o| o.cumulative_stability_cost))
    } else {
        "—".into()
    };
    println!(
        "| {policy} | {:.0} | {:.1}% | {slack} | {} / {} | {} | {} | {:.3} | {} | {longest} | {stability} | {histories}/{} |",
        sum(|o| o.cumulative_weighted_tardiness),
        100.0 * sum(|o| o.on_time_completion_rate) / n,
        total(|o| o.completed_tasks),
        total(|o| o.unfinished_tasks),
        total(|o| o.inherently_short_tasks),
        total(|o| o.pathological_short_splits),
        sum(|o| o.daily_workload_cv) / n,
        total(|o| o.days_over_80_percent_capacity),
        outcomes.len(),
    );
}

fn run_ablation() -> Result<(), String> {
    let config = ExecutionSimConfig::default();
    let original = || config.seeds.iter().copied().zip(ORIGINAL_UTILIZATIONS);
    let mut counterfactuals = [
        ("Legacy online", Vec::new()),
        ("No duration error", Vec::new()),
        ("No missed sessions", Vec::new()),
        ("No interruptions or urgent arrivals", Vec::new()),
        ("No deadline tightening", Vec::new()),
        ("No disruptions", Vec::new()),
        ("Full hindsight", Vec::new()),
        ("Matched-capacity hindsight", Vec::new()),
    ];
    let mut full_misses = 0;
    let mut matched_misses = 0;
    println!(
        "### {}-day execution fairness and counterfactuals\n",
        config.days
    );
    for (seed, percent) in original() {
        let study = study_execution(seed, f64::from(percent) / 100.0, &config);
        full_misses += study.full_hindsight.unavoidable_misses;
        matched_misses += study.matched_capacity_hindsight.unavoidable_misses;
        for ((_, outcomes), outcome) in counterfactuals.iter_mut().zip([
            study.baseline,
            study.no_duration_error,
            study.no_session_skips,
            study.no_interruptions_or_arrivals,
            study.no_deadline_tightening,
            study.no_disruptions,
            study
                .full_hindsight
                .hindsight
                .ok_or_else(|| format!("seed {seed}: no feasible full hindsight schedule found"))?,
            study.matched_capacity_hindsight.hindsight.ok_or_else(|| {
                format!("seed {seed}: no feasible matched-capacity hindsight schedule found")
            })?,
        ]) {
            outcomes.push(outcome);
        }
    }
    let original_deadlines = counterfactuals[3]
        .1
        .iter()
        .map(|o| o.deadlined_tasks)
        .sum::<usize>();
    println!(
        "| Counterfactual | On time | On time (original cohort) | Weighted tardiness | Skipped min | Dependency-blocked min |"
    );
    println!("|---|---:|---:|---:|---:|---:|");
    for (label, outcomes) in &counterfactuals {
        println!(
            "| {label} | {}/{} | {}/{original_deadlines} | {:.0} | {} | {} |",
            outcomes.iter().map(|o| o.on_time_tasks).sum::<usize>(),
            outcomes.iter().map(|o| o.deadlined_tasks).sum::<usize>(),
            outcomes
                .iter()
                .map(|o| o.on_time_known_tasks)
                .sum::<usize>(),
            outcomes
                .iter()
                .map(|o| o.cumulative_weighted_tardiness)
                .sum::<f64>(),
            outcomes
                .iter()
                .map(|o| o.missed_session_minutes)
                .sum::<i64>(),
            outcomes
                .iter()
                .map(|o| o.dependency_blocked_minutes)
                .sum::<i64>(),
        );
    }
    println!(
        "\nHiGHS certified at least {full_misses} unavoidable misses under full hindsight and {matched_misses} under matched capacity. Matched capacity blocks the legacy replay's skipped intervals; both hindsight schedules know future events."
    );

    for (cohort, seeds) in [
        ("Original", original().collect::<Vec<_>>()),
        ("Held out", HELD_OUT_WORKLOADS.to_vec()),
    ] {
        println!("\n### {cohort}: controlled adaptive ablation\n");
        let mut policies: Vec<(&str, Vec<ExecutionOutcome>)> = Vec::new();
        for (seed, percent) in seeds {
            for (label, outcome) in
                study_adaptive_ablation(seed, f64::from(percent) / 100.0, &config)
            {
                if let Some((_, outcomes)) = policies.iter_mut().find(|(name, _)| *name == label) {
                    outcomes.push(outcome);
                } else {
                    policies.push((label, vec![outcome]));
                }
            }
        }
        println!(
            "| Adaptive variant | On time | Weighted tardiness | Pathological split episodes | Mean daily workload CV | Longest continuous work (min) |"
        );
        println!("|---|---:|---:|---:|---:|---:|");
        for (label, outcomes) in policies {
            println!(
                "| {label} | {}/{} | {:.0} | {} | {:.3} | {} |",
                outcomes.iter().map(|o| o.on_time_tasks).sum::<usize>(),
                outcomes.iter().map(|o| o.deadlined_tasks).sum::<usize>(),
                outcomes
                    .iter()
                    .map(|o| o.cumulative_weighted_tardiness)
                    .sum::<f64>(),
                outcomes
                    .iter()
                    .map(|o| o.pathological_short_splits)
                    .sum::<usize>(),
                outcomes.iter().map(|o| o.daily_workload_cv).sum::<f64>() / outcomes.len() as f64,
                outcomes
                    .iter()
                    .map(|o| o.longest_continuous_work)
                    .max()
                    .unwrap_or_default(),
            );
        }
    }
    Ok(())
}

fn run_factorial() -> Result<(), String> {
    let config = ExecutionSimConfig::default();
    let original: Vec<_> = config
        .seeds
        .iter()
        .copied()
        .zip(ORIGINAL_UTILIZATIONS)
        .collect();
    let cohorts = [
        ("Original", original.as_slice()),
        ("Held-out", HELD_OUT_WORKLOADS.as_slice()),
        ("Fresh out-of-sample", FRESH_WORKLOADS.as_slice()),
    ];
    println!("### 2³ factorial: Reserve × Stability × Bias EMA\n");
    println!(
        "Midday recovery and PERT continuation are fixed; time-limited exact refinement is disabled."
    );
    println!(
        "Effects are per-workload averages. Main effects are on minus off; interactions are differences of differences.\n"
    );
    println!(
        "| Cohort | Effect | Δ on time | Δ weighted tardiness | Δ pathological splits | Δ daily workload CV | Δ longest continuous work (min) |"
    );
    println!("|---|---|---:|---:|---:|---:|---:|");
    for (cohort, seeds) in &cohorts[..2] {
        let rows: Vec<_> = seeds
            .par_iter()
            .map(|&(seed, percent)| {
                study_adaptive_factorial(seed, f64::from(percent) / 100.0, &config)
            })
            .collect();
        for (mask, effect) in [
            (1_u32, "Reserve"),
            (2, "Stability"),
            (4, "Bias EMA"),
            (3, "Reserve × Stability"),
            (5, "Reserve × Bias EMA"),
            (6, "Stability × Bias EMA"),
            (7, "Reserve × Stability × Bias EMA"),
        ] {
            let mut contrast = [0.0; 5];
            for row in &rows {
                for (cell, outcome) in row.iter().enumerate() {
                    let off = ((cell as u32 ^ mask) & mask).count_ones();
                    let sign = if off.is_multiple_of(2) { 1.0 } else { -1.0 };
                    for (total, value) in contrast.iter_mut().zip([
                        outcome.on_time_tasks as f64,
                        outcome.cumulative_weighted_tardiness,
                        outcome.pathological_short_splits as f64,
                        outcome.daily_workload_cv,
                        outcome.longest_continuous_work as f64,
                    ]) {
                        *total += sign * value;
                    }
                }
            }
            let divisor = (rows.len() * (8 >> mask.count_ones())) as f64;
            let [on_time, tardiness, splits, cv, longest] = contrast.map(|delta| delta / divisor);
            println!(
                "| {cohort} | {effect} | {on_time:+.3} | {tardiness:+.3} | {splits:+.3} | {cv:+.6} | {longest:+.3} |"
            );
        }
    }

    println!("\n### Paired adaptive-policy comparison\n");
    println!(
        "Counts and tardiness are pooled, daily workload CV is averaged across seeds, and longest work is the cohort maximum.\n"
    );
    println!(
        "| Cohort | Policy | On time | Weighted tardiness | Pathological split episodes | Mean daily workload CV | Longest continuous work (min) |"
    );
    println!("|---|---|---:|---:|---:|---:|---:|");
    for (cohort, seeds) in cohorts {
        let rows: Vec<_> = seeds
            .par_iter()
            .map(|&(seed, percent)| {
                study_adaptive_controller(seed, f64::from(percent) / 100.0, &config)
            })
            .collect();
        let Some(first) = rows.first() else {
            continue;
        };
        for (index, (label, _)) in first.iter().enumerate() {
            let outcomes = || rows.iter().map(|row| &row[index].1);
            println!(
                "| {cohort} | {label} | {}/{} | {:.0} | {} | {:.3} | {} |",
                outcomes().map(|o| o.on_time_tasks).sum::<usize>(),
                outcomes().map(|o| o.deadlined_tasks).sum::<usize>(),
                outcomes()
                    .map(|o| o.cumulative_weighted_tardiness)
                    .sum::<f64>(),
                outcomes()
                    .map(|o| o.pathological_short_splits)
                    .sum::<usize>(),
                outcomes().map(|o| o.daily_workload_cv).sum::<f64>() / rows.len() as f64,
                outcomes()
                    .map(|o| o.longest_continuous_work)
                    .max()
                    .unwrap_or_default(),
            );
        }
    }
    Ok(())
}

fn run_sustainable() -> Result<(), String> {
    let config = ExecutionSimConfig::default();
    let original: Vec<_> = config
        .seeds
        .iter()
        .copied()
        .zip(ORIGINAL_UTILIZATIONS)
        .collect();
    println!("### StaticFull: planned vs. realized work with sustainable constraints\n");
    println!(
        "Paired {}-day disrupted replays. Both arms are measured against the 120-minute cap, 15-minute recovery break, and 85% daily cap; only Sustainable enforces them. Maxima are per cohort; violations and deadline outcomes are pooled. Planned violations are counted per emitted plan.\n",
        config.days
    );
    println!(
        "| Cohort | StaticFull configuration | Planned / realized max (min) | Planned / realized continuous violations | Planned / realized daily-cap violations | On time | Weighted tardiness | Pathological split episodes |"
    );
    println!("|---|---|---:|---:|---:|---:|---:|---:|");
    for (cohort, seeds) in [
        ("Original", original.as_slice()),
        ("Fresh out-of-sample", FRESH_WORKLOADS.as_slice()),
    ] {
        let rows: Vec<_> = seeds
            .par_iter()
            .map(|&(seed, percent)| {
                study_human_constraints(seed, f64::from(percent) / 100.0, &config)
            })
            .collect();
        for (index, label) in ["Unconstrained", "Sustainable"].into_iter().enumerate() {
            let outcomes = || rows.iter().map(|row| &row[index]);
            println!(
                "| {cohort} | {label} | {} / {} | {} / {} | {} / {} | {}/{} | {:.0} | {} |",
                outcomes()
                    .map(|o| o.max_planned_continuous_work_min)
                    .max()
                    .unwrap_or_default(),
                outcomes()
                    .map(|o| o.max_realized_continuous_work_min)
                    .max()
                    .unwrap_or_default(),
                outcomes()
                    .map(|o| o.planned_continuous_violations)
                    .sum::<usize>(),
                outcomes()
                    .map(|o| o.realized_continuous_violations)
                    .sum::<usize>(),
                outcomes()
                    .map(|o| o.planned_daily_work_violations)
                    .sum::<usize>(),
                outcomes()
                    .map(|o| o.realized_daily_work_violations)
                    .sum::<usize>(),
                outcomes().map(|o| o.on_time_tasks).sum::<usize>(),
                outcomes().map(|o| o.deadlined_tasks).sum::<usize>(),
                outcomes()
                    .map(|o| o.cumulative_weighted_tardiness)
                    .sum::<f64>(),
                outcomes()
                    .map(|o| o.pathological_short_splits)
                    .sum::<usize>(),
            );
        }
    }
    Ok(())
}

fn run_holistic() -> Result<(), String> {
    println!("### Seven-day, 24-hour holistic schedule audit\n");
    println!(
        "| Scenario | Solver | Nightly sleep min / mean (h) | Nights ≥7 h | Bedtimes in window | Essential meals | Essential violations | Max waking meal gap (min) | Wind-down violations | Mean discretionary (min/day) | Max continuous work (min) | Work on time / due | Work deferred / total | Mean expected productivity | Max / final sleep debt (min) | Max circadian shift (min) |"
    );
    println!("|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|");
    for (scenario, problem) in [
        ("Professional", holistic_professional_week()),
        ("Overloaded", holistic_overloaded_week()),
        ("Disrupted/Irregular", holistic_disrupted_irregular_week()),
        ("Night-Owl", holistic_night_owl_week()),
    ] {
        let config = SolverConfig {
            iterations: 24,
            enable_exact_refinement: false,
            ..SolverConfig::for_problem(&problem)
        };
        let edf = solve_edf(&problem);
        let ordo = solve(&problem, &config).map(|r| r.schedule);
        for (solver, result) in [("EDF", edf), ("Ordo", ordo)] {
            let schedule = result.map_err(|e| format!("{scenario} {solver}: {e:?}"))?;
            let a = audit_holistic_schedule(&problem, &schedule);
            println!(
                "| {scenario} | {solver} | {:.1} / {:.1} | {}/{} | {}/{} | {}/{} | {} | {} | {} | {:.1} | {} | {}/{} | {}/{} | {:.1}% | {:.0} / {:.0} | {:.0} |",
                a.min_nightly_sleep_hours,
                a.mean_nightly_sleep_hours,
                a.nights_at_least_seven_hours,
                a.nights,
                a.bedtimes_in_window,
                a.bedtimes_observed,
                a.essential_meals_scheduled,
                a.essential_meals_required,
                a.essential_violations,
                a.max_waking_meal_gap_min,
                a.wind_down_violations,
                a.mean_daily_discretionary_min,
                a.max_continuous_work_min,
                a.work_on_time,
                a.work_deadlines,
                a.work_deferred,
                a.work_tasks,
                100.0 * a.mean_task_productivity,
                a.max_sleep_debt_min,
                a.final_sleep_debt_min,
                a.max_circadian_shift_min,
            );
        }
    }
    Ok(())
}

fn run_closed_loop() -> Result<(), String> {
    println!("### Four-seed, 14-day closed-loop hindsight comparison\n");
    closed_loop_cohort(
        [136431, 408917, 792271, 936097],
        simulate_closed_loop_holistic,
    )?;
    println!("\n### Held-out dependency workload with fixed commitments\n");
    closed_loop_cohort(
        [274619, 519823, 684757, 893053],
        simulate_dependency_closed_loop_holistic,
    )
}

fn closed_loop_cohort(
    seeds: [u64; 4],
    simulate: fn(u64, ClosedLoopMode) -> ClosedLoopSummary,
) -> Result<(), String> {
    println!(
        "Paired seeds: {seeds:?}. Counts and tardiness are pooled; productivity, sleep debt, and discretionary time are means across seeds. Circadian shift and continuous work are maxima across seeds.\n"
    );
    println!(
        "| Policy | On time / due | Weighted tardiness | Completed | Mean realized productivity | Mean peak / final sleep debt (min) | Max circadian shift (min) | Mean discretionary (min/day) | Essential violations | Max continuous work (min) | Placement misses | Execution misses | Dependency violations | Admission retries |"
    );
    println!("|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|");
    for mode in [
        ClosedLoopMode::OpenLoopDeadlineFirst,
        ClosedLoopMode::ClosedLoopBalanced,
        ClosedLoopMode::ClosedLoopRecoveryFirst,
        ClosedLoopMode::Hindsight,
    ] {
        let outcomes: Vec<_> = seeds
            .into_par_iter()
            .map(|seed| (seed, simulate(seed, mode)))
            .collect();
        let mut totals = ClosedLoopSummary::default();
        for (seed, report) in outcomes {
            if report.planning_failures > 0 {
                return Err(format!(
                    "{mode:?}, seed {seed}: {} failed replans",
                    report.planning_failures
                ));
            }
            totals.on_time += report.on_time;
            totals.placement_misses += report.placement_misses;
            totals.execution_misses += report.execution_misses;
            totals.dependency_violations += report.dependency_violations;
            totals.admission_retries += report.admission_retries;
            totals.due_tasks += report.due_tasks;
            totals.weighted_tardiness += report.weighted_tardiness;
            totals.completed_tasks += report.completed_tasks;
            totals.mean_task_productivity += report.mean_task_productivity;
            totals.max_sleep_debt_min += report.max_sleep_debt_min;
            totals.final_sleep_debt_min += report.final_sleep_debt_min;
            totals.max_circadian_shift_min = totals
                .max_circadian_shift_min
                .max(report.max_circadian_shift_min);
            totals.mean_daily_discretionary_min += report.mean_daily_discretionary_min;
            totals.essential_violations += report.essential_violations;
            totals.max_continuous_work_min = totals
                .max_continuous_work_min
                .max(report.max_continuous_work_min);
        }
        let n = seeds.len() as f64;
        println!(
            "| {mode:?} | {}/{} | {:.0} | {} | {:.2}% | {:.0} / {:.0} | {:.2} | {:.2} | {} | {} | {} | {} | {} | {} |",
            totals.on_time,
            totals.due_tasks,
            totals.weighted_tardiness,
            totals.completed_tasks,
            100.0 * totals.mean_task_productivity / n,
            totals.max_sleep_debt_min / n,
            totals.final_sleep_debt_min / n,
            totals.max_circadian_shift_min,
            totals.mean_daily_discretionary_min / n,
            totals.essential_violations,
            totals.max_continuous_work_min,
            totals.placement_misses,
            totals.execution_misses,
            totals.dependency_violations,
            totals.admission_retries,
        );
    }
    Ok(())
}

fn main() -> ExitCode {
    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    let result = if arguments.iter().any(|arg| arg == "--closed-loop") {
        run_closed_loop()
    } else if arguments.iter().any(|arg| arg == "--holistic") {
        run_holistic()
    } else if arguments.iter().any(|arg| arg == "--sustainable") {
        run_sustainable()
    } else if arguments.iter().any(|arg| arg == "--factorial") {
        run_factorial()
    } else if arguments.iter().any(|arg| arg == "--ablation") {
        run_ablation()
    } else if arguments.iter().any(|arg| arg == "--generalization") {
        run_generalization()
    } else if arguments.iter().any(|arg| arg == "--inspect-schedules") {
        run_structure(true)
    } else {
        run_head_to_head()
            .and_then(|()| run_specialized())
            .and_then(|()| run_human_execution())
            .and_then(|()| run_structure(false))
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ordo-bench: {error}");
            ExitCode::FAILURE
        }
    }
}
