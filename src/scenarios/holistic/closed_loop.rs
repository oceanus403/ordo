use super::{DAY, audit_holistic_schedule, blank, deadline, task};
use crate::engine::{EngineConfig, ExecutedInterval, OrdoEngine};
use crate::model::{
    ActivityKind, Calendar, DeadlineKind, DepKind, Dependency, DurationDist, HardHumanConstraints,
    HolisticProfile, Minute, Problem, ProjectId, Schedule, ScheduledTask, SplitPolicy, TaskId,
    TimeWindow,
};
use crate::uncertainty::{DurationSampling, deadline_weight, sample_duration};
use rand::{Rng, SeedableRng, rngs::SmallRng};

const DAYS: Minute = 14;
const END: Minute = DAYS * DAY;
const MIDDAY: Minute = 10 * 60 + 45;
const EVENING: Minute = 21 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClosedLoopMode {
    OpenLoopDeadlineFirst,
    ClosedLoopBalanced,
    ClosedLoopRecoveryFirst,
    Hindsight,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClosedLoopSummary {
    pub due_tasks: usize,
    pub on_time: usize,
    /// Incomplete work contributes delay accrued through the observation cutoff.
    pub weighted_tardiness: f64,
    pub completed_tasks: usize,
    pub mean_task_productivity: f64,
    pub max_sleep_debt_min: f64,
    pub final_sleep_debt_min: f64,
    pub max_circadian_shift_min: f64,
    pub mean_daily_discretionary_min: f64,
    pub essential_violations: usize,
    pub max_continuous_work_min: Minute,
    pub replans: usize,
    pub planning_failures: usize,
    pub admission_retries: usize,
    /// Misses not booked on time in the last plan before the deadline.
    pub placement_misses: usize,
    /// Misses despite an on-time booking in the last plan before the deadline.
    pub execution_misses: usize,
    pub dependency_violations: usize,
}

#[derive(Clone, Copy)]
enum Disruption {
    Night {
        day: Minute,
        interruption: TimeWindow,
    },
    Lunch {
        day: Minute,
        delay: Minute,
    },
}

impl Disruption {
    fn reveal_at(self) -> Minute {
        match self {
            Self::Night { day, .. } => (day - 1) * DAY + EVENING,
            Self::Lunch { day, .. } => day * DAY + MIDDAY,
        }
    }

    fn apply(self, world: &mut Problem) {
        match self {
            Self::Night { day, interruption } => {
                let sleep = world
                    .tasks
                    .iter_mut()
                    .filter(|t| t.kind == ActivityKind::Sleep)
                    .nth(day as usize)
                    .expect("materialized sleep for every day");
                sleep.release = day * DAY - 90;
                sleep.deadline = deadline(sleep.release + 480, DeadlineKind::Hard, 0.0);
                sleep.split = SplitPolicy::Preemptible {
                    min_chunk: 60,
                    max_chunk: 540,
                    split_penalty: 0.0,
                };
                world.calendar.block_window(interruption);
            }
            Self::Lunch { day, delay } => {
                let meal = world
                    .tasks
                    .iter_mut()
                    .filter(|t| t.name == "Lunch")
                    .nth(day as usize)
                    .expect("materialized lunch for every day");
                meal.release += delay;
                meal.deadline.as_mut().unwrap().time += delay;
            }
        }
    }
}

struct Workload {
    world: Problem,
    disruptions: Vec<Disruption>,
    urgent: Vec<bool>,
    effort: Vec<f64>,
}

impl Workload {
    fn new(seed: u64) -> Self {
        let profile = HolisticProfile::default();
        let mut world = blank(
            END,
            Calendar::full_24h_with_circadian(DAYS as usize, &profile, &[]),
        );
        world.holistic = Some(profile);
        world.execution_profile.hard_constraints = HardHumanConstraints::sustainable();
        let mut next_id = 0;
        world.tasks = profile.materialize_daily_needs(DAYS as usize, &mut next_id);
        for activity in &mut world.tasks {
            match activity.kind {
                ActivityKind::Sleep => {
                    activity.duration_bounds = Some((420, 540));
                    let wake_day = (activity.deadline.unwrap().time - 1).div_euclid(DAY);
                    activity.release = (wake_day * DAY - 120).max(0);
                }
                ActivityKind::Recovery => activity.duration_bounds = Some((15, 45)),
                ActivityKind::Discretionary => activity.duration_bounds = Some((45, 90)),
                _ => {}
            }
        }
        let mut rng = SmallRng::seed_from_u64(seed);
        let mut disruptions = Vec::new();
        let mut urgent = vec![false; world.tasks.len()];
        let mut effort = vec![0.0; world.tasks.len()];
        for day in 0..DAYS {
            let base = day * DAY;
            if [2, 5, 8, 11].contains(&day) || (day > 0 && rng.random_bool(0.12)) {
                let start = base + rng.random_range(60..151);
                disruptions.push(Disruption::Night {
                    day,
                    interruption: TimeWindow {
                        start,
                        end: start + 60,
                    },
                });
            }
            if rng.random_bool(0.40) {
                disruptions.push(Disruption::Lunch {
                    day,
                    delay: rng.random_range(75..136),
                });
            }
            let arrivals = rng.random_bool(0.48);
            for (job, (name, load, release, due, importance)) in [
                ("Write and review", 0.9, 8 * 60, 12 * 60 + 30, 2.0),
                ("Analysis", 0.85, 9 * 60, 15 * 60, 2.0),
                ("Coordination", 0.25, 9 * 60, 16 * 60, 1.0),
                ("Project delivery", 0.8, 10 * 60, 16 * 60 + 30, 2.0),
                ("Follow-up", 0.6, 12 * 60, 18 * 60, 1.0),
                ("Urgent response", 0.9, MIDDAY, 14 * 60, 3.0),
            ]
            .into_iter()
            .enumerate()
            {
                let surprise = job == 5;
                if surprise && !arrivals {
                    continue;
                }
                let likely = match job {
                    2 => rng.random_range(35..71),
                    5 => rng.random_range(75..116),
                    _ => rng.random_range(65..131),
                };
                let mut work = task(
                    world.tasks.len(),
                    format!("{name}, day {}", day + 1),
                    likely,
                );
                work.duration = DurationDist::Pert {
                    optimistic: likely * 4 / 5,
                    likely,
                    pessimistic: likely * 3 / 2,
                };
                work.release = base + release;
                work.deadline = deadline(base + due, DeadlineKind::Soft, importance);
                work.cognitive_load = load;
                work.split = SplitPolicy::Preemptible {
                    min_chunk: 15,
                    max_chunk: 90,
                    split_penalty: 2.0,
                };
                effort.push(
                    sample_duration(work.duration, &mut rng, DurationSampling::PertBeta) as f64,
                );
                urgent.push(surprise);
                world.tasks.push(work);
            }
        }
        Self {
            world,
            disruptions,
            urgent,
            effort,
        }
    }

    fn with_dependencies(mut self) -> Self {
        let mut previous_review = None;
        for day in 0..DAYS {
            let base = day * DAY;
            let ids: Vec<_> = self
                .world
                .tasks
                .iter()
                .filter(|task| {
                    task.kind == ActivityKind::Task && task.release.div_euclid(DAY) == day
                })
                .map(|task| task.id)
                .collect();
            let mut link = |from, to, min_lag| {
                self.world.dependencies.push(Dependency {
                    from,
                    to,
                    kind: DepKind::FinishToStart,
                    min_lag,
                    max_lag: None,
                })
            };
            link(ids[0], ids[3], 20);
            link(ids[1], ids[4], 15);
            if day % 4 == 1
                && let Some(from) = previous_review
            {
                link(from, ids[1], 35);
            }
            previous_review = Some(ids[4]);
            for (project, members) in [[ids[0], ids[3]], [ids[1], ids[4]]].into_iter().enumerate() {
                for id in members {
                    self.world.tasks[id.0].project = Some(ProjectId(project));
                }
            }
            if day % 3 != 0 {
                self.world.calendar.block_window(TimeWindow {
                    start: base + 9 * 60 + 30,
                    end: base + 10 * 60 + 15,
                });
            }
        }
        self
    }
}

struct Execution {
    engine: OrdoEngine,
    booked_on_time: Vec<bool>,
    productivity_sum: f64,
    work_minutes: Minute,
    report: ClosedLoopSummary,
}

impl Execution {
    fn new(world: Problem, mode: ClosedLoopMode) -> Self {
        let closed = mode != ClosedLoopMode::OpenLoopDeadlineFirst;
        let size = world.tasks.len();
        let config = EngineConfig {
            iterations: match mode {
                ClosedLoopMode::Hindsight => 48,
                ClosedLoopMode::OpenLoopDeadlineFirst => 12,
                _ => 24,
            },
            enable_bias_learning: closed && mode != ClosedLoopMode::Hindsight,
            enable_closed_loop_physiology: closed,
            enable_catch_up_sleep: closed,
            enable_deadline_triage: closed,
            ..EngineConfig::default()
        };
        Self {
            engine: OrdoEngine::new(world, config),
            booked_on_time: vec![false; size],
            productivity_sum: 0.0,
            work_minutes: 0,
            report: ClosedLoopSummary::default(),
        }
    }

    fn work_minute(&mut self, workload: &Workload, id: usize, at: Minute) {
        self.productivity_sum +=
            self.engine
                .simulate_work_minute(TaskId(id), at, workload.effort[id]);
        self.work_minutes += 1;
    }

    fn fill_idle(
        &mut self,
        workload: &Workload,
        mode: ClosedLoopMode,
        from: Minute,
        until: Minute,
        rest_after: Minute,
    ) {
        let break_min = workload
            .world
            .execution_profile
            .hard_constraints
            .recovery_gap();
        let mut at = from;
        let cutoff = until.saturating_sub(break_min.saturating_sub(rest_after).max(0));
        while at < cutoff && mode != ClosedLoopMode::OpenLoopDeadlineFirst {
            let Some(window) = workload
                .world
                .calendar
                .availability()
                .iter()
                .find(|w| w.end > at && w.start < cutoff)
            else {
                break;
            };
            let start = at.max(window.start);
            if let Some((id, capacity)) = self
                .engine
                .gap_candidate(start, until, rest_after, true, true)
            {
                at = start;
                let end = start + capacity;
                while at < end && self.engine.completed_at(id).is_none() {
                    self.work_minute(workload, id.0, at);
                    at += 1;
                }
                if self.engine.completed_at(id).is_none() {
                    break;
                }
            } else {
                at = self.engine.next_gap_boundary(start, cutoff).min(window.end);
                self.engine.advance_idle(at);
            }
        }
        self.engine.advance_idle(until);
    }

    fn execute(
        &mut self,
        workload: &Workload,
        mode: ClosedLoopMode,
        schedule: Schedule,
        now: Minute,
        until: Minute,
    ) {
        let profile = workload.world.holistic.unwrap();
        for task in &workload.world.tasks {
            if task.kind == ActivityKind::Task
                && let Some(due) = task.deadline
                && now < due.time
                && due.time <= until
            {
                self.booked_on_time[task.id.0] = schedule
                    .get(task.id)
                    .and_then(ScheduledTask::end)
                    .is_some_and(|end| end <= due.time);
            }
        }
        let mut chunks: Vec<_> = schedule
            .tasks
            .iter()
            .flat_map(|p| {
                p.chunks
                    .iter()
                    .map(move |c| (c.start, c.end, p.task_id.0, p.end().unwrap()))
            })
            .filter(|&(start, end, _, _)| start < until && end > now)
            .collect();
        chunks.sort_unstable();
        let mut cursor = now;
        for (index, &(start, end, id, finish)) in chunks.iter().enumerate() {
            let task = &workload.world.tasks[id];
            let Some(release) = self.engine.dependency_release(task.id, true) else {
                continue;
            };
            let start = start.max(cursor).max(release);
            let end = end.min(until);
            if start >= end || self.engine.completed_at(TaskId(id)).is_some() {
                continue;
            }
            let gap_end = if task.kind == ActivityKind::Sleep {
                (start - profile.pre_sleep_wind_down_min).max(cursor)
            } else {
                start
            };
            let rest_after = if task.kind == ActivityKind::Task {
                0
            } else {
                end - gap_end
            };
            self.fill_idle(workload, mode, cursor, gap_end, rest_after);
            self.engine.advance_idle(start);
            if self.engine.completed_at(TaskId(id)).is_some() {
                cursor = start;
                continue;
            }
            if task.kind == ActivityKind::Task {
                let next_start = chunks.get(index + 1).map_or(until, |&(s, _, _, _)| s);
                let overrun_limit = workload
                    .world
                    .calendar
                    .availability()
                    .iter()
                    .find(|w| w.start <= start && start < w.end)
                    .map_or(end, |w| w.end.min(next_start).min(until));
                let mut t = start;
                while self.engine.completed_at(TaskId(id)).is_none()
                    && (t < end || (end == finish && t < overrun_limit))
                {
                    if self.engine.continuous_left(t) <= 0 || self.engine.daily_work_left(t) <= 0 {
                        if t >= end {
                            break;
                        }
                        self.engine.advance_idle(t + 1);
                    } else {
                        self.work_minute(workload, id, t);
                    }
                    t += 1;
                }
                cursor = t;
            } else {
                self.engine
                    .record_execution(&[ExecutedInterval {
                        task_id: Some(task.id),
                        start,
                        end,
                        effective_effort_done: 0.0,
                        completed: task.kind == ActivityKind::Sleep && end == finish,
                    }])
                    .expect("chronological simulated activity");
                self.capture_physiology();
                cursor = end;
            }
        }
        self.fill_idle(workload, mode, cursor, until, 0);
    }

    fn capture_physiology(&mut self) {
        self.report.max_sleep_debt_min = self
            .report
            .max_sleep_debt_min
            .max(self.engine.physiology().sleep_debt_min);
        self.report.max_circadian_shift_min = self
            .report
            .max_circadian_shift_min
            .max(self.engine.physiology().circadian_shift_min.abs());
    }

    fn charge_missed_nights(&mut self, world: &Problem, from: Minute, through: Minute) {
        for sleep in world.tasks.iter().filter(|t| t.kind == ActivityKind::Sleep) {
            let deadline = sleep.deadline.unwrap().time;
            if from < deadline
                && deadline <= through
                && self.engine.completed_at(sleep.id).is_none()
            {
                self.engine
                    .record_execution(&[ExecutedInterval {
                        task_id: Some(sleep.id),
                        start: through,
                        end: through,
                        effective_effort_done: 0.0,
                        completed: true,
                    }])
                    .expect("simulated sleep accounting checkpoint");
            }
        }
        self.capture_physiology();
    }

    fn summarize(mut self, world: &Problem) -> ClosedLoopSummary {
        self.report.dependency_violations = world
            .dependencies
            .iter()
            .filter(|edge| {
                self.engine.chunks(edge.to).first().is_some_and(|first| {
                    self.engine
                        .completed_at(edge.from)
                        .is_none_or(|finish| first.start < finish.saturating_add(edge.min_lag))
                })
            })
            .count();
        for task in world.tasks.iter().filter(|t| t.kind == ActivityKind::Task) {
            let done = self.engine.completed_at(task.id);
            self.report.completed_tasks += usize::from(done.is_some());
            if let Some(due) = task.deadline {
                self.report.due_tasks += 1;
                self.report.on_time += usize::from(done.is_some_and(|at| at <= due.time));
                if done.is_none_or(|at| at > due.time) {
                    if self.booked_on_time[task.id.0] {
                        self.report.execution_misses += 1;
                    } else {
                        self.report.placement_misses += 1;
                    }
                }
                self.report.weighted_tardiness += (done.unwrap_or(END) - due.time).max(0) as f64
                    * (task.priority + deadline_weight(task));
            }
        }
        let realized = Schedule {
            tasks: world
                .tasks
                .iter()
                .filter_map(|task| {
                    let chunks = self.engine.chunks(task.id);
                    chunks
                        .iter()
                        .any(|c| c.start < c.end)
                        .then(|| ScheduledTask {
                            task_id: task.id,
                            chunks: chunks.to_vec(),
                        })
                })
                .collect(),
        };
        let audit = audit_holistic_schedule(world, &realized);
        self.report.final_sleep_debt_min = self.engine.physiology().sleep_debt_min;
        self.report.mean_task_productivity =
            self.productivity_sum / self.work_minutes.max(1) as f64;
        self.report.mean_daily_discretionary_min = audit.mean_daily_discretionary_min;
        self.report.essential_violations = audit.essential_violations;
        self.report.max_continuous_work_min = audit.max_continuous_work_min;
        self.report
    }
}

/// Replay 14 days of observed work and physiological state with seed-paired
/// disturbances. Hindsight knows all arrivals, disruptions, and efforts in advance,
/// but obeys the same releases and executes under the same physiological model.
/// This is a feasible reference, not a proven global upper bound.
pub fn simulate_closed_loop_holistic(seed: u64, mode: ClosedLoopMode) -> ClosedLoopSummary {
    simulate(Workload::new(seed), mode)
}

/// Replay a held-out workload with two project chains, finish-to-start lags,
/// and fixed calendar commitments in addition to the daily needs and disruptions.
pub fn simulate_dependency_closed_loop_holistic(
    seed: u64,
    mode: ClosedLoopMode,
) -> ClosedLoopSummary {
    simulate(Workload::new(seed).with_dependencies(), mode)
}

fn simulate(mut workload: Workload, mode: ClosedLoopMode) -> ClosedLoopSummary {
    let mut checkpoints = vec![0];
    checkpoints.extend((0..DAYS).flat_map(|day| [day * DAY + MIDDAY, day * DAY + EVENING]));
    checkpoints.push(END);
    if mode == ClosedLoopMode::Hindsight {
        for &disruption in &workload.disruptions {
            disruption.apply(&mut workload.world);
        }
    }
    let mut source = workload.world.clone();
    if mode == ClosedLoopMode::Hindsight {
        for task in &mut source.tasks {
            if task.kind == ActivityKind::Task {
                task.duration = DurationDist::Deterministic(workload.effort[task.id.0] as Minute);
            }
        }
    }
    let mut execution = Execution::new(source, mode);
    for interval in checkpoints.windows(2) {
        let (now, until) = (interval[0], interval[1]);
        for &disruption in workload
            .disruptions
            .iter()
            .filter(|event| mode != ClosedLoopMode::Hindsight && event.reveal_at() == now)
        {
            disruption.apply(&mut workload.world);
        }
        if mode != ClosedLoopMode::Hindsight {
            execution
                .engine
                .replace_replay_problem(workload.world.clone());
        }
        let closed = mode != ClosedLoopMode::OpenLoopDeadlineFirst;
        let end = ((now.div_euclid(DAY) + 2) * DAY).min(END);
        let scale = match mode {
            ClosedLoopMode::OpenLoopDeadlineFirst => 0.05,
            ClosedLoopMode::ClosedLoopBalanced | ClosedLoopMode::Hindsight => 2.0,
            ClosedLoopMode::ClosedLoopRecoveryFirst => 6.0,
        };
        execution.report.replans += 1;
        let result = execution
            .engine
            .planning_problem(now, end, true, closed, |task| {
                mode == ClosedLoopMode::Hindsight
                    || !workload.urgent[task.id.0]
                    || task.release <= now
            })
            .and_then(|plan| execution.engine.solve_plan(plan, false, Some(scale)));
        execution.report.admission_retries += execution.engine.admission_retries;
        let schedule = result.map_or_else(
            |_| {
                execution.report.planning_failures += 1;
                Schedule::default()
            },
            |result| result.schedule,
        );
        execution.execute(&workload, mode, schedule, now, until);
        execution.charge_missed_nights(&workload.world, now, until);
    }
    execution.summarize(&workload.world)
}
