// SPDX-License-Identifier: AGPL-3.0-only

use std::{
    fmt,
    fs::{self, File},
    io::{self, BufReader, Write},
    path::{Path, PathBuf},
};

use ordo::{
    Calendar, Conflict, Dependency, EngineConfig, ExecutedInterval, HardHumanConstraints,
    HolisticProfile, OrdoEngine, Problem, Schedule, ScheduleEvent, Task, TaskId,
    engine::EngineCheckpoint,
    model::{
        ActivityKind, ContextTag, Deadline, DeadlineKind, DepKind, DurationDist,
        HumanExecutionProfile, Minute, ProjectId, ProtectionTier, RecurrenceRule,
        RecurringActivity, SplitPolicy, StudyPlan, StudyPlanId, TimeWindow,
    },
    physiology::PhysiologicalState,
};
use serde::{Deserialize, Serialize};

const DAY: Minute = 1440;
const MAX_DAYS: usize = 366;
const DAILY_NEED_SLOTS: usize = 6 * MAX_DAYS;
const FILE_NAME: &str = "workspace.json";

pub type WorkspaceResult<T> = Result<T, WorkspaceError>;

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkspaceError {
    Invalid {
        message: String,
    },
    Storage {
        message: String,
    },
    Conflict {
        message: String,
        involved_tasks: Vec<TaskId>,
    },
}

impl WorkspaceError {
    pub(crate) fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid {
            message: message.into(),
        }
    }

    fn storage(operation: &str, error: impl fmt::Display) -> Self {
        Self::Storage {
            message: format!("{operation} {FILE_NAME}: {error}"),
        }
    }
}

impl From<Conflict> for WorkspaceError {
    fn from(error: Conflict) -> Self {
        Self::Conflict {
            message: error.message,
            involved_tasks: error.involved_tasks,
        }
    }
}

impl fmt::Display for WorkspaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::Invalid { message }
            | Self::Storage { message }
            | Self::Conflict { message, .. } => message,
        };
        f.write_str(message)
    }
}

impl std::error::Error for WorkspaceError {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Chronotype {
    #[default]
    Default,
    EarlyBird,
    NightOwl,
}

impl Chronotype {
    fn profile(self) -> HolisticProfile {
        match self {
            Self::Default => HolisticProfile::default(),
            Self::EarlyBird => HolisticProfile::early_bird(),
            Self::NightOwl => HolisticProfile::night_owl(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceSettings {
    pub horizon_days: usize,
    pub holistic_enabled: bool,
    pub chronotype: Chronotype,
    pub sustainable_caps: bool,
    pub onboarding_completed: bool,
    pub target_sleep_min: Minute,
    pub min_sleep_min: Minute,
    pub sustainable_focus_cap_min: Minute,
    pub ideal_deep_session_min: Minute,
}

impl Default for WorkspaceSettings {
    fn default() -> Self {
        Self {
            horizon_days: 7,
            holistic_enabled: false,
            chronotype: Chronotype::Default,
            sustainable_caps: false,
            onboarding_completed: false,
            target_sleep_min: 480,
            min_sleep_min: 420,
            sustainable_focus_cap_min: 120,
            ideal_deep_session_min: 75,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    #[serde(default = "default_project_color")]
    pub color: String,
}

fn default_project_color() -> String {
    "#1d4e56".into()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Recurrence {
    pub id: usize,
    #[serde(flatten)]
    pub activity: RecurringActivity,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceStudyPlan {
    pub release: Minute,
    #[serde(default)]
    pub project_id: Option<ProjectId>,
    #[serde(flatten)]
    pub plan: StudyPlan,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Prerequisite {
    pub from: TaskId,
    pub kind: DepKind,
    pub min_lag: Minute,
    pub max_lag: Option<Minute>,
}

#[derive(Clone, Debug, Serialize)]
pub struct WorkspaceState {
    pub projects: Vec<Project>,
    pub tasks: Vec<Task>,
    pub dependencies: Vec<Dependency>,
    pub recurrences: Vec<Recurrence>,
    pub study_plans: Vec<WorkspaceStudyPlan>,
    pub calendar_blocks: Vec<TimeWindow>,
    pub settings: WorkspaceSettings,
    pub now_minute: Minute,
    pub schedule: Schedule,
    pub physiological_state: PhysiologicalState,
    pub bias_factor: f64,
    pub execution_log: Vec<ExecutedInterval>,
    pub generated_tasks: Vec<Task>,
    pub next_id: usize,
    pub calendar_labels: Vec<CalendarLabel>,
    pub last_scheduled_at: Option<Minute>,
    pub progress: Vec<TaskProgress>,
    pub mean_productivity: f64,
    pub circadian_alertness: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct TaskProgress {
    pub id: TaskId,
    pub effort: Minute,
    pub completed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CalendarLabel {
    pub window: TimeWindow,
    pub title: String,
    pub kind: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Workspace {
    projects: Vec<Project>,
    tasks: Vec<Task>,
    dependencies: Vec<Dependency>,
    recurrences: Vec<Recurrence>,
    study_plans: Vec<WorkspaceStudyPlan>,
    calendar_blocks: Vec<TimeWindow>,
    settings: WorkspaceSettings,
    engine: EngineCheckpoint,
    bias_factor: f64,
    execution_log: Vec<ExecutedInterval>,
    next_id: usize,
    #[serde(default)]
    calendar_labels: Vec<CalendarLabel>,
    #[serde(default)]
    last_scheduled_at: Option<Minute>,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            projects: Vec::new(),
            tasks: Vec::new(),
            dependencies: Vec::new(),
            recurrences: Vec::new(),
            study_plans: Vec::new(),
            calendar_blocks: Vec::new(),
            settings: WorkspaceSettings::default(),
            engine: EngineCheckpoint::default(),
            bias_factor: 1.0,
            execution_log: Vec::new(),
            next_id: DAILY_NEED_SLOTS,
            calendar_labels: Vec::new(),
            last_scheduled_at: None,
        }
    }
}

impl Workspace {
    pub fn state(&self) -> WorkspaceState {
        let (generated_tasks, _) = self.materialize(0);
        let progress = self
            .tasks
            .iter()
            .chain(&generated_tasks)
            .map(|task| TaskProgress {
                id: task.id,
                effort: if self.engine.task_completed(task.id) {
                    self.engine
                        .effective_effort(task)
                        .max(task.duration.expected_minutes())
                } else {
                    self.engine.effective_effort(task)
                },
                completed: self.engine.task_completed(task.id),
            })
            .collect();
        let now = self.engine.now_minute;
        let mean_productivity =
            if self.settings.holistic_enabled && !self.engine.schedule.tasks.is_empty() {
                let mut problem = self.engine(now).problem().clone();
                problem.horizon_start = now;
                problem.initial_physiology = Some(self.engine.physiological_state);
                ordo::physiology::evaluate_physiology(&problem, &self.engine.schedule)
                    .mean_task_productivity
            } else {
                0.0
            };
        WorkspaceState {
            projects: self.projects.clone(),
            tasks: self.tasks.clone(),
            dependencies: self.dependencies.clone(),
            recurrences: self.recurrences.clone(),
            study_plans: self.study_plans.clone(),
            calendar_blocks: self.calendar_blocks.clone(),
            settings: self.settings.clone(),
            now_minute: self.engine.now_minute,
            schedule: self.engine.schedule.clone(),
            physiological_state: self.engine.physiological_state,
            bias_factor: self.bias_factor,
            execution_log: self.execution_log.clone(),
            generated_tasks,
            next_id: self.next_id,
            calendar_labels: self.calendar_labels.clone(),
            last_scheduled_at: self.last_scheduled_at,
            progress,
            mean_productivity,
            circadian_alertness: self.profile().circadian_alertness(now.rem_euclid(DAY)),
        }
    }

    fn horizon_end(&self) -> Minute {
        self.settings.horizon_days as Minute * DAY
    }

    fn allocate(&mut self, count: usize) -> WorkspaceResult<usize> {
        let id = self.next_id;
        self.next_id = id
            .checked_add(count)
            .ok_or_else(|| WorkspaceError::invalid("workspace ID space exhausted"))?;
        Ok(id)
    }

    fn invalidate_schedule(&mut self) {
        self.engine.schedule = Schedule::default();
        self.last_scheduled_at = None;
    }

    fn profile(&self) -> HolisticProfile {
        HolisticProfile {
            target_sleep_min: self.settings.target_sleep_min,
            min_sleep_min: self.settings.min_sleep_min,
            ..self.settings.chronotype.profile()
        }
    }

    fn materialize(&self, at: Minute) -> (Vec<Task>, Vec<Dependency>) {
        let mut tasks = Vec::new();
        let mut dependencies = Vec::new();
        if self.settings.holistic_enabled {
            let mut first_id = 0;
            tasks.extend(
                self.profile()
                    .materialize_daily_needs(self.settings.horizon_days, &mut first_id),
            );
        }
        for recurrence in &self.recurrences {
            let mut id = recurrence.id + 1;
            tasks.extend(
                recurrence
                    .activity
                    .materialize(0, self.horizon_end(), &mut id),
            );
        }
        tasks.retain(|task| task.deadline.is_none_or(|deadline| deadline.time > at));
        for entry in &self.study_plans {
            let mut id = entry.plan.id.0 + 1;
            let (mut sessions, edges) = entry.plan.materialize(entry.release, &mut id);
            for task in &mut sessions {
                task.project = entry.project_id;
            }
            tasks.extend(sessions);
            dependencies.extend(edges);
        }
        (tasks, dependencies)
    }

    fn engine(&self, omit_generated_before: Minute) -> OrdoEngine {
        let (mut tasks, mut dependencies) = self.materialize(omit_generated_before);
        tasks.extend(self.tasks.iter().cloned());
        dependencies.extend_from_slice(&self.dependencies);
        let profile = self.profile();
        let problem = Problem {
            horizon_start: 0,
            horizon_end: self.horizon_end(),
            tasks,
            dependencies,
            calendar: Calendar::full_24h_with_circadian(
                self.settings.horizon_days,
                &profile,
                &self.calendar_blocks,
            ),
            study_plans: self
                .study_plans
                .iter()
                .map(|entry| entry.plan.clone())
                .collect(),
            execution_profile: HumanExecutionProfile {
                ideal_deep_session_min: self.settings.ideal_deep_session_min,
                hard_constraints: if self.settings.sustainable_caps {
                    HardHumanConstraints {
                        max_continuous_work_min: Some(self.settings.sustainable_focus_cap_min),
                        ..HardHumanConstraints::sustainable()
                    }
                } else {
                    HardHumanConstraints::default()
                },
                ..HumanExecutionProfile::default()
            },
            holistic: self.settings.holistic_enabled.then_some(profile),
            initial_physiology: None,
            reserved_effort: Default::default(),
        };
        OrdoEngine::resume(problem, EngineConfig::default(), self.engine.clone())
    }

    fn capture(&mut self, engine: OrdoEngine) {
        self.bias_factor = engine.bias_factor();
        self.engine = engine.into_checkpoint();
    }

    pub fn create_project(&mut self, name: String) -> WorkspaceResult<ProjectId> {
        self.create_colored_project(name, default_project_color())
    }

    pub fn create_colored_project(
        &mut self,
        name: String,
        color: String,
    ) -> WorkspaceResult<ProjectId> {
        validate_name(&name)?;
        if color.len() != 7
            || !color.starts_with('#')
            || !color.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
        {
            return Err(WorkspaceError::invalid(
                "project color must be a hexadecimal RGB color",
            ));
        }
        let id = ProjectId(self.allocate(1)?);
        self.projects.push(Project { id, name, color });
        Ok(id)
    }

    pub fn delete_project(&mut self, id: ProjectId) -> WorkspaceResult<()> {
        remove_one(&mut self.projects, |project| project.id == id, "project")?;
        for task in self.tasks.iter_mut().chain(
            self.recurrences
                .iter_mut()
                .map(|entry| &mut entry.activity.template),
        ) {
            if task.project == Some(id) {
                task.project = None;
            }
        }
        self.invalidate_schedule();
        for plan in &mut self.study_plans {
            if plan.project_id == Some(id) {
                plan.project_id = None;
            }
        }
        Ok(())
    }

    pub fn create_task(
        &mut self,
        mut task: Task,
        prerequisites: Vec<Prerequisite>,
    ) -> WorkspaceResult<TaskId> {
        task.id = TaskId(self.next_id);
        self.validate_task(&task)?;
        let edges = self.prerequisites(task.id, prerequisites)?;
        let id = TaskId(self.allocate(1)?);
        self.tasks.push(task);
        self.dependencies.extend(edges);
        self.invalidate_schedule();
        Ok(id)
    }

    pub fn update_task(
        &mut self,
        task: Task,
        prerequisites: Vec<Prerequisite>,
    ) -> WorkspaceResult<()> {
        self.validate_task(&task)?;
        let id = task.id;
        let edges = self.prerequisites(id, prerequisites)?;
        let existing = self
            .tasks
            .iter_mut()
            .find(|task| task.id == id)
            .ok_or_else(|| WorkspaceError::invalid("unknown task ID"))?;
        *existing = task;
        self.dependencies.retain(|edge| edge.to != id);
        self.dependencies.extend(edges);
        self.invalidate_schedule();
        Ok(())
    }

    pub fn set_task_completion(&mut self, id: TaskId, completed: bool) -> WorkspaceResult<()> {
        let task = self
            .tasks
            .iter_mut()
            .find(|task| task.id == id)
            .ok_or_else(|| WorkspaceError::invalid("unknown task ID"))?;
        if !completed {
            task.progress_done = 0;
        }
        self.engine.set_task_completion(id, completed);
        self.invalidate_schedule();
        Ok(())
    }

    pub fn delete_task(&mut self, id: TaskId) -> WorkspaceResult<()> {
        remove_one(&mut self.tasks, |task| task.id == id, "task")?;
        self.dependencies
            .retain(|edge| edge.from != id && edge.to != id);
        self.invalidate_schedule();
        Ok(())
    }

    fn prerequisites(
        &self,
        to: TaskId,
        prerequisites: Vec<Prerequisite>,
    ) -> WorkspaceResult<Vec<Dependency>> {
        prerequisites
            .into_iter()
            .map(|entry| {
                if entry.from == to
                    || !self.tasks.iter().any(|task| task.id == entry.from)
                    || entry.max_lag.is_some_and(|max| max < entry.min_lag)
                {
                    return Err(WorkspaceError::invalid("invalid task prerequisite"));
                }
                Ok(Dependency {
                    from: entry.from,
                    to,
                    kind: entry.kind,
                    min_lag: entry.min_lag,
                    max_lag: entry.max_lag,
                })
            })
            .collect()
    }

    fn validate_task(&self, task: &Task) -> WorkspaceResult<()> {
        validate_name(&task.name)?;
        if task
            .project
            .is_some_and(|id| !self.projects.iter().any(|project| project.id == id))
        {
            return Err(WorkspaceError::invalid("unknown project ID"));
        }
        if task.study_plan.is_some() {
            return Err(WorkspaceError::invalid(
                "study sessions are generated from study plans",
            ));
        }
        let valid_duration = match task.duration {
            DurationDist::Deterministic(minutes) => minutes >= 0,
            DurationDist::Pert {
                optimistic,
                likely,
                pessimistic,
            } => 0 <= optimistic && optimistic <= likely && likely <= pessimistic,
        };
        let valid_split = match task.split {
            SplitPolicy::NonPreemptible => true,
            SplitPolicy::Preemptible {
                min_chunk,
                max_chunk,
                split_penalty,
            } => 0 < min_chunk && min_chunk <= max_chunk && nonnegative(split_penalty),
        };
        if !valid_duration
            || !valid_split
            || task.progress_done < 0
            || task.release < 0
            || task.fixed_start.is_some_and(|time| time < 0)
            || task
                .duration_bounds
                .is_some_and(|(min, max)| min < 0 || max < min)
            || task
                .deadline
                .is_some_and(|due| due.time < 0 || !nonnegative(due.tardiness_weight))
            || !nonnegative(task.priority)
            || !(0.0..=1.0).contains(&task.cognitive_load)
        {
            return Err(WorkspaceError::invalid(
                "invalid task duration, timing, split policy, or weight",
            ));
        }
        Ok(())
    }

    pub fn create_recurrence(&mut self, activity: RecurringActivity) -> WorkspaceResult<usize> {
        self.validate_task(&activity.template)?;
        validate_window(activity.window)?;
        if activity.window.end > DAY
            || matches!(activity.rule, RecurrenceRule::EveryNDays(0))
            || matches!(activity.rule, RecurrenceRule::Weekly { days_mask } if days_mask == 0 || days_mask > 0x7f)
        {
            return Err(WorkspaceError::invalid(
                "invalid recurrence rule or daily window",
            ));
        }
        let id = self.allocate(1 + MAX_DAYS)?;
        self.recurrences.push(Recurrence { id, activity });
        self.invalidate_schedule();
        Ok(id)
    }

    pub fn delete_recurrence(&mut self, id: usize) -> WorkspaceResult<()> {
        remove_one(&mut self.recurrences, |entry| entry.id == id, "recurrence")?;
        self.invalidate_schedule();
        Ok(())
    }

    pub fn create_study_plan(&mut self, plan: StudyPlan) -> WorkspaceResult<StudyPlanId> {
        self.create_project_study_plan(plan, None)
    }

    pub fn create_project_study_plan(
        &mut self,
        mut plan: StudyPlan,
        project_id: Option<ProjectId>,
    ) -> WorkspaceResult<StudyPlanId> {
        validate_name(&plan.name)?;
        if project_id.is_some_and(|id| !self.projects.iter().any(|p| p.id == id)) {
            return Err(WorkspaceError::invalid("unknown project ID"));
        }
        let release = self.engine.now_minute;
        if plan.session_count == 0
            || plan.session_count > MAX_DAYS
            || plan.session_duration <= 0
            || plan.min_spacing < 0
            || plan.max_spacing < plan.min_spacing
            || plan.target_deadline <= release
            || plan.ideal_spacing_minutes.iter().any(|&gap| gap < 0)
        {
            return Err(WorkspaceError::invalid(
                "invalid study session count, duration, spacing, or deadline",
            ));
        }
        plan.id = StudyPlanId(self.allocate(1 + plan.session_count)?);
        let id = plan.id;
        self.study_plans.push(WorkspaceStudyPlan {
            release,
            plan,
            project_id,
        });
        self.invalidate_schedule();
        Ok(id)
    }

    pub fn delete_study_plan(&mut self, id: StudyPlanId) -> WorkspaceResult<()> {
        remove_one(
            &mut self.study_plans,
            |entry| entry.plan.id == id,
            "study plan",
        )?;
        self.invalidate_schedule();
        Ok(())
    }

    pub fn update_settings(&mut self, settings: WorkspaceSettings) -> WorkspaceResult<()> {
        if !(1..=MAX_DAYS).contains(&settings.horizon_days)
            || (settings.horizon_days as Minute) * DAY < self.engine.now_minute
        {
            return Err(WorkspaceError::invalid(
                "horizon must be 1–366 days and include the workspace clock",
            ));
        }
        if !(360..=720).contains(&settings.min_sleep_min)
            || !(settings.min_sleep_min..=720).contains(&settings.target_sleep_min)
            || !(15..=240).contains(&settings.sustainable_focus_cap_min)
            || !(15..=240).contains(&settings.ideal_deep_session_min)
        {
            return Err(WorkspaceError::invalid(
                "invalid sleep or focus preferences",
            ));
        }
        let planning_changed = WorkspaceSettings {
            onboarding_completed: settings.onboarding_completed,
            ..self.settings.clone()
        } != settings;
        self.settings = settings;
        if planning_changed {
            self.invalidate_schedule();
        }
        Ok(())
    }

    pub fn add_calendar_block(&mut self, window: TimeWindow) -> WorkspaceResult<()> {
        validate_window(window)?;
        if self.calendar_blocks.contains(&window) {
            return Err(WorkspaceError::invalid("duplicate calendar block"));
        }
        self.calendar_blocks.push(window);
        self.invalidate_schedule();
        Ok(())
    }

    pub fn remove_calendar_block(&mut self, window: TimeWindow) -> WorkspaceResult<()> {
        remove_one(
            &mut self.calendar_blocks,
            |block| *block == window,
            "calendar block",
        )?;
        self.calendar_labels.retain(|label| label.window != window);
        self.invalidate_schedule();
        Ok(())
    }

    pub fn label_calendar_block(&mut self, label: CalendarLabel) -> WorkspaceResult<()> {
        validate_name(&label.title)?;
        if !matches!(label.kind.as_str(), "Meeting" | "Blocked")
            || !self.calendar_blocks.contains(&label.window)
        {
            return Err(WorkspaceError::invalid("invalid calendar label"));
        }
        self.calendar_labels.push(label);
        Ok(())
    }

    pub fn run_auto_schedule(&mut self) -> WorkspaceResult<Schedule> {
        let mut engine = self.engine(self.engine.now_minute);
        let schedule = engine.plan()?.schedule;
        self.capture(engine);
        self.last_scheduled_at = Some(self.engine.now_minute);
        Ok(schedule)
    }

    pub fn record_execution(&mut self, intervals: Vec<ExecutedInterval>) -> WorkspaceResult<()> {
        let mut engine = self.engine(0);
        engine.record_execution(&intervals)?;
        self.capture(engine);
        self.execution_log.extend(intervals);
        Ok(())
    }

    pub fn advance_clock(&mut self, now: Minute) -> WorkspaceResult<()> {
        if now == self.engine.now_minute {
            return Ok(());
        }
        self.record_execution(vec![ExecutedInterval {
            task_id: None,
            start: self.engine.now_minute,
            end: now,
            effective_effort_done: 0.0,
            completed: false,
        }])
    }

    pub fn record_overrun(&mut self, id: TaskId, extra: Minute) -> WorkspaceResult<()> {
        let task = self
            .tasks
            .iter()
            .find(|task| task.id == id)
            .ok_or_else(|| WorkspaceError::invalid("overrun requires an editable task"))?;
        if extra <= 0 || self.engine.task_completed(id) {
            return Err(WorkspaceError::invalid(
                "overrun requires positive extra effort on an unfinished task",
            ));
        }
        let remaining = task
            .duration
            .expected_minutes()
            .saturating_sub(self.engine.effective_effort(task))
            .max(0);
        let now = self.engine.now_minute;
        self.dynamic_replan(
            now,
            vec![ScheduleEvent::DurationOverrun {
                task_id: id,
                new_remaining: remaining.saturating_add(extra),
            }],
        )?
        .map_err(WorkspaceError::from)?;
        Ok(())
    }

    pub fn dynamic_replan(
        &mut self,
        now_minute: Minute,
        events: Vec<ScheduleEvent>,
    ) -> WorkspaceResult<Result<Schedule, Conflict>> {
        if !(self.engine.now_minute..=self.horizon_end()).contains(&now_minute) {
            return Err(WorkspaceError::invalid(
                "replan time is outside the observable horizon",
            ));
        }
        let mut draft = self.clone();
        for event in &events {
            match event {
                ScheduleEvent::NewTask(task) => {
                    if task.id.0 != draft.next_id {
                        return Err(WorkspaceError::invalid(
                            "new task event must use the next workspace ID",
                        ));
                    }
                    draft.create_task(task.clone(), Vec::new())?;
                }
                ScheduleEvent::CancelTask(id) => draft.delete_task(*id)?,
                ScheduleEvent::CalendarBlockAdded(window) => draft.add_calendar_block(*window)?,
                ScheduleEvent::DurationOverrun { task_id, .. }
                | ScheduleEvent::ProgressUpdate { task_id, .. }
                | ScheduleEvent::DeadlineChanged { task_id, .. } => {
                    let task = draft
                        .tasks
                        .iter()
                        .find(|task| task.id == *task_id)
                        .ok_or_else(|| {
                            WorkspaceError::invalid("event references an unknown editable task")
                        })?;
                    if let ScheduleEvent::DeadlineChanged { new_deadline, .. } = event {
                        draft.validate_task(&Task {
                            deadline: *new_deadline,
                            ..task.clone()
                        })?;
                    }
                }
            }
        }
        let mut engine = self.engine(now_minute);
        let result = engine.apply_events_and_replan(now_minute, &events);
        for task in &mut draft.tasks {
            if let Some(updated) = engine
                .problem()
                .tasks
                .iter()
                .find(|candidate| candidate.id == task.id)
            {
                *task = updated.clone();
            }
        }
        draft.capture(engine);
        draft.last_scheduled_at = result.is_ok().then_some(now_minute);
        *self = draft;
        Ok(result.map(|result| result.schedule))
    }

    pub fn get_gap_dispatch(&self, now_minute: Minute, until_minute: Minute) -> Option<TaskId> {
        self.engine(now_minute)
            .suggest_gap_dispatch(now_minute, until_minute)
    }

    pub fn gap_suggestion(&self) -> Option<GapSuggestion> {
        let now = self.engine.now_minute;
        let engine = self.engine(now);
        let (id, duration) =
            engine.suggest_gap_dispatch_with_duration(now, (now + 60).min(self.horizon_end()))?;
        let task = engine.problem().tasks.iter().find(|t| t.id == id)?;
        let alertness = self.profile().circadian_alertness(now.rem_euclid(DAY));
        Some(GapSuggestion {
            task_id: id,
            task_name: task.name.clone(),
            project_id: task.project,
            recommended_start: now,
            recommended_end: now + duration,
            duration_min: duration,
            cognitive_load: task.cognitive_load,
            fit_score: ((1.0 - (alertness - task.cognitive_load).abs() * 0.45) * 100.0).round()
                as u8,
            reason: "Fits the available gap without displacing booked work or recovery.",
        })
    }

    pub fn load_sample_workspace(&mut self) -> WorkspaceResult<()> {
        self.load_sample_with_settings(None)
    }

    pub fn load_sample_with_settings(
        &mut self,
        settings: Option<WorkspaceSettings>,
    ) -> WorkspaceResult<()> {
        let mut sample = Self::default();
        if let Some(settings) = settings {
            sample.update_settings(settings)?;
        }
        let site = sample.create_project("Portfolio refresh".into())?;
        let reading = sample.create_project("Reading group".into())?;
        let outline = sample.create_task(
            Task {
                project: Some(site),
                duration: DurationDist::Pert {
                    optimistic: 30,
                    likely: 45,
                    pessimistic: 75,
                },
                ..sample_task("Outline the revised homepage", 45)
            },
            Vec::new(),
        )?;
        sample.create_task(
            Task {
                project: Some(site),
                release: DAY + 9 * 60,
                deadline: Some(Deadline {
                    time: 4 * DAY + 17 * 60,
                    kind: DeadlineKind::Hard,
                    tardiness_weight: 1.0,
                }),
                split: SplitPolicy::Preemptible {
                    min_chunk: 30,
                    max_chunk: 60,
                    split_penalty: 1.0,
                },
                ..sample_task("Build the homepage", 120)
            },
            vec![Prerequisite {
                from: outline,
                kind: DepKind::FinishToStart,
                min_lag: 0,
                max_lag: None,
            }],
        )?;
        sample.create_task(
            Task {
                project: Some(reading),
                release: 2 * DAY + 9 * 60,
                ..sample_task("Prepare discussion notes", 45)
            },
            Vec::new(),
        )?;
        sample.create_recurrence(RecurringActivity {
            template: Task {
                kind: ActivityKind::Routine,
                protection: ProtectionTier::Committed,
                cognitive_load: 0.2,
                ..sample_task("Daily review", 15)
            },
            rule: RecurrenceRule::Weekly {
                days_mask: 0b001_1111,
            },
            window: TimeWindow {
                start: 16 * 60,
                end: 17 * 60,
            },
        })?;
        sample.create_study_plan(StudyPlan {
            id: StudyPlanId(0),
            name: "Statistics practice".into(),
            target_deadline: 7 * DAY - 1,
            session_count: 3,
            session_duration: 30,
            ideal_spacing_minutes: vec![DAY; 2],
            min_spacing: DAY / 2,
            max_spacing: 2 * DAY,
        })?;
        sample.add_calendar_block(TimeWindow {
            start: DAY + 12 * 60,
            end: DAY + 13 * 60,
        })?;
        sample.run_auto_schedule()?;
        *self = sample;
        Ok(())
    }

    pub fn reset_workspace(&mut self) {
        *self = Self::default();
    }
}

#[derive(Debug, Serialize)]
pub struct GapSuggestion {
    task_id: TaskId,
    task_name: String,
    project_id: Option<ProjectId>,
    recommended_start: Minute,
    recommended_end: Minute,
    duration_min: Minute,
    cognitive_load: f64,
    fit_score: u8,
    reason: &'static str,
}

fn sample_task(name: &str, duration: Minute) -> Task {
    Task {
        id: TaskId(0),
        name: name.into(),
        project: None,
        context: ContextTag(0),
        duration: DurationDist::Deterministic(duration),
        duration_bounds: None,
        progress_done: 0,
        priority: 1.0,
        release: 9 * 60,
        deadline: None,
        split: SplitPolicy::NonPreemptible,
        cognitive_load: 0.5,
        fixed_start: None,
        study_plan: None,
        locked: false,
        kind: ActivityKind::Task,
        protection: ProtectionTier::Flexible,
    }
}

fn validate_name(name: &str) -> WorkspaceResult<()> {
    if name.trim().is_empty() {
        return Err(WorkspaceError::invalid("name cannot be empty"));
    }
    Ok(())
}

fn validate_window(window: TimeWindow) -> WorkspaceResult<()> {
    if window.start < 0 || window.end <= window.start {
        return Err(WorkspaceError::invalid(
            "calendar window must have a nonnegative start and positive length",
        ));
    }
    Ok(())
}

fn nonnegative(value: f64) -> bool {
    value.is_finite() && value >= 0.0
}

fn remove_one<T>(
    entries: &mut Vec<T>,
    matches: impl FnMut(&T) -> bool,
    entity: &str,
) -> WorkspaceResult<()> {
    let index = entries
        .iter()
        .position(matches)
        .ok_or_else(|| WorkspaceError::invalid(format!("unknown {entity}")))?;
    entries.remove(index);
    Ok(())
}

pub struct WorkspaceStore {
    directory: PathBuf,
    workspace: Workspace,
}

impl WorkspaceStore {
    pub fn open(directory: PathBuf) -> WorkspaceResult<Self> {
        let path = directory.join(FILE_NAME);
        let workspace = match File::open(path) {
            Ok(file) => serde_json::from_reader(BufReader::new(file))
                .map_err(|error| WorkspaceError::storage("decode", error))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Workspace::default(),
            Err(error) => return Err(WorkspaceError::storage("open", error)),
        };
        Ok(Self {
            directory,
            workspace,
        })
    }

    pub fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    pub fn edit<T>(
        &mut self,
        edit: impl FnOnce(&mut Workspace) -> WorkspaceResult<T>,
    ) -> WorkspaceResult<T> {
        let mut draft = self.workspace.clone();
        let result = edit(&mut draft)?;
        save(&self.directory, &draft)?;
        self.workspace = draft;
        Ok(result)
    }
}

fn save(directory: &Path, workspace: &Workspace) -> WorkspaceResult<()> {
    let write = || -> Result<(), Box<dyn std::error::Error>> {
        fs::create_dir_all(directory)?;
        let mut file = tempfile::Builder::new()
            .prefix(".workspace-")
            .suffix(".tmp")
            .tempfile_in(directory)?;
        serde_json::to_writer(file.as_file_mut(), workspace)?;
        file.as_file_mut().write_all(b"\n")?;
        file.as_file().sync_all()?;
        file.persist(directory.join(FILE_NAME))?;
        Ok(())
    };
    write().map_err(|error| WorkspaceError::storage("save", error))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observation(id: TaskId, start: Minute, end: Minute) -> ExecutedInterval {
        ExecutedInterval {
            task_id: Some(id),
            start,
            end,
            effective_effort_done: 27.125,
            completed: true,
        }
    }

    #[test]
    fn atomic_round_trip_replaces_workspace_and_restores_engine_history() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(FILE_NAME);
        let mut store = WorkspaceStore::open(directory.path().into()).unwrap();
        assert!(!path.exists());
        let id = store
            .edit(|workspace| {
                workspace.update_settings(WorkspaceSettings {
                    horizon_days: 1,
                    holistic_enabled: true,
                    chronotype: Chronotype::EarlyBird,
                    onboarding_completed: true,
                    ..WorkspaceSettings::default()
                })?;
                let id =
                    workspace.create_task(sample_task("Task with observed effort", 20), vec![])?;
                workspace.run_auto_schedule()?;
                Ok(id)
            })
            .unwrap();
        let before = fs::read(&path).unwrap();
        let entry = observation(id, 630, 660);
        store
            .edit(|workspace| workspace.record_execution(vec![entry]))
            .unwrap();
        assert_ne!(fs::read(&path).unwrap(), before);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
        let after = store.workspace().state();
        assert!(after.bias_factor > 1.0);
        assert!(after.physiological_state.acute_fatigue > 0.0);

        let mut reopened = WorkspaceStore::open(directory.path().into()).unwrap();
        let restored = reopened.workspace().state();
        assert_eq!(restored.settings, after.settings);
        assert_eq!(restored.now_minute, entry.end);
        assert_eq!(restored.execution_log, vec![entry]);
        assert_eq!(restored.schedule, after.schedule);
        assert_eq!(restored.physiological_state, after.physiological_state);
        assert_eq!(restored.bias_factor, after.bias_factor);
        assert!(
            reopened
                .edit(|workspace| workspace.record_execution(vec![observation(id, 660, 690)]))
                .is_err()
        );
        let replanned = reopened
            .edit(|workspace| workspace.dynamic_replan(660, vec![]))
            .unwrap()
            .unwrap();
        assert!(replanned.get(id).is_none());
    }

    #[test]
    fn failed_rename_does_not_publish_mutation_or_leave_temp_file() {
        let directory = tempfile::tempdir().unwrap();
        let mut store = WorkspaceStore::open(directory.path().into()).unwrap();
        let target = directory.path().join(FILE_NAME);
        fs::create_dir(&target).unwrap();
        assert!(matches!(
            store.edit(|workspace| workspace.create_project("Unsaved project".into())),
            Err(WorkspaceError::Storage { .. })
        ));
        assert!(store.workspace().state().projects.is_empty());
        assert!(target.is_dir());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn malformed_workspace_is_not_replaced_with_defaults() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(FILE_NAME);
        let malformed = b"{not valid";
        fs::write(&path, malformed).unwrap();
        assert!(matches!(
            WorkspaceStore::open(directory.path().into()),
            Err(WorkspaceError::Storage { .. })
        ));
        assert_eq!(fs::read(path).unwrap(), malformed);
    }

    #[test]
    fn crud_for_projects_tasks_recurrences_and_study_plans() {
        let mut workspace = Workspace::default();
        let project = workspace.create_project("Project".into()).unwrap();
        let mut template = Task {
            project: Some(project),
            duration: DurationDist::Pert {
                optimistic: 10,
                likely: 20,
                pessimistic: 30,
            },
            ..sample_task("Design", 20)
        };
        let first = workspace.create_task(template.clone(), vec![]).unwrap();
        let second = workspace
            .create_task(
                sample_task("Review", 15),
                vec![Prerequisite {
                    from: first,
                    kind: DepKind::FinishToStart,
                    min_lag: 5,
                    max_lag: None,
                }],
            )
            .unwrap();
        let recurring_id = workspace
            .create_recurrence(RecurringActivity {
                template: template.clone(),
                rule: RecurrenceRule::Daily,
                window: TimeWindow {
                    start: 100,
                    end: 300,
                },
            })
            .unwrap();
        let study_id = workspace
            .create_study_plan(StudyPlan {
                id: StudyPlanId(0),
                name: "Study".into(),
                target_deadline: 7 * DAY,
                session_count: 2,
                session_duration: 30,
                ideal_spacing_minutes: vec![DAY],
                min_spacing: 300,
                max_spacing: 2 * DAY,
            })
            .unwrap();
        let original_ids: Vec<_> = workspace
            .state()
            .generated_tasks
            .iter()
            .map(|task| task.id)
            .collect();
        assert_eq!(original_ids.len(), 9);
        template.id = first;
        template.name = "Redesign".into();
        workspace.update_task(template, vec![]).unwrap();
        workspace.delete_project(project).unwrap();
        let state = workspace.state();
        assert_eq!(state.tasks[0].name, "Redesign");
        assert_eq!(state.tasks[0].project, None);
        assert_eq!(state.recurrences[0].activity.template.project, None);
        assert_eq!(state.dependencies[0].to, second);

        workspace
            .update_settings(WorkspaceSettings {
                horizon_days: 10,
                ..state.settings
            })
            .unwrap();
        let state = workspace.state();
        assert!(
            original_ids
                .iter()
                .all(|id| state.generated_tasks.iter().any(|task| task.id == *id))
        );
        workspace.delete_task(first).unwrap();
        workspace.delete_recurrence(recurring_id).unwrap();
        workspace.delete_study_plan(study_id).unwrap();
        let state = workspace.state();
        assert!(state.dependencies.is_empty());
        assert!(state.generated_tasks.is_empty());
        assert_eq!(state.tasks[0].id, second);
        assert!(workspace.delete_task(first).is_err());
    }

    #[test]
    fn settings_and_calendar_validate_and_apply() {
        let mut workspace = Workspace::default();
        assert!(
            workspace
                .update_settings(WorkspaceSettings {
                    horizon_days: 0,
                    ..Default::default()
                })
                .is_err()
        );
        workspace
            .update_settings(WorkspaceSettings {
                horizon_days: 1,
                holistic_enabled: true,
                chronotype: Chronotype::NightOwl,
                sustainable_caps: true,
                onboarding_completed: true,
                ..WorkspaceSettings::default()
            })
            .unwrap();
        let window = TimeWindow {
            start: 600,
            end: 650,
        };
        workspace.add_calendar_block(window).unwrap();
        assert!(workspace.add_calendar_block(window).is_err());
        let engine = workspace.engine(0);
        assert_eq!(
            engine.problem().holistic,
            Some(HolisticProfile::night_owl())
        );
        assert_eq!(
            engine.problem().execution_profile.hard_constraints,
            HardHumanConstraints::sustainable()
        );
        assert!(
            !engine
                .problem()
                .calendar
                .is_available(window.start, window.end)
        );
        assert_eq!(workspace.state().generated_tasks.len(), 6);
        workspace.remove_calendar_block(window).unwrap();
        assert!(
            workspace
                .engine(0)
                .problem()
                .calendar
                .is_available(window.start, window.end)
        );
        assert!(workspace.remove_calendar_block(window).is_err());
    }

    #[test]
    fn sample_week_contains_routines_and_spaced_study_sessions_and_can_be_reset() {
        let mut workspace = Workspace::default();
        workspace.create_project("Old project".into()).unwrap();
        workspace.load_sample_workspace().unwrap();
        let sample = workspace.state();
        assert_eq!(sample.settings.horizon_days, 7);
        assert_eq!(sample.projects.len(), 2);
        assert!(
            !sample
                .projects
                .iter()
                .any(|project| project.name == "Old project")
        );
        assert_eq!(sample.tasks.len(), 3);
        assert_eq!(sample.recurrences.len(), 1);
        assert_eq!(sample.study_plans.len(), 1);
        assert_eq!(sample.calendar_blocks.len(), 1);
        assert_eq!(sample.generated_tasks.len(), 8);
        for task in &sample.generated_tasks {
            assert!(sample.schedule.get(task.id).is_some());
        }
        let sessions: Vec<_> = sample
            .generated_tasks
            .iter()
            .filter(|task| task.study_plan.is_some())
            .map(|task| sample.schedule.get(task.id).unwrap())
            .collect();
        for pair in sessions.windows(2) {
            let spacing = pair[1].start().unwrap() - pair[0].end().unwrap();
            assert!((DAY / 2..=2 * DAY).contains(&spacing));
        }
        workspace.reset_workspace();
        let reset = workspace.state();
        assert!(reset.projects.is_empty());
        assert!(reset.schedule.tasks.is_empty());
        assert_eq!(reset.settings, WorkspaceSettings::default());
    }

    #[test]
    fn auto_schedule_respects_calendar_and_finish_to_start_dependency() {
        let mut workspace = Workspace::default();
        let block = TimeWindow { start: 0, end: 600 };
        workspace.add_calendar_block(block).unwrap();
        let first = workspace
            .create_task(sample_task("Outline", 20), vec![])
            .unwrap();
        let second = workspace
            .create_task(
                sample_task("Draft", 30),
                vec![Prerequisite {
                    from: first,
                    kind: DepKind::FinishToStart,
                    min_lag: 10,
                    max_lag: None,
                }],
            )
            .unwrap();
        let schedule = workspace.run_auto_schedule().unwrap();
        let first = schedule.get(first).unwrap();
        let second = schedule.get(second).unwrap();
        assert!(first.start().unwrap() >= block.end);
        assert!(second.start().unwrap() >= first.end().unwrap() + 10);
        assert_eq!(workspace.state().schedule, schedule);
    }

    #[test]
    fn record_execution_rejects_an_invalid_batch_without_recording_the_valid_prefix() {
        let mut workspace = Workspace::default();
        let id = workspace
            .create_task(sample_task("Write notes", 20), vec![])
            .unwrap();
        let valid = observation(id, 540, 570);
        let invalid = observation(id, 569, 575);
        assert!(matches!(
            workspace.record_execution(vec![valid, invalid]),
            Err(WorkspaceError::Conflict { .. })
        ));
        assert_eq!(workspace.state().now_minute, 0);
        assert!(workspace.state().execution_log.is_empty());
        assert_eq!(workspace.state().bias_factor, 1.0);
        workspace.record_execution(vec![valid]).unwrap();
        assert_eq!(workspace.state().now_minute, 570);
        assert_eq!(workspace.state().execution_log, vec![valid]);
        assert!(workspace.state().bias_factor > 1.0);
        assert!(workspace.run_auto_schedule().unwrap().get(id).is_none());
    }

    #[test]
    fn dynamic_replan_applies_events_and_persists_calendar_and_task_edits() {
        let mut workspace = Workspace::default();
        let completed = workspace
            .create_task(sample_task("Read brief", 20), vec![])
            .unwrap();
        let pending = workspace
            .create_task(sample_task("Draft reply", 20), vec![])
            .unwrap();
        workspace.run_auto_schedule().unwrap();
        workspace
            .record_execution(vec![observation(completed, 540, 560)])
            .unwrap();
        let window = TimeWindow {
            start: 560,
            end: 820,
        };
        let added = TaskId(workspace.state().next_id);
        let outcome = workspace
            .dynamic_replan(
                560,
                vec![
                    ScheduleEvent::NewTask(Task {
                        id: added,
                        ..sample_task("Follow up", 15)
                    }),
                    ScheduleEvent::DurationOverrun {
                        task_id: pending,
                        new_remaining: 35,
                    },
                    ScheduleEvent::CalendarBlockAdded(window),
                ],
            )
            .unwrap()
            .unwrap();
        assert!(outcome.get(completed).is_none());
        assert!(outcome.get(added).unwrap().start().unwrap() >= window.end);
        assert!(outcome.get(pending).unwrap().start().unwrap() >= window.end);
        assert_eq!(outcome.get(pending).unwrap().total_duration(), 35);
        assert_eq!(workspace.state().calendar_blocks, vec![window]);
        assert_eq!(
            workspace.state().tasks[1].duration,
            DurationDist::Deterministic(35)
        );
        assert!(workspace.dynamic_replan(559, vec![]).is_err());
        assert_eq!(workspace.state().schedule, outcome);
    }

    #[test]
    fn infeasible_dynamic_replan_records_accepted_disruption_and_clears_stale_plan() {
        let directory = tempfile::tempdir().unwrap();
        let mut store = WorkspaceStore::open(directory.path().into()).unwrap();
        store
            .edit(|workspace| {
                workspace.create_task(
                    Task {
                        protection: ProtectionTier::Committed,
                        ..sample_task("Required work", 20)
                    },
                    vec![],
                )?;
                workspace.run_auto_schedule()
            })
            .unwrap();
        let unavailable = TimeWindow {
            start: 0,
            end: 7 * DAY,
        };
        let result = store
            .edit(|workspace| {
                workspace.dynamic_replan(1, vec![ScheduleEvent::CalendarBlockAdded(unavailable)])
            })
            .unwrap();
        assert!(result.is_err());
        let reopened = WorkspaceStore::open(directory.path().into()).unwrap();
        let state = reopened.workspace().state();
        assert_eq!(state.now_minute, 1);
        assert_eq!(state.calendar_blocks, vec![unavailable]);
        assert!(state.schedule.tasks.is_empty());
    }

    #[test]
    fn gap_dispatch_honors_bookings_calendar_and_observed_completion() {
        let mut workspace = Workspace::default();
        let ready = workspace
            .create_task(sample_task("Draft", 20), vec![])
            .unwrap();
        let window = TimeWindow {
            start: 540,
            end: 550,
        };
        workspace.add_calendar_block(window).unwrap();
        assert_eq!(workspace.get_gap_dispatch(540, 580), None);
        assert_eq!(workspace.get_gap_dispatch(550, 569), None);
        assert_eq!(workspace.get_gap_dispatch(550, 580), Some(ready));
        workspace.run_auto_schedule().unwrap();
        let start = workspace
            .state()
            .schedule
            .get(ready)
            .unwrap()
            .start()
            .unwrap();
        assert_eq!(workspace.get_gap_dispatch(start, start + 60), None);
        workspace
            .record_execution(vec![observation(ready, start, start + 30)])
            .unwrap();
        assert_eq!(workspace.get_gap_dispatch(start + 30, start + 60), None);
    }

    #[test]
    fn desktop_workspace_snapshot_keeps_metadata_and_progress_after_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let mut store = WorkspaceStore::open(directory.path().into()).unwrap();
        assert!(store.workspace().gap_suggestion().is_none());
        let window = TimeWindow {
            start: 60,
            end: 120,
        };
        let id = store
            .edit(|workspace| {
                assert!(
                    workspace
                        .create_colored_project("Invalid".into(), "red".into())
                        .is_err()
                );
                let project = workspace.create_colored_project("Work".into(), "#204050".into())?;
                workspace.add_calendar_block(window)?;
                workspace.label_calendar_block(CalendarLabel {
                    window,
                    title: "Review".into(),
                    kind: "Meeting".into(),
                })?;
                let id = workspace.create_task(
                    Task {
                        project: Some(project),
                        release: 0,
                        ..sample_task("Draft", 20)
                    },
                    vec![],
                )?;
                let suggestion = workspace.gap_suggestion().unwrap();
                assert_eq!(suggestion.task_id, id);
                assert_eq!(suggestion.duration_min, 20);
                workspace.set_task_completion(id, true)?;
                assert!(workspace.gap_suggestion().is_none());
                Ok(id)
            })
            .unwrap();
        let mut reopened = WorkspaceStore::open(directory.path().into()).unwrap();
        let state = serde_json::to_value(reopened.workspace().state()).unwrap();
        assert_eq!(state["projects"][0]["color"], "#204050");
        assert_eq!(state["calendar_labels"][0]["title"], "Review");
        assert_eq!(state["tasks"][0]["duration"]["deterministic"], 20);
        assert_eq!(state["progress"][0]["completed"], true);
        assert_eq!(state["progress"][0]["effort"], 20);
        reopened
            .edit(|workspace| workspace.set_task_completion(id, false))
            .unwrap();
        assert!(!reopened.workspace().state().progress[0].completed);
    }
}
