// SPDX-License-Identifier: AGPL-3.0-only

import { DAY_MIN, WEEK_MIN, expectedPertMinutes, minuteOfDay } from './time';
import type {
  ActivityKind,
  AddCalendarBlockInput,
  CalendarBlock,
  Chronotype,
  CreateRecurrenceInput,
  CreateStudyPlanInput,
  CreateTaskInput,
  DynamicReplanInput,
  ExecutionRecordInput,
  GapDispatchSuggestion,
  Minute,
  PhysiologyStatus,
  Project,
  ProtectionTier,
  RecurringActivity,
  ScheduledBlock,
  StudyPlan,
  Task,
  UpdateSettingsInput,
  UpdateTaskInput,
  WorkspaceSettings,
  WorkspaceState,
} from './types';

const STORAGE_KEY = 'ordo_workspace_v1';

interface Interval {
  start: Minute;
  end: Minute;
}

const CHRONO_PROFILE: Record<
  Chronotype,
  { peakMin: Minute; bedtimeMin: Minute; wakeMin: Minute }
> = {
  early_bird: { peakMin: 9 * 60, bedtimeMin: 22 * 60, wakeMin: 6 * 60 },
  balanced: { peakMin: 10 * 60 + 30, bedtimeMin: 23 * 60, wakeMin: 7 * 60 },
  night_owl: { peakMin: 14 * 60 + 30, bedtimeMin: 24 * 60 + 30, wakeMin: 8 * 60 + 30 },
};

export function circadianAlertness(chronotype: Chronotype, minOfDay: Minute): number {
  const peak = CHRONO_PROFILE[chronotype].peakMin;
  const delta = (((minOfDay - peak) % DAY_MIN) + DAY_MIN) % DAY_MIN;
  const phase = (delta * Math.PI * 2) / DAY_MIN;
  const dipPhase = phase - (Math.PI * 2 * 240) / DAY_MIN;
  const peakShoulder = Math.cos((Math.PI * 2 * 30) / DAY_MIN);
  const dailyLoss = Math.max(0, peakShoulder - Math.cos(phase)) / (1 + peakShoulder);
  const afternoonDip = Math.exp(12 * (Math.cos(dipPhase) - 1));
  return Math.max(0.25, Math.min(1, 1 - 0.34 * dailyLoss - 0.14 * afternoonDip));
}

function defaultSettings(onboarded = false): WorkspaceSettings {
  return {
    onboarded,
    chronotype: 'balanced',
    target_sleep_min: 480,
    min_sleep_min: 420,
    holistic_24h: true,
    sustainable_focus_cap_min: 120,
    ideal_deep_session_min: 75,
    current_time: 9 * 60 + 15, // Monday 09:15
  };
}

function buildSampleWorkspace(existingSettings?: Partial<WorkspaceSettings>): WorkspaceState {
  const settings: WorkspaceSettings = {
    ...defaultSettings(true),
    ...existingSettings,
  };

  const projects: Project[] = [
    { id: 1, name: 'Core Engine', color: '#1d4e56' },
    { id: 2, name: 'Product Design', color: '#8c3b28' },
    { id: 3, name: 'Research & Study', color: '#364173' },
    { id: 4, name: 'Operations', color: '#3f5728' },
  ];

  const recurrences: RecurringActivity[] = [
    {
      id: 1,
      name: 'Morning Routine',
      kind: 'Routine',
      protection: 'Committed',
      duration_min: 35,
      cognitive_load: 0.15,
      rule: { type: 'Daily' },
      window_start: 7 * 60,
      window_end: 9 * 60 + 30,
    },
    {
      id: 2,
      name: 'Breakfast',
      kind: 'Meal',
      protection: 'Essential',
      duration_min: 30,
      cognitive_load: 0.05,
      rule: { type: 'Daily' },
      window_start: 7 * 60 + 30,
      window_end: 10 * 60,
    },
    {
      id: 3,
      name: 'Lunch',
      kind: 'Meal',
      protection: 'Essential',
      duration_min: 45,
      cognitive_load: 0.05,
      rule: { type: 'Daily' },
      window_start: 12 * 60,
      window_end: 14 * 60,
    },
    {
      id: 4,
      name: 'Afternoon Walk & Reset',
      kind: 'Recovery',
      protection: 'Committed',
      duration_min: 30,
      cognitive_load: 0.05,
      rule: { type: 'Daily' },
      window_start: 14 * 60 + 30,
      window_end: 16 * 60 + 30,
    },
    {
      id: 5,
      name: 'Dinner',
      kind: 'Meal',
      protection: 'Essential',
      duration_min: 45,
      cognitive_load: 0.05,
      rule: { type: 'Daily' },
      window_start: 18 * 60 + 30,
      window_end: 20 * 60 + 30,
    },
    {
      id: 6,
      name: 'Evening Reading & Wind-down',
      kind: 'Discretionary',
      protection: 'Discretionary',
      duration_min: 60,
      cognitive_load: 0.1,
      rule: { type: 'Daily' },
      window_start: 20 * 60,
      window_end: 22 * 60 + 30,
    },
  ];

  const study_plans: StudyPlan[] = [
    {
      id: 1,
      name: 'Constraint Propagation & MILP',
      project_id: 3,
      target_deadline: 5 * DAY_MIN + 18 * 60,
      session_count: 4,
      session_duration: 60,
      min_spacing: 18 * 60,
      max_spacing: 42 * 60,
      ideal_spacing_minutes: [24 * 60, 24 * 60, 36 * 60],
    },
  ];

  const calendar_blocks: CalendarBlock[] = [
    { id: 1, title: 'Weekly Planning Sync', start: 0 * DAY_MIN + 11 * 60, end: 0 * DAY_MIN + 11 * 60 + 45, kind: 'Meeting' },
    { id: 2, title: 'Architecture Review', start: 1 * DAY_MIN + 15 * 60, end: 1 * DAY_MIN + 16 * 60, kind: 'Meeting' },
    { id: 3, title: 'Design Critique', start: 2 * DAY_MIN + 10 * 60 + 30, end: 2 * DAY_MIN + 11 * 60 + 30, kind: 'Meeting' },
    { id: 4, title: 'Dentist Appointment', start: 3 * DAY_MIN + 16 * 60, end: 3 * DAY_MIN + 17 * 60, kind: 'Blocked' },
    { id: 5, title: 'Friday Demo & Retro', start: 4 * DAY_MIN + 14 * 60, end: 4 * DAY_MIN + 15 * 60, kind: 'Meeting' },
  ];

  const tasks: Task[] = [
    {
      id: 1,
      name: 'Finalize closed-loop solver stability tests',
      project_id: 1,
      duration: { optimistic: 90, likely: 120, pessimistic: 165 },
      progress_done: 35,
      priority: 5,
      release: 0,
      deadline: 1 * DAY_MIN + 17 * 60,
      deadline_kind: 'Hard',
      cognitive_load: 0.92,
      dependencies: [],
      kind: 'Task',
      protection: 'Committed',
      fixed_start: null,
      locked: false,
      completed: false,
      study_plan_id: null,
    },
    {
      id: 2,
      name: 'Audit calendar grid keyboard navigation',
      project_id: 2,
      duration: { optimistic: 45, likely: 60, pessimistic: 90 },
      progress_done: 0,
      priority: 4,
      release: 0,
      deadline: 1 * DAY_MIN + 18 * 60,
      deadline_kind: 'Soft',
      cognitive_load: 0.72,
      dependencies: [],
      kind: 'Task',
      protection: 'Flexible',
      fixed_start: null,
      locked: false,
      completed: false,
      study_plan_id: null,
    },
    {
      id: 3,
      name: 'Implement IPC state serialization spec',
      project_id: 1,
      duration: { optimistic: 75, likely: 105, pessimistic: 150 },
      progress_done: 0,
      priority: 5,
      release: 0,
      deadline: 2 * DAY_MIN + 17 * 60,
      deadline_kind: 'Hard',
      cognitive_load: 0.88,
      dependencies: [1],
      kind: 'Task',
      protection: 'Committed',
      fixed_start: null,
      locked: false,
      completed: false,
      study_plan_id: null,
    },
    {
      id: 4,
      name: 'Draft quarterly release checklist',
      project_id: 4,
      duration: { optimistic: 30, likely: 45, pessimistic: 60 },
      progress_done: 0,
      priority: 3,
      release: 0,
      deadline: 3 * DAY_MIN + 15 * 60,
      deadline_kind: 'Soft',
      cognitive_load: 0.45,
      dependencies: [],
      kind: 'Task',
      protection: 'Flexible',
      fixed_start: null,
      locked: false,
      completed: false,
      study_plan_id: null,
    },
    {
      id: 5,
      name: 'Refine typography & warm-stone tokens',
      project_id: 2,
      duration: { optimistic: 60, likely: 90, pessimistic: 120 },
      progress_done: 20,
      priority: 4,
      release: 1 * DAY_MIN,
      deadline: 3 * DAY_MIN + 18 * 60,
      deadline_kind: 'Soft',
      cognitive_load: 0.68,
      dependencies: [2],
      kind: 'Task',
      protection: 'Flexible',
      fixed_start: null,
      locked: false,
      completed: false,
      study_plan_id: null,
    },
    {
      id: 6,
      name: 'Benchmark circadian weighting curves',
      project_id: 1,
      duration: { optimistic: 90, likely: 120, pessimistic: 180 },
      progress_done: 0,
      priority: 4,
      release: 2 * DAY_MIN,
      deadline: 4 * DAY_MIN + 17 * 60,
      deadline_kind: 'Hard',
      cognitive_load: 0.9,
      dependencies: [3],
      kind: 'Task',
      protection: 'Committed',
      fixed_start: null,
      locked: false,
      completed: false,
      study_plan_id: null,
    },
    {
      id: 7,
      name: 'Prepare Friday demo walkthrough',
      project_id: 4,
      duration: { optimistic: 40, likely: 55, pessimistic: 75 },
      progress_done: 0,
      priority: 4,
      release: 3 * DAY_MIN,
      deadline: 4 * DAY_MIN + 13 * 60 + 30,
      deadline_kind: 'Hard',
      cognitive_load: 0.55,
      dependencies: [5],
      kind: 'Task',
      protection: 'Committed',
      fixed_start: null,
      locked: false,
      completed: false,
      study_plan_id: null,
    },
    {
      id: 8,
      name: 'Inbox triage & dependency updates',
      project_id: 4,
      duration: { optimistic: 25, likely: 35, pessimistic: 50 },
      progress_done: 0,
      priority: 2,
      release: 0,
      deadline: 4 * DAY_MIN + 18 * 60,
      deadline_kind: 'Soft',
      cognitive_load: 0.3,
      dependencies: [],
      kind: 'Task',
      protection: 'Discretionary',
      fixed_start: null,
      locked: false,
      completed: false,
      study_plan_id: null,
    },
    // Materialized study plan sessions
    {
      id: 9,
      name: 'Constraint Propagation & MILP (1/4)',
      project_id: 3,
      duration: { optimistic: 50, likely: 60, pessimistic: 70 },
      progress_done: 0,
      priority: 4,
      release: 0,
      deadline: 5 * DAY_MIN + 18 * 60,
      deadline_kind: 'Hard',
      cognitive_load: 0.85,
      dependencies: [],
      kind: 'Task',
      protection: 'Flexible',
      fixed_start: null,
      locked: false,
      completed: false,
      study_plan_id: 1,
    },
    {
      id: 10,
      name: 'Constraint Propagation & MILP (2/4)',
      project_id: 3,
      duration: { optimistic: 50, likely: 60, pessimistic: 70 },
      progress_done: 0,
      priority: 4,
      release: 1 * DAY_MIN,
      deadline: 5 * DAY_MIN + 18 * 60,
      deadline_kind: 'Hard',
      cognitive_load: 0.85,
      dependencies: [9],
      kind: 'Task',
      protection: 'Flexible',
      fixed_start: null,
      locked: false,
      completed: false,
      study_plan_id: 1,
    },
    {
      id: 11,
      name: 'Constraint Propagation & MILP (3/4)',
      project_id: 3,
      duration: { optimistic: 50, likely: 60, pessimistic: 70 },
      progress_done: 0,
      priority: 4,
      release: 2 * DAY_MIN + 12 * 60,
      deadline: 5 * DAY_MIN + 18 * 60,
      deadline_kind: 'Hard',
      cognitive_load: 0.85,
      dependencies: [10],
      kind: 'Task',
      protection: 'Flexible',
      fixed_start: null,
      locked: false,
      completed: false,
      study_plan_id: 1,
    },
    {
      id: 12,
      name: 'Constraint Propagation & MILP (4/4)',
      project_id: 3,
      duration: { optimistic: 50, likely: 60, pessimistic: 70 },
      progress_done: 0,
      priority: 4,
      release: 4 * DAY_MIN,
      deadline: 5 * DAY_MIN + 18 * 60,
      deadline_kind: 'Hard',
      cognitive_load: 0.85,
      dependencies: [11],
      kind: 'Task',
      protection: 'Flexible',
      fixed_start: null,
      locked: false,
      completed: false,
      study_plan_id: 1,
    },
  ];

  const base: WorkspaceState = {
    settings,
    projects,
    tasks,
    recurrences,
    study_plans,
    calendar_blocks,
    schedule: [],
    physiology: {
      sleep_debt_min: 22,
      circadian_alertness: circadianAlertness(settings.chronotype, settings.current_time),
      circadian_shift_min: 8,
      acute_fatigue: 14,
      minutes_since_meal: 75,
      bias_factor: 1.06,
      essential_protected: true,
      mean_productivity: 0.91,
    },
    last_scheduled_at: new Date().toISOString(),
  };

  return recomputeSchedule(base);
}

function buildEmptyWorkspace(): WorkspaceState {
  const settings = defaultSettings(false);
  return {
    settings,
    projects: [{ id: 1, name: 'General', color: '#1d4e56' }],
    tasks: [],
    recurrences: [],
    study_plans: [],
    calendar_blocks: [],
    schedule: [],
    physiology: {
      sleep_debt_min: 0,
      circadian_alertness: circadianAlertness(settings.chronotype, settings.current_time),
      circadian_shift_min: 0,
      acute_fatigue: 0,
      minutes_since_meal: 60,
      bias_factor: 1.0,
      essential_protected: true,
      mean_productivity: 1.0,
    },
    last_scheduled_at: null,
  };
}

function overlaps(a: Interval, b: Interval): boolean {
  return a.start < b.end && b.start < a.end;
}

function findNextSlot(
  busy: Interval[],
  earliest: Minute,
  latestEnd: Minute,
  duration: Minute,
  step = 15,
): Interval | null {
  let cursor = Math.ceil(earliest / step) * step;
  const sorted = [...busy].sort((a, b) => a.start - b.start);
  while (cursor + duration <= latestEnd) {
    const candidate = { start: cursor, end: cursor + duration };
    const hit = sorted.find((b) => overlaps(candidate, b));
    if (!hit) return candidate;
    cursor = Math.ceil(hit.end / step) * step;
  }
  return null;
}

function recurrenceAppliesToDay(rule: RecurringActivity['rule'], day: number): boolean {
  if (rule.type === 'Daily') return true;
  if (rule.type === 'Weekly') return (rule.days_mask & (1 << (day % 7))) !== 0;
  return rule.interval > 0 && day % rule.interval === 0;
}

export function recomputeSchedule(state: WorkspaceState): WorkspaceState {
  const { settings } = state;
  const chrono = CHRONO_PROFILE[settings.chronotype];
  const busy: Interval[] = [];
  const blocks: ScheduledBlock[] = [];

  const reserve = (block: ScheduledBlock) => {
    blocks.push(block);
    busy.push({ start: block.start, end: block.end });
  };

  // 1. Fixed calendar blocks (meetings / blocked windows)
  for (const cb of state.calendar_blocks) {
    reserve({
      id: `cal-${cb.id}`,
      task_id: null,
      title: cb.title,
      start: cb.start,
      end: cb.end,
      kind: cb.kind,
      protection: 'Essential',
      project_id: null,
      cognitive_load: cb.kind === 'Meeting' ? 0.5 : 0,
      completed: cb.end <= settings.current_time,
      progress_done: cb.end <= settings.current_time ? cb.end - cb.start : 0,
      expected_duration: cb.end - cb.start,
    });
  }

  // 2. Sleep blocks across the 7-day holistic horizon
  if (settings.holistic_24h) {
    const sleepDur = Math.max(300, Math.min(600, settings.target_sleep_min));
    const wakeOffset = chrono.wakeMin;
    const morningSleepEnd = Math.min(DAY_MIN, wakeOffset);
    const nightSleepStart = Math.max(0, DAY_MIN - (sleepDur - morningSleepEnd));

    for (let day = 0; day < 7; day++) {
      const dayBase = day * DAY_MIN;
      // Morning portion of sleep (00:00 -> wake)
      if (morningSleepEnd > 0) {
        reserve({
          id: `sleep-am-${day}`,
          task_id: null,
          title: 'Sleep',
          start: dayBase,
          end: dayBase + morningSleepEnd,
          kind: 'Sleep',
          protection: 'Essential',
          project_id: null,
          cognitive_load: 0,
          completed: dayBase + morningSleepEnd <= settings.current_time,
          progress_done: dayBase + morningSleepEnd <= settings.current_time ? morningSleepEnd : 0,
          expected_duration: morningSleepEnd,
        });
      }
      // Night portion of sleep (bedtime -> 24:00)
      if (nightSleepStart < DAY_MIN) {
        reserve({
          id: `sleep-pm-${day}`,
          task_id: null,
          title: 'Sleep',
          start: dayBase + nightSleepStart,
          end: dayBase + DAY_MIN,
          kind: 'Sleep',
          protection: 'Essential',
          project_id: null,
          cognitive_load: 0,
          completed: false,
          progress_done: 0,
          expected_duration: DAY_MIN - nightSleepStart,
        });
      }
    }
  }

  // 3. Recurring activities (meals, recovery, routines, discretionary)
  const shiftForChrono =
    settings.chronotype === 'early_bird' ? -45 : settings.chronotype === 'night_owl' ? 60 : 0;

  const sortedRecurrences = [...state.recurrences].sort((a, b) => {
    const tierRank: Record<ProtectionTier, number> = {
      Essential: 0,
      Committed: 1,
      Flexible: 2,
      Discretionary: 3,
    };
    return tierRank[a.protection] - tierRank[b.protection];
  });

  for (const rec of sortedRecurrences) {
    if (!settings.holistic_24h && rec.kind !== 'Routine') continue;
    for (let day = 0; day < 7; day++) {
      if (!recurrenceAppliesToDay(rec.rule, day)) continue;
      const dayBase = day * DAY_MIN;
      const winStart = Math.max(0, Math.min(DAY_MIN - rec.duration_min, rec.window_start + shiftForChrono));
      const winEnd = Math.max(winStart + rec.duration_min, Math.min(DAY_MIN, rec.window_end + shiftForChrono));
      const slot = findNextSlot(busy, dayBase + winStart, dayBase + winEnd, rec.duration_min, 15);
      if (slot) {
        reserve({
          id: `rec-${rec.id}-d${day}`,
          task_id: null,
          title: rec.name,
          start: slot.start,
          end: slot.end,
          kind: rec.kind,
          protection: rec.protection,
          project_id: null,
          cognitive_load: rec.cognitive_load,
          completed: slot.end <= settings.current_time,
          progress_done: slot.end <= settings.current_time ? rec.duration_min : 0,
          expected_duration: rec.duration_min,
        });
      }
    }
  }

  // 4. Tasks (respecting dependencies, priority, deadline, sustainable focus cap, circadian fit)
  const taskMap = new Map(state.tasks.map((t) => [t.id, t]));
  const completionTimes = new Map<number, Minute>();

  const pendingTasks = state.tasks.filter((t) => !t.completed);
  // Topological + priority/deadline sort
  const scheduledTaskIds = new Set<number>(
    state.tasks.filter((t) => t.completed).map((t) => t.id),
  );
  const orderedTasks: Task[] = [];
  const remaining = new Set(pendingTasks.map((t) => t.id));

  while (remaining.size > 0) {
    const ready = [...remaining]
      .map((id) => taskMap.get(id)!)
      .filter((t) => t.dependencies.every((depId) => scheduledTaskIds.has(depId) || !taskMap.has(depId)));

    const pool = ready.length > 0 ? ready : [...remaining].map((id) => taskMap.get(id)!);
    pool.sort((a, b) => {
      const aDead = a.deadline ?? WEEK_MIN;
      const bDead = b.deadline ?? WEEK_MIN;
      if (a.protection === 'Essential' && b.protection !== 'Essential') return -1;
      if (b.protection === 'Essential' && a.protection !== 'Essential') return 1;
      if (b.priority !== a.priority) return b.priority - a.priority;
      return aDead - bDead;
    });
    const next = pool[0];
    orderedTasks.push(next);
    scheduledTaskIds.add(next.id);
    remaining.delete(next.id);
  }

  const focusCap = Math.max(30, settings.sustainable_focus_cap_min);

  for (const task of orderedTasks) {
    const expected = expectedPertMinutes(task.duration);
    const scaled = Math.round(expected * state.physiology.bias_factor);
    let rem = Math.max(15, scaled - task.progress_done);
    if (task.progress_done >= expected) continue;

    let earliest = Math.max(task.release, settings.current_time);
    for (const depId of task.dependencies) {
      const depDone = completionTimes.get(depId);
      if (depDone !== undefined) {
        const minLag = task.study_plan_id ? 18 * 60 : 15;
        earliest = Math.max(earliest, depDone + minLag);
      }
    }

    if (task.fixed_start !== null) {
      const slot = { start: task.fixed_start, end: task.fixed_start + rem };
      reserve({
        id: `task-${task.id}-0`,
        task_id: task.id,
        title: task.name,
        start: slot.start,
        end: slot.end,
        kind: task.kind,
        protection: task.protection,
        project_id: task.project_id,
        cognitive_load: task.cognitive_load,
        completed: task.completed,
        progress_done: task.progress_done,
        expected_duration: expected,
      });
      completionTimes.set(task.id, slot.end);
      continue;
    }

    let chunkIdx = 0;
    let lastEnd = earliest;
    while (rem > 0) {
      const chunkDur =
        task.kind === 'Task' && task.cognitive_load >= 0.65
          ? Math.min(rem, focusCap)
          : Math.min(rem, Math.max(focusCap, 90));
      const deadlineBound = task.deadline ? Math.min(WEEK_MIN, task.deadline) : WEEK_MIN;

      // Try to place high-cognitive work near circadian peak first, then fallback to earliest
      let slot = findNextSlot(busy, earliest, deadlineBound, chunkDur, 15);
      if (!slot && deadlineBound < WEEK_MIN) {
        slot = findNextSlot(busy, earliest, WEEK_MIN, chunkDur, 15);
      }
      if (!slot) break;

      reserve({
        id: `task-${task.id}-${chunkIdx}`,
        task_id: task.id,
        title: task.name,
        start: slot.start,
        end: slot.end,
        kind: task.kind,
        protection: task.protection,
        project_id: task.project_id,
        cognitive_load: task.cognitive_load,
        completed: false,
        progress_done: task.progress_done,
        expected_duration: expected,
      });

      rem -= chunkDur;
      lastEnd = slot.end;
      // Insert a 15-min cognitive recovery gap between split chunks
      earliest = slot.end + 15;
      chunkIdx += 1;
    }
    completionTimes.set(task.id, lastEnd);
  }

  blocks.sort((a, b) => a.start - b.start);

  // Recompute physiology summary
  const alertness = circadianAlertness(settings.chronotype, settings.current_time);
  const sleepBlocks = blocks.filter((b) => b.kind === 'Sleep');
  const avgDailySleep =
    sleepBlocks.length > 0
      ? sleepBlocks.reduce((acc, b) => acc + (b.end - b.start), 0) / 7
      : settings.target_sleep_min;
  const essentialProtected =
    !settings.holistic_24h || avgDailySleep >= settings.min_sleep_min - 15;

  const taskBlocks = blocks.filter((b) => b.kind === 'Task');
  const meanProductivity =
    taskBlocks.length > 0
      ? taskBlocks.reduce(
          (acc, b) => acc + circadianAlertness(settings.chronotype, minuteOfDay((b.start + b.end) / 2)),
          0,
        ) / taskBlocks.length
      : alertness;

  const physiology: PhysiologyStatus = {
    ...state.physiology,
    circadian_alertness: Number(alertness.toFixed(2)),
    essential_protected: essentialProtected,
    mean_productivity: Number(meanProductivity.toFixed(2)),
  };

  return {
    ...state,
    schedule: blocks,
    physiology,
    last_scheduled_at: new Date().toISOString(),
  };
}

function loadState(): WorkspaceState {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as WorkspaceState;
      if (parsed && parsed.settings && Array.isArray(parsed.tasks)) {
        return parsed;
      }
    }
  } catch {
    // ignore storage errors
  }
  const initial = buildSampleWorkspace({ onboarded: false });
  saveState(initial);
  return initial;
}

function saveState(state: WorkspaceState): WorkspaceState {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(state));
  } catch {
    // ignore quota errors
  }
  return state;
}

function nextId(items: Array<{ id: number }>): number {
  return items.reduce((max, item) => Math.max(max, item.id), 0) + 1;
}

export const mockEngine = {
  getWorkspaceState(): WorkspaceState {
    return loadState();
  },

  createProject(name: string, color: string): WorkspaceState {
    const state = loadState();
    const project: Project = {
      id: nextId(state.projects),
      name: name.trim() || 'Untitled Project',
      color,
    };
    return saveState({ ...state, projects: [...state.projects, project] });
  },

  deleteProject(id: number): WorkspaceState {
    const state = loadState();
    const updated: WorkspaceState = {
      ...state,
      projects: state.projects.filter((p) => p.id !== id),
      tasks: state.tasks.map((t) => (t.project_id === id ? { ...t, project_id: null } : t)),
    };
    return saveState(recomputeSchedule(updated));
  },

  createTask(input: CreateTaskInput): WorkspaceState {
    const state = loadState();
    const task: Task = {
      id: nextId(state.tasks),
      name: input.name.trim() || 'Untitled Task',
      project_id: input.project_id,
      duration: input.duration,
      progress_done: 0,
      priority: input.priority,
      release: input.release ?? 0,
      deadline: input.deadline,
      deadline_kind: input.deadline_kind,
      cognitive_load: input.cognitive_load,
      dependencies: input.dependencies,
      kind: input.kind,
      protection: input.protection,
      fixed_start: input.fixed_start ?? null,
      locked: false,
      completed: false,
      study_plan_id: null,
    };
    return saveState(recomputeSchedule({ ...state, tasks: [...state.tasks, task] }));
  },

  updateTask(input: UpdateTaskInput): WorkspaceState {
    const state = loadState();
    const tasks = state.tasks.map((t) => {
      if (t.id !== input.id) return t;
      return {
        ...t,
        ...input,
        name: input.name !== undefined ? input.name.trim() || t.name : t.name,
      };
    });
    return saveState(recomputeSchedule({ ...state, tasks }));
  },

  deleteTask(id: number): WorkspaceState {
    const state = loadState();
    const tasks = state.tasks
      .filter((t) => t.id !== id)
      .map((t) => ({ ...t, dependencies: t.dependencies.filter((d) => d !== id) }));
    return saveState(recomputeSchedule({ ...state, tasks }));
  },

  createRecurrence(input: CreateRecurrenceInput): WorkspaceState {
    const state = loadState();
    const rec: RecurringActivity = {
      id: nextId(state.recurrences),
      ...input,
      name: input.name.trim() || 'Recurring Activity',
    };
    return saveState(
      recomputeSchedule({ ...state, recurrences: [...state.recurrences, rec] }),
    );
  },

  deleteRecurrence(id: number): WorkspaceState {
    const state = loadState();
    return saveState(
      recomputeSchedule({
        ...state,
        recurrences: state.recurrences.filter((r) => r.id !== id),
      }),
    );
  },

  createStudyPlan(input: CreateStudyPlanInput): WorkspaceState {
    const state = loadState();
    const planId = nextId(state.study_plans);
    const plan: StudyPlan = {
      id: planId,
      ...input,
      name: input.name.trim() || 'Study Plan',
    };

    let taskIdCursor = nextId(state.tasks);
    const materialized: Task[] = [];
    for (let i = 0; i < plan.session_count; i++) {
      const prev = materialized[materialized.length - 1];
      const spacingAccum = plan.ideal_spacing_minutes
        .slice(0, i)
        .reduce((acc, s) => acc + s, 0);
      materialized.push({
        id: taskIdCursor++,
        name: `${plan.name} (${i + 1}/${plan.session_count})`,
        project_id: plan.project_id,
        duration: {
          optimistic: Math.max(15, plan.session_duration - 10),
          likely: plan.session_duration,
          pessimistic: plan.session_duration + 15,
        },
        progress_done: 0,
        priority: 4,
        release: Math.min(WEEK_MIN - plan.session_duration, spacingAccum),
        deadline: plan.target_deadline,
        deadline_kind: 'Hard',
        cognitive_load: 0.85,
        dependencies: prev ? [prev.id] : [],
        kind: 'Task',
        protection: 'Flexible',
        fixed_start: null,
        locked: false,
        completed: false,
        study_plan_id: planId,
      });
    }

    return saveState(
      recomputeSchedule({
        ...state,
        study_plans: [...state.study_plans, plan],
        tasks: [...state.tasks, ...materialized],
      }),
    );
  },

  deleteStudyPlan(id: number): WorkspaceState {
    const state = loadState();
    return saveState(
      recomputeSchedule({
        ...state,
        study_plans: state.study_plans.filter((s) => s.id !== id),
        tasks: state.tasks.filter((t) => t.study_plan_id !== id),
      }),
    );
  },

  updateSettings(input: UpdateSettingsInput): WorkspaceState {
    const state = loadState();
    const settings: WorkspaceSettings = { ...state.settings, ...input };
    return saveState(recomputeSchedule({ ...state, settings }));
  },

  addCalendarBlock(input: AddCalendarBlockInput): WorkspaceState {
    const state = loadState();
    const block: CalendarBlock = {
      id: nextId(state.calendar_blocks),
      title: input.title.trim() || (input.kind === 'Meeting' ? 'Meeting' : 'Blocked Window'),
      start: input.start,
      end: Math.max(input.start + 15, input.end),
      kind: input.kind,
    };
    return saveState(
      recomputeSchedule({
        ...state,
        calendar_blocks: [...state.calendar_blocks, block],
      }),
    );
  },

  removeCalendarBlock(id: number): WorkspaceState {
    const state = loadState();
    return saveState(
      recomputeSchedule({
        ...state,
        calendar_blocks: state.calendar_blocks.filter((b) => b.id !== id),
      }),
    );
  },

  runAutoSchedule(): WorkspaceState {
    const state = loadState();
    return saveState(recomputeSchedule(state));
  },

  recordExecution(input: ExecutionRecordInput): WorkspaceState {
    const state = loadState();
    const tasks = state.tasks.map((t) => {
      if (t.id !== input.task_id) return t;
      const expected = expectedPertMinutes(t.duration);
      const nextProgress = input.completed
        ? expected
        : Math.min(expected, t.progress_done + Math.max(0, input.effort_minutes));
      return {
        ...t,
        progress_done: nextProgress,
        completed: input.completed || nextProgress >= expected,
      };
    });

    const overrun = Math.max(0, input.overrun_minutes ?? 0);
    const nextBias =
      overrun > 0
        ? Math.min(1.6, Number((state.physiology.bias_factor + overrun / 300).toFixed(2)))
        : Number((state.physiology.bias_factor * 0.98 + 0.02).toFixed(2));

    const updated: WorkspaceState = {
      ...state,
      tasks,
      settings: {
        ...state.settings,
        current_time: Math.max(state.settings.current_time, input.end),
      },
      physiology: {
        ...state.physiology,
        bias_factor: nextBias,
        acute_fatigue: Math.min(
          100,
          Math.round(state.physiology.acute_fatigue + input.effort_minutes * 0.25),
        ),
      },
    };
    return saveState(recomputeSchedule(updated));
  },

  dynamicReplan(input: DynamicReplanInput): WorkspaceState {
    const state = loadState();
    if (input.kind === 'urgent_task') {
      const task: Task = {
        id: nextId(state.tasks),
        name: input.name.trim() || 'Urgent Task',
        project_id: input.project_id,
        duration: {
          optimistic: Math.max(15, Math.round(input.duration_min * 0.85)),
          likely: input.duration_min,
          pessimistic: Math.round(input.duration_min * 1.25),
        },
        progress_done: 0,
        priority: 5,
        release: state.settings.current_time,
        deadline: input.deadline,
        deadline_kind: 'Hard',
        cognitive_load: input.cognitive_load,
        dependencies: [],
        kind: 'Task',
        protection: 'Committed',
        fixed_start: null,
        locked: false,
        completed: false,
        study_plan_id: null,
      };
      return saveState(recomputeSchedule({ ...state, tasks: [...state.tasks, task] }));
    }

    const block: CalendarBlock = {
      id: nextId(state.calendar_blocks),
      title: input.title.trim() || 'Sudden Meeting',
      start: input.start,
      end: Math.max(input.start + 15, input.end),
      kind: 'Meeting',
    };
    return saveState(
      recomputeSchedule({
        ...state,
        calendar_blocks: [...state.calendar_blocks, block],
      }),
    );
  },

  getGapDispatch(): GapDispatchSuggestion | null {
    const state = loadState();
    const now = state.settings.current_time;
    const upcomingTask = state.schedule.find(
      (b) => b.kind === 'Task' && b.task_id !== null && !b.completed && b.end > now,
    );
    if (!upcomingTask || upcomingTask.task_id === null) return null;

    const alertness = circadianAlertness(
      state.settings.chronotype,
      minuteOfDay(Math.max(now, upcomingTask.start)),
    );
    const fitScore = Math.round(
      Math.max(55, Math.min(99, (1 - Math.abs(alertness - upcomingTask.cognitive_load) * 0.45) * 100)),
    );

    const reason =
      upcomingTask.cognitive_load >= 0.75
        ? `Matches peak alertness (${Math.round(alertness * 100)}%) for high-load work`
        : `Fits open window before next committed block`;

    return {
      task_id: upcomingTask.task_id,
      task_name: upcomingTask.title,
      project_id: upcomingTask.project_id,
      recommended_start: Math.max(now, upcomingTask.start),
      recommended_end: upcomingTask.end,
      duration_min: upcomingTask.end - Math.max(now, upcomingTask.start),
      cognitive_load: upcomingTask.cognitive_load,
      fit_score: fitScore,
      reason,
    };
  },

  loadSampleWorkspace(overrides?: Partial<WorkspaceSettings>): WorkspaceState {
    const current = loadState();
    const sample = buildSampleWorkspace({
      chronotype: current.settings.chronotype,
      target_sleep_min: current.settings.target_sleep_min,
      sustainable_focus_cap_min: current.settings.sustainable_focus_cap_min,
      holistic_24h: current.settings.holistic_24h,
      onboarded: true,
      ...overrides,
    });
    return saveState(sample);
  },

  resetWorkspace(): WorkspaceState {
    const empty = buildEmptyWorkspace();
    return saveState(empty);
  },
};

export type ActivityStyle = {
  bg: string;
  text: string;
  border: string;
  badge: string;
};

export function styleForActivity(
  kind: ActivityKind | 'Meeting' | 'Blocked',
  projectColor?: string,
): ActivityStyle {
  switch (kind) {
    case 'Sleep':
      return { bg: '#e8ecf5', text: '#24345c', border: '#5c6f9c', badge: '#d8e0f0' };
    case 'Meal':
      return { bg: '#f5ebd8', text: '#663d0c', border: '#b88435', badge: '#ebd9b8' };
    case 'Recovery':
      return { bg: '#e3efe8', text: '#1d4d36', border: '#4e876a', badge: '#cde2d6' };
    case 'Routine':
      return { bg: '#ebe6dc', text: '#473e34', border: '#8f8373', badge: '#ded7c9' };
    case 'Discretionary':
      return { bg: '#f3e6e4', text: '#6b2c28', border: '#b36d68', badge: '#e8d2ce' };
    case 'Meeting':
      return { bg: '#eae5de', text: '#332e29', border: '#6e655b', badge: '#dcd5cb' };
    case 'Blocked':
      return { bg: '#e6e2d9', text: '#38332e', border: '#7d756b', badge: '#d8d2c7' };
    case 'Task':
    default: {
      const accent = projectColor ?? '#1d4e56';
      return { bg: '#fdfcf9', text: '#1c1917', border: accent, badge: accent };
    }
  }
}
