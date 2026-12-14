use crate::model::{DeadlineKind, DepKind, Dependency, Minute, Problem, SplitPolicy, Task, TaskId};
use std::collections::{HashMap, VecDeque};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TimeBounds {
    pub es: Minute,
    pub ls: Minute,
    pub ef: Minute,
    pub lf: Minute,
}

impl TimeBounds {
    pub fn slack(&self) -> Minute {
        self.ls.saturating_sub(self.es)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Conflict {
    pub message: String,
    pub involved_tasks: Vec<TaskId>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PropagationResult {
    /// Indexed by position in `Problem::tasks`, not by the numeric value of a task ID.
    pub bounds: Vec<TimeBounds>,
    pub critical_path: Vec<TaskId>,
    /// Dependency topological order for DAGs. Feasible dependency cycles have no strict
    /// topological order; tasks left after Kahn's traversal are appended in input order.
    pub topo_order: Vec<TaskId>,
}

#[derive(Clone, Copy)]
struct Edge {
    from: usize,
    to: usize,
    weight: i128,
}

/// Tighten a necessary temporal relaxation; success does not imply a feasible schedule.
/// Preemptible tasks only require an elapsed span at least as long as the remaining work.
pub fn propagate(problem: &Problem) -> Result<PropagationResult, Conflict> {
    let tasks = &problem.tasks;
    if problem.horizon_start > problem.horizon_end {
        return Err(conflict("reversed planning horizon", vec![]));
    }
    let mut ids = HashMap::with_capacity(tasks.len());
    for (i, task) in tasks.iter().enumerate() {
        if !task.valid_duration_bounds() {
            return Err(conflict("invalid activity duration bounds", vec![task.id]));
        }
        if ids.insert(task.id, i).is_some() {
            return Err(conflict("duplicate task ID", vec![task.id]));
        }
    }
    let origin = 2 * tasks.len();
    let mut base = Vec::new();
    let mut limits = Vec::with_capacity(tasks.len());
    let deferrable: Vec<_> = tasks.iter().map(|task| problem.deferrable(task)).collect();
    for (i, task) in tasks.iter().enumerate() {
        let (s, f) = (2 * i, 2 * i + 1);
        let release = task.release.max(problem.horizon_start);
        let deadline = task
            .deadline
            .filter(|d| d.kind == DeadlineKind::Hard)
            .map_or(problem.horizon_end, |d| d.time.min(problem.horizon_end));
        let (release, deadline) = if deferrable[i] {
            (release.min(deadline), deadline)
        } else {
            (release, deadline)
        };
        let (min_duration, max_duration) = task.remaining_bounds();
        let mut duration = i128::from(min_duration);
        if deferrable[i] {
            duration = duration.min(i128::from(deadline) - i128::from(release));
        }
        constrain(&mut base, f, s, -duration);
        if task.split == SplitPolicy::NonPreemptible || max_duration == 0 {
            let upper = if min_duration == max_duration {
                duration
            } else {
                i128::from(max_duration)
            };
            constrain(&mut base, s, f, upper);
        }
        if let Some(at) = task.fixed_start {
            constrain(&mut base, origin, s, i128::from(at));
            constrain(&mut base, s, origin, -i128::from(at));
        }
        limits.push((i128::from(release), i128::from(deadline)));
    }

    let mut outgoing = vec![Vec::new(); tasks.len()];
    let mut indegree = vec![0; tasks.len()];
    for dep in &problem.dependencies {
        let (Some(&from), Some(&to)) = (ids.get(&dep.from), ids.get(&dep.to)) else {
            return Err(conflict(
                "dependency refers to an unknown task ID",
                vec![dep.from, dep.to],
            ));
        };
        let (u, v) = endpoints(dep, from, to);
        constrain(&mut base, v, u, -i128::from(dep.min_lag));
        if let Some(max) = dep.max_lag {
            constrain(&mut base, u, v, i128::from(max));
        }
        outgoing[from].push((to, dep));
        indegree[to] += 1;
    }

    let mut edges = base;
    let base_len = edges.len();
    let bounds = loop {
        edges.truncate(base_len);
        for (i, &(release, deadline)) in limits.iter().enumerate() {
            constrain(&mut edges, 2 * i, origin, -release);
            constrain(&mut edges, origin, 2 * i + 1, deadline);
        }
        let upper = shortest_paths(&edges, origin, tasks, false)?;
        let rev = shortest_paths(&edges, origin, tasks, true)?;
        let bounds: Vec<_> = (0..tasks.len())
            .map(|i| TimeBounds {
                es: (-rev[2 * i]) as Minute,
                ls: upper[2 * i] as Minute,
                ef: (-rev[2 * i + 1]) as Minute,
                lf: upper[2 * i + 1] as Minute,
            })
            .collect();
        let mut tightened: Vec<_> = bounds
            .iter()
            .map(|b| (i128::from(b.es), i128::from(b.lf)))
            .collect();
        for (i, ((task, b), (release, deadline))) in
            tasks.iter().zip(&bounds).zip(&mut tightened).enumerate()
        {
            let duration = task.remaining_bounds().0;
            if deferrable[i] || task.split != SplitPolicy::NonPreemptible || duration == 0 {
                continue;
            }
            let Some(es) = problem.calendar.earliest_fit(b.es, duration) else {
                return Err(conflict("no calendar window fits task", vec![task.id]));
            };
            let Some(ls) = problem.calendar.latest_fit(b.lf, duration) else {
                return Err(conflict("no calendar window fits task", vec![task.id]));
            };
            if es > ls {
                return Err(conflict(
                    "no calendar window fits task bounds",
                    vec![task.id],
                ));
            }
            *release = i128::from(es);
            *deadline = i128::from(ls) + i128::from(duration);
        }
        unary_pass(tasks, &bounds, &deferrable, false, &mut tightened)?;
        unary_pass(tasks, &bounds, &deferrable, true, &mut tightened)?;

        if bounds
            .iter()
            .zip(&tightened)
            .all(|(b, &(r, d))| i128::from(b.es) == r && i128::from(b.lf) == d)
        {
            break bounds;
        }
        limits = tightened;
    };

    let order = dependency_order(&outgoing, indegree);
    let critical_path = critical_path(tasks, &bounds, &outgoing, &order);
    Ok(PropagationResult {
        bounds,
        critical_path,
        topo_order: order.into_iter().map(|i| tasks[i].id).collect(),
    })
}

fn conflict(message: &str, involved_tasks: Vec<TaskId>) -> Conflict {
    Conflict {
        message: message.into(),
        involved_tasks,
    }
}

fn constrain(edges: &mut Vec<Edge>, from: usize, to: usize, weight: i128) {
    edges.push(Edge { from, to, weight });
}

fn endpoints(dep: &Dependency, from: usize, to: usize) -> (usize, usize) {
    match dep.kind {
        DepKind::FinishToStart => (2 * from + 1, 2 * to),
        DepKind::StartToStart => (2 * from, 2 * to),
        DepKind::FinishToFinish => (2 * from + 1, 2 * to + 1),
    }
}

fn shortest_paths(
    edges: &[Edge],
    origin: usize,
    tasks: &[Task],
    reverse: bool,
) -> Result<Vec<i128>, Conflict> {
    let vertices = origin + 1;
    let mut distance = vec![None; vertices];
    let mut previous = vec![0; vertices];
    distance[origin] = Some(0);
    for iteration in 0..vertices {
        let mut changed = None;
        for &Edge { from, to, weight } in edges {
            let (from, to) = if reverse { (to, from) } else { (from, to) };
            if let Some(candidate) = distance[from].map(|d| d + weight)
                && distance[to].is_none_or(|old| candidate < old)
            {
                distance[to] = Some(candidate);
                previous[to] = from;
                changed = Some(to);
            }
        }
        let Some(mut vertex) = changed else {
            return Ok(distance
                .into_iter()
                .map(|d| d.expect("horizon connects every endpoint"))
                .collect());
        };
        if iteration + 1 == vertices {
            for _ in 0..vertices {
                vertex = previous[vertex];
            }
            let mut involved = Vec::new();
            let first = vertex;
            loop {
                if let Some(task) = tasks.get(vertex / 2) {
                    involved.push(task.id);
                }
                vertex = previous[vertex];
                if vertex == first {
                    break;
                }
            }
            involved.sort_unstable();
            involved.dedup();
            return Err(conflict("negative cycle in temporal constraints", involved));
        }
    }
    unreachable!()
}

#[derive(Clone, Copy)]
struct Job {
    index: usize,
    release: i128,
    deadline: i128,
    duration: i128,
}

/// In each deadline prefix Ω, compute the completion envelope of Ω and Ω ∪ {i}.
/// If Ω ∪ {i} cannot complete by Ω's deadline, i must finish after every job in Ω.
/// A release-ordered prefix scan and precomputed suffix envelopes make each
/// insertion test constant time, for O(n²) per pass in either time direction.
fn unary_pass(
    tasks: &[Task],
    bounds: &[TimeBounds],
    deferrable: &[bool],
    reverse: bool,
    tightened: &mut [(i128, i128)],
) -> Result<(), Conflict> {
    let mut jobs: Vec<_> = tasks
        .iter()
        .zip(bounds)
        .enumerate()
        .filter_map(|(index, (task, b))| {
            let duration = i128::from(task.remaining_bounds().0);
            if deferrable[index] || task.split != SplitPolicy::NonPreemptible || duration == 0 {
                return None;
            }
            let (release, deadline) = if reverse {
                (-i128::from(b.lf), -i128::from(b.es))
            } else {
                (i128::from(b.es), i128::from(b.lf))
            };
            Some(Job {
                index,
                release,
                deadline,
                duration,
            })
        })
        .collect();
    jobs.sort_unstable_by_key(|job| (job.release, job.index));
    let mut deadlines: Vec<_> = jobs.iter().map(|job| job.deadline).collect();
    deadlines.sort_unstable();
    deadlines.dedup();
    let mut suffix_work = vec![0; jobs.len() + 1];
    let mut suffix_completion = vec![None; jobs.len() + 1];
    for deadline in deadlines {
        for (i, job) in jobs.iter().enumerate().rev() {
            suffix_work[i] = suffix_work[i + 1];
            suffix_completion[i] = suffix_completion[i + 1];
            if job.deadline <= deadline {
                suffix_work[i] += job.duration;
                let completion = job.release + suffix_work[i];
                suffix_completion[i] =
                    Some(completion.max(suffix_completion[i].unwrap_or(completion)));
            }
        }
        let completion = suffix_completion[0].expect("a deadline prefix is nonempty");
        if completion > deadline {
            let involved = jobs
                .iter()
                .filter(|j| j.deadline <= deadline)
                .map(|j| tasks[j.index].id)
                .collect();
            return Err(conflict("unary resource overload", involved));
        }

        let mut prefix_completion = None;
        for (i, job) in jobs.iter().enumerate() {
            let inserted = job.release.max(prefix_completion.unwrap_or(job.release)) + job.duration;
            if job.deadline <= deadline {
                prefix_completion = Some(inserted);
            } else {
                let with_job = inserted + suffix_work[i + 1];
                if with_job.max(suffix_completion[i + 1].unwrap_or(with_job)) > deadline {
                    let (release, finish) = &mut tightened[job.index];
                    if reverse {
                        *finish = (*finish).min(-completion);
                    } else {
                        *release = (*release).max(completion);
                    }
                }
            }
        }
    }
    Ok(())
}

fn dependency_order(
    outgoing: &[Vec<(usize, &Dependency)>],
    mut indegree: Vec<usize>,
) -> Vec<usize> {
    let mut ready: VecDeque<_> = (0..indegree.len()).filter(|&i| indegree[i] == 0).collect();
    let mut order = Vec::with_capacity(indegree.len());
    while let Some(i) = ready.pop_front() {
        order.push(i);
        for &(j, _) in &outgoing[i] {
            indegree[j] -= 1;
            if indegree[j] == 0 {
                ready.push_back(j);
            }
        }
    }
    order.extend((0..indegree.len()).filter(|&i| indegree[i] != 0));
    order
}

fn critical_path(
    tasks: &[Task],
    bounds: &[TimeBounds],
    outgoing: &[Vec<(usize, &Dependency)>],
    order: &[usize],
) -> Vec<TaskId> {
    let slack = |i: usize| i128::from(bounds[i].ls) - i128::from(bounds[i].es);
    let Some(minimum) = (0..tasks.len()).map(slack).min() else {
        return Vec::new();
    };
    let mut position = vec![0; tasks.len()];
    for (rank, &i) in order.iter().enumerate() {
        position[i] = rank;
    }
    let earliest = |endpoint: usize| {
        let b = bounds[endpoint / 2];
        i128::from(if endpoint & 1 == 0 { b.es } else { b.ef })
    };
    let mut length = vec![1; tasks.len()];
    let mut predecessor = vec![None; tasks.len()];
    let mut best = None;
    for &i in order {
        if slack(i) != minimum {
            continue;
        }
        if best.is_none_or(|j| length[i] > length[j]) {
            best = Some(i);
        }
        for &(j, dep) in &outgoing[i] {
            if position[i] >= position[j] || slack(j) != minimum {
                continue;
            }
            let (u, v) = endpoints(dep, i, j);
            if earliest(v) - earliest(u) == i128::from(dep.min_lag) && length[i] + 1 > length[j] {
                length[j] = length[i] + 1;
                predecessor[j] = Some(i);
            }
        }
    }
    let mut path = Vec::new();
    while let Some(i) = best {
        path.push(tasks[i].id);
        best = predecessor[i];
    }
    path.reverse();
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Calendar, ContextTag, Deadline, DurationDist, TimeWindow};

    fn task(id: usize, release: Minute, duration: Minute) -> Task {
        Task {
            id: TaskId(id),
            name: format!("Task {id}"),
            project: None,
            context: ContextTag(0),
            duration: DurationDist::Deterministic(duration),
            duration_bounds: None,
            progress_done: 0,
            priority: 1.0,
            release,
            deadline: None,
            split: SplitPolicy::NonPreemptible,
            cognitive_load: 0.5,
            fixed_start: None,
            study_plan: None,
            locked: false,
            kind: Default::default(),
            protection: Default::default(),
        }
    }

    fn dep(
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

    fn problem(horizon_end: Minute, tasks: Vec<Task>, dependencies: Vec<Dependency>) -> Problem {
        Problem {
            horizon_start: 0,
            horizon_end,
            tasks,
            dependencies,
            calendar: Calendar::new(
                vec![TimeWindow {
                    start: 0,
                    end: horizon_end,
                }],
                vec![],
            ),
            study_plans: vec![],
            execution_profile: Default::default(),
            holistic: None,
            initial_physiology: None,
            reserved_effort: Default::default(),
        }
    }

    fn deadline(time: Minute, kind: DeadlineKind) -> Option<Deadline> {
        Some(Deadline {
            time,
            kind,
            tardiness_weight: 1.0,
        })
    }

    #[test]
    fn generalized_exact_lags_and_critical_chain_with_sparse_ids() {
        let mut a = task(83, 0, 10);
        a.fixed_start = Some(10);
        let p = problem(
            100,
            vec![task(5, 0, 7), a, task(92, 0, 4), task(61, 0, 12)],
            vec![
                dep(83, 61, DepKind::StartToStart, 10, Some(10)),
                dep(61, 5, DepKind::FinishToFinish, 7, Some(7)),
                dep(5, 92, DepKind::FinishToStart, 0, Some(0)),
            ],
        );
        let result = propagate(&p).unwrap();
        let chain = [TaskId(83), TaskId(61), TaskId(5), TaskId(92)];
        assert_eq!(result.topo_order, chain);
        assert_eq!(result.critical_path, chain);
        for (b, (start, finish)) in
            result
                .bounds
                .iter()
                .zip([(32, 39), (10, 20), (39, 43), (20, 32)])
        {
            assert_eq!(
                *b,
                TimeBounds {
                    es: start,
                    ls: start,
                    ef: finish,
                    lf: finish
                }
            );
            assert_eq!(b.slack(), 0);
        }
    }

    #[test]
    fn lag_bounds_propagate_backwards_while_ignoring_soft_deadlines() {
        let mut a = task(12, 0, 5);
        a.deadline = deadline(1, DeadlineKind::Soft);
        let mut b = task(31, 30, 5);
        b.deadline = deadline(45, DeadlineKind::Hard);
        let p = problem(
            100,
            vec![a, b],
            vec![dep(12, 31, DepKind::FinishToStart, 2, Some(6))],
        );
        let result = propagate(&p).unwrap();
        assert_eq!(
            result.bounds,
            [
                TimeBounds {
                    es: 19,
                    ls: 33,
                    ef: 24,
                    lf: 38
                },
                TimeBounds {
                    es: 30,
                    ls: 40,
                    ef: 35,
                    lf: 45
                },
            ]
        );
    }

    #[test]
    fn projection_repropagates_calendar_jumps_through_dependencies() {
        let mut p = problem(
            45,
            vec![task(1, 4, 9), task(2, 0, 12)],
            vec![dep(1, 2, DepKind::FinishToStart, 1, None)],
        );
        p.calendar = Calendar::new(
            vec![
                TimeWindow { start: 0, end: 8 },
                TimeWindow { start: 10, end: 30 },
                TimeWindow { start: 32, end: 45 },
            ],
            vec![],
        );
        let result = propagate(&p).unwrap();
        assert_eq!(
            result.bounds,
            [
                TimeBounds {
                    es: 10,
                    ls: 21,
                    ef: 19,
                    lf: 30
                },
                TimeBounds {
                    es: 32,
                    ls: 33,
                    ef: 44,
                    lf: 45
                },
            ]
        );
        p.tasks[0].fixed_start = Some(4);
        assert_eq!(propagate(&p).unwrap_err().involved_tasks, [TaskId(1)]);
    }

    #[test]
    fn preemptible_elapsed_span_can_exceed_remaining_work() {
        let mut preemptible = task(3, 0, 6);
        preemptible.fixed_start = Some(0);
        preemptible.split = SplitPolicy::Preemptible {
            min_chunk: 2,
            max_chunk: 4,
            split_penalty: 0.0,
        };
        let mut milestone = task(4, 0, 0);
        milestone.fixed_start = Some(10);
        let p = problem(
            10,
            vec![preemptible, milestone],
            vec![dep(3, 4, DepKind::FinishToFinish, 0, Some(0))],
        );
        assert_eq!(
            propagate(&p).unwrap().bounds[0],
            TimeBounds {
                es: 0,
                ls: 0,
                ef: 10,
                lf: 10
            }
        );
    }

    #[test]
    fn negative_cycle_reports_only_the_cycle_tasks() {
        let p = problem(
            100,
            vec![task(7, 0, 1), task(2, 0, 1), task(11, 0, 1), task(17, 0, 1)],
            vec![
                dep(7, 2, DepKind::StartToStart, 1, None),
                dep(2, 11, DepKind::StartToStart, 1, None),
                dep(11, 7, DepKind::StartToStart, 1, None),
                dep(11, 17, DepKind::StartToStart, 1, None),
            ],
        );
        let error = propagate(&p).unwrap_err();
        assert!(error.message.contains("negative cycle"));
        assert_eq!(error.involved_tasks, [TaskId(2), TaskId(7), TaskId(11)]);
    }

    #[test]
    fn feasible_zero_lag_cycle_is_not_rejected_and_empty_problem_succeeds() {
        let result = propagate(&problem(0, vec![], vec![])).unwrap();
        assert!(
            result.bounds.is_empty()
                && result.topo_order.is_empty()
                && result.critical_path.is_empty()
        );
        let p = problem(
            10,
            vec![task(4, 0, 0), task(5, 0, 0)],
            vec![
                dep(4, 5, DepKind::StartToStart, 0, Some(0)),
                dep(5, 4, DepKind::StartToStart, 0, None),
            ],
        );
        assert_eq!(propagate(&p).unwrap().topo_order, [TaskId(4), TaskId(5)]);
    }

    #[test]
    fn malformed_ids_and_reversed_horizon_return_conflicts() {
        let mut p = problem(10, vec![task(1, 0, 1), task(1, 0, 1)], vec![]);
        assert_eq!(propagate(&p).unwrap_err().message, "duplicate task ID");
        p.tasks.pop();
        p.dependencies
            .push(dep(1, 2, DepKind::FinishToStart, 0, None));
        assert_eq!(
            propagate(&p).unwrap_err().message,
            "dependency refers to an unknown task ID"
        );
        p.horizon_end = -1;
        assert_eq!(
            propagate(&p).unwrap_err().message,
            "reversed planning horizon"
        );
    }

    #[test]
    fn time_arithmetic_handles_minute_minimum() {
        let start = Minute::MIN;
        let mut p = problem(0, vec![task(7, start, 1)], vec![]);
        p.horizon_start = start;
        p.horizon_end = start + 1;
        p.calendar = Calendar::new(
            vec![TimeWindow {
                start,
                end: start + 1,
            }],
            vec![],
        );
        assert_eq!(
            propagate(&p).unwrap().bounds[0],
            TimeBounds {
                es: start,
                ls: start,
                ef: start + 1,
                lf: start + 1
            }
        );
    }

    #[test]
    fn edge_finding_tightens_bottlenecks_in_both_directions() {
        let mut a = task(1, 0, 3);
        let mut b = task(2, 0, 3);
        a.deadline = deadline(6, DeadlineKind::Hard);
        b.deadline = deadline(6, DeadlineKind::Hard);
        let mut p = problem(10, vec![a, b, task(3, 0, 4)], vec![]);
        assert_eq!(
            propagate(&p).unwrap().bounds[2],
            TimeBounds {
                es: 6,
                ls: 6,
                ef: 10,
                lf: 10
            }
        );
        for task in &mut p.tasks[..2] {
            task.release = 4;
            task.deadline = None;
        }
        assert_eq!(
            propagate(&p).unwrap().bounds[2],
            TimeBounds {
                es: 0,
                ls: 0,
                ef: 4,
                lf: 4
            }
        );
    }

    #[test]
    fn fixed_booking_participates_in_resource_propagation() {
        let mut fixed = task(2, 0, 4);
        fixed.fixed_start = Some(0);
        let p = problem(10, vec![task(7, 0, 5), fixed], vec![]);
        assert_eq!(
            propagate(&p).unwrap().bounds[0],
            TimeBounds {
                es: 4,
                ls: 5,
                ef: 9,
                lf: 10
            }
        );
    }

    #[test]
    fn detects_collective_hard_deadline_overload() {
        let mut a = task(1, 0, 5);
        let mut b = task(2, 0, 5);
        a.deadline = deadline(9, DeadlineKind::Hard);
        b.deadline = deadline(9, DeadlineKind::Hard);
        let p = problem(100, vec![a, b], vec![]);
        let error = propagate(&p).unwrap_err();
        assert_eq!(error.message, "unary resource overload");
        assert_eq!(error.involved_tasks, [TaskId(1), TaskId(2)]);
    }

    #[test]
    fn propagation_preserves_all_feasible_small_schedules() {
        let specs = [
            (0, 3, 2),
            (0, 6, 1),
            (0, 6, 3),
            (1, 5, 2),
            (2, 6, 3),
            (3, 6, 2),
        ];
        let windows = [
            TimeWindow { start: 0, end: 2 },
            TimeWindow { start: 3, end: 6 },
        ];
        for selection in 0..specs.len().pow(3) {
            let mut tasks = Vec::new();
            let mut allowed = Vec::new();
            let mut choice = selection;
            for i in 0..3 {
                let (release, due, duration) = specs[choice % specs.len()];
                choice /= specs.len();
                let mut task = task(i, release, duration);
                task.deadline = deadline(due, DeadlineKind::Hard);
                tasks.push(task);
                allowed.push(
                    (release..=due - duration)
                        .filter_map(|s| {
                            let f = s + duration;
                            windows
                                .iter()
                                .any(|w| w.start <= s && f <= w.end)
                                .then_some((s, f))
                        })
                        .collect::<Vec<_>>(),
                );
            }
            let mut p = problem(6, tasks, vec![]);
            p.calendar = Calendar::new(windows.to_vec(), vec![]);
            let result = propagate(&p);
            let disjoint = |(a, b), (c, d)| b <= c || d <= a;
            for &a in &allowed[0] {
                for &b in &allowed[1] {
                    for &c in &allowed[2] {
                        if disjoint(a, b) && disjoint(a, c) && disjoint(b, c) {
                            let result = result.as_ref().unwrap();
                            for ((start, end), bound) in [a, b, c].into_iter().zip(&result.bounds) {
                                assert!(bound.es <= start && start <= bound.ls);
                                assert!(bound.ef <= end && end <= bound.lf);
                            }
                        }
                    }
                }
            }
        }
    }
}
