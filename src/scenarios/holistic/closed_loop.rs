use super::{DAY, audit_holistic_schedule, blank, deadline, task};
use crate::model::{
    ActivityKind, Calendar, DeadlineKind, DepKind, Dependency, DurationDist, HardHumanConstraints,
    HolisticProfile, Minute, Problem, ProjectId, Schedule, ScheduledChunk, ScheduledTask,
    SplitPolicy, Task, TaskId, TimeWindow,
};
use crate::objective::{cognitive_load, daily_capacity};
use crate::physiology::{PhysiologicalState, effective_progress_rate};
use crate::reschedule::{
    BiasTracker, reserve_wall_minutes, unfinished_duration, unfinished_pert_effort,
};
use crate::solver::{SolverConfig, solve};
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
    state: PhysiologicalState,
    effort_bias: BiasTracker,
    progress_done: Vec<f64>,
    completed: Vec<Option<Minute>>,
    chunks: Vec<Vec<ScheduledChunk>>,
    booked_on_time: Vec<bool>,
    last_work_end: Minute,
    continuous_work: Minute,
    productivity_sum: f64,
    work_minutes: Minute,
    work_by_day: [Minute; DAYS as usize],
    report: ClosedLoopSummary,
}

impl Execution {
    fn new(size: usize) -> Self {
        Self {
            state: PhysiologicalState::default(),
            effort_bias: BiasTracker::default(),
            progress_done: vec![0.0; size],
            completed: vec![None; size],
            chunks: vec![Vec::new(); size],
            booked_on_time: vec![false; size],
            last_work_end: -DAY,
            continuous_work: 0,
            productivity_sum: 0.0,
            work_minutes: 0,
            work_by_day: [0; DAYS as usize],
            report: ClosedLoopSummary::default(),
        }
    }

    fn remaining_effort(
        &self,
        workload: &Workload,
        task: &Task,
        mode: ClosedLoopMode,
    ) -> DurationDist {
        let base = match mode {
            ClosedLoopMode::Hindsight => {
                DurationDist::Deterministic(workload.effort[task.id.0] as Minute)
            }
            ClosedLoopMode::OpenLoopDeadlineFirst => task.duration,
            _ => self.effort_bias.adjust(task.duration),
        };
        let done = self.progress_done[task.id.0].floor() as Minute;
        if done == 0 {
            base
        } else if mode == ClosedLoopMode::OpenLoopDeadlineFirst {
            unfinished_duration(base, done)
        } else {
            unfinished_pert_effort(base, done)
        }
    }

    fn plan(
        &self,
        workload: &Workload,
        mode: ClosedLoopMode,
        now: Minute,
    ) -> (Problem, SolverConfig) {
        let mut plan = workload.world.clone();
        plan.horizon_start = now;
        plan.horizon_end = ((now.div_euclid(DAY) + 2) * DAY).min(END);
        plan.initial_physiology =
            (mode != ClosedLoopMode::OpenLoopDeadlineFirst).then_some(self.state);
        let profile = plan.holistic.unwrap();
        plan.tasks.retain_mut(|task| {
            let id = task.id.0;
            if task.release >= plan.horizon_end || self.completed[id].is_some() {
                return false;
            }
            if task.kind != ActivityKind::Task {
                let retain = self.chunks[id].is_empty()
                    && task
                        .deadline
                        .is_some_and(|due| (now..=plan.horizon_end).contains(&due.time));
                if retain
                    && mode != ClosedLoopMode::OpenLoopDeadlineFirst
                    && self.state.sleep_debt_min >= 60.0
                    && task.kind == ActivityKind::Sleep
                    && task.split == SplitPolicy::NonPreemptible
                    && let Some((min, max)) = task.duration_bounds
                {
                    let from = task.release.max(now);
                    let due = task.deadline.unwrap().time;
                    let available = plan
                        .calendar
                        .availability()
                        .iter()
                        .map(|window| window.end.min(due).saturating_sub(window.start.max(from)))
                        .max()
                        .unwrap_or(0);
                    let target = profile.target_sleep_min
                        + (self.state.sleep_debt_min.ceil() as Minute).clamp(0, 60);
                    task.duration_bounds = Some((target.min(available).clamp(min, max), max));
                }
                return retain;
            }
            if mode != ClosedLoopMode::Hindsight && workload.urgent[id] && task.release > now {
                return false;
            }
            let effort = self.remaining_effort(workload, task, mode);
            task.duration = if let Some(mut state) = plan.initial_physiology {
                let minutes = effort.expected_minutes();
                let start = task.release.max(now);
                let latest_start = task
                    .deadline
                    .map_or(start, |due| due.time.saturating_sub(minutes).max(start));
                let at = start.midpoint(latest_start);
                state.idle(plan.execution_profile, (at - now) as f64);
                if at.div_euclid(DAY) != now.div_euclid(DAY) {
                    state.minutes_since_meal = 0.0;
                }
                let session = match task.split {
                    SplitPolicy::NonPreemptible => minutes,
                    SplitPolicy::Preemptible { max_chunk, .. } => minutes.min(max_chunk),
                };
                let productivity =
                    state.perform(profile, plan.execution_profile, task, at, session as f64);
                let rate = effective_progress_rate(productivity, cognitive_load(task));
                plan.reserved_effort.insert(task.id, minutes);
                reserve_wall_minutes(effort, rate)
            } else {
                effort
            };
            if let SplitPolicy::Preemptible { min_chunk, .. } = &mut task.split {
                *min_chunk = (*min_chunk).min(task.duration.expected_minutes().max(1));
            }
            true
        });
        plan.dependencies.retain(|edge| {
            let from = &self.completed[edge.from.0];
            if let Some(finish) = from {
                if let Some(next) = plan.tasks.iter_mut().find(|task| task.id == edge.to) {
                    next.release = next.release.max(finish.saturating_add(edge.min_lag));
                }
                return false;
            }
            plan.tasks.iter().any(|task| task.id == edge.from)
                && plan.tasks.iter().any(|task| task.id == edge.to)
        });
        let mut config = SolverConfig {
            iterations: match mode {
                ClosedLoopMode::Hindsight => 48,
                ClosedLoopMode::OpenLoopDeadlineFirst => 12,
                _ => 24,
            },
            enable_exact_refinement: false,
            ..SolverConfig::for_problem(&plan)
        };
        config.weights.maximize_work_deadlines = mode != ClosedLoopMode::OpenLoopDeadlineFirst;
        config.weights.physiological *= match mode {
            ClosedLoopMode::OpenLoopDeadlineFirst => 0.05,
            ClosedLoopMode::ClosedLoopBalanced | ClosedLoopMode::Hindsight => 2.0,
            ClosedLoopMode::ClosedLoopRecoveryFirst => 6.0,
        };
        (plan, config)
    }

    fn record(&mut self, id: usize, start: Minute, end: Minute) {
        if let Some(last) = self.chunks[id].last_mut()
            && last.end == start
        {
            last.end = end;
        } else {
            self.chunks[id].push(ScheduledChunk { start, end });
        }
    }

    fn dependency_release(&self, world: &Problem, id: TaskId) -> Option<Minute> {
        world
            .dependencies
            .iter()
            .filter(|edge| edge.to == id)
            .try_fold(world.horizon_start, |earliest, edge| {
                self.completed[edge.from.0]
                    .map(|finish| earliest.max(finish.saturating_add(edge.min_lag)))
            })
    }

    fn work_minute(&mut self, workload: &Workload, id: usize, at: Minute) {
        let task = &workload.world.tasks[id];
        let productivity = self.state.perform(
            workload.world.holistic.unwrap(),
            workload.world.execution_profile,
            task,
            at,
            1.0,
        );
        self.progress_done[id] += effective_progress_rate(productivity, cognitive_load(task));
        self.productivity_sum += productivity;
        self.work_minutes += 1;
        self.work_by_day[at.div_euclid(DAY) as usize] += 1;
        self.record(id, at, at + 1);
        self.last_work_end = at + 1;
        self.continuous_work += 1;
        if self.progress_done[id] >= workload.effort[id] {
            self.completed[id] = Some(at + 1);
            self.effort_bias.observe(
                task.duration.expected_minutes(),
                self.progress_done[id].floor() as Minute,
            );
        }
    }

    fn daily_work_left(&self, world: &Problem, at: Minute) -> Minute {
        let day = at.div_euclid(DAY);
        let hard = world.execution_profile.hard_constraints;
        hard.daily_ratio().map_or(Minute::MAX, |ratio| {
            (ratio * daily_capacity(world, day)).floor() as Minute - self.work_by_day[day as usize]
        })
    }

    fn fill_idle(
        &mut self,
        workload: &Workload,
        mode: ClosedLoopMode,
        from: Minute,
        until: Minute,
        rest_after: Minute,
    ) {
        let world = &workload.world;
        let profile = world.holistic.unwrap();
        let execution = world.execution_profile;
        let hard = execution.hard_constraints;
        let break_min = hard.recovery_gap();
        let mut at = from;
        let cutoff = until.saturating_sub(break_min.saturating_sub(rest_after).max(0));
        while at < cutoff && mode != ClosedLoopMode::OpenLoopDeadlineFirst {
            let Some(window) = world
                .calendar
                .availability()
                .iter()
                .find(|w| w.end > at)
                .filter(|w| w.start < cutoff)
            else {
                break;
            };
            let start = at.max(window.start);
            let mut state = self.state;
            state.idle(execution, (start - at) as f64);
            let continuous = if start - self.last_work_end >= break_min {
                0
            } else {
                self.continuous_work
            };
            let limit = (window
                .end
                .min(cutoff)
                .min((start.div_euclid(DAY) + 1) * DAY)
                - start)
                .min(hard.max_continuous_work_min.unwrap_or(Minute::MAX) - continuous)
                .min(self.daily_work_left(world, start));
            let candidate = world
                .tasks
                .iter()
                .filter_map(|task| {
                    let id = task.id.0;
                    let due = task.deadline?.time;
                    if task.kind != ActivityKind::Task
                        || task.release > start
                        || due <= start
                        || self.completed[id].is_some()
                        || self.dependency_release(world, task.id)? > start
                    {
                        return None;
                    }
                    let effort = self
                        .remaining_effort(workload, task, mode)
                        .expected_minutes();
                    let mut expected = state;
                    let productivity =
                        expected.perform(profile, execution, task, start, effort.min(90) as f64);
                    let remaining = (effort as f64
                        / effective_progress_rate(productivity, cognitive_load(task)))
                    .ceil() as Minute;
                    let SplitPolicy::Preemptible {
                        min_chunk,
                        max_chunk,
                        ..
                    } = task.split
                    else {
                        return None;
                    };
                    let prior = self.chunks[id]
                        .last()
                        .filter(|c| c.end == start)
                        .map_or(0, |c| c.end - c.start);
                    let capacity = limit.min(max_chunk - prior).min(due - start);
                    if capacity <= 0 || (capacity + prior < min_chunk && remaining > capacity) {
                        return None;
                    }
                    let rank = (remaining > capacity, due, remaining);
                    Some((rank, id, capacity))
                })
                .min_by_key(|&(rank, id, _)| (rank, id));
            let Some((_, id, capacity)) = candidate else {
                let next_release = world
                    .tasks
                    .iter()
                    .filter(|task| {
                        task.kind == ActivityKind::Task && self.completed[task.id.0].is_none()
                    })
                    .filter_map(|task| {
                        self.dependency_release(world, task.id)
                            .map(|dep| dep.max(task.release))
                    })
                    .filter(|&release| release > start)
                    .min()
                    .unwrap_or(cutoff);
                let next_break = self.last_work_end.saturating_add(break_min);
                let next = [
                    next_release,
                    next_break,
                    window.end,
                    (start.div_euclid(DAY) + 1) * DAY,
                    cutoff,
                ]
                .into_iter()
                .filter(|&event| event > start)
                .min();
                let Some(next) = next else {
                    break;
                };
                self.state.idle(execution, (next - at) as f64);
                at = next;
                continue;
            };
            self.state = state;
            self.continuous_work = continuous;
            at = start;
            let end = at + capacity;
            while at < end && self.completed[id].is_none() {
                self.work_minute(workload, id, at);
                at += 1;
            }
            if self.completed[id].is_none() {
                break;
            }
        }
        self.state.idle(execution, (until - at) as f64);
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
        let execution = workload.world.execution_profile;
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
            let Some(release) = self.dependency_release(&workload.world, task.id) else {
                continue;
            };
            let start = start.max(cursor).max(release);
            let end = end.min(until);
            if start >= end || self.completed[id].is_some() {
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
            self.state.idle(execution, (start - gap_end) as f64);
            if self.completed[id].is_some() {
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
                while self.completed[id].is_none()
                    && (t < end || (end == finish && t < overrun_limit))
                {
                    if t - self.last_work_end >= execution.hard_constraints.recovery_gap() {
                        self.continuous_work = 0;
                    }
                    if self.continuous_work
                        >= execution
                            .hard_constraints
                            .max_continuous_work_min
                            .unwrap_or(Minute::MAX)
                        || self.daily_work_left(&workload.world, t) <= 0
                    {
                        if t >= end {
                            break;
                        }
                        self.state.idle(execution, 1.0);
                    } else {
                        self.work_minute(workload, id, t);
                    }
                    t += 1;
                }
                cursor = t;
            } else {
                if task.kind == ActivityKind::Sleep && self.chunks[id].is_empty() && start != 0 {
                    self.state.begin_sleep(profile, start);
                    self.report.max_circadian_shift_min = self
                        .report
                        .max_circadian_shift_min
                        .max(self.state.circadian_shift_min.abs());
                }
                self.state
                    .perform(profile, execution, task, start, (end - start) as f64);
                self.record(id, start, end);
                if task.kind == ActivityKind::Sleep && end == finish {
                    self.finish_sleep(id, profile);
                }
                cursor = end;
            }
        }
        self.fill_idle(workload, mode, cursor, until, 0);
    }

    fn finish_sleep(&mut self, id: usize, profile: HolisticProfile) {
        let slept: Minute = self.chunks[id].iter().map(|c| c.end - c.start).sum();
        self.state.finish_night(profile, slept as f64);
        self.report.max_sleep_debt_min = self
            .report
            .max_sleep_debt_min
            .max(self.state.sleep_debt_min);
        self.completed[id] = Some(self.chunks[id].last().map_or(END, |c| c.end));
    }

    fn charge_missed_nights(&mut self, world: &Problem, from: Minute, through: Minute) {
        for sleep in world.tasks.iter().filter(|t| t.kind == ActivityKind::Sleep) {
            let deadline = sleep.deadline.unwrap().time;
            if from < deadline && deadline <= through && self.completed[sleep.id.0].is_none() {
                self.finish_sleep(sleep.id.0, world.holistic.unwrap());
            }
        }
    }

    fn summarize(mut self, world: &Problem) -> ClosedLoopSummary {
        self.report.dependency_violations = world
            .dependencies
            .iter()
            .filter(|edge| {
                self.chunks[edge.to.0].first().is_some_and(|first| {
                    self.completed[edge.from.0]
                        .is_none_or(|finish| first.start < finish.saturating_add(edge.min_lag))
                })
            })
            .count();
        for task in world.tasks.iter().filter(|t| t.kind == ActivityKind::Task) {
            let done = self.completed[task.id.0];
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
                .zip(self.chunks)
                .filter(|(_, c)| !c.is_empty())
                .map(|(t, chunks)| ScheduledTask {
                    task_id: t.id,
                    chunks,
                })
                .collect(),
        };
        let audit = audit_holistic_schedule(world, &realized);
        self.report.final_sleep_debt_min = self.state.sleep_debt_min;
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
    let mut execution = Execution::new(workload.world.tasks.len());
    let mut checkpoints = vec![0];
    checkpoints.extend((0..DAYS).flat_map(|day| [day * DAY + MIDDAY, day * DAY + EVENING]));
    checkpoints.push(END);
    if mode == ClosedLoopMode::Hindsight {
        for &disruption in &workload.disruptions {
            disruption.apply(&mut workload.world);
        }
    }
    for interval in checkpoints.windows(2) {
        let (now, until) = (interval[0], interval[1]);
        for &disruption in workload
            .disruptions
            .iter()
            .filter(|event| mode != ClosedLoopMode::Hindsight && event.reveal_at() == now)
        {
            disruption.apply(&mut workload.world);
        }
        let (problem, config) = execution.plan(&workload, mode, now);
        execution.report.replans += 1;
        let (schedule, retries) = solve_admitting_work(problem, &config);
        execution.report.admission_retries += retries;
        let schedule = schedule.unwrap_or_else(|| {
            execution.report.planning_failures += 1;
            Schedule::default()
        });
        execution.execute(&workload, mode, schedule, now, until);
        execution.charge_missed_nights(&workload.world, now, until);
    }
    execution.summarize(&workload.world)
}

fn solve_admitting_work(mut problem: Problem, config: &SolverConfig) -> (Option<Schedule>, usize) {
    let mut retries = 0;
    loop {
        if let Ok(result) = solve(&problem, config) {
            return (Some(result.schedule), retries);
        }
        let mut removed = false;
        for _ in 0..(1_usize << retries.min(4)) {
            let drop = problem
                .tasks
                .iter()
                .enumerate()
                .filter(|(_, task)| {
                    task.kind == ActivityKind::Task
                        && task.protection >= crate::model::ProtectionTier::Flexible
                        && task.fixed_start.is_none()
                        && !task.locked
                        && task
                            .deadline
                            .is_none_or(|due| due.kind == DeadlineKind::Soft)
                        && !problem.dependencies.iter().any(|edge| edge.from == task.id)
                })
                .max_by_key(|(_, task)| {
                    (
                        task.release >= (problem.horizon_start.div_euclid(DAY) + 1) * DAY,
                        task.deadline.map_or(Minute::MAX, |due| due.time),
                        task.id,
                    )
                });
            let Some((index, _)) = drop else {
                break;
            };
            let task = problem.tasks.remove(index);
            problem.reserved_effort.remove(&task.id);
            problem.dependencies.retain(|edge| edge.to != task.id);
            removed = true;
        }
        if !removed {
            return (None, retries);
        }
        retries += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_dispatch_finishes_a_short_tail_without_bypassing_a_dependency() {
        let mut workload = Workload::new(136431).with_dependencies();
        let edge = workload.world.dependencies[0];
        let job = &mut workload.world.tasks[edge.to.0];
        let start = job.release;
        job.duration = DurationDist::Deterministic(30);
        workload.effort[edge.to.0] = 30.0;
        let mut execution = Execution::new(workload.world.tasks.len());
        execution.completed.fill(Some(0));
        execution.completed[edge.from.0] = None;
        execution.completed[edge.to.0] = None;
        execution.progress_done[edge.to.0] = 25.0;

        let mode = ClosedLoopMode::ClosedLoopBalanced;
        execution.fill_idle(&workload, mode, start, start + 10, 15);
        assert_eq!(execution.progress_done[edge.to.0], 25.0);
        execution.completed[edge.from.0] = Some(start - edge.min_lag);
        execution.fill_idle(&workload, mode, start, start + 10, 15);
        let done = execution.completed[edge.to.0].unwrap();
        assert!((start + 5..=start + 10).contains(&done));
    }

    #[test]
    fn closed_loop_reserves_wall_time_from_observed_effort_and_state() {
        let workload = Workload::new(136431);
        let task = workload
            .world
            .tasks
            .iter()
            .find(|task| task.kind == ActivityKind::Task)
            .unwrap();
        let mut execution = Execution::new(workload.world.tasks.len());
        execution.state.sleep_debt_min = 420.0;
        let expected = task.duration.expected_minutes();
        let lookup = |plan: &Problem| {
            plan.tasks
                .iter()
                .find(|other| other.id == task.id)
                .unwrap()
                .duration
                .expected_minutes()
        };
        let (open, _) = execution.plan(&workload, ClosedLoopMode::OpenLoopDeadlineFirst, 0);
        let (closed, _) = execution.plan(&workload, ClosedLoopMode::ClosedLoopBalanced, 0);
        assert!(open.reserved_effort.is_empty());
        assert_eq!(lookup(&open), expected);
        assert_eq!(closed.reserved_effort[&task.id], expected);
        assert!(lookup(&closed) > expected);

        for _ in 0..12 {
            execution.effort_bias.observe(60, 75);
        }
        let (biased, _) = execution.plan(&workload, ClosedLoopMode::ClosedLoopBalanced, 0);
        assert!(biased.reserved_effort[&task.id] > expected);
        assert!(lookup(&biased) > lookup(&closed));
        execution.progress_done[task.id.0] = expected as f64;
        let (partial, _) = execution.plan(&workload, ClosedLoopMode::ClosedLoopBalanced, 0);
        assert!((1..expected).contains(&partial.reserved_effort[&task.id]));
        execution.completed[task.id.0] = Some(0);
        let (complete, _) = execution.plan(&workload, ClosedLoopMode::ClosedLoopBalanced, 0);
        assert!(complete.tasks.iter().all(|other| other.id != task.id));
        assert!(!complete.reserved_effort.contains_key(&task.id));
    }
}
