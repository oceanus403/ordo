//! A planning proxy for sleep homeostasis, circadian alignment and recovery.
//! State and productivity estimates are not clinically calibrated.

use crate::model::{ActivityKind, HolisticProfile, Minute, Problem, Schedule};
use crate::objective::{cognitive_load, each_day};
use crate::uncertainty::span;
use std::collections::BTreeMap;

const DAY: Minute = 1440;
// A partial phase response to one shifted bedtime, not instantaneous entrainment.
const NIGHTLY_PHASE_ADAPTATION: f64 = 0.25;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PhysiologySummary {
    pub physiological_cost: f64,
    /// Work minutes lost relative to doing the same work at peak productivity.
    pub productivity_loss: f64,
    /// Duration-weighted mean over scheduled task chunks; zero with no work.
    pub mean_task_productivity: f64,
    pub max_sleep_debt_min: f64,
    pub final_sleep_debt_min: f64,
    /// Largest absolute shift from the preferred phase.
    pub max_circadian_shift_min: f64,
}

#[derive(Default)]
pub(crate) struct Trajectory {
    pub summary: PhysiologySummary,
    pub sleep_shortfall: f64,
    pub debt: Vec<(Minute, f64)>,
}

#[derive(Default)]
struct State {
    sleep_debt_min: f64,
    circadian_shift_min: f64,
    minutes_since_meal: f64,
    acute_fatigue: f64,
}

fn sensitivity(value: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        1.0
    }
}

/// Evaluate a schedule in chronological order, starting without accumulated
/// debt or phase shift. A problem without a holistic profile returns zeroes.
pub fn evaluate_physiology(problem: &Problem, schedule: &Schedule) -> PhysiologySummary {
    let Some(profile) = problem.holistic else {
        return PhysiologySummary::default();
    };
    let index: std::collections::HashMap<_, _> = problem
        .tasks
        .iter()
        .enumerate()
        .map(|(i, task)| (task.id, i))
        .collect();
    let mut timeline: Vec<_> = schedule
        .tasks
        .iter()
        .filter_map(|entry| index.get(&entry.task_id).map(|&i| (i, entry)))
        .flat_map(|(i, entry)| entry.chunks.iter().map(move |c| (c.start, c.end, i)))
        .collect();
    timeline.sort_unstable();
    trajectory(problem, profile, &timeline).summary
}

pub(crate) fn trajectory(
    problem: &Problem,
    profile: HolisticProfile,
    timeline: &[(Minute, Minute, usize)],
) -> Trajectory {
    let mut result = Trajectory::default();
    let mut state = State::default();
    let mut sleep = BTreeMap::<Minute, (Minute, f64)>::new();
    let mut leisure = BTreeMap::<Minute, f64>::new();
    let mut deep_work = Vec::<(Minute, Minute, f64)>::new();
    let mut previous_end = problem.horizon_start;
    let mut last_pause = previous_end;
    let minimum = profile.min_sleep_min.max(0) as f64;
    let target = (profile.target_sleep_min as f64).max(minimum).max(1.0);
    let meal_gap = profile.max_meal_gap_min.max(1) as f64;
    let meal_sensitivity = sensitivity(profile.meal_sensitivity);
    let rigidity = sensitivity(profile.circadian_rigidity);
    let debt_sensitivity = sensitivity(profile.sleep_debt_sensitivity);
    let recovery = problem.execution_profile.recovery();
    let ideal = problem.execution_profile.ideal();
    let mut work_minutes = 0.0;
    let first = problem.horizon_start.div_euclid(DAY)
        + Minute::from(problem.horizon_start.rem_euclid(DAY) != 0);
    let stop = problem.horizon_end.div_euclid(DAY);
    // Aggregate interrupted sleep by wake day before charging the night's target.
    for &(s, e, i) in timeline {
        let start = s.max(problem.horizon_start);
        let end = e.min(problem.horizon_end);
        if start >= end || problem.tasks[i].kind != ActivityKind::Sleep {
            continue;
        }
        let night = sleep.entry((end - 1).div_euclid(DAY)).or_insert((end, 0.0));
        night.0 = night.0.max(end);
        night.1 += span(start, end) as f64;
    }
    for day in first..stop {
        let (_, slept) = sleep.entry(day).or_insert(((day + 1) * DAY, 0.0));
        result.sleep_shortfall += (minimum - *slept).max(0.0);
    }
    let mut debt = 0.0_f64;
    let mut nightly_debt_cost = 0.0;
    let wakes: Vec<_> = sleep
        .into_iter()
        .map(|(day, (wake, slept))| {
            debt = (debt + target - slept).max(0.0);
            if (first..stop).contains(&day) {
                nightly_debt_cost += debt_sensitivity * debt;
            }
            result.summary.max_sleep_debt_min = result.summary.max_sleep_debt_min.max(debt);
            (wake, debt)
        })
        .collect();
    result.summary.final_sleep_debt_min = debt;
    result.debt = wakes
        .iter()
        .map(|&(wake, debt)| (wake, debt_sensitivity * debt / target))
        .collect();
    let mut wakes = wakes.into_iter().peekable();
    for &(s, e, i) in timeline {
        let start = s.max(previous_end).max(problem.horizon_start);
        let end = e.min(problem.horizon_end);
        if start >= end {
            continue;
        }
        while wakes.peek().is_some_and(|&(wake, _)| wake <= start) {
            state.sleep_debt_min = wakes.next().unwrap().1;
        }
        let idle = span(previous_end, start) as f64;
        state.minutes_since_meal += idle;
        state.acute_fatigue *= (-idle / recovery).exp2();
        let duration = span(start, end) as f64;
        let task = &problem.tasks[i];
        if matches!(task.kind, ActivityKind::Meal | ActivityKind::Sleep) {
            result.summary.physiological_cost +=
                (span(last_pause, start) as f64 - meal_gap).max(0.0) * meal_sensitivity;
            last_pause = end;
        }
        match task.kind {
            ActivityKind::Sleep => {
                if start != problem.horizon_start {
                    let offset = (start.rem_euclid(DAY) - profile.bedtime_midpoint() + DAY / 2)
                        .rem_euclid(DAY)
                        - DAY / 2;
                    state.circadian_shift_min +=
                        NIGHTLY_PHASE_ADAPTATION * (offset as f64 - state.circadian_shift_min);
                    result.summary.max_circadian_shift_min = result
                        .summary
                        .max_circadian_shift_min
                        .max(state.circadian_shift_min.abs());
                    result.summary.physiological_cost +=
                        rigidity * profile.bedtime_distance(start) as f64;
                }
                let wind_down = start.saturating_sub(profile.pre_sleep_wind_down_min.max(0));
                for &(s, e, load) in deep_work
                    .iter()
                    .rev()
                    .take_while(|&&(_, e, _)| e > wind_down)
                {
                    result.summary.physiological_cost +=
                        span(s.max(wind_down), e.min(start)).max(0) as f64 * load;
                }
                state.acute_fatigue = 0.0;
            }
            ActivityKind::Task => {
                let load = cognitive_load(task);
                let accrual = duration * load * load;
                let midpoint = start.rem_euclid(DAY) as f64 + 0.5 * duration;
                let alertness = profile.circadian_alertness(
                    (midpoint - rigidity * state.circadian_shift_min)
                        .rem_euclid(DAY as f64)
                        .round() as Minute,
                );
                let sleep_factor = 1.0 / (1.0 + debt_sensitivity * state.sleep_debt_min / target);
                let hunger =
                    ((state.minutes_since_meal + 0.5 * duration) / meal_gap - 1.0).max(0.0);
                let meal_factor = 1.0 / (1.0 + meal_sensitivity * hunger);
                let fatigue_factor = 1.0 / (1.0 + (state.acute_fatigue + 0.5 * accrual) / ideal);
                let productivity =
                    (alertness * sleep_factor * meal_factor * fatigue_factor).clamp(0.1, 1.0);
                work_minutes += duration;
                result.summary.productivity_loss += duration * (1.0 - productivity);
                state.acute_fatigue += accrual;
                if load >= 0.5 {
                    deep_work.push((start, end, load));
                }
            }
            kind => {
                let rate = if kind == ActivityKind::Recovery {
                    2.0
                } else {
                    1.0
                };
                state.acute_fatigue *= (-rate * duration / recovery).exp2();
                if kind == ActivityKind::Discretionary {
                    each_day(start, end, |day, s, e| {
                        *leisure.entry(day).or_default() += span(s, e) as f64
                    });
                }
            }
        }
        if task.kind == ActivityKind::Meal {
            state.minutes_since_meal = 0.0;
        } else if task.kind != ActivityKind::Sleep {
            state.minutes_since_meal += duration;
        }
        previous_end = end;
    }
    result.summary.physiological_cost +=
        (span(last_pause, problem.horizon_end) as f64 - meal_gap).max(0.0) * meal_sensitivity;
    result.summary.physiological_cost += nightly_debt_cost
        + (first..stop)
            .map(|day| {
                (profile.min_daily_discretionary_min as f64
                    - leisure.get(&day).copied().unwrap_or_default())
                .max(0.0)
            })
            .sum::<f64>();
    if work_minutes > 0.0 {
        result.summary.mean_task_productivity =
            1.0 - result.summary.productivity_loss / work_minutes;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ScheduledChunk, ScheduledTask, TaskId};
    use crate::scenarios::holistic::holistic_professional_week;

    fn slept_and_worked(sleep: &[(Minute, Minute)], start: Minute) -> PhysiologySummary {
        let mut problem = holistic_professional_week();
        problem.horizon_end = 3 * DAY;
        problem.holistic = Some(HolisticProfile {
            bedtime_window: (0, 0),
            meal_sensitivity: 0.0,
            ..HolisticProfile::default()
        });
        let mut tasks: Vec<_> = problem
            .tasks
            .iter()
            .filter(|t| t.kind == ActivityKind::Sleep)
            .take(sleep.len())
            .zip(sleep)
            .map(|(t, &(start, end))| ScheduledTask {
                task_id: t.id,
                chunks: vec![ScheduledChunk { start, end }],
            })
            .collect();
        let work = problem
            .tasks
            .iter_mut()
            .find(|t| t.kind == ActivityKind::Task)
            .unwrap();
        work.cognitive_load = 1.0;
        tasks.push(ScheduledTask {
            task_id: work.id,
            chunks: vec![ScheduledChunk {
                start,
                end: start + 60,
            }],
        });
        // Public evaluation does not depend on the order of the schedule entries.
        tasks.reverse();
        evaluate_physiology(&problem, &Schedule { tasks })
    }

    #[test]
    fn short_nights_accumulate_and_catch_up_improves_productivity() {
        let short = [(0, 420), (DAY, DAY + 420)];
        let peak = 2 * DAY + 600;
        let regular = slept_and_worked(&[short[0], short[1], (2 * DAY, 2 * DAY + 480)], peak);
        let catch_up = slept_and_worked(&[short[0], short[1], (2 * DAY, 2 * DAY + 600)], peak);
        assert_eq!(regular.max_sleep_debt_min, 120.0);
        assert_eq!(regular.final_sleep_debt_min, 120.0);
        assert_eq!(catch_up.max_sleep_debt_min, 120.0);
        assert_eq!(catch_up.final_sleep_debt_min, 0.0);
        assert!(catch_up.mean_task_productivity > regular.mean_task_productivity);
    }

    #[test]
    fn phase_delay_lowers_work_at_the_preferred_peak_and_relaxes_with_regular_sleep() {
        let peak = DAY + 600;
        let regular = slept_and_worked(
            &[(0, 480), (DAY, DAY + 480), (2 * DAY, 2 * DAY + 480)],
            peak,
        );
        let irregular = slept_and_worked(
            &[(0, 480), (DAY + 240, DAY + 720), (2 * DAY, 2 * DAY + 480)],
            peak + 120,
        );
        let matched = slept_and_worked(
            &[(0, 480), (DAY, DAY + 480), (2 * DAY, 2 * DAY + 480)],
            peak + 120,
        );
        let recovered = slept_and_worked(
            &[(0, 480), (DAY + 240, DAY + 720), (2 * DAY, 2 * DAY + 480)],
            peak + DAY + 120,
        );
        let early = slept_and_worked(
            &[(0, 480), (DAY - 240, DAY + 240), (2 * DAY, 2 * DAY + 480)],
            peak,
        );
        let early_recovered = slept_and_worked(
            &[(0, 480), (DAY - 240, DAY + 240), (2 * DAY, 2 * DAY + 480)],
            peak + DAY,
        );
        assert_eq!(irregular.max_circadian_shift_min, 60.0);
        assert_eq!(irregular.final_sleep_debt_min, matched.final_sleep_debt_min);
        assert!(irregular.mean_task_productivity > matched.mean_task_productivity);
        assert!(recovered.mean_task_productivity < irregular.mean_task_productivity);
        assert!(early.mean_task_productivity < regular.mean_task_productivity);
        assert!(early_recovered.mean_task_productivity > early.mean_task_productivity);
    }

    #[test]
    fn empty_and_non_holistic_schedules_have_no_work_productivity() {
        let mut problem = holistic_professional_week();
        let mut result = evaluate_physiology(
            &problem,
            &Schedule {
                tasks: vec![ScheduledTask {
                    task_id: TaskId(usize::MAX),
                    chunks: vec![],
                }],
            },
        );
        assert_eq!(result.mean_task_productivity, 0.0);
        assert_eq!(result.final_sleep_debt_min, 7.0 * 480.0);
        problem.holistic = None;
        result = evaluate_physiology(&problem, &Schedule::default());
        assert_eq!(result, PhysiologySummary::default());
    }
}
