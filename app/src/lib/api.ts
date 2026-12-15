// SPDX-License-Identifier: AGPL-3.0-only

import { invoke } from '@tauri-apps/api/core';
import { mockEngine } from './mockEngine';
import type {
  AddCalendarBlockInput,
  CreateRecurrenceInput,
  CreateStudyPlanInput,
  CreateTaskInput,
  DynamicReplanInput,
  ExecutionRecordInput,
  GapDispatchSuggestion,
  UpdateSettingsInput,
  UpdateTaskInput,
  WorkspaceSettings,
  WorkspaceState,
} from './types';

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
  }
}

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && Boolean(window.__TAURI_INTERNALS__);
}

async function callCommand<T>(
  command: string,
  args: Record<string, unknown> | undefined,
  fallback: () => T,
): Promise<T> {
  if (isTauriRuntime()) {
    return invoke<T>(command, args);
  }
  return fallback();
}

export const api = {
  getWorkspaceState(): Promise<WorkspaceState> {
    return callCommand('get_workspace_state', undefined, () => mockEngine.getWorkspaceState());
  },

  createProject(name: string, color: string): Promise<WorkspaceState> {
    return callCommand('create_project', { name, color }, () =>
      mockEngine.createProject(name, color),
    );
  },

  deleteProject(id: number): Promise<WorkspaceState> {
    return callCommand('delete_project', { id }, () => mockEngine.deleteProject(id));
  },

  createTask(input: CreateTaskInput): Promise<WorkspaceState> {
    return callCommand('create_task', { input }, () => mockEngine.createTask(input));
  },

  updateTask(input: UpdateTaskInput): Promise<WorkspaceState> {
    return callCommand('update_task', { input }, () => mockEngine.updateTask(input));
  },

  deleteTask(id: number): Promise<WorkspaceState> {
    return callCommand('delete_task', { id }, () => mockEngine.deleteTask(id));
  },

  createRecurrence(input: CreateRecurrenceInput): Promise<WorkspaceState> {
    return callCommand('create_recurrence', { input }, () => mockEngine.createRecurrence(input));
  },

  deleteRecurrence(id: number): Promise<WorkspaceState> {
    return callCommand('delete_recurrence', { id }, () => mockEngine.deleteRecurrence(id));
  },

  createStudyPlan(input: CreateStudyPlanInput): Promise<WorkspaceState> {
    return callCommand('create_study_plan', { input }, () => mockEngine.createStudyPlan(input));
  },

  deleteStudyPlan(id: number): Promise<WorkspaceState> {
    return callCommand('delete_study_plan', { id }, () => mockEngine.deleteStudyPlan(id));
  },

  updateSettings(input: UpdateSettingsInput): Promise<WorkspaceState> {
    return callCommand('update_settings', { input }, () => mockEngine.updateSettings(input));
  },

  addCalendarBlock(input: AddCalendarBlockInput): Promise<WorkspaceState> {
    return callCommand('add_calendar_block', { input }, () => mockEngine.addCalendarBlock(input));
  },

  removeCalendarBlock(id: number): Promise<WorkspaceState> {
    return callCommand('remove_calendar_block', { id }, () => mockEngine.removeCalendarBlock(id));
  },

  runAutoSchedule(): Promise<WorkspaceState> {
    return callCommand('run_auto_schedule', undefined, () => mockEngine.runAutoSchedule());
  },

  recordExecution(input: ExecutionRecordInput): Promise<WorkspaceState> {
    return callCommand('record_execution', { input }, () => mockEngine.recordExecution(input));
  },

  dynamicReplan(input: DynamicReplanInput): Promise<WorkspaceState> {
    return callCommand('dynamic_replan', { input }, () => mockEngine.dynamicReplan(input));
  },

  getGapDispatch(): Promise<GapDispatchSuggestion | null> {
    return callCommand('get_gap_dispatch', undefined, () => mockEngine.getGapDispatch());
  },

  loadSampleWorkspace(overrides?: Partial<WorkspaceSettings>): Promise<WorkspaceState> {
    return callCommand('load_sample_workspace', overrides ? { overrides } : undefined, () =>
      mockEngine.loadSampleWorkspace(overrides),
    );
  },

  resetWorkspace(): Promise<WorkspaceState> {
    return callCommand('reset_workspace', undefined, () => mockEngine.resetWorkspace());
  },
};
