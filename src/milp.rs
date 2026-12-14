//! HiGHS scheduling with one contiguous placement per movable task.

use crate::model::{
    DeadlineKind, DepKind, Minute, Problem, Schedule, ScheduledChunk, ScheduledTask, SplitPolicy,
    TaskId, TimeWindow,
};
use crate::objective::{ObjectiveVector, ObjectiveWeights, evaluate};
use crate::propagate::{Conflict, propagate};
use crate::solver::conflict;
use crate::uncertainty::{deadline_weight, span};
use good_lp::{
    Constraint, Expression, ResolutionError, Solution, SolutionStatus, SolverModel, Variable,
    constraint, highs, variable, variables,
};
use std::collections::{HashMap, HashSet};
use std::time::Instant;

#[derive(Clone, Debug)]
pub struct MilpConfig {
    pub time_limit_secs: f64,
    pub weights: ObjectiveWeights,
    pub baseline: Option<Schedule>,
}

impl Default for MilpConfig {
    fn default() -> Self {
        Self {
            time_limit_secs: 5.0,
            weights: ObjectiveWeights::default(),
            baseline: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MilpStatus {
    Optimal,
    Feasible,
    Infeasible,
    TimeLimitNoSolution,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MilpResult {
    pub status: MilpStatus,
    pub schedule: Option<Schedule>,
    pub objective: Option<ObjectiveVector>,
    pub elapsed_ms: u128,
}

/// Optimize weighted tardiness, window-average energy, stability, and makespan.
///
/// Optimality applies to this deterministic linear objective, not to the full
/// reported objective vector. Movable preemptible tasks are supported only when
/// their chunk policy forces contiguous work. Locked placements in the baseline
/// can contain multiple chunks. Invalid inputs and solver errors return a conflict.
pub fn solve_milp(problem: &Problem, config: &MilpConfig) -> Result<MilpResult, Conflict> {
    solve_model(problem, config, None)
}

/// Keep every task outside `free_tasks` at its incumbent chunks, and optimize the rest.
pub fn solve_milp_window(
    problem: &Problem,
    incumbent: &Schedule,
    free_tasks: &[TaskId],
    config: &MilpConfig,
) -> Result<MilpResult, Conflict> {
    let free: HashSet<_> = free_tasks.iter().copied().collect();
    for &id in free_tasks {
        if !problem.tasks.iter().any(|task| task.id == id) {
            return Err(conflict("unknown task in MILP window", vec![id]));
        }
    }
    solve_model(problem, config, Some((incumbent, &free)))
}

struct Placement {
    start: Variable,
    lower: f64,
    upper: f64,
    duration: f64,
}

fn weight(value: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

fn solve_model(
    problem: &Problem,
    config: &MilpConfig,
    window: Option<(&Schedule, &HashSet<TaskId>)>,
) -> Result<MilpResult, Conflict> {
    if let Some(task) = problem.tasks.iter().find(|t| t.duration_bounds.is_some()) {
        return Err(conflict(
            "MILP does not optimize elastic durations",
            vec![task.id],
        ));
    }
    let clock = Instant::now();
    let result = |status, schedule: Option<Schedule>| MilpResult {
        status,
        objective: schedule
            .as_ref()
            .map(|s| evaluate(problem, s, config.baseline.as_ref())),
        schedule,
        elapsed_ms: clock.elapsed().as_millis(),
    };
    let infeasible = || Ok(result(MilpStatus::Infeasible, None));
    if !config.time_limit_secs.is_finite() || config.time_limit_secs < 0.0 {
        return Err(conflict("invalid MILP time limit", vec![]));
    }
    let horizon = span(problem.horizon_start, problem.horizon_end);
    if horizon < 0 {
        return infeasible();
    }
    if horizon > 1_000_000_000_000 {
        return Err(conflict(
            "planning horizon exceeds the MILP numerical range",
            vec![],
        ));
    }
    if problem.tasks.is_empty() && problem.dependencies.is_empty() {
        return Ok(result(MilpStatus::Optimal, Some(Schedule::default())));
    }
    let relative = |at| span(problem.horizon_start, at) as f64;
    let mut bounded = problem.clone();
    let mut pinned = Vec::with_capacity(problem.tasks.len());
    let mut occupied = Vec::new();
    for task in &mut bounded.tasks {
        let pin = if let Some((incumbent, free)) = window
            && (!free.contains(&task.id) || task.locked)
        {
            Some(incumbent.get(task.id).ok_or_else(|| {
                conflict("MILP incumbent is missing a pinned task", vec![task.id])
            })?)
        } else if task.locked {
            config.baseline.as_ref().and_then(|s| s.get(task.id))
        } else {
            None
        };
        if let Some(pin) = pin {
            let Some(start) = pin.start() else {
                return Err(conflict("MILP pinned task has no chunks", vec![task.id]));
            };
            let isolated = Problem {
                tasks: vec![task.clone()],
                horizon_start: problem.horizon_start,
                horizon_end: problem.horizon_end,
                calendar: problem.calendar.clone(),
                dependencies: vec![],
                study_plans: vec![],
                execution_profile: problem.execution_profile,
                holistic: None,
                initial_physiology: None,
                reserved_effort: Default::default(),
            };
            if !evaluate(
                &isolated,
                &Schedule {
                    tasks: vec![pin.clone()],
                },
                None,
            )
            .is_feasible()
            {
                return infeasible();
            }
            task.fixed_start = Some(start);
            occupied.extend(
                pin.chunks
                    .iter()
                    .filter(|c| c.start < c.end)
                    .map(|c| TimeWindow {
                        start: c.start,
                        end: c.end,
                    }),
            );
        } else if task.locked && task.fixed_start.is_none() {
            return Err(conflict(
                "locked task requires a fixed start or MILP baseline placement",
                vec![task.id],
            ));
        } else if let SplitPolicy::Preemptible {
            min_chunk,
            max_chunk,
            ..
        } = task.split
        {
            let duration = task.remaining_duration();
            if duration > 0 {
                if duration > max_chunk || i128::from(duration) >= 2 * i128::from(min_chunk) {
                    return Err(conflict(
                        "MILP cannot optimize a movable split task",
                        vec![task.id],
                    ));
                }
                if duration < min_chunk {
                    return infeasible();
                }
                task.split = SplitPolicy::NonPreemptible;
            }
        }
        pinned.push(pin);
    }
    occupied.sort_unstable_by_key(|w| (w.start, w.end));
    if occupied.windows(2).any(|p| p[0].end > p[1].start) {
        return infeasible();
    }
    let mut free_calendar = problem.calendar.clone();
    for block in occupied {
        free_calendar.block_window(block);
    }
    let Ok(propagation) = propagate(&bounded) else {
        return infeasible();
    };
    if config.time_limit_secs == 0.0 {
        return Ok(result(MilpStatus::TimeLimitNoSolution, None));
    }
    let mut vars = variables!();
    let mut objective = Expression::from(0.0);
    let mut rows: Vec<Constraint> = Vec::new();
    let mut placements = Vec::with_capacity(bounded.tasks.len());
    let mut work: i128 = bounded
        .tasks
        .iter()
        .map(|t| i128::from(t.remaining_duration()))
        .sum();
    let mut earliest_finish = problem.horizon_start;
    if work > 0 {
        for w in problem.calendar.availability() {
            let (start, end) = (
                w.start.max(problem.horizon_start),
                w.end.min(problem.horizon_end),
            );
            let length = span(start, end).max(0);
            if work <= length {
                earliest_finish = start + work as Minute;
                work = 0;
                break;
            }
            work -= length;
        }
        if work > 0 {
            return infeasible();
        }
    }
    let makespan = vars.add(
        variable()
            .min(relative(earliest_finish))
            .max(horizon as f64),
    );
    let windows = free_calendar.availability();
    let mut loads = vec![Expression::from(0.0); windows.len()];
    objective += weight(config.weights.makespan) * makespan;
    for ((task, bounds), pin) in bounded.tasks.iter().zip(propagation.bounds).zip(&pinned) {
        let duration = task.remaining_duration();
        let (lower, upper) = (relative(bounds.es), relative(bounds.ls));
        let start = vars.add(variable().min(lower).max(upper));
        let elapsed = pin.map_or(duration as f64, |p| {
            span(p.start().unwrap(), p.end().unwrap()) as f64
        });
        let finish = start + elapsed;
        rows.push(constraint!(makespan >= finish.clone()));
        if let Some(due) = task.deadline
            && due.kind == DeadlineKind::Soft
        {
            let coefficient = weight(config.weights.weighted_tardiness)
                * (deadline_weight(task) + weight(task.priority));
            if coefficient > 0.0 {
                let tardiness = vars.add(variable().min(0));
                let due = relative(due.time);
                // A deadline before the horizon contributes an irrelevant constant.
                rows.push(constraint!(tardiness >= finish.clone() - due.max(0.0)));
                objective += coefficient * tardiness;
            }
        }
        if let Some(base) = config
            .baseline
            .as_ref()
            .and_then(|s| s.get(task.id))
            .and_then(ScheduledTask::start)
        {
            let coefficient = weight(config.weights.stability) * weight(task.priority);
            if coefficient > 0.0 {
                let deviation = vars.add(variable().min(0));
                let base = relative(base).clamp(lower, upper);
                rows.push(constraint!(deviation >= start - base));
                rows.push(constraint!(deviation >= base - start));
                objective += coefficient * deviation;
            }
        }
        if pin.is_none() && duration > 0 {
            let slots: Vec<_> = windows
                .iter()
                .enumerate()
                .filter_map(|(k, w)| {
                    let earliest = w.start.max(bounds.es);
                    let latest = w.end.checked_sub(duration)?.min(bounds.ls);
                    (earliest <= latest).then_some((relative(earliest), relative(latest), k))
                })
                .collect();
            match slots.as_slice() {
                [] => return infeasible(),
                [(lo, hi, k)] => {
                    rows.push(constraint!(start >= *lo));
                    rows.push(constraint!(start <= *hi));
                    loads[*k] += duration as f64;
                }
                _ => {
                    let mut selection = Expression::from(0.0);
                    for (lo, hi, k) in slots {
                        let select = vars.add(variable().binary());
                        selection += select;
                        loads[k] += duration as f64 * select;
                        rows.push(constraint!(start >= lo - (lo - lower) * (1 - select)));
                        rows.push(constraint!(start <= hi + (upper - hi) * (1 - select)));
                        if problem.holistic.is_none() && weight(config.weights.energy_loss) > 0.0 {
                            let w = windows[k];
                            let focus = problem
                                .calendar
                                .availability()
                                .iter()
                                .find(|original| original.start <= w.start && w.end <= original.end)
                                .map_or(0.5, |original| {
                                    problem.calendar.average_focus(original.start, original.end)
                                });
                            objective += weight(config.weights.energy_loss)
                                * duration as f64
                                * weight(task.cognitive_load).min(1.0)
                                * (1.0 - focus)
                                * select;
                        }
                    }
                    rows.push(constraint!(selection == 1));
                }
            }
        }
        placements.push(Placement {
            start,
            lower,
            upper,
            duration: elapsed,
        });
    }
    for (load, w) in loads.into_iter().zip(windows) {
        let capacity = span(
            w.start.max(problem.horizon_start),
            w.end.min(problem.horizon_end),
        )
        .max(0);
        rows.push(constraint!(load <= capacity as f64));
    }
    for (i, a) in placements.iter().enumerate() {
        if pinned[i].is_some() || a.duration == 0.0 {
            continue;
        }
        for (j, b) in placements.iter().enumerate().skip(i + 1) {
            if pinned[j].is_some() || b.duration == 0.0 {
                continue;
            }
            let ab = a.upper + a.duration - b.lower;
            let ba = b.upper + b.duration - a.lower;
            if ab <= 0.0 || ba <= 0.0 {
                continue;
            }
            let before = vars.add(variable().binary());
            rows.push(constraint!(
                a.start + a.duration <= b.start + ab * (1 - before)
            ));
            rows.push(constraint!(b.start + b.duration <= a.start + ba * before));
        }
    }
    let ids: HashMap<_, _> = bounded
        .tasks
        .iter()
        .enumerate()
        .map(|(i, task)| (task.id, i))
        .collect();
    for dep in &bounded.dependencies {
        let a = &placements[ids[&dep.from]];
        let b = &placements[ids[&dep.to]];
        let lag = b.start - a.start
            + match dep.kind {
                DepKind::FinishToStart => -a.duration,
                DepKind::StartToStart => 0.0,
                DepKind::FinishToFinish => b.duration - a.duration,
            };
        rows.push(constraint!(lag.clone() >= dep.min_lag as f64));
        if let Some(max) = dep.max_lag {
            rows.push(constraint!(lag <= max as f64));
        }
    }
    let model = vars
        .minimise(objective)
        .using(highs)
        .set_option("mip_rel_gap", 0.0)
        .set_option("mip_abs_gap", 0.0)
        .with_all(rows);
    let remaining = config.time_limit_secs - clock.elapsed().as_secs_f64();
    if remaining <= 0.0 {
        return Ok(result(MilpStatus::TimeLimitNoSolution, None));
    }
    let solution = match model.set_time_limit(remaining).solve() {
        Ok(solution) => solution,
        Err(ResolutionError::Infeasible) => return infeasible(),
        Err(ResolutionError::Other("NoSolutionFound")) => {
            return Ok(result(MilpStatus::TimeLimitNoSolution, None));
        }
        Err(error) => return Err(conflict(&format!("HiGHS: {error}"), vec![])),
    };
    let tasks = bounded
        .tasks
        .iter()
        .zip(placements)
        .zip(pinned)
        .map(|((task, p), pin)| {
            if let Some(pin) = pin {
                return Ok(pin.clone());
            }
            // With the binary variables fixed, the time constraints are integer
            // difference bounds, so common nearest-minute rounding preserves them.
            let offset = solution.value(p.start).round();
            let start = (offset.is_finite() && (0.0..=horizon as f64).contains(&offset))
                .then(|| problem.horizon_start.checked_add(offset as Minute))
                .flatten();
            let Some((start, end)) =
                start.and_then(|s| s.checked_add(task.remaining_duration()).map(|e| (s, e)))
            else {
                return Err(conflict(
                    "HiGHS returned an invalid start or finish",
                    vec![task.id],
                ));
            };
            Ok(ScheduledTask {
                task_id: task.id,
                chunks: vec![ScheduledChunk { start, end }],
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let status = match solution.status() {
        SolutionStatus::Optimal => MilpStatus::Optimal,
        SolutionStatus::GapLimit | SolutionStatus::TimeLimit => MilpStatus::Feasible,
    };
    let result = result(status, Some(Schedule { tasks }));
    if result.objective.is_some_and(|obj| !obj.is_feasible()) {
        return Err(conflict(
            "HiGHS returned an invalid minute schedule",
            vec![],
        ));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        Calendar, ContextTag, Deadline, Dependency, DurationDist, EnergySlot, Task,
    };
    use crate::scenarios::{infeasible_cycle_and_overload, tight_zero_slack_bottleneck};

    fn task(id: usize, duration: Minute) -> Task {
        Task {
            id: TaskId(id),
            name: format!("Task {id}"),
            project: None,
            context: ContextTag(0),
            duration: DurationDist::Deterministic(duration),
            duration_bounds: None,
            progress_done: 0,
            priority: 1.0,
            release: 0,
            deadline: None,
            split: SplitPolicy::NonPreemptible,
            cognitive_load: 0.0,
            fixed_start: None,
            study_plan: None,
            locked: false,
            kind: Default::default(),
            protection: Default::default(),
        }
    }

    fn problem(tasks: Vec<Task>, windows: &[(Minute, Minute)]) -> Problem {
        Problem {
            horizon_start: 0,
            horizon_end: 30,
            tasks,
            dependencies: vec![],
            calendar: Calendar::new(
                windows
                    .iter()
                    .map(|&(start, end)| TimeWindow { start, end })
                    .collect(),
                vec![],
            ),
            study_plans: vec![],
            execution_profile: Default::default(),
            holistic: None,
            initial_physiology: None,
            reserved_effort: Default::default(),
        }
    }

    fn soft(time: Minute) -> Option<Deadline> {
        Some(Deadline {
            time,
            kind: DeadlineKind::Soft,
            tardiness_weight: 2.0,
        })
    }

    fn entry(id: usize, chunks: &[(Minute, Minute)]) -> ScheduledTask {
        ScheduledTask {
            task_id: TaskId(id),
            chunks: chunks
                .iter()
                .map(|&(start, end)| ScheduledChunk { start, end })
                .collect(),
        }
    }

    #[test]
    fn proves_zero_slack_bottleneck_optimal() {
        let result = solve_milp(&tight_zero_slack_bottleneck(), &MilpConfig::default()).unwrap();
        assert_eq!(result.status, MilpStatus::Optimal);
        let objective = result.objective.unwrap();
        assert_eq!(objective.hard_violations, 0.0);
        assert_eq!(objective.makespan, 28.0);
    }

    #[test]
    fn selects_calendar_windows_and_honors_generalized_lags() {
        let mut p = problem(
            vec![task(10, 3), task(20, 2), task(30, 3)],
            &[(0, 7), (10, 20)],
        );
        p.calendar = Calendar::new(
            p.calendar.availability().to_vec(),
            vec![
                EnergySlot {
                    start: 0,
                    end: 7,
                    focus: 0.1,
                },
                EnergySlot {
                    start: 10,
                    end: 20,
                    focus: 1.0,
                },
            ],
        );
        p.tasks[0].fixed_start = Some(0);
        p.tasks[1].deadline = soft(3);
        p.tasks[2].cognitive_load = 1.0;
        p.dependencies = vec![
            Dependency {
                from: TaskId(10),
                to: TaskId(20),
                kind: DepKind::StartToStart,
                min_lag: 3,
                max_lag: Some(4),
            },
            Dependency {
                from: TaskId(20),
                to: TaskId(30),
                kind: DepKind::FinishToFinish,
                min_lag: 0,
                max_lag: Some(10),
            },
        ];
        let config = MilpConfig {
            baseline: Some(Schedule {
                tasks: vec![entry(30, &[(12, 15)])],
            }),
            ..MilpConfig::default()
        };
        let outcome = solve_milp(&p, &config).unwrap();
        assert_eq!(outcome.status, MilpStatus::Optimal);
        let objective = outcome.objective.unwrap();
        assert!(objective.is_feasible());
        assert_eq!(objective.weighted_tardiness, 6.0);
        let schedule = outcome.schedule.unwrap();
        assert_eq!(schedule.get(TaskId(30)).unwrap().start(), Some(12));
    }

    #[test]
    fn fix_and_optimize_reorders_jobs_without_moving_pinned_chunks() {
        let mut p = problem(vec![task(1, 4), task(2, 4), task(3, 4)], &[(0, 12)]);
        p.tasks[1].deadline = soft(6);
        p.tasks[2].locked = true;
        p.tasks[2].split = SplitPolicy::Preemptible {
            min_chunk: 2,
            max_chunk: 2,
            split_penalty: 1.0,
        };
        let incumbent = Schedule {
            tasks: vec![
                entry(1, &[(2, 6)]),
                entry(2, &[(6, 10)]),
                entry(3, &[(0, 2), (10, 12)]),
            ],
        };
        let before = evaluate(&p, &incumbent, None);
        assert!(before.is_feasible());
        let outcome = solve_milp_window(
            &p,
            &incumbent,
            &[TaskId(1), TaskId(2)],
            &MilpConfig::default(),
        )
        .unwrap();
        assert_eq!(outcome.status, MilpStatus::Optimal);
        let result = outcome.schedule.unwrap();
        assert_eq!(result.get(TaskId(3)), incumbent.get(TaskId(3)));
        assert_eq!(result.get(TaskId(2)).unwrap().start(), Some(2));
        let objective = outcome.objective.unwrap();
        assert!(objective.is_feasible());
        assert!(objective.weighted_tardiness < before.weighted_tardiness);
    }

    #[test]
    fn distinguishes_empty_infeasible_timeout_and_invalid_input() {
        let config = MilpConfig::default();
        let empty = problem(vec![], &[]);
        assert_eq!(
            solve_milp(&empty, &config).unwrap().schedule,
            Some(Schedule::default())
        );
        for p in [
            infeasible_cycle_and_overload().0,
            infeasible_cycle_and_overload().1,
        ] {
            let result = solve_milp(&p, &config).unwrap();
            assert_eq!(result.status, MilpStatus::Infeasible);
            assert!(result.schedule.is_none());
        }
        let config = MilpConfig {
            time_limit_secs: 0.0,
            ..config
        };
        let p = problem(vec![task(1, 2)], &[(0, 10)]);
        assert_eq!(
            solve_milp(&p, &config).unwrap().status,
            MilpStatus::TimeLimitNoSolution
        );
        assert!(solve_milp_window(&p, &Schedule::default(), &[TaskId(99)], &config).is_err());
        assert!(solve_milp_window(&p, &Schedule::default(), &[], &config).is_err());
    }
}
