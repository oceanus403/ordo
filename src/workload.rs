use crate::model::{
    ActivityKind, Calendar, HardHumanConstraints, Minute, Problem, Task, TimeWindow,
};
use crate::objective::{daily_capacity, each_day};
use std::collections::HashMap;

/// A work interval and whether its task is fixed or locked.
pub(crate) type Work = (Minute, Minute, bool);

#[derive(Clone, Copy)]
pub(crate) struct WorkHistory<'a> {
    pub capacity: &'a Problem,
    pub intervals: &'a [Work],
}

#[derive(Clone, Copy, Default)]
struct Streak {
    start: Minute,
    end: Minute,
    work: Minute,
    movable: Minute,
}

impl Streak {
    fn excess(self, cap: Minute) -> Minute {
        self.work
            .saturating_sub(cap.max(0))
            .max(0)
            .min(self.movable)
    }
}

#[derive(Default)]
pub(crate) struct WorkAudit {
    pub longest: Minute,
    pub continuous_violations: usize,
    pub continuous_excess: Minute,
    pub daily_violations: usize,
    pub daily_excess: Minute,
}

pub(crate) fn exempt(task: &crate::model::Task) -> bool {
    task.locked || task.fixed_start.is_some()
}

pub(crate) fn consumes_work(task: &Task) -> bool {
    task.kind == ActivityKind::Task
        || (task.kind == ActivityKind::Routine && task.cognitive_load >= 0.5)
}

fn streaks(work: &[Work], gap: Minute) -> Vec<Streak> {
    let mut result: Vec<Streak> = Vec::new();
    for &(start, end, fixed) in work.iter().filter(|(s, e, _)| s < e) {
        if let Some(last) = result
            .last_mut()
            .filter(|r| start.saturating_sub(r.end) < gap)
        {
            let added = end.saturating_sub(start.max(last.end)).max(0);
            last.end = last.end.max(end);
            last.work = last.work.saturating_add(added);
            if !fixed {
                last.movable = last.movable.saturating_add(added);
            }
        } else {
            let len = end.saturating_sub(start);
            result.push(Streak {
                start,
                end,
                work: len,
                movable: if fixed { 0 } else { len },
            });
        }
    }
    result
}

fn daily_work(work: &[Work]) -> HashMap<Minute, Minute> {
    let mut daily = HashMap::new();
    for &(start, end, fixed) in work {
        if !fixed {
            each_day(start, end, |day, s, e| {
                let total = daily.entry(day).or_insert(0_i64);
                *total = total.saturating_add(e - s);
            });
        }
    }
    daily
}

fn quota(problem: &Problem, ratio: f64, day: Minute) -> Minute {
    (daily_capacity(problem, day) * ratio).floor() as Minute
}

pub(crate) fn audit(problem: &Problem, limits: HardHumanConstraints, sorted: &[Work]) -> WorkAudit {
    let mut result = WorkAudit::default();
    for streak in streaks(sorted, limits.recovery_gap()) {
        result.longest = result.longest.max(streak.work);
        if let Some(cap) = limits.max_continuous_work_min {
            let excess = streak.excess(cap);
            result.continuous_violations += usize::from(excess > 0);
            result.continuous_excess = result.continuous_excess.saturating_add(excess);
        }
    }
    if let Some(ratio) = limits.daily_ratio() {
        for (day, total) in daily_work(sorted) {
            let excess = total.saturating_sub(quota(problem, ratio, day)).max(0);
            result.daily_violations += usize::from(excess > 0);
            result.daily_excess = result.daily_excess.saturating_add(excess);
        }
    }
    result
}

/// Build a feasible movable-work envelope over the free calendar, pacing
/// each availability interval around existing work and daily residual capacity.
pub(crate) fn slots(
    problem: &Problem,
    free: &Calendar,
    sorted: &[Work],
    range: TimeWindow,
    minimum: Minute,
    reverse: bool,
) -> Calendar {
    slots_with_capacity(problem, problem, free, sorted, range, minimum, reverse)
}

pub(crate) fn slots_with_capacity(
    problem: &Problem,
    capacity: &Problem,
    free: &Calendar,
    sorted: &[Work],
    range: TimeWindow,
    minimum: Minute,
    reverse: bool,
) -> Calendar {
    let minimum = minimum.max(1);
    let limits = problem.execution_profile.hard_constraints;
    let gap = limits.recovery_gap();
    let runs = streaks(sorted, gap);
    let mut used = daily_work(sorted);
    let mut windows = Vec::new();
    let mut day_windows = Vec::new();
    for w in free.availability() {
        each_day(
            w.start.max(range.start),
            w.end.min(range.end),
            |day, s, e| {
                day_windows.push((day, s, e));
            },
        );
    }
    if reverse {
        day_windows.reverse();
    }
    let mut envelope: Option<(i128, i128)> = None;
    for (day, s, e) in day_windows {
        let total = used.entry(day).or_default();
        let mut budget = limits.daily_ratio().map_or(Minute::MAX, |ratio| {
            quota(capacity, ratio, day).saturating_sub(*total).max(0)
        });
        let mut start = i128::from(s);
        let mut end = i128::from(e);
        let mut room = i128::from(limits.max_continuous_work_min.unwrap_or(Minute::MAX).max(0));
        let gap = i128::from(gap);
        let mut anchor = None;
        if let Some(cap) = limits.max_continuous_work_min {
            let prev = runs.iter().rev().find(|r| r.start < s);
            let next = runs.iter().find(|r| r.end > e);
            // Mirror the slot before applying the same earliest-fit logic.
            let (prev, next) = if reverse { (next, prev) } else { (prev, next) };
            if reverse {
                (start, end) = (-end, -start);
            }
            if let Some(prior) = prev {
                let boundary = if reverse {
                    -i128::from(prior.start)
                } else {
                    i128::from(prior.end)
                };
                if start - boundary < gap {
                    room = i128::from(cap.saturating_sub(prior.work).max(0));
                    anchor = Some(boundary + gap);
                }
            }
            if let Some(later) = next {
                let boundary = if reverse {
                    -i128::from(later.end)
                } else {
                    i128::from(later.start)
                };
                end = end.min(boundary - gap);
            }
        } else if reverse {
            (start, end) = (-end, -start);
        }
        if let (Some(cap), Some((boundary, work))) = (limits.max_continuous_work_min, envelope)
            && start - boundary < gap
        {
            if anchor.is_some() {
                room = 0;
            } else {
                room = (i128::from(cap) - work).max(0);
            }
            anchor = Some(anchor.map_or(boundary + gap, |at| at.max(boundary + gap)));
        }
        if room < i128::from(minimum)
            && let Some(recovered) = anchor
        {
            start = start.max(recovered);
            room = i128::from(limits.max_continuous_work_min.unwrap_or(Minute::MAX).max(0));
        }
        while i128::from(minimum) <= room && budget >= minimum && end - start >= i128::from(minimum)
        {
            let stop = end.min(start + room).min(start + i128::from(budget));
            let len = (stop - start) as Minute;
            windows.push(if reverse {
                TimeWindow {
                    start: (-stop) as Minute,
                    end: (-start) as Minute,
                }
            } else {
                TimeWindow {
                    start: start as Minute,
                    end: stop as Minute,
                }
            });
            *total = total.saturating_add(len);
            budget -= len;
            if let Some(cap) = limits.max_continuous_work_min {
                envelope = Some((stop, i128::from(cap.max(0)) - room + i128::from(len)));
            }
            start = stop + gap;
            room = i128::from(limits.max_continuous_work_min.unwrap_or(Minute::MAX).max(0));
        }
    }
    Calendar::new(windows, vec![])
}
