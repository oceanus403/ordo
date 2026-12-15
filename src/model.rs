use std::collections::BinaryHeap;

pub type Minute = i64;
const DAY: Minute = 24 * 60;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TaskId(pub usize);

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ProjectId(pub usize);

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ContextTag(pub usize);

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct StudyPlanId(pub usize);

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum DurationDist {
    Deterministic(Minute),
    Pert {
        optimistic: Minute,
        likely: Minute,
        pessimistic: Minute,
    },
}

impl DurationDist {
    fn weighted_sum(self) -> i128 {
        match self {
            Self::Deterministic(minutes) => 6 * i128::from(minutes),
            Self::Pert {
                optimistic,
                likely,
                pessimistic,
            } => i128::from(optimistic) + 4 * i128::from(likely) + i128::from(pessimistic),
        }
    }

    pub fn mean(self) -> f64 {
        self.weighted_sum() as f64 / 6.0
    }

    pub fn variance(self) -> f64 {
        match self {
            Self::Deterministic(_) => 0.0,
            Self::Pert {
                optimistic,
                pessimistic,
                ..
            } => (((i128::from(pessimistic) - i128::from(optimistic)) as f64) / 6.0).powi(2),
        }
    }

    pub fn std_dev(self) -> f64 {
        self.variance().sqrt()
    }

    /// Round the expected duration to the nearest minute, with ties away from zero.
    pub fn expected_minutes(self) -> Minute {
        let sum = self.weighted_sum();
        ((sum + 3 * sum.signum()) / 6) as Minute
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum DeadlineKind {
    Hard,
    Soft,
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Deadline {
    pub time: Minute,
    pub kind: DeadlineKind,
    pub tardiness_weight: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum SplitPolicy {
    NonPreemptible,
    Preemptible {
        min_chunk: Minute,
        max_chunk: Minute,
        /// Additional soft cost each time the task is resumed after a gap.
        split_penalty: f64,
    },
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Task {
    pub id: TaskId,
    pub name: String,
    pub project: Option<ProjectId>,
    pub context: ContextTag,
    /// Baseline task effort or, for other activities, elapsed duration.
    /// Task effort assumes normal human performance, not a fatigue-free machine.
    pub duration: DurationDist,
    /// Optional bounds on total activity minutes, including progress already made.
    pub duration_bounds: Option<(Minute, Minute)>,
    pub progress_done: Minute,
    pub priority: f64,
    pub release: Minute,
    pub deadline: Option<Deadline>,
    pub split: SplitPolicy,
    pub cognitive_load: f64,
    pub fixed_start: Option<Minute>,
    pub study_plan: Option<StudyPlanId>,
    pub locked: bool,
    pub kind: ActivityKind,
    pub protection: ProtectionTier,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum ActivityKind {
    #[default]
    Task,
    Sleep,
    Meal,
    Recovery,
    Routine,
    Discretionary,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum ProtectionTier {
    Essential,
    Committed,
    #[default]
    Flexible,
    Discretionary,
}

impl Task {
    pub fn remaining_duration(&self) -> Minute {
        let expected = self.duration.expected_minutes();
        let total = match self.duration_bounds {
            Some((min, max)) if 0 <= min && min <= max => expected.clamp(min, max),
            _ => expected,
        };
        total.saturating_sub(self.progress_done.max(0)).max(0)
    }

    pub(crate) fn remaining_bounds(&self) -> (Minute, Minute) {
        match self.duration_bounds {
            Some((min, max)) if 0 <= min && min <= max => {
                let progress = self.progress_done.max(0);
                ((min - progress).max(0), (max - progress).max(0))
            }
            _ => (self.remaining_duration(), self.remaining_duration()),
        }
    }

    pub(crate) fn valid_duration_bounds(&self) -> bool {
        self.duration_bounds
            .is_none_or(|(min, max)| 0 <= min && min <= max)
    }

    pub(crate) fn duration_violation(&self, actual: i128) -> i128 {
        let (min, max) = self.remaining_bounds();
        (i128::from(min) - actual).max(0) + (actual - i128::from(max)).max(0)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum DepKind {
    FinishToStart,
    StartToStart,
    FinishToFinish,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Dependency {
    pub from: TaskId,
    pub to: TaskId,
    pub kind: DepKind,
    pub min_lag: Minute,
    pub max_lag: Option<Minute>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum RecurrenceRule {
    Daily,
    /// Bit zero is the weekday of day zero (Monday); bit six is Sunday.
    Weekly {
        days_mask: u8,
    },
    /// Repeat on days that are multiples of the interval from day zero.
    EveryNDays(u32),
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RecurringActivity {
    pub template: Task,
    pub rule: RecurrenceRule,
    /// Local minutes within a day; the occurrence may be scheduled anywhere in this window.
    pub window: TimeWindow,
}

impl RecurringActivity {
    pub fn materialize(
        &self,
        horizon_start: Minute,
        horizon_end: Minute,
        next_task_id: &mut usize,
    ) -> Vec<Task> {
        if horizon_start >= horizon_end
            || self.window.start < 0
            || self.window.end > DAY
            || self.window.start >= self.window.end
        {
            return Vec::new();
        }
        let first = horizon_start.div_euclid(DAY);
        let last = (horizon_end - 1).div_euclid(DAY);
        let (mut day, step) = match self.rule {
            RecurrenceRule::EveryNDays(0) => return Vec::new(),
            RecurrenceRule::Weekly { days_mask } if days_mask & 0x7f == 0 => return Vec::new(),
            RecurrenceRule::EveryNDays(n) => {
                let n = Minute::from(n);
                (first + (n - first.rem_euclid(n)) % n, n)
            }
            _ => (first, 1),
        };
        let mut tasks = Vec::new();
        while day <= last {
            if !matches!(self.rule, RecurrenceRule::Weekly { days_mask }
                if days_mask & (1 << day.rem_euclid(7)) == 0)
            {
                let base = i128::from(day) * i128::from(DAY);
                let start = (base + i128::from(self.window.start)).max(i128::from(horizon_start));
                let end = (base + i128::from(self.window.end)).min(i128::from(horizon_end));
                if start < end {
                    tasks.push(Task {
                        id: TaskId(*next_task_id),
                        progress_done: 0,
                        release: start as Minute,
                        deadline: Some(Deadline {
                            time: end as Minute,
                            kind: DeadlineKind::Hard,
                            tardiness_weight: 0.0,
                        }),
                        fixed_start: None,
                        locked: false,
                        ..self.template.clone()
                    });
                    *next_task_id += 1;
                }
            }
            day += step;
        }
        tasks
    }
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct StudyPlan {
    pub id: StudyPlanId,
    pub name: String,
    pub target_deadline: Minute,
    pub session_count: usize,
    pub session_duration: Minute,
    /// Preferred finish-to-start gaps, separate from the mandatory spacing bounds.
    pub ideal_spacing_minutes: Vec<Minute>,
    pub min_spacing: Minute,
    pub max_spacing: Minute,
}

impl StudyPlan {
    pub fn materialize(
        &self,
        release: Minute,
        next_task_id: &mut usize,
    ) -> (Vec<Task>, Vec<Dependency>) {
        let mut tasks: Vec<Task> = Vec::with_capacity(self.session_count);
        let mut dependencies = Vec::with_capacity(self.session_count.saturating_sub(1));
        for session in 0..self.session_count {
            let id = TaskId(*next_task_id);
            *next_task_id += 1;
            if let Some(previous) = tasks.last() {
                dependencies.push(Dependency {
                    from: previous.id,
                    to: id,
                    kind: DepKind::FinishToStart,
                    min_lag: self.min_spacing,
                    max_lag: Some(self.max_spacing),
                });
            }
            tasks.push(Task {
                id,
                name: format!("{} ({}/{})", self.name, session + 1, self.session_count),
                project: None,
                context: ContextTag(0),
                duration: DurationDist::Deterministic(self.session_duration),
                duration_bounds: None,
                progress_done: 0,
                priority: 1.0,
                release,
                deadline: Some(Deadline {
                    time: self.target_deadline,
                    kind: DeadlineKind::Hard,
                    tardiness_weight: 0.0,
                }),
                split: SplitPolicy::NonPreemptible,
                cognitive_load: 1.0,
                fixed_start: None,
                study_plan: Some(self.id),
                locked: false,
                kind: ActivityKind::Task,
                protection: ProtectionTier::Flexible,
            });
        }
        (tasks, dependencies)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TimeWindow {
    pub start: Minute,
    pub end: Minute,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EnergySlot {
    pub start: Minute,
    pub end: Minute,
    pub focus: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Calendar {
    available: Vec<TimeWindow>,
    energy: Vec<EnergySlot>,
}

impl Calendar {
    /// Normalize half-open windows; later energy entries override earlier ones.
    pub fn new(mut available: Vec<TimeWindow>, energy: Vec<EnergySlot>) -> Self {
        available.retain(|w| w.start < w.end);
        available.sort_unstable_by_key(|w| w.start);
        let mut merged: Vec<TimeWindow> = Vec::new();
        for window in available {
            if let Some(last) = merged.last_mut().filter(|last| window.start <= last.end) {
                last.end = last.end.max(window.end);
            } else {
                merged.push(window);
            }
        }
        Self {
            available: merged,
            energy: normalize_energy(energy),
        }
    }

    /// Repeat local work hours and energy slots over `days` starting at day zero.
    /// Work hours and energy slot boundaries are local minutes in `0..=1440`.
    pub fn from_daily_hours(
        days: usize,
        work_start_min: Minute,
        work_end_min: Minute,
        blocked: &[TimeWindow],
        energy_profile: &[EnergySlot],
    ) -> Self {
        let mut available = Vec::new();
        let mut energy = Vec::new();
        for day in 0..days {
            let base = day as i128 * i128::from(DAY);
            if base >= i128::from(Minute::MAX) {
                break;
            }
            let at = |local: Minute| {
                (base + i128::from(local.clamp(0, DAY))).min(i128::from(Minute::MAX)) as Minute
            };
            available.push(TimeWindow {
                start: at(work_start_min),
                end: at(work_end_min),
            });
            energy.extend(energy_profile.iter().map(|slot| EnergySlot {
                start: at(slot.start),
                end: at(slot.end),
                focus: slot.focus,
            }));
        }
        let mut calendar = Self::new(available, energy);
        for &window in blocked {
            calendar.block_window(window);
        }
        calendar
    }

    pub fn full_24h_with_circadian(
        days: usize,
        profile: &HolisticProfile,
        blocked: &[TimeWindow],
    ) -> Self {
        let energy: Vec<_> = (0..DAY)
            .step_by(30)
            .map(|start| EnergySlot {
                start,
                end: start + 30,
                focus: profile.circadian_alertness(start + 15),
            })
            .collect();
        Self::from_daily_hours(days, 0, DAY, blocked, &energy)
    }

    pub fn availability(&self) -> &[TimeWindow] {
        &self.available
    }

    pub fn energy_slots(&self) -> &[EnergySlot] {
        &self.energy
    }

    pub fn is_available(&self, start: Minute, end: Minute) -> bool {
        if start >= end {
            return start == end;
        }
        let i = self.available.partition_point(|w| w.end <= start);
        self.available
            .get(i)
            .is_some_and(|w| w.start <= start && end <= w.end)
    }

    pub fn earliest_fit(&self, after: Minute, duration: Minute) -> Option<Minute> {
        match duration.cmp(&0) {
            std::cmp::Ordering::Less => return None,
            std::cmp::Ordering::Equal => return Some(after),
            std::cmp::Ordering::Greater => {}
        }
        let i = self.available.partition_point(|w| w.end <= after);
        self.available[i..].iter().find_map(|w| {
            let start = after.max(w.start);
            (start.checked_add(duration)? <= w.end).then_some(start)
        })
    }

    /// Return the latest start whose finish is at or before `before`.
    pub fn latest_fit(&self, before: Minute, duration: Minute) -> Option<Minute> {
        match duration.cmp(&0) {
            std::cmp::Ordering::Less => return None,
            std::cmp::Ordering::Equal => return Some(before),
            std::cmp::Ordering::Greater => {}
        }
        let i = self.available.partition_point(|w| w.start < before);
        self.available[..i].iter().rev().find_map(|w| {
            let start = before.min(w.end).checked_sub(duration)?;
            (start >= w.start).then_some(start)
        })
    }

    /// Minimize finish time; every chunk, including the last, obeys both size bounds.
    /// Adjacent chunks are permitted within a single availability window.
    pub fn earliest_preemptible_finish(
        &self,
        after: Minute,
        duration: Minute,
        min_chunk: Minute,
        max_chunk: Minute,
    ) -> Option<Vec<TimeWindow>> {
        if duration < 0 || min_chunk <= 0 || max_chunk < min_chunk {
            return None;
        }
        if duration == 0 {
            return Some(Vec::new());
        }
        // Use scaled units for equal-sized chunks so reachable totals form one interval.
        let unit = if min_chunk == max_chunk { min_chunk } else { 1 };
        if duration % unit != 0 {
            return None;
        }
        let (target, min, max) = (duration / unit, min_chunk / unit, max_chunk / unit);
        let i = self.available.partition_point(|w| w.end <= after);
        let mut reachable = vec![(0, 0)];
        let mut history: Vec<(Minute, TotalRanges, TotalRanges)> = Vec::new();
        for window in &self.available[i..] {
            let start = window.start.max(after);
            let capacity = (window.end.saturating_sub(start) / unit).min(target);
            if capacity < min {
                continue;
            }
            let choices = chunk_totals(min, max, capacity);
            if let Some(used) = contribution(&reachable, &choices[1..], target) {
                let mut chunks = Vec::new();
                let mut remaining = target - used;
                append_chunks_reverse(&mut chunks, start, used * unit, max_chunk);
                for (start, previous, choices) in history.into_iter().rev() {
                    let used = contribution(&previous, &choices, remaining)?;
                    remaining -= used;
                    append_chunks_reverse(&mut chunks, start, used * unit, max_chunk);
                }
                chunks.reverse();
                return Some(chunks);
            }
            let mut next = Vec::new();
            for &(lo, hi) in &reachable {
                for &(first, last) in &choices {
                    if first > target - lo {
                        break;
                    }
                    next.push((lo + first, hi.saturating_add(last).min(target)));
                }
            }
            next.sort_unstable();
            history.push((start, reachable, choices));
            reachable = merge_totals(next);
        }
        None
    }

    /// Time-weighted focus; unprofiled minutes have neutral focus (0.5).
    pub fn average_focus(&self, start: Minute, end: Minute) -> f64 {
        if start >= end {
            return 0.5;
        }
        let i = self.energy.partition_point(|slot| slot.end <= start);
        let total = (i128::from(end) - i128::from(start)) as f64;
        let mut weighted = total * 0.5;
        for slot in self.energy[i..].iter().take_while(|slot| slot.start < end) {
            let overlap = i128::from(slot.end.min(end)) - i128::from(slot.start.max(start));
            weighted += overlap as f64 * (slot.focus - 0.5);
        }
        (weighted / total).clamp(0.0, 1.0)
    }

    pub fn block_window(&mut self, window: TimeWindow) {
        if window.start >= window.end {
            return;
        }
        let first = self.available.partition_point(|w| w.end <= window.start);
        let last = self.available.partition_point(|w| w.start < window.end);
        if first == last {
            return;
        }
        let left = self.available[first];
        let right = self.available[last - 1];
        self.available.splice(
            first..last,
            [
                TimeWindow {
                    start: left.start,
                    end: window.start,
                },
                TimeWindow {
                    start: window.end,
                    end: right.end,
                },
            ]
            .into_iter()
            .filter(|w| w.start < w.end),
        );
    }
}

fn normalize_energy(mut slots: Vec<EnergySlot>) -> Vec<EnergySlot> {
    slots.retain(|s| s.start < s.end && s.focus.is_finite());
    let mut openings: Vec<_> = (0..slots.len()).collect();
    openings.sort_unstable_by_key(|&i| slots[i].start);
    let mut openings = openings.into_iter().peekable();
    let mut boundaries: Vec<_> = slots.iter().flat_map(|s| [s.start, s.end]).collect();
    boundaries.sort_unstable();
    boundaries.dedup();
    let mut active = BinaryHeap::new();
    let mut result: Vec<EnergySlot> = Vec::new();
    for pair in boundaries.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        while let Some(i) = openings.next_if(|&i| slots[i].start <= start) {
            active.push(i);
        }
        while active.peek().is_some_and(|&i| slots[i].end <= start) {
            active.pop();
        }
        if let Some(&i) = active.peek() {
            let focus = slots[i].focus.clamp(0.0, 1.0);
            if let Some(last) = result
                .last_mut()
                .filter(|last| last.end == start && last.focus == focus)
            {
                last.end = end;
            } else {
                result.push(EnergySlot { start, end, focus });
            }
        }
    }
    result
}

type TotalRanges = Vec<(Minute, Minute)>;

fn chunk_totals(min: Minute, max: Minute, capacity: Minute) -> TotalRanges {
    let mut choices = vec![(0, 0)];
    if min == max {
        debug_assert_eq!(min, 1);
        choices.push((1, capacity));
        return choices;
    }
    let count = capacity / min;
    for k in 1..=count {
        let low = k * min;
        let high = k.saturating_mul(max);
        // Once two consecutive chunk-count ranges touch, all later ranges touch.
        if high.saturating_sub(low) >= min - 1 {
            choices.push((low, count.saturating_mul(max).min(capacity)));
            break;
        }
        choices.push((low, high.min(capacity)));
    }
    choices
}

fn merge_totals(sorted: TotalRanges) -> TotalRanges {
    let mut merged: TotalRanges = Vec::new();
    for (lo, hi) in sorted {
        if let Some(last) = merged
            .last_mut()
            .filter(|last| lo <= last.1.saturating_add(1))
        {
            last.1 = last.1.max(hi);
        } else {
            merged.push((lo, hi));
        }
    }
    merged
}

fn contribution(
    previous: &[(Minute, Minute)],
    choices: &[(Minute, Minute)],
    target: Minute,
) -> Option<Minute> {
    for &(small, large) in choices {
        if small > target {
            break;
        }
        let i = previous.partition_point(|&(lo, _)| lo <= target - small);
        if i != 0 {
            let total = previous[i - 1].1.min(target - small);
            if total >= target - large {
                return Some(target - total);
            }
        }
    }
    None
}

fn append_chunks_reverse(
    chunks: &mut Vec<TimeWindow>,
    start: Minute,
    mut amount: Minute,
    max: Minute,
) {
    if amount == 0 {
        return;
    }
    let count = 1 + (amount - 1) / max;
    let (size, extra) = (amount / count, amount % count);
    for index in 0..count {
        let size = size + Minute::from(index < extra);
        let end = start + amount;
        chunks.push(TimeWindow {
            start: end - size,
            end,
        });
        amount -= size;
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ScheduledChunk {
    pub start: Minute,
    pub end: Minute,
}

#[derive(Clone, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ScheduledTask {
    pub task_id: TaskId,
    pub chunks: Vec<ScheduledChunk>,
}

impl ScheduledTask {
    pub fn start(&self) -> Option<Minute> {
        self.chunks.iter().map(|chunk| chunk.start).min()
    }

    pub fn end(&self) -> Option<Minute> {
        self.chunks.iter().map(|chunk| chunk.end).max()
    }

    pub fn total_duration(&self) -> Minute {
        self.chunks.iter().fold(0, |total, chunk| {
            total.saturating_add(chunk.end.saturating_sub(chunk.start).max(0))
        })
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Schedule {
    pub tasks: Vec<ScheduledTask>,
}

impl Schedule {
    pub fn get(&self, task_id: TaskId) -> Option<&ScheduledTask> {
        self.tasks.iter().find(|task| task.task_id == task_id)
    }
}

/// Optional hard constraints on movable work. Fixed and locked work is exempt
/// from the daily limit and cannot violate the continuous limit by itself.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HardHumanConstraints {
    pub max_continuous_work_min: Option<Minute>,
    pub min_recovery_break_min: Minute,
    pub max_daily_work_ratio: Option<f64>,
}

impl HardHumanConstraints {
    pub const fn sustainable() -> Self {
        Self {
            max_continuous_work_min: Some(120),
            min_recovery_break_min: 15,
            max_daily_work_ratio: Some(0.85),
        }
    }

    pub(crate) fn recovery_gap(self) -> Minute {
        self.min_recovery_break_min.max(1)
    }

    pub(crate) fn daily_ratio(self) -> Option<f64> {
        self.max_daily_work_ratio
            .filter(|ratio| ratio.is_finite())
            .map(|ratio| ratio.clamp(0.0, 1.0))
    }

    pub(crate) fn active(self) -> bool {
        self.max_continuous_work_min.is_some() || self.daily_ratio().is_some()
    }
}

/// Soft planning preferences and optional hard feasibility constraints.
///
/// Defaults are starting points, not universal timings. The model is motivated
/// by research on [short breaks](https://doi.org/10.1371/journal.pone.0272460)
/// and [attention residue](https://doi.org/10.1016/j.obhdp.2009.04.002).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HumanExecutionProfile {
    pub ideal_deep_session_min: Minute,
    pub max_unbroken_deep_min: Minute,
    /// Minimum effective deep-work session; lighter work scales toward 60% of this.
    pub min_effective_chunk_min: Minute,
    pub recovery_half_life_min: f64,
    pub switch_decay_min: f64,
    pub daily_load_target_ratio: f64,
    pub hard_constraints: HardHumanConstraints,
}

impl Default for HumanExecutionProfile {
    fn default() -> Self {
        Self {
            ideal_deep_session_min: 75,
            max_unbroken_deep_min: 105,
            min_effective_chunk_min: 25,
            recovery_half_life_min: 15.0,
            switch_decay_min: 30.0,
            daily_load_target_ratio: 0.75,
            hard_constraints: HardHumanConstraints::default(),
        }
    }
}

impl HumanExecutionProfile {
    pub(crate) fn ideal(self) -> f64 {
        self.ideal_deep_session_min.max(1) as f64
    }

    pub(crate) fn unbroken_limit(self) -> f64 {
        (self.max_unbroken_deep_min as f64).max(self.ideal())
    }

    pub(crate) fn effective_min(self, load: f64) -> f64 {
        (self.min_effective_chunk_min.max(1) as f64).min(self.ideal()) * (0.6 + 0.4 * load)
    }

    pub(crate) fn recovery(self) -> f64 {
        positive_or(
            self.recovery_half_life_min,
            Self::default().recovery_half_life_min,
        )
    }

    pub(crate) fn switch_decay(self) -> f64 {
        positive_or(self.switch_decay_min, Self::default().switch_decay_min)
    }

    pub(crate) fn load_target(self) -> f64 {
        if self.daily_load_target_ratio.is_finite() {
            self.daily_load_target_ratio.clamp(0.0, 1.0)
        } else {
            Self::default().daily_load_target_ratio
        }
    }
}

fn positive_or(value: f64, fallback: f64) -> f64 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        fallback
    }
}

/// Planning preferences, not a clinical sleep or nutrition model.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HolisticProfile {
    pub min_sleep_min: Minute,
    pub target_sleep_min: Minute,
    /// Local bedtime window, inclusive; a reversed pair wraps past midnight.
    pub bedtime_window: (Minute, Minute),
    pub chronotype_peak_min: Minute,
    pub pre_sleep_wind_down_min: Minute,
    pub max_meal_gap_min: Minute,
    pub min_daily_discretionary_min: Minute,
    pub sleep_debt_sensitivity: f64,
    pub circadian_rigidity: f64,
    pub meal_sensitivity: f64,
}

impl Default for HolisticProfile {
    fn default() -> Self {
        Self {
            min_sleep_min: 420,
            target_sleep_min: 480,
            bedtime_window: (22 * 60, 23 * 60 + 30),
            chronotype_peak_min: 630,
            pre_sleep_wind_down_min: 60,
            max_meal_gap_min: 360,
            min_daily_discretionary_min: 60,
            sleep_debt_sensitivity: 1.0,
            circadian_rigidity: 1.0,
            meal_sensitivity: 1.0,
        }
    }
}

impl HolisticProfile {
    pub fn early_bird() -> Self {
        Self {
            chronotype_peak_min: 9 * 60,
            bedtime_window: (21 * 60 + 30, 22 * 60 + 45),
            ..Self::default()
        }
    }

    pub fn night_owl() -> Self {
        Self {
            chronotype_peak_min: 14 * 60 + 30,
            bedtime_window: (0, 90),
            ..Self::default()
        }
    }

    /// Relative alertness, normalized to 1 near the preferred daytime peak.
    pub fn circadian_alertness(&self, minute_of_day: Minute) -> f64 {
        let delta = minute_of_day.rem_euclid(DAY) - self.chronotype_peak_min.rem_euclid(DAY);
        let phase = delta as f64 * std::f64::consts::TAU / DAY as f64;
        let dip_phase = phase - std::f64::consts::TAU * 240.0 / DAY as f64;
        let peak_shoulder = (std::f64::consts::TAU * 30.0 / DAY as f64).cos();
        let daily_loss = (peak_shoulder - phase.cos()).max(0.0) / (1.0 + peak_shoulder);
        let afternoon_dip = (12.0 * (dip_phase.cos() - 1.0)).exp();
        let dip_weight = daily_loss / (daily_loss + 0.02);
        (1.0 - 0.23 * daily_loss.powf(2.25) - 0.025 * dip_weight * afternoon_dip).max(0.77)
    }

    pub(crate) fn bedtime_distance(&self, minute: Minute) -> Minute {
        let (start, end) = self.bedtime_window;
        let start = start.rem_euclid(DAY);
        let end = (end.rem_euclid(DAY) - start).rem_euclid(DAY);
        let offset = (minute.rem_euclid(DAY) - start).rem_euclid(DAY);
        if offset <= end {
            0
        } else {
            (offset - end).min(DAY - offset)
        }
    }

    pub(crate) fn bedtime_midpoint(&self) -> Minute {
        let (start, end) = self.bedtime_window;
        let start = start.rem_euclid(DAY);
        let end = end.rem_euclid(DAY);
        (start + (end - start).rem_euclid(DAY) / 2).rem_euclid(DAY)
    }

    /// Materialize one night ending per calendar day, three meals, recovery,
    /// and leisure. The first night can only use time inside the horizon.
    pub fn materialize_daily_needs(&self, days: usize, next_task_id: &mut usize) -> Vec<Task> {
        let mut tasks = Vec::new();
        let target = self.target_sleep_min.max(self.min_sleep_min).max(1);
        let (bed, latest_bed) = self.bedtime_window;
        let bed = bed.rem_euclid(DAY);
        let bed = if bed >= DAY / 2 { bed - DAY } else { bed };
        let latest_bed = bed + (latest_bed.rem_euclid(DAY) - bed).rem_euclid(DAY);
        for day in 0..days {
            let Some(base) = Minute::try_from(day)
                .ok()
                .and_then(|d| d.checked_mul(DAY))
                .filter(|&base| base <= Minute::MAX - DAY)
            else {
                break;
            };
            let mut add = |name: &str, kind, protection, duration, from: Minute, to: Minute| {
                tasks.push(Task {
                    id: TaskId(*next_task_id),
                    name: name.into(),
                    project: None,
                    context: ContextTag(0),
                    duration: DurationDist::Deterministic(duration),
                    duration_bounds: None,
                    progress_done: 0,
                    priority: 1.0,
                    release: (base + from).max(0),
                    deadline: Some(Deadline {
                        time: base + to,
                        kind: DeadlineKind::Hard,
                        tardiness_weight: 0.0,
                    }),
                    split: SplitPolicy::NonPreemptible,
                    cognitive_load: 0.0,
                    fixed_start: None,
                    study_plan: None,
                    locked: false,
                    kind,
                    protection,
                });
                *next_task_id += 1;
            };
            use ActivityKind::{Discretionary, Meal, Recovery, Sleep};
            use ProtectionTier::{Essential, Flexible};
            let sleep_end = latest_bed
                .max(0)
                .saturating_add(target)
                .saturating_add(120)
                .min(DAY);
            add(
                "Sleep",
                Sleep,
                Essential,
                target,
                (bed - 120).max(1 - target),
                sleep_end,
            );
            for (name, from, to) in [
                ("Breakfast", 7 * 60, 10 * 60),
                ("Lunch", 11 * 60 + 30, 14 * 60),
                ("Dinner", 17 * 60, 20 * 60 + 30),
            ] {
                add(name, Meal, Essential, 30, from, to);
            }
            add("Recovery", Recovery, Flexible, 20, 9 * 60, 21 * 60);
            if self.min_daily_discretionary_min > 0 {
                add(
                    "Discretionary time",
                    Discretionary,
                    ProtectionTier::Discretionary,
                    self.min_daily_discretionary_min,
                    8 * 60,
                    DAY,
                );
            }
        }
        tasks
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub horizon_start: Minute,
    pub horizon_end: Minute,
    pub tasks: Vec<Task>,
    pub dependencies: Vec<Dependency>,
    pub calendar: Calendar,
    pub study_plans: Vec<StudyPlan>,
    pub execution_profile: HumanExecutionProfile,
    pub holistic: Option<HolisticProfile>,
    /// Observed physiological state at the start of the planning horizon.
    pub initial_physiology: Option<crate::physiology::PhysiologicalState>,
    /// Remaining baseline-effort minutes for tasks whose duration has already
    /// been converted into a wall-clock reservation for this planning horizon.
    pub reserved_effort: std::collections::BTreeMap<TaskId, Minute>,
}

impl Problem {
    pub(crate) fn deferrable(&self, task: &Task) -> bool {
        self.holistic.is_some()
            && task.protection >= ProtectionTier::Flexible
            && task.kind != ActivityKind::Sleep
            && !task.locked
            && task.fixed_start.is_none()
            && (!task
                .deadline
                .is_some_and(|due| due.kind == DeadlineKind::Hard)
                || matches!(
                    task.kind,
                    ActivityKind::Recovery | ActivityKind::Discretionary
                ))
            && !self
                .dependencies
                .iter()
                .any(|d| d.from == task.id || d.to == task.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holistic_daily_needs_and_calendar_include_overnight_availability() {
        let profile = HolisticProfile::default();
        let blocked = [TimeWindow {
            start: 1200,
            end: 1230,
        }];
        let calendar = Calendar::full_24h_with_circadian(2, &profile, &blocked);
        assert!(calendar.is_available(1380, 1920));
        assert!(!calendar.is_available(1200, 1230));
        assert!(profile.circadian_alertness(630) > profile.circadian_alertness(870));
        assert!(profile.circadian_alertness(870) > profile.circadian_alertness(1380));
        assert_eq!(
            profile.circadian_alertness(630 - DAY),
            profile.circadian_alertness(630)
        );
        let mut next = 10;
        assert!(profile.materialize_daily_needs(0, &mut next).is_empty());
        let needs = profile.materialize_daily_needs(2, &mut next);
        assert_eq!(next, 22);
        assert_eq!(
            needs
                .iter()
                .filter(
                    |t| t.kind == ActivityKind::Meal && t.protection == ProtectionTier::Essential
                )
                .count(),
            6
        );
        let night = needs
            .iter()
            .filter(|t| t.kind == ActivityKind::Sleep)
            .nth(1)
            .unwrap();
        assert!(night.release < DAY && night.deadline.unwrap().time > DAY + 420);
    }

    fn sample_task() -> Task {
        Task {
            id: TaskId(99),
            name: "Read".into(),
            project: Some(ProjectId(2)),
            context: ContextTag(3),
            duration: DurationDist::Deterministic(30),
            duration_bounds: None,
            progress_done: 12,
            priority: 2.0,
            release: 0,
            deadline: None,
            split: SplitPolicy::NonPreemptible,
            cognitive_load: 0.7,
            fixed_start: Some(60),
            study_plan: None,
            locked: true,
            kind: ActivityKind::Task,
            protection: ProtectionTier::Flexible,
        }
    }

    #[test]
    fn pert_moments_and_remaining_work() {
        let duration = DurationDist::Pert {
            optimistic: 10,
            likely: 20,
            pessimistic: 40,
        };
        assert_eq!(duration.mean(), 130.0 / 6.0);
        assert_eq!(duration.variance(), 25.0);
        assert_eq!(duration.std_dev(), 5.0);
        assert_eq!(duration.expected_minutes(), 22);
        assert_eq!(
            DurationDist::Deterministic(Minute::MAX).expected_minutes(),
            Minute::MAX
        );
        let mut task = sample_task();
        task.duration = duration;
        assert_eq!(task.remaining_duration(), 10);
        task.progress_done = 40;
        assert_eq!(task.remaining_duration(), 0);
    }

    #[test]
    fn calendar_normalizes_blocks_and_fits() {
        let window = |start, end| TimeWindow { start, end };
        let mut calendar = Calendar::new(
            vec![
                window(30, 50),
                window(90, 110),
                window(10, 30),
                window(12, 40),
            ],
            vec![],
        );
        assert_eq!(calendar.availability(), &[window(10, 50), window(90, 110)]);
        assert!(calendar.is_available(10, 50));
        assert!(!calendar.is_available(50, 51));
        calendar.block_window(window(20, 95));
        calendar.block_window(window(40, 80));
        assert_eq!(calendar.availability(), &[window(10, 20), window(95, 110)]);
        assert_eq!(calendar.earliest_fit(16, 5), Some(95));
        assert_eq!(calendar.latest_fit(99, 5), Some(15));
        assert_eq!(calendar.latest_fit(110, 15), Some(95));
        assert_eq!(calendar.earliest_fit(0, 16), None);
        assert_eq!(calendar.latest_fit(110, -1), None);
        assert_eq!(Calendar::default().earliest_fit(12, 0), Some(12));
    }

    #[test]
    fn daily_availability_and_weighted_energy() {
        let calendar = Calendar::from_daily_hours(
            2,
            60,
            120,
            &[TimeWindow { start: 80, end: 90 }],
            &[
                EnergySlot {
                    start: 60,
                    end: 100,
                    focus: 0.0,
                },
                EnergySlot {
                    start: 80,
                    end: 110,
                    focus: 1.0,
                },
            ],
        );
        assert_eq!(calendar.earliest_fit(80, 30), Some(90));
        assert!(calendar.is_available(DAY + 60, DAY + 120));
        assert_eq!(calendar.average_focus(60, 120), 35.0 / 60.0);
        assert_eq!(calendar.average_focus(DAY + 60, DAY + 120), 35.0 / 60.0);
        assert_eq!(calendar.average_focus(0, 60), 0.5);
        assert_eq!(calendar.average_focus(60, 60), 0.5);
    }

    #[test]
    fn preemptible_fit_repairs_short_tail_and_handles_chunk_count_gaps() {
        let window = |start, end| TimeWindow { start, end };
        let calendar = Calendar::new(vec![window(0, 14), window(20, 30)], vec![]);
        assert_eq!(
            calendar.earliest_preemptible_finish(0, 17, 8, 10),
            Some(vec![window(0, 9), window(20, 28)])
        );
        assert_eq!(
            calendar.earliest_preemptible_finish(0, 16, 8, 8),
            Some(vec![window(0, 8), window(20, 28)])
        );
        assert_eq!(calendar.earliest_preemptible_finish(0, 15, 8, 10), None);
        assert_eq!(calendar.earliest_preemptible_finish(0, 17, 8, 8), None);
        assert_eq!(
            calendar.earliest_preemptible_finish(0, 0, 8, 10),
            Some(vec![])
        );
        assert_eq!(calendar.earliest_preemptible_finish(0, 5, 0, 5), None);
        assert_eq!(
            Calendar::new(vec![window(0, 20)], vec![])
                .earliest_preemptible_finish(0, 17, 8, 10)
                .unwrap()
                .last(),
            Some(&window(8, 17))
        );
    }

    #[test]
    fn preemptible_fit_balances_mandatory_adjacent_chunks_without_delaying_finish() {
        let calendar = Calendar::new(vec![TimeWindow { start: 0, end: 100 }], vec![]);
        for (duration, min, max, midpoint) in [(50, 20, 35, 25), (40, 15, 30, 20)] {
            assert_eq!(
                calendar.earliest_preemptible_finish(0, duration, min, max),
                Some(vec![
                    TimeWindow {
                        start: 0,
                        end: midpoint
                    },
                    TimeWindow {
                        start: midpoint,
                        end: duration
                    },
                ])
            );
        }
    }

    #[test]
    fn recurrence_clips_windows_and_allocates_ids_only_for_occurrences() {
        let mut recurrence = RecurringActivity {
            template: sample_task(),
            rule: RecurrenceRule::Daily,
            window: TimeWindow { start: 30, end: 90 },
        };
        let mut next_id = 20;
        let daily = recurrence.materialize(45, DAY + 75, &mut next_id);
        assert_eq!(
            daily.iter().map(|t| t.id).collect::<Vec<_>>(),
            [TaskId(20), TaskId(21)]
        );
        assert_eq!(
            (daily[0].release, daily[1].deadline.unwrap().time),
            (45, DAY + 75)
        );
        assert!(
            daily
                .iter()
                .all(|t| !t.locked && t.fixed_start.is_none() && t.progress_done == 0)
        );

        recurrence.rule = RecurrenceRule::Weekly {
            days_mask: 0b1000001,
        };
        let weekly = recurrence.materialize(-DAY, 2 * DAY, &mut next_id);
        assert_eq!(
            weekly.iter().map(|t| t.release).collect::<Vec<_>>(),
            [-DAY + 30, 30]
        );
        recurrence.rule = RecurrenceRule::EveryNDays(2);
        let interval = recurrence.materialize(DAY, 5 * DAY, &mut next_id);
        assert_eq!(
            interval.iter().map(|t| t.release).collect::<Vec<_>>(),
            [2 * DAY + 30, 4 * DAY + 30]
        );
        recurrence.rule = RecurrenceRule::EveryNDays(0);
        assert!(recurrence.materialize(0, DAY, &mut next_id).is_empty());
        assert_eq!(next_id, 26);
    }

    #[test]
    fn study_sessions_preserve_hard_spacing_and_target() {
        let mut plan = StudyPlan {
            id: StudyPlanId(7),
            name: "Calculus".into(),
            target_deadline: 180,
            session_count: 3,
            session_duration: 20,
            ideal_spacing_minutes: vec![25, 35],
            min_spacing: 10,
            max_spacing: 40,
        };
        let mut next_id = 5;
        let (tasks, dependencies) = plan.materialize(8, &mut next_id);
        assert_eq!(tasks.len(), 3);
        assert!(tasks.iter().all(|t| t.release == 8
            && t.study_plan == Some(plan.id)
            && t.remaining_duration() == 20
            && t.deadline.unwrap().time == 180));
        assert_eq!(
            dependencies,
            [
                Dependency {
                    from: TaskId(5),
                    to: TaskId(6),
                    kind: DepKind::FinishToStart,
                    min_lag: 10,
                    max_lag: Some(40)
                },
                Dependency {
                    from: TaskId(6),
                    to: TaskId(7),
                    kind: DepKind::FinishToStart,
                    min_lag: 10,
                    max_lag: Some(40)
                },
            ]
        );
        plan.session_count = 0;
        assert_eq!(plan.materialize(8, &mut next_id), (vec![], vec![]));
        assert_eq!(next_id, 8);
    }

    #[test]
    fn schedule_handles_unordered_and_empty_chunks() {
        let mut schedule = Schedule::default();
        assert!(schedule.get(TaskId(7)).is_none());
        schedule.tasks.push(ScheduledTask {
            task_id: TaskId(7),
            chunks: vec![],
        });
        let task = &mut schedule.tasks[0];
        assert_eq!(
            (task.start(), task.end(), task.total_duration()),
            (None, None, 0)
        );
        task.chunks.extend([
            ScheduledChunk { start: 20, end: 25 },
            ScheduledChunk { start: 5, end: 10 },
        ]);
        let task = schedule.get(TaskId(7)).unwrap();
        assert_eq!(
            (task.start(), task.end(), task.total_duration()),
            (Some(5), Some(25), 10)
        );
    }
}
