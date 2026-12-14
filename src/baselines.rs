//! Permutation-based scheduling baselines using Ordo's calendar-aware decoder.

use crate::model::{Problem, Schedule};
use crate::objective::{ObjectiveVector, ObjectiveWeights};
use crate::propagate::{Conflict, propagate};
use crate::solver::{Budget, PermutationDecoder, conflict};
use rand::{Rng, SeedableRng, rngs::SmallRng, seq::SliceRandom};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::time::Instant;

#[derive(Clone, Debug)]
pub struct MetaheuristicConfig {
    /// Tabu steps, annealing moves, or genetic generations, respectively.
    pub iterations: usize,
    pub time_budget_ms: Option<u64>,
    pub seed: u64,
    pub weights: ObjectiveWeights,
    pub baseline: Option<Schedule>,
}

impl Default for MetaheuristicConfig {
    fn default() -> Self {
        Self {
            iterations: 100,
            time_budget_ms: None,
            seed: 0,
            weights: ObjectiveWeights::default(),
            baseline: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BaselineResult {
    pub schedule: Schedule,
    pub objective: ObjectiveVector,
    pub elapsed_ms: u128,
    /// Number of calls to the full Ordo objective evaluator.
    pub evaluations: usize,
}

#[derive(Clone)]
struct Individual {
    order: Vec<usize>,
    schedule: Schedule,
    objective: ObjectiveVector,
    score: f64,
}

struct Search<'a> {
    decoder: PermutationDecoder<'a>,
    config: &'a MetaheuristicConfig,
    budget: &'a Budget,
    start: Instant,
}

impl Search<'_> {
    fn evaluate(&self, order: Vec<usize>) -> Individual {
        let (schedule, objective) = self.decoder.decode(&order);
        Individual {
            order,
            schedule,
            objective,
            score: objective.scalarize(&self.config.weights),
        }
    }
}

fn solve_using(
    problem: &Problem,
    config: &MetaheuristicConfig,
    optimize: fn(&Search<'_>, Individual) -> (Individual, usize),
) -> Result<BaselineResult, Conflict> {
    let start = Instant::now();
    let budget = Budget::new(config.time_budget_ms);
    let propagation = propagate(problem)?;
    let search = Search {
        decoder: PermutationDecoder::new(
            problem,
            &propagation,
            config.baseline.as_ref(),
            &config.weights,
            &budget,
        )?,
        config,
        budget: &budget,
        start,
    };
    let initial = search.evaluate(search.decoder.seed_order());
    let (best, evaluations) =
        if initial.order.len() < 2 || config.iterations == 0 || budget.expired() {
            (initial, 1)
        } else {
            optimize(&search, initial)
        };
    if !best.objective.is_feasible() {
        return Err(conflict(
            "metaheuristic found no feasible complete schedule",
            problem.tasks.iter().map(|t| t.id).collect(),
        ));
    }
    Ok(BaselineResult {
        schedule: best.schedule,
        objective: best.objective,
        elapsed_ms: start.elapsed().as_millis(),
        evaluations,
    })
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Move {
    Swap(usize, usize),
    Relocate(usize, usize),
    Shift(usize, usize, usize),
}

impl Move {
    fn sample(n: usize, rng: &mut SmallRng, block_moves: bool) -> Self {
        let i = rng.random_range(0..n);
        let j = rng.random_range(0..n - 1);
        let j = j + usize::from(j >= i);
        match rng.random_range(0..if block_moves && n >= 3 { 3 } else { 2 }) {
            0 => Self::Swap(i.min(j), i.max(j)),
            1 => Self::Relocate(i, j),
            _ => {
                let lo = i.min(j);
                let hi = i.max(j) + 1;
                Self::Shift(lo, rng.random_range(lo + 1..hi), hi)
            }
        }
    }

    fn apply(self, order: &mut [usize]) {
        match self {
            Self::Swap(i, j) => order.swap(i, j),
            Self::Relocate(i, j) if i < j => order[i..=j].rotate_left(1),
            Self::Relocate(i, j) => order[j..=i].rotate_right(1),
            Self::Shift(lo, mid, hi) => order[lo..hi].rotate_left(mid - lo),
        }
    }

    fn tabu_items(self, order: &[usize]) -> [Option<usize>; 2] {
        match self {
            Self::Swap(i, j) => [Some(order[i]), Some(order[j])],
            Self::Relocate(i, _) => [Some(order[i]), None],
            Self::Shift(..) => [None, None],
        }
    }
}

pub fn solve_tabu_search(
    problem: &Problem,
    config: &MetaheuristicConfig,
) -> Result<BaselineResult, Conflict> {
    solve_using(problem, config, tabu_search)
}

fn tabu_search(search: &Search<'_>, mut current: Individual) -> (Individual, usize) {
    let n = current.order.len();
    let tenure = n.isqrt().max(5);
    let mut rng = SmallRng::seed_from_u64(search.config.seed);
    let mut best = current.clone();
    let mut evaluations = 1;
    let mut tabu = HashMap::new();
    for step in 0..search.config.iterations {
        if search.budget.expired() {
            break;
        }
        let mut next: Option<(Individual, Move)> = None;
        let mut seen = HashSet::new();
        for _ in 0..n.saturating_mul(3).min(32) {
            if search.budget.expired() {
                break;
            }
            let mv = Move::sample(n, &mut rng, false);
            if !seen.insert(mv) {
                continue;
            }
            let mut order = current.order.clone();
            mv.apply(&mut order);
            let candidate = search.evaluate(order);
            evaluations += 1;
            let forbidden = mv
                .tabu_items(&current.order)
                .into_iter()
                .flatten()
                .any(|i| tabu.get(&i).is_some_and(|&until| until > step));
            if forbidden && candidate.score >= best.score {
                continue;
            }
            if next
                .as_ref()
                .is_none_or(|(incumbent, _)| candidate.score < incumbent.score)
            {
                next = Some((candidate, mv));
            }
        }
        if let Some((candidate, mv)) = next {
            for i in mv.tabu_items(&current.order).into_iter().flatten() {
                tabu.insert(i, step.saturating_add(tenure).saturating_add(1));
            }
            current = candidate;
            if current.score < best.score {
                best = current.clone();
            }
        }
    }
    (best, evaluations)
}

pub fn solve_simulated_annealing(
    problem: &Problem,
    config: &MetaheuristicConfig,
) -> Result<BaselineResult, Conflict> {
    solve_using(problem, config, anneal)
}

fn anneal(search: &Search<'_>, mut current: Individual) -> (Individual, usize) {
    const START: f64 = 0.05;
    const END: f64 = 1e-5;
    let mut rng = SmallRng::seed_from_u64(search.config.seed);
    let mut best = current.clone();
    let mut evaluations = 1;
    for step in 0..search.config.iterations {
        if search.budget.expired() {
            break;
        }
        let iteration_progress =
            step as f64 / search.config.iterations.saturating_sub(1).max(1) as f64;
        let time_progress = search.config.time_budget_ms.map_or(0.0, |ms| {
            search.start.elapsed().as_secs_f64() * 1_000.0 / ms as f64
        });
        let temperature =
            START * (END / START).powf(iteration_progress.max(time_progress).min(1.0));
        let mut order = current.order.clone();
        Move::sample(order.len(), &mut rng, true).apply(&mut order);
        let candidate = search.evaluate(order);
        evaluations += 1;
        let delta = candidate.score - current.score;
        if delta <= 0.0 || rng.random::<f64>() < (-delta / temperature).exp() {
            current = candidate;
            if current.score < best.score {
                best = current.clone();
            }
        }
    }
    (best, evaluations)
}

pub fn solve_genetic_algorithm(
    problem: &Problem,
    config: &MetaheuristicConfig,
) -> Result<BaselineResult, Conflict> {
    solve_using(problem, config, evolve)
}

fn tournament(population: &[Individual], rng: &mut SmallRng) -> usize {
    (0..3)
        .map(|_| rng.random_range(0..population.len()))
        .min_by(|&a, &b| population[a].score.total_cmp(&population[b].score))
        .expect("three tournament draws")
}

fn order_crossover(a: &[usize], b: &[usize], lo: usize, hi: usize) -> Vec<usize> {
    let mut child = vec![0; a.len()];
    child[lo..hi].copy_from_slice(&a[lo..hi]);
    let selected: HashSet<_> = a[lo..hi].iter().copied().collect();
    let from = b[hi..]
        .iter()
        .chain(&b[..hi])
        .filter(|id| !selected.contains(id));
    for (to, &id) in (hi..a.len()).chain(0..lo).zip(from) {
        child[to] = id;
    }
    child
}

fn evaluate_batch(search: &Search<'_>, orders: Vec<Vec<usize>>) -> Vec<Individual> {
    orders
        .into_par_iter()
        .map(|order| (!search.budget.expired()).then(|| search.evaluate(order)))
        .collect::<Vec<_>>()
        .into_iter()
        .flatten()
        .collect()
}

fn evolve(search: &Search<'_>, initial: Individual) -> (Individual, usize) {
    const POPULATION: usize = 24;
    const ELITES: usize = 2;
    let mut rng = SmallRng::seed_from_u64(search.config.seed);
    let n = initial.order.len();
    let population_seeds = (1..POPULATION)
        .map(|_| {
            let mut order = initial.order.clone();
            order.shuffle(&mut rng);
            order
        })
        .collect();
    let mut population = vec![initial];
    population.extend(evaluate_batch(search, population_seeds));
    let mut evaluations = population.len();
    let by_fitness = |a: &Individual, b: &Individual| a.score.total_cmp(&b.score);
    population.sort_by(by_fitness);
    for _ in 0..search.config.iterations {
        if search.budget.expired() {
            break;
        }
        let children = (ELITES..POPULATION)
            .map(|_| {
                let a = tournament(&population, &mut rng);
                let b = tournament(&population, &mut rng);
                let lo = rng.random_range(0..n);
                let hi = rng.random_range(lo + 1..=n);
                let mut child = order_crossover(&population[a].order, &population[b].order, lo, hi);
                if rng.random_bool(0.4) {
                    Move::sample(n, &mut rng, false).apply(&mut child);
                }
                child
            })
            .collect();
        let children = evaluate_batch(search, children);
        evaluations += children.len();
        population.truncate(ELITES);
        population.extend(children);
        population.sort_by(by_fitness);
    }
    (population.swap_remove(0), evaluations)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenarios::{infeasible_cycle_and_overload, multi_project_workweek};

    #[test]
    fn order_crossover_preserves_segment_and_circular_parent_order() {
        assert_eq!(
            order_crossover(&[10, 20, 30, 40, 50, 60], &[30, 10, 40, 60, 20, 50], 1, 4),
            [60, 20, 30, 40, 50, 10],
        );
    }

    #[test]
    fn handles_empty_problems_and_propagates_conflicts() {
        let mut empty = multi_project_workweek();
        empty.tasks.clear();
        empty.dependencies.clear();
        let (cycle, overload) = infeasible_cycle_and_overload();
        let config = MetaheuristicConfig::default();
        for solve in [
            solve_tabu_search,
            solve_simulated_annealing,
            solve_genetic_algorithm,
        ] {
            let result = solve(&empty, &config).unwrap();
            assert_eq!(result.schedule, Schedule::default());
            assert!(result.objective.is_feasible());
            assert_eq!(result.evaluations, 1);
            for problem in [&cycle, &overload] {
                assert_eq!(
                    solve(problem, &config).unwrap_err(),
                    propagate(problem).unwrap_err()
                );
            }
        }
    }
}
