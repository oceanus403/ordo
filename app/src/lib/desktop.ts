// SPDX-License-Identifier: AGPL-3.0-only

import { invoke } from '@tauri-apps/api/core';
import { expectedPertMinutes } from './time';
import type {
  ActivityKind, AddCalendarBlockInput, CalendarBlock, CreateRecurrenceInput, CreateStudyPlanInput, CreateTaskInput,
  DynamicReplanInput, ExecutionRecordInput, GapDispatchSuggestion, PertDuration, ProtectionTier, ScheduledBlock, Task, UpdateSettingsInput,
  UpdateTaskInput, WorkspaceState,
} from './types';

type LowerActivity = Lowercase<ActivityKind>;
type LowerProtection = Lowercase<ProtectionTier>;
type Window = { start: number; end: number };
type NativeTask = {
  id: number; name: string; project: number | null; context: number;
  duration: { pert: PertDuration } | { deterministic: number };
  duration_bounds: [number, number] | null; progress_done: number; priority: number; release: number;
  deadline: { time: number; kind: 'hard' | 'soft'; tardiness_weight: number } | null;
  split: 'non_preemptible' | { preemptible: { min_chunk: number; max_chunk: number; split_penalty: number } };
  cognitive_load: number; fixed_start: number | null; study_plan: number | null; locked: boolean;
  kind: LowerActivity; protection: LowerProtection;
};
type Prerequisite = { from: number; kind: 'finish_to_start' | 'start_to_start' | 'finish_to_finish'; min_lag: number; max_lag: number | null };
type NativeRule = 'daily' | { weekly: { days_mask: number } } | { every_n_days: number };
type NativeSettings = {
  horizon_days: number; holistic_enabled: boolean; chronotype: 'default' | 'early_bird' | 'night_owl';
  sustainable_caps: boolean; onboarding_completed: boolean; target_sleep_min: number;
  min_sleep_min: number; sustainable_focus_cap_min: number; ideal_deep_session_min: number;
};
type NativeState = {
  settings: NativeSettings; now_minute: number; next_id: number; projects: WorkspaceState['projects'];
  tasks: NativeTask[]; generated_tasks: NativeTask[];
  dependencies: (Prerequisite & {to: number})[];
  recurrences: { id: number; template: NativeTask; rule: NativeRule; window: Window }[];
  study_plans: (WorkspaceState['study_plans'][number] & { release: number })[];
  calendar_blocks: Window[];
  calendar_labels: { window: Window; title: string; kind: CalendarBlock['kind'] }[];
  schedule: { tasks: { task_id: number; chunks: Window[] }[] };
  physiological_state: Pick<WorkspaceState['physiology'], 'sleep_debt_min' | 'circadian_shift_min' | 'acute_fatigue' | 'minutes_since_meal'>;
  bias_factor: number; last_scheduled_at: number | null;
  mean_productivity: number; circadian_alertness: number;
  progress: { id: number; effort: number; completed: boolean }[];
};

const titleCase = <T extends string>(s: Lowercase<T>) => (s[0].toUpperCase() + s.slice(1)) as T;
const equalWindow = (a: Window, b: Window) => a.start === b.start && a.end === b.end;
const snapshot = () => invoke<NativeState>('get_workspace_state');
const duration = (t: NativeTask): PertDuration => 'pert' in t.duration ? t.duration.pert :
  { optimistic: t.duration.deterministic, likely: t.duration.deterministic, pessimistic: t.duration.deterministic };
const prerequisites = (ids: number[]): Prerequisite[] => ids.map(from => ({from, kind:'finish_to_start', min_lag:0, max_lag:null}));

function nativeTask(t: CreateTaskInput, id = 0, focusCap = 120): NativeTask {
  const max_chunk = Math.min(90, focusCap);
  return {
    id, name:t.name, project:t.project_id, context:t.project_id ?? 0, duration:{pert:t.duration},
    duration_bounds:null, progress_done:0, priority:t.priority, release:t.release ?? 0,
    deadline:t.deadline === null ? null : { time:t.deadline, kind:t.deadline_kind === 'Hard' ? 'hard' : 'soft', tardiness_weight:t.priority },
    split:t.kind === 'Task' && t.fixed_start == null ? {preemptible:{ min_chunk:Math.min(max_chunk, 15, expectedPertMinutes(t.duration)), max_chunk, split_penalty:1 }} : 'non_preemptible',
    cognitive_load:t.cognitive_load, fixed_start:t.fixed_start ?? null, study_plan:null, locked:false,
    kind:t.kind.toLowerCase() as LowerActivity, protection:t.protection.toLowerCase() as LowerProtection,
  };
}

function settings(s: NativeSettings, patch: UpdateSettingsInput): NativeSettings {
  const target = patch.target_sleep_min ?? s.target_sleep_min;
  return {
    ...s,
    chronotype:patch.chronotype === undefined ? s.chronotype : patch.chronotype === 'balanced' ? 'default' : patch.chronotype,
    holistic_enabled:patch.holistic_24h ?? s.holistic_enabled,
    onboarding_completed:patch.onboarded ?? s.onboarding_completed,
    target_sleep_min:target,
    min_sleep_min:patch.min_sleep_min ?? Math.min(s.min_sleep_min, target),
    sustainable_focus_cap_min:patch.sustainable_focus_cap_min ?? s.sustainable_focus_cap_min,
    sustainable_caps:patch.sustainable_focus_cap_min !== undefined || s.sustainable_caps,
    ideal_deep_session_min:patch.ideal_deep_session_min ?? s.ideal_deep_session_min,
  };
}

export function desktopView(s: NativeState): WorkspaceState {
  const prefs = s.settings;
  const chronotype = prefs.chronotype === 'default' ? 'balanced' : prefs.chronotype;
  const byId = new Map([...s.tasks, ...s.generated_tasks].map(t => [t.id, t]));
  const progress = new Map(s.progress.map(p => [p.id, p]));
  const taskView = (t: NativeTask): Task => ({
    id:t.id, name:t.name, project_id:t.project, duration:duration(t),
    progress_done:progress.get(t.id)?.effort ?? t.progress_done, priority:t.priority, release:t.release,
    deadline:t.deadline?.time ?? null, deadline_kind:t.deadline?.kind === 'hard' ? 'Hard' : 'Soft',
    cognitive_load:t.cognitive_load, dependencies:s.dependencies.filter(d => d.to === t.id).map(d => d.from),
    kind:titleCase<ActivityKind>(t.kind), protection:titleCase<ProtectionTier>(t.protection),
    fixed_start:t.fixed_start, locked:t.locked, completed:progress.get(t.id)?.completed ?? false, study_plan_id:t.study_plan,
  });
  const calendar_blocks = s.calendar_blocks.map((window, id): CalendarBlock => {
    const label = s.calendar_labels.find(l => equalWindow(l.window, window));
    return { id, ...window, title:label?.title ?? 'Unavailable', kind:label?.kind ?? 'Blocked' };
  });
  const blocks: ScheduledBlock[] = calendar_blocks.map(b => ({
    ...b, id:`calendar-${b.id}`, task_id:null, protection:'Committed', project_id:null, cognitive_load:0,
    completed:b.end <= s.now_minute, progress_done:0, expected_duration:b.end - b.start,
  }));
  for (const entry of s.schedule.tasks) {
    const native = byId.get(entry.task_id);
    if (!native) continue;
    const task = taskView(native);
    for (const chunk of entry.chunks) {
      if (chunk.end <= chunk.start) continue;
      blocks.push({
        ...chunk, id:`task-${task.id}-${chunk.start}`, task_id:task.id, title:task.name, kind:task.kind,
        protection:task.protection, project_id:task.project_id, cognitive_load:task.cognitive_load,
        completed:task.completed, progress_done:task.progress_done, expected_duration:expectedPertMinutes(task.duration),
      });
    }
  }
  return {
    settings:{ onboarded:prefs.onboarding_completed, chronotype, holistic_24h:prefs.holistic_enabled,
      target_sleep_min:prefs.target_sleep_min, min_sleep_min:prefs.min_sleep_min,
      sustainable_focus_cap_min:prefs.sustainable_focus_cap_min, ideal_deep_session_min:prefs.ideal_deep_session_min,
      current_time:s.now_minute },
    projects:s.projects, tasks:s.tasks.map(taskView),
    recurrences:s.recurrences.map(r => ({
      id:r.id, name:r.template.name, kind:titleCase<ActivityKind>(r.template.kind),
      protection:titleCase<ProtectionTier>(r.template.protection), duration_min:expectedPertMinutes(duration(r.template)),
      cognitive_load:r.template.cognitive_load, window_start:r.window.start, window_end:r.window.end,
      rule:r.rule === 'daily' ? {type:'Daily'} : 'weekly' in r.rule ? {type:'Weekly', days_mask:r.rule.weekly.days_mask} :
        {type:'EveryNDays', interval:r.rule.every_n_days},
    })),
    study_plans:s.study_plans.map(({release: _release, ...p}) => p),
    calendar_blocks, schedule:blocks.sort((a,b) => a.start - b.start),
    physiology:{
      ...s.physiological_state, bias_factor:s.bias_factor,
      circadian_alertness:s.circadian_alertness,
      essential_protected:s.last_scheduled_at !== null && [...byId.values()]
        .filter(t => t.protection === 'essential' && (t.deadline?.time ?? Infinity) > s.now_minute)
        .every(t => progress.get(t.id)?.completed || blocks.some(b => b.task_id === t.id)),
      mean_productivity:s.mean_productivity,
    },
    last_scheduled_at:s.last_scheduled_at,
  };
}

async function mutate(command: string, args?: Record<string, unknown>): Promise<WorkspaceState> {
  await invoke(command, args);
  return desktopView(await snapshot());
}

export const desktop = {
  getWorkspaceState: async () => desktopView(await snapshot()),
  createProject: (name: string, color: string) => mutate('create_project', {name, color}),
  deleteProject: (id: number) => mutate('delete_project', {id}),
  createTask: async (input: CreateTaskInput) => {
    const s = await snapshot();
    return mutate('create_task', {task:nativeTask({...input, release:input.release ?? s.now_minute}, 0, s.settings.sustainable_focus_cap_min), prerequisites:prerequisites(input.dependencies)});
  },
  updateTask: async (input: UpdateTaskInput) => {
    const s = await snapshot();
    const t = s.tasks.find(task => task.id === input.id);
    if (!t) throw new Error('Unknown task');
    const deadline = input.deadline === undefined ? t.deadline?.time ?? null : input.deadline;
    const priority = input.priority ?? t.priority;
    const task: NativeTask = {
      ...t, name:input.name ?? t.name, priority,
      project:input.project_id === undefined ? t.project : input.project_id,
      context:input.project_id === undefined ? t.context : input.project_id ?? 0,
      duration:input.duration ? {pert:input.duration} : t.duration,
      progress_done:input.completed === undefined ? input.progress_done ?? t.progress_done : t.progress_done,
      release:input.release ?? t.release, cognitive_load:input.cognitive_load ?? t.cognitive_load,
      kind:input.kind === undefined ? t.kind : input.kind.toLowerCase() as LowerActivity,
      protection:input.protection === undefined ? t.protection : input.protection.toLowerCase() as LowerProtection,
      deadline:deadline === null ? null : {time:deadline,
        kind:input.deadline_kind ? input.deadline_kind === 'Hard' ? 'hard' : 'soft' : t.deadline?.kind ?? 'soft',
        tardiness_weight:input.priority ?? t.deadline?.tardiness_weight ?? priority},
      fixed_start:input.fixed_start === undefined ? t.fixed_start : input.fixed_start, locked:input.locked ?? t.locked,
    };
    if (task.kind !== 'task' || task.fixed_start !== null) task.split = 'non_preemptible';
    const existing = s.dependencies.filter(d => d.to === t.id).map(({to: _to,...d}) => d);
    return mutate('update_task', {task, prerequisites:input.dependencies?.map(id => existing.find(d => d.from === id) ?? prerequisites([id])[0]) ?? existing, completed:input.completed});
  },
  deleteTask: (id: number) => mutate('delete_task', {id}),
  createRecurrence: (input: CreateRecurrenceInput) => {
    const d = input.duration_min;
    const rule: NativeRule = input.rule.type === 'Daily' ? 'daily' : input.rule.type === 'Weekly' ?
      {weekly:{days_mask:input.rule.days_mask}} : {every_n_days:input.rule.interval};
    const template = nativeTask({...input, project_id:null, duration:{optimistic:d,likely:d,pessimistic:d},
      deadline:null, deadline_kind:'Hard', priority:1, dependencies:[]});
    return mutate('create_recurrence', {activity:{template, rule, window:{start:input.window_start,end:input.window_end}}});
  },
  deleteRecurrence: (id: number) => mutate('delete_recurrence', {id}),
  createStudyPlan: ({project_id: projectId, ...plan}: CreateStudyPlanInput) => mutate('create_study_plan', {plan:{id:0,...plan}, projectId}),
  deleteStudyPlan: (id: number) => mutate('delete_study_plan', {id}),
  updateSettings: async (input: UpdateSettingsInput) => mutate('update_settings', {
    settings:settings((await snapshot()).settings,input), nowMinute:input.current_time,
  }),
  addCalendarBlock: ({start,end,title,kind}: AddCalendarBlockInput) =>
    mutate('add_calendar_block', {window:{start,end},title,kind}),
  removeCalendarBlock: async (id: number) => {
    const window = (await snapshot()).calendar_blocks[id];
    if (!window) throw new Error('Unknown calendar block');
    return mutate('remove_calendar_block', {window});
  },
  runAutoSchedule: () => mutate('run_auto_schedule'),
  recordExecution: (input: ExecutionRecordInput) => mutate('record_execution', {
    intervals:[{task_id:input.task_id,start:input.start,end:input.end,effective_effort_done:input.effort_minutes,completed:input.completed}],
    overrun:!input.completed && input.overrun_minutes ? [input.task_id,input.overrun_minutes] : undefined,
  }),
  dynamicReplan: async (input: DynamicReplanInput) => {
    const s = await snapshot();
    if (input.kind === 'sudden_meeting') {
      const window = {start:input.start,end:input.end};
      return mutate('dynamic_replan', {nowMinute:s.now_minute,events:[{calendar_block_added:window}],meeting:{window,title:input.title,kind:'Meeting'}});
    }
    const d = input.duration_min;
    const task = nativeTask({...input, duration:{optimistic:d,likely:d,pessimistic:d}, release:s.now_minute,
      priority:5, deadline_kind:'Soft', dependencies:[],kind:'Task',protection:'Committed'}, s.next_id, s.settings.sustainable_focus_cap_min);
    return mutate('dynamic_replan', {nowMinute:s.now_minute,events:[{new_task:task}]});
  },
  getGapDispatch: async (): Promise<GapDispatchSuggestion | null> => invoke('get_gap_dispatch'),
  loadSampleWorkspace: async (overrides?: UpdateSettingsInput) => {
    const s = await snapshot();
    return desktopView(await invoke<NativeState>('load_sample_workspace', {settings:settings(s.settings,{...overrides,onboarded:overrides?.onboarded ?? true})}));
  },
  resetWorkspace: async () => desktopView(await invoke<NativeState>('reset_workspace')),
};
