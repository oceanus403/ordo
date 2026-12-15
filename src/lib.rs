//! Ordo plans work around a single person's calendar and adapts the plan as execution unfolds.
//!
//! Start with a [`Problem`] containing your tasks, availability, and constraints.
//! This example uses a small, bundled fixture:
//!
//! ```
//! use ordo::{EngineConfig, OrdoEngine, scenarios::tight_zero_slack_bottleneck};
//!
//! # fn main() -> Result<(), ordo::Conflict> {
//! let problem = tight_zero_slack_bottleneck();
//! let mut engine = OrdoEngine::new(problem, EngineConfig::default());
//! let plan = engine.plan()?;
//! assert!(plan.objective.is_feasible());
//! assert_eq!(plan.schedule.tasks.len(), engine.problem().tasks.len());
//! # Ok(())
//! # }
//! ```
//!
//! See [`OrdoEngine`] for an example of recording actual work and replanning after a disruption.

pub mod baselines;
pub mod engine;
pub mod milp;
pub mod model;
pub mod objective;
pub mod physiology;
pub mod propagate;
pub mod reschedule;
pub mod scenarios;
pub mod solver;
pub mod uncertainty;
mod workload;

pub use engine::{EngineConfig, ExecutedInterval, OrdoEngine};
pub use model::{
    Calendar, Dependency, HardHumanConstraints, HolisticProfile, Problem, Schedule, Task, TaskId,
};
pub use propagate::Conflict;
pub use reschedule::{RescheduleResult, ScheduleEvent};
pub use solver::SolveResult;
