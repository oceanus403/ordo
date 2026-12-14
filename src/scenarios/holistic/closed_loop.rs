use super::{DAY, audit_holistic_schedule, blank, deadline, task};
use crate::model::{
    ActivityKind, Calendar, DeadlineKind, DurationDist, HardHumanConstraints, HolisticProfile,
    Minute, Problem, Schedule, ScheduledChunk, ScheduledTask, SplitPolicy, TimeWindow,
};
use crate::objective::cognitive_load;
use crate::physiology::{PhysiologicalState, effective_progress_rate};
use crate::reschedule::{BiasTracker, reserve_wall_minutes, unfinished_duration};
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
}

struct Execution {
    state: PhysiologicalState,
    effort_bias: BiasTracker,
    progress_done: Vec<f64>,
    completed: Vec<Option<Minute>>,
    chunks: Vec<Vec<ScheduledChunk>>,
    last_work_end: Minute,
    continuous_work: Minute,
    productivity_sum: f64,
    work_minutes: Minute,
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
            last_work_end: -DAY,
            continuous_work: 0,
            productivity_sum: 0.0,
            work_minutes: 0,
            report: ClosedLoopSummary::default(),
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
                return self.chunks[id].is_empty()
                    && task
                        .deadline
                        .is_some_and(|due| (now..=plan.horizon_end).contains(&due.time));
            }
            if workload.urgent[id] && task.release > now {
                return false;
            }
            let done = self.progress_done[id].floor() as Minute;
            let mut effort = task.duration;
            if plan.initial_physiology.is_some() {
                effort = self.effort_bias.adjust(effort);
            }
            if done > 0 {
                effort = unfinished_duration(effort, done);
            }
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
        let mut config = SolverConfig {
            iterations: 12,
            enable_exact_refinement: false,
            ..SolverConfig::for_problem(&plan)
        };
        config.weights.physiological *= match mode {
            ClosedLoopMode::OpenLoopDeadlineFirst => 0.05,
            ClosedLoopMode::ClosedLoopBalanced => 1.0,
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

    fn execute(&mut self, workload: &Workload, schedule: Schedule, now: Minute, until: Minute) {
        let profile = workload.world.holistic.unwrap();
        let execution = workload.world.execution_profile;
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
            let start = start.max(cursor);
            let end = end.min(until);
            if start >= end || self.completed[id].is_some() {
                continue;
            }
            self.state.idle(execution, (start - cursor) as f64);
            let task = &workload.world.tasks[id];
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
                    if t - self.last_work_end >= 15 {
                        self.continuous_work = 0;
                    }
                    if self.continuous_work >= 120 {
                        if t >= end {
                            break;
                        }
                        self.state.idle(execution, 1.0);
                    } else {
                        let productivity = self.state.perform(profile, execution, task, t, 1.0);
                        self.progress_done[id] +=
                            effective_progress_rate(productivity, cognitive_load(task));
                        self.productivity_sum += productivity;
                        self.work_minutes += 1;
                        self.record(id, t, t + 1);
                        self.last_work_end = t + 1;
                        self.continuous_work += 1;
                        if self.progress_done[id] >= workload.effort[id] {
                            self.completed[id] = Some(t + 1);
                            self.effort_bias.observe(
                                task.duration.expected_minutes(),
                                self.progress_done[id].floor() as Minute,
                            );
                        }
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
        self.state.idle(execution, (until - cursor) as f64);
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
        for task in world.tasks.iter().filter(|t| t.kind == ActivityKind::Task) {
            let done = self.completed[task.id.0];
            self.report.completed_tasks += usize::from(done.is_some());
            if let Some(due) = task.deadline {
                self.report.due_tasks += 1;
                self.report.on_time += usize::from(done.is_some_and(|at| at <= due.time));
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
/// disturbances. All modes see urgent arrivals and disruptions at the same checkpoints.
pub fn simulate_closed_loop_holistic(seed: u64, mode: ClosedLoopMode) -> ClosedLoopSummary {
    let mut workload = Workload::new(seed);
    let mut execution = Execution::new(workload.world.tasks.len());
    let mut checkpoints = vec![0];
    checkpoints.extend((0..DAYS).flat_map(|day| [day * DAY + MIDDAY, day * DAY + EVENING]));
    checkpoints.push(END);
    for interval in checkpoints.windows(2) {
        let (now, until) = (interval[0], interval[1]);
        for &disruption in workload
            .disruptions
            .iter()
            .filter(|event| event.reveal_at() == now)
        {
            disruption.apply(&mut workload.world);
        }
        let (problem, config) = execution.plan(&workload, mode, now);
        execution.report.replans += 1;
        let schedule = solve(&problem, &config).map_or_else(
            |_| {
                execution.report.planning_failures += 1;
                Schedule::default()
            },
            |solved| solved.schedule,
        );
        execution.execute(&workload, schedule, now, until);
        execution.charge_missed_nights(&workload.world, now, until);
    }
    execution.summarize(&workload.world)
}

#[cfg(test)]
mod tests {
    use super::*;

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
