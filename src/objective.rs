use crate::model::{Calendar, DeadlineKind, DepKind, Minute, Problem, Schedule, SplitPolicy};
use crate::uncertainty::{Plan, ProactiveConfig, deadline_risks, deadline_weight, span};
use std::collections::HashSet;

const DAY: Minute = 1440;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ObjectiveWeights {
    pub weighted_tardiness: f64,
    pub risk_cvar: f64,
    pub context_switch: f64,
    pub energy_loss: f64,
    pub study_spacing: f64,
    pub stability: f64,
    pub makespan: f64,
}

impl Default for ObjectiveWeights {
    fn default() -> Self {
        Self {
            weighted_tardiness: 1.0,
            risk_cvar: 1.0,
            context_switch: 5.0,
            energy_loss: 0.25,
            study_spacing: 0.25,
            stability: 0.25,
            makespan: 0.01,
        }
    }
}

impl ObjectiveWeights {
    fn criteria(self) -> [f64; 7] {
        [
            self.weighted_tardiness,
            self.risk_cvar,
            self.context_switch,
            self.energy_loss,
            self.study_spacing,
            self.stability,
            self.makespan,
        ]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ObjectiveVector {
    pub hard_violations: f64,
    pub weighted_tardiness: f64,
    /// Deadline-weighted expected positive tardiness from the analytical model.
    pub risk_cvar: f64,
    pub context_switch_cost: f64,
    pub energy_alignment_loss: f64,
    pub study_spacing_loss: f64,
    pub stability_cost: f64,
    pub makespan: f64,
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
        compress(soft).min(f64::from_bits(1.0_f64.to_bits() - 1))
    }

    /// All seven soft criteria are active. Hard violation magnitude takes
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

    fn criteria(self) -> [f64; 7] {
        [
            self.weighted_tardiness,
            self.risk_cvar,
            self.context_switch_cost,
            self.energy_alignment_loss,
            self.study_spacing_loss,
            self.stability_cost,
            self.makespan,
        ]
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
        let needed = i128::from(task.remaining_duration());
        let actual: i128 = chunks.iter().map(|c| span(c.start, c.end)).sum();
        result.hard_violations += (needed - actual).abs() as f64;
        match task.split {
            SplitPolicy::NonPreemptible => {
                result.hard_violations += chunks.len().saturating_sub(1) as f64;
            }
            SplitPolicy::Preemptible {
                min_chunk,
                max_chunk,
                split_penalty,
            } => {
                result.context_switch_cost +=
                    chunks.len().saturating_sub(1) as f64 * valid_weight(split_penalty);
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
        let start = first.start;
        let end = chunks.iter().map(|c| c.end).max().expect("nonempty task");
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
            let focus = problem.calendar.average_focus(chunk.start, chunk.end);
            result.energy_alignment_loss +=
                length as f64 * valid_weight(task.cognitive_load).min(1.0) * (1.0 - focus);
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
    for pair in timeline.windows(2) {
        let [(prev_start, prev_end, a), (next_start, next_end, b)] = [pair[0], pair[1]];
        if prev_end <= next_start
            && (prev_end - 1).div_euclid(DAY) == next_start.div_euclid(DAY)
            && problem.calendar.is_available(prev_start, next_end)
        {
            let (a, b) = (&problem.tasks[a], &problem.tasks[b]);
            if a.context != b.context || a.project != b.project {
                result.context_switch_cost += 1.0;
            }
        }
    }

    result.study_spacing_loss = study_spacing(problem, &times);
    result.risk_cvar = deadline_risks(problem, &plan, &ProactiveConfig::default())
        .into_iter()
        .map(|risk| {
            deadline_weight(&problem.tasks[plan.index[&risk.task_id]]) * risk.expected_tardiness
        })
        .sum();
    result.makespan = span(problem.horizon_start, last_end) as f64;
    result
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
            progress_done: 0,
            priority: 1.0,
            release: 0,
            deadline: None,
            split: SplitPolicy::NonPreemptible,
            cognitive_load: 0.0,
            fixed_start: None,
            study_plan: None,
            locked: false,
        }
    }

    fn problem(tasks: Vec<Task>) -> Problem {
        Problem {
            horizon_start: 0,
            horizon_end: 100,
            tasks,
            dependencies: vec![],
            study_plans: vec![],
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
        assert_eq!(o.context_switch_cost, 1.0);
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
        assert_eq!(o.context_switch_cost, 4.0);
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
