use crate::model::{
    ActivityKind, Calendar, DeadlineKind, DepKind, HumanExecutionProfile, Minute, Problem,
    ProtectionTier, Schedule, SplitPolicy, Task,
};
use crate::physiology::forecast_timeline;
use crate::propagate::propagate;
use crate::uncertainty::{
    Plan, ProactiveConfig, deadline_risks, deadline_weight, recommended_buffer, span,
};
use std::collections::{BTreeMap, HashSet};

const DAY: Minute = 1440;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ObjectiveWeights {
    /// Prefer a complete on-time work plan over a feasible plan with nominal misses.
    pub protect_work_deadlines: bool,
    /// In an overloaded holistic horizon, minimize the number of missed work deadlines.
    pub maximize_work_deadlines: bool,
    pub weighted_tardiness: f64,
    pub risk_cvar: f64,
    pub context_switch: f64,
    pub energy_loss: f64,
    pub study_spacing: f64,
    pub stability: f64,
    pub makespan: f64,
    pub fatigue: f64,
    pub fragmentation: f64,
    pub workload_balance: f64,
    pub physiological: f64,
}

impl Default for ObjectiveWeights {
    fn default() -> Self {
        // Keep deadline costs in weighted minutes. Scale other costs against
        // a nominal focus session, workday, or calendar day.
        Self {
            protect_work_deadlines: false,
            maximize_work_deadlines: false,
            weighted_tardiness: 1.0,
            risk_cvar: 1.0,
            context_switch: 75.0 / 480.0,
            energy_loss: 1.0 / 480.0,
            study_spacing: 1.0 / DAY as f64,
            stability: 1.0 / 480.0,
            makespan: 1.0 / DAY as f64,
            fatigue: 1.0 / 480.0,
            fragmentation: 1.0 / 480.0,
            workload_balance: 1.0 / 480.0,
            physiological: 1.0 / DAY as f64,
        }
    }
}

impl ObjectiveWeights {
    pub(crate) fn prioritizes_work_deadlines(&self) -> bool {
        self.protect_work_deadlines && valid_weight(self.weighted_tardiness) > 0.0
    }

    /// Normalize by characteristic exposure, then emphasize deadline pressure,
    /// uncertainty, and study work in proportion to their prevalence.
    pub fn calibrate(problem: &Problem) -> Self {
        let bounds = propagate(problem).ok();
        let capacity = availability(problem, problem.horizon_start, problem.horizon_end).max(1.0);
        let ideal = problem.execution_profile.ideal();
        let (mut work, mut cognitive, mut priority_work) = (0.0, 0.0, 0.0);
        let mut deadline_work = 0.0;
        let (mut due_work, mut pressures, mut variance, mut risk_scale) = (0.0, 0.0, 0.0, 0.0);
        let (mut deadline_mass, mut study, mut study_scale) = (0.0, 0.0, 0.0);
        let mut contexts = HashSet::new();
        for (i, task) in problem.tasks.iter().enumerate() {
            let d = task.remaining_duration() as f64;
            if d <= 0.0 {
                continue;
            }
            let load = cognitive_load(task);
            let sigma =
                d / task.duration.expected_minutes().max(1) as f64 * task.duration.std_dev();
            variance += sigma * sigma;
            work += d;
            cognitive += d * load;
            priority_work += d * valid_weight(task.priority);
            contexts.insert((task.project, task.context));
            if let Some(plan) = problem
                .study_plans
                .iter()
                .find(|p| Some(p.id) == task.study_plan)
            {
                study += d;
                let spacing = &plan.ideal_spacing_minutes;
                study_scale += if spacing.is_empty() {
                    plan.min_spacing.max(1) as f64
                } else {
                    spacing
                        .iter()
                        .map(|&minutes| minutes.max(1) as f64)
                        .sum::<f64>()
                        / spacing.len() as f64
                };
            }
            let competes_for_work_deadlines =
                problem.holistic.is_none() || crate::workload::consumes_work(task);
            if competes_for_work_deadlines {
                deadline_work += d;
            }
            if let Some(due) = task.deadline.filter(|_| competes_for_work_deadlines) {
                due_work += d;
                let (es, slack) = bounds.as_ref().map_or(
                    (task.release.max(problem.horizon_start), f64::INFINITY),
                    |p| (p.bounds[i].es, p.bounds[i].slack() as f64),
                );
                let due_slack = (availability(problem, es, due.time) - d).max(0.0);
                pressures += d * d / (d + slack.min(due_slack));
                deadline_mass += d * (valid_weight(task.priority) + deadline_weight(task));
                risk_scale += sigma * risk_weight(task);
            }
        }
        let work = work.max(1.0);
        let due_share = due_work / deadline_work.max(1.0);
        let cognitive_scale = cognitive.max(ideal);
        let days = (span(problem.horizon_start, problem.horizon_end) as f64 / DAY as f64).max(1.0);
        Self {
            protect_work_deadlines: problem.holistic.is_some(),
            maximize_work_deadlines: false,
            weighted_tardiness: if due_work > 0.0 {
                (1.0 + pressures / due_work) * due_share / deadline_mass.max(1.0)
            } else {
                0.0
            },
            risk_cvar: if variance > 0.0 && deadline_mass > 0.0 {
                // One aggregate standard-deviation loss is a meaningful
                // trade-off, even when relative uncertainty is modest.
                due_share / risk_scale.max(variance.sqrt()).max(1.0)
            } else {
                0.0
            },
            context_switch: (1.0 - (contexts.len().max(1) as f64).recip()) * ideal
                / cognitive_scale,
            energy_loss: if problem.holistic.is_none() {
                1.0 / cognitive_scale
            } else {
                0.0
            },
            study_spacing: (study / work) / study_scale.max(1.0),
            stability: 1.0 / priority_work.max(ideal),
            // A personal calendar does not finish when its last activity ends.
            makespan: if problem.holistic.is_none() {
                (work / capacity).min(1.0)
                    / span(problem.horizon_start, problem.horizon_end).max(1) as f64
            } else {
                0.0
            },
            fatigue: if problem.holistic.is_none() {
                1.0 / cognitive_scale
            } else {
                0.0
            },
            fragmentation: 1.0 / work.max(ideal),
            workload_balance: 2.0 / cognitive_scale,
            physiological: problem.holistic.map_or(0.0, |p| {
                1.0 / (days * p.target_sleep_min.max(p.min_sleep_min).max(1) as f64)
            }),
        }
    }

    fn criteria(self) -> [f64; 12] {
        [
            self.weighted_tardiness,
            self.risk_cvar,
            self.context_switch,
            self.energy_loss,
            self.study_spacing,
            self.stability,
            self.makespan,
            self.fatigue,
            self.fragmentation,
            self.workload_balance,
            self.physiological,
            0.0,
        ]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ObjectiveVector {
    pub hard_violations: f64,
    /// A holistic work deadline in this horizon is missed or deferred.
    pub missed_work_deadline: bool,
    pub missed_work_deadlines: usize,
    pub weighted_tardiness: f64,
    /// Deadline-weighted expected positive tardiness from the analytical model.
    pub risk_cvar: f64,
    pub context_switch_cost: f64,
    pub energy_alignment_loss: f64,
    pub study_spacing_loss: f64,
    pub stability_cost: f64,
    pub makespan: f64,
    pub fatigue_cost: f64,
    pub fragmentation_cost: f64,
    pub workload_balance_cost: f64,
    pub physiological_cost: f64,
    /// Expected work minutes lost; shares the physiological objective weight.
    pub productivity_loss: f64,
}

impl ObjectiveVector {
    pub fn evaluate(problem: &Problem, schedule: &Schedule, baseline: Option<&Schedule>) -> Self {
        evaluate(problem, schedule, baseline)
    }

    pub fn is_feasible(&self) -> bool {
        self.hard_violations == 0.0
    }

    /// Feasible scores are in [0, 1); infeasible scores are in [1, 2].
    /// Bounded monotone scaling avoids a finite big-M being defeated by large soft costs.
    pub fn scalarize(&self, weights: &ObjectiveWeights) -> f64 {
        if !self.is_feasible() {
            return 1.0 + compress(violation_cost(self.hard_violations));
        }
        let soft: f64 = self
            .criteria()
            .into_iter()
            .zip(weights.criteria())
            .map(|(value, weight)| {
                if weight.is_finite() && weight > 0.0 {
                    nonnegative_cost(value) * weight
                } else {
                    0.0
                }
            })
            .sum();
        let score = compress(soft).min(f64::from_bits(1.0_f64.to_bits() - 1));
        if weights.maximize_work_deadlines {
            return compress(self.missed_work_deadlines as f64 + 0.5 * score)
                .min(f64::from_bits(1.0_f64.to_bits() - 1));
        }
        if weights.prioritizes_work_deadlines() {
            return (0.5 * score + if self.missed_work_deadline { 0.5 } else { 0.0 })
                .min(f64::from_bits(1.0_f64.to_bits() - 1));
        }
        score
    }

    /// Hard violation magnitude takes
    /// precedence, with Pareto comparison used to break equal-violation ties.
    pub fn dominates(&self, other: &Self) -> bool {
        let hard_a = violation_cost(self.hard_violations);
        let hard_b = violation_cost(other.hard_violations);
        if hard_a != hard_b {
            return hard_a < hard_b;
        }
        let mut strictly_better = false;
        for (a, b) in self.criteria().into_iter().zip(other.criteria()) {
            let (a, b) = (nonnegative_cost(a), nonnegative_cost(b));
            if a > b {
                return false;
            }
            strictly_better |= a < b;
        }
        strictly_better
    }

    fn criteria(self) -> [f64; 12] {
        [
            self.weighted_tardiness,
            self.risk_cvar,
            self.context_switch_cost,
            self.energy_alignment_loss,
            self.study_spacing_loss,
            self.stability_cost,
            self.makespan,
            self.fatigue_cost,
            self.fragmentation_cost,
            self.workload_balance_cost,
            self.physiological_cost + self.productivity_loss,
            self.missed_work_deadlines as f64,
        ]
    }

    pub(crate) fn record_work_deadline(&mut self, missed: bool) {
        self.missed_work_deadline |= missed;
        self.missed_work_deadlines += usize::from(missed);
    }
}

fn violation_cost(value: f64) -> f64 {
    if value < 0.0 {
        f64::INFINITY
    } else {
        nonnegative_cost(value)
    }
}

fn nonnegative_cost(value: f64) -> f64 {
    if value.is_nan() {
        f64::INFINITY
    } else {
        value.max(0.0)
    }
}

fn compress(value: f64) -> f64 {
    if value < 1.0 {
        value / (1.0 + value)
    } else {
        1.0 - (1.0 + value).recip()
    }
}

fn valid_weight(value: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

pub fn evaluate(
    problem: &Problem,
    schedule: &Schedule,
    baseline: Option<&Schedule>,
) -> ObjectiveVector {
    evaluate_with_history(problem, schedule, baseline, None)
}

pub(crate) fn evaluate_with_history(
    problem: &Problem,
    schedule: &Schedule,
    baseline: Option<&Schedule>,
    history: Option<crate::workload::WorkHistory<'_>>,
) -> ObjectiveVector {
    let plan = Plan::new(problem, schedule);
    let baseline = baseline.map(|s| Plan::new(problem, s));
    let mut result = ObjectiveVector::default();
    let mut times = vec![None; problem.tasks.len()];
    let mut timeline = Vec::new();
    let mut last_end = problem.horizon_start;
    result.hard_violations += (problem.tasks.len() - plan.index.len()) as f64;
    result.hard_violations += span(problem.horizon_end, problem.horizon_start).max(0) as f64;

    let mut seen = HashSet::new();
    for entry in &schedule.tasks {
        if !plan.index.contains_key(&entry.task_id) || !seen.insert(entry.task_id) {
            result.hard_violations += 1.0;
        }
        for chunk in &entry.chunks {
            result.hard_violations += span(chunk.end, chunk.start).max(0) as f64;
        }
    }
    for (i, (task, chunks)) in problem.tasks.iter().zip(&plan.chunks).enumerate() {
        result.hard_violations += u8::from(!task.valid_duration_bounds()) as f64;
        let needed = i128::from(task.remaining_duration());
        let actual: i128 = chunks.iter().map(|c| span(c.start, c.end)).sum();
        if chunks.is_empty() && problem.deferrable(task) {
            result.record_work_deadline(misses_work_deadline(problem, task, None));
            if task.kind != ActivityKind::Discretionary {
                let due = task.deadline.filter(|d| d.kind == DeadlineKind::Soft);
                let late = due.map_or(0, |d| span(d.time, problem.horizon_end).max(0));
                result.weighted_tardiness += (late + needed) as f64
                    * (valid_weight(task.priority) + deadline_weight(task)).max(1.0);
            }
        } else {
            result.hard_violations += task.duration_violation(actual) as f64;
            if problem.holistic.is_some()
                && task.protection == ProtectionTier::Essential
                && actual == 0
                && task.remaining_bounds().0 == 0
            {
                result.hard_violations += 1.0;
            }
        }
        match task.split {
            SplitPolicy::NonPreemptible => {
                result.hard_violations += chunks.len().saturating_sub(1) as f64;
            }
            SplitPolicy::Preemptible {
                min_chunk,
                max_chunk,
                ..
            } => {
                for chunk in chunks {
                    let duration = span(chunk.start, chunk.end);
                    if duration > 0 || needed > 0 {
                        result.hard_violations += (i128::from(min_chunk) - duration).max(0) as f64
                            + (duration - i128::from(max_chunk)).max(0) as f64;
                    }
                }
            }
        }
        let Some(first) = chunks.first() else {
            continue;
        };
        result.fragmentation_cost += fragmentation(problem.execution_profile, task, chunks);
        let start = first.start;
        let end = chunks.iter().map(|c| c.end).max().expect("nonempty task");
        result.record_work_deadline(misses_work_deadline(problem, task, Some(end)));
        times[i] = Some((start, end));
        last_end = last_end.max(end);
        result.hard_violations +=
            span(start, problem.horizon_start.max(task.release)).max(0) as f64;
        result.hard_violations += span(problem.horizon_end, end).max(0) as f64;
        if let Some(at) = task.fixed_start {
            result.hard_violations += span(at, start).abs() as f64;
        }
        if let Some(due) = task.deadline {
            let late = span(due.time, end).max(0) as f64;
            if due.kind == DeadlineKind::Hard {
                result.hard_violations += late;
            }
            let soft_weight = if due.kind == DeadlineKind::Soft {
                deadline_weight(task)
            } else {
                0.0
            };
            result.weighted_tardiness += valid_weight(task.priority) * late + soft_weight * late;
        }
        if let Some(first) = baseline.as_ref().and_then(|b| b.chunks[i].first()) {
            result.stability_cost +=
                valid_weight(task.priority) * span(first.start, start).abs() as f64;
        }
        for chunk in chunks {
            let length = span(chunk.start, chunk.end);
            if length == 0 {
                continue;
            }
            result.hard_violations +=
                unavailable_minutes(&problem.calendar, chunk.start, chunk.end) as f64;
            if problem.holistic.is_none() {
                let focus = problem.calendar.average_focus(chunk.start, chunk.end);
                result.energy_alignment_loss +=
                    length as f64 * cognitive_load(task) * (1.0 - focus);
            }
            timeline.push((chunk.start, chunk.end, i));
        }
    }

    for dep in &problem.dependencies {
        let Some((from, to)) = plan.index.get(&dep.from).zip(plan.index.get(&dep.to)) else {
            result.hard_violations += 1.0;
            continue;
        };
        let Some(((s1, f1), (s2, f2))) = times[*from].zip(times[*to]) else {
            continue;
        };
        let lag = match dep.kind {
            DepKind::FinishToStart => span(f1, s2),
            DepKind::StartToStart => span(s1, s2),
            DepKind::FinishToFinish => span(f1, f2),
        };
        result.hard_violations += (i128::from(dep.min_lag) - lag).max(0) as f64;
        if let Some(max) = dep.max_lag {
            result.hard_violations += (lag - i128::from(max)).max(0) as f64;
        }
    }

    timeline.sort_unstable();
    let mut latest_end = None;
    for &(start, end, _) in &timeline {
        if let Some(previous_end) = latest_end {
            result.hard_violations += span(start, end.min(previous_end)).max(0) as f64;
        }
        latest_end = Some(latest_end.map_or(end, |previous_end| previous_end.max(end)));
    }
    let limits = problem.execution_profile.hard_constraints;
    if limits.active() {
        let mut work: Vec<_> = timeline
            .iter()
            .filter_map(|&(s, e, i)| {
                let task = &problem.tasks[i];
                crate::workload::consumes_work(task).then(|| (s, e, crate::workload::exempt(task)))
            })
            .collect();
        let (capacity, prior_excess) = if let Some(history) = history {
            work.extend_from_slice(history.intervals);
            work.sort_unstable();
            (
                history.capacity,
                crate::workload::audit(history.capacity, limits, history.intervals),
            )
        } else {
            (problem, crate::workload::WorkAudit::default())
        };
        let audit = crate::workload::audit(capacity, limits, &work);
        result.hard_violations += audit
            .continuous_excess
            .saturating_sub(prior_excess.continuous_excess)
            as f64
            + audit.daily_excess.saturating_sub(prior_excess.daily_excess) as f64;
    }
    let physiology = problem.holistic.map(|profile| {
        forecast_timeline(
            problem,
            profile,
            &timeline,
            problem.initial_physiology.unwrap_or_default(),
        )
    });
    if let Some(p) = &physiology {
        result.physiological_cost = p.summary.physiological_cost;
        result.productivity_loss = p.summary.productivity_loss;
        result.weighted_tardiness += p.expected_lateness;
        result.hard_violations += p.sleep_shortfall;
    }
    human_execution(problem, &timeline, &mut result);

    result.study_spacing_loss = study_spacing(problem, &times);
    result.risk_cvar = deadline_risks(problem, &plan, &ProactiveConfig::default())
        .into_iter()
        .map(|risk| {
            risk_weight(&problem.tasks[plan.index[&risk.task_id]]) * risk.expected_tardiness
        })
        .sum();
    result.makespan = span(problem.horizon_start, last_end) as f64;
    result
}

pub(crate) fn cognitive_load(task: &Task) -> f64 {
    valid_weight(task.cognitive_load).min(1.0)
}

pub(crate) fn misses_work_deadline(problem: &Problem, task: &Task, end: Option<Minute>) -> bool {
    problem.holistic.is_some()
        && crate::workload::consumes_work(task)
        && task.deadline.is_some_and(|due| {
            due.kind == DeadlineKind::Soft
                && end.map_or(due.time <= problem.horizon_end, |end| end > due.time)
        })
}

pub(crate) fn risk_weight(task: &Task) -> f64 {
    let declared = deadline_weight(task);
    if declared == 0.0 && task.deadline.is_some_and(|d| d.kind == DeadlineKind::Hard) {
        valid_weight(task.priority)
    } else {
        declared
    }
}

pub(crate) fn recovery_reserve(task: &Task, profile: HumanExecutionProfile) -> Minute {
    let fraction =
        task.remaining_duration() as f64 / task.duration.expected_minutes().max(1) as f64;
    let buffer = recommended_buffer(
        &[task.duration],
        ProactiveConfig::default().confidence_level,
    );
    if buffer == 0 || fraction == 0.0 {
        return 0;
    }
    (fraction * buffer as f64 + profile.recovery() * cognitive_load(task)).ceil() as Minute
}

pub(crate) fn recovery_headroom(problem: &Problem, end: Minute, deadline_prefix: bool) -> f64 {
    let capacity = availability(problem, problem.horizon_start, end);
    if capacity <= 0.0 {
        return 0.0;
    }
    let demand = problem
        .tasks
        .iter()
        .filter(|t| {
            !deadline_prefix
                || t.deadline.is_some_and(|due| due.time <= end)
                || t.fixed_start.is_some_and(|start| start < end)
        })
        .map(|t| t.remaining_duration() as f64)
        .sum::<f64>();
    (1.0 - demand / capacity).max(0.0)
}

pub(crate) fn attention_switch(
    profile: HumanExecutionProfile,
    a: &Task,
    b: &Task,
    gap: f64,
) -> f64 {
    if a.context == b.context && a.project == b.project {
        return 0.0;
    }
    (cognitive_load(a) + cognitive_load(b)) * (-gap.max(0.0) / profile.switch_decay()).exp()
}

pub(crate) fn fragmentation(
    profile: HumanExecutionProfile,
    task: &Task,
    chunks: &[crate::model::ScheduledChunk],
) -> f64 {
    let load = cognitive_load(task);
    let min = profile.effective_min(load);
    let duration = task.remaining_duration().max(1);
    let (required, split_penalty) = match task.split {
        SplitPolicy::Preemptible {
            max_chunk,
            split_penalty,
            ..
        } if max_chunk > 0 => (1 + (duration - 1) / max_chunk, valid_weight(split_penalty)),
        _ => (1, 0.0),
    };
    let achievable_min = min.min((duration / required) as f64);
    let count = chunks.iter().filter(|c| c.start < c.end).count();
    let session_cost = |d: f64| {
        let shortfall = (achievable_min - d).max(0.0);
        let excess = (d - profile.unbroken_limit()).max(0.0);
        (0.5 + 0.5 * load) * shortfall * (shortfall / min)
            + load * excess * (excess / profile.ideal())
    };
    let mut cost = 0.0;
    let mut session: Option<(Minute, Minute)> = None;
    for c in chunks.iter().filter(|c| c.start < c.end) {
        if let Some((start, end)) = session {
            if c.start <= end {
                session = Some((start, end.max(c.end)));
                continue;
            }
            cost += session_cost(span(start, end) as f64) + load * min + split_penalty;
        }
        session = Some((c.start, c.end));
    }
    let excess = count.saturating_sub(required as usize) as f64;
    cost + session.map_or(0.0, |(s, e)| session_cost(span(s, e) as f64))
        + excess * (load * min + split_penalty)
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Fatigue {
    level: f64,
    deep: f64,
}

impl Fatigue {
    pub(crate) fn recover(&mut self, profile: HumanExecutionProfile, idle: f64) {
        let decay = (-idle / profile.recovery()).exp2();
        self.level *= decay;
        self.deep *= decay;
    }

    pub(crate) fn work(&mut self, profile: HumanExecutionProfile, minutes: f64, load: f64) -> f64 {
        if load < 0.3 {
            self.recover(profile, minutes * (1.0 - load / 0.3) * 0.5);
            return 0.0;
        }
        let rate = load * load;
        let deep_rate = ((load - 0.3) / 0.7).clamp(0.0, 1.0);
        let first = if deep_rate > 0.0 {
            ((profile.unbroken_limit() - self.deep).max(0.0) / deep_rate).min(minutes)
        } else {
            minutes
        };
        self.deep += minutes * deep_rate;
        let ideal = profile.ideal();
        let mut integrate = |minutes: f64, rate: f64| {
            let from = ((self.level - ideal) / ideal).max(0.0);
            self.level += rate * minutes;
            let to = ((self.level - ideal) / ideal).max(0.0);
            let excess_minutes = ((to - from) * ideal / rate).min(minutes);
            excess_minutes * (from * from + from * to + to * to) / 3.0
        };
        integrate(first, rate) + integrate(minutes - first, rate * (1.0 + deep_rate))
    }
}

fn availability(problem: &Problem, start: Minute, end: Minute) -> f64 {
    let windows = problem.calendar.availability();
    let i = windows.partition_point(|w| w.end <= start);
    windows[i..]
        .iter()
        .take_while(|w| w.start < end)
        .map(|w| span(w.start.max(start), w.end.min(end)).max(0) as f64)
        .sum()
}

pub(crate) fn each_day(
    mut start: Minute,
    end: Minute,
    mut part: impl FnMut(Minute, Minute, Minute),
) {
    while start < end {
        let day = start.div_euclid(DAY);
        let stop = end.min(day.saturating_add(1).saturating_mul(DAY));
        part(day, start, stop);
        start = stop;
    }
}

pub(crate) fn daily_capacity(problem: &Problem, day: Minute) -> f64 {
    availability(
        problem,
        day.saturating_mul(DAY).max(problem.horizon_start),
        day.saturating_add(1)
            .saturating_mul(DAY)
            .min(problem.horizon_end),
    )
}

pub(crate) fn daily_cost(load: f64, capacity: f64, profile: HumanExecutionProfile) -> f64 {
    let excess = (load - capacity * profile.load_target()).max(0.0);
    (load * load + excess * excess) / capacity.max(1.0)
}

fn human_execution(
    problem: &Problem,
    timeline: &[(Minute, Minute, usize)],
    result: &mut ObjectiveVector,
) {
    let profile = problem.execution_profile;
    let legacy_fatigue = problem.holistic.is_none();
    let mut fatigue = Fatigue::default();
    let mut previous: Option<(Minute, usize)> = None;
    let mut daily = BTreeMap::<Minute, f64>::new();
    for &(start, end, i) in timeline {
        let task = &problem.tasks[i];
        if let Some((last_end, last_task)) = previous.filter(|&(e, _)| e <= start) {
            let gap = span(last_end, start) as f64;
            result.context_switch_cost +=
                attention_switch(profile, &problem.tasks[last_task], task, gap);
            if legacy_fatigue {
                fatigue.recover(profile, gap);
            }
        }
        let duration = span(start, end) as f64;
        let restorative = !legacy_fatigue && task.kind == ActivityKind::Recovery;
        let load = if restorative {
            0.0
        } else {
            cognitive_load(task)
        };
        if legacy_fatigue {
            result.fatigue_cost += fatigue.work(profile, duration, load);
        }
        if load > 0.0 {
            each_day(
                start.max(problem.horizon_start),
                end.min(problem.horizon_end),
                |day, s, e| {
                    *daily.entry(day).or_default() += load * span(s, e) as f64;
                },
            );
        }
        previous = Some((end.max(previous.map_or(end, |(e, _)| e)), i));
    }
    if !daily.is_empty() {
        let total_load = daily.values().sum::<f64>();
        let capacity = availability(problem, problem.horizon_start, problem.horizon_end).max(1.0);
        // Capacity-weighted variance includes days with availability but no work.
        result.workload_balance_cost = (daily
            .into_iter()
            .map(|(day, load)| daily_cost(load, daily_capacity(problem, day), profile))
            .sum::<f64>()
            - total_load * total_load / capacity)
            .max(0.0);
    }
}

fn unavailable_minutes(calendar: &Calendar, start: Minute, end: Minute) -> i128 {
    let windows = calendar.availability();
    let i = windows.partition_point(|w| w.end <= start);
    let covered: i128 = windows[i..]
        .iter()
        .take_while(|w| w.start < end)
        .map(|w| span(start.max(w.start), end.min(w.end)))
        .sum();
    span(start, end) - covered
}

fn study_spacing(problem: &Problem, times: &[Option<(Minute, Minute)>]) -> f64 {
    let mut sessions = std::collections::HashMap::<_, Vec<_>>::new();
    for (task, time) in problem.tasks.iter().zip(times) {
        if let Some((id, time)) = task.study_plan.zip(*time) {
            sessions.entry(id).or_default().push(time);
        }
    }
    let mut total = 0.0;
    for plan in &problem.study_plans {
        let Some(sessions) = sessions.get_mut(&plan.id) else {
            continue;
        };
        sessions.sort_unstable();
        for (i, pair) in sessions.windows(2).enumerate() {
            let [(start, end), (next_start, _)] = [pair[0], pair[1]];
            let gap = span(end, next_start);
            if let Some(ideal) = plan
                .ideal_spacing_minutes
                .get(i)
                .or_else(|| plan.ideal_spacing_minutes.last())
            {
                total += (gap - i128::from(*ideal)).abs() as f64;
            }
            total += 10.0 * (i128::from(plan.min_spacing) - gap).max(0) as f64;
            if start.div_euclid(DAY) == next_start.div_euclid(DAY) {
                total += DAY as f64;
            }
        }
    }
    total
}

#[derive(Clone, Debug)]
pub struct ParetoArchive {
    capacity: usize,
    solutions: Vec<(Schedule, ObjectiveVector)>,
}

impl Default for ParetoArchive {
    fn default() -> Self {
        Self::new(32)
    }
}

impl ParetoArchive {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            solutions: Vec::new(),
        }
    }

    /// Return true only if the candidate remains in the bounded archive.
    pub fn try_insert(&mut self, schedule: Schedule, obj: ObjectiveVector) -> bool {
        if self.capacity == 0
            || self
                .solutions
                .iter()
                .any(|(_, o)| *o == obj || o.dominates(&obj))
        {
            return false;
        }
        self.solutions.retain(|(_, o)| !obj.dominates(o));
        let inserted = self.solutions.len();
        self.solutions.push((schedule, obj));
        if self.solutions.len() <= self.capacity {
            return true;
        }
        let removed = most_crowded(&self.solutions);
        self.solutions.remove(removed);
        removed != inserted
    }

    pub fn solutions(&self) -> &[(Schedule, ObjectiveVector)] {
        &self.solutions
    }
}

fn most_crowded(solutions: &[(Schedule, ObjectiveVector)]) -> usize {
    let mut distances = vec![0.0; solutions.len()];
    let values: Vec<_> = solutions
        .iter()
        .map(|(_, obj)| obj.criteria().map(nonnegative_cost))
        .collect();
    let mut order: Vec<_> = (0..solutions.len()).collect();
    for (criterion, _) in values[0].iter().enumerate() {
        let value = |i: usize| values[i][criterion];
        order.sort_unstable_by(|&a, &b| value(a).total_cmp(&value(b)).then(a.cmp(&b)));
        let lo = value(order[0]);
        let hi = value(order[order.len() - 1]);
        if lo == hi {
            continue;
        }
        let normalized = |x: f64| {
            if hi.is_finite() {
                (x - lo) / (hi - lo)
            } else {
                compress(x)
            }
        };
        distances[order[0]] = f64::INFINITY;
        distances[order[order.len() - 1]] = f64::INFINITY;
        for pair in order.windows(3) {
            distances[pair[1]] += normalized(value(pair[2])) - normalized(value(pair[0]));
        }
    }
    (0..distances.len())
        .rev()
        .min_by(|&a, &b| distances[a].total_cmp(&distances[b]))
        .expect("archive overflow is nonempty")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::HolisticProfile;
    use crate::model::{
        ContextTag, Deadline, Dependency, DurationDist, EnergySlot, ScheduledChunk, ScheduledTask,
        StudyPlan, StudyPlanId, Task, TaskId, TimeWindow,
    };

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
            horizon_start: 0,
            horizon_end: 100,
            tasks,
            dependencies: vec![],
            study_plans: vec![],
            execution_profile: Default::default(),
            holistic: None,
            initial_physiology: None,
            reserved_effort: Default::default(),
            calendar: Calendar::new(vec![TimeWindow { start: 0, end: 100 }], vec![]),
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

    #[test]
    fn live_physiology_forecasts_later_completion_without_making_the_plan_infeasible() {
        let mut work = task(0, 60);
        work.cognitive_load = 1.0;
        work.deadline = Some(crate::model::Deadline {
            time: 60,
            kind: DeadlineKind::Soft,
            tardiness_weight: 2.0,
        });
        let mut problem = problem(vec![work]);
        let schedule = schedule(&[(0, 0, 60)]);
        assert_eq!(evaluate(&problem, &schedule, None).weighted_tardiness, 0.0);
        problem.holistic = Some(crate::model::HolisticProfile::default());
        let rested = evaluate(&problem, &schedule, None);
        problem.initial_physiology = Some(crate::physiology::PhysiologicalState {
            sleep_debt_min: 480.0,
            ..Default::default()
        });
        let tired = evaluate(&problem, &schedule, None);
        assert!(tired.weighted_tardiness > rested.weighted_tardiness);
        assert_eq!(tired.hard_violations, 0.0);
        problem.reserved_effort.insert(problem.tasks[0].id, 45);
        let with_reservation = evaluate(&problem, &schedule, None);
        assert_eq!(with_reservation.weighted_tardiness, 0.0);
        assert_eq!(with_reservation.productivity_loss, tired.productivity_loss);
    }

    #[test]
    fn elastic_duration_uses_total_bounds_and_counts_only_outside_minutes() {
        let mut elastic = task(0, 30);
        elastic.duration_bounds = Some((20, 40));
        elastic.progress_done = 5;
        let mut p = problem(vec![elastic]);
        for (duration, penalty) in [
            (0, 15.0),
            (14, 1.0),
            (15, 0.0),
            (29, 0.0),
            (35, 0.0),
            (36, 1.0),
        ] {
            assert_eq!(
                evaluate(&p, &schedule(&[(0, 0, duration)]), None).hard_violations,
                penalty
            );
        }
        p.tasks[0].duration_bounds = Some((40, 20));
        assert!(!evaluate(&p, &schedule(&[(0, 0, 25)]), None).is_feasible());
        assert!(propagate(&p).is_err());
    }

    #[test]
    fn holistic_sleep_floor_and_essential_meals_are_hard() {
        let profile = HolisticProfile::default();
        let mut id = 0;
        let mut p = problem(profile.materialize_daily_needs(1, &mut id));
        p.horizon_end = DAY;
        p.calendar = Calendar::full_24h_with_circadian(1, &profile, &[]);
        p.holistic = Some(profile);
        let rest = [(0, 0, 480), (1, 480, 510), (2, 720, 750), (3, 1050, 1080)];
        assert!(evaluate(&p, &schedule(&rest), None).is_feasible());
        assert!(!evaluate(&p, &schedule(&rest[..3]), None).is_feasible());
        assert!(!evaluate(&p, &Schedule::default(), None).is_feasible());
        p.tasks[0].duration = DurationDist::Deterministic(400);
        let short = schedule(&[(0, 0, 400), rest[1], rest[2], rest[3]]);
        assert_eq!(evaluate(&p, &short, None).hard_violations, 20.0);
    }

    #[test]
    fn holistic_recovery_beats_idle_and_does_not_consume_work_quota() {
        let mut a = task(0, 110);
        a.cognitive_load = 1.0;
        let mut b = a.clone();
        b.id = TaskId(2);
        let mut p = problem(vec![a, b]);
        p.horizon_end = 240;
        p.calendar = Calendar::new(vec![TimeWindow { start: 0, end: 240 }], vec![]);
        p.holistic = Some(HolisticProfile::default());
        p.execution_profile.hard_constraints = crate::model::HardHumanConstraints {
            max_daily_work_ratio: Some(0.92),
            ..crate::model::HardHumanConstraints::sustainable()
        };
        let work = [(0, 0, 110), (2, 130, 240)];
        let idle = evaluate(&p, &schedule(&work), None);
        let mut recovery = task(1, 20);
        recovery.kind = ActivityKind::Recovery;
        p.tasks.push(recovery);
        let with_recovery = evaluate(&p, &schedule(&[work[0], (1, 110, 130), work[1]]), None);
        assert!(with_recovery.is_feasible());
        assert!(with_recovery.productivity_loss < idle.productivity_loss);
        assert_eq!((with_recovery.fatigue_cost, idle.fatigue_cost), (0.0, 0.0));
        assert_eq!(
            (
                with_recovery.energy_alignment_loss,
                idle.energy_alignment_loss
            ),
            (0.0, 0.0)
        );
        p.tasks[2].kind = ActivityKind::Routine;
        p.tasks[2].cognitive_load = 0.5;
        assert!(!evaluate(&p, &schedule(&[work[0], (1, 110, 130), work[1]]), None).is_feasible());
    }

    #[test]
    fn holistic_wind_down_and_sleep_debt_affect_distinct_costs() {
        let mut sleep = task(0, 480);
        sleep.kind = ActivityKind::Sleep;
        let mut deep = task(1, 120);
        deep.cognitive_load = 1.0;
        let mut p = problem(vec![sleep, deep]);
        p.horizon_end = DAY + 600;
        p.calendar = Calendar::new(
            vec![TimeWindow {
                start: 0,
                end: p.horizon_end,
            }],
            vec![],
        );
        p.holistic = Some(HolisticProfile::default());
        let regular = evaluate(&p, &schedule(&[(0, 1320, 1800), (1, 1140, 1260)]), None);
        let crowded = evaluate(&p, &schedule(&[(0, 1320, 1800), (1, 1200, 1320)]), None);
        assert_eq!(
            crowded.physiological_cost - regular.physiological_cost,
            60.0
        );

        p.horizon_end = DAY;
        let rested = evaluate(&p, &schedule(&[(0, 0, 480), (1, 660, 780)]), None);
        p.tasks[0].duration = DurationDist::Deterministic(420);
        let short = evaluate(&p, &schedule(&[(0, 60, 480), (1, 660, 780)]), None);
        assert!(short.is_feasible() && rested.is_feasible());
        assert!(short.productivity_loss > rested.productivity_loss);
        assert!(short.physiological_cost > rested.physiological_cost);
    }

    #[test]
    fn measures_overlap_dependency_hard_deadline_calendar_release_and_fixed_displacement() {
        let mut a = task(3, 10);
        a.release = 3;
        a.fixed_start = Some(4);
        let mut b = task(9, 10);
        b.deadline = Some(Deadline {
            time: 16,
            kind: DeadlineKind::Hard,
            tardiness_weight: 1.0,
        });
        let mut p = problem(vec![a, b]);
        p.calendar = Calendar::new(
            vec![
                TimeWindow { start: 0, end: 10 },
                TimeWindow { start: 12, end: 40 },
            ],
            vec![],
        );
        p.dependencies.push(Dependency {
            from: TaskId(3),
            to: TaskId(9),
            kind: DepKind::FinishToStart,
            min_lag: 3,
            max_lag: None,
        });
        let o = evaluate(&p, &schedule(&[(3, 2, 12), (9, 8, 18)]), None);
        assert!(!o.is_feasible());
        // 4 overlap + 7 FS + 2 hard deadline + 4 unavailable + 1 release + 2 fixed.
        assert_eq!(o.hard_violations, 20.0);
    }

    #[test]
    fn measures_all_soft_criteria_on_a_feasible_plan() {
        let mut a = task(3, 10);
        let mut b = task(9, 10);
        a.cognitive_load = 1.0;
        b.cognitive_load = 0.5;
        b.context = ContextTag(2);
        b.priority = 2.0;
        b.deadline = Some(Deadline {
            time: 25,
            kind: DeadlineKind::Soft,
            tardiness_weight: 3.0,
        });
        a.study_plan = Some(StudyPlanId(1));
        b.study_plan = a.study_plan;
        let mut p = problem(vec![a, b]);
        p.study_plans.push(StudyPlan {
            id: StudyPlanId(1),
            name: "Calculus".into(),
            target_deadline: 100,
            session_count: 2,
            session_duration: 10,
            ideal_spacing_minutes: vec![20],
            min_spacing: 15,
            max_spacing: 60,
        });
        p.calendar = Calendar::new(
            p.calendar.availability().to_vec(),
            vec![
                EnergySlot {
                    start: 0,
                    end: 10,
                    focus: 0.2,
                },
                EnergySlot {
                    start: 20,
                    end: 30,
                    focus: 0.8,
                },
            ],
        );
        let s = schedule(&[(9, 20, 30), (3, 0, 10)]);
        let baseline = schedule(&[(3, 5, 15), (9, 18, 28)]);
        let o = ObjectiveVector::evaluate(&p, &s, Some(&baseline));
        assert!(o.is_feasible());
        assert_eq!(o.weighted_tardiness, 25.0);
        assert_eq!(o.risk_cvar, 15.0);
        assert!((o.context_switch_cost - 1.5 * (-10.0_f64 / 30.0).exp()).abs() < 1e-12);
        assert!((o.energy_alignment_loss - 9.0).abs() < 1e-12);
        assert_eq!(o.study_spacing_loss, 1500.0);
        assert_eq!(o.stability_cost, 9.0);
        assert_eq!(o.makespan, 30.0);
        assert_eq!(evaluate(&p, &s, None).stability_cost, 0.0);
        assert_eq!(
            evaluate(&p, &schedule(&[(9, 0, 10)]), None).hard_violations,
            10.0
        );
    }

    #[test]
    fn scores_preemption_maximum_lags_and_empty_schedules() {
        let mut a = task(1, 8);
        a.split = SplitPolicy::Preemptible {
            min_chunk: 3,
            max_chunk: 5,
            split_penalty: 2.0,
        };
        let mut b = task(2, 4);
        b.context = ContextTag(1);
        let mut p = problem(vec![a, b]);
        p.dependencies.extend([
            Dependency {
                from: TaskId(1),
                to: TaskId(2),
                kind: DepKind::StartToStart,
                min_lag: 0,
                max_lag: Some(3),
            },
            Dependency {
                from: TaskId(2),
                to: TaskId(1),
                kind: DepKind::FinishToFinish,
                min_lag: 0,
                max_lag: Some(3),
            },
        ]);
        let mut s = schedule(&[(1, 0, 4), (2, 4, 8)]);
        s.tasks[0].chunks.push(ScheduledChunk { start: 8, end: 12 });
        let o = evaluate(&p, &s, None);
        assert_eq!(o.hard_violations, 2.0);
        assert_eq!(o.context_switch_cost, 0.0);
        assert!(o.fragmentation_cost >= 2.0);
        assert_eq!(
            evaluate(&problem(vec![]), &Schedule::default(), None),
            ObjectiveVector::default()
        );
    }

    #[test]
    fn scalarization_strictly_prefers_feasibility_even_for_extreme_soft_scores() {
        let weights = ObjectiveWeights::default();
        let feasible = ObjectiveVector {
            risk_cvar: f64::MAX,
            makespan: f64::MAX,
            ..ObjectiveVector::default()
        };
        let infeasible = ObjectiveVector {
            hard_violations: f64::MIN_POSITIVE,
            ..ObjectiveVector::default()
        };
        assert!(feasible.scalarize(&weights) < infeasible.scalarize(&weights));
        assert!(feasible.dominates(&infeasible));
        assert!(ObjectiveVector::default().scalarize(&weights) < feasible.scalarize(&weights));
    }

    #[test]
    fn recovery_and_balanced_sessions_reduce_human_costs() {
        let mut deep = task(1, 180);
        deep.cognitive_load = 1.0;
        deep.split = SplitPolicy::Preemptible {
            min_chunk: 10,
            max_chunk: 180,
            split_penalty: 0.0,
        };
        let mut p = problem(vec![deep]);
        p.horizon_end = 480;
        p.calendar = Calendar::new(vec![TimeWindow { start: 0, end: 480 }], vec![]);
        let plan = |chunks: &[(Minute, Minute)]| Schedule {
            tasks: vec![ScheduledTask {
                task_id: TaskId(1),
                chunks: chunks
                    .iter()
                    .map(|&(start, end)| ScheduledChunk { start, end })
                    .collect(),
            }],
        };
        let marathon = evaluate(&p, &plan(&[(0, 180)]), None);
        let with_break = plan(&[(0, 90), (105, 195)]);
        let recovered = evaluate(&p, &with_break, None);
        let tiny = (0..18).map(|i| (15 * i, 15 * i + 10)).collect::<Vec<_>>();
        let fragmented = evaluate(&p, &plan(&tiny), None);
        assert!(
            [marathon, recovered, fragmented]
                .iter()
                .all(ObjectiveVector::is_feasible)
        );
        assert!(recovered.fatigue_cost < marathon.fatigue_cost);
        assert!(recovered.fragmentation_cost < marathon.fragmentation_cost);
        assert!(recovered.fragmentation_cost < fragmented.fragmentation_cost);
        for half_life in [7.5, 30.0] {
            p.execution_profile.recovery_half_life_min = half_life;
            let o = evaluate(&p, &with_break, None);
            if half_life < 15.0 {
                assert!(o.fatigue_cost < recovered.fatigue_cost);
            } else {
                assert!(o.fatigue_cost > recovered.fatigue_cost);
            }
        }
    }

    #[test]
    fn fatigue_integral_matches_independent_time_step_reference() {
        let profile = HumanExecutionProfile::default();
        let mut fatigue = Fatigue::default();
        let scheduled = [
            (90.0, 1.0),
            (15.0, 0.0),
            (90.0, 1.0),
            (45.0, 0.2),
            (30.0, 0.85),
        ];
        let (mut exposure, mut streak, mut reference, mut actual): (f64, f64, f64, f64) =
            (0.0, 0.0, 0.0, 0.0);
        let step = 0.01;
        for (minutes, load) in scheduled {
            if load == 0.0 {
                fatigue.recover(profile, minutes);
            } else {
                actual += fatigue.work(profile, minutes, load);
            }
            for _ in 0..(minutes / step).round() as usize {
                if load < 0.3 {
                    let recovery = if load == 0.0 {
                        1.0
                    } else {
                        (1.0 - load / 0.3) / 2.0
                    };
                    let remaining = 1.0 - std::f64::consts::LN_2 * step * recovery / 15.0;
                    exposure *= remaining;
                    streak *= remaining;
                } else {
                    let intensity = (load - 0.3) / 0.7;
                    let acceleration = if streak >= 105.0 {
                        1.0 + intensity
                    } else {
                        1.0
                    };
                    exposure += load * load * acceleration * step;
                    streak += intensity * step;
                    reference += ((exposure / 75.0) - 1.0).max(0.0).powi(2) * step;
                }
            }
        }
        assert!(
            (reference - actual).abs() < 0.05,
            "{reference} vs. {actual}"
        );
    }

    #[test]
    fn workload_balance_includes_available_days_without_work() {
        let tasks = (1..=3)
            .map(|i| {
                let mut t = task(i, 75);
                t.cognitive_load = 1.0;
                t
            })
            .collect();
        let mut p = problem(tasks);
        p.horizon_end = 3 * DAY;
        p.calendar = Calendar::new(
            (0..3)
                .map(|d| TimeWindow {
                    start: d * DAY,
                    end: d * DAY + 240,
                })
                .collect(),
            vec![],
        );
        let spread = schedule(&[(1, 0, 75), (2, DAY, DAY + 75), (3, 2 * DAY, 2 * DAY + 75)]);
        let crammed = schedule(&[(1, 0, 75), (2, 75, 150), (3, 150, 225)]);
        let a = evaluate(&p, &spread, None);
        let b = evaluate(&p, &crammed, None);
        assert!(a.is_feasible() && b.is_feasible());
        assert_eq!(a.workload_balance_cost, 0.0);
        assert!(b.workload_balance_cost > a.workload_balance_cost);
        p.execution_profile.daily_load_target_ratio = 0.95;
        assert!(evaluate(&p, &crammed, None).workload_balance_cost < b.workload_balance_cost);
    }

    #[test]
    fn switch_residue_decays_with_break_and_scales_with_load() {
        let mut p = problem(vec![task(1, 20), task(2, 20)]);
        p.tasks[1].context = ContextTag(1);
        for t in &mut p.tasks {
            t.cognitive_load = 1.0;
        }
        let adjacent = schedule(&[(1, 0, 20), (2, 20, 40)]);
        let after_break = schedule(&[(1, 0, 20), (2, 50, 70)]);
        let heavy = evaluate(&p, &adjacent, None).context_switch_cost;
        let recovered = evaluate(&p, &after_break, None).context_switch_cost;
        assert_eq!(heavy, 2.0);
        assert!((recovered - heavy / std::f64::consts::E).abs() < 1e-12);
        for t in &mut p.tasks {
            t.cognitive_load = 0.2;
        }
        assert_eq!(evaluate(&p, &adjacent, None).context_switch_cost, 0.4);
    }

    #[test]
    fn calibrated_holistic_deadline_tier_precedes_soft_costs_but_not_feasibility() {
        let mut work = task(0, 20);
        work.deadline = Some(Deadline {
            time: 30,
            kind: DeadlineKind::Soft,
            tardiness_weight: 1.0,
        });
        let mut p = problem(vec![work]);
        p.holistic = Some(crate::model::HolisticProfile::default());
        let weights = ObjectiveWeights::calibrate(&p);
        let mut on_time = evaluate(&p, &schedule(&[(0, 10, 30)]), None);
        let late = evaluate(&p, &schedule(&[(0, 11, 31)]), None);
        let deferred = evaluate(&p, &Schedule::default(), None);
        assert!(late.is_feasible() && late.missed_work_deadline);
        assert!(deferred.is_feasible() && deferred.missed_work_deadline);
        assert!(on_time.is_feasible() && !on_time.missed_work_deadline);
        assert_eq!(late.missed_work_deadlines, 1);
        assert_eq!(deferred.missed_work_deadlines, 1);
        assert_eq!(on_time.missed_work_deadlines, 0);
        on_time.physiological_cost = f64::MAX;
        assert!(on_time.scalarize(&weights) < late.scalarize(&weights));
        on_time.hard_violations = 1.0;
        assert!(late.scalarize(&weights) < on_time.scalarize(&weights));

        let mut two_misses = late;
        two_misses.record_work_deadline(true);
        let count_policy = ObjectiveWeights {
            maximize_work_deadlines: true,
            ..weights
        };
        let mut expensive = late;
        expensive.physiological_cost = f64::MAX;
        assert!(expensive.scalarize(&count_policy) < two_misses.scalarize(&count_policy));
        assert!(two_misses.scalarize(&count_policy) < on_time.scalarize(&count_policy));

        p.tasks[0].deadline.as_mut().unwrap().time = p.horizon_end + 1;
        assert!(!evaluate(&p, &Schedule::default(), None).missed_work_deadline);

        p.tasks[0].deadline.as_mut().unwrap().kind = DeadlineKind::Hard;
        p.tasks[0].duration = DurationDist::Pert {
            optimistic: 15,
            likely: 20,
            pessimistic: 35,
        };
        assert!(ObjectiveWeights::calibrate(&p).risk_cvar > 0.0);
    }

    #[test]
    fn calibration_adapts_to_deadline_slack_uncertainty_and_study() {
        let mut t = task(1, 20);
        t.deadline = Some(Deadline {
            time: 22,
            kind: DeadlineKind::Soft,
            tardiness_weight: 1.0,
        });
        let mut p = problem(vec![t]);
        let tight = ObjectiveWeights::calibrate(&p);
        p.tasks[0].deadline.as_mut().unwrap().time = 100;
        let loose = ObjectiveWeights::calibrate(&p);
        assert!(tight.weighted_tardiness > loose.weighted_tardiness);
        p.tasks[0].duration = DurationDist::Pert {
            optimistic: 5,
            likely: 15,
            pessimistic: 55,
        };
        let uncertain = ObjectiveWeights::calibrate(&p);
        assert!(uncertain.risk_cvar > loose.risk_cvar);
        let study = ObjectiveWeights::calibrate(&crate::scenarios::university_study_plan());
        assert!(study.study_spacing > loose.study_spacing);
        assert!(
            ObjectiveWeights::calibrate(&problem(vec![]))
                .criteria()
                .iter()
                .all(|v| v.is_finite())
        );
    }

    #[test]
    fn archive_keeps_nondominated_extremes_and_removes_dominated_solutions() {
        let mut archive = ParetoArchive::new(2);
        let obj = |weighted_tardiness, makespan| ObjectiveVector {
            weighted_tardiness,
            makespan,
            ..ObjectiveVector::default()
        };
        let add = |a: &mut ParetoArchive, o| a.try_insert(Schedule::default(), o);
        let fast = obj(10.0, 1.0);
        let punctual = obj(1.0, 10.0);
        assert!(add(&mut archive, fast));
        assert!(add(&mut archive, punctual));
        assert!(!add(&mut archive, punctual));
        assert!(!add(&mut archive, obj(5.0, 5.0)));
        assert!(!add(&mut archive, obj(20.0, 20.0)));
        assert_eq!(
            archive
                .solutions()
                .iter()
                .map(|(_, o)| *o)
                .collect::<Vec<_>>(),
            [fast, punctual]
        );
        let superior = obj(0.0, 0.0);
        assert!(add(&mut archive, superior));
        assert_eq!(archive.solutions(), &[(Schedule::default(), superior)]);
        assert!(!add(&mut ParetoArchive::new(0), superior));
    }
}
