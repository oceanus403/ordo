use crate::model::{
    Calendar, Deadline, DurationDist, Minute, Problem, Schedule, ScheduledChunk, ScheduledTask,
    SplitPolicy, Task, TaskId, TimeWindow,
};
use crate::objective::{ObjectiveVector, ObjectiveWeights};
use crate::propagate::Conflict;
use crate::solver::{SolveStats, SolverConfig, conflict, right_shift, solve_with_warm_start};
use crate::uncertainty::{ProactiveConfig, analytical_deadline_risk, span};
use statrs::distribution::{Beta, ContinuousCDF};

#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)] // Keep the public NewTask constructor by value.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum ScheduleEvent {
    ProgressUpdate {
        task_id: TaskId,
        progress_done: Minute,
    },
    DurationOverrun {
        task_id: TaskId,
        new_remaining: Minute,
    },
    NewTask(Task),
    CancelTask(TaskId),
    CalendarBlockAdded(TimeWindow),
    DeadlineChanged {
        task_id: TaskId,
        new_deadline: Option<Deadline>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ReschedulePolicy {
    RightShiftOnly,
    Adaptive {
        stability_weight: f64,
        iterations: usize,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct RescheduleResult {
    pub schedule: Schedule,
    /// Evaluated on remaining work plus the locked historical placements.
    pub objective: ObjectiveVector,
    pub stability_cost: f64,
    pub used_full_reopt: bool,
    pub stats: Option<SolveStats>,
}

/// Online estimate of the multiplicative duration bias. Supply each observed
/// task once, using its original, unadjusted estimate.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BiasTracker {
    ema: f64,
    observations: usize,
}

impl Default for BiasTracker {
    fn default() -> Self {
        Self {
            ema: 1.0,
            observations: 0,
        }
    }
}

impl BiasTracker {
    pub fn observe(&mut self, estimated: Minute, realized: Minute) {
        if estimated > 0 && realized > 0 {
            let observation = (realized as f64 / estimated as f64).clamp(0.85, 1.5);
            self.ema += 0.2 * (observation - self.ema);
            self.observations = self.observations.saturating_add(1);
        }
    }

    pub fn factor(self) -> f64 {
        let n = self.observations as f64;
        1.0 + n / (n + 3.0) * (self.ema - 1.0)
    }

    pub fn adjust(self, duration: DurationDist) -> DurationDist {
        self.adjust_by(duration, self.factor())
    }

    pub(crate) fn adjust_legacy(self, duration: DurationDist) -> DurationDist {
        self.adjust_by(duration, self.ema)
    }

    fn adjust_by(self, duration: DurationDist, factor: f64) -> DurationDist {
        let scale = |minutes: Minute| (minutes as f64 * factor).round() as Minute;
        match duration {
            DurationDist::Deterministic(minutes) => DurationDist::Deterministic(scale(minutes)),
            DurationDist::Pert {
                optimistic,
                likely,
                pessimistic,
            } => DurationDist::Pert {
                optimistic: scale(optimistic),
                likely: scale(likely),
                pessimistic: scale(pessimistic),
            },
        }
    }

    /// Recalibrate on a copy, without compounding estimates or rewriting
    /// reserved work. Right-shift-only does not use the learned bias.
    pub fn reschedule(
        self,
        problem: &Problem,
        baseline: &Schedule,
        now: Minute,
        policy: ReschedulePolicy,
        seed: u64,
    ) -> Result<RescheduleResult, Conflict> {
        let mut problem = problem.clone();
        if matches!(policy, ReschedulePolicy::Adaptive { .. }) {
            for task in &mut problem.tasks {
                if !problem.reserved_effort.contains_key(&task.id)
                    && task.progress_done == 0
                    && task.fixed_start.is_none()
                    && !task.locked
                    && baseline
                        .get(task.id)
                        .and_then(ScheduledTask::start)
                        .is_none_or(|at| at >= now)
                {
                    task.duration = self.adjust(task.duration);
                }
            }
        }
        let weights = ObjectiveWeights::calibrate(&problem);
        reschedule(&problem, baseline, now, policy, &weights, seed)
    }
}

/// Approximate the tail for a task observed to be unfinished after `done`
/// minutes. Keep the remaining support distinct from time already worked.
pub(crate) fn unfinished_duration(total: DurationDist, done: Minute) -> DurationDist {
    if let DurationDist::Pert {
        optimistic,
        likely,
        pessimistic,
    } = total
        && pessimistic > done
    {
        return DurationDist::Pert {
            optimistic: optimistic.saturating_sub(done).max(1),
            likely: likely.saturating_sub(done).max(1),
            pessimistic: pessimistic.saturating_sub(done),
        };
    }
    let nominal = total.expected_minutes();
    if nominal > done {
        return DurationDist::Deterministic(nominal.saturating_sub(done));
    }
    let extension = (nominal / 5).max(1);
    if total.variance() > 0.0 {
        DurationDist::Pert {
            optimistic: 1,
            likely: extension,
            pessimistic: extension.saturating_mul(2),
        }
    } else {
        DurationDist::Deterministic(extension)
    }
}

pub(crate) fn reserve_wall_minutes(effort: DurationDist, rate: f64) -> DurationDist {
    let wall = |minutes: Minute| (minutes as f64 / rate).ceil() as Minute;
    match effort {
        DurationDist::Deterministic(minutes) => DurationDist::Deterministic(wall(minutes)),
        DurationDist::Pert {
            optimistic,
            likely,
            pessimistic,
        } => DurationDist::Pert {
            optimistic: wall(optimistic),
            likely: wall(likely),
            pessimistic: wall(pessimistic),
        },
    }
}

/// Fit the remaining PERT mean to the beta tail conditioned on a rounded effort above `done`.
pub(crate) fn unfinished_pert_effort(total: DurationDist, done: Minute) -> DurationDist {
    let DurationDist::Pert {
        optimistic,
        likely,
        pessimistic,
    } = total
    else {
        return unfinished_duration(total, done);
    };
    if done < optimistic || done >= pessimistic || !(optimistic <= likely && likely <= pessimistic)
    {
        return unfinished_duration(total, done);
    }
    let width = span(optimistic, pessimistic) as f64;
    let done_in_support = span(optimistic, done) as f64;
    let cutoff = (done_in_support + 0.5) / width;
    let a = 1.0 + 4.0 * span(optimistic, likely) as f64 / width;
    let b = 6.0 - a;
    let tail = Beta::new(a, b).expect("ordered PERT support").sf(cutoff);
    if tail <= f64::EPSILON {
        return unfinished_duration(total, done);
    }
    let first_moment = a / (a + b)
        * Beta::new(a + 1.0, b)
            .expect("ordered PERT support")
            .sf(cutoff);
    let high = pessimistic.saturating_sub(done);
    let mean = (width * first_moment / tail - done_in_support).clamp(1.0, high as f64);
    let mode = ((6.0 * mean - 1.0 - high as f64) * 0.25).round() as Minute;
    DurationDist::Pert {
        optimistic: 1,
        likely: mode.clamp(1, high),
        pessimistic: high,
    }
}

fn historical(schedule: &Schedule, id: TaskId, now: Minute) -> Vec<ScheduledChunk> {
    let mut chunks: Vec<_> = schedule
        .get(id)
        .into_iter()
        .flat_map(|p| &p.chunks)
        .filter(|c| c.start < now && c.start <= c.end)
        .map(|c| ScheduledChunk {
            start: c.start,
            end: c.end.min(now),
        })
        .collect();
    chunks.sort_unstable_by_key(|c| (c.start, c.end));
    chunks
}

fn work(chunks: &[ScheduledChunk]) -> i128 {
    chunks.iter().map(|c| span(c.start, c.end)).sum()
}

fn freeze_progress(task: &mut Task, previous: &[ScheduledChunk], advance_checkpoint: bool) {
    if let Some(first) = previous.first() {
        if advance_checkpoint || !task.locked {
            let elapsed = work(previous).clamp(0, i128::from(Minute::MAX)) as Minute;
            let expected = task.duration_bounds.map_or_else(
                || task.duration.expected_minutes().max(0),
                |(_, max)| max.max(0),
            );
            task.progress_done = task.progress_done.max(elapsed.min(expected));
        }
        task.locked = true;
        task.fixed_start = Some(first.start);
    }
}

/// Apply events in order. Calendar blocks apply prospectively during repair;
/// observed placements before `now` are retained even if a block covers them.
pub fn apply_events(
    problem: &mut Problem,
    baseline: &Schedule,
    now: Minute,
    events: &[ScheduleEvent],
) {
    for t in &mut problem.tasks {
        freeze_progress(t, &historical(baseline, t.id, now), true);
    }
    for event in events {
        match event {
            ScheduleEvent::ProgressUpdate {
                task_id,
                progress_done,
            } => {
                if let Some(t) = problem.tasks.iter_mut().find(|t| t.id == *task_id) {
                    t.progress_done = (*progress_done).max(0);
                    if t.remaining_bounds().1 == 0 {
                        t.locked = true;
                        t.fixed_start.get_or_insert(now);
                    }
                }
            }
            ScheduleEvent::DurationOverrun {
                task_id,
                new_remaining,
            } => {
                if let Some(t) = problem.tasks.iter_mut().find(|t| t.id == *task_id) {
                    t.duration = DurationDist::Deterministic(
                        t.progress_done
                            .max(0)
                            .saturating_add((*new_remaining).max(0)),
                    );
                    t.duration_bounds = None;
                }
            }
            ScheduleEvent::NewTask(t) => problem.tasks.push(t.clone()),
            ScheduleEvent::CancelTask(id) => {
                let previous = historical(baseline, *id, now);
                if previous.is_empty() {
                    problem.tasks.retain(|t| t.id != *id);
                } else if let Some(t) = problem.tasks.iter_mut().find(|t| t.id == *id) {
                    t.duration = DurationDist::Deterministic(t.progress_done.max(0));
                    t.duration_bounds = None;
                    t.deadline = None;
                    t.study_plan = None;
                }
                problem
                    .dependencies
                    .retain(|d| d.from != *id && d.to != *id);
            }
            ScheduleEvent::CalendarBlockAdded(window) => problem.calendar.block_window(*window),
            ScheduleEvent::DeadlineChanged {
                task_id,
                new_deadline,
            } => {
                if let Some(t) = problem.tasks.iter_mut().find(|t| t.id == *task_id) {
                    t.deadline = *new_deadline;
                }
            }
        }
    }
}

struct Frozen {
    index: usize,
    chunks: Vec<ScheduledChunk>,
    remaining: Minute,
}

fn prepare(
    problem: &Problem,
    baseline: &Schedule,
    now: Minute,
) -> Result<(Problem, Schedule), Conflict> {
    let mut problem = problem.clone();
    let mut baseline = baseline.clone();
    let mut frozen = Vec::new();
    let mut free = problem.calendar.clone();
    if problem.horizon_start < now {
        free.block_window(TimeWindow {
            start: problem.horizon_start,
            end: now,
        });
    }
    for (i, t) in problem.tasks.iter_mut().enumerate() {
        let chunks = historical(&baseline, t.id, now);
        if chunks.is_empty() {
            if t.remaining_duration() == 0 && t.locked {
                let at = *t.fixed_start.get_or_insert(now.max(t.release));
                replace(
                    &mut baseline,
                    t.id,
                    vec![ScheduledChunk { start: at, end: at }],
                );
            } else {
                t.release = t.release.max(now);
                if t.fixed_start.is_some() || t.locked {
                    if let Some(start) = t.fixed_start.filter(|_| {
                        !t.locked
                            && t.duration_bounds.is_none()
                            && t.split == SplitPolicy::NonPreemptible
                    }) {
                        let end = start.checked_add(t.remaining_duration()).ok_or_else(|| {
                            conflict("fixed task finish overflows minute range", vec![t.id])
                        })?;
                        free.block_window(TimeWindow { start, end });
                    } else if let Some(p) = baseline.get(t.id) {
                        for chunk in &p.chunks {
                            free.block_window(TimeWindow {
                                start: chunk.start,
                                end: chunk.end,
                            });
                        }
                    } else if let Some(start) = t
                        .fixed_start
                        .filter(|_| t.split == SplitPolicy::NonPreemptible)
                    {
                        let end = start.checked_add(t.remaining_duration()).ok_or_else(|| {
                            conflict("fixed task finish overflows minute range", vec![t.id])
                        })?;
                        free.block_window(TimeWindow { start, end });
                    }
                }
            }
        } else {
            let retained = t
                .duration_bounds
                .and_then(|_| baseline.get(t.id))
                .map(|p| p.total_duration());
            freeze_progress(t, &chunks, false);
            let (min, max) = t.remaining_bounds();
            frozen.push(Frozen {
                index: i,
                chunks,
                remaining: retained.map_or_else(
                    || t.remaining_duration(),
                    |total| total.saturating_sub(t.progress_done).clamp(min, max),
                ),
            });
        }
    }

    // Reserve running non-preemptible work before planning any split continuation.
    frozen.sort_by_key(|f| {
        (
            problem.tasks[f.index].split != SplitPolicy::NonPreemptible,
            problem.tasks[f.index].fixed_start,
        )
    });
    let mut historical_windows = problem.calendar.availability().to_vec();
    for Frozen {
        index,
        mut chunks,
        remaining,
    } in frozen
    {
        let task = &mut problem.tasks[index];
        if task.split == SplitPolicy::NonPreemptible && remaining > 0 {
            let remaining = if task.duration_bounds.is_some() {
                let contiguous = free
                    .availability()
                    .iter()
                    .find(|w| w.start <= now && now < w.end)
                    .map_or(0, |w| w.end.saturating_sub(now));
                remaining.min(contiguous).max(task.remaining_bounds().0)
            } else {
                remaining
            };
            let end = now.checked_add(remaining).ok_or_else(|| {
                conflict("running task finish overflows minute range", vec![task.id])
            })?;
            if !free.is_available(now, end) {
                return Err(conflict(
                    "running non-preemptible task conflicts with future availability",
                    vec![task.id],
                ));
            }
            chunks[0].end = end;
        } else if let SplitPolicy::Preemptible {
            min_chunk,
            max_chunk,
            ..
        } = task.split
        {
            if min_chunk <= 0 || max_chunk < min_chunk {
                return Err(conflict(
                    "invalid split bounds for locked work",
                    vec![task.id],
                ));
            }
            complete_split(
                &mut chunks,
                &free,
                baseline.get(task.id),
                now,
                remaining,
                min_chunk,
                max_chunk,
            )
            .ok_or_else(|| {
                conflict("locked split task has no valid continuation", vec![task.id])
            })?;
            if let SplitPolicy::Preemptible { min_chunk, .. } = &mut task.split {
                for c in &chunks {
                    if c.start < now {
                        *min_chunk = (*min_chunk).min(c.end.saturating_sub(c.start).max(1));
                    }
                }
            }
        }
        for c in &chunks {
            if c.start < now {
                historical_windows.push(TimeWindow {
                    start: c.start,
                    end: c.end.min(now),
                });
            }
            free.block_window(TimeWindow {
                start: c.start.max(now),
                end: c.end,
            });
        }
        let duration = Minute::try_from(work(&chunks))
            .map_err(|_| conflict("locked duration overflows minute range", vec![task.id]))?;
        task.duration = DurationDist::Deterministic(duration);
        task.duration_bounds = None;
        task.progress_done = 0;
        replace(&mut baseline, task.id, chunks);
    }
    problem.calendar = Calendar::new(historical_windows, problem.calendar.energy_slots().to_vec());
    Ok((problem, baseline))
}

fn replace(baseline: &mut Schedule, task_id: TaskId, chunks: Vec<ScheduledChunk>) {
    let placed = ScheduledTask { task_id, chunks };
    if let Some(i) = baseline.tasks.iter().position(|p| p.task_id == task_id) {
        baseline.tasks[i] = placed;
    } else {
        baseline.tasks.push(placed);
    }
}

fn complete_split(
    past: &mut Vec<ScheduledChunk>,
    free: &Calendar,
    baseline: Option<&ScheduledTask>,
    now: Minute,
    remaining: Minute,
    min: Minute,
    max: Minute,
) -> Option<()> {
    let last = *past.last()?;
    let length = Minute::try_from(span(last.start, last.end)).ok()?;
    // Keep existing reservations if the remaining amount hasn't changed.
    if let Some(old) = baseline {
        let mut future: Vec<_> = old.chunks.iter().filter(|c| c.end > now).copied().collect();
        future.sort_unstable_by_key(|c| c.start);
        let elapsed = if let Some(c) = future.first().filter(|c| c.start < now) {
            span(c.start, now)
        } else {
            0
        };
        if work(&future) - elapsed == i128::from(remaining)
            && future
                .iter()
                .all(|c| free.is_available(c.start.max(now), c.end))
        {
            if elapsed > 0 {
                past.pop();
            }
            past.extend(future);
            return Some(());
        }
    }
    let min_continuation = if last.end == now && remaining > 0 {
        min.saturating_sub(length).max(0)
    } else {
        0
    };
    let limit = if last.end != now || remaining == 0 {
        0
    } else {
        free.availability()
            .iter()
            .find(|w| w.start <= now && now < w.end)
            .map_or(0, |w| {
                w.end
                    .saturating_sub(now)
                    .min(max.saturating_sub(length))
                    .min(remaining)
            })
    };
    if min_continuation > limit {
        return None;
    }
    let preferred = baseline
        .and_then(|p| p.chunks.iter().find(|c| c.start == last.start))
        .map_or(min_continuation, |c| c.end.saturating_sub(now))
        .clamp(min_continuation, limit);
    for extension in std::iter::once(preferred).chain(min_continuation..=limit) {
        let Some(continuation) = free.earliest_preemptible_finish(
            now.checked_add(extension)?,
            remaining - extension,
            min,
            max,
        ) else {
            continue;
        };
        if extension > 0 {
            past.last_mut()?.end = now.checked_add(extension)?;
        }
        past.extend(continuation.into_iter().map(|w| ScheduledChunk {
            start: w.start,
            end: w.end,
        }));
        return Some(());
    }
    None
}

pub(crate) fn relaxed_stability(
    stability: f64,
    weights: &ObjectiveWeights,
    projection: &ObjectiveVector,
) -> f64 {
    let pressure = weights.weighted_tardiness.max(0.0) * projection.weighted_tardiness
        + weights.risk_cvar.max(0.0) * projection.risk_cvar;
    stability / (1.0 + pressure)
}

pub(crate) fn deadline_stress_stability(
    problem: &Problem,
    stability: f64,
    weights: &ObjectiveWeights,
    projection: &Schedule,
    objective: &ObjectiveVector,
) -> f64 {
    let mut deadlines = 0;
    let mut threatened = 0;
    for task in &problem.tasks {
        if let Some(due) = task.deadline {
            deadlines += 1;
            threatened += usize::from(
                projection
                    .get(task.id)
                    .and_then(ScheduledTask::end)
                    .is_none_or(|end| end > due.time),
            );
        }
    }
    if threatened == 0 {
        return stability;
    }
    let pressure = weights.weighted_tardiness.max(0.0) * objective.weighted_tardiness
        + threatened as f64 / deadlines as f64;
    stability / (1.0 + pressure)
}

pub fn reschedule(
    problem: &Problem,
    baseline: &Schedule,
    now: Minute,
    policy: ReschedulePolicy,
    weights: &ObjectiveWeights,
    seed: u64,
) -> Result<RescheduleResult, Conflict> {
    let (working, reservations) = prepare(problem, baseline, now)?;
    let repaired = right_shift(&working, &reservations, weights)?;
    let feasible = repaired.1.is_feasible();
    let unchanged_tardiness = working.tasks.iter().all(|t| {
        let Some(due) = t.deadline else {
            return true;
        };
        let late = |schedule: &Schedule| {
            schedule
                .get(t.id)
                .and_then(ScheduledTask::end)
                .map_or(0, |end| span(due.time, end).max(0))
        };
        late(&repaired.0) <= late(baseline)
    });
    let result = |(schedule, objective): (Schedule, ObjectiveVector), used_full_reopt, stats| {
        RescheduleResult {
            schedule,
            stability_cost: objective.stability_cost,
            objective,
            used_full_reopt,
            stats,
        }
    };
    let ReschedulePolicy::Adaptive {
        stability_weight,
        iterations,
    } = policy
    else {
        return if feasible {
            Ok(result(repaired, false, None))
        } else {
            Err(repair_conflict(&working, &repaired.0))
        };
    };
    let risk = ProactiveConfig::default();
    let substantial_risk = weights.risk_cvar > 0.0
        && analytical_deadline_risk(&working, &repaired.0, &risk)
            .iter()
            .any(|r| r.miss_probability > 1.0 - risk.confidence_level);
    if feasible && unchanged_tardiness && repaired.1.weighted_tardiness == 0.0 && !substantial_risk
    {
        return Ok(result(repaired, false, None));
    }
    let config = SolverConfig {
        weights: ObjectiveWeights {
            stability: deadline_stress_stability(
                &working,
                stability_weight,
                &ObjectiveWeights::calibrate(&working),
                &repaired.0,
                &repaired.1,
            ),
            ..*weights
        },
        iterations,
        seed,
        baseline: Some(reservations),
        ..SolverConfig::default()
    };
    match solve_with_warm_start(&working, &config, Some(&repaired.0)) {
        Ok(best) => {
            let output = if best.objective.scalarize(&config.weights)
                < repaired.1.scalarize(&config.weights)
            {
                (best.schedule, best.objective)
            } else {
                repaired
            };
            Ok(result(output, true, Some(best.stats)))
        }
        Err(_) if feasible => Ok(result(repaired, true, None)),
        Err(err) => Err(err),
    }
}

fn repair_conflict(problem: &Problem, schedule: &Schedule) -> Conflict {
    let mut tasks: Vec<_> = problem
        .tasks
        .iter()
        .filter(|t| schedule.get(t.id).is_none())
        .map(|t| t.id)
        .collect();
    if tasks.is_empty() {
        tasks.extend(problem.tasks.iter().map(|t| t.id));
    }
    conflict(
        "right-shift repair could not construct a feasible schedule",
        tasks,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_elastic_activity_keeps_its_reservation_or_shortens_to_fit() {
        let mut elastic = task(0, 10);
        elastic.duration_bounds = Some((15, 30));
        let p = problem(vec![elastic]);
        let baseline = schedule(&[(0, 0, 25)]);
        let (prepared, retained) = prepare(&p, &baseline, 17).unwrap();
        assert_eq!(position(&retained, 0), (0, 25));
        assert_eq!(prepared.tasks[0].remaining_duration(), 25);
        let mut clipped = p;
        clipped
            .calendar
            .block_window(TimeWindow { start: 20, end: 40 });
        let (prepared, retained) = prepare(&clipped, &baseline, 17).unwrap();
        assert_eq!(position(&retained, 0), (0, 20));
        assert_eq!(prepared.tasks[0].remaining_duration(), 20);
        clipped
            .calendar
            .block_window(TimeWindow { start: 13, end: 20 });
        assert!(prepare(&clipped, &baseline, 12).is_err());
    }
    use crate::model::{ContextTag, DeadlineKind, DepKind, Dependency};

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

    fn problem(tasks: Vec<Task>) -> Problem {
        Problem {
            tasks,
            horizon_start: 0,
            horizon_end: 40,
            dependencies: vec![],
            study_plans: vec![],
            execution_profile: Default::default(),
            holistic: None,
            initial_physiology: None,
            reserved_effort: Default::default(),
            calendar: Calendar::new(vec![TimeWindow { start: 0, end: 40 }], vec![]),
        }
    }

    fn schedule(entries: &[(usize, Minute, Minute)]) -> Schedule {
        Schedule {
            tasks: entries
                .iter()
                .map(|&(id, start, end)| ScheduledTask {
                    task_id: TaskId(id),
                    chunks: vec![ScheduledChunk { start, end }],
                })
                .collect(),
        }
    }

    fn position(schedule: &Schedule, id: usize) -> (Minute, Minute) {
        let p = schedule.get(TaskId(id)).unwrap();
        (p.start().unwrap(), p.end().unwrap())
    }

    #[test]
    fn overrun_block_and_urgent_arrival_repair_without_moving_locked_history() {
        let mut p = problem(vec![task(1, 5), task(2, 5), task(3, 5), task(4, 5)]);
        p.dependencies.push(Dependency {
            from: TaskId(2),
            to: TaskId(3),
            kind: DepKind::FinishToStart,
            min_lag: 0,
            max_lag: None,
        });
        let baseline = schedule(&[(1, 0, 5), (2, 5, 10), (3, 10, 15), (4, 35, 40)]);
        let mut urgent = task(10, 1);
        urgent.deadline = Some(Deadline {
            time: 16,
            kind: DeadlineKind::Hard,
            tardiness_weight: 1.0,
        });
        apply_events(
            &mut p,
            &baseline,
            8,
            &[
                ScheduleEvent::ProgressUpdate {
                    task_id: TaskId(2),
                    progress_done: 3,
                },
                ScheduleEvent::DurationOverrun {
                    task_id: TaskId(2),
                    new_remaining: 7,
                },
                ScheduleEvent::CalendarBlockAdded(TimeWindow { start: 2, end: 4 }),
                ScheduleEvent::CalendarBlockAdded(TimeWindow { start: 16, end: 22 }),
                ScheduleEvent::NewTask(urgent),
            ],
        );
        assert!(p.tasks[0].locked && p.tasks[1].locked);
        assert_eq!(p.tasks[0].remaining_duration(), 0);
        assert_eq!(p.tasks[1].remaining_duration(), 7);
        assert_eq!(p.tasks[1].fixed_start, Some(5));
        let r = reschedule(
            &p,
            &baseline,
            8,
            ReschedulePolicy::Adaptive {
                stability_weight: 4.0,
                iterations: 50,
            },
            &ObjectiveWeights::default(),
            9,
        )
        .unwrap();
        assert!(r.objective.is_feasible());
        assert!(!r.used_full_reopt);
        assert!(r.stats.is_none());
        assert_eq!(position(&r.schedule, 1), (0, 5));
        assert_eq!(position(&r.schedule, 2), (5, 15));
        assert_eq!(position(&r.schedule, 10), (15, 16));
        assert_eq!(position(&r.schedule, 3), (22, 27));
        assert_eq!(position(&r.schedule, 4), (35, 40));
        assert_eq!(r.stability_cost, 12.0);
    }

    #[test]
    fn deadline_pressure_relaxes_stability_and_unfinished_work_keeps_uncertainty() {
        let weights = ObjectiveWeights::default();
        let mut projected = ObjectiveVector::default();
        assert_eq!(relaxed_stability(2.0, &weights, &projected), 2.0);
        projected.risk_cvar = 2.0;
        let stressed = relaxed_stability(2.0, &weights, &projected);
        assert!(stressed > 0.0 && stressed < 2.0);
        projected.weighted_tardiness = 20.0;
        assert!(relaxed_stability(2.0, &weights, &projected) < stressed);
        let total = DurationDist::Pert {
            optimistic: 60,
            likely: 90,
            pessimistic: 120,
        };
        let remaining = unfinished_duration(total, 40);
        assert_eq!(remaining.expected_minutes(), 50);
        assert_eq!(remaining.variance(), total.variance());
        let late = unfinished_duration(total, 121);
        assert!(late.expected_minutes() > 0 && late.variance() > 0.0);
        assert_eq!(
            unfinished_duration(DurationDist::Deterministic(10), 4),
            DurationDist::Deterministic(6)
        );
    }

    #[test]
    fn pert_continuation_updates_the_mean_inside_the_tail() {
        let total = DurationDist::Pert {
            optimistic: 60,
            likely: 90,
            pessimistic: 120,
        };
        assert_eq!(
            unfinished_pert_effort(total, 40),
            unfinished_duration(total, 40)
        );
        let remaining = unfinished_pert_effort(total, 90);
        assert_eq!(remaining.expected_minutes(), 10);
        assert!(remaining.expected_minutes() > unfinished_duration(total, 90).expected_minutes());
        assert_eq!(unfinished_pert_effort(total, 119).expected_minutes(), 1);
        assert_eq!(
            unfinished_pert_effort(total, 120),
            unfinished_duration(total, 120)
        );
    }

    #[test]
    fn adaptive_uses_stability_weight_to_trade_off_new_tardiness() {
        let mut p = problem(vec![task(1, 5), task(2, 5), task(3, 5)]);
        p.tasks[1].priority = 2.0;
        let base = schedule(&[(1, 0, 5), (2, 10, 15), (3, 15, 20)]);
        apply_events(
            &mut p,
            &base,
            5,
            &[
                ScheduleEvent::CalendarBlockAdded(TimeWindow { start: 5, end: 14 }),
                ScheduleEvent::DeadlineChanged {
                    task_id: TaskId(3),
                    new_deadline: Some(Deadline {
                        time: 19,
                        kind: DeadlineKind::Soft,
                        tardiness_weight: 5.0,
                    }),
                },
            ],
        );
        let weights = ObjectiveWeights::default();
        let right =
            reschedule(&p, &base, 5, ReschedulePolicy::RightShiftOnly, &weights, 7).unwrap();
        let low = reschedule(
            &p,
            &base,
            5,
            ReschedulePolicy::Adaptive {
                stability_weight: 0.1,
                iterations: 50,
            },
            &weights,
            7,
        )
        .unwrap();
        let high = reschedule(
            &p,
            &base,
            5,
            ReschedulePolicy::Adaptive {
                stability_weight: 100.0,
                iterations: 50,
            },
            &weights,
            7,
        )
        .unwrap();
        assert!(low.used_full_reopt && low.stats.is_some());
        assert_eq!(position(&low.schedule, 1), (0, 5));
        assert_eq!(position(&low.schedule, 3), (14, 19));
        assert!(low.objective.weighted_tardiness < right.objective.weighted_tardiness);
        assert!(low.stability_cost > right.stability_cost);
        assert_eq!(high.schedule, right.schedule);
    }

    #[test]
    fn split_history_is_preserved_and_unstarted_cancellation_removes_dependencies() {
        let mut study = task(2, 10);
        study.split = SplitPolicy::Preemptible {
            min_chunk: 4,
            max_chunk: 6,
            split_penalty: 1.0,
        };
        let mut p = problem(vec![study, task(3, 4)]);
        p.calendar = Calendar::new(
            vec![
                TimeWindow { start: 0, end: 6 },
                TimeWindow { start: 10, end: 14 },
                TimeWindow { start: 15, end: 23 },
            ],
            vec![],
        );
        p.dependencies.push(Dependency {
            from: TaskId(2),
            to: TaskId(3),
            kind: DepKind::FinishToStart,
            min_lag: 0,
            max_lag: None,
        });
        let mut base = schedule(&[(2, 0, 6), (3, 19, 23)]);
        base.tasks[0]
            .chunks
            .push(ScheduledChunk { start: 15, end: 19 });
        apply_events(
            &mut p,
            &base,
            3,
            &[
                ScheduleEvent::CalendarBlockAdded(TimeWindow { start: 15, end: 19 }),
                ScheduleEvent::CancelTask(TaskId(3)),
            ],
        );
        assert!(p.dependencies.is_empty() && p.tasks.len() == 1);
        let r = reschedule(
            &p,
            &base,
            3,
            ReschedulePolicy::RightShiftOnly,
            &ObjectiveWeights::default(),
            0,
        )
        .unwrap();
        assert_eq!(
            r.schedule.get(TaskId(2)).unwrap().chunks,
            [
                ScheduledChunk { start: 0, end: 6 },
                ScheduledChunk { start: 10, end: 14 },
            ]
        );
        assert!(r.schedule.get(TaskId(3)).is_none());
    }

    #[test]
    fn right_shift_honors_maximum_lag_when_a_successor_is_blocked() {
        let mut p = problem(vec![task(1, 2), task(2, 3)]);
        p.dependencies.push(Dependency {
            from: TaskId(1),
            to: TaskId(2),
            kind: DepKind::FinishToStart,
            min_lag: 0,
            max_lag: Some(1),
        });
        let base = schedule(&[(1, 10, 12), (2, 12, 15)]);
        apply_events(
            &mut p,
            &base,
            0,
            &[ScheduleEvent::CalendarBlockAdded(TimeWindow {
                start: 12,
                end: 18,
            })],
        );
        let r = reschedule(
            &p,
            &base,
            0,
            ReschedulePolicy::RightShiftOnly,
            &ObjectiveWeights::default(),
            0,
        )
        .unwrap();
        assert_eq!(position(&r.schedule, 1), (18, 20));
        assert_eq!(position(&r.schedule, 2), (20, 23));
    }

    #[test]
    fn reports_unavoidable_conflict_for_blackout_over_running_nonpreemptible_work() {
        let mut p = problem(vec![task(1, 10)]);
        let base = schedule(&[(1, 0, 10)]);
        apply_events(
            &mut p,
            &base,
            5,
            &[ScheduleEvent::CalendarBlockAdded(TimeWindow {
                start: 6,
                end: 9,
            })],
        );
        let err = reschedule(
            &p,
            &base,
            5,
            ReschedulePolicy::RightShiftOnly,
            &ObjectiveWeights::default(),
            0,
        )
        .unwrap_err();
        assert_eq!(err.involved_tasks, [TaskId(1)]);
        assert!(err.message.contains("running non-preemptible"));
        let p = problem(vec![]);
        let r = reschedule(
            &p,
            &Schedule::default(),
            5,
            ReschedulePolicy::RightShiftOnly,
            &ObjectiveWeights::default(),
            0,
        )
        .unwrap();
        assert!(r.schedule.tasks.is_empty());
    }
}
