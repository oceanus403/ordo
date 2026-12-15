use crate::milp::{MilpConfig, solve_milp_window};
use crate::model::{
    ActivityKind, Calendar, DeadlineKind, DepKind, Minute, Problem, ProtectionTier, Schedule,
    ScheduledChunk, ScheduledTask, SplitPolicy, Task, TaskId, TimeWindow,
};
use crate::objective::{
    Fatigue, ObjectiveVector, ObjectiveWeights, ParetoArchive, attention_switch, cognitive_load,
    daily_capacity, daily_cost, each_day, fragmentation, misses_work_deadline, risk_weight,
};
use crate::physiology::forecast_timeline;
use crate::propagate::{Conflict, PropagationResult, TimeBounds, propagate};
use crate::uncertainty::{
    ProactiveConfig, SplitMix64, analytical_deadline_risk, deadline_weight, recommended_buffer,
    span, stream_seed,
};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct SolverConfig {
    pub weights: ObjectiveWeights,
    pub iterations: usize,
    /// Independent ALNS searches, each with up to `iterations` iterations.
    pub parallel_restarts: usize,
    pub time_budget_ms: Option<u64>,
    pub seed: u64,
    pub lahc_history_len: usize,
    pub pareto_archive_limit: usize,
    pub enable_exact_refinement: bool,
    pub baseline: Option<Schedule>,
}

impl Default for SolverConfig {
    fn default() -> Self {
        Self {
            weights: ObjectiveWeights::default(),
            iterations: 600,
            parallel_restarts: 1,
            time_budget_ms: None,
            seed: 0,
            lahc_history_len: 40,
            pareto_archive_limit: 32,
            enable_exact_refinement: true,
            baseline: None,
        }
    }
}

impl SolverConfig {
    pub fn for_problem(problem: &Problem) -> Self {
        Self {
            weights: ObjectiveWeights::calibrate(problem),
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SolveStats {
    pub iterations_run: usize,
    pub elapsed_ms: u64,
    pub initial_scalar: f64,
    pub best_scalar: f64,
    pub destroy_usage: [usize; 5],
    pub repair_usage: [usize; 4],
    pub exact_refinements: usize,
    /// Number of HiGHS fix-and-optimize attempts.
    pub milp_refinements: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SolveResult {
    pub schedule: Schedule,
    pub objective: ObjectiveVector,
    pub pareto_front: Vec<(Schedule, ObjectiveVector)>,
    pub propagation: PropagationResult,
    pub stats: SolveStats,
}

#[derive(Clone, Copy)]
enum Rule<'a> {
    Edf,
    Msf,
    Wspt,
    Atcs,
    Greedy,
    Regret,
    Salvage,
    Critical,
    Split,
    Permutation(&'a [usize]),
}

type Layout = Vec<Option<ScheduledTask>>;
type StartRange = (Minute, Minute);

struct Branch {
    domain: i128,
    task: usize,
    ranges: Vec<StartRange>,
}

#[derive(Clone, Copy)]
struct Link {
    other: usize,
    this_finish: bool,
    other_finish: bool,
    incoming: bool,
    min: Minute,
    max: Option<Minute>,
}

struct Engine<'a> {
    problem: &'a Problem,
    bounds: &'a PropagationResult,
    ids: HashMap<TaskId, usize>,
    links: Vec<Vec<Link>>,
    critical: HashSet<TaskId>,
    baseline: Option<&'a Schedule>,
    base_start: Vec<Option<Minute>>,
    immovable: Vec<bool>,
    protection: Vec<ProtectionTier>,
    mean_duration: f64,
    history: Option<crate::workload::WorkHistory<'a>>,
}

#[derive(Default)]
struct InsertionContext {
    by_start: Vec<(ScheduledChunk, usize)>,
    by_end: Vec<(ScheduledChunk, usize)>,
    daily_load: HashMap<Minute, f64>,
}

pub(crate) fn conflict(message: &str, involved_tasks: Vec<TaskId>) -> Conflict {
    Conflict {
        message: message.into(),
        involved_tasks,
    }
}

impl<'a> Engine<'a> {
    fn new(
        problem: &'a Problem,
        bounds: &'a PropagationResult,
        baseline: Option<&'a Schedule>,
    ) -> Self {
        let ids: HashMap<_, _> = problem
            .tasks
            .iter()
            .enumerate()
            .map(|(i, t)| (t.id, i))
            .collect();
        let mut links = vec![vec![]; problem.tasks.len()];
        for d in &problem.dependencies {
            let (from, to) = (ids[&d.from], ids[&d.to]);
            let from_finish = d.kind != DepKind::StartToStart;
            let to_finish = d.kind == DepKind::FinishToFinish;
            links[from].push(Link {
                other: to,
                this_finish: from_finish,
                other_finish: to_finish,
                incoming: false,
                min: d.min_lag,
                max: d.max_lag,
            });
            links[to].push(Link {
                other: from,
                this_finish: to_finish,
                other_finish: from_finish,
                incoming: true,
                min: d.min_lag,
                max: d.max_lag,
            });
        }
        let mut protection = vec![ProtectionTier::Flexible; problem.tasks.len()];
        if problem.holistic.is_some() {
            let mut pending = Vec::new();
            for (i, task) in problem.tasks.iter().enumerate() {
                protection[i] = task.protection;
                if task.protection < ProtectionTier::Flexible {
                    pending.push(i);
                }
            }
            while let Some(i) = pending.pop() {
                for link in links[i].iter().filter(|l| l.incoming) {
                    if protection[link.other] > protection[i] {
                        protection[link.other] = protection[i];
                        pending.push(link.other);
                    }
                }
            }
        }
        Self {
            history: None,
            problem,
            bounds,
            ids,
            links,
            protection,
            critical: bounds.critical_path.iter().copied().collect(),
            baseline,
            base_start: problem
                .tasks
                .iter()
                .map(|t| {
                    baseline
                        .and_then(|s| s.get(t.id))
                        .and_then(ScheduledTask::start)
                })
                .collect(),
            immovable: problem
                .tasks
                .iter()
                .map(|t| t.locked || t.fixed_start.is_some())
                .collect(),
            mean_duration: (problem
                .tasks
                .iter()
                .map(|t| t.remaining_duration() as f64)
                .sum::<f64>()
                / problem.tasks.len().max(1) as f64)
                .max(1.0),
        }
    }

    fn anchors(&self, weights: &ObjectiveWeights) -> Result<Layout, Conflict> {
        self.anchors_with(weights, None)
    }

    fn anchors_with(
        &self,
        weights: &ObjectiveWeights,
        incumbent: Option<&Schedule>,
    ) -> Result<Layout, Conflict> {
        let mut layout = vec![None; self.problem.tasks.len()];
        let mut pending: Vec<_> = (0..layout.len()).filter(|&i| self.immovable[i]).collect();
        pending.sort_by_key(|&i| {
            let t = &self.problem.tasks[i];
            (
                !t.locked,
                t.split != SplitPolicy::NonPreemptible,
                t.fixed_start,
            )
        });
        for i in pending {
            let t = &self.problem.tasks[i];
            let free = self.free(&layout);
            let Some(bounds) = self.limits(i, &layout, None) else {
                return Err(conflict(
                    "fixed or locked task violates temporal bounds",
                    vec![t.id],
                ));
            };
            let pinned = self
                .baseline
                .and_then(|s| s.get(t.id))
                .or_else(|| incumbent.and_then(|s| s.get(t.id)));
            let placement = if t.locked && pinned.is_some() {
                pinned
                    .filter(|p| valid_placement(t, &free, bounds, p))
                    .cloned()
            } else if t.locked && t.fixed_start.is_none() && t.remaining_duration() != 0 {
                None
            } else {
                pinned
                    .filter(|p| t.fixed_start == p.start() && valid_placement(t, &free, bounds, p))
                    .cloned()
                    .or_else(|| {
                        let context = self.insertion_context(&layout, weights);
                        self.options(i, &layout, &free, bounds, Rule::Greedy)
                            .into_iter()
                            .map(|p| {
                                let score = self.cost(i, &layout, &p, weights, &context);
                                (score, p)
                            })
                            .min_by(|a, b| a.0.total_cmp(&b.0))
                            .map(|(_, p)| p)
                    })
            };
            layout[i] = Some(placement.ok_or_else(|| {
                conflict(
                    "fixed or locked task has no valid reserved placement",
                    vec![t.id],
                )
            })?);
        }
        Ok(layout)
    }

    fn layout(&self, schedule: &Schedule) -> Layout {
        self.problem
            .tasks
            .iter()
            .map(|t| schedule.get(t.id).cloned())
            .collect()
    }

    fn insertion_context(&self, layout: &Layout, weights: &ObjectiveWeights) -> InsertionContext {
        let mut context = InsertionContext::default();
        for (i, p) in layout.iter().enumerate() {
            let load = cognitive_load(&self.problem.tasks[i]);
            for &c in p.iter().flat_map(|p| &p.chunks).filter(|c| c.start < c.end) {
                context.by_start.push((c, i));
                if load > 0.0 && weight(weights.workload_balance) > 0.0 {
                    each_day(c.start, c.end, |day, s, e| {
                        *context.daily_load.entry(day).or_default() += load * span(s, e) as f64;
                    });
                }
            }
        }
        context.by_end.clone_from(&context.by_start);
        context
            .by_start
            .sort_unstable_by_key(|(c, i)| (c.start, *i));
        context.by_end.sort_unstable_by_key(|(c, i)| (c.end, *i));
        context
    }

    fn free(&self, layout: &Layout) -> Calendar {
        let mut calendar = self.problem.calendar.clone();
        for chunk in layout.iter().flatten().flat_map(|s| &s.chunks) {
            calendar.block_window(TimeWindow {
                start: chunk.start,
                end: chunk.end,
            });
        }
        calendar
    }

    fn placement_work(&self, layout: &Layout) -> Vec<crate::workload::Work> {
        let mut work: Vec<_> = layout
            .iter()
            .zip(&self.problem.tasks)
            .flat_map(|(p, task)| {
                p.iter().flat_map(move |p| {
                    p.chunks
                        .iter()
                        .filter(move |_| crate::workload::consumes_work(task))
                        .map(move |c| (c.start, c.end, crate::workload::exempt(task)))
                })
            })
            .collect();
        if let Some(history) = self.history {
            work.extend_from_slice(history.intervals);
        }
        work.sort_unstable();
        work
    }

    fn workload_allows(&self, work: &[crate::workload::Work], candidate: &ScheduledTask) -> bool {
        let mut combined = work.to_vec();
        combined.extend(candidate.chunks.iter().map(|c| (c.start, c.end, false)));
        combined.sort_unstable();
        let limits = self.problem.execution_profile.hard_constraints;
        let capacity = self.history.map_or(self.problem, |h| h.capacity);
        let audit = crate::workload::audit(capacity, limits, &combined);
        let prior = self
            .history
            .map_or_else(crate::workload::WorkAudit::default, |h| {
                crate::workload::audit(capacity, limits, h.intervals)
            });
        audit.continuous_excess <= prior.continuous_excess
            && audit.daily_excess <= prior.daily_excess
    }

    fn limits(&self, i: usize, layout: &Layout, floor: Option<Minute>) -> Option<TimeBounds> {
        let b = self.bounds.bounds[i];
        let (mut es, mut ls, mut ef, mut lf) = (
            i128::from(b.es),
            i128::from(b.ls),
            i128::from(b.ef),
            i128::from(b.lf),
        );
        if let Some(floor) = floor {
            es = es.max(i128::from(floor));
        }
        for link in &self.links[i] {
            let Some(other) = &layout[link.other] else {
                continue;
            };
            let at = if link.other_finish {
                other.end()?
            } else {
                other.start()?
            };
            let at = i128::from(at);
            let (lo, hi) = if link.this_finish {
                (&mut ef, &mut lf)
            } else {
                (&mut es, &mut ls)
            };
            if link.incoming {
                *lo = (*lo).max(at + i128::from(link.min));
                if let Some(max) = link.max {
                    *hi = (*hi).min(at + i128::from(max));
                }
            } else {
                *hi = (*hi).min(at - i128::from(link.min));
                if let Some(max) = link.max {
                    *lo = (*lo).max(at - i128::from(max));
                }
            }
        }
        if es > ls || ef > lf {
            return None;
        }
        Some(TimeBounds {
            es: es as Minute,
            ls: ls as Minute,
            ef: ef as Minute,
            lf: lf as Minute,
        })
    }

    fn options(
        &self,
        i: usize,
        layout: &Layout,
        free: &Calendar,
        b: TimeBounds,
        rule: Rule<'_>,
    ) -> Vec<ScheduledTask> {
        let task = &self.problem.tasks[i];
        let (min, max) = task.remaining_bounds();
        if min == max {
            return self.options_for_duration(i, layout, free, b, rule, min);
        }
        let mut durations = vec![min, max, task.remaining_duration(), min + (max - min) / 2];
        if task.split == SplitPolicy::NonPreemptible {
            durations.extend(free.availability().iter().filter_map(|w| {
                let available = w.end.min(b.lf).saturating_sub(w.start.max(b.es));
                (available >= min).then_some(available.min(max))
            }));
        }
        durations.sort_unstable();
        durations.dedup();
        durations
            .into_iter()
            .flat_map(|duration| self.options_for_duration(i, layout, free, b, rule, duration))
            .collect()
    }

    fn options_for_duration(
        &self,
        i: usize,
        layout: &Layout,
        free: &Calendar,
        b: TimeBounds,
        rule: Rule<'_>,
        dur: Minute,
    ) -> Vec<ScheduledTask> {
        let task = &self.problem.tasks[i];
        if task.release > b.lf {
            return Vec::new();
        }
        let rich = !rule.earliest();
        let profile = self.problem.execution_profile;
        let recovery = profile.recovery().ceil() as Minute;
        let mut starts = vec![
            i128::from(b.es),
            i128::from(b.ls),
            i128::from(b.ef) - i128::from(dur),
        ];
        if rich {
            if let Some(base) = self.base_start[i] {
                starts.push(i128::from(base));
            }
            if let Some(deadline) = task.deadline {
                let latest = i128::from(deadline.time) - i128::from(dur);
                starts.push(latest);
                let buffer = recommended_buffer(
                    &[task.duration],
                    ProactiveConfig::default().confidence_level,
                );
                if buffer > 0 {
                    starts.push(latest - i128::from(buffer));
                }
            }
            if cognitive_load(task) >= 0.3 {
                for window in free
                    .availability()
                    .iter()
                    .filter(|w| b.es < w.end && w.start <= b.ls)
                {
                    starts.push(i128::from(window.start) + i128::from(recovery));
                }
            }
            for slot in self.problem.calendar.energy_slots() {
                for boundary in [slot.start, slot.end] {
                    starts.extend([i128::from(boundary), i128::from(boundary) - i128::from(dur)]);
                }
            }
            if let Some(p) = self.problem.holistic {
                if matches!(task.kind, ActivityKind::Meal | ActivityKind::Sleep) {
                    let gap = i128::from(p.max_meal_gap_min.max(1));
                    for (other, placement) in self.problem.tasks.iter().zip(layout) {
                        if matches!(other.kind, ActivityKind::Meal | ActivityKind::Sleep)
                            && let Some(placement) = placement
                        {
                            let (start, end) = times(placement);
                            starts.extend([
                                i128::from(end) + gap,
                                i128::from(start) - gap - i128::from(dur),
                            ]);
                        }
                    }
                }
                if task.kind == ActivityKind::Sleep {
                    each_day(b.es, b.ls.saturating_add(1), |day, _, _| {
                        for at in [p.bedtime_window.0, p.bedtime_midpoint(), p.bedtime_window.1] {
                            starts.push(i128::from(day) * 1440 + i128::from(at.rem_euclid(1440)));
                        }
                    });
                } else if task.kind == ActivityKind::Task && cognitive_load(task) >= 0.5 {
                    each_day(b.es, b.ls.saturating_add(1), |day, _, _| {
                        starts.push(
                            i128::from(day) * 1440
                                + i128::from(p.chronotype_peak_min.rem_euclid(1440))
                                - i128::from(dur / 2),
                        );
                    });
                    for (other, placement) in self.problem.tasks.iter().zip(layout) {
                        if other.kind == ActivityKind::Sleep
                            && let Some(at) = placement.as_ref().and_then(ScheduledTask::start)
                        {
                            starts.push(
                                i128::from(at)
                                    - i128::from(p.pre_sleep_wind_down_min.max(0))
                                    - i128::from(dur),
                            );
                        }
                    }
                }
            }
            if let Some(plan) = self
                .problem
                .study_plans
                .iter()
                .find(|p| Some(p.id) == task.study_plan)
            {
                for (other, placement) in self.problem.tasks.iter().zip(layout) {
                    if other.study_plan != task.study_plan {
                        continue;
                    }
                    if let Some(p) = placement {
                        for gap in plan
                            .ideal_spacing_minutes
                            .iter()
                            .copied()
                            .chain([plan.min_spacing])
                        {
                            starts.push(
                                i128::from(p.end().expect("placement has chunks"))
                                    + i128::from(gap),
                            );
                            starts.push(
                                i128::from(p.start().expect("placement has chunks"))
                                    - i128::from(gap)
                                    - i128::from(dur),
                            );
                        }
                    }
                }
            }
        }
        starts.sort_unstable();
        starts.dedup();
        let mut result = Vec::new();
        let workload = (profile.hard_constraints.active()
            && crate::workload::consumes_work(task)
            && !crate::workload::exempt(task))
        .then(|| self.placement_work(layout));
        let mut add = |chunks: Vec<ScheduledChunk>| {
            let candidate = ScheduledTask {
                task_id: task.id,
                chunks,
            };
            if valid_placement(task, free, b, &candidate)
                && workload
                    .as_ref()
                    .is_none_or(|work| self.workload_allows(work, &candidate))
                && !result.contains(&candidate)
            {
                result.push(candidate);
            }
        };
        if let Some(work) = &workload
            && dur > 0
        {
            let minimum = match task.split {
                SplitPolicy::NonPreemptible => dur,
                SplitPolicy::Preemptible { min_chunk, .. } => min_chunk,
            };
            for reverse in [false, true] {
                let paced = crate::workload::slots_with_capacity(
                    self.problem,
                    self.history.map_or(self.problem, |h| h.capacity),
                    free,
                    work,
                    TimeWindow {
                        start: b.es,
                        end: b.lf,
                    },
                    minimum,
                    reverse,
                );
                match task.split {
                    SplitPolicy::NonPreemptible => {
                        for (lo, hi) in start_ranges(&paced, b, dur) {
                            if !rich && (reverse || lo != hi) {
                                let start = if reverse { hi } else { lo };
                                add(vec![ScheduledChunk {
                                    start,
                                    end: start + dur,
                                }]);
                            } else {
                                for start in [lo, hi] {
                                    add(vec![ScheduledChunk {
                                        start,
                                        end: start + dur,
                                    }]);
                                }
                            }
                            if !rich {
                                break;
                            }
                        }
                    }
                    SplitPolicy::Preemptible {
                        min_chunk,
                        max_chunk,
                        ..
                    } => {
                        for after in [b.es, b.ef.saturating_sub(dur).max(b.es)] {
                            if let Some(windows) =
                                paced.earliest_preemptible_finish(after, dur, min_chunk, max_chunk)
                            {
                                add(windows.into_iter().map(to_chunk).collect());
                            }
                        }
                    }
                }
            }
        }
        if dur == 0 || task.split == SplitPolicy::NonPreemptible {
            for (lo, hi) in start_ranges(free, b, dur) {
                add(vec![ScheduledChunk {
                    start: lo,
                    end: lo + dur,
                }]);
                if !rich {
                    break;
                }
                add(vec![ScheduledChunk {
                    start: hi,
                    end: hi + dur,
                }]);
                let first = starts.partition_point(|&a| a <= i128::from(lo));
                for &anchor in starts[first..].iter().take_while(|&&a| a < i128::from(hi)) {
                    let start = anchor as Minute;
                    add(vec![ScheduledChunk {
                        start,
                        end: start + dur,
                    }]);
                }
            }
        } else if let SplitPolicy::Preemptible {
            min_chunk,
            max_chunk,
            ..
        } = task.split
        {
            let windows: Vec<_> = free
                .availability()
                .iter()
                .filter_map(|w| {
                    let (start, end) = (w.start.max(b.es), w.end.min(b.lf));
                    (start < end).then_some(TimeWindow { start, end })
                })
                .collect();
            let clipped = Calendar::new(windows.clone(), vec![]);
            if rich {
                starts.extend(windows.iter().flat_map(|w| {
                    [
                        i128::from(w.start),
                        i128::from(w.end) - i128::from(min_chunk),
                    ]
                }));
            }
            starts.retain(|&a| a <= i128::from(b.ls));
            starts.sort_unstable();
            starts.dedup();
            for &after in &starts {
                let after = after.max(i128::from(b.es)) as Minute;
                if let Some(w) =
                    clipped.earliest_preemptible_finish(after, dur, min_chunk, max_chunk)
                {
                    add(w.into_iter().map(to_chunk).collect());
                }
            }
            if rich
                && min_chunk > 0
                && max_chunk >= min_chunk
                && cognitive_load(task) >= 0.3
                && dur as f64 > profile.unbroken_limit()
            {
                let least = 1 + (dur - 1) / max_chunk;
                let most = dur / min_chunk;
                if most >= least.max(2) {
                    let preferred = (dur as f64 / profile.ideal()).round() as Minute;
                    let count = preferred.clamp(least.max(2), most);
                    let (size, extra) = (dur / count, dur % count);
                    for window in &windows {
                        if window.start > b.ls {
                            break;
                        }
                        let mut after = window.start;
                        let mut sessions = Vec::new();
                        for k in 0..count {
                            let length = size + Minute::from(k < extra);
                            let Some(start) = clipped.earliest_fit(after, length) else {
                                break;
                            };
                            let end = start + length;
                            sessions.push(ScheduledChunk { start, end });
                            after = end.saturating_add(recovery);
                        }
                        if sessions.len() as i128 == i128::from(count) {
                            add(sessions);
                        }
                    }
                }
            }
            if dur >= min_chunk && dur <= max_chunk {
                for (lo, hi) in start_ranges(free, b, dur) {
                    let preferred = if rich { hi } else { lo };
                    for start in [lo, preferred] {
                        add(vec![ScheduledChunk {
                            start,
                            end: start + dur,
                        }]);
                    }
                    if rich {
                        let first = starts.partition_point(|&a| a <= i128::from(lo));
                        for &anchor in starts[first..].iter().take_while(|&&a| a < i128::from(hi)) {
                            let start = anchor as Minute;
                            add(vec![ScheduledChunk {
                                start,
                                end: start + dur,
                            }]);
                        }
                    }
                }
            }
            let pivot = i128::from(b.es) + i128::from(b.lf);
            let mirror = |time| (pivot - i128::from(time)) as Minute;
            let reverse = Calendar::new(
                windows
                    .iter()
                    .map(|w| TimeWindow {
                        start: mirror(w.end),
                        end: mirror(w.start),
                    })
                    .collect(),
                vec![],
            );
            for before in [b.lf, b.ef.max(b.es)] {
                if let Some(w) =
                    reverse.earliest_preemptible_finish(mirror(before), dur, min_chunk, max_chunk)
                {
                    add(w
                        .into_iter()
                        .rev()
                        .map(|w| ScheduledChunk {
                            start: mirror(w.end),
                            end: mirror(w.start),
                        })
                        .collect());
                }
            }
        }
        result
    }

    fn cost(
        &self,
        i: usize,
        layout: &Layout,
        placement: &ScheduledTask,
        weights: &ObjectiveWeights,
        context: &InsertionContext,
    ) -> f64 {
        let t = &self.problem.tasks[i];
        let (start, end) = times(placement);
        let (tardiness, risk) = t.deadline.map_or((0.0, 0.0), |d| {
            let late = span(d.time, end) as f64;
            let sd = t.duration.std_dev();
            let risk = if late >= 0.0 {
                late + 0.4 * sd
            } else {
                sd * (late / sd.max(1e-9)).exp() * 0.4
            };
            (tardy(t, end), risk_weight(t) * risk)
        });
        let profile = self.problem.execution_profile;
        let load = cognitive_load(t);
        let mut switches = 0.0;
        let mut fatigue_cost = 0.0;
        let mut daily = Vec::<(Minute, f64)>::new();
        if load > 0.0 && weight(weights.workload_balance) > 0.0 {
            for c in &placement.chunks {
                each_day(c.start, c.end, |day, s, e| {
                    let added = load * span(s, e) as f64;
                    if let Some(last) = daily.last_mut().filter(|last| last.0 == day) {
                        last.1 += added;
                    } else {
                        daily.push((day, added));
                    }
                });
            }
        }
        for (k, piece) in placement.chunks.iter().enumerate() {
            if piece.start >= piece.end {
                continue;
            }
            let prev_index = context
                .by_end
                .partition_point(|(c, _)| c.end <= piece.start);
            let prev = prev_index.checked_sub(1).map(|p| context.by_end[p]);
            let next_index = context
                .by_start
                .partition_point(|(c, _)| c.start < piece.end);
            let next = context.by_start.get(next_index).copied();
            let own_prev = k.checked_sub(1).map(|p| placement.chunks[p]);
            let own_next = placement.chunks.get(k + 1);
            let prev_is_own = own_prev.is_some_and(|own| prev.is_none_or(|(p, _)| own.end > p.end));
            let next_is_own =
                own_next.is_some_and(|own| next.is_none_or(|(p, _)| own.start < p.start));
            let switch = |a, b, end, start| {
                attention_switch(
                    profile,
                    &self.problem.tasks[a],
                    &self.problem.tasks[b],
                    span(end, start) as f64,
                )
            };
            if let Some((prev, j)) = prev.filter(|_| !prev_is_own) {
                switches += switch(j, i, prev.end, piece.start);
                if let Some((next, k)) = next {
                    switches -= switch(j, k, prev.end, next.start);
                }
            }
            if let Some((next, j)) = next.filter(|_| !next_is_own) {
                switches += switch(i, j, piece.end, next.start);
            }
            let prev = if prev_is_own {
                own_prev.map(|c| (c, i))
            } else {
                prev
            };
            if self.problem.holistic.is_none() && weight(weights.fatigue) > 0.0 {
                let mut before = Fatigue::default();
                if let Some((prev, j)) = prev {
                    before.work(
                        profile,
                        span(prev.start, prev.end) as f64,
                        cognitive_load(&self.problem.tasks[j]),
                    );
                    before.recover(profile, span(prev.end, piece.start) as f64);
                }
                let mut after = before;
                fatigue_cost += after.work(profile, span(piece.start, piece.end) as f64, load);
                if let Some((next, j)) = next.filter(|_| !next_is_own) {
                    before.recover(profile, span(piece.start, next.start) as f64);
                    after.recover(profile, span(piece.end, next.start) as f64);
                    let next_load = cognitive_load(&self.problem.tasks[j]);
                    let next_minutes = span(next.start, next.end) as f64;
                    fatigue_cost += after.work(profile, next_minutes, next_load)
                        - before.work(profile, next_minutes, next_load);
                }
            }
        }
        let workload = daily
            .into_iter()
            .map(|(day, added)| {
                let existing = context.daily_load.get(&day).copied().unwrap_or(0.0);
                let capacity = daily_capacity(self.problem, day);
                daily_cost(existing + added, capacity, profile)
                    - daily_cost(existing, capacity, profile)
            })
            .sum::<f64>();
        let study = self
            .problem
            .study_plans
            .iter()
            .find(|p| Some(p.id) == t.study_plan)
            .map_or(0.0, |plan| {
                let mut ordered: Vec<_> = layout
                    .iter()
                    .zip(&self.problem.tasks)
                    .filter_map(|(s, other)| {
                        (other.study_plan == t.study_plan)
                            .then_some(s.as_ref())
                            .flatten()
                            .map(times)
                    })
                    .collect();
                ordered.push((start, end));
                ordered.sort_unstable();
                ordered
                    .windows(2)
                    .enumerate()
                    .map(|(k, pair)| {
                        let gap = span(pair[0].1, pair[1].0);
                        let ideal = plan
                            .ideal_spacing_minutes
                            .get(k)
                            .or_else(|| plan.ideal_spacing_minutes.last());
                        ideal.map_or(0.0, |&g| (gap - i128::from(g)).abs() as f64)
                            + 10.0 * (i128::from(plan.min_spacing) - gap).max(0) as f64
                            + 1440.0
                                * f64::from(
                                    pair[0].0.div_euclid(1440) == pair[1].0.div_euclid(1440),
                                )
                    })
                    .sum()
            });
        let drift =
            self.base_start[i].map_or(0.0, |b| t.priority.max(0.0) * span(b, start).abs() as f64);
        let max_end = layout
            .iter()
            .flatten()
            .filter_map(ScheduledTask::end)
            .max()
            .unwrap_or(self.problem.horizon_start);
        let makespan = span(max_end, end).max(0) as f64;
        let (physiology, expected_lateness) = self
            .problem
            .holistic
            .filter(|_| {
                weight(weights.physiological) > 0.0 || weight(weights.weighted_tardiness) > 0.0
            })
            .map_or((0.0, 0.0), |profile| {
                let mut timeline: Vec<_> = context
                    .by_start
                    .iter()
                    .map(|(c, j)| (c.start, c.end, *j))
                    .chain(placement.chunks.iter().map(|c| (c.start, c.end, i)))
                    .collect();
                timeline.sort_unstable();
                let p = forecast_timeline(
                    self.problem,
                    profile,
                    &timeline,
                    self.problem.initial_physiology.unwrap_or_default(),
                );
                (
                    p.summary.physiological_cost + p.summary.productivity_loss,
                    p.expected_lateness,
                )
            });
        weight(weights.weighted_tardiness) * (tardiness + expected_lateness)
            + weight(weights.risk_cvar) * risk
            + weight(weights.context_switch) * switches
            + weight(weights.energy_loss) * self.energy(i, placement)
            + weight(weights.study_spacing) * study
            + weight(weights.stability) * drift
            + weight(weights.makespan) * makespan
            + weight(weights.fatigue) * fatigue_cost
            + weight(weights.fragmentation) * fragmentation(profile, t, &placement.chunks)
            + weight(weights.workload_balance) * workload
            + weight(weights.physiological) * physiology
    }

    fn energy(&self, i: usize, placement: &ScheduledTask) -> f64 {
        if self.problem.holistic.is_some() {
            return 0.0;
        }
        let load = weight(self.problem.tasks[i].cognitive_load).min(1.0);
        placement
            .chunks
            .iter()
            .map(|c| {
                span(c.start, c.end) as f64
                    * load
                    * (1.0 - self.problem.calendar.average_focus(c.start, c.end))
            })
            .sum()
    }

    fn rank(&self, i: usize, layout: &Layout, free: &Calendar, rule: Rule<'_>) -> [f64; 3] {
        let t = &self.problem.tasks[i];
        let b = self.bounds.bounds[i];
        let due = t.deadline.map_or(b.lf, |d| d.time);
        match rule {
            Rule::Edf => [due as f64, b.lf as f64, -t.priority],
            Rule::Salvage => {
                let d = t.remaining_duration();
                let earliest = self.limits(i, layout, None).map_or(b.es, |b| b.es);
                let finish = match t.split {
                    _ if d == 0 => Some(earliest),
                    SplitPolicy::NonPreemptible => free
                        .earliest_fit(earliest, d)
                        .map(|start| start.saturating_add(d)),
                    SplitPolicy::Preemptible {
                        min_chunk,
                        max_chunk,
                        ..
                    } => free
                        .earliest_preemptible_finish(earliest, d, min_chunk, max_chunk)
                        .and_then(|chunks| chunks.last().map(|chunk| chunk.end)),
                };
                let slack = finish.map_or(f64::NEG_INFINITY, |finish| span(finish, due) as f64);
                [
                    f64::from(slack < 0.0),
                    if slack >= 0.0 { slack } else { due as f64 },
                    d as f64 / (weight(t.priority) + deadline_weight(t)).max(1.0),
                ]
            }
            Rule::Msf => [
                b.slack() as f64,
                f64::from(!self.critical.contains(&t.id)),
                b.lf as f64,
            ],
            Rule::Critical => [b.lf as f64, b.slack() as f64, -t.priority],
            Rule::Wspt => [
                -weight(t.priority) / t.remaining_duration().max(1) as f64,
                due as f64,
                b.lf as f64,
            ],
            Rule::Atcs => {
                let duration = t.remaining_duration();
                let lower = self.limits(i, layout, None).map_or(b.es, |b| b.es);
                let when = free.earliest_fit(lower, duration).unwrap_or(lower);
                let prev = layout
                    .iter()
                    .enumerate()
                    .filter_map(|(j, p)| Some((p.as_ref()?.end()?, j)))
                    .filter(|&(end, _)| end <= when)
                    .max();
                let setup = prev.map_or(0.0, |(_, j)| {
                    f64::from(related_context(t, &self.problem.tasks[j]) == 0)
                });
                let slack = (span(when, due) - i128::from(duration)).max(0);
                let urgency = (-(slack as f64) / (2.0 * self.mean_duration)).exp();
                [
                    -weight(t.priority) * urgency * (-setup).exp()
                        / t.remaining_duration().max(1) as f64,
                    due as f64,
                    b.lf as f64,
                ]
            }
            Rule::Split => [
                f64::from(t.split == SplitPolicy::NonPreemptible),
                b.slack() as f64,
                due as f64,
            ],
            Rule::Greedy | Rule::Regret => [due as f64, b.slack() as f64, -t.priority],
            Rule::Permutation(ranks) => [ranks[i] as f64, 0.0, 0.0],
        }
    }

    fn insert(
        &self,
        layout: &mut Layout,
        targets: &[usize],
        rule: Rule<'_>,
        weights: &ObjectiveWeights,
        budget: &Budget,
    ) {
        let early = rule.earliest();
        let mut pending: Vec<_> = targets
            .iter()
            .copied()
            .filter(|&i| layout[i].is_none())
            .collect();
        while !pending.is_empty() && !budget.expired() {
            let free = self.free(layout);
            let context = (!early).then(|| self.insertion_context(layout, weights));
            let mut ranked: Vec<_> = pending
                .iter()
                .map(|&i| {
                    let blocked = self.links[i]
                        .iter()
                        .any(|l| l.incoming && l.other != i && layout[l.other].is_none());
                    (blocked, self.rank(i, layout, &free, rule), i)
                })
                .collect();
            ranked.sort_by(|(a, a_rank, i), (b, b_rank, j)| {
                self.protection[*i]
                    .cmp(&self.protection[*j])
                    .then(a.cmp(b))
                    .then_with(|| cmp_rank(*a_rank, *b_rank))
                    .then(i.cmp(j))
            });
            pending
                .iter_mut()
                .zip(ranked)
                .for_each(|(pending, (_, _, i))| *pending = i);
            let mut choice = None;
            let mut best_regret = f64::NEG_INFINITY;
            let mut chosen_blocked = false;
            let mut chosen_tier = ProtectionTier::Discretionary;
            for (k, &i) in pending.iter().enumerate() {
                if budget.expired() {
                    return;
                }
                let blocked = self.links[i]
                    .iter()
                    .any(|l| l.incoming && l.other != i && layout[l.other].is_none());
                if choice.is_some()
                    && (self.protection[i] > chosen_tier || (blocked && !chosen_blocked))
                {
                    break;
                }
                let Some(b) = self.limits(i, layout, None) else {
                    continue;
                };
                let mut opts = self.options(i, layout, &free, b, rule);
                if let Some(context) = &context {
                    let mut scored: Vec<_> = opts
                        .into_iter()
                        .map(|p| (self.cost(i, layout, &p, weights, context), p))
                        .collect();
                    scored.sort_by(|(a, p), (b, q)| {
                        let missed = |p: &ScheduledTask| {
                            weights.maximize_work_deadlines
                                && misses_work_deadline(
                                    self.problem,
                                    &self.problem.tasks[i],
                                    p.end(),
                                )
                        };
                        missed(p)
                            .cmp(&missed(q))
                            .then_with(|| a.total_cmp(b))
                            .then_with(|| p.start().cmp(&q.start()))
                    });
                    if matches!(rule, Rule::Regret) && !scored.is_empty() {
                        let regret = scored
                            .get(1)
                            .map_or(f64::INFINITY, |(second, _)| second - scored[0].0);
                        if choice.is_none() || regret > best_regret {
                            best_regret = regret;
                            chosen_blocked = blocked;
                            chosen_tier = self.protection[i];
                            choice = Some((k, scored.swap_remove(0).1));
                        }
                        continue;
                    }
                    opts = scored.into_iter().map(|(_, p)| p).collect();
                } else if weights.maximize_work_deadlines
                    && self.problem.tasks[i]
                        .deadline
                        .is_some_and(|d| d.kind == DeadlineKind::Soft)
                    && crate::workload::consumes_work(&self.problem.tasks[i])
                {
                    opts.sort_unstable_by_key(|p| (p.end(), p.start()));
                } else {
                    opts.sort_unstable_by_key(|p| (p.start(), p.end()));
                }
                if let Some(p) = opts.into_iter().next() {
                    choice = Some((k, p));
                    break;
                }
            }
            let Some((k, placement)) = choice else {
                break;
            };
            layout[pending.remove(k)] = Some(placement);
        }
    }

    fn score(&self, layout: &Layout) -> (Schedule, ObjectiveVector) {
        let schedule = Schedule {
            tasks: layout.iter().flatten().cloned().collect(),
        };
        let obj = crate::objective::evaluate_with_history(
            self.problem,
            &schedule,
            self.baseline,
            self.history,
        );
        (schedule, obj)
    }
}

impl Rule<'_> {
    fn earliest(self) -> bool {
        matches!(
            self,
            Self::Edf | Self::Msf | Self::Wspt | Self::Atcs | Self::Permutation(_)
        )
    }
}

fn cmp_rank(a: [f64; 3], b: [f64; 3]) -> std::cmp::Ordering {
    a[0].total_cmp(&b[0])
        .then(a[1].total_cmp(&b[1]))
        .then(a[2].total_cmp(&b[2]))
}

fn times(p: &ScheduledTask) -> (Minute, Minute) {
    (
        p.start().expect("placement has chunks"),
        p.end().expect("placement has chunks"),
    )
}

fn to_chunk(w: TimeWindow) -> ScheduledChunk {
    ScheduledChunk {
        start: w.start,
        end: w.end,
    }
}

fn related_context(a: &Task, b: &Task) -> u8 {
    u8::from(a.context == b.context && a.project == b.project)
}

fn weight(w: f64) -> f64 {
    if w.is_finite() { w.max(0.0) } else { 0.0 }
}

fn tardy(t: &Task, end: Minute) -> f64 {
    t.deadline.map_or(0.0, |d| {
        let late = span(d.time, end).max(0) as f64;
        let soft = if d.kind == DeadlineKind::Soft {
            deadline_weight(t)
        } else {
            0.0
        };
        weight(t.priority) * late + soft * late
    })
}

fn start_ranges(free: &Calendar, b: TimeBounds, duration: Minute) -> Vec<StartRange> {
    let es = i128::from(b.es).max(i128::from(b.ef) - i128::from(duration));
    let ls = i128::from(b.ls).min(i128::from(b.lf) - i128::from(duration));
    if es > ls {
        return vec![];
    }
    if duration == 0 {
        return vec![(es as Minute, ls as Minute)];
    }
    let j = free
        .availability()
        .partition_point(|w| i128::from(w.end) < es + i128::from(duration));
    free.availability()[j..]
        .iter()
        .take_while(|w| i128::from(w.start) <= ls)
        .filter_map(|w| {
            let lo = es.max(i128::from(w.start));
            let hi = ls.min(i128::from(w.end) - i128::from(duration));
            (lo <= hi).then_some((lo as Minute, hi as Minute))
        })
        .collect()
}

fn valid_placement(t: &Task, free: &Calendar, b: TimeBounds, p: &ScheduledTask) -> bool {
    let Some((start, end)) = p.start().zip(p.end()) else {
        return false;
    };
    if start < b.es
        || start > b.ls
        || end < b.ef
        || end > b.lf
        || t.fixed_start.is_some_and(|at| at != start)
    {
        return false;
    }
    let mut chunks = p.chunks.clone();
    chunks.sort_unstable_by_key(|c| (c.start, c.end));
    if chunks.windows(2).any(|pair| pair[0].end > pair[1].start)
        || chunks.iter().any(|c| !free.is_available(c.start, c.end))
        || t.duration_violation(chunks.iter().map(|c| span(c.start, c.end)).sum()) > 0
    {
        return false;
    }
    match t.split {
        SplitPolicy::NonPreemptible => chunks.len() == 1,
        SplitPolicy::Preemptible {
            min_chunk,
            max_chunk,
            ..
        } => {
            p.total_duration() == 0
                || chunks.iter().all(|c| {
                    let duration = span(c.start, c.end);
                    i128::from(min_chunk) <= duration && duration <= i128::from(max_chunk)
                })
        }
    }
}

pub(crate) struct Budget {
    start: Instant,
    time: Option<Duration>,
}

impl Budget {
    pub(crate) fn new(ms: Option<u64>) -> Self {
        Self {
            start: Instant::now(),
            time: ms.map(Duration::from_millis),
        }
    }

    pub(crate) fn expired(&self) -> bool {
        self.time.is_some_and(|limit| self.start.elapsed() >= limit)
    }

    fn elapsed_ms(&self) -> u64 {
        self.start.elapsed().as_millis().min(u128::from(u64::MAX)) as u64
    }
}

fn classic(problem: &Problem, rule: Rule<'_>) -> Result<Schedule, Conflict> {
    let prop = propagate(problem)?;
    let engine = Engine::new(problem, &prop, None);
    let weights = ObjectiveWeights::default();
    let mut partial = engine.anchors(&weights)?;
    let targets: Vec<_> = (0..partial.len()).collect();
    engine.insert(&mut partial, &targets, rule, &weights, &Budget::new(None));
    let (schedule, obj) = engine.score(&partial);
    if obj.is_feasible() {
        Ok(schedule)
    } else {
        Err(no_schedule(problem, &partial))
    }
}

pub fn solve_edf(problem: &Problem) -> Result<Schedule, Conflict> {
    classic(problem, Rule::Edf)
}

pub fn solve_wspt(problem: &Problem) -> Result<Schedule, Conflict> {
    classic(problem, Rule::Wspt)
}

pub fn solve_msf(problem: &Problem) -> Result<Schedule, Conflict> {
    classic(problem, Rule::Msf)
}

fn no_schedule(problem: &Problem, layout: &Layout) -> Conflict {
    let mut missing: Vec<_> = problem
        .tasks
        .iter()
        .zip(layout)
        .filter_map(|(t, p)| p.is_none().then_some(t.id))
        .collect();
    if missing.is_empty() {
        missing = problem.tasks.iter().map(|t| t.id).collect();
    }
    conflict("no feasible complete schedule found", missing)
}

pub(crate) struct PermutationDecoder<'a> {
    engine: Engine<'a>,
    anchors: Layout,
    weights: &'a ObjectiveWeights,
    budget: &'a Budget,
}

impl<'a> PermutationDecoder<'a> {
    pub(crate) fn new(
        problem: &'a Problem,
        propagation: &'a PropagationResult,
        baseline: Option<&'a Schedule>,
        weights: &'a ObjectiveWeights,
        budget: &'a Budget,
    ) -> Result<Self, Conflict> {
        let engine = Engine::new(problem, propagation, baseline);
        let anchors = engine.anchors(weights)?;
        Ok(Self {
            engine,
            anchors,
            weights,
            budget,
        })
    }

    pub(crate) fn seed_order(&self) -> Vec<usize> {
        let mut order = movable(&self.engine);
        order.sort_by(|&i, &j| {
            let rank = |k| {
                self.engine
                    .rank(k, &self.anchors, &self.engine.problem.calendar, Rule::Edf)
            };
            cmp_rank(rank(i), rank(j)).then(i.cmp(&j))
        });
        order
    }

    pub(crate) fn decode(&self, order: &[usize]) -> (Schedule, ObjectiveVector) {
        let mut ranks = vec![0; self.anchors.len()];
        for (rank, &i) in order.iter().enumerate() {
            ranks[i] = rank;
        }
        let mut layout = self.anchors.clone();
        self.engine.insert(
            &mut layout,
            order,
            Rule::Permutation(&ranks),
            self.weights,
            self.budget,
        );
        self.engine.score(&layout)
    }
}

struct ExactSearch<'a, 'p> {
    engine: &'a Engine<'p>,
    weights: &'a ObjectiveWeights,
    budget: &'a Budget,
    nodes_left: usize,
    complete: bool,
    best: Option<(Layout, f64)>,
    max_focus: f64,
}

impl ExactSearch<'_, '_> {
    fn visit(&mut self, layout: &mut Layout, subset: &[usize]) {
        if self.nodes_left == 0 || self.budget.expired() {
            self.complete = false;
            return;
        }
        self.nodes_left -= 1;
        let mut bound = ObjectiveVector::default();
        let start = self.engine.problem.horizon_start;
        let free = self.engine.free(layout);
        let mut choice: Option<Branch> = None;
        for (i, (task, assigned)) in self
            .engine
            .problem
            .tasks
            .iter()
            .zip(layout.iter())
            .enumerate()
        {
            let optimistic_end = if let Some(p) = assigned {
                bound.energy_alignment_loss += self.engine.energy(i, p);
                if let Some(base) = self.engine.base_start[i] {
                    bound.stability_cost +=
                        weight(task.priority) * span(base, times(p).0).abs() as f64;
                }
                times(p).1
            } else {
                if !subset.contains(&i) {
                    return;
                }
                let duration = task.remaining_duration();
                let Some(limits) = self.engine.limits(i, layout, None) else {
                    return;
                };
                let ranges = start_ranges(&free, limits, duration);
                let Some(&(first, _)) = ranges.first() else {
                    return;
                };
                let domain: i128 = ranges.iter().map(|&(a, b)| span(a, b) + 1).sum();
                if self.engine.problem.holistic.is_none() {
                    bound.energy_alignment_loss += duration as f64
                        * weight(task.cognitive_load).min(1.0)
                        * (1.0 - self.max_focus);
                }
                if let Some(base) = self.engine.base_start[i] {
                    let drift = ranges
                        .iter()
                        .map(|&(a, b)| span(base, base.clamp(a, b)).abs())
                        .min()
                        .unwrap_or(0);
                    bound.stability_cost += weight(task.priority) * drift as f64;
                }
                if choice.as_ref().is_none_or(|old| domain < old.domain) {
                    choice = Some(Branch {
                        domain,
                        task: i,
                        ranges,
                    });
                }
                first + duration
            };
            let tardiness = tardy(task, optimistic_end);
            bound.weighted_tardiness += tardiness;
            bound.record_work_deadline(misses_work_deadline(
                self.engine.problem,
                task,
                Some(optimistic_end),
            ));
            if let Some(deadline) = task.deadline {
                // Expected positive tardiness is at least positive planned tardiness.
                bound.risk_cvar +=
                    risk_weight(task) * span(deadline.time, optimistic_end).max(0) as f64;
            }
            bound.makespan = bound.makespan.max(span(start, optimistic_end) as f64);
        }
        if self.best.as_ref().is_some_and(|(_, incumbent)| {
            let lower = bound.scalarize(self.weights);
            *incumbent == 0.0 || lower > *incumbent + 1e-14
        }) {
            return;
        }
        let Some(Branch {
            task: i, ranges, ..
        }) = choice
        else {
            let (_, objective) = self.engine.score(layout);
            let scalar = objective.scalarize(self.weights);
            if objective.is_feasible() && self.best.as_ref().is_none_or(|(_, old)| scalar < *old) {
                self.best = Some((layout.clone(), scalar));
            }
            return;
        };
        let task = &self.engine.problem.tasks[i];
        let duration = task.remaining_duration();
        for (lo, hi) in ranges {
            for start in lo..=hi {
                layout[i] = Some(ScheduledTask {
                    task_id: task.id,
                    chunks: vec![ScheduledChunk {
                        start,
                        end: start + duration,
                    }],
                });
                self.visit(layout, subset);
                layout[i] = None;
                if !self.complete || self.best.as_ref().is_some_and(|(_, score)| *score == 0.0) {
                    return;
                }
            }
        }
    }
}

fn refine_exact(
    engine: &Engine<'_>,
    incumbent: &Layout,
    subset: &[usize],
    weights: &ObjectiveWeights,
    budget: &Budget,
    node_limit: usize,
) -> (Option<Layout>, bool) {
    let mut layout = incumbent.clone();
    for &i in subset {
        layout[i] = None;
    }
    let (_, objective) = engine.score(incumbent);
    let mut search = ExactSearch {
        engine,
        weights,
        budget,
        nodes_left: node_limit,
        complete: true,
        best: objective
            .is_feasible()
            .then(|| (incumbent.clone(), objective.scalarize(weights))),
        max_focus: engine
            .problem
            .calendar
            .energy_slots()
            .iter()
            .map(|s| s.focus)
            .fold(0.5, f64::max),
    };
    search.visit(&mut layout, subset);
    (search.best.map(|(layout, _)| layout), search.complete)
}

/// Optimize all integer placements of up to 11 movable non-preemptible tasks,
/// keeping placements outside the subset unchanged. An exhausted time budget
/// returns a conflict rather than claiming a proof of optimality.
pub fn solve_exact_subset(
    problem: &Problem,
    incumbent: &Schedule,
    subset: &[TaskId],
    config: &SolverConfig,
) -> Result<Schedule, Conflict> {
    let budget = Budget::new(config.time_budget_ms);
    let prop = propagate(problem)?;
    let engine = Engine::new(problem, &prop, config.baseline.as_ref());
    let mut ids = Vec::with_capacity(subset.len());
    for &id in subset {
        let Some(&i) = engine.ids.get(&id) else {
            return Err(conflict("unknown exact-subset task", vec![id]));
        };
        if engine.immovable[i]
            || problem.tasks[i].split != SplitPolicy::NonPreemptible
            || ids.contains(&i)
        {
            return Err(conflict(
                "exact subset requires unique, movable non-preemptible tasks",
                vec![id],
            ));
        }
        ids.push(i);
    }
    if ids.len() > 11 {
        return Err(conflict("exact subset exceeds 11 tasks", subset.to_vec()));
    }
    let mut initial = engine.anchors_with(&config.weights, Some(incumbent))?;
    for (i, p) in engine.layout(incumbent).into_iter().enumerate() {
        if !engine.immovable[i] && p.as_ref().is_some_and(|p| p.start().is_some()) {
            initial[i] = p;
        }
    }
    let (result, complete) = refine_exact(
        &engine,
        &initial,
        &ids,
        &config.weights,
        &budget,
        usize::MAX,
    );
    if !complete {
        return Err(conflict(
            "exact subset time budget expired before proof of optimality",
            subset.to_vec(),
        ));
    }
    result
        .map(|l| engine.score(&l).0)
        .ok_or_else(|| no_schedule(problem, &initial))
}

struct OperatorWeights<const N: usize> {
    weights: [f64; N],
    rewards: [f64; N],
    counts: [usize; N],
}

impl<const N: usize> OperatorWeights<N> {
    fn new() -> Self {
        Self {
            weights: [1.0; N],
            rewards: [0.0; N],
            counts: [0; N],
        }
    }

    fn sample(&self, rng: &mut SplitMix64) -> usize {
        let mut r = unit(rng) * self.weights.iter().sum::<f64>();
        for (i, &weight) in self.weights.iter().enumerate() {
            if r < weight {
                return i;
            }
            r -= weight;
        }
        N - 1
    }

    fn reward(&mut self, operator: usize, reward: f64) {
        self.counts[operator] += 1;
        self.rewards[operator] += reward;
    }

    fn update(&mut self) {
        const REACTION: f64 = 0.2;
        for i in 0..N {
            if self.counts[i] != 0 {
                let reward = self.rewards[i] / self.counts[i] as f64;
                self.weights[i] = ((1.0 - REACTION) * self.weights[i] + REACTION * reward).max(0.1);
            }
        }
        self.rewards = [0.0; N];
        self.counts = [0; N];
    }
}

fn unit(rng: &mut SplitMix64) -> f64 {
    (rng.next_u64() >> 11) as f64 * (1.0 / (1_u64 << 53) as f64)
}

fn pick(rng: &mut SplitMix64, count: usize) -> usize {
    ((u128::from(rng.next_u64()) * count as u128) >> 64) as usize
}

fn movable(engine: &Engine<'_>) -> Vec<usize> {
    (0..engine.immovable.len())
        .filter(|&i| !engine.immovable[i])
        .collect()
}

fn bottleneck(
    engine: &Engine<'_>,
    layout: &Layout,
    candidates: &[usize],
    count: usize,
    prefer_tardy: bool,
) -> Vec<usize> {
    let schedule = Schedule {
        tasks: layout.iter().flatten().cloned().collect(),
    };
    let risks: HashMap<_, _> =
        analytical_deadline_risk(engine.problem, &schedule, &ProactiveConfig::default())
            .into_iter()
            .map(|risk| (risk.task_id, risk.expected_tardiness))
            .collect();
    let pivot = candidates
        .iter()
        .copied()
        .filter(|&i| layout[i].is_some())
        .max_by(|&a, &b| {
            let severity = |i: usize| {
                let task = &engine.problem.tasks[i];
                let end = times(layout[i].as_ref().expect("pivot is assigned")).1;
                let late = tardy(task, end);
                (late, late + risks.get(&task.id).copied().unwrap_or(0.0))
            };
            let (late_a, severity_a) = severity(a);
            let (late_b, severity_b) = severity(b);
            let tardiness_order = if prefer_tardy {
                late_a.total_cmp(&late_b)
            } else {
                std::cmp::Ordering::Equal
            };
            tardiness_order
                .then_with(|| severity_a.total_cmp(&severity_b))
                .then_with(|| {
                    engine.bounds.bounds[b]
                        .slack()
                        .cmp(&engine.bounds.bounds[a].slack())
                })
        });
    let Some(pivot) = pivot else {
        return candidates.iter().copied().take(count).collect();
    };
    let (start, end) = times(layout[pivot].as_ref().expect("pivot is assigned"));
    let distance = |i: usize| {
        layout[i].as_ref().map_or(i128::MAX, |p| {
            p.chunks
                .iter()
                .map(|c| span(c.end, start).max(span(end, c.start)).max(0))
                .min()
                .unwrap_or(i128::MAX)
        })
    };
    let mut ordered = candidates.to_vec();
    ordered.sort_by_key(|&i| (distance(i), i != pivot, i));
    ordered
}

fn destroy(
    engine: &Engine<'_>,
    layout: &Layout,
    eligible: &[usize],
    operator: usize,
    weights: &ObjectiveWeights,
    rng: &mut SplitMix64,
) -> Vec<usize> {
    if eligible.is_empty() {
        return vec![];
    }
    let q = (2 + pick(rng, eligible.len().saturating_div(4).max(2) - 1)).min(eligible.len());
    let mut ordered = eligible.to_vec();
    match operator {
        0 => {
            for i in 0..q {
                ordered.swap(i, i + pick(rng, eligible.len() - i));
            }
        }
        1 => {
            let mut remainder = layout.clone();
            let mut scores = HashMap::new();
            for &i in eligible {
                let score = if let Some(p) = remainder[i].take() {
                    let context = engine.insertion_context(&remainder, weights);
                    let score = engine.cost(i, &remainder, &p, weights, &context);
                    remainder[i] = Some(p);
                    score
                } else {
                    f64::INFINITY
                };
                scores.insert(i, score);
            }
            ordered.sort_by(|a, b| scores[b].total_cmp(&scores[a]).then(a.cmp(b)));
        }
        3 => {
            let ranked = bottleneck(engine, layout, eligible, q, false);
            let radius = ranked
                .get(q - 1)
                .and_then(|&i| layout[i].as_ref())
                .zip(ranked.first().and_then(|&i| layout[i].as_ref()));
            if let Some((edge, pivot)) = radius {
                let (p_start, p_end) = times(pivot);
                let (e_start, e_end) = times(edge);
                let lo = p_start.min(e_start);
                let hi = p_end.max(e_end);
                let mut selected: Vec<_> = ranked.iter().copied().take(q).collect();
                for &i in &ranked[q..] {
                    if layout[i]
                        .as_ref()
                        .is_some_and(|p| p.chunks.iter().any(|c| c.start < hi && lo < c.end))
                    {
                        selected.push(i);
                    }
                }
                return selected;
            }
            ordered = ranked;
        }
        _ => {
            if operator == 4 {
                let mut groups: Vec<_> = eligible
                    .iter()
                    .filter_map(|&i| engine.problem.tasks[i].study_plan)
                    .collect();
                groups.sort_unstable();
                groups.dedup();
                if !groups.is_empty() {
                    let group = groups[pick(rng, groups.len())];
                    return ordered
                        .into_iter()
                        .filter(|&i| engine.problem.tasks[i].study_plan == Some(group))
                        .collect();
                }
            }
            let pivot = eligible[pick(rng, eligible.len())];
            let center = layout[pivot]
                .as_ref()
                .and_then(ScheduledTask::start)
                .unwrap_or(engine.bounds.bounds[pivot].es);
            let a = &engine.problem.tasks[pivot];
            let distance = |i: usize| {
                let b = &engine.problem.tasks[i];
                let time = layout[i]
                    .as_ref()
                    .and_then(ScheduledTask::start)
                    .unwrap_or(engine.bounds.bounds[i].es);
                let near =
                    (span(center, time).abs() as f64 / (3.0 * engine.mean_duration)).min(4.0);
                let linked = engine.links[pivot]
                    .iter()
                    .any(|l| l.other == i || engine.links[i].iter().any(|r| r.other == l.other));
                near - 2.0 * f64::from(a.context == b.context)
                    - 2.0 * f64::from(a.project.is_some() && a.project == b.project)
                    - 2.0 * f64::from(linked)
                    - 3.0 * f64::from(a.study_plan.is_some() && a.study_plan == b.study_plan)
            };
            ordered.sort_by(|&i, &j| {
                (i != pivot)
                    .cmp(&(j != pivot))
                    .then(distance(i).total_cmp(&distance(j)))
                    .then(i.cmp(&j))
            });
        }
    }
    ordered.truncate(q);
    ordered
}

fn local_move(
    engine: &Engine<'_>,
    layout: &Layout,
    eligible: &[usize],
    weights: &ObjectiveWeights,
    budget: &Budget,
    iteration: usize,
    rng: &mut SplitMix64,
) -> Layout {
    let mut result = layout.clone();
    let mut order: Vec<_> = eligible
        .iter()
        .copied()
        .filter(|&i| layout[i].is_some())
        .collect();
    if order.is_empty() {
        return result;
    }
    order.sort_by_key(|&i| times(layout[i].as_ref().expect("placed task")).0);
    if iteration.is_multiple_of(2) {
        let elastic: Vec<_> = order
            .iter()
            .copied()
            .filter(|&i| {
                let (min, max) = engine.problem.tasks[i].remaining_bounds();
                min < max
            })
            .collect();
        if !elastic.is_empty() {
            let i = elastic[(iteration / 2) % elastic.len()];
            let mut best = engine.score(layout).1.scalarize(weights);
            result[i] = None;
            if let Some(bounds) = engine.limits(i, &result, None) {
                let free = engine.free(&result);
                let mut best_placement = None;
                for placement in engine.options(i, &result, &free, bounds, Rule::Greedy) {
                    if budget.expired() {
                        break;
                    }
                    result[i] = Some(placement);
                    let value = engine.score(&result).1.scalarize(weights);
                    if value < best {
                        best = value;
                        best_placement = result[i].clone();
                    }
                }
                if let Some(placement) = best_placement {
                    result[i] = Some(placement);
                    return result;
                }
            }
            return layout.clone();
        }
    }
    match iteration % 3 {
        0 if order.len() >= 2 => {
            let adjacent = pick(rng, order.len() - 1);
            let other = if iteration.is_multiple_of(2) {
                adjacent + 1
            } else {
                adjacent + 1 + pick(rng, order.len() - adjacent - 1)
            };
            let (a, b) = (order[adjacent], order[other]);
            let a_time = times(layout[a].as_ref().expect("placed task")).0;
            let b_time = times(layout[b].as_ref().expect("placed task")).0;
            result[a] = None;
            result[b] = None;
            for (i, floor, goal) in [(b, a_time, a_time), (a, a_time, b_time)] {
                let lower = if i == a {
                    result[b]
                        .as_ref()
                        .and_then(ScheduledTask::start)
                        .or(Some(floor))
                } else {
                    Some(floor)
                };
                let Some(bounds) = engine.limits(i, &result, lower) else {
                    return layout.clone();
                };
                result[i] = engine
                    .options(i, &result, &engine.free(&result), bounds, Rule::Greedy)
                    .into_iter()
                    .min_by_key(|p| span(goal, times(p).0).abs());
                if result[i].is_none() {
                    return layout.clone();
                }
            }
        }
        flavor => {
            let mut local = *weights;
            let study: Vec<_> = order
                .iter()
                .copied()
                .filter(|&i| engine.problem.tasks[i].study_plan.is_some())
                .collect();
            let options = if flavor == 2 && !study.is_empty() {
                local.study_spacing = weight(local.study_spacing) * 4.0;
                &study
            } else {
                local.energy_loss = weight(local.energy_loss) * 4.0;
                &order
            };
            let i = options[pick(rng, options.len())];
            result[i] = None;
            engine.insert(&mut result, &[i], Rule::Greedy, &local, budget);
        }
    }
    result
}

fn diversified(primary: ObjectiveWeights, iteration: usize) -> ObjectiveWeights {
    if iteration % 32 >= 6 {
        return primary;
    }
    let mut weights = primary;
    match iteration / 32 % 4 {
        0 => weights.risk_cvar = weight(primary.risk_cvar) * 4.0,
        1 => weights.stability = weight(primary.stability) * 4.0,
        2 => {
            weights.energy_loss = weight(primary.energy_loss) * 4.0;
            weights.context_switch = weight(primary.context_switch) * 3.0;
        }
        _ => weights.study_spacing = weight(primary.study_spacing) * 4.0,
    }
    weights
}

fn align_daily_needs(
    engine: &Engine<'_>,
    best: &mut Candidate,
    eligible: &[usize],
    weights: &ObjectiveWeights,
    budget: &Budget,
) {
    if engine.problem.holistic.is_none() {
        return;
    }
    let mut needs: Vec<_> = eligible
        .iter()
        .copied()
        .filter(|&i| {
            matches!(
                engine.problem.tasks[i].kind,
                ActivityKind::Sleep | ActivityKind::Meal
            )
        })
        .collect();
    needs.sort_by_key(|&i| {
        (
            engine.problem.tasks[i].kind != ActivityKind::Sleep,
            engine.problem.tasks[i].release,
        )
    });
    let mut layout = best.layout.clone();
    for i in needs {
        if budget.expired() {
            break;
        }
        layout[i] = None;
        if let Some(bounds) = engine.limits(i, &layout, None) {
            let free = engine.free(&layout);
            for placement in engine.options(i, &layout, &free, bounds, Rule::Greedy) {
                if budget.expired() {
                    break;
                }
                if best.layout[i].as_ref() == Some(&placement) {
                    continue;
                }
                layout[i] = Some(placement);
                let (schedule, objective) = engine.score(&layout);
                if objective.scalarize(weights) < best.scalar(weights) {
                    best.layout[i] = layout[i].clone();
                    best.schedule = schedule;
                    best.objective = objective;
                }
            }
        }
        layout[i] = best.layout[i].clone();
    }
}

#[derive(Clone)]
struct Candidate {
    layout: Layout,
    schedule: Schedule,
    objective: ObjectiveVector,
}

impl Candidate {
    fn new(engine: &Engine<'_>, layout: Layout) -> Self {
        let (schedule, objective) = engine.score(&layout);
        Self {
            layout,
            schedule,
            objective,
        }
    }

    fn scalar(&self, weights: &ObjectiveWeights) -> f64 {
        self.objective.scalarize(weights)
    }
}

pub fn solve(problem: &Problem, config: &SolverConfig) -> Result<SolveResult, Conflict> {
    solve_with_warm_start(problem, config, None)
}

pub(crate) fn solve_with_warm_start(
    problem: &Problem,
    config: &SolverConfig,
    warm_start: Option<&Schedule>,
) -> Result<SolveResult, Conflict> {
    solve_with_history(problem, config, warm_start, None)
}

pub(crate) fn solve_with_history(
    problem: &Problem,
    config: &SolverConfig,
    warm_start: Option<&Schedule>,
    history: Option<crate::workload::WorkHistory<'_>>,
) -> Result<SolveResult, Conflict> {
    let budget = Budget::new(config.time_budget_ms);
    let propagation = propagate(problem)?;
    let mut engine = Engine::new(problem, &propagation, config.baseline.as_ref());
    engine.history = history;
    let primary = &config.weights;
    let anchors = engine.anchors(primary)?;
    let eligible = movable(&engine);
    let mut archive = ParetoArchive::new(config.pareto_archive_limit);
    let mut best = Candidate::new(&engine, anchors.clone());
    for seed in [warm_start, config.baseline.as_ref()].into_iter().flatten() {
        let mut layout = engine.layout(seed);
        for (i, slot) in layout.iter_mut().enumerate() {
            if engine.immovable[i] {
                *slot = anchors[i].clone();
            } else if slot.as_ref().is_some_and(|p| {
                p.start().is_none()
                    || problem.tasks[i].duration_violation(i128::from(p.total_duration())) > 0
            }) {
                *slot = None;
            }
        }
        let candidate = Candidate::new(&engine, layout);
        archive.try_insert(candidate.schedule.clone(), candidate.objective);
        if candidate.scalar(primary) < best.scalar(primary) {
            best = candidate;
        }
    }
    let mut rules = vec![Rule::Edf, Rule::Msf, Rule::Wspt, Rule::Atcs, Rule::Regret];
    if primary.maximize_work_deadlines {
        rules.push(Rule::Salvage);
    }
    let portfolio: Vec<_> = rules
        .into_par_iter()
        .map(|rule| {
            let mut layout = anchors.clone();
            engine.insert(&mut layout, &eligible, rule, primary, &budget);
            Candidate::new(&engine, layout)
        })
        .collect();
    for candidate in &portfolio {
        archive.try_insert(candidate.schedule.clone(), candidate.objective);
        if candidate.scalar(primary) < best.scalar(primary) {
            best = candidate.clone();
        }
    }
    let mut stats = SolveStats {
        initial_scalar: best.scalar(primary),
        ..SolveStats::default()
    };
    let exact_set: Vec<_> = eligible
        .iter()
        .copied()
        .filter(|&i| {
            problem.tasks[i].split == SplitPolicy::NonPreemptible
                && problem.tasks[i].duration_bounds.is_none()
        })
        .collect();
    let small = !exact_set.is_empty() && exact_set.len() <= 11;
    if config.enable_exact_refinement && small && !budget.expired() {
        let (layout, complete) =
            refine_exact(&engine, &best.layout, &exact_set, primary, &budget, 30_000);
        stats.exact_refinements += usize::from(complete);
        if let Some(layout) = layout {
            let candidate = Candidate::new(&engine, layout);
            archive.try_insert(candidate.schedule.clone(), candidate.objective);
            if candidate.scalar(primary) < best.scalar(primary) {
                best = candidate;
            }
        }
    }
    let current = warm_start.map_or_else(
        || Candidate::new(&engine, best.layout.clone()),
        |s| {
            let mut layout = engine.layout(s);
            for (i, slot) in layout.iter_mut().enumerate() {
                if engine.immovable[i] {
                    *slot = anchors[i].clone();
                }
                if slot.as_ref().is_some_and(|p| p.start().is_none()) {
                    *slot = None;
                }
            }
            Candidate::new(&engine, layout)
        },
    );
    let search = AlnsSearch {
        engine: &engine,
        config,
        budget: &budget,
        eligible: &eligible,
        exact_set: &exact_set,
        small,
    };
    let restarts = config.parallel_restarts.max(1);
    let run = |index| {
        let seed = stream_seed(config.seed, index);
        let start = if index == 0 || warm_start.is_some() {
            &current
        } else {
            &portfolio[(index - 1) % portfolio.len()]
        };
        let mut initial_front = ParetoArchive::new(config.pareto_archive_limit);
        for (schedule, objective) in archive.solutions() {
            initial_front.try_insert(schedule.clone(), *objective);
        }
        search.run(best.clone(), start.clone(), seed, initial_front)
    };
    let results = if restarts == 1 || config.iterations == 0 || eligible.is_empty() {
        vec![run(0)]
    } else {
        (0..restarts).into_par_iter().map(run).collect()
    };
    for (candidate, front, restart_stats) in results {
        for (schedule, objective) in front {
            archive.try_insert(schedule, objective);
        }
        archive.try_insert(candidate.schedule.clone(), candidate.objective);
        if candidate.scalar(primary) < best.scalar(primary) {
            best = candidate;
        }
        stats.iterations_run += restart_stats.iterations_run;
        stats.exact_refinements += restart_stats.exact_refinements;
        for (total, count) in stats
            .destroy_usage
            .iter_mut()
            .zip(restart_stats.destroy_usage)
        {
            *total += count;
        }
        for (total, count) in stats
            .repair_usage
            .iter_mut()
            .zip(restart_stats.repair_usage)
        {
            *total += count;
        }
    }
    if config.enable_exact_refinement {
        refine_milp(&search, &mut best, &mut archive, &mut stats);
    }
    align_daily_needs(&engine, &mut best, &eligible, primary, &budget);
    if !best.objective.is_feasible() {
        return Err(no_schedule(problem, &best.layout));
    }
    archive.try_insert(best.schedule.clone(), best.objective);
    stats.best_scalar = best.scalar(primary);
    stats.elapsed_ms = budget.elapsed_ms();
    Ok(SolveResult {
        schedule: best.schedule,
        objective: best.objective,
        pareto_front: archive.solutions().to_vec(),
        propagation,
        stats,
    })
}

struct AlnsSearch<'a> {
    engine: &'a Engine<'a>,
    config: &'a SolverConfig,
    budget: &'a Budget,
    eligible: &'a [usize],
    exact_set: &'a [usize],
    small: bool,
}

impl AlnsSearch<'_> {
    fn run(
        &self,
        mut best: Candidate,
        mut current: Candidate,
        seed: u64,
        mut archive: ParetoArchive,
    ) -> (Candidate, Vec<(Schedule, ObjectiveVector)>, SolveStats) {
        let &Self {
            engine,
            config,
            budget,
            eligible,
            exact_set,
            small,
        } = self;
        let primary = &config.weights;
        let mut stats = SolveStats::default();
        let mut rng = SplitMix64::new(seed);
        let mut destroy_weights = OperatorWeights::<5>::new();
        let mut repair_weights = OperatorWeights::<4>::new();
        let mut history =
            vec![current.objective; config.lahc_history_len.clamp(1, config.iterations.max(1))];
        let mut exact_attempts = 0;
        for iteration in 0..config.iterations {
            if eligible.is_empty() || budget.expired() {
                break;
            }
            let weights = diversified(*primary, iteration);
            let d = destroy_weights.sample(&mut rng);
            let r = repair_weights.sample(&mut rng);
            let mut removed = destroy(engine, &current.layout, eligible, d, &weights, &mut rng);
            for &i in eligible {
                if current.layout[i].is_none() && !removed.contains(&i) {
                    removed.push(i);
                }
            }
            let mut layout = current.layout.clone();
            for &i in &removed {
                layout[i] = None;
            }
            engine.insert(
                &mut layout,
                &removed,
                [
                    Rule::Greedy,
                    Rule::Regret,
                    if weights.maximize_work_deadlines {
                        Rule::Salvage
                    } else {
                        Rule::Critical
                    },
                    Rule::Split,
                ][r],
                &weights,
                budget,
            );
            let mut candidate = Candidate::new(engine, layout);
            let mut archived = archive.try_insert(candidate.schedule.clone(), candidate.objective);
            if iteration % 12 == 11 && !budget.expired() {
                let shifted = local_move(
                    engine,
                    &candidate.layout,
                    eligible,
                    &weights,
                    budget,
                    iteration / 12,
                    &mut rng,
                );
                let shifted = Candidate::new(engine, shifted);
                archived |= archive.try_insert(shifted.schedule.clone(), shifted.objective);
                if shifted.scalar(primary) < best.scalar(primary) {
                    best = shifted.clone();
                }
                if shifted.scalar(&weights) < candidate.scalar(&weights) {
                    if candidate.scalar(primary) < best.scalar(primary) {
                        best = candidate.clone();
                    }
                    candidate = shifted;
                }
            }
            if config.enable_exact_refinement
                && !small
                && exact_attempts < 3
                && iteration % 100 == 99
                && !budget.expired()
            {
                let ranked = bottleneck(engine, &candidate.layout, exact_set, 9, false);
                if !ranked.is_empty() {
                    exact_attempts += 1;
                    let (layout, complete) = refine_exact(
                        engine,
                        &candidate.layout,
                        &ranked[..ranked.len().min(9)],
                        primary,
                        budget,
                        8_000,
                    );
                    stats.exact_refinements += usize::from(complete);
                    if let Some(layout) = layout {
                        let refined = Candidate::new(engine, layout);
                        archived |= archive.try_insert(refined.schedule.clone(), refined.objective);
                        if refined.scalar(primary) < candidate.scalar(primary) {
                            candidate = refined;
                        }
                    }
                }
            }
            let global_improvement = candidate.scalar(primary) < best.scalar(primary);
            if global_improvement {
                best = candidate.clone();
            }
            let old = current.scalar(&weights);
            let new = candidate.scalar(&weights);
            let index = iteration % history.len();
            let improving = new < old;
            let temperature = 0.12 * (1.0 - iteration as f64 / config.iterations as f64).max(0.05);
            let temperature = if weights.prioritizes_work_deadlines() {
                0.5 * temperature
            } else {
                temperature
            };
            let escape = new > old && unit(&mut rng) < (-(new - old) / temperature).exp();
            let drops_feasibility =
                current.objective.is_feasible() && !candidate.objective.is_feasible();
            let accepted = escape
                || (!drops_feasibility
                    && (new <= old || new <= history[index].scalarize(&weights)));
            if accepted {
                current = candidate;
            }
            history[index] = current.objective;
            let reward = if global_improvement {
                8.0
            } else if accepted && improving {
                4.0
            } else if archived {
                3.0
            } else if accepted {
                0.5
            } else {
                0.0
            };
            destroy_weights.reward(d, reward);
            repair_weights.reward(r, reward);
            stats.destroy_usage[d] += 1;
            stats.repair_usage[r] += 1;
            stats.iterations_run += 1;
            if iteration % 20 == 19 {
                destroy_weights.update();
                repair_weights.update();
            }
        }
        (best, archive.solutions().to_vec(), stats)
    }
}

fn refine_milp(
    search: &AlnsSearch<'_>,
    best: &mut Candidate,
    archive: &mut ParetoArchive,
    stats: &mut SolveStats,
) {
    let AlnsSearch {
        engine,
        config,
        budget,
        eligible,
        exact_set,
        ..
    } = search;
    if engine.history.is_some()
        || exact_set.is_empty()
        || engine
            .problem
            .tasks
            .iter()
            .any(|t| t.duration_bounds.is_some())
    {
        return;
    }
    let time = budget.time.map_or(0.10, |limit| {
        limit
            .saturating_sub(budget.start.elapsed())
            .as_secs_f64()
            .min(0.10)
    });
    if time < 0.001 {
        return;
    }
    let mut free = if eligible.len() <= 14 {
        exact_set.to_vec()
    } else if !best.objective.is_feasible() || best.objective.weighted_tardiness > 0.0 {
        bottleneck(engine, &best.layout, exact_set, 14, true)
    } else {
        return;
    };
    free.sort_by_key(|&i| best.layout[i].is_some());
    free.truncate(14);
    if best
        .layout
        .iter()
        .enumerate()
        .any(|(i, p)| p.is_none() && !free.contains(&i))
    {
        return;
    }
    let ids: Vec<_> = free.iter().map(|&i| engine.problem.tasks[i].id).collect();
    let milp = MilpConfig {
        time_limit_secs: time,
        weights: config.weights,
        baseline: config.baseline.clone(),
    };
    stats.milp_refinements += 1;
    if let Ok(result) = solve_milp_window(engine.problem, &best.schedule, &ids, &milp)
        && let Some(schedule) = result.schedule
    {
        let refined = Candidate::new(engine, engine.layout(&schedule));
        archive.try_insert(refined.schedule.clone(), refined.objective);
        if refined.scalar(&config.weights) < best.scalar(&config.weights) {
            *best = refined;
        }
    }
}

pub(crate) fn right_shift(
    problem: &Problem,
    baseline: &Schedule,
    weights: &ObjectiveWeights,
) -> Result<(Schedule, ObjectiveVector), Conflict> {
    let prop = propagate(problem)?;
    let engine = Engine::new(problem, &prop, Some(baseline));
    let mut layout = engine.anchors(weights)?;
    let budget = Budget::new(None);
    if problem.holistic.is_some() {
        let protected: Vec<_> = movable(&engine)
            .into_iter()
            .filter(|&i| engine.protection[i] <= ProtectionTier::Committed)
            .collect();
        engine.insert(&mut layout, &protected, Rule::Greedy, weights, &budget);
    }
    let mut existing = Vec::new();
    let mut new = Vec::new();
    for i in movable(&engine) {
        if layout[i].is_some() {
            continue;
        }
        if let Some(p) = baseline
            .get(problem.tasks[i].id)
            .filter(|p| p.start().is_some())
        {
            existing.push((times(p).0, i, p));
        } else {
            new.push(i);
        }
    }
    existing.sort_by_key(|&(s, i, _)| (s, i));
    let mut floor = problem.horizon_start;
    for &(old_start, i, old) in &existing {
        let Some(bounds) = engine.limits(i, &layout, Some(floor.max(old_start))) else {
            continue;
        };
        let free = engine.free(&layout);
        let place = if valid_placement(&problem.tasks[i], &free, bounds, old)
            && (!problem.execution_profile.hard_constraints.active()
                || !crate::workload::consumes_work(&problem.tasks[i])
                || engine.workload_allows(&engine.placement_work(&layout), old))
        {
            Some(old.clone())
        } else {
            engine
                .options(i, &layout, &free, bounds, Rule::Edf)
                .into_iter()
                .min_by_key(|p| (p.start(), p.end()))
        };
        if let Some(p) = place {
            floor = times(&p).0;
            layout[i] = Some(p);
        }
    }
    let mut attempt = layout.clone();
    engine.insert(&mut attempt, &new, Rule::Greedy, weights, &budget);
    let mut result = engine.score(&attempt);
    if !result.1.is_feasible()
        && let Some(mut shifted) = propagate_right_shift(&engine, layout, &existing)
    {
        engine.insert(&mut shifted, &new, Rule::Greedy, weights, &budget);
        let candidate = engine.score(&shifted);
        if candidate.1.scalarize(weights) < result.1.scalarize(weights) {
            result = candidate;
        }
    }
    Ok(result)
}

/// End of the available-work interval that precedes a deadline by `reserve`
/// usable minutes. Returns no target if the reserve cannot fit after release.
pub(crate) fn buffered_deadline(
    free: &Calendar,
    release: Minute,
    due: Minute,
    mut reserve: Minute,
) -> Option<Minute> {
    if reserve <= 0 {
        return None;
    }
    for w in free.availability().iter().rev() {
        let end = w.end.min(due);
        let start = w.start.max(release);
        if start < end {
            let width = span(start, end).min(i128::from(Minute::MAX)) as Minute;
            if reserve <= width {
                return Some(end - reserve);
            }
            reserve -= width;
        }
    }
    None
}

pub(crate) fn capacity_gated_deadline(
    free: &Calendar,
    task: &Task,
    due: Minute,
    reserve: Minute,
    headroom: f64,
) -> Option<Minute> {
    let reserve = (reserve as f64 * headroom).floor() as Minute;
    let target = buffered_deadline(free, task.release, due, reserve)?;
    let usable = free
        .availability()
        .iter()
        .map(|w| span(w.start.max(task.release), w.end.min(target)).max(0))
        .sum::<i128>();
    (usable >= i128::from(task.remaining_duration())).then_some(target)
}

fn propagate_right_shift(
    engine: &Engine<'_>,
    mut layout: Layout,
    existing: &[(Minute, usize, &ScheduledTask)],
) -> Option<Layout> {
    let jobs: Vec<_> = existing
        .iter()
        .copied()
        .filter(|&(_, i, _)| engine.problem.tasks[i].split == SplitPolicy::NonPreemptible)
        .collect();
    if jobs.is_empty() {
        return None;
    }
    let ids: HashMap<_, _> = jobs
        .iter()
        .enumerate()
        .map(|(j, &(_, i, _))| (i, j))
        .collect();
    let durations: Vec<_> = jobs
        .iter()
        .map(|&(_, i, old)| {
            let task = &engine.problem.tasks[i];
            let (min, max) = task.remaining_bounds();
            old.total_duration().clamp(min, max)
        })
        .collect();
    for &(_, i, _) in &jobs {
        layout[i] = None;
    }
    let free = engine.free(&layout);
    let mut starts = Vec::with_capacity(jobs.len());
    let mut latest = Vec::with_capacity(jobs.len());
    let mut edges = Vec::new();
    let mut previous_resource = None;
    for (j, &(floor, i, _)) in jobs.iter().enumerate() {
        let b = engine.limits(i, &layout, Some(floor))?;
        let duration = i128::from(durations[j]);
        starts.push(i128::from(b.es).max(i128::from(b.ef) - duration));
        latest.push(i128::from(b.ls).min(i128::from(b.lf) - duration));
        for &(old_start, k, _) in existing {
            if let Some(at) = layout[k].as_ref().and_then(ScheduledTask::start) {
                if (old_start, k) < (floor, i) {
                    starts[j] = starts[j].max(i128::from(at));
                } else {
                    latest[j] = latest[j].min(i128::from(at));
                }
            }
        }
        if j > 0 {
            edges.push((j - 1, j, 0));
        }
        if duration > 0 {
            if let Some(previous) = previous_resource {
                edges.push((previous, j, i128::from(durations[previous])));
            }
            previous_resource = Some(j);
        }
        for link in engine.links[i].iter().filter(|link| link.incoming) {
            let Some(&from) = ids.get(&link.other) else {
                continue;
            };
            let offset = i128::from(durations[from]) * i128::from(link.other_finish)
                - duration * i128::from(link.this_finish);
            edges.push((from, j, i128::from(link.min) + offset));
            if let Some(max) = link.max {
                edges.push((j, from, -i128::from(max) - offset));
            }
        }
    }
    loop {
        for round in 0..jobs.len() {
            let mut changed = false;
            for &(from, to, lag) in &edges {
                let next = starts[from] + lag;
                if next > starts[to] {
                    starts[to] = next;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
            if round + 1 == jobs.len() {
                return None;
            }
        }
        let mut projected = false;
        for (j, start) in starts.iter_mut().enumerate() {
            let fit = free.earliest_fit(Minute::try_from(*start).ok()?, durations[j])?;
            if i128::from(fit) > latest[j] {
                return None;
            }
            projected |= i128::from(fit) != *start;
            *start = i128::from(fit);
        }
        if !projected {
            break;
        }
    }
    for (j, &(_, i, _)) in jobs.iter().enumerate() {
        let start = starts[j] as Minute;
        let candidate = ScheduledTask {
            task_id: engine.problem.tasks[i].id,
            chunks: vec![ScheduledChunk {
                start,
                end: start + durations[j],
            }],
        };
        if engine.problem.execution_profile.hard_constraints.active()
            && crate::workload::consumes_work(&engine.problem.tasks[i])
            && !engine.workload_allows(&engine.placement_work(&layout), &candidate)
        {
            return None;
        }
        layout[i] = Some(candidate);
    }
    Some(layout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        ContextTag, Deadline, Dependency, DurationDist, EnergySlot, StudyPlan, StudyPlanId,
    };
    use crate::objective::evaluate;

    #[test]
    fn elastic_sleep_move_pays_down_debt_and_improves_next_day_work() {
        let day = 1440;
        let mut first = task(0, 420);
        first.fixed_start = Some(0);
        first.kind = ActivityKind::Sleep;
        first.protection = ProtectionTier::Essential;
        let mut catch_up = task(1, 480);
        catch_up.release = day;
        catch_up.kind = ActivityKind::Sleep;
        catch_up.protection = ProtectionTier::Essential;
        catch_up.duration_bounds = Some((420, 560));
        let mut work = task(2, 60);
        work.fixed_start = Some(day + 600);
        work.cognitive_load = 1.0;
        let mut p = problem(vec![first, catch_up, work], 0, 2 * day);
        p.holistic = Some(crate::model::HolisticProfile {
            bedtime_window: (0, 0),
            meal_sensitivity: 0.0,
            min_daily_discretionary_min: 0,
            ..Default::default()
        });
        let bounds = propagate(&p).unwrap();
        let engine = Engine::new(&p, &bounds, None);
        let weights = ObjectiveWeights {
            physiological: 1.0,
            ..ObjectiveWeights::default()
        };
        let budget = Budget::new(None);
        let mut layout = engine.anchors(&weights).unwrap();
        layout[1] = Some(ScheduledTask {
            task_id: TaskId(1),
            chunks: vec![ScheduledChunk {
                start: day + 15,
                end: day + 495,
            }],
        });
        let candidate = local_move(
            &engine,
            &layout,
            &[1],
            &weights,
            &budget,
            0,
            &mut SplitMix64::new(0),
        );
        let (base, _) = engine.score(&layout);
        let (improved, objective) = engine.score(&candidate);
        let before = crate::physiology::evaluate_physiology(&p, &base);
        let after = crate::physiology::evaluate_physiology(&p, &improved);
        assert!(objective.is_feasible());
        assert_ne!(improved.get(TaskId(1)).unwrap().start(), Some(day + 15));
        assert!(improved.get(TaskId(1)).unwrap().total_duration() > 480);
        assert!(after.final_sleep_debt_min < before.final_sleep_debt_min);
        assert!(after.mean_task_productivity > before.mean_task_productivity);

        let config = SolverConfig {
            weights,
            iterations: 24,
            enable_exact_refinement: false,
            ..Default::default()
        };
        let solved = solve(&p, &config).unwrap();
        assert!(solved.objective.is_feasible());
        assert!(solved.schedule.get(TaskId(1)).unwrap().total_duration() > 480);
    }

    #[test]
    fn holistic_elastic_sleep_preserves_needs_during_repeated_disruptions_and_overload() {
        use crate::scenarios::holistic::{audit_holistic_schedule, holistic_overloaded_week};
        let mut problem = holistic_overloaded_week();
        let sleeps: Vec<_> = problem
            .tasks
            .iter_mut()
            .filter(|t| t.kind == ActivityKind::Sleep)
            .collect();
        for (day, sleep) in sleeps.into_iter().enumerate() {
            let day = day as Minute;
            sleep.duration_bounds = Some((420, 540));
            if day < 4 {
                // Four irregular, shortened sleep opportunities before the weekend overload.
                sleep.release = day * 1440 + 20 * day;
                let wake = sleep.release + 420;
                problem.calendar.block_window(TimeWindow {
                    start: wake,
                    end: wake + 90,
                });
            }
        }
        let solved = solve(
            &problem,
            &SolverConfig {
                iterations: 24,
                enable_exact_refinement: false,
                ..SolverConfig::for_problem(&problem)
            },
        )
        .unwrap();
        assert!(solved.objective.is_feasible(), "{:?}", solved.objective);
        let report = audit_holistic_schedule(&problem, &solved.schedule);
        let trajectory = crate::physiology::evaluate_physiology(&problem, &solved.schedule);
        assert_eq!(report.essential_violations, 0, "{report:?}");
        assert_eq!(report.nights_at_least_seven_hours, 7);
        assert!(report.work_deferred > 0);
        assert!(report.max_continuous_work_min <= 120);
        assert!(trajectory.max_sleep_debt_min >= 240.0);
        assert!(trajectory.final_sleep_debt_min < trajectory.max_sleep_debt_min);
    }

    #[test]
    fn holistic_chronotypes_place_deep_work_at_distinct_peaks() {
        for profile in [
            crate::model::HolisticProfile::early_bird(),
            crate::model::HolisticProfile::night_owl(),
        ] {
            let mut sleep = task(0, 480);
            sleep.kind = ActivityKind::Sleep;
            sleep.fixed_start = Some(0);
            let mut work = task(1, 60);
            work.release = 8 * 60;
            work.cognitive_load = 1.0;
            work.protection = ProtectionTier::Committed;
            let mut p = problem(vec![sleep, work], 0, 1440);
            p.holistic = Some(crate::model::HolisticProfile {
                meal_sensitivity: 0.0,
                ..profile
            });
            p.calendar = Calendar::full_24h_with_circadian(1, &profile, &[]);
            let result = solve(
                &p,
                &SolverConfig {
                    iterations: 24,
                    enable_exact_refinement: false,
                    ..SolverConfig::for_problem(&p)
                },
            )
            .unwrap();
            assert!(result.objective.is_feasible());
            let midpoint = result.schedule.get(TaskId(1)).unwrap().start().unwrap() + 30;
            assert!(
                (midpoint - profile.chronotype_peak_min).abs() <= 30,
                "{midpoint} vs {}",
                profile.chronotype_peak_min
            );
        }
    }

    #[test]
    fn diversified_calibration_preserves_zero_and_relative_weights() {
        let primary = ObjectiveWeights {
            risk_cvar: 0.0,
            energy_loss: 0.00025,
            context_switch: 0.003,
            ..ObjectiveWeights::default()
        };
        assert_eq!(diversified(primary, 0).risk_cvar, 0.0);
        assert_eq!(
            diversified(primary, 64).energy_loss,
            primary.energy_loss * 4.0
        );
        assert_eq!(
            diversified(primary, 64).context_switch,
            primary.context_switch * 3.0
        );
    }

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

    fn problem(tasks: Vec<Task>, horizon_start: Minute, horizon_end: Minute) -> Problem {
        Problem {
            horizon_start,
            horizon_end,
            tasks,
            dependencies: vec![],
            study_plans: vec![],
            execution_profile: Default::default(),
            holistic: None,
            initial_physiology: None,
            reserved_effort: Default::default(),
            calendar: Calendar::new(
                vec![TimeWindow {
                    start: horizon_start,
                    end: horizon_end,
                }],
                vec![],
            ),
        }
    }

    fn soft(time: Minute) -> Option<Deadline> {
        Some(Deadline {
            time,
            kind: DeadlineKind::Soft,
            tardiness_weight: 1.0,
        })
    }

    #[test]
    fn holistic_overload_defers_work_instead_of_losing_sleep_or_meals() {
        let profile = crate::model::HolisticProfile::default();
        let mut next = 0;
        let mut tasks = profile.materialize_daily_needs(1, &mut next);
        for id in next..next + 12 {
            let mut work = task(id, 100);
            work.release = 480;
            work.deadline = soft(720);
            tasks.push(work);
        }
        let mut p = problem(tasks, 0, 1440);
        p.holistic = Some(profile);
        p.calendar = Calendar::full_24h_with_circadian(1, &profile, &[]);
        let config = SolverConfig {
            iterations: 12,
            enable_exact_refinement: false,
            ..SolverConfig::for_problem(&p)
        };
        let result = solve(&p, &config).unwrap();
        assert!(result.objective.is_feasible());
        assert!(result.objective.weighted_tardiness > 0.0);
        for t in &p.tasks[..4] {
            assert_eq!(
                result.schedule.get(t.id).unwrap().total_duration(),
                t.remaining_duration()
            );
        }
        assert!(
            p.tasks[next..]
                .iter()
                .any(|t| result.schedule.get(t.id).is_none())
        );
        assert!(
            p.tasks[next..]
                .iter()
                .any(|t| result.schedule.get(t.id).is_some())
        );
    }

    #[test]
    fn holistic_constructive_search_moves_deep_work_before_wind_down() {
        let profile = crate::model::HolisticProfile {
            min_sleep_min: 0,
            ..Default::default()
        };
        let mut sleep = task(0, 480);
        sleep.kind = ActivityKind::Sleep;
        sleep.protection = ProtectionTier::Essential;
        sleep.fixed_start = Some(1320);
        let mut work = task(1, 60);
        work.release = 1120;
        work.cognitive_load = 1.0;
        let mut p = problem(vec![sleep, work], 1120, 1800);
        p.holistic = Some(profile);
        p.calendar = Calendar::new(
            vec![TimeWindow {
                start: 1120,
                end: 1800,
            }],
            vec![crate::model::EnergySlot {
                start: 1250,
                end: 1320,
                focus: 1.0,
            }],
        );
        let config = SolverConfig {
            iterations: 0,
            enable_exact_refinement: false,
            weights: ObjectiveWeights {
                physiological: 1.0,
                ..ObjectiveWeights::default()
            },
            ..SolverConfig::default()
        };
        let result = solve(&p, &config).unwrap();
        assert!(result.schedule.get(TaskId(1)).unwrap().end().unwrap() <= 1260);
    }

    #[test]
    fn exact_search_solves_zero_capacity_slack_bottleneck_where_edf_fails() {
        let mut tasks = vec![task(7, 2), task(3, 3), task(21, 5), task(9, 6)];
        for (task, due) in tasks.iter_mut().zip([2, 5, 12, 18]) {
            task.deadline = soft(due);
        }
        let mut p = problem(tasks, 0, 18);
        p.calendar = Calendar::new(
            vec![
                TimeWindow { start: 0, end: 8 },
                TimeWindow { start: 10, end: 18 },
            ],
            vec![],
        );
        assert!(solve_edf(&p).is_err());
        let config = SolverConfig {
            iterations: 0,
            ..SolverConfig::default()
        };
        let subset = [TaskId(7), TaskId(3), TaskId(21), TaskId(9)];
        let exact = solve_exact_subset(&p, &Schedule::default(), &subset, &config).unwrap();
        let objective = evaluate(&p, &exact, None);
        assert!(objective.is_feasible());
        assert_eq!(objective.makespan, 18.0);
        assert_eq!(objective.weighted_tardiness, 20.0);
        let hybrid = solve(&p, &config).unwrap();
        assert_eq!(
            hybrid.objective.scalarize(&config.weights),
            objective.scalarize(&config.weights)
        );
        assert_eq!(hybrid.stats.exact_refinements, 1);
        assert_eq!(hybrid.stats.milp_refinements, 1);
    }

    #[test]
    fn parallel_restarts_merge_archives_and_are_independent_of_worker_count() {
        let p = problem(
            (1..=5).map(|id| task(id, id as Minute + 2)).collect(),
            0,
            80,
        );
        let single = SolverConfig {
            iterations: 24,
            seed: u64::MAX - 2,
            enable_exact_refinement: false,
            ..SolverConfig::default()
        };
        let parallel = SolverConfig {
            parallel_restarts: 3,
            ..single.clone()
        };
        let run = |workers| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap()
                .install(|| solve(&p, &parallel).unwrap())
        };
        let mut one = run(1);
        let mut four = run(4);
        assert_eq!(four.stats.iterations_run, 72);
        assert_eq!(four.stats.destroy_usage.iter().sum::<usize>(), 72);
        assert_eq!(four.stats.repair_usage.iter().sum::<usize>(), 72);
        assert_eq!(four.stats.milp_refinements, 0);
        assert!(four.stats.best_scalar <= solve(&p, &single).unwrap().stats.best_scalar);
        assert!(!four.pareto_front.is_empty());
        for (i, (_, objective)) in four.pareto_front.iter().enumerate() {
            assert!(
                !four
                    .pareto_front
                    .iter()
                    .enumerate()
                    .any(|(j, (_, other))| i != j && other.dominates(objective))
            );
        }
        one.stats.elapsed_ms = 0;
        four.stats.elapsed_ms = 0;
        assert_eq!(one, four);
    }

    #[test]
    fn milp_polish_accepts_a_better_full_objective() {
        let mut p = problem(vec![task(1, 5), task(2, 5)], 0, 10);
        p.tasks[1].deadline = soft(5);
        let propagation = propagate(&p).unwrap();
        let engine = Engine::new(&p, &propagation, None);
        let mut best = Candidate::new(
            &engine,
            vec![
                Some(ScheduledTask {
                    task_id: TaskId(1),
                    chunks: vec![ScheduledChunk { start: 0, end: 5 }],
                }),
                Some(ScheduledTask {
                    task_id: TaskId(2),
                    chunks: vec![ScheduledChunk { start: 5, end: 10 }],
                }),
            ],
        );
        let config = SolverConfig::default();
        let search = AlnsSearch {
            engine: &engine,
            config: &config,
            budget: &Budget::new(None),
            eligible: &[0, 1],
            exact_set: &[0, 1],
            small: true,
        };
        let mut archive = ParetoArchive::default();
        let mut stats = SolveStats::default();
        let before = best.scalar(&config.weights);
        refine_milp(&search, &mut best, &mut archive, &mut stats);
        assert_eq!(stats.milp_refinements, 1);
        assert!(best.objective.is_feasible());
        assert_eq!(best.objective.weighted_tardiness, 0.0);
        assert!(best.scalar(&config.weights) < before);
    }

    #[test]
    fn alns_beats_classic_baselines_on_tardiness_context_energy_and_spacing_fixture() {
        let mut tasks = vec![
            task(2, 10),
            task(3, 10),
            task(5, 8),
            task(7, 8),
            task(11, 8),
        ];
        for (t, (due, priority, context)) in tasks.iter_mut().zip([
            (1430, 8.0, 1),
            (1475, 7.0, 1),
            (1415, 10.0, 0),
            (1480, 6.0, 0),
            (1450, 4.0, 1),
        ]) {
            t.deadline = soft(due);
            t.priority = priority;
            t.context = ContextTag(context);
            t.cognitive_load = f64::from(context != 0);
        }
        tasks[0].study_plan = Some(StudyPlanId(1));
        tasks[1].study_plan = Some(StudyPlanId(1));
        let mut p = problem(tasks, 1400, 1530);
        p.calendar = Calendar::new(
            vec![
                TimeWindow {
                    start: 1400,
                    end: 1475,
                },
                TimeWindow {
                    start: 1480,
                    end: 1530,
                },
            ],
            vec![
                EnergySlot {
                    start: 1415,
                    end: 1425,
                    focus: 1.0,
                },
                EnergySlot {
                    start: 1445,
                    end: 1465,
                    focus: 1.0,
                },
            ],
        );
        p.study_plans.push(StudyPlan {
            id: StudyPlanId(1),
            name: "Exams".into(),
            target_deadline: 1475,
            session_count: 2,
            session_duration: 10,
            ideal_spacing_minutes: vec![20],
            min_spacing: 5,
            max_spacing: 100,
        });
        p.dependencies.push(Dependency {
            from: TaskId(2),
            to: TaskId(3),
            kind: DepKind::FinishToStart,
            min_lag: 5,
            max_lag: Some(100),
        });
        let config = SolverConfig {
            iterations: 100,
            enable_exact_refinement: false,
            seed: 18,
            ..SolverConfig::default()
        };
        let edf = evaluate(&p, &solve_edf(&p).unwrap(), None);
        let wspt = evaluate(&p, &solve_wspt(&p).unwrap(), None);
        let result = solve(&p, &config).unwrap();
        assert!(result.objective.is_feasible());
        assert!(result.stats.best_scalar < edf.scalarize(&config.weights));
        assert!(result.stats.best_scalar < wspt.scalarize(&config.weights));
        assert!(result.objective.study_spacing_loss < edf.study_spacing_loss);
        assert_eq!(result.stats.iterations_run, 100);
        assert_eq!(result.stats.destroy_usage.iter().sum::<usize>(), 100);
        assert_eq!(result.stats.repair_usage.iter().sum::<usize>(), 100);
        assert!(result.stats.destroy_usage.iter().all(|&usage| usage > 0));
        assert!(result.stats.repair_usage.iter().all(|&usage| usage > 0));
        let repeat = solve(&p, &config).unwrap();
        assert_eq!(repeat.schedule, result.schedule);
        assert_eq!(repeat.pareto_front, result.pareto_front);
    }

    #[test]
    fn pareto_front_exposes_energy_makespan_tradeoff() {
        let mut t = task(2, 10);
        t.cognitive_load = 1.0;
        let mut p = problem(vec![t], 0, 40);
        p.calendar = Calendar::new(
            p.calendar.availability().to_vec(),
            vec![EnergySlot {
                start: 20,
                end: 30,
                focus: 1.0,
            }],
        );
        let config = SolverConfig {
            iterations: 12,
            enable_exact_refinement: false,
            ..SolverConfig::default()
        };
        let result = solve(&p, &config).unwrap();
        assert!(result.pareto_front.len() >= 2);
        assert!(
            result
                .pareto_front
                .iter()
                .any(|(_, obj)| obj.makespan == 10.0)
        );
        assert!(
            result
                .pareto_front
                .iter()
                .any(|(_, obj)| obj.energy_alignment_loss == 0.0)
        );
        for (_, a) in &result.pareto_front {
            assert!(result.pareto_front.iter().all(|(_, b)| !a.dominates(b)));
        }
    }

    #[test]
    fn solver_pins_locked_work_and_inserts_split_tasks_with_generalized_lags() {
        let mut locked = task(5, 4);
        locked.locked = true;
        let mut split = task(7, 8);
        split.split = SplitPolicy::Preemptible {
            min_chunk: 4,
            max_chunk: 4,
            split_penalty: 1.0,
        };
        let mut fixed = task(9, 3);
        fixed.fixed_start = Some(5);
        let mut p = problem(vec![split, fixed, locked], 0, 20);
        p.calendar = Calendar::new(
            vec![
                TimeWindow { start: 0, end: 9 },
                TimeWindow { start: 10, end: 20 },
            ],
            vec![],
        );
        p.dependencies = vec![
            Dependency {
                from: TaskId(7),
                to: TaskId(9),
                kind: DepKind::StartToStart,
                min_lag: 5,
                max_lag: Some(5),
            },
            Dependency {
                from: TaskId(9),
                to: TaskId(7),
                kind: DepKind::FinishToFinish,
                min_lag: 6,
                max_lag: Some(6),
            },
        ];
        let pinned = ScheduledTask {
            task_id: TaskId(5),
            chunks: vec![ScheduledChunk { start: 15, end: 19 }],
        };
        assert!(solve(&p, &SolverConfig::default()).is_err());
        let config = SolverConfig {
            baseline: Some(Schedule {
                tasks: vec![pinned.clone()],
            }),
            iterations: 12,
            ..SolverConfig::default()
        };
        let result = solve(&p, &config).unwrap();
        assert_eq!(result.schedule.get(TaskId(5)), Some(&pinned));
        assert_eq!(
            result.schedule.get(TaskId(7)).unwrap().chunks,
            [
                ScheduledChunk { start: 0, end: 4 },
                ScheduledChunk { start: 10, end: 14 },
            ]
        );
    }

    #[test]
    fn empty_conflicting_and_expired_searches_are_distinct() {
        let empty = problem(vec![], 0, 0);
        assert!(
            solve(&empty, &SolverConfig::default())
                .unwrap()
                .schedule
                .tasks
                .is_empty()
        );
        let bad = problem(vec![task(1, 2)], 0, 1);
        assert_eq!(
            solve(&bad, &SolverConfig::default()),
            Err(propagate(&bad).unwrap_err())
        );
        let config = SolverConfig {
            time_budget_ms: Some(0),
            ..SolverConfig::default()
        };
        let p = problem(vec![task(1, 2)], 0, 5);
        assert!(
            solve_exact_subset(&p, &Schedule::default(), &[TaskId(1)], &config)
                .unwrap_err()
                .message
                .contains("time budget")
        );
    }
}
