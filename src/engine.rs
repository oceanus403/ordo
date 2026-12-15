use crate::model::{
    ActivityKind, DeadlineKind, DepKind, Dependency, DurationDist, Minute, Problem, ProtectionTier,
    Schedule, ScheduledChunk, ScheduledTask, SplitPolicy, Task, TaskId,
};
use crate::objective::{ObjectiveWeights, cognitive_load, daily_capacity, each_day};
use crate::physiology::{PhysiologicalState, effective_progress_rate};
use crate::propagate::Conflict;
use crate::reschedule::{
    BiasTracker, RescheduleResult, ScheduleEvent, apply_events, reserve_wall_minutes,
    unfinished_duration, unfinished_pert_effort,
};
use crate::solver::{SolveResult, SolverConfig, conflict, solve_with_history};
use crate::workload::{Work, WorkHistory, consumes_work, exempt};
use std::collections::{HashMap, HashSet};

const DAY: Minute = 1440;

#[derive(Clone, Debug)]
pub struct EngineConfig {
    pub seed: u64,
    pub iterations: usize,
    pub time_budget_ms: Option<u64>,
    pub stability_weight: f64,
    pub enable_bias_learning: bool,
    pub enable_closed_loop_physiology: bool,
    pub enable_catch_up_sleep: bool,
    pub enable_admission_retry: bool,
    pub enable_deadline_triage: bool,
    pub weights_override: Option<ObjectiveWeights>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            seed: 0,
            iterations: SolverConfig::default().iterations,
            time_budget_ms: None,
            stability_weight: ObjectiveWeights::default().stability,
            enable_bias_learning: true,
            enable_closed_loop_physiology: true,
            enable_catch_up_sleep: true,
            enable_admission_retry: true,
            enable_deadline_triage: true,
            weights_override: None,
        }
    }
}

/// An observed interval, not an inference from a scheduled booking.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ExecutedInterval {
    pub task_id: Option<TaskId>,
    pub start: Minute,
    pub end: Minute,
    pub effective_effort_done: f64,
    /// Set on the final interval of a completed activity, even if it finished early.
    pub completed: bool,
}

#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Observation {
    effort: f64,
    chunks: Vec<ScheduledChunk>,
    completed: Option<Minute>,
}

/// A stateful planner that adapts to observed execution and calendar changes.
///
/// Record actual intervals rather than assuming scheduled work happened.
/// After a disruption, replan and consult the updated schedule before
/// dispatching work into a gap.
///
/// ```
/// use ordo::{EngineConfig, ExecutedInterval, OrdoEngine, ScheduleEvent};
/// use ordo::{model::TimeWindow, scenarios::tight_zero_slack_bottleneck};
///
/// # fn main() -> Result<(), ordo::Conflict> {
/// let mut problem = tight_zero_slack_bottleneck();
/// problem.tasks.truncate(2);
/// let mut engine = OrdoEngine::new(problem, EngineConfig::default());
/// let plan = engine.plan()?;
/// let first = plan.schedule.tasks.iter().min_by_key(|task| task.start()).unwrap();
/// let chunk = &first.chunks[0];
///
/// // In this example, the first task executes as booked.
/// engine.record_execution(&[ExecutedInterval {
///     task_id: Some(first.task_id),
///     start: chunk.start,
///     end: chunk.end,
///     effective_effort_done: 1.0,
///     completed: true,
/// }])?;
/// let unavailable = TimeWindow { start: 10, end: 18 };
/// let replan = engine.apply_events_and_replan(
///     chunk.end,
///     &[ScheduleEvent::CalendarBlockAdded(unavailable)],
/// )?;
/// assert!(replan.objective.is_feasible());
/// assert!(replan.schedule.get(first.task_id).is_none());
/// assert_eq!(engine.suggest_gap_dispatch(unavailable.start, unavailable.end), None);
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug)]
pub struct OrdoEngine {
    problem: Problem,
    config: EngineConfig,
    schedule: Schedule,
    state: PhysiologicalState,
    bias: BiasTracker,
    revised_estimates: HashSet<TaskId>,
    observed: HashMap<TaskId, Observation>,
    last_observed: Minute,
    last_work_end: Option<Minute>,
    continuous_work: Minute,
    work_by_day: HashMap<Minute, Minute>,
    work_history: Vec<Work>,
    pub(crate) admission_retries: usize,
}

/// Runtime history separate from the user-editable problem and engine configuration.
/// Resume using the same time origin and stable task identifiers.
#[cfg(feature = "serde")]
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct EngineCheckpoint {
    pub schedule: Schedule,
    pub physiological_state: PhysiologicalState,
    pub now_minute: Minute,
    bias: BiasTracker,
    revised_estimates: HashSet<TaskId>,
    observed: HashMap<TaskId, Observation>,
    last_work_end: Option<Minute>,
    continuous_work: Minute,
    work_by_day: HashMap<Minute, Minute>,
    work_history: Vec<Work>,
}

#[cfg(feature = "serde")]
impl EngineCheckpoint {
    pub fn effective_effort(&self, task: &Task) -> Minute {
        task.progress_done.max(0).saturating_add(
            self.observed
                .get(&task.id)
                .map_or(0, |entry| entry.effort.floor() as Minute),
        )
    }

    pub fn task_completed(&self, id: TaskId) -> bool {
        self.observed
            .get(&id)
            .is_some_and(|entry| entry.completed.is_some())
    }

    /// Manually mark or reopen a task without adding elapsed work to history.
    pub fn set_task_completion(&mut self, id: TaskId, completed: bool) {
        let entry = self.observed.entry(id).or_default();
        if completed {
            entry.completed.get_or_insert(self.now_minute);
        } else {
            *entry = Observation::default();
        }
    }
}

impl OrdoEngine {
    pub fn new(problem: Problem, config: EngineConfig) -> Self {
        Self {
            last_observed: problem.horizon_start,
            state: problem.initial_physiology.unwrap_or_default(),
            problem,
            config,
            schedule: Schedule::default(),
            bias: BiasTracker::default(),
            revised_estimates: HashSet::new(),
            observed: HashMap::new(),
            last_work_end: None,
            continuous_work: 0,
            work_by_day: HashMap::new(),
            work_history: Vec::new(),
            admission_retries: 0,
        }
    }

    pub fn problem(&self) -> &Problem {
        &self.problem
    }
    pub fn schedule(&self) -> &Schedule {
        &self.schedule
    }
    pub fn physiology(&self) -> &PhysiologicalState {
        &self.state
    }
    pub fn bias_factor(&self) -> f64 {
        self.bias.factor()
    }

    #[cfg(feature = "serde")]
    pub fn resume(problem: Problem, config: EngineConfig, checkpoint: EngineCheckpoint) -> Self {
        Self {
            problem,
            config,
            schedule: checkpoint.schedule,
            state: checkpoint.physiological_state,
            last_observed: checkpoint.now_minute,
            bias: checkpoint.bias,
            revised_estimates: checkpoint.revised_estimates,
            observed: checkpoint.observed,
            last_work_end: checkpoint.last_work_end,
            continuous_work: checkpoint.continuous_work,
            work_by_day: checkpoint.work_by_day,
            work_history: checkpoint.work_history,
            admission_retries: 0,
        }
    }

    #[cfg(feature = "serde")]
    pub fn into_checkpoint(self) -> EngineCheckpoint {
        EngineCheckpoint {
            schedule: self.schedule,
            physiological_state: self.state,
            now_minute: self.last_observed,
            bias: self.bias,
            revised_estimates: self.revised_estimates,
            observed: self.observed,
            last_work_end: self.last_work_end,
            continuous_work: self.continuous_work,
            work_by_day: self.work_by_day,
            work_history: self.work_history,
        }
    }

    /// Progress in effective minutes, including progress present at construction.
    pub fn progress(&self, id: TaskId) -> Option<f64> {
        self.problem
            .tasks
            .iter()
            .find(|t| t.id == id)
            .map(|t| self.progress_for(t))
    }

    fn progress_for(&self, task: &Task) -> f64 {
        task.progress_done.max(0) as f64 + self.observed.get(&task.id).map_or(0.0, |o| o.effort)
    }

    pub(crate) fn completed_at(&self, id: TaskId) -> Option<Minute> {
        self.observed.get(&id).and_then(|o| o.completed)
    }

    pub(crate) fn replace_replay_problem(&mut self, problem: Problem) {
        self.problem = problem;
    }

    pub(crate) fn chunks(&self, id: TaskId) -> &[ScheduledChunk] {
        self.observed.get(&id).map_or(&[], |o| &o.chunks)
    }

    /// Record chronological, non-overlapping observations atomically. Unreported
    /// time between observations is treated as idle, never as completed work.
    pub fn record_execution(&mut self, executed: &[ExecutedInterval]) -> Result<(), Conflict> {
        let mut cursor = self.last_observed;
        let mut completed = HashSet::new();
        for entry in executed {
            let id = entry.task_id;
            let valid_task = id.is_none_or(|id| {
                self.problem.tasks.iter().any(|t| t.id == id)
                    && self.completed_at(id).is_none()
                    && !completed.contains(&id)
            });
            if !valid_task
                || entry.start < cursor
                || entry.end < entry.start
                || (entry.end == entry.start && !entry.completed)
                || entry.end > self.problem.horizon_end
                || !entry.effective_effort_done.is_finite()
                || entry.effective_effort_done < 0.0
                || (id.is_none() && (entry.completed || entry.effective_effort_done != 0.0))
            {
                return Err(conflict(
                    "invalid execution observation",
                    id.into_iter().collect(),
                ));
            }
            if entry.completed
                && let Some(id) = id
            {
                completed.insert(id);
            }
            cursor = entry.end;
        }
        for entry in executed {
            let _ = self.observe(*entry, None);
        }
        Ok(())
    }

    pub(crate) fn advance_idle(&mut self, through: Minute) {
        if through > self.last_observed {
            self.state.idle(
                self.problem.execution_profile,
                through.saturating_sub(self.last_observed) as f64,
            );
            self.last_observed = through;
        }
    }

    fn observe(&mut self, entry: ExecutedInterval, realized_target: Option<f64>) -> f64 {
        self.advance_idle(entry.start);
        let execution = self.problem.execution_profile;
        let Some(id) = entry.task_id else {
            self.advance_idle(entry.end);
            return 0.0;
        };
        let task = self
            .problem
            .tasks
            .iter()
            .find(|t| t.id == id)
            .expect("known task");
        let duration = entry.end.saturating_sub(entry.start);
        let observation = self.observed.entry(id).or_default();
        let mut productivity = 1.0;
        if let Some(profile) = self.problem.holistic {
            if task.kind == ActivityKind::Sleep
                && observation.chunks.is_empty()
                && entry.start != self.problem.horizon_start
                && duration > 0
            {
                self.state.begin_sleep(profile, entry.start);
            }
            if duration > 0 {
                productivity =
                    self.state
                        .perform(profile, execution, task, entry.start, duration as f64);
            }
        }
        let effort = if realized_target.is_some() {
            duration as f64 * effective_progress_rate(productivity, cognitive_load(task))
        } else if task.kind == ActivityKind::Task {
            entry.effective_effort_done
        } else {
            duration as f64
        };
        observation.effort = (observation.effort + effort).min(Minute::MAX as f64);
        if let Some(last) = observation
            .chunks
            .last_mut()
            .filter(|c| c.end == entry.start)
        {
            last.end = entry.end;
        } else if duration > 0 || (entry.completed && observation.chunks.is_empty()) {
            observation.chunks.push(ScheduledChunk {
                start: entry.start,
                end: entry.end,
            });
        }
        if consumes_work(task) && duration > 0 {
            let limits = execution.hard_constraints;
            let fixed = exempt(task);
            if let Some((_, end, _)) = self
                .work_history
                .last_mut()
                .filter(|(_, end, prior_fixed)| *end == entry.start && *prior_fixed == fixed)
            {
                *end = entry.end;
            } else {
                self.work_history.push((entry.start, entry.end, fixed));
            }
            self.continuous_work = self
                .last_work_end
                .filter(|&end| entry.start.saturating_sub(end) < limits.recovery_gap())
                .map_or(0, |_| self.continuous_work)
                .saturating_add(duration);
            self.last_work_end = Some(entry.end);
            if !exempt(task) {
                each_day(entry.start, entry.end, |day, start, end| {
                    let load = self.work_by_day.entry(day).or_default();
                    *load = load.saturating_add(end - start);
                });
            }
        }
        if entry.completed || realized_target.is_some_and(|target| observation.effort >= target) {
            observation.completed = Some(entry.end);
            if task.kind == ActivityKind::Task && self.config.enable_bias_learning {
                self.bias.observe(
                    task.duration.expected_minutes(),
                    (task.progress_done.max(0) as f64 + observation.effort).floor() as Minute,
                );
            }
            if task.kind == ActivityKind::Sleep
                && let Some(profile) = self.problem.holistic
            {
                self.state.finish_night(profile, observation.effort);
            }
        }
        self.last_observed = entry.end;
        productivity
    }

    pub(crate) fn simulate_work_minute(&mut self, id: TaskId, at: Minute, target: f64) -> f64 {
        self.observe(
            ExecutedInterval {
                task_id: Some(id),
                start: at,
                end: at + 1,
                effective_effort_done: 0.0,
                completed: false,
            },
            Some(target),
        )
    }

    pub(crate) fn remaining_effort(&self, task: &Task, tail: bool) -> DurationDist {
        let total =
            if self.config.enable_bias_learning && !self.revised_estimates.contains(&task.id) {
                self.bias.adjust(task.duration)
            } else {
                task.duration
            };
        let done = self.progress_for(task).floor() as Minute;
        if self.revised_estimates.contains(&task.id) && total.expected_minutes() == done {
            DurationDist::Deterministic(0)
        } else if done == 0 {
            total
        } else if tail {
            unfinished_pert_effort(total, done)
        } else {
            unfinished_duration(total, done)
        }
    }

    pub fn plan(&mut self) -> Result<SolveResult, Conflict> {
        let now = self.last_observed;
        let working =
            self.planning_problem(now, self.problem.horizon_end, false, true, |_| true)?;
        self.solve_plan(working, false, None)
    }

    /// Apply events to the source problem and optimize remaining work. Previously
    /// planned but unobserved intervals are not assumed to have happened.
    /// If replanning fails, the events remain applied and the plan is cleared.
    pub fn apply_events_and_replan(
        &mut self,
        now: Minute,
        events: &[ScheduleEvent],
    ) -> Result<RescheduleResult, Conflict> {
        if now < self.last_observed || now > self.problem.horizon_end {
            return Err(conflict(
                "replan time is outside the observable horizon",
                vec![],
            ));
        }
        self.update_events(now, events)?;
        let result = self
            .planning_problem(now, self.problem.horizon_end, false, true, |_| true)
            .and_then(|working| self.solve_plan(working, true, None))
            .inspect_err(|_| self.schedule = Schedule::default())?;
        Ok(RescheduleResult {
            objective: result.objective,
            stability_cost: result.objective.stability_cost,
            schedule: result.schedule,
            used_full_reopt: true,
            stats: Some(result.stats),
        })
    }

    fn update_events(&mut self, now: Minute, events: &[ScheduleEvent]) -> Result<(), Conflict> {
        let mut ids: HashSet<_> = self.problem.tasks.iter().map(|t| t.id).collect();
        for event in events {
            if let ScheduleEvent::NewTask(task) = event
                && !ids.insert(task.id)
            {
                return Err(conflict("duplicate task ID in event", vec![task.id]));
            }
            if let ScheduleEvent::CancelTask(id) = event {
                ids.remove(id);
            }
        }
        self.advance_idle(now);
        for event in events {
            if let ScheduleEvent::ProgressUpdate { task_id, .. } = *event
                && let Some(observed) = self.observed.get_mut(&task_id)
            {
                observed.effort = 0.0;
            }
            if let ScheduleEvent::DurationOverrun {
                task_id,
                new_remaining,
            } = *event
                && new_remaining <= 0
                && self.revised_estimates.contains(&task_id)
            {
                self.observed
                    .entry(task_id)
                    .or_default()
                    .completed
                    .get_or_insert(now);
            }
            if let ScheduleEvent::DurationOverrun {
                task_id,
                new_remaining,
            } = *event
                && let Some(task) = self.problem.tasks.iter_mut().find(|t| t.id == task_id)
            {
                task.progress_done = task.progress_done.saturating_add(
                    self.observed
                        .get(&task_id)
                        .map_or(0, |o| o.effort.floor() as Minute),
                );
                if let Some(observed) = self.observed.get_mut(&task_id) {
                    observed.effort = 0.0;
                    if new_remaining > 0 {
                        observed.completed = None;
                    }
                }
                self.revised_estimates.insert(task_id);
                apply_events(
                    &mut self.problem,
                    &Schedule::default(),
                    now,
                    &[ScheduleEvent::DurationOverrun {
                        task_id,
                        new_remaining,
                    }],
                );
            } else {
                apply_events(
                    &mut self.problem,
                    &Schedule::default(),
                    now,
                    std::slice::from_ref(event),
                );
            }
            if let ScheduleEvent::ProgressUpdate { task_id, .. } = *event
                && self
                    .problem
                    .tasks
                    .iter()
                    .any(|task| task.id == task_id && task.remaining_bounds().1 == 0)
            {
                self.observed
                    .entry(task_id)
                    .or_default()
                    .completed
                    .get_or_insert(now);
            }
            if let ScheduleEvent::CancelTask(id) = *event {
                self.observed.remove(&id);
                self.revised_estimates.remove(&id);
            }
        }
        Ok(())
    }

    pub(crate) fn planning_problem(
        &self,
        now: Minute,
        until: Minute,
        rolling_needs: bool,
        tail: bool,
        visible: impl Fn(&Task) -> bool,
    ) -> Result<Problem, Conflict> {
        let mut plan = self.problem.clone();
        if !rolling_needs {
            let mut ids = HashSet::new();
            for task in &plan.tasks {
                if !ids.insert(task.id) || !task.valid_duration_bounds() {
                    return Err(conflict(
                        "duplicate task ID or invalid duration bounds",
                        vec![task.id],
                    ));
                }
            }
            for edge in &plan.dependencies {
                if !ids.contains(&edge.from)
                    || !ids.contains(&edge.to)
                    || edge.max_lag.is_some_and(|max| max < edge.min_lag)
                {
                    return Err(conflict("invalid dependency", vec![edge.from, edge.to]));
                }
            }
        }
        plan.horizon_start = now;
        plan.horizon_end = until;
        plan.initial_physiology = (self.config.enable_closed_loop_physiology
            && plan.holistic.is_some())
        .then_some(self.state);
        plan.reserved_effort.clear();
        plan.tasks.retain_mut(|task| {
            if !visible(task) {
                return false;
            }
            if self.completed_at(task.id).is_some() {
                return false;
            }
            if rolling_needs && task.release >= until {
                return false;
            }
            if task.kind != ActivityKind::Task {
                if rolling_needs
                    && (!self.chunks(task.id).is_empty()
                        || !task
                            .deadline
                            .is_some_and(|due| (now..=until).contains(&due.time)))
                {
                    return false;
                }
                if let Some(profile) = plan.holistic
                    && self.config.enable_catch_up_sleep
                    && self.state.sleep_debt_min >= 60.0
                    && task.kind == ActivityKind::Sleep
                    && task.split == SplitPolicy::NonPreemptible
                    && !exempt(task)
                    && let Some((min, max)) = task.duration_bounds
                    && min <= max
                {
                    let from = task.release.max(now);
                    let due = task.deadline.map_or(until, |due| due.time.min(until));
                    let available = plan
                        .calendar
                        .availability()
                        .iter()
                        .map(|w| w.end.min(due).saturating_sub(w.start.max(from)))
                        .max()
                        .unwrap_or(0);
                    let target = profile
                        .target_sleep_min
                        .saturating_add((self.state.sleep_debt_min.ceil() as Minute).clamp(0, 60));
                    task.duration_bounds = Some((target.min(available).clamp(min, max), max));
                }
                task.progress_done = self.progress_for(task).floor() as Minute;
                return true;
            }
            if exempt(task)
                || task.duration_bounds.is_some()
                || self.problem.reserved_effort.contains_key(&task.id)
            {
                task.progress_done = self.progress_for(task).floor() as Minute;
                if let Some(&effort) = self.problem.reserved_effort.get(&task.id) {
                    plan.reserved_effort.insert(task.id, effort);
                }
                return true;
            }
            let effort = self.remaining_effort(task, tail);
            task.progress_done = 0;
            task.duration =
                if let Some((mut state, profile)) = plan.initial_physiology.zip(plan.holistic) {
                    let minutes = effort.expected_minutes();
                    let start = task.release.max(now);
                    let latest = task
                        .deadline
                        .map_or(start, |due| due.time.saturating_sub(minutes).max(start));
                    let at = start.midpoint(latest);
                    state.idle(plan.execution_profile, at.saturating_sub(now) as f64);
                    if at.div_euclid(DAY) != now.div_euclid(DAY) {
                        state.minutes_since_meal = 0.0;
                    }
                    let session = match task.split {
                        SplitPolicy::NonPreemptible => minutes,
                        SplitPolicy::Preemptible { max_chunk, .. } => minutes.min(max_chunk),
                    };
                    let productivity =
                        state.perform(profile, plan.execution_profile, task, at, session as f64);
                    plan.reserved_effort.insert(task.id, minutes);
                    reserve_wall_minutes(
                        effort,
                        effective_progress_rate(productivity, cognitive_load(task)),
                    )
                } else {
                    effort
                };
            if let SplitPolicy::Preemptible { min_chunk, .. } = &mut task.split {
                *min_chunk = (*min_chunk).min(task.duration.expected_minutes().max(1));
            }
            true
        });
        if !rolling_needs {
            for task in &mut plan.tasks {
                if task.fixed_start.is_some_and(|at| at < now) && self.chunks(task.id).is_empty() {
                    return Err(conflict(
                        "fixed placement is in the past without completion",
                        vec![task.id],
                    ));
                }
                if task.split == SplitPolicy::NonPreemptible
                    && let Some(last) = self.chunks(task.id).last()
                {
                    if last.end != now {
                        return Err(conflict(
                            "non-preemptible task was interrupted",
                            vec![task.id],
                        ));
                    }
                    if consumes_work(task) && !exempt(task) {
                        let duration = task.remaining_bounds().0;
                        if duration > self.continuous_left(now)
                            || duration > self.daily_work_left(now)
                        {
                            return Err(conflict(
                                "running work cannot continue within work limits",
                                vec![task.id],
                            ));
                        }
                    }
                    task.fixed_start = Some(now);
                }
            }
        }
        self.project_dependencies(&mut plan, now, rolling_needs)?;
        Ok(plan)
    }

    fn project_dependencies(
        &self,
        plan: &mut Problem,
        now: Minute,
        rolling: bool,
    ) -> Result<(), Conflict> {
        let edges = std::mem::take(&mut plan.dependencies);
        let ids: HashSet<_> = plan.tasks.iter().map(|t| t.id).collect();
        let mut anchor = None;
        for mut edge in edges {
            let (from_finish, to_finish) = match edge.kind {
                DepKind::FinishToStart => (true, false),
                DepKind::StartToStart => (false, false),
                DepKind::FinishToFinish => (true, true),
            };
            let known = |id, finish| {
                if finish {
                    self.completed_at(id)
                } else {
                    self.chunks(id)
                        .first()
                        .map(|c| c.start)
                        .or_else(|| self.completed_at(id))
                }
            };
            let (from_at, to_at) = (known(edge.from, from_finish), known(edge.to, to_finish));
            if let (Some(from), Some(to)) = (from_at, to_at) {
                let lag = i128::from(to) - i128::from(from);
                if !rolling
                    && (lag < i128::from(edge.min_lag)
                        || edge.max_lag.is_some_and(|max| lag > i128::from(max)))
                {
                    return Err(conflict(
                        "observed execution violates dependency",
                        vec![edge.from, edge.to],
                    ));
                }
                continue;
            }
            if (from_at.is_none() && !ids.contains(&edge.from))
                || (to_at.is_none() && !ids.contains(&edge.to))
            {
                if rolling {
                    continue;
                }
                return Err(conflict(
                    "dependency has an unavailable endpoint",
                    vec![edge.from, edge.to],
                ));
            }
            if let Some(from) = from_at
                && !to_finish
                && edge.max_lag.is_none()
            {
                let task = plan
                    .tasks
                    .iter_mut()
                    .find(|t| t.id == edge.to)
                    .expect("known successor");
                task.release = task.release.max(from.saturating_add(edge.min_lag));
                continue;
            }
            if from_at.is_some() || to_at.is_some() {
                let id = *anchor.get_or_insert_with(|| {
                    let id = (0..)
                        .map(TaskId)
                        .find(|id| !self.problem.tasks.iter().any(|t| t.id == *id))
                        .unwrap();
                    let mut task = self
                        .problem
                        .tasks
                        .iter()
                        .find(|t| t.id == edge.from)
                        .unwrap()
                        .clone();
                    task.id = id;
                    task.name = String::new();
                    task.kind = ActivityKind::Task;
                    task.protection = ProtectionTier::Committed;
                    task.split = SplitPolicy::NonPreemptible;
                    task.duration = DurationDist::Deterministic(0);
                    task.duration_bounds = None;
                    task.release = now;
                    task.fixed_start = Some(now);
                    task.progress_done = 0;
                    task.deadline = None;
                    task.study_plan = None;
                    plan.tasks.push(task);
                    id
                });
                let offset = from_at.map_or(0, |at| i128::from(at) - i128::from(now))
                    - to_at.map_or(0, |at| i128::from(at) - i128::from(now));
                let shifted = |lag| {
                    Minute::try_from(i128::from(lag) + offset).map_err(|_| {
                        conflict(
                            "projected dependency lag overflows",
                            vec![edge.from, edge.to],
                        )
                    })
                };
                let (min_lag, max_lag) = (
                    shifted(edge.min_lag)?,
                    edge.max_lag.map(shifted).transpose()?,
                );
                edge = Dependency {
                    from: if from_at.is_some() { id } else { edge.from },
                    to: if to_at.is_some() { id } else { edge.to },
                    min_lag,
                    max_lag,
                    kind: edge.kind,
                };
            }
            plan.dependencies.push(edge);
        }
        Ok(())
    }

    /// Suggest work that fits in the idle gap beginning at `now`. Booked
    /// intervals and the recovery time before the next booking are protected.
    pub fn suggest_gap_dispatch(&self, now: Minute, until: Minute) -> Option<TaskId> {
        self.suggest_gap_dispatch_with_duration(now, until)
            .map(|(id, _)| id)
    }

    /// Suggest a task and the number of wall-clock minutes safely available for it.
    pub fn suggest_gap_dispatch_with_duration(
        &self,
        now: Minute,
        until: Minute,
    ) -> Option<(TaskId, Minute)> {
        if now < self.last_observed || now >= until {
            return None;
        }
        let mut end = until.min(self.problem.horizon_end);
        let mut rest = 0;
        for entry in &self.schedule.tasks {
            if self.completed_at(entry.task_id).is_some() {
                continue;
            }
            let Some(task) = self.problem.tasks.iter().find(|t| t.id == entry.task_id) else {
                continue;
            };
            let wind_down = if task.kind == ActivityKind::Sleep {
                self.problem
                    .holistic
                    .map_or(0, |p| p.pre_sleep_wind_down_min.max(0))
            } else {
                0
            };
            for chunk in &entry.chunks {
                if chunk.end <= now {
                    continue;
                }
                let protected_start = chunk.start.saturating_sub(wind_down);
                if protected_start <= now {
                    return None;
                }
                if protected_start <= end {
                    end = protected_start;
                    rest = if consumes_work(task) {
                        0
                    } else {
                        chunk.end.saturating_sub(protected_start)
                    };
                }
            }
        }
        self.gap_candidate(now, end, rest, true, false)
    }

    pub(crate) fn dependency_release(&self, id: TaskId, replay: bool) -> Option<Minute> {
        self.problem
            .dependencies
            .iter()
            .filter(|edge| edge.to == id)
            .try_fold(self.problem.horizon_start, |earliest, edge| {
                let at = match edge.kind {
                    DepKind::FinishToStart => self.completed_at(edge.from)?,
                    DepKind::StartToStart => {
                        if !self.chunks(id).is_empty() {
                            return Some(earliest);
                        }
                        self.chunks(edge.from)
                            .first()
                            .map(|c| c.start)
                            .or_else(|| self.completed_at(edge.from))?
                    }
                    DepKind::FinishToFinish if !replay => return None,
                    DepKind::FinishToFinish => self.completed_at(edge.from)?,
                };
                if !replay && edge.max_lag.is_some() {
                    return None;
                }
                Some(earliest.max(at.saturating_add(edge.min_lag)))
            })
    }

    pub(crate) fn daily_work_left(&self, at: Minute) -> Minute {
        let day = at.div_euclid(DAY);
        self.problem
            .execution_profile
            .hard_constraints
            .daily_ratio()
            .map_or(Minute::MAX, |r| {
                ((r * daily_capacity(&self.problem, day)).floor() as Minute)
                    .saturating_sub(self.work_by_day.get(&day).copied().unwrap_or(0))
            })
    }

    pub(crate) fn continuous_left(&self, at: Minute) -> Minute {
        let limits = self.problem.execution_profile.hard_constraints;
        let used = self
            .last_work_end
            .filter(|&end| at.saturating_sub(end) < limits.recovery_gap())
            .map_or(0, |_| self.continuous_work);
        limits
            .max_continuous_work_min
            .unwrap_or(Minute::MAX)
            .saturating_sub(used)
    }

    pub(crate) fn gap_candidate(
        &self,
        start: Minute,
        until: Minute,
        rest_after: Minute,
        tail: bool,
        replay: bool,
    ) -> Option<(TaskId, Minute)> {
        let execution = self.problem.execution_profile;
        let hard = execution.hard_constraints;
        let break_min = if replay || hard.max_continuous_work_min.is_some() {
            hard.recovery_gap()
        } else {
            0
        };
        let window = self
            .problem
            .calendar
            .availability()
            .iter()
            .find(|w| w.start <= start && start < w.end)?;
        let cutoff = until.saturating_sub(break_min.saturating_sub(rest_after).max(0));
        let end = window.end.min(cutoff);
        let end = if replay || hard.daily_ratio().is_some() {
            end.min(start.div_euclid(DAY).saturating_add(1).saturating_mul(DAY))
        } else {
            end
        };
        let limit = end
            .saturating_sub(start)
            .min(self.continuous_left(start))
            .min(self.daily_work_left(start));
        if limit <= 0 {
            return None;
        }
        let mut state = self.state;
        state.idle(
            execution,
            start.saturating_sub(self.last_observed).max(0) as f64,
        );
        self.problem
            .tasks
            .iter()
            .filter_map(|task| {
                let id = task.id;
                let due = if replay {
                    task.deadline?.time
                } else {
                    task.deadline.map_or(Minute::MAX, |d| d.time)
                };
                if task.kind != ActivityKind::Task
                    || exempt(task)
                    || task.release > start
                    || due <= start
                    || self.completed_at(id).is_some()
                    || self.dependency_release(id, replay)? > start
                {
                    return None;
                }
                if !replay
                    && self.problem.dependencies.iter().any(|edge| {
                        edge.from == id
                            && (edge.max_lag.is_some()
                                || (edge.kind == DepKind::StartToStart
                                    && !self.chunks(edge.to).is_empty()))
                    })
                {
                    return None;
                }
                if !replay
                    && task.split == SplitPolicy::NonPreemptible
                    && self.chunks(id).last().is_some_and(|last| last.end != start)
                {
                    return None;
                }
                let effort = if task.duration_bounds.is_some() {
                    let mut task = task.clone();
                    task.progress_done = self.progress_for(&task).floor() as Minute;
                    task.remaining_duration()
                } else {
                    self.remaining_effort(task, tail).expected_minutes()
                };
                let rate = if let Some(profile) = self.problem.holistic {
                    let productivity = state.clone().perform(
                        profile,
                        execution,
                        task,
                        start,
                        effort.min(90) as f64,
                    );
                    effective_progress_rate(productivity, cognitive_load(task))
                } else {
                    1.0
                };
                let remaining = (effort as f64 / rate).ceil() as Minute;
                if remaining <= 0 {
                    return None;
                }
                let prior = self
                    .chunks(id)
                    .last()
                    .filter(|c| c.end == start)
                    .map_or(0, |c| c.end - c.start);
                let (min, max) = match task.split {
                    SplitPolicy::Preemptible {
                        min_chunk,
                        max_chunk,
                        ..
                    } => (min_chunk, max_chunk),
                    SplitPolicy::NonPreemptible if !replay && remaining <= limit => {
                        (remaining, remaining.saturating_add(prior))
                    }
                    _ => return None,
                };
                let capacity = limit
                    .min(max.saturating_sub(prior))
                    .min(due.saturating_sub(start));
                if capacity <= 0
                    || (capacity.saturating_add(prior) < min && remaining > capacity)
                    || (task.split == SplitPolicy::NonPreemptible && remaining > capacity)
                {
                    return None;
                }
                let usable = if replay {
                    capacity
                } else {
                    capacity.min(remaining)
                };
                Some(((remaining > capacity, due, remaining, id), (id, usable)))
            })
            .min_by_key(|&(rank, _)| rank)
            .map(|(_, candidate)| candidate)
    }

    pub(crate) fn next_gap_boundary(&self, start: Minute, cutoff: Minute) -> Minute {
        let release = self
            .problem
            .tasks
            .iter()
            .filter(|t| t.kind == ActivityKind::Task && self.completed_at(t.id).is_none())
            .filter_map(|t| {
                self.dependency_release(t.id, true)
                    .map(|dep| dep.max(t.release))
            })
            .filter(|&at| at > start)
            .min()
            .unwrap_or(cutoff);
        let next_break = self.last_work_end.map(|at| {
            at.saturating_add(
                self.problem
                    .execution_profile
                    .hard_constraints
                    .recovery_gap(),
            )
        });
        [
            Some(release),
            next_break,
            Some(cutoff),
            Some(start.div_euclid(DAY).saturating_add(1).saturating_mul(DAY)),
        ]
        .into_iter()
        .flatten()
        .filter(|&at| at > start)
        .min()
        .unwrap_or(cutoff)
    }

    pub(crate) fn solve_plan(
        &mut self,
        mut plan: Problem,
        stabilize: bool,
        replay_physiology_weight: Option<f64>,
    ) -> Result<SolveResult, Conflict> {
        let baseline = stabilize.then(|| Schedule {
            tasks: self
                .schedule
                .tasks
                .iter()
                .filter_map(|task| {
                    let chunks: Vec<_> = task
                        .chunks
                        .iter()
                        .copied()
                        .filter(|c| c.start >= plan.horizon_start)
                        .collect();
                    (!chunks.is_empty()).then_some(ScheduledTask {
                        task_id: task.task_id,
                        chunks,
                    })
                })
                .collect(),
        });
        let mut config = SolverConfig {
            seed: self.config.seed,
            iterations: self.config.iterations,
            time_budget_ms: self.config.time_budget_ms,
            baseline,
            enable_exact_refinement: replay_physiology_weight.is_none(),
            ..SolverConfig::default()
        };
        let started = std::time::Instant::now();
        config.weights = self
            .config
            .weights_override
            .unwrap_or_else(|| ObjectiveWeights::calibrate(&plan));
        config.weights.maximize_work_deadlines = self.config.enable_deadline_triage;
        if stabilize {
            config.weights.stability = self.config.stability_weight;
        }
        if let Some(scale) = replay_physiology_weight {
            config.weights.physiological *= scale;
        }
        self.admission_retries = 0;
        loop {
            config.time_budget_ms = self
                .config
                .time_budget_ms
                .map(|ms| ms.saturating_sub(started.elapsed().as_millis() as u64));
            let history = (replay_physiology_weight.is_none()
                && plan.execution_profile.hard_constraints.active()
                && plan.horizon_start > self.problem.horizon_start)
                .then_some(WorkHistory {
                    capacity: &self.problem,
                    intervals: &self.work_history,
                });
            match solve_with_history(&plan, &config, config.baseline.as_ref(), history) {
                Ok(mut result) => {
                    let retain = |schedule: &mut Schedule| {
                        schedule.tasks.retain(|placed| {
                            self.problem.tasks.iter().any(|t| t.id == placed.task_id)
                        });
                    };
                    retain(&mut result.schedule);
                    for (schedule, _) in &mut result.pareto_front {
                        retain(schedule);
                    }
                    self.schedule = result.schedule.clone();
                    return Ok(result);
                }
                Err(error) => {
                    if !self.config.enable_admission_retry
                        || config.time_budget_ms == Some(0)
                        || !admit_fewer(&mut plan, self.admission_retries)
                    {
                        return Err(error);
                    }
                    self.admission_retries += 1;
                }
            }
        }
    }
}

fn admit_fewer(problem: &mut Problem, retries: usize) -> bool {
    let mut removed = false;
    for _ in 0..(1_usize << retries.min(4)) {
        let Some((index, _)) = problem
            .tasks
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                t.kind == ActivityKind::Task
                    && t.protection >= ProtectionTier::Flexible
                    && !exempt(t)
                    && t.deadline.is_none_or(|d| d.kind == DeadlineKind::Soft)
                    && !problem.dependencies.iter().any(|e| e.from == t.id)
            })
            .max_by_key(|(_, t)| {
                (
                    t.release.div_euclid(DAY) > problem.horizon_start.div_euclid(DAY),
                    t.deadline.map_or(Minute::MAX, |d| d.time),
                    t.id,
                )
            })
        else {
            break;
        };
        let task = problem.tasks.remove(index);
        problem.reserved_effort.remove(&task.id);
        problem.dependencies.retain(|edge| edge.to != task.id);
        removed = true;
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Calendar, ContextTag, Deadline, HolisticProfile, TimeWindow};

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
            cognitive_load: 0.9,
            fixed_start: None,
            study_plan: None,
            locked: false,
            kind: ActivityKind::Task,
            protection: ProtectionTier::Committed,
        }
    }

    fn problem(tasks: Vec<Task>, end: Minute) -> Problem {
        Problem {
            horizon_start: 0,
            horizon_end: end,
            tasks,
            calendar: Calendar::new(vec![TimeWindow { start: 0, end }], vec![]),
            dependencies: vec![],
            study_plans: vec![],
            execution_profile: Default::default(),
            holistic: None,
            initial_physiology: None,
            reserved_effort: Default::default(),
        }
    }

    fn config() -> EngineConfig {
        EngineConfig {
            iterations: 0,
            ..EngineConfig::default()
        }
    }

    fn observed(
        id: usize,
        start: Minute,
        end: Minute,
        effort: f64,
        completed: bool,
    ) -> ExecutedInterval {
        ExecutedInterval {
            task_id: Some(TaskId(id)),
            start,
            end,
            effective_effort_done: effort,
            completed,
        }
    }

    #[test]
    fn standard_lifecycle_uses_realized_lags_and_keeps_unobserved_work() {
        let mut p = problem(vec![task(10, 10), task(20, 10), task(30, 10)], 100);
        p.dependencies.push(Dependency {
            from: TaskId(10),
            to: TaskId(20),
            kind: DepKind::FinishToStart,
            min_lag: 10,
            max_lag: Some(12),
        });
        let mut engine = OrdoEngine::new(p, config());
        assert!(engine.plan().unwrap().objective.is_feasible());
        engine
            .record_execution(&[observed(10, 0, 15, 15.0, true)])
            .unwrap();
        assert!(engine.bias_factor() > 1.0);
        assert_eq!(engine.progress(TaskId(10)), Some(15.0));
        let result = engine
            .apply_events_and_replan(
                16,
                &[ScheduleEvent::CalendarBlockAdded(TimeWindow {
                    start: 16,
                    end: 24,
                })],
            )
            .unwrap();
        let start = result.schedule.get(TaskId(20)).unwrap().start().unwrap();
        assert!((25..=27).contains(&start));
        assert!(result.schedule.get(TaskId(10)).is_none());
        assert!(result.schedule.get(TaskId(30)).is_some());
        assert_eq!(engine.suggest_gap_dispatch(16, 24), None);
    }

    #[test]
    fn holistic_lifecycle_conditions_effort_and_reserves_catch_up_sleep() {
        let mut work = task(7, 60);
        work.duration = DurationDist::Pert {
            optimistic: 20,
            likely: 55,
            pessimistic: 100,
        };
        let mut first = task(0, 420);
        first.kind = ActivityKind::Sleep;
        first.protection = ProtectionTier::Essential;
        first.fixed_start = Some(0);
        let mut next = task(1, 420);
        next.kind = ActivityKind::Sleep;
        next.protection = ProtectionTier::Essential;
        next.duration_bounds = Some((420, 540));
        next.release = 900;
        next.deadline = Some(Deadline {
            time: DAY,
            kind: DeadlineKind::Hard,
            tardiness_weight: 0.0,
        });
        let mut p = problem(vec![work, first, next], DAY);
        p.holistic = Some(HolisticProfile::default());
        let mut engine = OrdoEngine::new(p, config());
        assert!(engine.plan().unwrap().objective.is_feasible());
        engine
            .record_execution(&[observed(0, 0, 420, 0.0, true)])
            .unwrap();
        assert!(engine.physiology().sleep_debt_min >= 60.0);
        let forecast = engine
            .planning_problem(420, DAY, false, true, |_| true)
            .unwrap();
        let effort = forecast.reserved_effort[&TaskId(7)];
        assert!(
            forecast
                .tasks
                .iter()
                .find(|task| task.id == TaskId(7))
                .unwrap()
                .remaining_duration()
                > effort
        );
        let next = engine.apply_events_and_replan(420, &[]).unwrap();
        assert!(next.objective.is_feasible());
        assert!(next.schedule.get(TaskId(1)).unwrap().total_duration() >= 480);
        assert_eq!(engine.suggest_gap_dispatch(430, 430), None);
    }

    #[test]
    fn closed_loop_reserves_wall_time_from_observed_effort_and_state() {
        let mut work = task(7, 60);
        work.duration = DurationDist::Pert {
            optimistic: 45,
            likely: 60,
            pessimistic: 75,
        };
        work.split = SplitPolicy::Preemptible {
            min_chunk: 10,
            max_chunk: 90,
            split_penalty: 0.0,
        };
        let mut p = problem(vec![work], DAY);
        p.holistic = Some(HolisticProfile::default());
        p.initial_physiology = Some(PhysiologicalState {
            sleep_debt_min: 420.0,
            ..PhysiologicalState::default()
        });
        let mut engine = OrdoEngine::new(p.clone(), config());
        let forecast = |engine: &OrdoEngine, now| {
            engine
                .planning_problem(now, DAY, false, true, |_| true)
                .unwrap()
        };
        let open = OrdoEngine::new(
            p,
            EngineConfig {
                enable_closed_loop_physiology: false,
                ..config()
            },
        );
        assert!(forecast(&open, 0).reserved_effort.is_empty());
        let closed = forecast(&engine, 0);
        assert_eq!(closed.reserved_effort[&TaskId(7)], 60);
        assert!(closed.tasks[0].remaining_duration() > 60);
        for _ in 0..12 {
            engine.bias.observe(60, 75);
        }
        let biased = forecast(&engine, 0);
        assert!(biased.reserved_effort[&TaskId(7)] > 60);
        assert!(biased.tasks[0].remaining_duration() > closed.tasks[0].remaining_duration());
        engine
            .record_execution(&[observed(7, 0, 60, 60.0, false)])
            .unwrap();
        assert!((1..60).contains(&forecast(&engine, 60).reserved_effort[&TaskId(7)]));
        engine
            .record_execution(&[observed(7, 60, 70, 10.0, true)])
            .unwrap();
        let completed = forecast(&engine, 70);
        assert!(completed.tasks.is_empty());
        assert!(completed.reserved_effort.is_empty());
    }

    #[test]
    fn idle_dispatch_finishes_a_short_tail_without_bypassing_a_dependency() {
        let mut source = task(0, 10);
        source.release = 20;
        let mut target = task(1, 30);
        target.split = SplitPolicy::Preemptible {
            min_chunk: 15,
            max_chunk: 30,
            split_penalty: 0.0,
        };
        let mut p = problem(vec![source, target], 120);
        p.dependencies.push(Dependency {
            from: TaskId(0),
            to: TaskId(1),
            kind: DepKind::FinishToStart,
            min_lag: 5,
            max_lag: None,
        });
        let mut engine = OrdoEngine::new(p, config());
        assert_eq!(engine.suggest_gap_dispatch(0, 10), None);
        engine
            .record_execution(&[
                observed(0, 20, 30, 10.0, true),
                observed(1, 35, 60, 25.0, false),
            ])
            .unwrap();
        assert_eq!(engine.suggest_gap_dispatch(60, 70), Some(TaskId(1)));
    }

    #[test]
    fn observed_work_constrains_the_replan_and_invalid_observations_are_atomic() {
        let mut p = problem(vec![task(0, 30), task(1, 15)], 100);
        p.execution_profile.hard_constraints.max_daily_work_ratio = Some(0.4);
        let mut engine = OrdoEngine::new(p, config());
        assert!(
            engine
                .record_execution(&[
                    observed(0, 0, 30, 30.0, true),
                    observed(1, 29, 30, 1.0, false)
                ])
                .is_err()
        );
        assert_eq!(engine.progress(TaskId(0)), Some(0.0));
        engine
            .record_execution(&[observed(0, 0, 30, 30.0, true)])
            .unwrap();
        assert!(engine.apply_events_and_replan(30, &[]).is_err());
        assert!(engine.schedule().tasks.is_empty());
        assert_eq!(engine.suggest_gap_dispatch(30, 100), None);
    }

    #[test]
    fn elapsed_bookings_are_not_progress_and_empty_problems_remain_usable() {
        let p = problem(vec![task(0, 10)], 100);
        let mut engine = OrdoEngine::new(p, config());
        engine.plan().unwrap();
        let schedule = engine.apply_events_and_replan(25, &[]).unwrap().schedule;
        assert!(schedule.get(TaskId(0)).unwrap().start().unwrap() >= 25);
        assert_eq!(engine.progress(TaskId(0)), Some(0.0));
        let result = engine
            .apply_events_and_replan(25, &[ScheduleEvent::CancelTask(TaskId(0))])
            .unwrap();
        assert!(result.schedule.tasks.is_empty());
        assert_eq!(engine.suggest_gap_dispatch(25, 100), None);
    }
}
