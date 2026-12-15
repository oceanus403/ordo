//! HiGHS scheduling with one contiguous placement per movable task.

use crate::model::{
    DeadlineKind, DepKind, DurationDist, Minute, Problem, ProtectionTier, Schedule, ScheduledChunk,
    ScheduledTask, SplitPolicy, TaskId, TimeWindow,
};
use crate::objective::{ObjectiveVector, ObjectiveWeights, daily_capacity, each_day, evaluate};
use crate::propagate::{Conflict, propagate};
use crate::solver::conflict;
use crate::uncertainty::{deadline_weight, span};
use crate::workload::{consumes_work, exempt};
use good_lp::{
    Constraint, Expression, ProblemVariables, ResolutionError, Solution, SolutionStatus,
    SolverModel, Variable, constraint, highs, variable, variables,
};
use std::collections::{BTreeMap, HashMap, HashSet};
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
/// can contain multiple chunks. Daily quotas count movable work, including the
/// portions of tasks that span midnight. Errors return a conflict.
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
    finish: Expression,
    finish_upper: f64,
    positive_duration: bool,
    empty: Option<Variable>,
}

fn day_end(day: Minute) -> Minute {
    day.saturating_add(1).saturating_mul(1440)
}

struct Slot {
    window: usize,
    start: TimeWindow,
    finish: TimeWindow,
    days: Option<(Minute, Minute)>,
}

fn slots(
    windows: &[TimeWindow],
    start: TimeWindow,
    latest_finish: Minute,
    minimum: Minute,
    maximum: Minute,
    daily_work: bool,
) -> Vec<Slot> {
    let mut slots = Vec::new();
    for (window, w) in windows.iter().enumerate() {
        let left = w.start.max(start.start);
        let right = w.end.min(latest_finish);
        if span(left, right) < i128::from(minimum) {
            continue;
        }
        let mut pieces = Vec::new();
        if daily_work {
            each_day(left, right, |day, lo, hi| pieces.push((day, lo, hi)));
        } else {
            pieces.push((0, left, right));
        }
        for (i, &(first, lo, start_end)) in pieces.iter().enumerate() {
            let start_end = start_end.min(start.end);
            if lo > start_end {
                break;
            }
            for &(last, finish_start, hi) in &pieces[i..] {
                if span(start_end, finish_start) > i128::from(maximum) {
                    break;
                }
                if span(lo, hi) >= i128::from(minimum) {
                    slots.push(Slot {
                        window,
                        start: TimeWindow {
                            start: lo,
                            end: start_end,
                        },
                        finish: TimeWindow {
                            start: finish_start,
                            end: hi,
                        },
                        days: daily_work.then_some((first, last)),
                    });
                }
            }
        }
    }
    slots
}

fn selected_minutes(
    vars: &mut ProblemVariables,
    rows: &mut Vec<Constraint>,
    selected: Variable,
    minutes: Expression,
    lower: f64,
    upper: f64,
) -> Expression {
    let load = vars.add(variable().min(0).max(upper.max(0.0)));
    rows.push(constraint!(load <= upper.max(0.0) * selected));
    rows.push(constraint!(
        load <= minutes.clone() - lower.min(0.0) * (1 - selected)
    ));
    rows.push(constraint!(
        load >= minutes - upper.max(0.0) * (1 - selected)
    ));
    Expression::from(load)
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
        if !task.valid_duration_bounds() {
            return Err(conflict("invalid activity duration bounds", vec![task.id]));
        }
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
            task.duration = DurationDist::Deterministic(pin.total_duration());
            task.duration_bounds = None;
            task.progress_done = 0;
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
        } else if task.duration_bounds.is_some() && task.split != SplitPolicy::NonPreemptible {
            return Err(conflict(
                "MILP elastic durations require a movable non-preemptible task or a pinned placement",
                vec![task.id],
            ));
        } else if task.fixed_start.is_some() && task.duration_bounds.is_some() {
            task.duration = DurationDist::Deterministic(task.remaining_duration());
            task.duration_bounds = None;
            task.progress_done = 0;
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
        .map(|t| i128::from(t.remaining_bounds().0))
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
    let ratio = problem.execution_profile.hard_constraints.daily_ratio();
    let mut daily_loads = BTreeMap::<Minute, Expression>::new();
    objective += weight(config.weights.makespan) * makespan;
    for (((task, original), bounds), pin) in bounded
        .tasks
        .iter()
        .zip(&problem.tasks)
        .zip(propagation.bounds)
        .zip(&pinned)
    {
        let daily_work = ratio.is_some() && consumes_work(original) && !exempt(original);
        if daily_work && let Some(pin) = pin {
            for chunk in &pin.chunks {
                each_day(chunk.start, chunk.end, |day, start, end| {
                    *daily_loads.entry(day).or_default() += span(start, end) as f64;
                });
            }
        }
        let (mut minimum, maximum) = task.remaining_bounds();
        let maximum = maximum.min(horizon as Minute);
        if minimum > maximum {
            return infeasible();
        }
        let elastic = minimum != maximum;
        if problem.holistic.is_some() && task.protection == ProtectionTier::Essential {
            minimum = minimum.max(1);
            if minimum > maximum {
                return infeasible();
            }
        }
        let (lower, upper) = (relative(bounds.es.max(task.release)), relative(bounds.ls));
        let (finish_lower, finish_upper) = (relative(bounds.ef), relative(bounds.lf));
        if lower > upper {
            return infeasible();
        }
        let empty = (elastic && minimum == 0).then(|| vars.add(variable().binary()));
        let start_var = variable().min(lower).max(upper);
        let start = vars.add(if elastic || daily_work {
            start_var.integer()
        } else {
            start_var
        });
        let duration = if let Some(pin) = pin {
            Expression::from(span(pin.start().unwrap(), pin.end().unwrap()) as f64)
        } else if elastic {
            let length = vars.add(variable().min(minimum as f64).max(maximum as f64));
            // The LP duration stays continuous, but minute-grid endpoints keep
            // both the decoded duration and the MILP's optimality claim exact.
            let end = vars.add(variable().integer().min(finish_lower).max(finish_upper));
            rows.push(constraint!(end == start + length));
            Expression::from(length)
        } else {
            Expression::from(minimum as f64)
        };
        if let Some(empty) = empty {
            rows.push(constraint!(
                duration.clone() <= maximum as f64 * (1 - empty)
            ));
            rows.push(constraint!(duration.clone() >= 1 - empty));
        }
        let finish = start + duration.clone();
        rows.push(constraint!(finish.clone() >= finish_lower));
        rows.push(constraint!(finish.clone() <= finish_upper));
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
        if pin.is_none() && maximum > 0 {
            let alternatives = slots(
                windows,
                TimeWindow {
                    start: bounds.es.max(task.release),
                    end: bounds.ls,
                },
                bounds.lf,
                minimum.max(1),
                maximum,
                daily_work,
            );
            if alternatives.is_empty() && empty.is_none() {
                return infeasible();
            }
            let single = alternatives.len() == 1 && empty.is_none();
            let mut selection = empty.map_or_else(Expression::default, Expression::from);
            for slot in alternatives {
                let k = slot.window;
                let (lo, hi) = (relative(slot.start.start), relative(slot.start.end));
                let (from, through) = (relative(slot.finish.start), relative(slot.finish.end));
                let selected = (!single).then(|| vars.add(variable().binary()));
                let load = if let Some(select) = selected {
                    selection += select;
                    rows.push(constraint!(start >= lo - (lo - lower) * (1 - select)));
                    rows.push(constraint!(start <= hi + (upper - hi) * (1 - select)));
                    rows.push(constraint!(
                        finish.clone() >= from - (from - finish_lower).max(0.0) * (1 - select)
                    ));
                    rows.push(constraint!(
                        finish.clone() <= through + (finish_upper - through) * (1 - select)
                    ));
                    if elastic {
                        selected_minutes(
                            &mut vars,
                            &mut rows,
                            select,
                            duration.clone(),
                            minimum as f64,
                            maximum as f64,
                        )
                    } else {
                        minimum as f64 * select
                    }
                } else {
                    rows.push(constraint!(start >= lo));
                    rows.push(constraint!(start <= hi));
                    rows.push(constraint!(finish.clone() >= from));
                    rows.push(constraint!(finish.clone() <= through));
                    duration.clone()
                };
                loads[k] += load.clone();
                if let Some((first, last)) = slot.days {
                    if first == last {
                        *daily_loads.entry(first).or_default() += load.clone();
                    } else {
                        let first_end = relative(day_end(first));
                        let portions = [
                            (
                                first,
                                first_end - start,
                                first_end - upper,
                                first_end - lower,
                            ),
                            (
                                last,
                                finish.clone() - from,
                                finish_lower - from,
                                finish_upper - from,
                            ),
                        ];
                        for (day, minutes, low, high) in portions {
                            let minutes = if let Some(select) = selected {
                                selected_minutes(&mut vars, &mut rows, select, minutes, low, high)
                            } else {
                                minutes
                            };
                            *daily_loads.entry(day).or_default() += minutes;
                        }
                        for day in (first + 1)..last {
                            let length = span(day_end(day - 1), day_end(day)) as f64;
                            *daily_loads.entry(day).or_default() += length
                                * selected.map_or_else(|| Expression::from(1.0), Expression::from);
                        }
                    }
                }
                if !single && problem.holistic.is_none() && weight(config.weights.energy_loss) > 0.0
                {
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
                        * weight(task.cognitive_load).min(1.0)
                        * (1.0 - focus)
                        * load;
                }
            }
            if !single {
                rows.push(constraint!(selection == 1));
            }
        }
        placements.push(Placement {
            start,
            lower,
            finish,
            finish_upper: finish_upper.min(upper + maximum as f64),
            positive_duration: maximum > 0,
            empty,
        });
    }
    if let Some(ratio) = ratio {
        for (day, load) in daily_loads {
            let capacity = (daily_capacity(problem, day) * ratio).floor();
            rows.push(constraint!(load <= capacity));
        }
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
        if pinned[i].is_some() || !a.positive_duration {
            continue;
        }
        for (j, b) in placements.iter().enumerate().skip(i + 1) {
            if pinned[j].is_some() || !b.positive_duration {
                continue;
            }
            let ab = a.finish_upper - b.lower;
            let ba = b.finish_upper - a.lower;
            if ab <= 0.0 || ba <= 0.0 {
                continue;
            }
            let before = vars.add(variable().binary());
            let empty = a.empty.into_iter().chain(b.empty).sum::<Expression>();
            rows.push(constraint!(
                a.finish.clone() <= b.start + ab * (1 - before + empty.clone())
            ));
            rows.push(constraint!(
                b.finish.clone() <= a.start + ba * (before + empty)
            ));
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
        let lag = match dep.kind {
            DepKind::FinishToStart => b.start - a.finish.clone(),
            DepKind::StartToStart => b.start - a.start,
            DepKind::FinishToFinish => b.finish.clone() - a.finish.clone(),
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
            let time = |value: f64| {
                let offset = value.round();
                (0.0..=horizon as f64)
                    .contains(&offset)
                    .then(|| problem.horizon_start.checked_add(offset as Minute))
                    .flatten()
            };
            let Some((start, end)) =
                time(solution.value(p.start)).zip(time(solution.eval(&p.finish)))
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
        ActivityKind, Calendar, ContextTag, Deadline, Dependency, EnergySlot, Task,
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
    fn optimizes_elastic_duration_with_calendar_and_precedence() {
        let mut p = problem(vec![task(1, 120), task(2, 20)], &[(0, 96), (100, 200)]);
        p.horizon_end = 200;
        p.tasks[0].duration_bounds = Some((60, 120));
        p.tasks[0].deadline = soft(60);
        p.tasks[1].release = 100;
        p.dependencies.push(Dependency {
            from: TaskId(1),
            to: TaskId(2),
            kind: DepKind::FinishToStart,
            min_lag: 5,
            max_lag: Some(5),
        });

        let config = MilpConfig {
            baseline: Some(Schedule {
                tasks: vec![entry(1, &[(0, 95)])],
            }),
            ..MilpConfig::default()
        };
        let result = solve_milp(&p, &config).unwrap();
        assert_eq!(result.status, MilpStatus::Optimal);
        let objective = result.objective.unwrap();
        assert!(objective.is_feasible());
        assert_eq!(objective.weighted_tardiness, 105.0);
        assert_eq!(objective.makespan, 120.0);
        let schedule = result.schedule.unwrap();
        let elastic = schedule.get(TaskId(1)).unwrap();
        assert!((60..=120).contains(&elastic.total_duration()));
        assert_eq!(elastic, &entry(1, &[(0, 95)]));
    }

    #[test]
    fn allows_an_elastic_remainder_to_be_empty_without_calendar_time() {
        let mut p = problem(vec![task(1, 90)], &[]);
        p.tasks[0].duration_bounds = Some((60, 120));
        p.tasks[0].progress_done = 60;
        let result = solve_milp(&p, &MilpConfig::default()).unwrap();
        assert_eq!(result.status, MilpStatus::Optimal);
        assert_eq!(result.schedule.unwrap().tasks[0].total_duration(), 0);

        p.tasks[0].progress_done = 59;
        let result = solve_milp(&p, &MilpConfig::default()).unwrap();
        assert_eq!(result.status, MilpStatus::Infeasible);
        assert!(result.schedule.is_none());
    }

    #[test]
    fn daily_quota_spills_movable_work_but_excludes_rest_and_fixed_work() {
        let mut p = problem(
            vec![task(1, 60), task(2, 60), task(3, 40), task(4, 20)],
            &[(0, 120), (1440, 1560)],
        );
        p.horizon_end = 1560;
        p.tasks[0].deadline = soft(120);
        p.tasks[1].kind = ActivityKind::Routine;
        p.tasks[1].cognitive_load = 0.5;
        p.tasks[1].duration_bounds = Some((60, 90));
        p.tasks[2].fixed_start = Some(0);
        p.tasks[3].kind = ActivityKind::Recovery;
        p.tasks[3].deadline = soft(120);
        p.execution_profile.hard_constraints.max_daily_work_ratio = Some(0.5);

        let result = solve_milp(&p, &MilpConfig::default()).unwrap();
        assert_eq!(result.status, MilpStatus::Optimal);
        assert_eq!(result.objective.unwrap().hard_violations, 0.0);
        let schedule = result.schedule.unwrap();
        assert!(schedule.get(TaskId(1)).unwrap().end().unwrap() <= 120);
        assert!(schedule.get(TaskId(2)).unwrap().start().unwrap() >= 1440);
        assert_eq!(schedule.get(TaskId(2)).unwrap().total_duration(), 60);
        assert!(schedule.get(TaskId(4)).unwrap().end().unwrap() <= 120);

        p.execution_profile.hard_constraints.max_daily_work_ratio = Some(0.49);
        let result = solve_milp(&p, &MilpConfig::default()).unwrap();
        assert_eq!(result.status, MilpStatus::Infeasible);
        assert!(result.schedule.is_none());
    }

    #[test]
    fn daily_quota_counts_only_the_minutes_on_each_side_of_midnight() {
        let mut p = problem(vec![task(1, 60), task(2, 15)], &[(1410, 1530)]);
        p.horizon_end = 1530;
        p.tasks[1].release = 1440;
        p.execution_profile.hard_constraints.max_daily_work_ratio = Some(0.75);

        let result = solve_milp(&p, &MilpConfig::default()).unwrap();
        assert_eq!(result.status, MilpStatus::Optimal);
        assert_eq!(result.objective.unwrap().hard_violations, 0.0);
        let schedule = result.schedule.unwrap();
        assert_eq!(schedule.get(TaskId(1)), Some(&entry(1, &[(1418, 1478)])));

        let result =
            solve_milp_window(&p, &schedule, &[TaskId(2)], &MilpConfig::default()).unwrap();
        assert_eq!(result.status, MilpStatus::Optimal);
        assert_eq!(result.objective.unwrap().hard_violations, 0.0);
        assert_eq!(
            result.schedule.unwrap().get(TaskId(1)),
            schedule.get(TaskId(1))
        );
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
