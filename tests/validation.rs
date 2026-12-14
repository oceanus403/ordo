use ordo::baselines::{
    MetaheuristicConfig, solve_genetic_algorithm, solve_simulated_annealing, solve_tabu_search,
};
use ordo::model::{Calendar, DurationDist, Problem, Schedule, SplitPolicy, TaskId, TimeWindow};
use ordo::objective::{ObjectiveWeights, evaluate};
use ordo::propagate::Conflict;
use ordo::reschedule::ReschedulePolicy;
use ordo::scenarios::{
    BENCHMARK_SEED, FAT_TAIL_ROLLOUTS, adaptive_benchmark_policy, benchmark_config,
    high_uncertainty_fat_tail, infeasible_cycle_and_overload, large_scale_month,
    multi_project_workweek, replay_disruptions, rolling_horizon_disruptions,
    tight_zero_slack_bottleneck, uncertainty_config, university_study_plan,
};
use ordo::solver::{SolverConfig, solve, solve_edf, solve_msf, solve_wspt};
use ordo::uncertainty::{DurationSampling, evaluate_robustness_with_sampling};
use std::time::{Duration, Instant};

fn beats_classic_baselines(problem: &Problem) -> Duration {
    let config = benchmark_config(problem.tasks.len());
    let start = Instant::now();
    let ordo = solve(problem, &config).expect("Ordo must find a schedule");
    let elapsed = start.elapsed();
    assert_eq!(ordo.objective.hard_violations, 0.0);
    assert_eq!(ordo.schedule.tasks.len(), problem.tasks.len());
    let score = ordo.objective.scalarize(&config.weights);
    let baselines: [(&str, Result<Schedule, Conflict>); 3] = [
        ("EDF", solve_edf(problem)),
        ("WSPT", solve_wspt(problem)),
        ("MSF", solve_msf(problem)),
    ];
    for (name, schedule) in baselines {
        let schedule = schedule
            .unwrap_or_else(|err| panic!("{name} must supply a feasible comparison: {err:?}"));
        let baseline = evaluate(problem, &schedule, None);
        assert!(
            baseline.is_feasible(),
            "{name} returned an infeasible schedule"
        );
        let reference = baseline.scalarize(&config.weights);
        assert!(
            score < reference,
            "Ordo {score:.8} did not beat {name} {reference:.8}"
        );
    }
    elapsed
}

#[test]
fn multi_project_workweek_beats_all_baselines() {
    let problem = multi_project_workweek();
    assert!((35..=45).contains(&problem.tasks.len()));
    beats_classic_baselines(&problem);
}

#[test]
fn university_study_plan_beats_all_baselines() {
    let problem = university_study_plan();
    assert!((35..=45).contains(&problem.tasks.len()));
    beats_classic_baselines(&problem);
}

#[test]
fn solver_can_schedule_recovery_inside_a_long_preemptible_task() {
    let mut problem = multi_project_workweek();
    problem.tasks.truncate(1);
    problem.dependencies.clear();
    problem.study_plans.clear();
    problem.horizon_start = 0;
    problem.horizon_end = 240;
    problem.calendar = Calendar::new(vec![TimeWindow { start: 0, end: 240 }], vec![]);
    let task = &mut problem.tasks[0];
    task.fixed_start = None;
    task.locked = false;
    task.release = 0;
    task.deadline = None;
    task.progress_done = 0;
    task.duration = DurationDist::Deterministic(180);
    task.cognitive_load = 1.0;
    task.split = SplitPolicy::Preemptible {
        min_chunk: 25,
        max_chunk: 180,
        split_penalty: 0.0,
    };
    let result = solve(
        &problem,
        &SolverConfig {
            iterations: 0,
            ..SolverConfig::for_problem(&problem)
        },
    )
    .unwrap();
    let chunks = &result.schedule.tasks[0].chunks;
    assert!(result.objective.is_feasible());
    assert_eq!(chunks.len(), 2);
    assert!(chunks[1].start - chunks[0].end >= 15);
    assert!(
        chunks
            .iter()
            .all(|chunk| (60..=90).contains(&(chunk.end - chunk.start)))
    );
}

#[test]
fn calibrated_human_execution_is_valid_under_sensitivity_variants() {
    for (name, mut problem) in [
        ("workweek", multi_project_workweek()),
        ("university", university_study_plan()),
    ] {
        let reference = solve_edf(&problem).unwrap();
        for (half_life, target) in [(10.0, 0.65), (15.0, 0.75), (25.0, 0.85)] {
            problem.execution_profile.recovery_half_life_min = half_life;
            problem.execution_profile.daily_load_target_ratio = target;
            let config = SolverConfig {
                iterations: 16,
                seed: BENCHMARK_SEED,
                ..SolverConfig::for_problem(&problem)
            };
            let result = solve(&problem, &config).unwrap();
            let baseline = evaluate(&problem, &reference, None);
            let actual = result.objective;
            assert!(actual.is_feasible() && baseline.is_feasible());
            assert_eq!(actual, evaluate(&problem, &result.schedule, None));
            assert!(actual.scalarize(&config.weights) <= baseline.scalarize(&config.weights));
            eprintln!(
                "{name} recovery={half_life} target={target}: EDF -> Ordo fatigue {:.2} -> {:.2}, fragmentation {:.2} -> {:.2}, daily load cost {:.2} -> {:.2}",
                baseline.fatigue_cost,
                actual.fatigue_cost,
                baseline.fragmentation_cost,
                actual.fragmentation_cost,
                baseline.workload_balance_cost,
                actual.workload_balance_cost,
            );
        }
    }
}

#[test]
fn ordo_matches_or_beats_advanced_baselines_on_multi_objective_fixtures() {
    for problem in [multi_project_workweek(), university_study_plan()] {
        let config = benchmark_config(problem.tasks.len());
        let ordo = solve(&problem, &config).unwrap();
        assert!(ordo.objective.is_feasible());
        let baseline = MetaheuristicConfig {
            iterations: 8,
            seed: config.seed,
            weights: config.weights,
            ..MetaheuristicConfig::default()
        };
        for (name, result) in [
            ("tabu", solve_tabu_search(&problem, &baseline)),
            ("annealing", solve_simulated_annealing(&problem, &baseline)),
            ("genetic", solve_genetic_algorithm(&problem, &baseline)),
        ] {
            let result = result.unwrap_or_else(|error| panic!("{name}: {error:?}"));
            assert_eq!(result.schedule.tasks.len(), problem.tasks.len());
            assert!(result.evaluations > 1);
            let objective = evaluate(&problem, &result.schedule, baseline.baseline.as_ref());
            assert_eq!(result.objective, objective);
            assert!(objective.is_feasible(), "{name}: {objective:?}");
            let reference = objective.scalarize(&config.weights);
            let ordo_score = ordo.objective.scalarize(&config.weights);
            assert!(
                ordo_score <= reference,
                "Ordo {ordo_score:.8} lost to {name} {reference:.8}"
            );
        }
    }
}

#[test]
fn large_scale_month_beats_all_baselines_within_three_seconds() {
    let problem = large_scale_month();
    assert!(problem.tasks.len() >= 200);
    let elapsed = beats_classic_baselines(&problem);
    assert!(elapsed < Duration::from_secs(3), "Ordo took {elapsed:?}");
}

#[test]
fn adaptive_rolling_replay_reduces_tardiness_without_moving_history() {
    let scenario = rolling_horizon_disruptions();
    assert!(
        scenario
            .checkpoints
            .iter()
            .map(|batch| batch.events.len())
            .sum::<usize>()
            >= 12
    );
    assert!(scenario.checkpoints.windows(2).all(|w| w[0].now < w[1].now));
    let weights = ObjectiveWeights::default();
    let right = replay_disruptions(
        &scenario,
        ReschedulePolicy::RightShiftOnly,
        &weights,
        BENCHMARK_SEED,
    )
    .unwrap();
    let adaptive = replay_disruptions(
        &scenario,
        adaptive_benchmark_policy(),
        &weights,
        BENCHMARK_SEED,
    )
    .unwrap();
    for result in [right, adaptive] {
        assert_eq!(result.feasible_checkpoints, scenario.checkpoints.len());
        assert!(result.history_preserved);
    }
    assert!(
        adaptive.cumulative_tardiness < right.cumulative_tardiness,
        "adaptive {adaptive:?}, right shift {right:?}"
    );
}

#[test]
fn infeasible_scenarios_report_the_exact_conflicts() {
    let (cycle, overload) = infeasible_cycle_and_overload();
    let config = SolverConfig::default();
    assert_eq!(
        solve(&cycle, &config),
        Err(Conflict {
            message: "negative cycle in temporal constraints".into(),
            involved_tasks: vec![TaskId(1), TaskId(2), TaskId(3)],
        })
    );
    assert_eq!(
        solve(&overload, &config),
        Err(Conflict {
            message: "unary resource overload".into(),
            involved_tasks: vec![TaskId(11), TaskId(12), TaskId(13)],
        })
    );
}

#[test]
fn bottleneck_fails_edf_but_hybrid_fills_every_available_minute() {
    let problem = tight_zero_slack_bottleneck();
    assert_eq!(problem.tasks.len(), 9);
    assert!(solve_edf(&problem).is_err());
    let result = solve(&problem, &benchmark_config(9)).unwrap();
    assert_eq!(result.objective.hard_violations, 0.0);
    assert_eq!(result.objective.makespan, 28.0);
}

#[test]
fn uncertainty_weight_improves_held_seed_fat_tail_rollouts() {
    let problem = high_uncertainty_fat_tail();
    let deterministic = solve(&problem, &uncertainty_config(false)).unwrap();
    let aware = solve(&problem, &uncertainty_config(true)).unwrap();
    let replay = |schedule| {
        evaluate_robustness_with_sampling(
            &problem,
            schedule,
            FAT_TAIL_ROLLOUTS,
            BENCHMARK_SEED,
            DurationSampling::LognormalStress,
        )
    };
    let a = replay(&deterministic.schedule);
    let b = replay(&aware.schedule);
    assert!(aware.objective.risk_cvar < deterministic.objective.risk_cvar);
    assert!(
        b.on_time_probability > a.on_time_probability || b.cvar_90_tardiness < a.cvar_90_tardiness,
        "risk-aware {b:?}, risk-disabled {a:?}"
    );
}
