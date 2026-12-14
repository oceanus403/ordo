use crate::model::{
    Calendar, DepKind, DurationDist, Minute, Problem, Schedule, ScheduledChunk, SplitPolicy, Task,
    TaskId, TimeWindow,
};
use rand::{Rng, RngCore, SeedableRng, rngs::SmallRng};
use rand_distr::{Beta, Distribution, LogNormal, StandardNormal};
use rayon::prelude::*;
use statrs::distribution::{Continuous, ContinuousCDF, Normal};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

pub(crate) fn stream_seed(seed: u64, index: usize) -> u64 {
    seed.wrapping_add((index as u64).wrapping_mul(0x9E3779B97F4A7C15))
}

#[derive(Clone, Debug)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }

    pub fn standard_normal(&mut self) -> f64 {
        StandardNormal.sample(self)
    }
}

impl RngCore for SplitMix64 {
    fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }

    fn next_u64(&mut self) -> u64 {
        Self::next_u64(self)
    }

    fn fill_bytes(&mut self, dest: &mut [u8]) {
        rand::rand_core::impls::fill_bytes_via_next(self, dest);
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DurationSampling {
    #[default]
    PertBeta,
    /// Unbounded lognormal with at least 0.5 log-scale standard deviation.
    LognormalStress,
}

pub fn sample_duration(
    dist: DurationDist,
    rng: &mut (impl Rng + ?Sized),
    sampling: DurationSampling,
) -> Minute {
    match dist {
        DurationDist::Deterministic(duration) => duration.max(0),
        DurationDist::Pert {
            optimistic,
            pessimistic,
            ..
        } if sampling == DurationSampling::PertBeta => {
            let lo = optimistic.max(0);
            (draw_duration(dist, rng, sampling).round() as Minute).clamp(lo, pessimistic.max(lo))
        }
        _ => draw_duration(dist, rng, sampling).round() as Minute,
    }
}

fn draw_duration(
    dist: DurationDist,
    rng: &mut (impl Rng + ?Sized),
    sampling: DurationSampling,
) -> f64 {
    let DurationDist::Pert {
        optimistic,
        likely,
        pessimistic,
    } = dist
    else {
        return dist.expected_minutes().max(0) as f64;
    };
    let low = optimistic.max(0);
    let high = pessimistic.max(low);
    if high == low {
        return low as f64;
    }
    let span = (i128::from(high) - i128::from(low)) as f64;
    let mode = (i128::from(likely.clamp(low, high)) - i128::from(low)) as f64 / span;
    match sampling {
        DurationSampling::PertBeta => {
            let beta = Beta::new(1.0 + 4.0 * mode, 1.0 + 4.0 * (1.0 - mode))
                .expect("PERT shapes are in [1, 5]");
            (low as f64 + span * beta.sample(rng)).clamp(low as f64, high as f64)
        }
        DurationSampling::LognormalStress => {
            let mean = low as f64 + span * (1.0 + 4.0 * mode) / 6.0;
            let log_sd = ((span / (6.0 * mean)).powi(2).ln_1p()).sqrt().max(0.5);
            LogNormal::new(mean.ln() - 0.5 * log_sd * log_sd, log_sd)
                .expect("positive span implies a finite positive mean and deviation")
                .sample(rng)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProactiveConfig {
    pub confidence_level: f64,
    /// Resource adjacency does not transmit risk across a gap larger than this.
    pub max_resource_gap: Minute,
}

impl Default for ProactiveConfig {
    fn default() -> Self {
        Self {
            confidence_level: 0.9,
            max_resource_gap: 60,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TaskBuffer {
    pub task_id: TaskId,
    pub accumulated_variance: f64,
    pub recommended_minutes: Minute,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeadlineRisk {
    pub task_id: TaskId,
    pub miss_probability: f64,
    /// Unconditional expected positive tardiness, not conditional tail CVaR.
    pub expected_tardiness: f64,
}

/// Independent PERT variances combined by root-sum-of-squares.
pub fn recommended_buffer(dist_chain: &[DurationDist], confidence_level: f64) -> Minute {
    let variance = dist_chain.iter().map(|d| d.variance()).sum::<f64>();
    buffer_minutes(variance, confidence_level)
}

fn buffer_minutes(variance: f64, confidence: f64) -> Minute {
    if variance <= 0.0 || confidence.is_nan() || confidence <= 0.5 {
        return 0;
    }
    if confidence >= 1.0 {
        return Minute::MAX;
    }
    (Normal::standard().inverse_cdf(confidence) * variance.sqrt()).ceil() as Minute
}

pub(crate) struct Plan {
    pub index: HashMap<TaskId, usize>,
    pub chunks: Vec<Vec<ScheduledChunk>>,
}

impl Plan {
    pub(crate) fn new(problem: &Problem, schedule: &Schedule) -> Self {
        let index: HashMap<_, _> = problem
            .tasks
            .iter()
            .enumerate()
            .map(|(i, t)| (t.id, i))
            .collect();
        let mut chunks = vec![Vec::new(); problem.tasks.len()];
        for entry in &schedule.tasks {
            if let Some(&i) = index.get(&entry.task_id) {
                chunks[i].extend(entry.chunks.iter().copied().filter(|c| c.start <= c.end));
            }
        }
        for (i, task) in problem.tasks.iter().enumerate() {
            if chunks[i].is_empty() && task.remaining_bounds().1 == 0 {
                let at = task
                    .fixed_start
                    .unwrap_or_else(|| task.release.max(problem.horizon_start));
                chunks[i].push(ScheduledChunk { start: at, end: at });
            }
            chunks[i].sort_unstable_by_key(|c| (c.start, c.end));
        }
        Self { index, chunks }
    }
}

pub(crate) fn span(start: Minute, end: Minute) -> i128 {
    i128::from(end) - i128::from(start)
}

pub(crate) fn deadline_weight(task: &Task) -> f64 {
    let weight = task.deadline.map_or(0.0, |d| d.tardiness_weight);
    if weight.is_finite() {
        weight.max(0.0)
    } else {
        0.0
    }
}

#[derive(Clone, Copy, Default)]
struct Signal {
    variance: f64,
    parent: Option<usize>,
    attenuation: f64,
    addition: Option<(usize, f64)>,
}

impl Signal {
    fn prior_contribution(self, task: usize, signals: &[Self]) -> f64 {
        let mut node = self.parent;
        let mut scale = self.attenuation;
        let mut total = 0.0;
        while let Some(i) = node.filter(|_| scale > 0.0) {
            let signal = signals[i];
            if let Some((_, amount)) = signal.addition.filter(|&(id, _)| id == task) {
                total += scale * amount;
            }
            scale *= signal.attenuation;
            node = signal.parent;
        }
        total
    }
}

#[derive(Clone, Copy)]
struct Influence {
    from: usize,
    gap: f64,
}

fn chain_variances(problem: &Problem, plan: &Plan, config: &ProactiveConfig) -> Vec<f64> {
    let mut timeline = Vec::new();
    let mut events = Vec::new();
    let mut endpoints = vec![None; problem.tasks.len()];
    let mut incoming: Vec<Vec<Influence>> = Vec::new();
    for (task, chunks) in plan.chunks.iter().enumerate() {
        let total: f64 = chunks.iter().map(|c| span(c.start, c.end) as f64).sum();
        let sd = remaining_sd(&problem.tasks[task]);
        let first = events.len();
        for (piece, chunk) in chunks.iter().enumerate() {
            let start = events.len();
            let work = span(chunk.start, chunk.end) as f64;
            let amount = if total > 0.0 { sd * work / total } else { 0.0 };
            events.push((chunk.start, None));
            events.push((chunk.end, Some((task, amount))));
            if work > 0.0 {
                timeline.push((chunk.start, chunk.end, start, task));
            }
            let mut before = Vec::new();
            if piece > 0 {
                before.push(Influence {
                    from: start - 1,
                    gap: (span(chunks[piece - 1].end, chunk.start) as f64).max(0.0),
                });
            }
            incoming.push(before);
            incoming.push(vec![Influence {
                from: start,
                gap: 0.0,
            }]);
        }
        if !chunks.is_empty() {
            endpoints[task] = Some((first, events.len() - 1));
        }
    }
    timeline.sort_unstable();
    for pair in timeline.windows(2) {
        let [(_, prev_end, prev, _), (next_start, _, next, task)] = [pair[0], pair[1]];
        let gap = span(prev_end, next_start);
        if gap >= 0 && gap <= i128::from(config.max_resource_gap) {
            if endpoints[task].is_some_and(|(first, _)| first == next)
                && problem.tasks[task].fixed_start.is_some()
            {
                continue;
            }
            incoming[next].push(Influence {
                from: prev + 1,
                gap: gap as f64,
            });
        }
    }
    for dep in &problem.dependencies {
        let Some((a, b, to)) = dependency_points(&plan.index, &endpoints, dep) else {
            continue;
        };
        if problem.tasks[to].fixed_start.is_some() {
            continue;
        }
        let gap = span(events[a].0, events[b].0) - i128::from(dep.min_lag);
        // Negative leads may point back in time. They inform replay, not a causal risk chain.
        if events[a].0 <= events[b].0 {
            incoming[b].push(Influence {
                from: a,
                gap: (gap as f64).max(0.0),
            });
        }
    }
    let mut successors = vec![Vec::new(); events.len()];
    let mut indegree: Vec<_> = incoming.iter().map(Vec::len).collect();
    for (i, edges) in incoming.iter().enumerate() {
        for edge in edges {
            successors[edge.from].push(i);
        }
    }
    let mut order: Vec<_> = (0..events.len()).map(|i| (events[i].0, i)).collect();
    order.sort_unstable();
    let mut fallback = order.into_iter();
    let mut ready: BinaryHeap<_> = (0..events.len())
        .filter(|&i| indegree[i] == 0)
        .map(|i| Reverse((events[i].0, i)))
        .collect();
    let mut signals = vec![Signal::default(); events.len()];
    let mut visited = vec![false; events.len()];
    for _ in 0..events.len() {
        let i = ready
            .pop()
            .map(|Reverse((_, i))| i)
            .or_else(|| {
                // A simultaneous dependency cycle has no unique causal predecessor.
                fallback.find(|&(_, i)| !visited[i]).map(|(_, i)| i)
            })
            .expect("an unvisited event remains");
        let addition = events[i].1;
        let own = addition.map_or(0.0, |(_, amount)| amount);
        let mut best = Signal {
            variance: own * own,
            addition,
            ..Signal::default()
        };
        for &edge in &incoming[i] {
            if !visited[edge.from] {
                continue;
            }
            let sigma = signals[edge.from].variance.sqrt();
            let residual = (sigma - edge.gap).max(0.0);
            if residual == 0.0 {
                continue;
            }
            let mut candidate = Signal {
                variance: residual * residual + own * own,
                parent: Some(edge.from),
                attenuation: residual / sigma,
                addition,
            };
            if let Some((task, amount)) =
                addition.filter(|&(task, amount)| amount > 0.0 && plan.chunks[task].len() > 1)
            {
                candidate.variance += 2.0 * amount * candidate.prior_contribution(task, &signals);
            }
            if candidate.variance > best.variance {
                best = candidate;
            }
        }
        signals[i] = best;
        visited[i] = true;
        for &next in &successors[i] {
            if !visited[next] {
                indegree[next] -= 1;
                if indegree[next] == 0 {
                    ready.push(Reverse((events[next].0, next)));
                }
            }
        }
    }
    endpoints
        .into_iter()
        .map(|e| e.map_or(0.0, |(_, end)| signals[end].variance))
        .collect()
}

fn remaining_fraction(task: &Task) -> f64 {
    let expected = task.duration.expected_minutes().max(0);
    if expected == 0 {
        0.0
    } else {
        task.remaining_duration() as f64 / expected as f64
    }
}

fn remaining_sd(task: &Task) -> f64 {
    if task.duration_bounds.is_some() {
        0.0
    } else {
        task.duration.std_dev() * remaining_fraction(task)
    }
}

fn dependency_points(
    index: &HashMap<TaskId, usize>,
    endpoints: &[Option<(usize, usize)>],
    dep: &crate::model::Dependency,
) -> Option<(usize, usize, usize)> {
    let (from, to) = (*index.get(&dep.from)?, *index.get(&dep.to)?);
    let (from_start, from_end) = endpoints[from]?;
    let (to_start, to_end) = endpoints[to]?;
    let (a, b) = match dep.kind {
        DepKind::FinishToStart => (from_end, to_start),
        DepKind::StartToStart => (from_start, to_start),
        DepKind::FinishToFinish => (from_end, to_end),
    };
    Some((a, b, to))
}

pub fn compute_buffers(
    problem: &Problem,
    schedule: &Schedule,
    config: &ProactiveConfig,
) -> Vec<TaskBuffer> {
    let plan = Plan::new(problem, schedule);
    problem
        .tasks
        .iter()
        .zip(chain_variances(problem, &plan, config))
        .map(|(task, accumulated_variance)| TaskBuffer {
            task_id: task.id,
            accumulated_variance,
            recommended_minutes: buffer_minutes(accumulated_variance, config.confidence_level),
        })
        .collect()
}

pub fn analytical_deadline_risk(
    problem: &Problem,
    schedule: &Schedule,
    config: &ProactiveConfig,
) -> Vec<DeadlineRisk> {
    deadline_risks(problem, &Plan::new(problem, schedule), config)
}

pub(crate) fn deadline_risks(
    problem: &Problem,
    plan: &Plan,
    config: &ProactiveConfig,
) -> Vec<DeadlineRisk> {
    let normal = Normal::standard();
    problem
        .tasks
        .iter()
        .zip(&plan.chunks)
        .zip(chain_variances(problem, plan, config))
        .filter_map(|((task, chunks), variance)| {
            let deadline = task.deadline?;
            let end = chunks.iter().map(|c| c.end).max()?;
            let slack = span(end, deadline.time) as f64;
            let sigma = variance.sqrt();
            let (miss_probability, expected_tardiness) = if sigma == 0.0 {
                (if slack < 0.0 { 1.0 } else { 0.0 }, (-slack).max(0.0))
            } else {
                let z = slack / sigma;
                let survival = normal.sf(z);
                let density = normal.pdf(z);
                (survival, (sigma * density - slack * survival).max(0.0))
            };
            Some(DeadlineRisk {
                task_id: task.id,
                miss_probability,
                expected_tardiness,
            })
        })
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RobustnessReport {
    pub mean_tardiness: f64,
    pub cvar_90_tardiness: f64,
    pub on_time_probability: f64,
    /// One entry per deadlined task, in problem order.
    pub per_task_on_time_prob: Vec<(TaskId, f64)>,
    /// Average start deviation over successfully replayed tasks.
    pub mean_start_deviation: f64,
    /// Draws the right-shift replay policy could not execute within the constraints.
    pub infeasible_rollouts: usize,
}

pub fn evaluate_robustness(
    problem: &Problem,
    schedule: &Schedule,
    num_rollouts: usize,
    seed: u64,
) -> RobustnessReport {
    evaluate_robustness_with_sampling(
        problem,
        schedule,
        num_rollouts,
        seed,
        DurationSampling::PertBeta,
    )
}

/// An impossible replay counts as a miss for each deadline. It is charged a
/// synthetic completion one horizon length beyond the last window or deadline.
/// No fictional start times enter the stability statistic.
pub fn evaluate_robustness_with_sampling(
    problem: &Problem,
    schedule: &Schedule,
    num_rollouts: usize,
    seed: u64,
    sampling: DurationSampling,
) -> RobustnessReport {
    let plan = Plan::new(problem, schedule);
    let deadlines: Vec<_> = problem
        .tasks
        .iter()
        .enumerate()
        .filter_map(|(i, t)| t.deadline.map(|d| (i, t.id, d.time, deadline_weight(t))))
        .collect();
    let mut report = RobustnessReport {
        per_task_on_time_prob: deadlines.iter().map(|&(_, id, _, _)| (id, 0.0)).collect(),
        ..RobustnessReport::default()
    };
    if num_rollouts == 0 {
        return report;
    }
    let capacity: i128 = problem
        .calendar
        .availability()
        .iter()
        .map(|w| span(w.start, w.end))
        .sum();
    let last_window = problem
        .calendar
        .availability()
        .last()
        .map_or(problem.horizon_end, |w| w.end);
    let failure_end = i128::from(
        deadlines
            .iter()
            .map(|&(_, _, d, _)| d)
            .max()
            .unwrap_or(last_window)
            .max(last_window)
            .max(problem.horizon_end),
    ) + span(problem.horizon_start, problem.horizon_end).max(1);
    let failure_loss: f64 = deadlines
        .iter()
        .map(|&(_, _, due, weight)| (failure_end - i128::from(due)) as f64 * weight)
        .sum();
    let rollouts: Vec<_> = (0..num_rollouts)
        .into_par_iter()
        .map_init(
            || Vec::with_capacity(problem.tasks.len()),
            |samples, index| {
                let mut rng = SmallRng::seed_from_u64(stream_seed(seed, index));
                samples.clear();
                samples.extend(problem.tasks.iter().enumerate().map(|(i, t)| {
                    if t.duration_bounds.is_some() {
                        plan.chunks[i]
                            .iter()
                            .map(|c| span(c.start, c.end))
                            .sum::<i128>()
                            .clamp(0, i128::from(Minute::MAX)) as Minute
                    } else if t.remaining_duration() == 0 {
                        0
                    } else if matches!(t.duration, DurationDist::Deterministic(_)) {
                        t.remaining_duration()
                    } else {
                        (draw_duration(t.duration, &mut rng, sampling) * remaining_fraction(t))
                            .round() as Minute
                    }
                }));
                let times = replay(problem, &plan, samples, capacity)?;
                let mut loss = 0.0;
                let mut missed = Vec::new();
                for (k, &(i, _, due, weight)) in deadlines.iter().enumerate() {
                    let late = span(due, times[i].1);
                    if late > 0 {
                        loss += late as f64 * weight;
                        missed.push(k);
                    }
                }
                let deviation = times
                    .iter()
                    .zip(&plan.chunks)
                    .map(|(&(start, _), chunks)| span(chunks[0].start, start).abs() as f64)
                    .sum::<f64>();
                Some((loss, deviation, missed))
            },
        )
        .collect();
    let mut losses = Vec::with_capacity(num_rollouts);
    let mut misses = vec![0; deadlines.len()];
    let mut on_time = 0;
    let mut deviation = 0.0;
    // Reduce in rollout-index order, including the floating-point sums.
    for rollout in rollouts {
        if let Some((loss, shift, missed)) = rollout {
            on_time += usize::from(missed.is_empty());
            for k in missed {
                misses[k] += 1;
            }
            deviation += shift;
            losses.push(loss);
        } else {
            report.infeasible_rollouts += 1;
            on_time += usize::from(deadlines.is_empty());
            losses.push(failure_loss);
        }
    }
    let count = num_rollouts as f64;
    report.mean_tardiness = losses.iter().sum::<f64>() / count;
    report.cvar_90_tardiness = upper_decile_mean(&mut losses);
    report.on_time_probability = on_time as f64 / count;
    for ((_, probability), missed) in report.per_task_on_time_prob.iter_mut().zip(misses) {
        *probability = (num_rollouts - report.infeasible_rollouts - missed) as f64 / count;
    }
    let realized = (num_rollouts - report.infeasible_rollouts) as f64 * problem.tasks.len() as f64;
    if realized > 0.0 {
        report.mean_start_deviation = deviation / realized;
    }
    report
}

fn upper_decile_mean(values: &mut [f64]) -> f64 {
    let (whole, partial) = (values.len() / 10, (values.len() % 10) as f64 / 10.0);
    values.sort_unstable_by(|a, b| b.total_cmp(a));
    let mut sum = values[..whole].iter().sum::<f64>();
    if partial > 0.0 {
        sum += values[whole] * partial;
    }
    sum / (whole as f64 + partial)
}

#[derive(Clone, Copy)]
struct ReplayChunk {
    planned_start: Minute,
    planned_end: Minute,
    duration: Minute,
    fixed_start: Option<Minute>,
}

#[derive(Clone, Copy)]
struct Shift {
    from: usize,
    to: usize,
    lag: i128,
}

fn replay(
    problem: &Problem,
    plan: &Plan,
    samples: &[Minute],
    capacity: i128,
) -> Option<Vec<(Minute, Minute)>> {
    if samples.iter().map(|&d| i128::from(d)).sum::<i128>() > capacity {
        return None;
    }
    let mut jobs: Vec<ReplayChunk> = Vec::new();
    let mut earliest = Vec::new();
    let mut endpoints = Vec::with_capacity(problem.tasks.len());
    let mut shifts = Vec::new();
    for ((task, planned), &work) in problem.tasks.iter().zip(&plan.chunks).zip(samples) {
        let first = jobs.len();
        let pieces = sampled_chunks(task, planned, work)?;
        for (piece, (chunk, duration)) in pieces.into_iter().enumerate() {
            let i = jobs.len();
            if i > first {
                shifts.push(Shift {
                    from: i - 1,
                    to: i,
                    lag: i128::from(jobs[i - 1].duration),
                });
            }
            let fixed_start = if piece == 0 { task.fixed_start } else { None };
            let planned_start = fixed_start.unwrap_or(chunk.start);
            earliest.push(i128::from(
                planned_start.max(task.release).max(problem.horizon_start),
            ));
            jobs.push(ReplayChunk {
                planned_start,
                planned_end: chunk.end,
                duration,
                fixed_start,
            });
        }
        endpoints.push(Some((first, jobs.len() - 1)));
    }
    let (mut fixed, mut flexible): (Vec<_>, Vec<_>) = (0..jobs.len())
        .filter(|&i| jobs[i].duration > 0)
        .partition(|&i| jobs[i].fixed_start.is_some());
    fixed.sort_unstable_by_key(|&i| jobs[i].fixed_start);
    flexible.sort_unstable_by_key(|&i| (jobs[i].planned_start, jobs[i].planned_end, i));
    for pair in flexible.windows(2) {
        shifts.push(Shift {
            from: pair[0],
            to: pair[1],
            lag: i128::from(jobs[pair[0]].duration),
        });
    }
    let mut calendar = problem.calendar.clone();
    for i in fixed {
        let start = jobs[i].fixed_start?;
        let end = start.checked_add(jobs[i].duration)?;
        if !calendar.is_available(start, end) {
            return None;
        }
        calendar.block_window(TimeWindow { start, end });
    }
    let temporal_endpoints: Vec<_> = (0..endpoints.len())
        .map(|i| Some((2 * i, 2 * i + 1)))
        .collect();
    let offset = |event: usize| {
        let (task, finish) = (event / 2, event & 1 != 0);
        let (s, f) = endpoints[task].expect("all tasks have replay endpoints");
        if finish {
            (f, i128::from(jobs[f].duration))
        } else {
            (s, 0)
        }
    };
    for dep in &problem.dependencies {
        let (a, b, _) = dependency_points(&plan.index, &temporal_endpoints, dep)?;
        let ((u, a_offset), (v, b_offset)) = (offset(a), offset(b));
        let offset_delta = a_offset - b_offset;
        shifts.push(Shift {
            from: u,
            to: v,
            lag: i128::from(dep.min_lag) + offset_delta,
        });
        if let Some(max) = dep.max_lag {
            shifts.push(Shift {
                from: v,
                to: u,
                lag: -i128::from(max) - offset_delta,
            });
        }
    }
    project_replay(&jobs, &calendar, &shifts, &mut earliest)?;
    endpoints
        .into_iter()
        .map(|pair| {
            let (first, last) = pair?;
            Some((
                Minute::try_from(earliest[first]).ok()?,
                Minute::try_from(earliest[last] + i128::from(jobs[last].duration)).ok()?,
            ))
        })
        .collect()
}

fn sampled_chunks(
    task: &Task,
    planned: &[ScheduledChunk],
    work: Minute,
) -> Option<Vec<(ScheduledChunk, Minute)>> {
    let first = *planned.first()?;
    let SplitPolicy::Preemptible {
        min_chunk,
        max_chunk,
        ..
    } = task.split
    else {
        return Some(vec![(first, work)]);
    };
    if work == 0 {
        return Some(vec![(first, 0)]);
    }
    if min_chunk <= 0 || max_chunk < min_chunk {
        return None;
    }
    let min_count = work / max_chunk + Minute::from(work % max_chunk != 0);
    let max_count = work / min_chunk;
    if min_count > max_count {
        return None;
    }
    let count = (planned.len() as i128).clamp(i128::from(min_count), i128::from(max_count));
    let count = usize::try_from(count).ok()?;
    let mut pieces = Vec::new();
    pieces.try_reserve_exact(count).ok()?;
    let total: i128 = planned.iter().map(|c| span(c.start, c.end)).sum();
    let extra = count > planned.len();
    let mut remaining = work;
    for i in 0..count {
        let chunk = planned[i.min(planned.len() - 1)];
        let pending = (count - 1 - i) as i128;
        let lo =
            (i128::from(remaining) - pending * i128::from(max_chunk)).max(i128::from(min_chunk));
        let hi =
            (i128::from(remaining) - pending * i128::from(min_chunk)).min(i128::from(max_chunk));
        let desired = if total == 0 || extra {
            i128::from(remaining) / (pending + 1)
        } else {
            i128::from(work) * span(chunk.start, chunk.end) / total
        };
        let duration = desired.clamp(lo, hi) as Minute;
        remaining -= duration;
        pieces.push((chunk, duration));
    }
    Some(pieces)
}

fn project_replay(
    jobs: &[ReplayChunk],
    calendar: &Calendar,
    shifts: &[Shift],
    earliest: &mut [i128],
) -> Option<()> {
    // Each calendar correction skips the remainder of one window. Between
    // corrections, longest-path relaxation either settles or finds a positive cycle.
    loop {
        for round in 0..jobs.len() {
            let mut changed = false;
            for &Shift { from, to, lag } in shifts {
                let candidate = earliest[from] + lag;
                if candidate > earliest[to] {
                    earliest[to] = candidate;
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
        for (job, start) in jobs.iter().zip(earliest.iter_mut()) {
            let at = Minute::try_from(*start).ok()?;
            if let Some(fixed) = job.fixed_start {
                if at != fixed {
                    return None;
                }
            } else {
                let fit = calendar.earliest_fit(at, job.duration)?;
                projected |= fit != at;
                *start = i128::from(fit);
            }
        }
        if !projected {
            return Some(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ContextTag, Deadline, DeadlineKind, Dependency, ScheduledTask};

    fn task(id: usize, duration: DurationDist) -> Task {
        Task {
            id: TaskId(id),
            name: format!("Task {id}"),
            project: None,
            context: ContextTag(0),
            duration,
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

    fn deadline(time: Minute) -> Option<Deadline> {
        Some(Deadline {
            time,
            kind: DeadlineKind::Soft,
            tardiness_weight: 1.0,
        })
    }

    fn dependency(
        from: usize,
        to: usize,
        kind: DepKind,
        min_lag: Minute,
        max_lag: Option<Minute>,
    ) -> Dependency {
        Dependency {
            from: TaskId(from),
            to: TaskId(to),
            kind,
            min_lag,
            max_lag,
        }
    }

    #[test]
    fn seeded_samplers_reproduce_bounded_pert_and_unbounded_stress() {
        let dist = DurationDist::Pert {
            optimistic: 8,
            likely: 12,
            pessimistic: 32,
        };
        let mut rng = SplitMix64::new(0);
        assert_eq!(rng.next_u64(), 0xe220a8397b1dcdaf);
        let mut same = rng.clone();
        let samples: Vec<_> = (0..4000)
            .map(|_| {
                let sample = sample_duration(dist, &mut rng, DurationSampling::PertBeta);
                assert_eq!(
                    sample,
                    sample_duration(dist, &mut same, DurationSampling::PertBeta)
                );
                assert!((8..=32).contains(&sample));
                sample as f64
            })
            .collect();
        assert!((samples.iter().sum::<f64>() / samples.len() as f64 - dist.mean()).abs() < 0.2);
        assert!((0..400).any(|_| sample_duration(
            dist,
            &mut rng,
            DurationSampling::LognormalStress
        ) > 32));
        assert_eq!(
            sample_duration(
                DurationDist::Deterministic(Minute::MAX - 1),
                &mut rng,
                DurationSampling::PertBeta
            ),
            Minute::MAX - 1
        );
    }

    #[test]
    fn analytical_tails_match_normal_reference_and_shrink_with_deadline_buffer() {
        let mut t = task(
            3,
            DurationDist::Pert {
                optimistic: 0,
                likely: 30,
                pessimistic: 60,
            },
        );
        t.deadline = deadline(30);
        let mut p = problem(vec![t]);
        let s = schedule(&[(3, 0, 30)]);
        let config = ProactiveConfig::default();
        let mut risks = Vec::new();
        for due in [30, 40, 50, 110] {
            p.tasks[0].deadline = deadline(due);
            risks.push(analytical_deadline_risk(&p, &s, &config)[0]);
        }
        for pair in risks.windows(2) {
            assert!(pair[0].miss_probability > pair[1].miss_probability);
            assert!(pair[0].expected_tardiness > pair[1].expected_tardiness);
        }
        assert!(
            (risks[1].miss_probability - 0.15865525393145707).abs() < 2e-10,
            "{risks:?}"
        );
        assert!(
            (risks[1].expected_tardiness - 0.833154705876863).abs() < 2e-9,
            "{risks:?}"
        );
        assert!(
            (risks[3].miss_probability / 6.22096057427178e-16 - 1.0).abs() < 2e-9,
            "{risks:?}"
        );
        assert_eq!(recommended_buffer(&[p.tasks[0].duration], 0.9), 13);
        assert_eq!(recommended_buffer(&[p.tasks[0].duration], 0.95), 17);
        assert_eq!(recommended_buffer(&[], 0.99), 0);

        p.tasks[0].duration = DurationDist::Deterministic(30);
        p.tasks[0].deadline = deadline(29);
        let late = analytical_deadline_risk(&p, &s, &config)[0];
        assert_eq!((late.miss_probability, late.expected_tardiness), (1.0, 1.0));
        p.tasks[0].deadline = deadline(30);
        let on_deadline = analytical_deadline_risk(&p, &s, &config)[0];
        assert_eq!(
            (on_deadline.miss_probability, on_deadline.expected_tardiness),
            (0.0, 0.0)
        );
    }

    #[test]
    fn critical_chain_combines_independent_variance_and_absorbs_gaps() {
        let dist = DurationDist::Pert {
            optimistic: 0,
            likely: 30,
            pessimistic: 60,
        };
        let mut p = problem(vec![task(1, dist), task(2, dist)]);
        p.dependencies
            .push(dependency(1, 2, DepKind::FinishToStart, 0, None));
        let config = ProactiveConfig::default();
        let tight = schedule(&[(1, 10, 40), (2, 40, 70)]);
        let buffered = schedule(&[(1, 5, 35), (2, 40, 70)]);
        assert_eq!(
            compute_buffers(&p, &tight, &config)[1].accumulated_variance,
            200.0
        );
        assert_eq!(
            compute_buffers(&p, &buffered, &config)[1].accumulated_variance,
            125.0
        );
        p.dependencies.clear();
        assert_eq!(
            compute_buffers(&p, &tight, &config)[1].accumulated_variance,
            200.0
        );
        p.tasks[1].fixed_start = Some(40);
        assert_eq!(
            compute_buffers(&p, &tight, &config)[1].accumulated_variance,
            100.0
        );
        p.tasks[0].progress_done = 15;
        let mut split = schedule(&[(1, 10, 17)]);
        split.tasks[0]
            .chunks
            .push(ScheduledChunk { start: 17, end: 25 });
        assert!(
            (compute_buffers(&p, &split, &config)[0].accumulated_variance - 25.0).abs() < 1e-12
        );
    }

    #[test]
    fn buffered_plan_improves_same_seed_rollouts() {
        let mut p = problem(vec![
            task(
                8,
                DurationDist::Pert {
                    optimistic: 10,
                    likely: 20,
                    pessimistic: 50,
                },
            ),
            task(3, DurationDist::Deterministic(10)),
        ]);
        p.tasks[1].deadline = deadline(60);
        p.dependencies
            .push(dependency(8, 3, DepKind::FinishToStart, 0, None));
        let tight = schedule(&[(8, 27, 50), (3, 50, 60)]);
        let buffered = schedule(&[(8, 15, 38), (3, 50, 60)]);
        let a = evaluate_robustness(&p, &tight, 2000, 44);
        let b = evaluate_robustness(&p, &buffered, 2000, 44);
        assert_eq!(a, evaluate_robustness(&p, &tight, 2000, 44));
        assert!(b.on_time_probability > a.on_time_probability);
        assert!(b.cvar_90_tardiness < a.cvar_90_tardiness);
        assert!(b.mean_start_deviation < a.mean_start_deviation);
        assert_eq!(b.infeasible_rollouts, 0);
        assert_eq!(
            b.per_task_on_time_prob,
            [(TaskId(3), b.on_time_probability)]
        );
    }

    #[test]
    fn parallel_rollouts_match_across_worker_counts() {
        let mut p = problem(vec![task(
            9,
            DurationDist::Pert {
                optimistic: 5,
                likely: 10,
                pessimistic: 45,
            },
        )]);
        p.tasks[0].deadline = deadline(20);
        let schedule = schedule(&[(9, 0, 15)]);
        let replay = |workers, sampling| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap()
                .install(|| {
                    evaluate_robustness_with_sampling(&p, &schedule, 257, u64::MAX - 3, sampling)
                })
        };
        for sampling in [
            DurationSampling::PertBeta,
            DurationSampling::LognormalStress,
        ] {
            let one = replay(1, sampling);
            let four = replay(4, sampling);
            assert_eq!(one, four);
            assert!(one.on_time_probability > 0.0 && one.on_time_probability < 1.0);
            assert_eq!(one.mean_tardiness.to_bits(), four.mean_tardiness.to_bits());
            assert_eq!(
                one.cvar_90_tardiness.to_bits(),
                four.cvar_90_tardiness.to_bits()
            );
        }
    }

    #[test]
    fn replay_reserves_fixed_work_and_respects_generalized_dependencies() {
        let mut p = problem(vec![
            task(7, DurationDist::Deterministic(3)),
            task(8, DurationDist::Deterministic(3)),
            task(91, DurationDist::Deterministic(3)),
            task(18, DurationDist::Deterministic(0)),
            task(19, DurationDist::Deterministic(0)),
        ]);
        p.tasks[2].fixed_start = Some(10);
        p.calendar = Calendar::new(
            vec![
                TimeWindow { start: 0, end: 15 },
                TimeWindow { start: 20, end: 40 },
            ],
            vec![],
        );
        p.dependencies = vec![
            dependency(7, 8, DepKind::FinishToStart, 1, None),
            dependency(8, 18, DepKind::StartToStart, 2, Some(2)),
            dependency(8, 19, DepKind::FinishToFinish, 1, Some(1)),
        ];
        let s = schedule(&[(7, 0, 3), (8, 5, 8), (91, 10, 13), (18, 8, 8), (19, 8, 8)]);
        let plan = Plan::new(&p, &s);
        assert_eq!(
            replay(&p, &plan, &[7, 3, 3, 0, 0], 35).unwrap(),
            [(0, 7), (20, 23), (10, 13), (22, 22), (24, 24)]
        );
    }

    #[test]
    fn replay_can_shift_predecessor_to_enforce_max_lag_and_reports_impossible_cases() {
        let mut p = problem(vec![
            task(1, DurationDist::Deterministic(3)),
            task(2, DurationDist::Deterministic(3)),
        ]);
        p.dependencies
            .push(dependency(1, 2, DepKind::FinishToStart, 0, Some(2)));
        p.tasks[0].progress_done = 1;
        p.tasks[1].deadline = deadline(13);
        let s = schedule(&[(1, 0, 2), (2, 10, 13)]);
        let report = evaluate_robustness(&p, &s, 3, 23);
        assert_eq!(report.mean_start_deviation, 3.0);
        assert_eq!(report.on_time_probability, 1.0);
        p.tasks[0].fixed_start = Some(0);
        let report = evaluate_robustness(&p, &s, 3, 23);
        assert_eq!(report.infeasible_rollouts, 3);
        assert_eq!(report.on_time_probability, 0.0);
        assert_eq!(report.cvar_90_tardiness, 187.0);
        assert_eq!(report.mean_start_deviation, 0.0);
        assert_eq!(
            evaluate_robustness(&p, &s, 0, 23).per_task_on_time_prob,
            [(TaskId(2), 0.0)]
        );
        assert_eq!(
            evaluate_robustness(&problem(vec![]), &Schedule::default(), 1, 0).on_time_probability,
            1.0
        );
    }

    #[test]
    fn replay_preserves_interleaved_chunks_and_split_bounds() {
        let mut p = problem(vec![
            task(1, DurationDist::Deterministic(8)),
            task(2, DurationDist::Deterministic(4)),
        ]);
        p.tasks[0].split = SplitPolicy::Preemptible {
            min_chunk: 3,
            max_chunk: 5,
            split_penalty: 0.0,
        };
        let mut s = schedule(&[(1, 0, 4), (2, 4, 8)]);
        s.tasks[0].chunks.push(ScheduledChunk { start: 8, end: 12 });
        let plan = Plan::new(&p, &s);
        assert_eq!(replay(&p, &plan, &[11, 4], 100).unwrap(), [(0, 16), (4, 8)]);
        assert!(replay(&p, &plan, &[2, 4], 100).is_none());
        assert_eq!(upper_decile_mean(&mut [9.0; 11]), 9.0);
    }
}
