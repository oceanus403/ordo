use ordo::milp::{MilpConfig, solve_milp};
use ordo::model::{Problem, Schedule};
use ordo::objective::{ObjectiveVector, ObjectiveWeights, evaluate};
use ordo::propagate::Conflict;
use ordo::reschedule::ReschedulePolicy;
use ordo::scenarios::{
    BENCHMARK_SEED, FAT_TAIL_ROLLOUTS, adaptive_benchmark_policy, benchmark_config,
    high_uncertainty_fat_tail, infeasible_cycle_and_overload, large_scale_month,
    multi_project_workweek, replay_disruptions, rolling_horizon_disruptions,
    tight_zero_slack_bottleneck, uncertainty_config, university_study_plan,
};
use ordo::solver::{SolveResult, SolverConfig, solve, solve_edf, solve_msf, solve_wspt};
use ordo::uncertainty::{DurationSampling, evaluate_robustness_with_sampling};
use std::process::ExitCode;
use std::time::Instant;

fn score(objective: &ObjectiveVector, weights: &ObjectiveWeights) -> String {
    format!(
        "{:.6} / {:.1}",
        objective.scalarize(weights),
        objective.weighted_tardiness
    )
}

fn baseline(
    problem: &Problem,
    weights: &ObjectiveWeights,
    solve: fn(&Problem) -> Result<Schedule, Conflict>,
) -> String {
    let start = Instant::now();
    let result = solve(problem);
    let elapsed_ms = start.elapsed().as_secs_f64() * 1_000.0;
    let outcome = match result {
        Ok(schedule) => score(&evaluate(problem, &schedule, None), weights),
        Err(_) => "infeasible".into(),
    };
    format!("{outcome} ({elapsed_ms:.2} ms)")
}

fn schedule_row(
    name: &str,
    problem: &Problem,
    result: &SolveResult,
    weights: &ObjectiveWeights,
    notes: &str,
) {
    let edf = baseline(problem, weights, solve_edf);
    let wspt = baseline(problem, weights, solve_wspt);
    let msf = baseline(problem, weights, solve_msf);
    let ordo = score(&result.objective, weights);
    println!(
        "| {name} | {} | {edf} | {wspt} | {msf} | {ordo} | {} | {} | {notes} |",
        problem.tasks.len(),
        result.pareto_front.len(),
        result.stats.elapsed_ms
    );
}

fn run() -> Result<(), String> {
    println!(
        "| Scenario | Tasks | EDF scalar / WT | WSPT scalar / WT | MSF scalar / WT | Ordo scalar / WT | Pareto | Ordo ms | Evaluation |"
    );
    println!("|---|---:|---:|---:|---:|---:|---:|---:|---|");
    for (name, problem) in [
        ("Multi-project workweek", multi_project_workweek()),
        ("University study plan", university_study_plan()),
        ("Tight zero-slack bottleneck", tight_zero_slack_bottleneck()),
        ("Large-scale month", large_scale_month()),
    ] {
        let config = benchmark_config(problem.tasks.len());
        let result = solve(&problem, &config).map_err(|err| format!("{name}: {err:?}"))?;
        schedule_row(name, &problem, &result, &config.weights, "—");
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
            .map(|id| id.0.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        println!(
            "| {name} | {} | — | — | — | conflict | — | {} | {}: [{ids}] |",
            problem.tasks.len(),
            start.elapsed().as_millis(),
            conflict.message
        );
    }
    let risk = high_uncertainty_fat_tail();
    let aware = uncertainty_config(true);
    let deterministic = solve(&risk, &uncertainty_config(false))
        .map_err(|err| format!("Fat tail (risk off): {err:?}"))?;
    let result = solve(&risk, &aware).map_err(|err| format!("Fat tail (risk on): {err:?}"))?;
    let replay = |schedule| {
        evaluate_robustness_with_sampling(
            &risk,
            schedule,
            FAT_TAIL_ROLLOUTS,
            BENCHMARK_SEED,
            DurationSampling::LognormalStress,
        )
    };
    let (off, on) = (replay(&deterministic.schedule), replay(&result.schedule));
    schedule_row(
        "High uncertainty / fat tail",
        &risk,
        &result,
        &aware.weights,
        &format!(
            "{FAT_TAIL_ROLLOUTS} draws; on-time / CVaR-90: risk off {:.1}% / {:.1}; risk on {:.1}% / {:.1}",
            off.on_time_probability * 100.0,
            off.cvar_90_tardiness,
            on.on_time_probability * 100.0,
            on.cvar_90_tardiness,
        ),
    );
    let rolling = rolling_horizon_disruptions();
    let weights = ObjectiveWeights::default();
    let right = replay_disruptions(
        &rolling,
        ReschedulePolicy::RightShiftOnly,
        &weights,
        BENCHMARK_SEED,
    )
    .map_err(|err| format!("Rolling horizon (right shift): {err:?}"))?;
    let start = Instant::now();
    let adaptive = replay_disruptions(
        &rolling,
        adaptive_benchmark_policy(),
        &weights,
        BENCHMARK_SEED,
    )
    .map_err(|err| format!("Rolling horizon (adaptive): {err:?}"))?;
    println!(
        "| Rolling horizon disruptions | {} | — | — | — | — | — | {} | Cumulative WT / stability: right shift {:.1} / {:.1}; adaptive {:.1} / {:.1}; {}/{} feasible checkpoints, history {} |",
        rolling.problem.tasks.len(),
        start.elapsed().as_millis(),
        right.cumulative_tardiness,
        right.cumulative_stability,
        adaptive.cumulative_tardiness,
        adaptive.cumulative_stability,
        adaptive.feasible_checkpoints,
        rolling.checkpoints.len(),
        if adaptive.history_preserved {
            "preserved"
        } else {
            "changed"
        }
    );
    println!();
    println!(
        "WT = weighted tardiness. Timings cover only each solve or the adaptive replay, excluding Monte Carlo."
    );
    println!();
    println!("### HiGHS MILP comparison");
    println!();
    println!(
        "| Scenario | Tasks | Ordo scalar / WT | Ordo ms | HiGHS scalar / WT | HiGHS status | HiGHS ms |"
    );
    println!("|---|---:|---:|---:|---:|---|---:|");
    for (name, problem) in [
        ("University study plan", university_study_plan()),
        ("Tight zero-slack bottleneck", tight_zero_slack_bottleneck()),
    ] {
        let config = benchmark_config(problem.tasks.len());
        let ordo = solve(&problem, &config).map_err(|err| format!("{name}: {err:?}"))?;
        let milp = solve_milp(
            &problem,
            &MilpConfig {
                weights: config.weights,
                ..MilpConfig::default()
            },
        )
        .map_err(|err| format!("{name} (HiGHS): {err:?}"))?;
        let milp_score = milp
            .objective
            .map_or_else(|| "—".into(), |obj| score(&obj, &config.weights));
        println!(
            "| {name} | {} | {} | {} | {milp_score} | {:?} | {} |",
            problem.tasks.len(),
            score(&ordo.objective, &config.weights),
            ordo.stats.elapsed_ms,
            milp.status,
            milp.elapsed_ms
        );
    }
    println!();
    println!(
        "Both schedules are scored with the full Ordo objective. HiGHS optimality refers only to its deterministic linear model (5 s budget)."
    );
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ordo-bench: {error}");
            ExitCode::FAILURE
        }
    }
}
