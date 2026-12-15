//! One-week personal schedules and structural measurements of their placements.

use super::{DAY, blank, deadline, dependency, meeting, task};
use crate::model::{
    ActivityKind, Calendar, ContextTag, DeadlineKind, DepKind, HardHumanConstraints,
    HolisticProfile, Minute, Problem, ProjectId, ProtectionTier, RecurrenceRule, RecurringActivity,
    Schedule, SplitPolicy, TimeWindow,
};
use crate::physiology::evaluate_physiology;
use std::collections::BTreeMap;

mod closed_loop;
pub use closed_loop::{
    ClosedLoopMode, ClosedLoopSummary, simulate_closed_loop_holistic,
    simulate_dependency_closed_loop_holistic,
};

const WEEK: Minute = 7 * DAY;

/// Two work projects, meetings and weekday exercise alongside daily needs.
pub fn holistic_professional_week() -> Problem {
    professional_week(HolisticProfile::default())
}

/// The professional workload with a later alertness peak, bedtime and meals.
pub fn holistic_night_owl_week() -> Problem {
    let profile = HolisticProfile::night_owl();
    let mut problem = professional_week(profile);
    let meal_delay = (profile.bedtime_midpoint() - HolisticProfile::default().bedtime_midpoint())
        .rem_euclid(DAY);
    for meal in problem
        .tasks
        .iter_mut()
        .filter(|t| t.kind == ActivityKind::Meal)
    {
        meal.release += meal_delay;
        if let Some(due) = &mut meal.deadline {
            due.time += meal_delay;
        }
    }
    problem
}

fn professional_week(profile: HolisticProfile) -> Problem {
    let mut problem = blank(WEEK, Calendar::full_24h_with_circadian(7, &profile, &[]));
    problem.holistic = Some(profile);
    problem.execution_profile.hard_constraints = HardHumanConstraints::sustainable();
    let mut next = 0;
    problem.tasks = profile.materialize_daily_needs(7, &mut next);

    for (project, phases) in [
        [
            ("Scope platform migration", 0, 80),
            ("Implement migration", 1, 180),
            ("Write migration tests", 2, 110),
            ("Review rollout plan", 4, 60),
        ],
        [
            ("Outline client proposal", 0, 70),
            ("Model costs", 1, 90),
            ("Draft proposal", 2, 140),
            ("Send proposal for review", 4, 45),
        ],
    ]
    .into_iter()
    .enumerate()
    {
        let mut ids = Vec::new();
        for (name, day, minutes) in phases {
            let mut work = task(next, name, minutes);
            next += 1;
            work.project = Some(ProjectId(project));
            work.context = ContextTag(project + 1);
            work.cognitive_load = 0.85;
            work.release = day * DAY + 9 * 60;
            work.deadline = deadline(day * DAY + 17 * 60, DeadlineKind::Soft, 2.0);
            if minutes > 120 {
                work.split = SplitPolicy::Preemptible {
                    min_chunk: 40,
                    max_chunk: 90,
                    split_penalty: 1.0,
                };
            }
            ids.push(work.id);
            problem.tasks.push(work);
        }
        for (from, to) in [(0, 1), (0, 2), (1, 3), (2, 3)] {
            problem
                .dependencies
                .push(dependency(ids[from], ids[to], DepKind::FinishToStart, 0));
        }
    }
    for (day, time, name) in [
        (0, 10 * 60, "Project kickoff"),
        (2, 15 * 60, "Client check-in"),
        (4, 14 * 60, "Team review"),
    ] {
        meeting(&mut problem, name, day * DAY + time, 35, 3);
        problem.tasks.last_mut().unwrap().protection = ProtectionTier::Committed;
    }
    next = problem.tasks.len();
    let mut exercise = task(next, "Exercise", 45);
    exercise.kind = ActivityKind::Routine;
    exercise.protection = ProtectionTier::Committed;
    problem.tasks.extend(
        RecurringActivity {
            template: exercise,
            rule: RecurrenceRule::Weekly {
                days_mask: 0b001_0101,
            },
            window: TimeWindow {
                start: 17 * 60,
                end: 20 * 60,
            },
        }
        .materialize(0, WEEK, &mut next),
    );
    problem
}

/// The same week with a late outage, urgent follow-up and excess weekend demand.
pub fn holistic_overloaded_week() -> Problem {
    let mut problem = holistic_professional_week();
    let sunday = 6 * DAY;
    problem.calendar.block_window(TimeWindow {
        start: sunday + 16 * 60,
        end: sunday + 17 * 60 + 30,
    });
    let mut urgent = task(problem.tasks.len(), "Urgent incident triage", 35);
    urgent.release = sunday + 17 * 60 + 30;
    urgent.deadline = deadline(sunday + 21 * 60, DeadlineKind::Hard, 0.0);
    urgent.protection = ProtectionTier::Committed;
    urgent.cognitive_load = 0.9;
    problem.tasks.push(urgent);

    // The requests arriving Sunday morning exceed even the raw time left that day.
    for request in 1..=10 {
        let mut work = task(
            problem.tasks.len(),
            format!("Backlog request {request}"),
            110,
        );
        work.release = sunday + 9 * 60;
        work.deadline = deadline(sunday + 18 * 60, DeadlineKind::Soft, 1.0);
        work.cognitive_load = 0.8;
        problem.tasks.push(work);
    }
    problem
}

/// Three shortened midweek nights followed by flexible recovery and weekend overload.
pub fn holistic_disrupted_irregular_week() -> Problem {
    let mut problem = holistic_overloaded_week();
    for activity in &mut problem.tasks {
        activity.duration_bounds = match activity.kind {
            ActivityKind::Sleep => Some((420, 540)),
            ActivityKind::Recovery => Some((15, 45)),
            ActivityKind::Discretionary => Some((45, 90)),
            _ => None,
        };
    }
    for (day, late, name, minutes) in [
        (1, 15, "Early incident handoff", 30),
        (2, 45, "Family transport", 45),
        (3, 75, "Building access appointment", 50),
    ] {
        let release = day * DAY + late;
        let wake = release + 420;
        let sleep = problem
            .tasks
            .iter_mut()
            .filter(|t| t.kind == ActivityKind::Sleep)
            .nth(day as usize)
            .expect("one sleep activity per day");
        sleep.release = release;
        sleep.deadline = deadline(wake, DeadlineKind::Hard, 0.0);
        let mut commitment = task(problem.tasks.len(), name, minutes);
        commitment.kind = ActivityKind::Routine;
        commitment.protection = ProtectionTier::Committed;
        commitment.fixed_start = Some(wake);
        problem.tasks.push(commitment);
    }
    problem
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HolisticAudit {
    pub nights: usize,
    pub min_nightly_sleep_hours: f64,
    pub mean_nightly_sleep_hours: f64,
    pub nights_at_least_seven_hours: usize,
    pub bedtimes_in_window: usize,
    pub bedtimes_observed: usize,
    pub essential_meals_scheduled: usize,
    pub essential_meals_required: usize,
    /// Unfulfilled essential activities plus complete nights below the profile minimum.
    pub essential_violations: usize,
    pub max_waking_meal_gap_min: Minute,
    /// Number of high-load work chunks intersecting a pre-sleep wind-down window.
    pub wind_down_violations: usize,
    pub mean_daily_discretionary_min: f64,
    pub max_continuous_work_min: Minute,
    pub work_tasks: usize,
    pub work_deadlines: usize,
    pub work_on_time: usize,
    pub work_deferred: usize,
    pub mean_task_productivity: f64,
    pub max_sleep_debt_min: f64,
    pub final_sleep_debt_min: f64,
    pub max_circadian_shift_min: f64,
}

/// Inspect scheduled intervals directly, without consulting solver objective scores.
pub fn audit_holistic_schedule(problem: &Problem, schedule: &Schedule) -> HolisticAudit {
    let Some(profile) = problem.holistic else {
        return HolisticAudit::default();
    };
    let physiology = evaluate_physiology(problem, schedule);
    let mut report = HolisticAudit {
        mean_task_productivity: physiology.mean_task_productivity,
        max_sleep_debt_min: physiology.max_sleep_debt_min,
        final_sleep_debt_min: physiology.final_sleep_debt_min,
        max_circadian_shift_min: physiology.max_circadian_shift_min,
        ..HolisticAudit::default()
    };
    let first = problem.horizon_start.div_euclid(DAY)
        + Minute::from(problem.horizon_start.rem_euclid(DAY) != 0);
    let stop = problem.horizon_end.div_euclid(DAY);
    let mut sleep_by_day = BTreeMap::<Minute, Minute>::new();
    let mut discretionary = 0.0;
    let mut work = Vec::new();
    let mut bedtimes = Vec::new();
    let mut meal_gap_stops = Vec::new();
    for task in &problem.tasks {
        let entry = schedule.get(task.id);
        let chunks = entry
            .into_iter()
            .flat_map(|p| &p.chunks)
            .filter_map(|chunk| {
                let start = chunk.start.max(problem.horizon_start);
                let end = chunk.end.min(problem.horizon_end);
                (start < end).then_some((start, end))
            });
        let placed: i128 = chunks
            .clone()
            .map(|(s, e)| i128::from(e) - i128::from(s))
            .sum();
        let complete = task.duration_violation(placed) == 0;
        if task.protection == ProtectionTier::Essential {
            let fulfilled = complete
                && placed > 0
                && entry.is_some_and(|entry| {
                    entry.start().is_some_and(|s| s >= task.release)
                        && task.deadline.is_none_or(|due| {
                            due.kind != DeadlineKind::Hard || entry.end() <= Some(due.time)
                        })
                });
            report.essential_violations += usize::from(!fulfilled);
            if task.kind == ActivityKind::Meal {
                report.essential_meals_required += 1;
                report.essential_meals_scheduled += usize::from(fulfilled);
            }
        }
        let working = task.kind == ActivityKind::Task
            || (task.kind == ActivityKind::Routine && task.cognitive_load >= 0.5);
        if working {
            report.work_tasks += 1;
            report.work_deferred += usize::from(!complete);
            if let Some(due) = task.deadline {
                report.work_deadlines += 1;
                report.work_on_time += usize::from(
                    complete && entry.and_then(|p| p.end()).is_some_and(|e| e <= due.time),
                );
            }
        }
        for (start, end) in chunks {
            if working {
                work.push((
                    start,
                    end,
                    task.kind == ActivityKind::Task && task.cognitive_load >= 0.5,
                ));
            }
            if matches!(task.kind, ActivityKind::Sleep | ActivityKind::Meal) {
                meal_gap_stops.push((start, end));
            }
            if task.kind == ActivityKind::Sleep {
                let duration = end.saturating_sub(start);
                let night = sleep_by_day.entry((end - 1).div_euclid(DAY)).or_default();
                *night = night.saturating_add(duration);
                if start > problem.horizon_start {
                    bedtimes.push(start);
                    let (lo, hi) = profile.bedtime_window;
                    let lo = lo.rem_euclid(DAY);
                    let width = (hi.rem_euclid(DAY) - lo).rem_euclid(DAY);
                    let offset = (start.rem_euclid(DAY) - lo).rem_euclid(DAY);
                    report.bedtimes_in_window += usize::from(offset <= width);
                }
            }
            if task.kind == ActivityKind::Discretionary && first < stop {
                let s = start.max(first.saturating_mul(DAY));
                let e = end.min(stop.saturating_mul(DAY));
                discretionary += e.saturating_sub(s).max(0) as f64;
            }
        }
    }
    report.bedtimes_observed = bedtimes.len();
    report.nights = stop.saturating_sub(first).max(0) as usize;
    if report.nights > 0 {
        let mut slept = 0.0;
        let mut minimum = Minute::MAX;
        for day in first..stop {
            let duration = sleep_by_day.get(&day).copied().unwrap_or_default();
            minimum = minimum.min(duration);
            slept += duration as f64;
            report.nights_at_least_seven_hours += usize::from(duration >= 420);
            report.essential_violations += usize::from(duration < profile.min_sleep_min);
        }
        report.min_nightly_sleep_hours = minimum as f64 / 60.0;
        report.mean_nightly_sleep_hours = slept / (60.0 * report.nights as f64);
        report.mean_daily_discretionary_min = discretionary / report.nights as f64;
    }

    meal_gap_stops.sort_unstable();
    let mut last_pause = problem.horizon_start;
    for (start, end) in meal_gap_stops {
        report.max_waking_meal_gap_min = report
            .max_waking_meal_gap_min
            .max(start.saturating_sub(last_pause));
        last_pause = last_pause.max(end);
    }
    report.max_waking_meal_gap_min = report
        .max_waking_meal_gap_min
        .max(problem.horizon_end.saturating_sub(last_pause));

    let break_min = problem
        .execution_profile
        .hard_constraints
        .min_recovery_break_min
        .max(1);
    work.sort_unstable();
    let mut previous_end = None;
    let mut streak: Minute = 0;
    for (start, end, deep) in work {
        if deep
            && profile.pre_sleep_wind_down_min > 0
            && bedtimes.iter().any(|&bed| {
                start < bed && end > bed.saturating_sub(profile.pre_sleep_wind_down_min)
            })
        {
            report.wind_down_violations += 1;
        }
        if let Some(previous) =
            previous_end.filter(|&previous| start.saturating_sub(previous) < break_min)
        {
            streak = streak.saturating_add(end.saturating_sub(start.max(previous)).max(0));
        } else {
            streak = end.saturating_sub(start);
        }
        previous_end = Some(end.max(previous_end.unwrap_or(end)));
        report.max_continuous_work_min = report.max_continuous_work_min.max(streak);
    }
    report
}
