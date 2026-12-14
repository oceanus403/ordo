//! Reproducible workloads for comparing scheduling policies without external datasets.

pub mod holistic;
pub mod inspection;
pub mod simulation;

use crate::model::{
    Calendar, ContextTag, Deadline, DeadlineKind, DepKind, Dependency, DurationDist, EnergySlot,
    Minute, Problem, ProjectId, RecurrenceRule, RecurringActivity, Schedule, ScheduledChunk,
    ScheduledTask, SplitPolicy, StudyPlan, StudyPlanId, Task, TaskId, TimeWindow,
};
use crate::objective::ObjectiveWeights;
use crate::propagate::Conflict;
use crate::reschedule::{ReschedulePolicy, ScheduleEvent, apply_events, reschedule};
use crate::solver::SolverConfig;
use crate::uncertainty::{deadline_weight, span};
use std::collections::HashSet;

const DAY: Minute = 1440;
const WORK_START: Minute = 9 * 60;
const WORK_END: Minute = 17 * 60;
pub const BENCHMARK_SEED: u64 = 0x0dd0;
pub const FAT_TAIL_ROLLOUTS: usize = 300;

fn task(id: usize, name: impl Into<String>, minutes: Minute) -> Task {
    Task {
        id: TaskId(id),
        name: name.into(),
        project: None,
        context: ContextTag(0),
        duration: DurationDist::Deterministic(minutes),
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

fn deadline(time: Minute, kind: DeadlineKind, tardiness_weight: f64) -> Option<Deadline> {
    Some(Deadline {
        time,
        kind,
        tardiness_weight,
    })
}

fn dependency(from: TaskId, to: TaskId, kind: DepKind, min_lag: Minute) -> Dependency {
    Dependency {
        from,
        to,
        kind,
        min_lag,
        max_lag: None,
    }
}

fn blank(horizon_end: Minute, calendar: Calendar) -> Problem {
    Problem {
        horizon_start: 0,
        horizon_end,
        tasks: vec![],
        dependencies: vec![],
        calendar,
        study_plans: vec![],
        execution_profile: Default::default(),
        holistic: None,
        initial_physiology: None,
        reserved_effort: Default::default(),
    }
}

fn business_days(days: Minute) -> impl Iterator<Item = Minute> {
    (0..days).filter(|d| d % 7 < 5)
}

fn work_calendar(days: Minute, weekend_work: bool) -> Calendar {
    let mut windows = Vec::new();
    let mut energy = Vec::new();
    for day in 0..days {
        let base = day * DAY;
        let daily: &[(Minute, Minute)] = if weekend_work || day % 7 < 5 {
            &[(WORK_START, 720), (780, WORK_END), (1050, 1140)]
        } else {
            &[(960, WORK_END), (1050, 1140)]
        };
        windows.extend(daily.iter().map(|&(start, end)| TimeWindow {
            start: base + start,
            end: base + end,
        }));
        energy.extend(
            [
                (WORK_START, 600, 0.45),
                (600, 720, 0.98),
                (780, 900, 0.72),
                (900, WORK_END, 0.36),
            ]
            .into_iter()
            .map(|(start, end, focus)| EnergySlot {
                start: base + start,
                end: base + end,
                focus,
            }),
        );
    }
    Calendar::new(windows, energy)
}

fn meeting(problem: &mut Problem, name: &str, at: Minute, length: Minute, context: usize) {
    let mut t = task(problem.tasks.len(), name, length);
    t.fixed_start = Some(at);
    t.context = ContextTag(context);
    t.cognitive_load = 0.28;
    problem.tasks.push(t);
}

fn habits(problem: &mut Problem, chain_occurrences: bool) {
    let mut id = problem.tasks.len();
    for (name, minutes, context, rule, window) in [
        (
            "Daily inbox and project review",
            18,
            5,
            RecurrenceRule::Daily,
            TimeWindow {
                start: 960,
                end: WORK_END,
            },
        ),
        (
            "Gym",
            45,
            6,
            RecurrenceRule::Weekly {
                days_mask: 0b0010101,
            },
            TimeWindow {
                start: 1050,
                end: 1140,
            },
        ),
    ] {
        let mut template = task(0, name, minutes);
        template.context = ContextTag(context);
        template.cognitive_load = 0.2;
        let instances = RecurringActivity {
            template,
            rule,
            window,
        }
        .materialize(0, problem.horizon_end, &mut id);
        if chain_occurrences {
            problem.dependencies.extend(
                instances
                    .windows(2)
                    .map(|pair| dependency(pair[0].id, pair[1].id, DepKind::FinishToStart, 0)),
            );
        }
        problem.tasks.extend(instances);
    }
}

/// Ten calendar days, with project work on business days and routines throughout.
pub fn multi_project_workweek() -> Problem {
    let mut problem = blank(10 * DAY, work_calendar(10, false));
    let mut previous = [None; 2];
    for (ordinal, day) in business_days(10).enumerate() {
        let project = ordinal % 2;
        let base = day * DAY;
        let mut ids = Vec::new();
        for (phase, (name, length, load)) in [
            ("Architecture and implementation", 80, 0.95),
            ("Integration cases", 40, 0.65),
            ("Documentation and review", 50, 0.35),
        ]
        .into_iter()
        .enumerate()
        {
            let mut t = task(
                problem.tasks.len(),
                format!("{name} · batch {ordinal}"),
                length,
            );
            t.project = Some(ProjectId(project));
            t.context = ContextTag(project + 1 + usize::from(phase == 2) * 2);
            t.release = base + WORK_START;
            t.deadline = deadline(base + WORK_END, DeadlineKind::Hard, 1.0);
            t.priority = 3.0 - phase as f64;
            t.cognitive_load = load;
            if phase == 2 {
                t.split = SplitPolicy::Preemptible {
                    min_chunk: 20,
                    max_chunk: 35,
                    split_penalty: 2.0,
                };
            }
            ids.push(t.id);
            problem.tasks.push(t);
        }
        if let Some(last) = previous[project] {
            problem
                .dependencies
                .push(dependency(last, ids[0], DepKind::FinishToStart, 30));
        }
        problem.dependencies.extend([
            dependency(ids[0], ids[1], DepKind::StartToStart, 35),
            dependency(ids[1], ids[2], DepKind::FinishToStart, 10),
        ]);
        previous[project] = Some(ids[2]);
    }
    for (day, at) in [(0, 780), (1, 680), (3, 810), (7, 690), (9, 815)] {
        meeting(
            &mut problem,
            "Stakeholder or team meeting",
            day * DAY + at,
            25,
            7,
        );
    }
    habits(&mut problem, false);
    problem
}

fn add_study(
    problem: &mut Problem,
    id: usize,
    subject: &str,
    first: Minute,
    due: Minute,
    load: f64,
) {
    let plan = StudyPlan {
        id: StudyPlanId(id),
        name: subject.into(),
        target_deadline: due,
        session_count: 4,
        session_duration: 35 + (id % 3) as Minute * 5,
        ideal_spacing_minutes: vec![DAY, 2 * DAY, 4 * DAY],
        min_spacing: 17 * 60,
        max_spacing: 7 * DAY,
    };
    let mut next_id = problem.tasks.len();
    let (mut tasks, deps) = plan.materialize(first, &mut next_id);
    for t in &mut tasks {
        t.context = ContextTag(10 + id);
        t.cognitive_load = load;
    }
    problem.tasks.extend(tasks);
    problem.dependencies.extend(deps);
    problem.study_plans.push(plan);
}

/// Four overlapping exam tracks, lectures, and two-stage laboratory assignments.
pub fn university_study_plan() -> Problem {
    let mut problem = blank(14 * DAY, work_calendar(14, true));
    for (i, (name, load)) in [
        ("Algorithms", 1.0),
        ("Statistics", 0.85),
        ("Organic chemistry", 0.95),
        ("History", 0.55),
    ]
    .into_iter()
    .enumerate()
    {
        let day = i as Minute;
        add_study(
            &mut problem,
            i,
            name,
            day * DAY + WORK_START,
            (11 + day / 2) * DAY + WORK_END,
            load,
        );
        for lesson in [day, day + 7] {
            meeting(
                &mut problem,
                &format!("{name} lecture"),
                lesson * DAY + 650 + day * 5,
                40,
                10 + i,
            );
        }
        let start = day * DAY + 800;
        let due = (day + 2) * DAY + WORK_END;
        let mut previous = None;
        for (phase, length) in [("data collection", 55), ("report and analysis", 75)] {
            let mut t = task(problem.tasks.len(), format!("{name}: {phase}"), length);
            t.release = start;
            t.deadline = deadline(due, DeadlineKind::Hard, 1.5);
            t.context = ContextTag(10 + i);
            t.cognitive_load = load;
            if let Some(from) = previous {
                problem
                    .dependencies
                    .push(dependency(from, t.id, DepKind::FinishToStart, 20));
            }
            previous = Some(t.id);
            problem.tasks.push(t);
        }
    }
    for (i, day) in [2, 4, 6, 8, 10, 12].into_iter().enumerate() {
        let mut t = task(
            problem.tasks.len(),
            "Office hours preparation or practice quiz",
            45,
        );
        t.release = day * DAY + WORK_START;
        t.deadline = deadline(day * DAY + WORK_END, DeadlineKind::Hard, 1.0);
        t.cognitive_load = [0.3, 0.7][i % 2];
        t.context = ContextTag(10 + i % 4);
        problem.tasks.push(t);
    }
    problem
}

#[derive(Clone, Debug, PartialEq)]
pub struct DisruptionBatch {
    pub now: Minute,
    pub events: Vec<ScheduleEvent>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RollingScenario {
    pub problem: Problem,
    pub baseline: Schedule,
    pub checkpoints: Vec<DisruptionBatch>,
}

/// Ten-day support rotation with a known feasible baseline and four event batches.
pub fn rolling_horizon_disruptions() -> RollingScenario {
    let mut problem = blank(
        10 * DAY,
        Calendar::from_daily_hours(10, WORK_START, WORK_END, &[], &[]),
    );
    let mut baseline = Schedule::default();
    for day in 0..10 {
        let base = day * DAY + WORK_START;
        for (offset, length, name, kind, due, priority) in [
            (0, 20, "Support triage", None, 0, 1.0),
            (
                20,
                40,
                "Routine backlog",
                Some(DeadlineKind::Hard),
                240,
                1.5,
            ),
            (60, 25, "Customer patch", Some(DeadlineKind::Soft), 100, 3.0),
            (
                135,
                25,
                "Operational follow-up",
                Some(DeadlineKind::Hard),
                300,
                1.0,
            ),
        ] {
            let mut t = task(
                problem.tasks.len(),
                format!("{name} · day {}", day + 1),
                length,
            );
            t.release = base;
            t.deadline = kind.and_then(|k| deadline(base + due, k, 3.0));
            t.priority = priority;
            t.context = ContextTag(usize::from(offset >= 60));
            let start = base + offset;
            let end = start + length;
            if offset == 0 {
                t.fixed_start = Some(start);
            }
            baseline.tasks.push(ScheduledTask {
                task_id: t.id,
                chunks: vec![ScheduledChunk { start, end }],
            });
            problem.tasks.push(t);
        }
    }
    let checkpoints = [(0, 30, 70), (2, 24, 64), (5, 33, 77), (8, 27, 68)]
        .into_iter()
        .enumerate()
        .map(|(index, (day, remaining, unblock))| {
            let base = day as Minute * DAY + WORK_START;
            let mut bug = task(
                100 + index,
                format!("Production incident {}", index + 1),
                15,
            );
            bug.release = base + 10;
            bug.deadline = deadline(base + unblock + 15, DeadlineKind::Soft, 8.0);
            bug.priority = 5.0;
            bug.context = ContextTag(1);
            let mut events = vec![
                ScheduleEvent::DurationOverrun {
                    task_id: TaskId(day * 4),
                    new_remaining: remaining,
                },
                ScheduleEvent::CalendarBlockAdded(TimeWindow {
                    start: base + 10 + remaining,
                    end: base + unblock,
                }),
                ScheduleEvent::NewTask(bug),
                ScheduleEvent::DeadlineChanged {
                    task_id: TaskId(day * 4 + 2),
                    new_deadline: deadline(base + unblock + 35, DeadlineKind::Soft, 3.0),
                },
            ];
            if index % 2 == 1 {
                events.push(ScheduleEvent::CancelTask(TaskId(day * 4 + 3)));
            }
            DisruptionBatch {
                now: base + 10,
                events,
            }
        })
        .collect();
    RollingScenario {
        problem,
        baseline,
        checkpoints,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RollingOutcome {
    /// Priority/deadline-weighted tardiness, counted once per task on completion.
    pub cumulative_tardiness: f64,
    /// Sum of priority-weighted start displacement across checkpoint revisions.
    pub cumulative_stability: f64,
    pub feasible_checkpoints: usize,
    pub history_preserved: bool,
}

fn completed_loss(
    problem: &Problem,
    schedule: &Schedule,
    until: Minute,
    counted: &mut HashSet<TaskId>,
) -> f64 {
    problem
        .tasks
        .iter()
        .filter_map(|t| {
            let due = t.deadline?;
            let end = schedule.get(t.id)?.end()?;
            (end <= until && counted.insert(t.id)).then(|| {
                let soft = if due.kind == DeadlineKind::Soft {
                    deadline_weight(t)
                } else {
                    0.0
                };
                span(due.time, end).max(0) as f64 * (t.priority.max(0.0) + soft)
            })
        })
        .sum()
}

fn same_history(before: &Schedule, after: &Schedule, now: Minute) -> bool {
    let prior = |schedule: &Schedule| {
        let mut chunks: Vec<_> = schedule
            .tasks
            .iter()
            .flat_map(|p| {
                p.chunks
                    .iter()
                    .filter(move |c| c.start < now)
                    .map(move |c| (p.task_id, c.start, c.end.min(now)))
            })
            .collect();
        chunks.sort_unstable();
        chunks
    };
    prior(before) == prior(after)
}

pub fn replay_disruptions(
    scenario: &RollingScenario,
    policy: ReschedulePolicy,
    weights: &ObjectiveWeights,
    seed: u64,
) -> Result<RollingOutcome, Conflict> {
    let mut problem = scenario.problem.clone();
    let mut schedule = scenario.baseline.clone();
    let mut outcome = RollingOutcome {
        history_preserved: true,
        ..RollingOutcome::default()
    };
    let mut counted = HashSet::new();
    for (i, batch) in scenario.checkpoints.iter().enumerate() {
        outcome.cumulative_tardiness +=
            completed_loss(&problem, &schedule, batch.now, &mut counted);
        apply_events(&mut problem, &schedule, batch.now, &batch.events);
        let repaired = reschedule(
            &problem,
            &schedule,
            batch.now,
            policy,
            weights,
            seed.wrapping_add(i as u64),
        )?;
        outcome.feasible_checkpoints += usize::from(repaired.objective.is_feasible());
        outcome.cumulative_stability += repaired.stability_cost;
        outcome.history_preserved &= same_history(&schedule, &repaired.schedule, batch.now);
        schedule = repaired.schedule;
    }
    outcome.cumulative_tardiness +=
        completed_loss(&problem, &schedule, problem.horizon_end, &mut counted);
    Ok(outcome)
}

pub fn infeasible_cycle_and_overload() -> (Problem, Problem) {
    let calendar = Calendar::new(vec![TimeWindow { start: 0, end: 20 }], vec![]);
    let mut cycle = blank(20, calendar.clone());
    cycle.tasks = (1..=3).map(|i| task(i, "Cyclic operation", 2)).collect();
    cycle.dependencies = [(1, 2), (2, 3), (3, 1)]
        .into_iter()
        .map(|(a, b)| dependency(TaskId(a), TaskId(b), DepKind::StartToStart, 1))
        .collect();
    let mut overload = blank(20, calendar);
    overload.tasks = (11..=13)
        .map(|i| {
            let mut t = task(i, "Hard committed operation", 4);
            t.deadline = deadline(10, DeadlineKind::Hard, 1.0);
            t
        })
        .collect();
    (cycle, overload)
}

/// All 24 available minutes must be filled; EDF's short-task-first ties fragment them.
pub fn tight_zero_slack_bottleneck() -> Problem {
    let mut problem = blank(
        28,
        Calendar::new(
            vec![
                TimeWindow { start: 0, end: 8 },
                TimeWindow { start: 10, end: 18 },
                TimeWindow { start: 20, end: 28 },
            ],
            vec![],
        ),
    );
    for (id, duration) in [1, 1, 2, 2, 3, 3, 3, 4, 5].into_iter().enumerate() {
        let mut t = task(id, "Packing bottleneck operation", duration);
        t.release = Minute::from(id == 1 || id == 8);
        t.deadline = deadline(if id == 0 { 27 } else { 28 }, DeadlineKind::Hard, 1.0);
        t.priority = (10 - id) as f64;
        problem.tasks.push(t);
    }
    problem
}

/// Scheduling uncertain investigations at peak focus leaves less safety margin for handoffs.
pub fn high_uncertainty_fat_tail() -> Problem {
    let windows: Vec<_> = (0..4)
        .map(|day| TimeWindow {
            start: day * DAY,
            end: day * DAY + 120,
        })
        .collect();
    let energy = windows
        .iter()
        .map(|w| EnergySlot {
            start: w.start + 15,
            end: w.start + 30,
            focus: 1.0,
        })
        .collect();
    let mut problem = blank(4 * DAY, Calendar::new(windows, energy));
    for day in 0..4 {
        let base = day as Minute * DAY;
        let mut a = task(2 * day, "Root-cause investigation", 15);
        a.release = base;
        a.duration = DurationDist::Pert {
            optimistic: 2,
            likely: 8,
            pessimistic: 56,
        };
        a.deadline = deadline(base + 30, DeadlineKind::Soft, 1.0);
        a.cognitive_load = 1.0;
        let mut b = task(2 * day + 1, "Customer handoff", 10);
        b.release = base + 35;
        b.deadline = deadline(base + 45, DeadlineKind::Hard, 2.0);
        problem
            .dependencies
            .push(dependency(a.id, b.id, DepKind::FinishToStart, 0));
        problem.tasks.extend([a, b]);
    }
    problem
}

/// Four project DAGs over a month, with daily routines, exams and interrupted availability.
pub fn large_scale_month() -> Problem {
    let mut problem = blank(30 * DAY, work_calendar(30, true));
    let mut previous = [None; 4];
    for day in 0..30 {
        let base = day * DAY;
        for (lane, (name, duration, load)) in [
            ("Design or analysis", 60, 0.95),
            ("Implement feature", 45, 0.82),
            ("Review and tests", 35, 0.55),
            ("Async handoff", 25, 0.25),
            ("Documentation and maintenance", 40, 0.40),
        ]
        .into_iter()
        .enumerate()
        {
            let project = (day as usize + lane) % 4;
            let mut t = task(
                problem.tasks.len(),
                format!("{name} · day {}", day + 1),
                duration,
            );
            t.project = Some(ProjectId(project));
            t.context = ContextTag(project + 1);
            t.cognitive_load = load;
            t.release = base + WORK_START;
            t.deadline = deadline(base + WORK_END, DeadlineKind::Hard, 1.0);
            t.priority = (5 - lane) as f64;
            if lane == 4 && day % 3 == 0 {
                t.split = SplitPolicy::Preemptible {
                    min_chunk: 15,
                    max_chunk: 30,
                    split_penalty: 1.0,
                };
            }
            if let Some(from) = previous[project] {
                problem
                    .dependencies
                    .push(dependency(from, t.id, DepKind::FinishToStart, 5));
            }
            previous[project] = Some(t.id);
            problem.tasks.push(t);
        }
        if day % 3 == 1 {
            meeting(&mut problem, "Project sync", base + 780, 25, 8);
        }
        if day % 4 == 2 {
            problem.calendar.block_window(TimeWindow {
                start: base + 575,
                end: base + 605,
            });
        }
    }
    for (i, name) in ["Systems", "Databases", "Design", "Finance"]
        .into_iter()
        .enumerate()
    {
        add_study(
            &mut problem,
            i,
            name,
            (i as Minute * 4 + 2) * DAY + WORK_START,
            (i as Minute * 4 + 12) * DAY + WORK_END,
            0.8,
        );
    }
    habits(&mut problem, true);
    problem
}

/// Fixed iteration counts keep quality comparisons independent of wall-clock timing.
pub fn benchmark_config(task_count: usize) -> SolverConfig {
    SolverConfig {
        iterations: if task_count >= 200 { 8 } else { 64 },
        seed: BENCHMARK_SEED,
        ..SolverConfig::default()
    }
}

pub fn uncertainty_config(aware: bool) -> SolverConfig {
    SolverConfig {
        weights: ObjectiveWeights {
            risk_cvar: if aware { 20.0 } else { 0.0 },
            energy_loss: 1.0,
            ..ObjectiveWeights::default()
        },
        iterations: 64,
        enable_exact_refinement: false,
        ..benchmark_config(8)
    }
}

pub fn adaptive_benchmark_policy() -> ReschedulePolicy {
    ReschedulePolicy::Adaptive {
        stability_weight: 0.08,
        iterations: 30,
    }
}
