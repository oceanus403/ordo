use ordo::baselines::{
    MetaheuristicConfig, solve_genetic_algorithm, solve_simulated_annealing, solve_tabu_search,
};
use ordo::model::{
    ActivityKind, Calendar, Deadline, DeadlineKind, DurationDist, HardHumanConstraints,
    HolisticProfile, Problem, Schedule, ScheduledChunk, ScheduledTask, SplitPolicy, TaskId,
    TimeWindow,
};
use ordo::objective::{ObjectiveWeights, evaluate};
use ordo::propagate::Conflict;
use ordo::reschedule::{BiasTracker, ReschedulePolicy};
use ordo::scenarios::holistic::{
    ClosedLoopMode, audit_holistic_schedule, holistic_disrupted_irregular_week,
    holistic_night_owl_week, holistic_overloaded_week, holistic_professional_week,
    simulate_closed_loop_holistic, simulate_dependency_closed_loop_holistic,
};
use ordo::scenarios::inspection::inspect;
use ordo::scenarios::simulation::{
    ExecutionOutcome, ExecutionSimConfig, generate_unseen_workload, simulate_long_running,
    solve_clairvoyant, study_adaptive_ablation, study_adaptive_controller,
    study_adaptive_factorial, study_execution, study_human_constraints,
};
use ordo::scenarios::{
    BENCHMARK_SEED, FAT_TAIL_ROLLOUTS, adaptive_benchmark_policy, benchmark_config,
    high_uncertainty_fat_tail, infeasible_cycle_and_overload, large_scale_month,
    multi_project_workweek, replay_disruptions, rolling_horizon_disruptions,
    tight_zero_slack_bottleneck, uncertainty_config, university_study_plan,
};
use ordo::solver::{SolverConfig, solve, solve_edf, solve_msf, solve_wspt};
use ordo::uncertainty::{DurationSampling, evaluate_robustness_with_sampling};
use rayon::prelude::*;
use std::time::{Duration, Instant};

#[test]
fn closed_loop_protects_essential_needs_and_improves_sleep_debt_and_productivity() {
    let run = |mode| {
        let report = simulate_closed_loop_holistic(136431, mode);
        assert_eq!(report.planning_failures, 0, "{mode:?}: {report:?}");
        assert_eq!(report.essential_violations, 0, "{mode:?}: {report:?}");
        assert!((1..=120).contains(&report.max_continuous_work_min));
        report
    };
    let open = run(ClosedLoopMode::OpenLoopDeadlineFirst);
    for mode in [
        ClosedLoopMode::ClosedLoopBalanced,
        ClosedLoopMode::ClosedLoopRecoveryFirst,
    ] {
        let closed = run(mode);
        assert_eq!(closed.due_tasks, open.due_tasks);
        assert!(
            closed.max_sleep_debt_min < open.max_sleep_debt_min,
            "{mode:?}"
        );
        assert!(
            closed.final_sleep_debt_min < open.final_sleep_debt_min,
            "{mode:?}"
        );
        assert!(
            closed.mean_task_productivity > open.mean_task_productivity,
            "{mode:?}"
        );
    }
}

#[test]
fn hindsight_and_online_work_preserve_realized_project_lags_and_essential_needs() {
    let seed = 274619;
    for mode in [
        ClosedLoopMode::ClosedLoopBalanced,
        ClosedLoopMode::Hindsight,
    ] {
        let report = simulate_dependency_closed_loop_holistic(seed, mode);
        assert_eq!(report.planning_failures, 0, "{mode:?}: {report:?}");
        assert_eq!(report.essential_violations, 0, "{mode:?}: {report:?}");
        assert_eq!(report.dependency_violations, 0, "{mode:?}: {report:?}");
        assert!(
            (1..=120).contains(&report.max_continuous_work_min),
            "{mode:?}: {report:?}"
        );
        assert!(
            report.completed_tasks > report.due_tasks / 2,
            "{mode:?}: {report:?}"
        );
        assert_eq!(
            report.due_tasks - report.on_time,
            report.placement_misses + report.execution_misses
        );
    }
}

#[test]
fn holistic_weeks_protect_daily_needs_under_normal_and_overloaded_work() {
    for (problem, overloaded) in [
        (holistic_professional_week(), false),
        (holistic_overloaded_week(), true),
    ] {
        let config = SolverConfig {
            iterations: 24,
            enable_exact_refinement: false,
            ..SolverConfig::for_problem(&problem)
        };
        let solved = solve(&problem, &config).unwrap();
        assert_eq!(
            evaluate(&problem, &solved.schedule, None).hard_violations,
            0.0
        );
        let report = audit_holistic_schedule(&problem, &solved.schedule);
        assert_eq!((report.nights_at_least_seven_hours, report.nights), (7, 7));
        assert_eq!(
            (
                report.essential_meals_scheduled,
                report.essential_meals_required
            ),
            (21, 21)
        );
        assert_eq!(report.essential_violations, 0, "{report:?}");
        assert_eq!(report.wind_down_violations, 0, "{report:?}");
        assert!(report.max_continuous_work_min <= 120, "{report:?}");
        if overloaded {
            assert!(report.work_deferred > 0, "{report:?}");
            assert!(solved.objective.weighted_tardiness > 0.0);
        } else {
            assert_eq!(report.work_deferred, 0, "{report:?}");
            assert_eq!((report.work_on_time, report.work_deadlines), (8, 8));
            assert_eq!(
                (report.bedtimes_in_window, report.bedtimes_observed),
                (6, 6)
            );
            assert!(report.max_waking_meal_gap_min <= 360, "{report:?}");
        }
    }
}

#[test]
fn holistic_audit_counts_unplaced_essential_activities_and_nights() {
    let problem = holistic_professional_week();
    let report = audit_holistic_schedule(&problem, &Schedule::default());
    assert_eq!(report.nights_at_least_seven_hours, 0);
    assert_eq!(report.min_nightly_sleep_hours, 0.0);
    assert_eq!(report.essential_meals_scheduled, 0);
    assert_eq!(report.essential_violations, 35);
    assert_eq!(report.work_deferred, report.work_tasks);
    assert_eq!(report.max_continuous_work_min, 0);
    assert_eq!(report.mean_task_productivity, 0.0);
    assert_eq!(report.final_sleep_debt_min, 7.0 * 480.0);
}

#[test]
fn holistic_disrupted_irregular_week_preserves_needs_and_pays_down_sleep_debt() {
    let problem = holistic_disrupted_irregular_week();
    let config = SolverConfig {
        iterations: 24,
        enable_exact_refinement: false,
        ..SolverConfig::for_problem(&problem)
    };
    let result = solve(&problem, &config).unwrap();
    assert!(result.objective.is_feasible(), "{:?}", result.objective);
    let ordo = audit_holistic_schedule(&problem, &result.schedule);
    let edf = audit_holistic_schedule(&problem, &solve_edf(&problem).unwrap());
    for report in [&ordo, &edf] {
        assert_eq!(report.essential_violations, 0, "{report:?}");
        assert_eq!(report.nights_at_least_seven_hours, 7, "{report:?}");
        assert_eq!(report.essential_meals_scheduled, 21, "{report:?}");
        assert!(report.max_continuous_work_min <= 120, "{report:?}");
    }
    let sleeps: Vec<_> = problem
        .tasks
        .iter()
        .filter(|t| t.kind == ActivityKind::Sleep)
        .map(|t| result.schedule.get(t.id).unwrap().total_duration())
        .collect();
    assert_eq!(&sleeps[1..4], &[420, 420, 420]);
    assert!(
        sleeps[4..].iter().any(|&duration| duration > 480),
        "{sleeps:?}"
    );
    assert!(ordo.work_deferred > 0, "{ordo:?}");
    assert!(ordo.max_sleep_debt_min >= 180.0, "{ordo:?}");
    assert!(
        ordo.final_sleep_debt_min < ordo.max_sleep_debt_min,
        "{ordo:?}"
    );
    assert!(
        ordo.final_sleep_debt_min < edf.final_sleep_debt_min,
        "{ordo:?} vs {edf:?}"
    );
    assert!(ordo.max_circadian_shift_min > 0.0, "{ordo:?}");
    assert!(
        ordo.mean_task_productivity > edf.mean_task_productivity,
        "{ordo:?} vs {edf:?}"
    );
}

#[test]
fn holistic_night_owl_week_preserves_needs_and_near_baseline_productivity() {
    let problem = holistic_night_owl_week();
    assert_eq!(problem.holistic, Some(HolisticProfile::night_owl()));
    let config = SolverConfig {
        iterations: 24,
        enable_exact_refinement: false,
        ..SolverConfig::for_problem(&problem)
    };
    let result = solve(&problem, &config).unwrap();
    assert!(result.objective.is_feasible(), "{:?}", result.objective);
    let ordo = audit_holistic_schedule(&problem, &result.schedule);
    let edf = audit_holistic_schedule(&problem, &solve_edf(&problem).unwrap());
    for report in [&ordo, &edf] {
        assert_eq!(report.essential_violations, 0, "{report:?}");
        assert_eq!(report.nights_at_least_seven_hours, 7, "{report:?}");
        assert_eq!(report.essential_meals_scheduled, 21, "{report:?}");
        assert_eq!(report.work_deferred, 0, "{report:?}");
        assert!(report.max_continuous_work_min <= 120, "{report:?}");
    }
    assert!(
        (0.95..=1.0).contains(&ordo.mean_task_productivity),
        "{ordo:?}"
    );
    assert_eq!((ordo.work_on_time, ordo.work_deadlines), (8, 8));
    assert_eq!(ordo.wind_down_violations, 0, "{ordo:?}");
    assert!(ordo.bedtimes_in_window > edf.bedtimes_in_window, "{ordo:?}");
    assert!(
        ordo.max_continuous_work_min < edf.max_continuous_work_min,
        "{ordo:?}"
    );
    assert!(
        ordo.max_circadian_shift_min < edf.max_circadian_shift_min,
        "{ordo:?} vs {edf:?}"
    );
}

#[test]
fn inherent_short_work_is_not_pathological_fragmentation() {
    let mut problem = multi_project_workweek();
    problem.tasks.truncate(2);
    problem.dependencies.clear();
    problem.horizon_end = 300;
    problem.calendar = Calendar::new(vec![TimeWindow { start: 0, end: 300 }], vec![]);
    for (t, duration) in problem.tasks.iter_mut().zip([15, 90]) {
        t.release = 0;
        t.deadline = None;
        t.cognitive_load = 1.0;
        t.duration = DurationDist::Deterministic(duration);
    }
    problem.tasks[1].split = SplitPolicy::Preemptible {
        min_chunk: 15,
        max_chunk: 90,
        split_penalty: 0.0,
    };
    let mut schedule = Schedule {
        tasks: vec![
            ScheduledTask {
                task_id: problem.tasks[0].id,
                chunks: vec![ScheduledChunk { start: 0, end: 15 }],
            },
            ScheduledTask {
                task_id: problem.tasks[1].id,
                chunks: vec![ScheduledChunk {
                    start: 30,
                    end: 120,
                }],
            },
        ],
    };
    let score = evaluate(&problem, &schedule, None);
    assert!(score.is_feasible());
    assert_eq!(score.fragmentation_cost, 0.0);
    let structure = inspect(&problem, &schedule).structure;
    assert_eq!(structure.inherently_short_tasks, 1);
    assert_eq!(structure.pathological_short_splits, 0);
    schedule.tasks[1].chunks = (0..6)
        .map(|i| ScheduledChunk {
            start: 30 + i * 25,
            end: 45 + i * 25,
        })
        .collect();
    let score = evaluate(&problem, &schedule, None);
    assert!(score.is_feasible());
    assert!(score.fragmentation_cost > 25.0);
    let structure = inspect(&problem, &schedule).structure;
    assert_eq!(structure.inherently_short_tasks, 1);
    assert_eq!(structure.pathological_short_splits, 6);
}

#[test]
fn default_search_generalizes_across_unseen_workloads() {
    for (seed, utilization) in [
        (101, 0.42),
        (307, 0.50),
        (509, 0.58),
        (701, 0.63),
        (907, 0.69),
        (1103, 0.74),
    ] {
        let problem = generate_unseen_workload(seed, 10, utilization);
        let config = SolverConfig::for_problem(&problem);
        let actual = solve(&problem, &config).unwrap();
        let edf = evaluate(&problem, &solve_edf(&problem).unwrap(), None);
        assert!(actual.objective.is_feasible() && edf.is_feasible());
        let metrics = inspect(&problem, &actual.schedule).structure;
        assert!(metrics.inherently_short_tasks > 0);
        assert_eq!(metrics.split_micro_chunks, 0);
        assert!(
            actual.objective.scalarize(&config.weights) < edf.scalarize(&config.weights),
            "seed {seed}"
        );
        eprintln!(
            "seed {seed} utilization {utilization}: EDF {:.6} → {:.6}, tardy {}, slack {:?}, pathological {}, daily CV {:.3}, continuous {}",
            edf.scalarize(&config.weights),
            actual.objective.scalarize(&config.weights),
            metrics.tardy,
            metrics.min_slack,
            metrics.pathological_short_splits,
            metrics.daily_cv,
            metrics.longest_work
        );
    }
}

#[test]
fn unseen_execution_replays_compare_realized_tardiness() {
    let config = ExecutionSimConfig::default();
    let mut totals = [0.0, 0.0];
    for (&seed, utilization) in config
        .seeds
        .iter()
        .zip([0.42, 0.50, 0.58, 0.63, 0.69, 0.74])
    {
        let result = simulate_long_running(seed, utilization, &config);
        eprintln!("seed {seed} at {utilization}: {result:?}");
        let upper = result.clairvoyant.on_time_upper_bound();
        let hindsight = result.clairvoyant.hindsight.as_ref().unwrap();
        assert!(hindsight.history_preserved);
        assert!(hindsight.on_time_completion_rate <= upper);
        let a = result.adaptive;
        let b = result.right_shift;
        for outcome in [&a, &b, &result.buffered, &result.periodic] {
            assert!(outcome.on_time_completion_rate <= upper);
            assert!(outcome.history_preserved);
            assert!(outcome.observed_overruns > 0);
            assert!(outcome.interrupted_days > 0);
            assert!(outcome.missed_sessions > 0);
            assert!(outcome.tightened_deadlines > 0);
            assert!(outcome.completed_tasks > 0);
        }
        assert!(a.daily_workload_cv < 0.5);
        totals[0] += a.cumulative_weighted_tardiness;
        totals[1] += b.cumulative_weighted_tardiness;
    }
    assert!(totals[0] < totals[1], "{totals:?}");
}

#[test]
#[ignore = "runs paired 12-day release benchmarks"]
fn execution_counterfactual_study() {
    let config = ExecutionSimConfig::default();
    eprintln!(
        "seed,policy,on_time,deadlines,known_on_time,tardiness,splits,cv,longest,skipped_minutes,dependency_blocked_minutes,instability"
    );
    let row = |seed, label, x: &ExecutionOutcome| {
        assert!(x.history_preserved);
        eprintln!(
            "{seed},{label},{},{},{},{:.0},{},{:.6},{},{},{},{:.0}",
            x.on_time_tasks,
            x.deadlined_tasks,
            x.on_time_known_tasks,
            x.cumulative_weighted_tardiness,
            x.pathological_short_splits,
            x.daily_workload_cv,
            x.longest_continuous_work,
            x.missed_session_minutes,
            x.dependency_blocked_minutes,
            x.cumulative_stability_cost
        );
    };
    for (&seed, utilization) in config
        .seeds
        .iter()
        .zip([0.42, 0.50, 0.58, 0.63, 0.69, 0.74])
    {
        let study = study_execution(seed, utilization, &config);
        for (label, outcome) in [
            ("base", &study.baseline),
            ("no_duration_error", &study.no_duration_error),
            ("no_session_skips", &study.no_session_skips),
            (
                "no_interruptions_or_arrivals",
                &study.no_interruptions_or_arrivals,
            ),
            ("no_deadline_tightening", &study.no_deadline_tightening),
            ("no_disruptions", &study.no_disruptions),
        ] {
            row(seed, label, outcome);
        }
        for (label, bound) in [
            ("full_hindsight", &study.full_hindsight),
            (
                "matched_capacity_hindsight",
                &study.matched_capacity_hindsight,
            ),
        ] {
            row(seed, label, bound.hindsight.as_ref().unwrap());
            eprintln!("bound,{seed},{label},{}", bound.unavoidable_misses);
        }
    }
}

#[test]
#[ignore = "runs paired 12-day release benchmarks"]
fn adaptive_ablation_study() {
    let config = ExecutionSimConfig::default();
    eprintln!("cohort,seed,policy,on_time,deadlines,tardiness,splits,cv,longest,instability");
    for (cohort, workload) in [
        (
            "development",
            vec![
                (101, 0.42),
                (307, 0.50),
                (509, 0.58),
                (701, 0.63),
                (907, 0.69),
                (1103, 0.74),
            ],
        ),
        (
            "held_out",
            vec![(2047, 0.46), (3253, 0.56), (4787, 0.66), (6131, 0.76)],
        ),
    ] {
        for (seed, utilization) in workload {
            for (label, x) in study_adaptive_ablation(seed, utilization, &config) {
                assert!(x.history_preserved);
                eprintln!(
                    "{cohort},{seed},{label},{},{},{:.0},{},{:.6},{},{:.0}",
                    x.on_time_tasks,
                    x.deadlined_tasks,
                    x.cumulative_weighted_tardiness,
                    x.pathological_short_splits,
                    x.daily_workload_cv,
                    x.longest_continuous_work,
                    x.cumulative_stability_cost
                );
            }
        }
    }
}

#[test]
#[ignore = "runs 80 paired 12-day release replays"]
fn adaptive_factorial_study() {
    let config = ExecutionSimConfig::default();
    eprintln!("cohort,contrast,on_time,tardiness,splits,cv,longest");
    for (cohort, seeds) in [
        ("original", ORIGINAL_WORKLOADS.as_slice()),
        ("held_out", HELD_OUT_WORKLOADS.as_slice()),
    ] {
        let rows: Vec<_> = seeds
            .par_iter()
            .map(|&(seed, utilization)| {
                (seed, study_adaptive_factorial(seed, utilization, &config))
            })
            .collect();
        let mut means = [[0.0; 5]; 8];
        for (seed, outcomes) in rows {
            for (cell, x) in outcomes.into_iter().enumerate() {
                assert!(x.history_preserved, "{seed}, {cell}");
                for (total, value) in means[cell].iter_mut().zip(factorial_metrics(&x)) {
                    *total += value / seeds.len() as f64;
                }
            }
        }
        for (cell, [on_time, tardiness, splits, cv, longest]) in means.into_iter().enumerate() {
            eprintln!(
                "{cohort},cell_{cell:03b},{on_time:.3},{tardiness:.3},{splits:.3},{cv:.6},{longest:.3}"
            );
        }
        for (mask, label) in [
            (1, "reserve"),
            (2, "stability"),
            (4, "bias"),
            (3, "reserve*stability"),
            (5, "reserve*bias"),
            (6, "stability*bias"),
        ] {
            let [on_time, tardiness, splits, cv, longest] = factorial_contrast(&means, mask);
            eprintln!(
                "{cohort},{label},{on_time:.3},{tardiness:.3},{splits:.3},{cv:.6},{longest:.3}"
            );
        }
    }
}

const ORIGINAL_WORKLOADS: [(u64, f64); 6] = [
    (101, 0.42),
    (307, 0.50),
    (509, 0.58),
    (701, 0.63),
    (907, 0.69),
    (1103, 0.74),
];
const HELD_OUT_WORKLOADS: [(u64, f64); 4] =
    [(2047, 0.46), (3253, 0.56), (4787, 0.66), (6131, 0.76)];
const FRESH_WORKLOADS: [(u64, f64); 4] =
    [(10037, 0.44), (12239, 0.53), (15413, 0.67), (18217, 0.78)];

#[test]
fn hard_human_constraints_distinguish_recovery_daily_limits_and_fixed_work() {
    let mut problem = multi_project_workweek();
    problem.tasks.truncate(3);
    problem.dependencies.clear();
    problem.horizon_end = 2 * 1440;
    problem.calendar = Calendar::new(
        vec![
            TimeWindow { start: 0, end: 180 },
            TimeWindow {
                start: 1440,
                end: 1620,
            },
        ],
        vec![],
    );
    problem.execution_profile.hard_constraints = HardHumanConstraints::sustainable();
    let make = |id, start, end| ScheduledTask {
        task_id: id,
        chunks: vec![ScheduledChunk { start, end }],
    };
    for (task, duration) in problem.tasks.iter_mut().zip([70, 70, 30]) {
        task.release = 0;
        task.deadline = None;
        task.duration = DurationDist::Deterministic(duration);
        task.split = SplitPolicy::NonPreemptible;
    }
    let [a, b, c] = [
        problem.tasks[0].id,
        problem.tasks[1].id,
        problem.tasks[2].id,
    ];
    let mut plan = Schedule {
        tasks: vec![make(a, 0, 70), make(b, 79, 149), make(c, 150, 180)],
    };
    let s = inspect(&problem, &plan).structure;
    assert_eq!(s.max_continuous_work_min, 170);
    assert_eq!(s.continuous_work_violations, 1);
    assert_eq!(s.daily_work_violations, 1);
    assert_eq!(evaluate(&problem, &plan, None).hard_violations, 50.0 + 17.0);
    plan.tasks[1] = make(b, 85, 155);
    plan.tasks[2] = make(c, 1440, 1470);
    assert!(evaluate(&problem, &plan, None).is_feasible());
    problem.tasks[0].fixed_start = Some(0);
    problem.tasks[0].duration = DurationDist::Deterministic(140);
    plan.tasks[0] = make(a, 0, 140);
    plan.tasks[1] = make(b, 1485, 1555);
    assert!(evaluate(&problem, &plan, None).is_feasible());
    let mut empty = problem.clone();
    empty.tasks.clear();
    assert!(evaluate(&empty, &Schedule::default(), None).is_feasible());
}

#[test]
fn sustainable_human_constraints_are_feasible_on_planning_fixtures() {
    let fixtures = [multi_project_workweek(), university_study_plan()]
        .into_iter()
        .chain(
            FRESH_WORKLOADS
                .map(|(seed, utilization)| generate_unseen_workload(seed, 10, utilization)),
        );
    for mut problem in fixtures {
        problem.execution_profile.hard_constraints = HardHumanConstraints::sustainable();
        let mut config = SolverConfig::for_problem(&problem);
        config.enable_exact_refinement = false;
        let plan = solve(&problem, &config).unwrap();
        assert!(plan.objective.is_feasible(), "{:?}", plan.objective);
        let metrics = inspect(&problem, &plan.schedule).structure;
        assert_eq!(metrics.continuous_work_violations, 0);
        assert_eq!(metrics.daily_work_violations, 0);
        eprintln!(
            "fixture: {} tasks, max work {} minutes",
            problem.tasks.len(),
            metrics.max_continuous_work_min
        );
    }
}

#[test]
#[ignore = "runs 20 paired 12-day release replays"]
fn sustainable_human_constraints_replay_study() {
    let config = ExecutionSimConfig::default();
    eprintln!(
        "cohort,seed,policy,planned_max,realized_max,planned_violations,realized_violations,on_time,deadlines,tardiness,splits"
    );
    for (cohort, seeds) in [
        ("original", ORIGINAL_WORKLOADS.as_slice()),
        ("fresh", FRESH_WORKLOADS.as_slice()),
    ] {
        let paired: Vec<_> = seeds
            .par_iter()
            .map(|&(seed, utilization)| (seed, study_human_constraints(seed, utilization, &config)))
            .collect();
        for (seed, outcomes) in paired {
            for (policy, r) in ["StaticFull", "Sustainable"].into_iter().zip(outcomes) {
                eprintln!(
                    "{cohort},{seed},{policy},{},{},{},{},{},{},{:.0},{}",
                    r.max_planned_continuous_work_min,
                    r.max_realized_continuous_work_min,
                    r.planned_continuous_violations,
                    r.realized_continuous_violations,
                    r.on_time_tasks,
                    r.deadlined_tasks,
                    r.cumulative_weighted_tardiness,
                    r.pathological_short_splits
                );
                if policy == "Sustainable" {
                    assert!(r.history_preserved, "seed {seed}");
                    assert_eq!(r.planned_continuous_violations, 0, "seed {seed}");
                    assert_eq!(r.realized_continuous_violations, 0, "seed {seed}");
                    assert_eq!(r.planned_daily_work_violations, 0, "seed {seed}");
                    assert_eq!(r.realized_daily_work_violations, 0, "seed {seed}");
                }
            }
        }
    }
}

#[test]
#[ignore = "runs 42 paired 12-day release replays"]
fn state_adaptive_generalization_study() {
    let config = ExecutionSimConfig::default();
    eprintln!("cohort,seed,policy,on_time,deadlines,tardiness,splits,cv,longest");
    for (cohort, seeds) in [
        ("original", ORIGINAL_WORKLOADS.as_slice()),
        ("held_out", HELD_OUT_WORKLOADS.as_slice()),
        ("fresh", FRESH_WORKLOADS.as_slice()),
    ] {
        let rows: Vec<_> = seeds
            .par_iter()
            .map(|&(seed, utilization)| {
                (seed, study_adaptive_controller(seed, utilization, &config))
            })
            .collect();
        for (seed, outcomes) in rows {
            let deadlines = outcomes[0].1.deadlined_tasks;
            for (label, x) in outcomes {
                assert!(x.history_preserved, "{seed}, {label}");
                assert_eq!(deadlines, x.deadlined_tasks, "{seed}, {label}");
                eprintln!(
                    "{cohort},{seed},{label},{},{deadlines},{:.0},{},{:.6},{}",
                    x.on_time_tasks,
                    x.cumulative_weighted_tardiness,
                    x.pathological_short_splits,
                    x.daily_workload_cv,
                    x.longest_continuous_work
                );
            }
        }
    }
}

fn factorial_metrics(x: &ExecutionOutcome) -> [f64; 5] {
    [
        x.on_time_tasks as f64,
        x.cumulative_weighted_tardiness,
        x.pathological_short_splits as f64,
        x.daily_workload_cv,
        x.longest_continuous_work as f64,
    ]
}

fn factorial_contrast(means: &[[f64; 5]; 8], mask: usize) -> [f64; 5] {
    // Main effects are on minus off; interactions are differences of those differences.
    std::array::from_fn(|metric| {
        means
            .iter()
            .enumerate()
            .map(|(cell, values)| {
                if ((cell ^ mask) & mask).count_ones().is_multiple_of(2) {
                    values[metric]
                } else {
                    -values[metric]
                }
            })
            .sum::<f64>()
            / (8 >> mask.count_ones()) as f64
    })
}

#[test]
fn factorial_effects_distinguish_main_effects_from_interactions() {
    let means = std::array::from_fn(|cell| {
        let (reserve, bias) = ((cell & 1) as f64, ((cell >> 2) & 1) as f64);
        [10.0 + 2.0 * reserve + 4.0 * reserve * bias; 5]
    });
    assert_eq!(factorial_contrast(&means, 1), [4.0; 5]);
    assert_eq!(factorial_contrast(&means, 2), [0.0; 5]);
    assert_eq!(factorial_contrast(&means, 5), [4.0; 5]);
    assert_eq!(factorial_contrast(&[[0.0; 5]; 8], 5), [0.0; 5]);
}

#[test]
fn execution_audit_keeps_the_original_task_cohort_and_matches_lost_capacity() {
    let config = ExecutionSimConfig {
        days: 1,
        interruption_prob: 1.0,
        missed_session_prob: 1.0,
        ..ExecutionSimConfig::default()
    };
    let study = study_execution(101, 0.65, &config);
    assert_eq!(study.no_session_skips.missed_session_minutes, 0);
    assert_eq!(
        study.baseline.deadlined_tasks,
        study.no_duration_error.deadlined_tasks
    );
    assert_eq!(
        study.baseline.deadlined_tasks,
        study.no_interruptions_or_arrivals.deadlined_tasks + 1
    );
    assert!(
        study.matched_capacity_hindsight.unavoidable_misses
            >= study.full_hindsight.unavoidable_misses
    );
    let empty = study_execution(101, 0.0, &ExecutionSimConfig { days: 0, ..config });
    assert_eq!(empty.baseline.on_time_tasks, 0);
    assert_eq!(empty.matched_capacity_hindsight.deadlined_tasks, 0);
}

#[test]
fn empty_execution_has_no_fabricated_completion_or_slack() {
    let config = ExecutionSimConfig {
        days: 0,
        ..ExecutionSimConfig::default()
    };
    let result = simulate_long_running(101, 0.50, &config);
    assert_eq!(result.right_shift, result.adaptive);
    assert_eq!(result.buffered, result.periodic);
    assert_eq!(result.clairvoyant.on_time_upper_bound(), 0.0);
    assert_eq!(
        result.clairvoyant.hindsight.as_ref(),
        Some(&result.adaptive)
    );
    let outcome = result.adaptive;
    assert!(outcome.history_preserved);
    assert_eq!(outcome.completed_tasks, 0);
    assert_eq!(outcome.unfinished_tasks, 0);
    assert_eq!(outcome.average_deadline_slack, None);
    assert_eq!(outcome.cumulative_weighted_tardiness, 0.0);
}

#[test]
fn clairvoyant_capacity_bound_proves_misses_on_overloaded_realizations() {
    let config = ExecutionSimConfig {
        days: 1,
        estimation_bias: 0.75,
        overrun_prob: 0.0,
        interruption_prob: 1.0,
        missed_session_prob: 0.0,
        deadline_shift_prob: 0.0,
        ..ExecutionSimConfig::default()
    };
    let bound = solve_clairvoyant(101, 0.95, &config);
    assert!(bound.unavoidable_misses > 0, "{bound:?}");
    assert!(bound.on_time_upper_bound() < 1.0);
}

#[test]
fn bias_learning_ignores_invalid_samples_and_scales_nominal_estimates() {
    let mut bias = BiasTracker::default();
    bias.observe(0, 130);
    bias.observe(100, 0);
    assert_eq!(bias.factor(), 1.0);
    bias.observe(100, 125);
    assert!((bias.factor() - 1.0125).abs() < 1e-12);
    for _ in 0..200 {
        bias.observe(100, 125);
    }
    assert_eq!(
        bias.adjust(DurationDist::Deterministic(100)),
        DurationDist::Deterministic(125)
    );
    for _ in 0..40 {
        bias.observe(1, 1_000);
    }
    assert!(bias.factor() > 1.49 && bias.factor() <= 1.5);
}

#[test]
fn calibrated_risk_leaves_slack_despite_an_energy_incentive_to_finish_at_the_deadline() {
    let mut problem = generate_unseen_workload(101, 1, 0.42);
    problem.tasks.truncate(1);
    problem.dependencies.clear();
    problem.study_plans.clear();
    let t = &mut problem.tasks[0];
    t.release = 0;
    t.duration = DurationDist::Pert {
        optimistic: 25,
        likely: 40,
        pessimistic: 55,
    };
    t.cognitive_load = 1.0;
    t.deadline.as_mut().unwrap().time = 75;
    problem.calendar = Calendar::new(
        vec![TimeWindow { start: 0, end: 75 }],
        vec![
            ordo::model::EnergySlot {
                start: 0,
                end: 35,
                focus: 0.0,
            },
            ordo::model::EnergySlot {
                start: 35,
                end: 75,
                focus: 1.0,
            },
        ],
    );
    problem.horizon_end = 75;
    let mut config = SolverConfig::for_problem(&problem);
    let with_risk = solve(&problem, &config).unwrap();
    config.weights.risk_cvar = 0.0;
    let without_risk = solve(&problem, &config).unwrap();
    assert_eq!(without_risk.schedule.tasks[0].end(), Some(75));
    assert!(with_risk.schedule.tasks[0].end().unwrap() < 75);
}

#[test]
fn inspection_counts_real_gaps_boundaries_and_daily_load() {
    let mut problem = multi_project_workweek();
    problem.tasks.truncate(3);
    problem.horizon_end = 2 * 1440;
    problem.calendar = Calendar::new(
        vec![
            TimeWindow { start: 0, end: 200 },
            TimeWindow {
                start: 1440,
                end: 1640,
            },
        ],
        vec![],
    );
    for task in &mut problem.tasks {
        task.cognitive_load = 0.9;
        task.deadline.as_mut().unwrap().time = 200;
    }
    let schedule = Schedule {
        tasks: problem
            .tasks
            .iter()
            .zip([(0, 80), (85, 130), (140, 180)])
            .map(|(t, (start, end))| ScheduledTask {
                task_id: t.id,
                chunks: vec![ScheduledChunk { start, end }],
            })
            .collect(),
    };
    let report = inspect(&problem, &schedule);
    let s = report.structure;
    assert_eq!(s.chunk_minutes, [40, 45, 80, 80]);
    assert_eq!(s.long_deep_streaks, 1);
    assert_eq!(s.longest_deep_streak, 125);
    assert_eq!(s.longest_work, 80);
    assert_eq!(s.breaks, 1);
    assert_eq!(s.mean_break, 10.0);
    assert_eq!(s.switches, 1);
    assert_eq!(s.high_capacity_days, 1);
    assert_eq!(s.active_daily_cv, 1.0);
    assert_eq!(s.min_slack, Some(20));
    assert_eq!(report.days[0].breaks, 1);
    assert_eq!(report.days[1].breaks, 0);
    assert_eq!(
        report.days.iter().map(|d| d.minutes).collect::<Vec<_>>(),
        [165, 0]
    );
    let empty = inspect(&problem, &Schedule::default()).structure;
    assert_eq!(empty.chunk_minutes, [0; 4]);
    assert_eq!(empty.min_slack, None);
    assert_eq!(empty.daily_cv, 0.0);
}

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
fn realistic_schedules_keep_structural_quality_under_weight_changes() {
    for (name, problem, cv_limit, short_split_limit, continuous_limit) in [
        ("workweek", multi_project_workweek(), 0.50, 0, 120),
        ("university", university_study_plan(), 0.50, 0, 120),
        ("month", large_scale_month(), 0.20, 20, 150),
    ] {
        let config = SolverConfig {
            iterations: if problem.tasks.len() >= 200 { 8 } else { 24 },
            ..SolverConfig::for_problem(&problem)
        };
        for scale in [0.5, 1.0, 2.0] {
            let mut config = config.clone();
            config.weights.fatigue *= scale;
            config.weights.workload_balance *= scale;
            config.weights.context_switch *= scale;
            let result = solve(&problem, &config).unwrap();
            let audit = inspect(&problem, &result.schedule);
            let s = audit.structure;
            assert_eq!(result.schedule.tasks.len(), problem.tasks.len());
            assert_eq!(s.tardy, 0);
            assert_eq!(
                s.on_time,
                problem
                    .tasks
                    .iter()
                    .filter(|t| t.deadline.is_some())
                    .count()
            );
            assert_eq!(s.split_micro_chunks, 0);
            assert!(
                s.split_short_chunks <= short_split_limit,
                "short splits: {}",
                s.split_short_chunks
            );
            assert_eq!(s.excess_chunks, 0);
            assert_eq!(s.long_deep_streaks, 0);
            assert!(
                s.longest_work <= continuous_limit,
                "{name} at {scale}×: {} continuous minutes",
                s.longest_work
            );
            assert!(s.breaks > 0);
            assert_eq!(s.high_capacity_days, 0);
            assert!(
                s.active_daily_cv < cv_limit,
                "daily CV: {}",
                s.active_daily_cv
            );
        }
    }
}

#[test]
fn soft_deadline_pressure_exposes_real_recovery_tradeoff() {
    let mut problem = multi_project_workweek();
    problem.tasks.truncate(2);
    problem.dependencies.clear();
    problem.horizon_end = 240;
    problem.calendar = Calendar::new(vec![TimeWindow { start: 0, end: 240 }], vec![]);
    for t in &mut problem.tasks {
        t.release = 0;
        t.duration = DurationDist::Deterministic(80);
        t.cognitive_load = 1.0;
        t.deadline = Some(Deadline {
            time: 160,
            kind: DeadlineKind::Soft,
            tardiness_weight: 1.0,
        });
    }
    let mut config = SolverConfig {
        iterations: 0,
        enable_exact_refinement: false,
        ..SolverConfig::for_problem(&problem)
    };
    config.weights.weighted_tardiness = 0.0;
    let rested = solve(&problem, &config).unwrap();
    config.weights.weighted_tardiness = 1.0;
    let rushed = solve(&problem, &config).unwrap();
    let a = inspect(&problem, &rested.schedule).structure;
    let b = inspect(&problem, &rushed.schedule).structure;
    assert_eq!((a.tardy, b.tardy), (1, 0));
    assert!(a.breaks >= 1);
    assert_eq!(b.longest_work, 160);
    assert!(a.longest_deep_streak < b.longest_deep_streak);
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
