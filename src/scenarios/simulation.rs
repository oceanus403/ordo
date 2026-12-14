//! Seeded workload generation and paired, realized execution replay.

use super::{DAY, blank, deadline, dependency, meeting, task};
use crate::model::{
    Calendar, ContextTag, DeadlineKind, DepKind, DurationDist, EnergySlot, HardHumanConstraints,
    Minute, Problem, ProjectId, RecurrenceRule, RecurringActivity, Schedule, ScheduledChunk,
    ScheduledTask, SplitPolicy, StudyPlan, StudyPlanId, TaskId, TimeWindow,
};
use crate::objective::{evaluate, recovery_headroom, recovery_reserve};
use crate::reschedule::{
    BiasTracker, deadline_stress_stability, relaxed_stability, unfinished_duration,
};
use crate::solver::{
    SolverConfig, buffered_deadline, capacity_gated_deadline, right_shift, solve,
    solve_with_warm_start,
};
use crate::uncertainty::{ProactiveConfig, compute_buffers};
use good_lp::{
    Expression, Solution, SolutionStatus, SolverModel, constraint, highs, variable, variables,
};
use rand::{Rng, SeedableRng, rngs::StdRng};

const START: Minute = 540;
const LUNCH: Minute = 750;
const AFTERNOON: Minute = 795;
const END: Minute = 1080;
const CAPACITY: Minute = LUNCH - START + END - AFTERNOON;

fn day_calendar(days: usize, rng: &mut StdRng) -> Calendar {
    let mut windows = Vec::new();
    let mut energy = Vec::new();
    for day in 0..days {
        let base = day as Minute * DAY;
        let morning_focus = rng.random_range(0.45..=0.98);
        for (start, end, focus) in [
            (START, LUNCH, morning_focus),
            (AFTERNOON, END, rng.random_range(0.35..=0.95)),
        ] {
            windows.push(TimeWindow {
                start: base + start,
                end: base + end,
            });
            energy.push(EnergySlot {
                start: base + start,
                end: base + end,
                focus,
            });
        }
    }
    Calendar::new(windows, energy)
}

/// Generate an independent fixture; utilization is the target fraction of available
/// minutes, not a deadline feasibility guarantee.
pub fn generate_unseen_workload(seed: u64, days: usize, target_utilization: f64) -> Problem {
    let mut rng = StdRng::seed_from_u64(seed);
    let mut problem = blank(days as Minute * DAY, day_calendar(days, &mut rng));
    let utilization = if target_utilization.is_finite() {
        target_utilization.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if days == 0 || utilization == 0.0 {
        return problem;
    }
    let routine = rng.random_range(10..=20);
    let mut habit = task(0, "Daily inbox and handoff", routine);
    habit.cognitive_load = 0.2;
    habit.context = ContextTag(8);
    let mut next = 0;
    problem.tasks = RecurringActivity {
        template: habit,
        rule: RecurrenceRule::Daily,
        window: TimeWindow {
            start: START,
            end: END,
        },
    }
    .materialize(0, problem.horizon_end, &mut next);
    for t in &mut problem.tasks {
        t.deadline = deadline(t.release - START + END, DeadlineKind::Soft, 1.0);
    }
    let study = StudyPlan {
        id: StudyPlanId(0),
        name: "Certification practice".into(),
        target_deadline: (days as Minute - 1) * DAY + END,
        session_count: days.div_ceil(3),
        session_duration: rng.random_range(30..=55),
        ideal_spacing_minutes: vec![2 * DAY, 3 * DAY],
        min_spacing: 0,
        max_spacing: days as Minute * DAY,
    };
    let (study_tasks, study_links) = study.materialize(START, &mut next);
    for (i, mut t) in study_tasks.into_iter().enumerate() {
        t.release = (i * 3) as Minute * DAY + START;
        t.deadline = deadline(
            (t.release - START + 2 * DAY + END).min(study.target_deadline),
            DeadlineKind::Soft,
            2.0,
        );
        t.context = ContextTag(9);
        problem.tasks.push(t);
    }
    for t in &mut problem.tasks {
        if t.fixed_start.is_none() {
            let likely = t.remaining_duration();
            let spread = (likely as f64 * 0.2).ceil() as Minute;
            t.duration = DurationDist::Pert {
                optimistic: likely - spread,
                likely,
                pessimistic: likely + spread,
            };
        }
    }
    problem
        .dependencies
        .extend(study_links.into_iter().map(|mut link| {
            link.max_lag = None;
            link
        }));
    let study_minutes = study.session_duration;
    problem.study_plans.push(study);
    let mut previous = [None; 4];
    for day in 0..days {
        let base = day as Minute * DAY;
        let mut work = routine + if day % 3 == 0 { study_minutes } else { 0 };
        if rng.random_bool(0.4) {
            let length = rng.random_range(25..=40);
            meeting(&mut problem, "Fixed sync", base + 900, length, 10);
            problem.tasks.last_mut().unwrap().release = base + START;
            work += length;
        }
        let budget = (CAPACITY as f64 * utilization * rng.random_range(0.88..=1.12)) as Minute;
        while budget - work >= 10 {
            let available = budget - work;
            let kind = rng.random_range(0..3);
            let (label, minutes, load) = match (kind, available) {
                (2, 90..) => (
                    "Deep project work",
                    rng.random_range(90..=available.min(180)),
                    rng.random_range(0.8..=1.0),
                ),
                (1.., 30..) => (
                    "Project delivery",
                    rng.random_range(30..=available.min(75)),
                    rng.random_range(0.4..=0.75),
                ),
                _ => (
                    "Admin follow-up",
                    rng.random_range(10..=available.min(20)),
                    rng.random_range(0.1..=0.35),
                ),
            };
            let project = rng.random_range(0..previous.len());
            let mut t = task(
                problem.tasks.len(),
                format!("{label} · day {}", day + 1),
                minutes,
            );
            t.release = base + START;
            t.project = Some(ProjectId(project));
            t.context = ContextTag(project + 1);
            t.cognitive_load = load;
            t.priority = rng.random_range(1.0..=3.0);
            let lag_days = if kind == 2 {
                rng.random_range(0..=2)
            } else {
                rng.random_range(0..=1)
            };
            let due_day = (day + lag_days).min(days - 1);
            t.deadline = deadline(
                due_day as Minute * DAY + END,
                DeadlineKind::Soft,
                rng.random_range(1.0..=4.0),
            );
            if minutes >= 90 {
                t.split = SplitPolicy::Preemptible {
                    min_chunk: 25,
                    max_chunk: 90,
                    split_penalty: 1.0,
                };
            }
            if minutes >= 30 {
                if let Some(id) = previous[project] {
                    problem
                        .dependencies
                        .push(dependency(id, t.id, DepKind::FinishToStart, 0));
                }
                previous[project] = Some(t.id);
            }
            problem.tasks.push(t);
            work += minutes;
        }
    }
    problem
}

#[derive(Clone, Debug)]
pub struct ExecutionSimConfig {
    pub days: usize,
    pub seeds: Vec<u64>,
    /// Fraction by which the estimate understates actual duration.
    pub estimation_bias: f64,
    pub overrun_prob: f64,
    pub interruption_prob: f64,
    pub missed_session_prob: f64,
    pub deadline_shift_prob: f64,
}

impl Default for ExecutionSimConfig {
    fn default() -> Self {
        Self {
            days: 12,
            seeds: vec![101, 307, 509, 701, 907, 1103],
            estimation_bias: 0.15,
            overrun_prob: 0.12,
            interruption_prob: 0.35,
            missed_session_prob: 0.30,
            deadline_shift_prob: 0.35,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExecutionOutcome {
    pub cumulative_weighted_tardiness: f64,
    pub on_time_completion_rate: f64,
    pub average_deadline_slack: Option<f64>,
    pub completed_tasks: usize,
    pub unfinished_tasks: usize,
    pub inherently_short_tasks: usize,
    pub pathological_short_splits: usize,
    pub daily_workload_cv: f64,
    pub days_over_80_percent_capacity: usize,
    pub longest_continuous_work: Minute,
    pub max_planned_continuous_work_min: Minute,
    pub max_realized_continuous_work_min: Minute,
    /// Sum over emitted plans; a repeatedly planned stretch is counted each time.
    pub planned_continuous_violations: usize,
    pub realized_continuous_violations: usize,
    pub planned_daily_work_violations: usize,
    pub realized_daily_work_violations: usize,
    pub cumulative_stability_cost: f64,
    pub history_preserved: bool,
    pub interrupted_days: usize,
    pub missed_sessions: usize,
    pub tightened_deadlines: usize,
    pub observed_overruns: usize,
    pub infeasible_replans: usize,
    pub deadlined_tasks: usize,
    pub on_time_tasks: usize,
    pub on_time_known_tasks: usize,
    pub missed_session_minutes: Minute,
    pub dependency_blocked_minutes: Minute,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SimComparison {
    pub right_shift: ExecutionOutcome,
    pub buffered: ExecutionOutcome,
    pub periodic: ExecutionOutcome,
    pub adaptive: ExecutionOutcome,
    pub clairvoyant: ClairvoyantBound,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClairvoyantBound {
    /// Best feasible hindsight schedule found, not a proof of optimality.
    pub hindsight: Option<ExecutionOutcome>,
    pub deadlined_tasks: usize,
    /// Proven lower bound on misses even without session skips or split constraints.
    pub unavoidable_misses: usize,
}

impl ClairvoyantBound {
    pub fn on_time_upper_bound(&self) -> f64 {
        if self.deadlined_tasks == 0 {
            0.0
        } else {
            (self.deadlined_tasks - self.unavoidable_misses) as f64 / self.deadlined_tasks as f64
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Policy {
    RightShift,
    Buffered,
    Periodic,
    Adaptive,
}

#[derive(Clone, Copy)]
struct AdaptiveFeatures {
    state_adaptive: bool,
    dynamic_stability: bool,
    reserve: bool,
    recovery: bool,
    learned_bias: bool,
    carried_bias: bool,
    timed_refinement: bool,
}

impl AdaptiveFeatures {
    const LEGACY: Self = Self {
        state_adaptive: false,
        dynamic_stability: false,
        reserve: false,
        recovery: false,
        learned_bias: true,
        carried_bias: false,
        timed_refinement: true,
    };
    const FULL: Self = Self {
        state_adaptive: false,
        dynamic_stability: true,
        reserve: true,
        recovery: true,
        learned_bias: true,
        carried_bias: true,
        timed_refinement: true,
    };
    const STATE_ADAPTIVE: Self = Self {
        state_adaptive: true,
        ..Self::FULL
    };
}

pub fn study_adaptive_ablation(
    seed: u64,
    utilization: f64,
    config: &ExecutionSimConfig,
) -> Vec<(&'static str, ExecutionOutcome)> {
    let sim = simulation(seed, utilization, config);
    [
        ("legacy", AdaptiveFeatures::LEGACY),
        (
            "no_bias",
            AdaptiveFeatures {
                learned_bias: false,
                ..AdaptiveFeatures::FULL
            },
        ),
        (
            "no_dynamic_stability",
            AdaptiveFeatures {
                dynamic_stability: false,
                ..AdaptiveFeatures::FULL
            },
        ),
        (
            "no_reserve",
            AdaptiveFeatures {
                reserve: false,
                ..AdaptiveFeatures::FULL
            },
        ),
        (
            "no_recovery",
            AdaptiveFeatures {
                recovery: false,
                ..AdaptiveFeatures::FULL
            },
        ),
        (
            "no_carried_bias",
            AdaptiveFeatures {
                carried_bias: false,
                ..AdaptiveFeatures::FULL
            },
        ),
        ("full", AdaptiveFeatures::FULL),
    ]
    .into_iter()
    .map(|(label, features)| (label, sim.adaptive_outcome(features)))
    .collect()
}

struct Simulation {
    problem: Problem,
    actual: Vec<Minute>,
    events: Vec<DayEvents>,
    urgent_start: usize,
}

/// Cell index bits indicate reserve (1), stability relaxation (2), and bias EMA (4).
/// Midday recovery and PERT continuation are held fixed across all cells.
pub fn study_adaptive_factorial(
    seed: u64,
    utilization: f64,
    config: &ExecutionSimConfig,
) -> [ExecutionOutcome; 8] {
    let sim = simulation(seed, utilization, config);
    std::array::from_fn(|cell| {
        sim.adaptive_outcome(AdaptiveFeatures {
            reserve: cell & 1 != 0,
            dynamic_stability: cell & 2 != 0,
            learned_bias: cell & 4 != 0,
            ..AdaptiveFeatures::FULL
        })
    })
}

pub fn study_adaptive_controller(
    seed: u64,
    utilization: f64,
    config: &ExecutionSimConfig,
) -> [(&'static str, ExecutionOutcome); 3] {
    let sim = simulation(seed, utilization, config);
    [
        ("Legacy", AdaptiveFeatures::LEGACY),
        ("StaticFull", AdaptiveFeatures::FULL),
        ("StateAdaptive", AdaptiveFeatures::STATE_ADAPTIVE),
    ]
    .map(|(label, features)| (label, sim.adaptive_outcome(features)))
}

impl Simulation {
    fn adaptive_outcome(&self, mut features: AdaptiveFeatures) -> ExecutionOutcome {
        features.timed_refinement = false;
        let mut replay = Replay::new(self.problem.clone(), &self.actual, self.urgent_start);
        replay.features = features;
        replay
            .run(&self.events, Policy::Adaptive)
            .finish(self.problem.horizon_end)
    }
}

/// Paired StaticFull replays with identical durations and exogenous disruptions.
/// Both arms are measured against the sustainable policy, but only the second
/// arm enforces it.
pub fn study_human_constraints(
    seed: u64,
    utilization: f64,
    config: &ExecutionSimConfig,
) -> [ExecutionOutcome; 2] {
    let sim = simulation(seed, utilization, config);
    let sustainable = HardHumanConstraints::sustainable();
    [HardHumanConstraints::default(), sustainable].map(|limits| {
        let mut problem = sim.problem.clone();
        problem.execution_profile.hard_constraints = limits;
        let mut replay = Replay::new(problem, &sim.actual, sim.urgent_start);
        replay.diagnostics = sustainable;
        replay.features.timed_refinement = false;
        replay
            .run(&sim.events, Policy::Adaptive)
            .finish(sim.problem.horizon_end)
    })
}

#[derive(Clone, Copy)]
struct DayEvents {
    interruption: Option<TimeWindow>,
    miss_after: Option<Minute>,
    tighten: Option<TaskId>,
}

fn trial(probability: f64, rng: &mut StdRng) -> bool {
    rng.random::<f64>() < probability
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExecutionStudy {
    pub baseline: ExecutionOutcome,
    pub no_duration_error: ExecutionOutcome,
    pub no_session_skips: ExecutionOutcome,
    pub no_interruptions_or_arrivals: ExecutionOutcome,
    pub no_deadline_tightening: ExecutionOutcome,
    pub no_disruptions: ExecutionOutcome,
    pub full_hindsight: ClairvoyantBound,
    /// Reuses the baseline replay's skipped work intervals as calendar blocks.
    /// This matches the realized capacity of that replay, not all online policies.
    pub matched_capacity_hindsight: ClairvoyantBound,
}

pub fn study_execution(seed: u64, utilization: f64, config: &ExecutionSimConfig) -> ExecutionStudy {
    let sim = simulation(seed, utilization, config);
    let censor = sim.problem.horizon_end;
    let replay = |no_duration_error, no_session_skips, no_interruptions, no_tightening| {
        let mut problem = sim.problem.clone();
        let mut actual = sim.actual.clone();
        let mut events = sim.events.clone();
        if no_interruptions {
            problem.tasks.truncate(sim.urgent_start);
            actual.truncate(sim.urgent_start);
        }
        if no_duration_error {
            for (observed, task) in actual.iter_mut().zip(&problem.tasks) {
                *observed = task.remaining_duration();
            }
        }
        for event in &mut events {
            if no_session_skips {
                event.miss_after = None;
            }
            if no_interruptions {
                event.interruption = None;
            }
            if no_tightening {
                event.tighten = None;
            }
        }
        let mut replay = Replay::new(problem, &actual, sim.urgent_start);
        replay.features = AdaptiveFeatures::LEGACY;
        replay.run(&events, Policy::Adaptive).finish(censor)
    };
    let mut baseline = Replay::new(sim.problem.clone(), &sim.actual, sim.urgent_start);
    baseline.features = AdaptiveFeatures::LEGACY;
    let baseline = baseline.run(&sim.events, Policy::Adaptive);
    let matched_capacity_hindsight = hindsight_bound(&sim, &baseline.skipped);
    ExecutionStudy {
        baseline: baseline.finish(censor),
        no_duration_error: replay(true, false, false, false),
        no_session_skips: replay(false, true, false, false),
        no_interruptions_or_arrivals: replay(false, false, true, false),
        no_deadline_tightening: replay(false, false, false, true),
        no_disruptions: replay(true, true, true, true),
        full_hindsight: hindsight_bound(&sim, &[]),
        matched_capacity_hindsight,
    }
}

/// All online policies see the same latent durations and exogenous day events.
/// A missed-session shock skips the first movable session at or after its
/// timestamp, so which task is affected can depend on the policy's schedule.
pub fn simulate_long_running(
    seed: u64,
    target_utilization: f64,
    config: &ExecutionSimConfig,
) -> SimComparison {
    let sim = simulation(seed, target_utilization, config);
    let replay = |policy| {
        Replay::new(sim.problem.clone(), &sim.actual, sim.urgent_start)
            .run(&sim.events, policy)
            .finish(sim.problem.horizon_end)
    };
    SimComparison {
        right_shift: replay(Policy::RightShift),
        buffered: replay(Policy::Buffered),
        periodic: replay(Policy::Periodic),
        adaptive: replay(Policy::Adaptive),
        clairvoyant: hindsight_bound(&sim, &[]),
    }
}

pub fn solve_clairvoyant(
    seed: u64,
    target_utilization: f64,
    config: &ExecutionSimConfig,
) -> ClairvoyantBound {
    hindsight_bound(&simulation(seed, target_utilization, config), &[])
}

fn simulation(seed: u64, target_utilization: f64, config: &ExecutionSimConfig) -> Simulation {
    let mut problem = generate_unseen_workload(seed, config.days, target_utilization);
    let urgent_start = problem.tasks.len();
    let mut rng = StdRng::seed_from_u64(seed ^ 0x517c_c1b7_2722_0a95);
    let mut actual = problem
        .tasks
        .iter()
        .map(|t| {
            let estimate = t.remaining_duration();
            if t.fixed_start.is_some() {
                return estimate;
            }
            let bias = if config.estimation_bias.is_finite() {
                config.estimation_bias.clamp(-1.0, 0.95)
            } else {
                0.0
            };
            let variation = if trial(config.overrun_prob, &mut rng) {
                rng.random_range(1.5..=2.0)
            } else {
                rng.random_range(0.8..=1.2)
            };
            (estimate as f64 * variation / (1.0 - bias))
                .round()
                .max(1.0) as Minute
        })
        .collect::<Vec<_>>();
    let mut events = Vec::with_capacity(config.days);
    for day in 0..config.days {
        let base = day as Minute * DAY;
        let interruption = trial(config.interruption_prob, &mut rng).then(|| {
            let start = base + rng.random_range(660..=690);
            let end = start + rng.random_range(30..=60);
            let mut urgent = task(
                problem.tasks.len(),
                "Urgent response",
                rng.random_range(25..=45),
            );
            urgent.release = end;
            urgent.cognitive_load = 0.65;
            urgent.priority = 3.0;
            urgent.deadline = deadline(end + 150, DeadlineKind::Soft, 6.0);
            actual.push(urgent.remaining_duration());
            problem.tasks.push(urgent);
            TimeWindow { start, end }
        });
        let miss_after = trial(config.missed_session_prob, &mut rng)
            .then(|| base + rng.random_range(START..=AFTERNOON));
        let tighten = if trial(config.deadline_shift_prob, &mut rng) {
            let candidates = problem
                .tasks
                .iter()
                .filter(|t| {
                    t.release <= base + START
                        && t.deadline.is_some_and(|d| d.time >= base + DAY + END)
                        && !events.iter().any(|e: &DayEvents| e.tighten == Some(t.id))
                })
                .map(|t| t.id)
                .collect::<Vec<_>>();
            (!candidates.is_empty()).then(|| candidates[rng.random_range(0..candidates.len())])
        } else {
            None
        };
        events.push(DayEvents {
            interruption,
            miss_after,
            tighten,
        });
    }
    Simulation {
        problem,
        actual,
        events,
        urgent_start,
    }
}

fn extend_horizon(problem: &mut Problem) {
    let end = problem.horizon_end;
    problem.horizon_end += 3 * DAY;
    let tail = (0..3).flat_map(|day| {
        let base = end + day * DAY;
        [
            TimeWindow {
                start: base + START,
                end: base + LUNCH,
            },
            TimeWindow {
                start: base + AFTERNOON,
                end: base + END,
            },
        ]
    });
    problem.calendar = Calendar::new(
        problem
            .calendar
            .availability()
            .iter()
            .copied()
            .chain(tail)
            .collect(),
        problem.calendar.energy_slots().to_vec(),
    );
}

fn hindsight_bound(sim: &Simulation, skipped: &[TimeWindow]) -> ClairvoyantBound {
    let mut problem = sim.problem.clone();
    let censor = problem.horizon_end;
    for event in &sim.events {
        if let Some(block) = event.interruption {
            problem.calendar.block_window(block);
        }
        if let Some(id) = event.tighten
            && let Some(due) = &mut problem.tasks[id.0].deadline
        {
            due.time -= DAY;
        }
    }
    for task in &mut problem.tasks {
        task.duration = DurationDist::Deterministic(sim.actual[task.id.0]);
    }
    for &block in skipped {
        problem.calendar.block_window(block);
    }
    let (deadlined_tasks, unavoidable_misses) = deadline_capacity_bound(&problem);
    let mut replay = Replay::new(problem, &sim.actual, sim.urgent_start);
    replay.outcome.interrupted_days = sim
        .events
        .iter()
        .filter(|e| e.interruption.is_some())
        .count();
    replay.outcome.tightened_deadlines = sim.events.iter().filter(|e| e.tighten.is_some()).count();
    let config = SolverConfig::for_problem(&replay.problem);
    let hindsight = solve(&replay.problem, &config).ok().and_then(|result| {
        let score = |schedule: &Schedule| {
            schedule
                .tasks
                .iter()
                .filter(|p| {
                    replay.problem.tasks[p.task_id.0]
                        .deadline
                        .is_some_and(|d| p.end().is_some_and(|end| end <= d.time.min(censor)))
                })
                .count()
        };
        let (best, _) = std::iter::once((result.schedule, result.objective))
            .chain(result.pareto_front)
            .filter(|(_, obj)| obj.is_feasible())
            .max_by(|(a, x), (b, y)| {
                score(a).cmp(&score(b)).then_with(|| {
                    y.scalarize(&config.weights)
                        .total_cmp(&x.scalarize(&config.weights))
                })
            })?;
        for task in best.tasks {
            let i = task.task_id.0;
            for chunk in task.chunks {
                let end = chunk.end.min(censor);
                if chunk.start < end {
                    replay.history.tasks[i].chunks.push(ScheduledChunk {
                        start: chunk.start,
                        end,
                    });
                    replay.progress[i] += end - chunk.start;
                    if replay.progress[i] == replay.actual[i] {
                        replay.completions[i] = Some(end);
                    }
                }
            }
        }
        Some(replay.finish(censor))
    });
    ClairvoyantBound {
        hindsight,
        deadlined_tasks,
        unavoidable_misses,
    }
}

/// Necessary workload inequalities over every release/deadline interval.
/// This relaxes dependencies, chunk rules and policy-dependent missed sessions.
fn deadline_capacity_bound(problem: &Problem) -> (usize, usize) {
    let deadlines = problem
        .tasks
        .iter()
        .filter_map(|t| {
            t.deadline.map(|d| {
                (
                    t.release.max(problem.horizon_start),
                    d.time.min(problem.horizon_end),
                    t.remaining_duration(),
                )
            })
        })
        .collect::<Vec<_>>();
    let n = deadlines.len();
    if n == 0 {
        return (0, 0);
    }
    let mut free = problem.calendar.clone();
    for t in &problem.tasks {
        if let Some(start) = t.fixed_start {
            free.block_window(TimeWindow {
                start,
                end: start + t.remaining_duration(),
            });
        }
    }
    let mut releases = deadlines.iter().map(|d| d.0).collect::<Vec<_>>();
    let mut dues = deadlines.iter().map(|d| d.1).collect::<Vec<_>>();
    releases.sort_unstable();
    releases.dedup();
    dues.sort_unstable();
    dues.dedup();
    let mut vars = variables!();
    let keep = deadlines
        .iter()
        .map(|&(r, d, p)| {
            let capacity: Minute = free
                .availability()
                .iter()
                .map(|w| (w.end.min(d) - w.start.max(r)).max(0))
                .sum();
            vars.add(if p > capacity {
                variable().max(0.0).min(0.0)
            } else {
                variable().binary()
            })
        })
        .collect::<Vec<_>>();
    let objective: Expression = keep.iter().copied().sum();
    let mut model = vars
        .maximise(objective.clone())
        .using(highs)
        .set_option("mip_abs_gap", 0.0)
        .set_option("mip_rel_gap", 0.0)
        .set_time_limit(2.0);
    for r in releases {
        for &d in &dues {
            if d <= r {
                continue;
            }
            let capacity: Minute = free
                .availability()
                .iter()
                .map(|w| (w.end.min(d) - w.start.max(r)).max(0))
                .sum();
            let jobs = deadlines
                .iter()
                .zip(&keep)
                .filter(|&(&(release, due, _), _)| release >= r && due <= d);
            let work: Expression = jobs.map(|(&(_, _, p), &x)| p as f64 * x).sum();
            model.add_constraint(constraint!(work <= capacity as f64));
        }
    }
    // An incumbent from a timed-out maximization is not an upper bound.
    let misses = model
        .solve()
        .ok()
        .filter(|s| matches!(s.status(), SolutionStatus::Optimal))
        .map_or(0, |s| n - (s.eval(&objective).round() as usize).min(n));
    (n, misses)
}

fn buffered_plan(problem: &Problem, config: &SolverConfig) -> Option<Schedule> {
    let plan = solve(problem, config).ok()?.schedule;
    let mut buffered = problem.clone();
    let mut changed = false;
    for buffer in compute_buffers(problem, &plan, &ProactiveConfig::default()) {
        let t = &mut buffered.tasks[problem.tasks.iter().position(|t| t.id == buffer.task_id)?];
        if buffer.recommended_minutes > 0
            && let Some(due) = &mut t.deadline
        {
            due.time = due.time.saturating_sub(buffer.recommended_minutes);
            changed = true;
        }
    }
    if changed
        && let Ok(result) = solve(&buffered, config)
        && result.objective.is_feasible()
        && evaluate(problem, &result.schedule, None).is_feasible()
    {
        return Some(result.schedule);
    }
    Some(plan)
}

struct Replay<'a> {
    problem: Problem,
    cutoff: Minute,
    actual: &'a [Minute],
    urgent_start: usize,
    progress: Vec<Minute>,
    completions: Vec<Option<Minute>>,
    history: Schedule,
    plan: Schedule,
    bias: BiasTracker,
    plan_bias: BiasTracker,
    bias_at_start: Vec<Option<BiasTracker>>,
    skipped: Vec<TimeWindow>,
    repair_needed: bool,
    features: AdaptiveFeatures,
    outcome: ExecutionOutcome,
    diagnostics: HardHumanConstraints,
    executed_work: Vec<crate::workload::Work>,
}

impl<'a> Replay<'a> {
    fn new(mut problem: Problem, actual: &'a [Minute], urgent_start: usize) -> Self {
        let cutoff = problem.horizon_end;
        extend_horizon(&mut problem);
        Self {
            history: Schedule {
                tasks: problem
                    .tasks
                    .iter()
                    .map(|t| ScheduledTask {
                        task_id: t.id,
                        chunks: Vec::new(),
                    })
                    .collect(),
            },
            diagnostics: problem.execution_profile.hard_constraints,
            executed_work: Vec::new(),
            problem,
            cutoff,
            actual,
            urgent_start,
            progress: vec![0; actual.len()],
            completions: vec![None; actual.len()],
            plan: Schedule::default(),
            bias: BiasTracker::default(),
            plan_bias: BiasTracker::default(),
            bias_at_start: vec![None; actual.len()],
            skipped: Vec::new(),
            repair_needed: false,
            features: AdaptiveFeatures::FULL,
            outcome: ExecutionOutcome {
                history_preserved: true,
                ..ExecutionOutcome::default()
            },
        }
    }

    fn replan(&mut self, now: Minute, policy: Policy, morning: bool, initial: bool) {
        self.repair_needed = false;
        self.plan_bias = self.bias;
        let mut remaining = self.problem.clone();
        if !remaining.execution_profile.hard_constraints.active() {
            remaining.horizon_start = now;
            remaining
                .calendar
                .block_window(TimeWindow { start: 0, end: now });
        }
        remaining.tasks.retain(|t| {
            (t.id.0 < self.urgent_start || t.release <= now) && self.completions[t.id.0].is_none()
        });
        let mut active = vec![false; self.actual.len()];
        for t in &mut remaining.tasks {
            let i = t.id.0;
            active[i] = true;
            t.release = t.release.max(now);
            if t.fixed_start.is_some_and(|start| start < now) {
                t.fixed_start = None;
            }
            let done = self.progress[i];
            if policy == Policy::Adaptive
                && self.features.learned_bias
                && t.fixed_start.is_none()
                && (!self.features.carried_bias || i < self.urgent_start)
            {
                let bias = if done == 0 {
                    Some(self.plan_bias)
                } else if self.features.carried_bias {
                    self.bias_at_start[i]
                } else {
                    None
                };
                if let Some(bias) = bias {
                    t.duration = if self.features.state_adaptive {
                        bias.adjust(t.duration)
                    } else {
                        bias.adjust_legacy(t.duration)
                    };
                }
            }
            if policy == Policy::Adaptive && self.features.carried_bias && done > 0 {
                t.duration = unfinished_duration(t.duration, done);
            } else {
                t.progress_done = done;
            }
            if t.remaining_duration() == 0 {
                // We know it is unfinished, not its hidden actual duration.
                let extension = (t.duration.std_dev().ceil() as Minute)
                    .max(t.duration.expected_minutes() / 5)
                    .max(1);
                t.duration = DurationDist::Deterministic(done + extension);
            }
            let left = t.remaining_duration();
            if let SplitPolicy::Preemptible {
                min_chunk,
                max_chunk,
                ..
            } = t.split
                && left <= max_chunk
                && left < min_chunk
            {
                // Observed work can leave a genuine short remainder.
                t.split = SplitPolicy::NonPreemptible;
            }
        }
        remaining
            .dependencies
            .retain(|d| active[d.from.0] && active[d.to.0]);
        if remaining.tasks.is_empty() {
            self.plan.tasks.clear();
            return;
        }
        let baseline = Schedule {
            tasks: self
                .plan
                .tasks
                .iter()
                .filter(|p| active[p.task_id.0])
                .filter_map(|p| {
                    let chunks: Vec<_> = p
                        .chunks
                        .iter()
                        .copied()
                        .filter(|c| c.start >= now)
                        .collect();
                    (!chunks.is_empty()).then_some(ScheduledTask {
                        task_id: p.task_id,
                        chunks,
                    })
                })
                .collect(),
        };
        let mut config = SolverConfig::for_problem(&remaining);
        config.enable_exact_refinement = self.features.timed_refinement;
        let right = right_shift(&remaining, &baseline, &config.weights).ok();
        let state_adaptive = policy == Policy::Adaptive && self.features.state_adaptive;
        let result = if initial && policy == Policy::Buffered {
            buffered_plan(&remaining, &config)
                .map(|s| {
                    let score = evaluate(&remaining, &s, None);
                    (s, score)
                })
                .or(right)
        } else if initial || policy == Policy::Adaptive || (morning && policy == Policy::Periodic) {
            if policy == Policy::Adaptive && !baseline.tasks.is_empty() {
                config.baseline = Some(baseline.clone());
                if self.features.dynamic_stability
                    && let Some((schedule, projection)) = &right
                {
                    config.weights.stability = if state_adaptive {
                        deadline_stress_stability(
                            &remaining,
                            config.weights.stability,
                            &config.weights,
                            schedule,
                            projection,
                        )
                    } else {
                        relaxed_stability(config.weights.stability, &config.weights, projection)
                    };
                }
            }
            if policy == Policy::Adaptive && self.features.reserve {
                let profile = remaining.execution_profile;
                let headroom = if state_adaptive {
                    recovery_headroom(&remaining, self.cutoff, false)
                } else {
                    1.0
                };
                let targets: Vec<_> = remaining
                    .tasks
                    .iter()
                    .map(|task| {
                        let due = task.deadline.filter(|d| d.kind == DeadlineKind::Soft)?;
                        let reserve = recovery_reserve(task, profile);
                        if state_adaptive {
                            let prefix =
                                recovery_headroom(&remaining, due.time.min(self.cutoff), true);
                            capacity_gated_deadline(
                                &remaining.calendar,
                                task,
                                due.time,
                                reserve,
                                headroom.min(prefix),
                            )
                        } else {
                            buffered_deadline(&remaining.calendar, task.release, due.time, reserve)
                                .filter(|&target| {
                                    target.saturating_sub(task.release) >= task.remaining_duration()
                                })
                        }
                    })
                    .collect();
                for (task, target) in remaining.tasks.iter_mut().zip(targets) {
                    if let (Some(due), Some(target)) = (&mut task.deadline, target) {
                        due.time = target;
                    }
                }
            }
            let optimized =
                solve_with_warm_start(&remaining, &config, right.as_ref().map(|r| &r.0))
                    .ok()
                    .map(|r| (r.schedule, r.objective));
            if state_adaptive
                && now.rem_euclid(DAY) == AFTERNOON
                && let (Some((candidate, candidate_score)), Some((fallback, score))) =
                    (&optimized, &right)
                && score.is_feasible()
                && (!candidate_score.is_feasible()
                    || self.recovery_regresses(now, candidate, fallback))
            {
                right
            } else {
                optimized.or(right)
            }
        } else {
            right
        };
        if let Some((schedule, score)) = result {
            self.outcome.infeasible_replans += usize::from(!score.is_feasible());
            self.outcome.cumulative_stability_cost +=
                evaluate(&remaining, &schedule, Some(&baseline)).stability_cost;
            self.outcome.history_preserved &= schedule
                .tasks
                .iter()
                .flat_map(|p| &p.chunks)
                .all(|c| c.start >= now);
            let mut planned = self.problem.clone();
            planned.execution_profile.hard_constraints = self.diagnostics;
            let audit = super::inspection::inspect(&planned, &schedule).structure;
            self.outcome.max_planned_continuous_work_min = self
                .outcome
                .max_planned_continuous_work_min
                .max(audit.max_continuous_work_min);
            self.outcome.planned_continuous_violations += audit.continuous_work_violations;
            self.outcome.planned_daily_work_violations += audit.daily_work_violations;
            self.plan = schedule;
        } else {
            self.outcome.infeasible_replans += 1;
            self.plan.tasks.clear();
        }
    }

    fn execute(
        &mut self,
        from: Minute,
        to: Minute,
        miss_after: &mut Option<Minute>,
        adaptive: bool,
    ) {
        let mut chunks = self
            .plan
            .tasks
            .iter()
            .flat_map(|p| p.chunks.iter().map(move |c| (c.start, c.end, p.task_id)))
            .collect::<Vec<_>>();
        chunks.sort_unstable();
        let limits = self.problem.execution_profile.hard_constraints;
        let fixed_plan: Vec<_> = if limits.max_continuous_work_min.is_some() {
            chunks
                .iter()
                .filter(|&&(start, end, id)| {
                    from <= start
                        && start < end
                        && crate::workload::exempt(&self.problem.tasks[id.0])
                        && crate::workload::consumes_work(&self.problem.tasks[id.0])
                })
                .map(|&(start, end, _)| (start, end, true))
                .collect()
        } else {
            Vec::new()
        };
        let mut previous_end = from;
        let mut last_planned_end = vec![0; self.actual.len()];
        for &(_, end, id) in &chunks {
            last_planned_end[id.0] = last_planned_end[id.0].max(end);
        }
        for (index, &(start, planned_end, id)) in chunks.iter().enumerate() {
            let i = id.0;
            let mut end = planned_end.min(to);
            if start < from || end <= start || self.completions[i].is_some() {
                continue;
            }
            if self.problem.dependencies.iter().any(|d| {
                d.to == id && self.completions[d.from.0].is_none_or(|done| done + d.min_lag > start)
            }) {
                self.outcome.dependency_blocked_minutes += end - start;
                self.repair_needed = true;
                continue;
            }
            let task = &self.problem.tasks[i];
            if task.fixed_start.is_none() && miss_after.is_some_and(|cutoff| start >= cutoff) {
                *miss_after = None;
                self.outcome.missed_sessions += 1;
                self.outcome.missed_session_minutes += end - start;
                self.skipped.push(TimeWindow { start, end });
                self.repair_needed = true;
                continue;
            }
            let estimate = task.remaining_duration();
            let prior = self.progress[i];
            if planned_end == last_planned_end[i]
                && prior < estimate
                && prior + (end - start) >= estimate
                && self.actual[i] > estimate
                && let Some(window) = self
                    .problem
                    .calendar
                    .availability()
                    .iter()
                    .find(|w| w.start <= start && planned_end <= w.end)
            {
                let next_start = chunks.get(index + 1).map_or(to, |c| c.0);
                let chunk_limit = match task.split {
                    SplitPolicy::Preemptible { max_chunk, .. } => start + max_chunk,
                    SplitPolicy::NonPreemptible => to,
                };
                end = to.min(next_start).min(window.end).min(chunk_limit).max(end);
            }
            let fixed = crate::workload::exempt(task);
            let work = crate::workload::consumes_work(task);
            let windows = if limits.active() && !fixed && work {
                let future = fixed_plan.partition_point(|&(at, _, _)| at < end);
                let mut workload = self.executed_work.clone();
                workload.extend_from_slice(&fixed_plan[future..]);
                crate::workload::slots(
                    &self.problem,
                    &self.problem.calendar,
                    &workload,
                    TimeWindow { start, end },
                    1,
                    false,
                )
                .availability()
                .to_vec()
            } else {
                vec![TimeWindow { start, end }]
            };
            let mut used = 0;
            let mut finish = start;
            for window in windows {
                let minutes = (window.end - window.start).min(self.actual[i] - prior - used);
                if minutes <= 0 {
                    break;
                }
                finish = window.start + minutes;
                self.outcome.history_preserved &= window.start >= previous_end;
                previous_end = finish;
                self.history.tasks[i].chunks.push(ScheduledChunk {
                    start: window.start,
                    end: finish,
                });
                if work {
                    self.executed_work.push((window.start, finish, fixed));
                }
                used += minutes;
            }
            self.repair_needed |= used < (end - start).min(self.actual[i] - prior);
            if used == 0 {
                continue;
            }
            if adaptive && prior == 0 && task.fixed_start.is_none() {
                self.bias_at_start[i] = Some(self.plan_bias);
            }
            self.progress[i] += used;
            if self.actual[i] > estimate && prior < estimate && self.progress[i] >= estimate {
                self.outcome.observed_overruns += 1;
            }
            self.repair_needed |=
                planned_end == last_planned_end[i] && self.progress[i] < self.actual[i];
            if self.progress[i] == self.actual[i] {
                self.completions[i] = Some(finish);
            }
            if adaptive
                && self.features.learned_bias
                && task.fixed_start.is_none()
                && (!self.features.carried_bias || i < self.urgent_start)
                && self.completions[i].is_some()
            {
                self.bias.observe(estimate, self.progress[i]);
            }
        }
    }

    fn recovery_regresses(&self, now: Minute, candidate: &Schedule, fallback: &Schedule) -> bool {
        let day = now.div_euclid(DAY) * DAY;
        let profile = self.problem.execution_profile;
        let score = |plan: &Schedule| {
            let mut joined = self.history.clone();
            for task in &plan.tasks {
                joined.tasks[task.task_id.0]
                    .chunks
                    .extend_from_slice(&task.chunks);
            }
            let audit = super::inspection::inspect(&self.problem, &joined);
            let on_time = self
                .problem
                .tasks
                .iter()
                .filter(|t| {
                    t.deadline.is_some_and(|due| {
                        self.completions[t.id.0]
                            .or_else(|| plan.get(t.id).and_then(ScheduledTask::end))
                            .is_some_and(|end| end <= due.time.min(self.cutoff))
                    })
                })
                .count();
            let mut streak_start = day;
            let mut previous_end = None;
            let mut longest = 0;
            for chunk in audit
                .chunks
                .iter()
                .filter(|c| (day..day + DAY).contains(&c.start))
            {
                if previous_end.is_none_or(|end| ((chunk.start - end) as f64) >= profile.recovery())
                {
                    streak_start = chunk.start;
                }
                previous_end = Some(chunk.end);
                longest = longest.max(chunk.end - streak_start);
            }
            (
                on_time,
                audit.structure.pathological_short_splits,
                longest.max(profile.unbroken_limit() as Minute),
            )
        };
        let (on_time, splits, longest) = score(candidate);
        let (fallback_on_time, fallback_splits, fallback_longest) = score(fallback);
        fallback_on_time >= on_time
            && fallback_splits <= splits
            && fallback_longest <= longest
            && (fallback_splits < splits || fallback_longest < longest)
    }

    fn run(mut self, events: &[DayEvents], policy: Policy) -> Self {
        let adaptive = policy == Policy::Adaptive;
        for (day, event) in events.iter().enumerate() {
            let base = day as Minute * DAY;
            let mut missed = event.miss_after;
            if let Some(id) = event.tighten
                && let Some(due) = &mut self.problem.tasks[id.0].deadline
            {
                due.time -= DAY;
                self.outcome.tightened_deadlines += 1;
            }
            self.replan(base + START, policy, true, day == 0);
            if let Some(block) = event.interruption {
                self.execute(base + START, block.start, &mut missed, adaptive);
                self.problem.calendar.block_window(block);
                self.outcome.interrupted_days += 1;
                self.replan(block.end, policy, false, false);
                self.execute_day_tail(base, block.end, policy, &mut missed);
            } else {
                self.execute_day_tail(base, base + START, policy, &mut missed);
            }
        }
        self
    }

    fn execute_day_tail(
        &mut self,
        base: Minute,
        from: Minute,
        policy: Policy,
        missed: &mut Option<Minute>,
    ) {
        let adaptive = policy == Policy::Adaptive;
        if adaptive && self.features.recovery {
            self.execute(from, base + LUNCH, missed, adaptive);
            if self.repair_needed {
                self.replan(base + AFTERNOON, policy, false, false);
            }
            self.execute(base + AFTERNOON, base + END, missed, adaptive);
        } else {
            self.execute(from, base + END, missed, adaptive);
        }
    }

    fn finish(mut self, censor: Minute) -> ExecutionOutcome {
        let mut completed_deadlines = 0;
        let mut on_time = 0;
        let mut deadline_count = 0;
        let mut slack = 0.0;
        for task in &self.problem.tasks {
            let completed = self.completions[task.id.0];
            self.outcome.completed_tasks += usize::from(completed.is_some());
            self.outcome.unfinished_tasks += usize::from(completed.is_none());
            if let Some(due) = task.deadline {
                deadline_count += 1;
                if let Some(end) = completed {
                    completed_deadlines += 1;
                    on_time += usize::from(end <= due.time);
                    self.outcome.on_time_known_tasks +=
                        usize::from(end <= due.time && task.id.0 < self.urgent_start);
                    slack += (due.time - end) as f64;
                }
                // Unfinished jobs contribute their accrued tardiness through the
                // cutoff, rather than disappearing from the comparison.
                self.outcome.cumulative_weighted_tardiness +=
                    (completed.unwrap_or(censor) - due.time).max(0) as f64
                        * (task.priority + due.tardiness_weight);
            }
        }
        self.outcome.average_deadline_slack =
            (completed_deadlines > 0).then(|| slack / completed_deadlines as f64);
        if deadline_count > 0 {
            self.outcome.on_time_completion_rate = on_time as f64 / deadline_count as f64;
        }
        self.outcome.deadlined_tasks = deadline_count;
        self.outcome.on_time_tasks = on_time;
        let mut executed = self.problem;
        executed.horizon_end = censor;
        executed.execution_profile.hard_constraints = self.diagnostics;
        for t in &mut executed.tasks {
            t.duration = DurationDist::Deterministic(self.actual[t.id.0]);
        }
        let audit = super::inspection::inspect(&executed, &self.history);
        self.outcome.history_preserved &= audit.chunks.windows(2).all(|p| p[0].end <= p[1].start)
            && audit
                .chunks
                .iter()
                .all(|c| executed.calendar.is_available(c.start, c.end))
            && self
                .history
                .tasks
                .iter()
                .all(|p| p.total_duration() == self.progress[p.task_id.0]);
        let s = audit.structure;
        self.outcome.inherently_short_tasks = s.inherently_short_tasks;
        self.outcome.pathological_short_splits = s.pathological_short_splits;
        self.outcome.daily_workload_cv = s.daily_cv;
        self.outcome.days_over_80_percent_capacity = s.high_capacity_days;
        self.outcome.longest_continuous_work = s.longest_work;
        self.outcome.max_realized_continuous_work_min = s.max_continuous_work_min;
        self.outcome.realized_continuous_violations = s.continuous_work_violations;
        self.outcome.realized_daily_work_violations = s.daily_work_violations;
        self.outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_paces_an_overrun_before_upcoming_fixed_work() {
        let mut problem = generate_unseen_workload(101, 1, 0.65);
        problem.tasks.truncate(2);
        problem.dependencies.clear();
        let start = AFTERNOON;
        for (task, duration) in problem.tasks.iter_mut().zip([90, 30]) {
            task.duration = DurationDist::Deterministic(duration);
        }
        problem.tasks[0].fixed_start = None;
        problem.tasks[0].split = SplitPolicy::NonPreemptible;
        problem.tasks[1].fixed_start = Some(start + 110);
        let mut plan = Schedule::default();
        for (i, (s, e)) in [(start, start + 90), (start + 110, start + 140)]
            .into_iter()
            .enumerate()
        {
            plan.tasks.push(ScheduledTask {
                task_id: TaskId(i),
                chunks: vec![ScheduledChunk { start: s, end: e }],
            });
        }
        for (enforce, expected_work, violations) in [(false, 110, 1), (true, 95, 0)] {
            let mut problem = problem.clone();
            let limits = HardHumanConstraints::sustainable();
            if enforce {
                problem.execution_profile.hard_constraints = limits;
            }
            let mut replay = Replay::new(problem, &[120, 30], 2);
            replay.plan = plan.clone();
            replay.diagnostics = limits;
            replay.execute(start, END, &mut None, true);
            assert_eq!(replay.progress, [expected_work, 30]);
            assert_eq!(
                replay.finish(DAY).realized_continuous_violations,
                violations
            );
        }
    }

    #[test]
    fn recovery_prefers_a_break_without_giving_up_on_time_work() {
        let mut problem = generate_unseen_workload(101, 1, 0.65);
        problem.tasks.truncate(2);
        problem.tasks[1].deadline = deadline(AFTERNOON + 125, DeadlineKind::Soft, 1.0);
        let replay = Replay::new(problem, &[60, 60], 2);
        let plan = |gap| Schedule {
            tasks: [AFTERNOON, AFTERNOON + 60 + gap]
                .into_iter()
                .enumerate()
                .map(|(i, start)| ScheduledTask {
                    task_id: TaskId(i),
                    chunks: vec![ScheduledChunk {
                        start,
                        end: start + 60,
                    }],
                })
                .collect(),
        };
        let dense = plan(0);
        let with_break = plan(15);
        assert!(!replay.recovery_regresses(AFTERNOON, &dense, &with_break));
        let mut replay = replay;
        replay.problem.tasks[1].deadline.as_mut().unwrap().time = AFTERNOON + 135;
        assert!(replay.recovery_regresses(AFTERNOON, &dense, &with_break));
        assert!(!replay.recovery_regresses(AFTERNOON, &with_break, &with_break));
        assert!(!replay.recovery_regresses(AFTERNOON, &Schedule::default(), &Schedule::default()));
    }

    #[test]
    fn reserve_gating_handles_headroom_saturation_and_missing_capacity() {
        let mut problem = generate_unseen_workload(101, 1, 0.65);
        problem.tasks.truncate(1);
        let start = problem.horizon_start;
        let end = start + 100;
        problem.calendar = Calendar::new(vec![TimeWindow { start, end }], vec![]);
        let t = &mut problem.tasks[0];
        t.release = start;
        t.duration = DurationDist::Deterministic(50);
        let gate = recovery_headroom(&problem, end, false);
        assert_eq!(gate, 0.5);
        assert_eq!(
            capacity_gated_deadline(&problem.calendar, &problem.tasks[0], end, 20, gate),
            Some(end - 10)
        );
        assert_eq!(recovery_headroom(&problem, start, false), 0.0);
        problem.tasks[0].duration = DurationDist::Deterministic(100);
        assert_eq!(recovery_headroom(&problem, end, false), 0.0);
        assert_eq!(
            capacity_gated_deadline(&problem.calendar, &problem.tasks[0], end, 20, 1.0),
            None
        );
    }
}
