//! Measurements from scheduled intervals, independent of the optimizer's cost model.

use crate::model::{Minute, Problem, Schedule, SplitPolicy, Task};

const DAY: Minute = 1440;
const BREAK: Minute = 10;
const SWITCH_GAP: Minute = 15;
const HIGH_LOAD: f64 = 0.7;

pub struct Chunk<'a> {
    pub task: &'a Task,
    pub start: Minute,
    pub end: Minute,
}

#[derive(Clone, Default)]
pub struct Day {
    pub number: Minute,
    pub minutes: Minute,
    pub capacity: Minute,
    pub breaks: usize,
    pub switches: usize,
}

#[derive(Default)]
pub struct Structure {
    pub chunk_minutes: [Minute; 4],
    pub short_chunks: usize,
    pub inherently_short_tasks: usize,
    /// Avoidably short episodes or excess episodes relative to the chunk cap.
    pub pathological_short_splits: usize,
    pub split_short_chunks: usize,
    pub split_micro_chunks: usize,
    pub long_deep_streaks: usize,
    pub longest_deep_streak: Minute,
    pub breaks: usize,
    pub mean_break: f64,
    pub longest_work: Minute,
    pub max_continuous_work_min: Minute,
    pub continuous_work_violations: usize,
    pub daily_work_violations: usize,
    pub switches: usize,
    pub daily_minutes: [f64; 4],
    pub daily_cv: f64,
    pub active_daily_cv: f64,
    pub high_capacity_days: usize,
    pub on_time: usize,
    pub tardy: usize,
    pub min_slack: Option<Minute>,
    pub split_tasks: usize,
    pub chunks_per_split: f64,
    pub excess_chunks: usize,
    pub contiguous_splits: usize,
}

pub struct Inspection<'a> {
    pub chunks: Vec<Chunk<'a>>,
    pub days: Vec<Day>,
    pub structure: Structure,
}

pub fn inspect<'a>(problem: &'a Problem, schedule: &Schedule) -> Inspection<'a> {
    let mut s = Structure::default();
    let mut chunks = Vec::new();
    for task in &problem.tasks {
        let Some(entry) = schedule.get(task.id) else {
            continue;
        };
        if let (Some(due), Some(end)) = (task.deadline, entry.end()) {
            let slack = due.time.saturating_sub(end);
            s.min_slack = Some(s.min_slack.map_or(slack, |old| old.min(slack)));
            s.on_time += usize::from(slack >= 0);
            s.tardy += usize::from(slack < 0);
        }
        let mut parts: Vec<_> = entry.chunks.iter().filter(|c| c.end > c.start).collect();
        parts.sort_unstable_by_key(|c| (c.start, c.end));
        let total = entry.total_duration();
        s.inherently_short_tasks +=
            usize::from(parts.len() == 1 && total == task.remaining_duration() && total < 25);
        if parts.len() > 1 {
            let mut episodes: Vec<crate::model::ScheduledChunk> = Vec::new();
            for part in &parts {
                if let Some(last) = episodes.last_mut().filter(|last| last.end == part.start) {
                    last.end = part.end;
                } else {
                    episodes.push(**part);
                }
            }
            let required = match task.split {
                SplitPolicy::Preemptible { max_chunk, .. } if max_chunk > 0 => {
                    (1 + (total - 1) / max_chunk) as usize
                }
                _ => 1,
            };
            let threshold = 25.min(total / required as Minute);
            let short = episodes
                .iter()
                .filter(|c| c.end - c.start < threshold)
                .count();
            s.pathological_short_splits += short.max(episodes.len().saturating_sub(required));
        }
        if let SplitPolicy::Preemptible { max_chunk, .. } = task.split
            && parts.len() > 1
        {
            s.split_tasks += 1;
            s.chunks_per_split += parts.len() as f64;
            let minimum = if max_chunk > 0 {
                1 + (total - 1) / max_chunk
            } else {
                1
            };
            s.excess_chunks += parts.len().saturating_sub(minimum as usize);
            s.contiguous_splits += parts.windows(2).filter(|p| p[0].end == p[1].start).count();
            s.split_short_chunks += parts.iter().filter(|c| c.end - c.start < 25).count();
            s.split_micro_chunks += parts.iter().filter(|c| c.end - c.start < 15).count();
        }
        chunks.extend(parts.into_iter().map(|c| Chunk {
            task,
            start: c.start,
            end: c.end,
        }));
    }
    if s.split_tasks > 0 {
        s.chunks_per_split /= s.split_tasks as f64;
    }
    chunks.sort_unstable_by_key(|c| (c.start, c.end, c.task.id));
    let workload = audit_workload(problem, chunks.iter().map(|c| (c.start, c.end, c.task)));
    s.max_continuous_work_min = workload.longest;
    s.continuous_work_violations = workload.continuous_violations;
    s.daily_work_violations = workload.daily_violations;
    let mut lengths = chunks.iter().map(|c| c.end - c.start).collect::<Vec<_>>();
    lengths.sort_unstable();
    if !lengths.is_empty() {
        let n = lengths.len();
        s.chunk_minutes = [
            lengths[0],
            lengths[n.div_ceil(2) - 1],
            lengths[(9 * n).div_ceil(10) - 1],
            lengths[n - 1],
        ];
        s.short_chunks = lengths.partition_point(|&len| len < 25);
    }

    let mut days = Vec::new();
    if problem.horizon_start < problem.horizon_end {
        let first = problem.horizon_start.div_euclid(DAY);
        let last = (problem.horizon_end - 1).div_euclid(DAY);
        let clip = |from: Minute, to: Minute, start: Minute, end: Minute| {
            to.min(end).saturating_sub(from.max(start)).max(0)
        };
        for day in first..=last {
            let start = day.saturating_mul(DAY).max(problem.horizon_start);
            let end = (day + 1).saturating_mul(DAY).min(problem.horizon_end);
            days.push(Day {
                number: day,
                minutes: chunks
                    .iter()
                    .map(|c| clip(start, end, c.start, c.end))
                    .sum(),
                capacity: problem
                    .calendar
                    .availability()
                    .iter()
                    .map(|w| clip(start, end, w.start, w.end))
                    .sum(),
                breaks: 0,
                switches: 0,
            });
        }
        for pair in chunks.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            let day = b.start.div_euclid(DAY);
            let gap = b.start - a.end;
            if day != (a.end - 1).div_euclid(DAY) {
                continue;
            }
            let Ok(index) = days.binary_search_by_key(&day, |d| d.number) else {
                continue;
            };
            if gap >= BREAK {
                days[index].breaks += 1;
                s.breaks += 1;
                s.mean_break += gap as f64;
            }
            if (0..SWITCH_GAP).contains(&gap)
                && (a.task.project != b.task.project || a.task.context != b.task.context)
            {
                days[index].switches += 1;
                s.switches += 1;
            }
        }
    }
    if s.breaks > 0 {
        s.mean_break /= s.breaks as f64;
    }
    let mut work_start = None;
    let mut deep_minutes = 0;
    for (i, c) in chunks.iter().enumerate() {
        if i == 0 || c.start > chunks[i - 1].end {
            work_start = Some(c.start);
        }
        s.longest_work = s.longest_work.max(c.end - work_start.unwrap_or(c.start));
        if i > 0 && c.start - chunks[i - 1].end >= BREAK {
            s.long_deep_streaks += usize::from(deep_minutes > 120);
            deep_minutes = 0;
        }
        if c.task.cognitive_load >= HIGH_LOAD {
            deep_minutes += c.end - c.start;
            s.longest_deep_streak = s.longest_deep_streak.max(deep_minutes);
        }
    }
    s.long_deep_streaks += usize::from(deep_minutes > 120);
    s.high_capacity_days = days
        .iter()
        .filter(|d| (d.minutes as f64) > 0.8 * d.capacity as f64)
        .count();
    let stats = |days: Vec<&Day>| {
        if days.is_empty() {
            return ([0.0; 4], 0.0);
        }
        let n = days.len() as f64;
        let mean = days.iter().map(|d| d.minutes as f64).sum::<f64>() / n;
        let sd = (days
            .iter()
            .map(|d| (d.minutes as f64 - mean).powi(2))
            .sum::<f64>()
            / n)
            .sqrt();
        let min = days.iter().map(|d| d.minutes).min().unwrap_or_default() as f64;
        let max = days.iter().map(|d| d.minutes).max().unwrap_or_default() as f64;
        (
            [min, max, mean, sd],
            if mean > 0.0 { sd / mean } else { 0.0 },
        )
    };
    (s.daily_minutes, s.daily_cv) = stats(days.iter().collect());
    (_, s.active_daily_cv) = stats(days.iter().filter(|d| d.capacity > 0).collect());
    Inspection {
        chunks,
        days,
        structure: s,
    }
}

pub(crate) fn audit_workload<'a>(
    problem: &Problem,
    chunks: impl Iterator<Item = (Minute, Minute, &'a Task)>,
) -> crate::workload::WorkAudit {
    let mut work: Vec<_> = chunks
        .filter(|&(_, _, t)| crate::workload::consumes_work(t))
        .map(|(s, e, t)| (s, e, crate::workload::exempt(t)))
        .collect();
    work.sort_unstable();
    crate::workload::audit(problem, problem.execution_profile.hard_constraints, &work)
}
