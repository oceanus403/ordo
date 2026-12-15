// SPDX-License-Identifier: AGPL-3.0-only

export type Minute = number;

export type Chronotype = 'early_bird' | 'balanced' | 'night_owl';

export type ActivityKind =
  | 'Task'
  | 'Sleep'
  | 'Meal'
  | 'Recovery'
  | 'Routine'
  | 'Discretionary';

export type ProtectionTier =
  | 'Essential'
  | 'Committed'
  | 'Flexible'
  | 'Discretionary';

export type DeadlineKind = 'Hard' | 'Soft';

export interface PertDuration {
  optimistic: Minute;
  likely: Minute;
  pessimistic: Minute;
}

export interface Project {
  id: number;
  name: string;
  color: string;
}

export interface Task {
  id: number;
  name: string;
  project_id: number | null;
  duration: PertDuration;
  progress_done: Minute;
  priority: number;
  release: Minute;
  deadline: Minute | null;
  deadline_kind: DeadlineKind;
  cognitive_load: number;
  dependencies: number[];
  kind: ActivityKind;
  protection: ProtectionTier;
  fixed_start: Minute | null;
  locked: boolean;
  completed: boolean;
  study_plan_id: number | null;
}

export interface CreateTaskInput {
  name: string;
  project_id: number | null;
  duration: PertDuration;
  priority: number;
  release?: Minute;
  deadline: Minute | null;
  deadline_kind: DeadlineKind;
  cognitive_load: number;
  dependencies: number[];
  kind: ActivityKind;
  protection: ProtectionTier;
  fixed_start?: Minute | null;
}

export interface UpdateTaskInput {
  id: number;
  name?: string;
  project_id?: number | null;
  duration?: PertDuration;
  progress_done?: Minute;
  priority?: number;
  release?: Minute;
  deadline?: Minute | null;
  deadline_kind?: DeadlineKind;
  cognitive_load?: number;
  dependencies?: number[];
  kind?: ActivityKind;
  protection?: ProtectionTier;
  fixed_start?: Minute | null;
  locked?: boolean;
  completed?: boolean;
}

export type RecurrenceRule =
  | { type: 'Daily' }
  | { type: 'Weekly'; days_mask: number }
  | { type: 'EveryNDays'; interval: number };

export interface RecurringActivity {
  id: number;
  name: string;
  kind: ActivityKind;
  protection: ProtectionTier;
  duration_min: Minute;
  cognitive_load: number;
  rule: RecurrenceRule;
  window_start: Minute;
  window_end: Minute;
}

export interface CreateRecurrenceInput {
  name: string;
  kind: ActivityKind;
  protection: ProtectionTier;
  duration_min: Minute;
  cognitive_load: number;
  rule: RecurrenceRule;
  window_start: Minute;
  window_end: Minute;
}

export interface StudyPlan {
  id: number;
  name: string;
  project_id: number | null;
  target_deadline: Minute;
  session_count: number;
  session_duration: Minute;
  min_spacing: Minute;
  max_spacing: Minute;
  ideal_spacing_minutes: Minute[];
}

export interface CreateStudyPlanInput {
  name: string;
  project_id: number | null;
  target_deadline: Minute;
  session_count: number;
  session_duration: Minute;
  min_spacing: Minute;
  max_spacing: Minute;
  ideal_spacing_minutes: Minute[];
}

export interface CalendarBlock {
  id: number;
  title: string;
  start: Minute;
  end: Minute;
  kind: 'Meeting' | 'Blocked';
}

export interface AddCalendarBlockInput {
  title: string;
  start: Minute;
  end: Minute;
  kind: 'Meeting' | 'Blocked';
}

export interface ScheduledBlock {
  id: string;
  task_id: number | null;
  title: string;
  start: Minute;
  end: Minute;
  kind: ActivityKind | 'Meeting' | 'Blocked';
  protection: ProtectionTier;
  project_id: number | null;
  cognitive_load: number;
  completed: boolean;
  progress_done: Minute;
  expected_duration: Minute;
}

export interface PhysiologyStatus {
  sleep_debt_min: number;
  circadian_alertness: number;
  circadian_shift_min: number;
  acute_fatigue: number;
  minutes_since_meal: number;
  bias_factor: number;
  essential_protected: boolean;
  mean_productivity: number;
}

export interface WorkspaceSettings {
  onboarded: boolean;
  chronotype: Chronotype;
  target_sleep_min: Minute;
  min_sleep_min: Minute;
  holistic_24h: boolean;
  sustainable_focus_cap_min: Minute;
  ideal_deep_session_min: Minute;
  current_time: Minute;
}

export interface UpdateSettingsInput {
  onboarded?: boolean;
  chronotype?: Chronotype;
  target_sleep_min?: Minute;
  min_sleep_min?: Minute;
  holistic_24h?: boolean;
  sustainable_focus_cap_min?: Minute;
  ideal_deep_session_min?: Minute;
  current_time?: Minute;
}

export interface ExecutionRecordInput {
  task_id: number;
  start: Minute;
  end: Minute;
  effort_minutes: Minute;
  completed: boolean;
  overrun_minutes?: Minute;
}

export type DynamicReplanInput =
  | {
      kind: 'urgent_task';
      name: string;
      duration_min: Minute;
      deadline: Minute;
      project_id: number | null;
      cognitive_load: number;
    }
  | {
      kind: 'sudden_meeting';
      title: string;
      start: Minute;
      end: Minute;
    };

export interface GapDispatchSuggestion {
  task_id: number;
  task_name: string;
  project_id: number | null;
  recommended_start: Minute;
  recommended_end: Minute;
  duration_min: Minute;
  cognitive_load: number;
  fit_score: number;
  reason: string;
}

export interface WorkspaceState {
  settings: WorkspaceSettings;
  projects: Project[];
  tasks: Task[];
  recurrences: RecurringActivity[];
  study_plans: StudyPlan[];
  calendar_blocks: CalendarBlock[];
  schedule: ScheduledBlock[];
  physiology: PhysiologyStatus;
  last_scheduled_at: string | Minute | null;
}
