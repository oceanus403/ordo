//! A planning proxy for sleep homeostasis, circadian alignment and recovery.
//! State and productivity estimates are not clinically calibrated.

use crate::model::{
    ActivityKind, DeadlineKind, HolisticProfile, HumanExecutionProfile, Minute, Problem, Schedule,
    Task,
};
use crate::objective::{cognitive_load, each_day};
use crate::uncertainty::{deadline_weight, span};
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
    pub expected_lateness: f64,
    final_state: PhysiologicalState,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PhysiologicalState {
    pub sleep_debt_min: f64,
    pub circadian_shift_min: f64,
    pub minutes_since_meal: f64,
    pub acute_fatigue: f64,
}

/// Effective baseline-effort minutes earned per wall-clock minute.
/// Cognitive work is partly sensitive to modeled impairment; elapsed activity
/// durations (e.g. meals and sleep) do not use this conversion.
pub fn effective_progress_rate(productivity: f64, cognitive_load: f64) -> f64 {
    let bounded = |value: f64| {
        if value.is_finite() {
            value.clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    1.0 - 0.45 * bounded(cognitive_load) * (1.0 - bounded(productivity))
}

fn sleep_target(profile: HolisticProfile) -> f64 {
    profile.target_sleep_min.max(profile.min_sleep_min).max(1) as f64
}

// Sleep-restriction studies support cumulative, dose-dependent impairment, not
// a universal conversion from lab vigilance scores to minutes of project work.
fn sleep_factor(debt: f64, sensitivity: f64) -> f64 {
    0.65 + 0.35 * (-(debt.max(0.0) * sensitivity / 275.0).powf(1.3)).exp()
}

fn bounded_loss(excess: f64, half_loss_min: f64, max_loss: f64) -> f64 {
    1.0 - max_loss * (1.0 - (-excess.max(0.0) / half_loss_min).exp2())
}

impl PhysiologicalState {
    pub(crate) fn idle(&mut self, profile: HumanExecutionProfile, duration: f64) {
        self.minutes_since_meal += duration;
        self.acute_fatigue *= (-duration / profile.recovery()).exp2();
    }

    pub(crate) fn begin_sleep(&mut self, profile: HolisticProfile, start: Minute) {
        let offset = (start.rem_euclid(DAY) - profile.bedtime_midpoint() + DAY / 2).rem_euclid(DAY)
            - DAY / 2;
        self.circadian_shift_min +=
            NIGHTLY_PHASE_ADAPTATION * (offset as f64 - self.circadian_shift_min);
    }

    pub(crate) fn finish_night(&mut self, profile: HolisticProfile, slept: f64) {
        self.sleep_debt_min = (self.sleep_debt_min + sleep_target(profile) - slept).max(0.0);
    }

    pub(crate) fn perform(
        &mut self,
        profile: HolisticProfile,
        execution: HumanExecutionProfile,
        task: &Task,
        start: Minute,
        duration: f64,
    ) -> f64 {
        match task.kind {
            ActivityKind::Sleep => self.acute_fatigue = 0.0,
            ActivityKind::Task => {
                let load = cognitive_load(task);
                let accrual = duration * load * load;
                let midpoint = start.rem_euclid(DAY) as f64 + 0.5 * duration;
                let alertness = profile.circadian_alertness(
                    (midpoint - sensitivity(profile.circadian_rigidity) * self.circadian_shift_min)
                        .rem_euclid(DAY as f64)
                        .round() as Minute,
                );
                let sleep = sleep_factor(
                    self.sleep_debt_min,
                    sensitivity(profile.sleep_debt_sensitivity),
                );
                let meal = bounded_loss(
                    (self.minutes_since_meal + 0.5 * duration
                        - profile.max_meal_gap_min.max(1) as f64)
                        * sensitivity(profile.meal_sensitivity),
                    120.0,
                    0.12,
                );
                let fatigue = bounded_loss(
                    self.acute_fatigue + 0.5 * accrual - execution.ideal().max(60.0),
                    45.0,
                    0.15,
                );
                self.acute_fatigue += accrual;
                self.minutes_since_meal += duration;
                return (alertness * sleep * meal * fatigue).clamp(0.1, 1.0);
            }
            kind => {
                let rate = if kind == ActivityKind::Recovery {
                    2.0
                } else {
                    1.0
                };
                self.acute_fatigue *= (-rate * duration / execution.recovery()).exp2();
                if kind == ActivityKind::Meal {
                    self.minutes_since_meal = 0.0;
                } else {
                    self.minutes_since_meal += duration;
                }
            }
        }
        0.0
    }
}

fn sensitivity(value: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        1.0
    }
}

/// Evaluate from the problem's initial state, or from rest when none is supplied.
pub fn evaluate_physiology(problem: &Problem, schedule: &Schedule) -> PhysiologySummary {
    evaluate_physiology_from(
        problem,
        schedule,
        problem.initial_physiology.unwrap_or_default(),
    )
    .0
}

/// Forecast from an observation at `problem.horizon_start` and return the state
/// at `problem.horizon_end`. Without a holistic profile the state is unchanged.
pub fn evaluate_physiology_from(
    problem: &Problem,
    schedule: &Schedule,
    initial: PhysiologicalState,
) -> (PhysiologySummary, PhysiologicalState) {
    let Some(profile) = problem.holistic else {
        return (PhysiologySummary::default(), initial);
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
    let result = forecast_timeline(problem, profile, &timeline, initial);
    (result.summary, result.final_state)
}

pub(crate) fn forecast_timeline(
    problem: &Problem,
    profile: HolisticProfile,
    timeline: &[(Minute, Minute, usize)],
    initial: PhysiologicalState,
) -> Trajectory {
    let mut result = Trajectory::default();
    let mut state = initial;
    result.summary.max_sleep_debt_min = initial.sleep_debt_min;
    result.summary.max_circadian_shift_min = initial.circadian_shift_min.abs();
    let mut sleep = BTreeMap::<Minute, (Minute, f64)>::new();
    let mut began_sleep = std::collections::BTreeSet::new();
    let mut leisure = BTreeMap::<Minute, f64>::new();
    let mut deep_work = Vec::<(Minute, Minute, f64)>::new();
    let mut work_progress = BTreeMap::<usize, (Minute, f64, f64)>::new();
    let mut previous_end = problem.horizon_start;
    let mut last_pause = previous_end;
    let mut waking_before_horizon = initial.minutes_since_meal;
    let minimum = profile.min_sleep_min.max(0) as f64;
    let meal_gap = profile.max_meal_gap_min.max(1) as f64;
    let meal_sensitivity = sensitivity(profile.meal_sensitivity);
    let rigidity = sensitivity(profile.circadian_rigidity);
    let debt_sensitivity = sensitivity(profile.sleep_debt_sensitivity);
    let mut work_minutes = 0.0;
    let first = problem.horizon_start.div_euclid(DAY)
        + Minute::from(problem.horizon_start.rem_euclid(DAY) != 0);
    let stop = problem.horizon_end.div_euclid(DAY);
    let first_leisure_day = problem.horizon_start.div_euclid(DAY);
    let partial_day_has_leisure = first_leisure_day < first
        && problem.tasks.iter().any(|task| {
            task.kind == ActivityKind::Discretionary
                && task.release.div_euclid(DAY) == first_leisure_day
        });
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
    let mut debt = initial;
    let mut nightly_debt_cost = 0.0;
    let wakes: Vec<_> = sleep
        .into_iter()
        .map(|(day, (wake, slept))| {
            debt.finish_night(profile, slept);
            if (first..stop).contains(&day) {
                nightly_debt_cost += debt_sensitivity * debt.sleep_debt_min;
            }
            result.summary.max_sleep_debt_min =
                result.summary.max_sleep_debt_min.max(debt.sleep_debt_min);
            (wake, debt.sleep_debt_min)
        })
        .collect();
    result.summary.final_sleep_debt_min = debt.sleep_debt_min;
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
        state.idle(problem.execution_profile, span(previous_end, start) as f64);
        let duration = span(start, end) as f64;
        let task = &problem.tasks[i];
        if matches!(task.kind, ActivityKind::Meal | ActivityKind::Sleep) {
            result.summary.physiological_cost +=
                (waking_before_horizon + span(last_pause, start) as f64 - meal_gap).max(0.0)
                    * meal_sensitivity;
            waking_before_horizon = 0.0;
            last_pause = end;
        }
        if task.kind == ActivityKind::Sleep && began_sleep.insert((end - 1).div_euclid(DAY)) {
            if start != problem.horizon_start || start.rem_euclid(DAY) != 0 {
                state.begin_sleep(profile, start);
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
        }
        let productivity = state.perform(profile, problem.execution_profile, task, start, duration);
        match task.kind {
            ActivityKind::Task => {
                let load = cognitive_load(task);
                work_minutes += duration;
                result.summary.productivity_loss += duration * (1.0 - productivity);
                if task
                    .deadline
                    .is_some_and(|due| due.kind == DeadlineKind::Soft)
                {
                    let totals = work_progress.entry(i).or_default();
                    totals.0 = end;
                    totals.1 += duration;
                    totals.2 += duration * effective_progress_rate(productivity, load);
                }
                if load >= 0.5 {
                    deep_work.push((start, end, load));
                }
            }
            ActivityKind::Discretionary => each_day(start, end, |day, s, e| {
                *leisure.entry(day).or_default() += span(s, e) as f64;
            }),
            _ => {}
        }
        previous_end = end;
    }
    result.summary.physiological_cost +=
        (waking_before_horizon + span(last_pause, problem.horizon_end) as f64 - meal_gap).max(0.0)
            * meal_sensitivity;
    result.summary.physiological_cost += nightly_debt_cost
        + (if partial_day_has_leisure {
            first_leisure_day
        } else {
            first
        }..stop)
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
    for (i, (end, wall, progress)) in work_progress {
        let task = &problem.tasks[i];
        let due = task.deadline.unwrap().time;
        let effort = problem
            .reserved_effort
            .get(&task.id)
            .copied()
            .unwrap_or_else(|| task.remaining_duration());
        let extra = (effort as f64 - progress).max(0.0) / (progress / wall);
        let margin = span(due, end) as f64;
        result.expected_lateness += ((margin + extra).max(0.0) - margin.max(0.0))
            * (if task.priority.is_finite() {
                task.priority.max(0.0)
            } else {
                0.0
            } + deadline_weight(task));
    }
    state.idle(
        problem.execution_profile,
        span(previous_end, problem.horizon_end).max(0) as f64,
    );
    state.sleep_debt_min = result.summary.final_sleep_debt_min;
    result.final_state = state;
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

    #[test]
    fn forecast_carries_observed_state_across_adjacent_work_horizons() {
        let mut problem = holistic_professional_week();
        problem.horizon_start = 570;
        problem.horizon_end = 630;
        let work = problem
            .tasks
            .iter()
            .find(|t| t.kind == ActivityKind::Task)
            .unwrap();
        let work_id = work.id;
        let scheduled = |start, end| Schedule {
            tasks: vec![ScheduledTask {
                task_id: work_id,
                chunks: vec![ScheduledChunk { start, end }],
            }],
        };
        let initial = PhysiologicalState {
            sleep_debt_min: 180.0,
            circadian_shift_min: 45.0,
            minutes_since_meal: 360.0,
            acute_fatigue: 50.0,
        };
        let (first, observed) = evaluate_physiology_from(&problem, &scheduled(570, 630), initial);
        assert_eq!(observed.sleep_debt_min, initial.sleep_debt_min);
        assert_eq!(observed.circadian_shift_min, initial.circadian_shift_min);
        assert_eq!(observed.minutes_since_meal, 420.0);
        assert!(observed.acute_fatigue > initial.acute_fatigue);
        assert_eq!(first.max_sleep_debt_min, initial.sleep_debt_min);
        problem.horizon_start = 630;
        problem.horizon_end = 690;
        let (second, _) = evaluate_physiology_from(&problem, &scheduled(630, 690), observed);
        let rested = evaluate_physiology(&problem, &scheduled(630, 690));
        assert!(second.mean_task_productivity < rested.mean_task_productivity);
        problem.initial_physiology = Some(observed);
        assert_eq!(evaluate_physiology(&problem, &scheduled(630, 690)), second);
        problem.holistic = None;
        assert_eq!(
            evaluate_physiology_from(&problem, &Schedule::default(), observed),
            (PhysiologySummary::default(), observed),
        );
    }

    #[test]
    fn effective_progress_rate_is_monotone_and_bounded() {
        for load in [0.1, 0.5, 1.0] {
            let rate = |p| effective_progress_rate(p, load);
            assert!(rate(0.0) >= 0.55 && rate(0.0) < rate(0.5));
            assert!(rate(0.5) < rate(1.0));
            assert_eq!(rate(1.0), 1.0);
        }
        assert_eq!(effective_progress_rate(0.0, 0.0), 1.0);
        assert!(effective_progress_rate(0.5, 0.1) > effective_progress_rate(0.5, 1.0));
        assert_eq!(effective_progress_rate(f64::NAN, 1.0), 0.55);
        assert_eq!(effective_progress_rate(2.0, 3.0), 1.0);
    }

    #[test]
    fn rested_aligned_baseline_completes_an_hour_of_deep_work_in_an_hour() {
        let problem = holistic_professional_week();
        let profile = problem.holistic.unwrap();
        let mut task = problem
            .tasks
            .iter()
            .find(|t| t.kind == ActivityKind::Task)
            .unwrap()
            .clone();
        task.cognitive_load = 1.0;
        let midpoint = profile.chronotype_peak_min;
        let mut state = PhysiologicalState::default();
        let progress: f64 = (midpoint - 30..midpoint + 30)
            .map(|minute| {
                let productivity =
                    state.perform(profile, problem.execution_profile, &task, minute, 1.0);
                effective_progress_rate(productivity, task.cognitive_load)
            })
            .sum();
        assert_eq!(progress, 60.0);
        let mut state = PhysiologicalState::default();
        assert_eq!(
            state.perform(
                profile,
                problem.execution_profile,
                &task,
                midpoint - 30,
                60.0
            ),
            1.0
        );
    }

    #[test]
    fn impairment_curves_are_relative_and_bounded() {
        let sleep = |debt| sleep_factor(debt, 1.0);
        assert_eq!(sleep(0.0), 1.0);
        for (debt, expected) in [(60.0, 0.95), (180.0, 0.85), (420.0, 0.70)] {
            assert!((sleep(debt) - expected).abs() < 0.015);
        }
        assert!((0.65..0.70).contains(&sleep(2400.0)));
        assert!((0.77..=0.80).contains(&HolisticProfile::default().circadian_alertness(630 + 720)));
        assert!((8 * 60..=18 * 60).all(|minute| {
            (0.88..=1.0).contains(&HolisticProfile::default().circadian_alertness(minute))
        }));
        assert_eq!(bounded_loss(120.0, 120.0, 0.12), 0.94);
        assert!(bounded_loss(45.0, 45.0, 0.15) >= 0.90);
    }
}
