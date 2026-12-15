// SPDX-License-Identifier: AGPL-3.0-only

import { api } from './api';
import type {
  AddCalendarBlockInput,
  CreateRecurrenceInput,
  CreateStudyPlanInput,
  CreateTaskInput,
  DynamicReplanInput,
  ExecutionRecordInput,
  GapDispatchSuggestion,
  ScheduledBlock,
  UpdateSettingsInput,
  UpdateTaskInput,
  WorkspaceSettings,
  WorkspaceState,
} from './types';

export type NavView = 'today' | 'calendar' | 'tasks' | 'routines' | 'settings';

function errorMessage(error: unknown): string {
  if (typeof error === 'string') return error;
  if (error && typeof error === 'object' && 'message' in error && typeof error.message === 'string') {
    return error.message;
  }
  return 'Unable to update the workspace.';
}

class WorkspaceStore {
  workspace = $state<WorkspaceState | null>(null);
  gapDispatch = $state<GapDispatchSuggestion | null>(null);
  activeView = $state<NavView>('today');
  editTaskRequest = $state<{ id?: number } | null>(null);
  reviewingReplan = $state(false);
  busy = $state(false);
  notice = $state<string | null>(null);
  inspectedBlock = $state<ScheduledBlock | null>(null);
  showOnboarding = $state(false);

  private noticeTimer: ReturnType<typeof setTimeout> | null = null;

  projectsById = $derived(
    new Map((this.workspace?.projects ?? []).map((p) => [p.id, p])),
  );

  tasksById = $derived(
    new Map((this.workspace?.tasks ?? []).map((t) => [t.id, t])),
  );

  pendingTaskCount = $derived(
    (this.workspace?.tasks ?? []).filter((t) => !t.completed).length,
  );

  async init(): Promise<void> {
    this.busy = true;
    try {
      const state = await api.getWorkspaceState();
      this.workspace = state;
      this.showOnboarding = !state.settings.onboarded;
      this.gapDispatch = await api.getGapDispatch();
    } catch (error) {
      this.flash(errorMessage(error));
    } finally {
      this.busy = false;
    }
  }

  private async commit(
    action: () => Promise<WorkspaceState>,
    message?: string,
  ): Promise<boolean> {
    this.busy = true;
    try {
      this.workspace = await action();
      this.gapDispatch = await api.getGapDispatch();
      if (this.inspectedBlock) {
        const refreshed = this.workspace.schedule.find(
          (b) => b.id === this.inspectedBlock?.id,
        );
        this.inspectedBlock = refreshed ?? null;
      }
      if (message) this.flash(message);
      return true;
    } catch (error) {
      this.flash(errorMessage(error));
      return false;
    } finally {
      this.busy = false;
    }
  }

  flash(message: string): void {
    this.notice = message;
    if (this.noticeTimer) clearTimeout(this.noticeTimer);
    this.noticeTimer = setTimeout(() => {
      this.notice = null;
    }, 3200);
  }

  setView(view: NavView): void {
    this.activeView = view;
  }

  inspectBlock(block: ScheduledBlock | null): void {
    this.inspectedBlock = block;
  }

  openOnboarding(): void {
    this.showOnboarding = true;
  }

  closeOnboarding(): void {
    this.showOnboarding = false;
  }

  async completeOnboarding(
    settings: Partial<WorkspaceSettings>,
    loadSample: boolean,
  ): Promise<void> {
    const saved = loadSample
      ? await this.commit(
        () => api.loadSampleWorkspace({ ...settings, onboarded: true }),
        'Sample week scheduled',
      )
      : await this.commit(
        () => api.updateSettings({ ...settings, onboarded: true }),
        'Preferences saved',
      );
    if (saved) this.showOnboarding = false;
  }

  async createProject(name: string, color: string): Promise<void> {
    await this.commit(() => api.createProject(name, color), 'Project added');
  }

  async deleteProject(id: number): Promise<void> {
    await this.commit(() => api.deleteProject(id), 'Project removed');
  }

  async createTask(input: CreateTaskInput): Promise<void> {
    await this.commit(() => api.createTask(input), 'Task scheduled');
  }

  async updateTask(input: UpdateTaskInput): Promise<void> {
    await this.commit(() => api.updateTask(input), 'Task updated');
  }

  async deleteTask(id: number): Promise<void> {
    await this.commit(() => api.deleteTask(id), 'Task deleted');
  }

  async createRecurrence(input: CreateRecurrenceInput): Promise<void> {
    await this.commit(() => api.createRecurrence(input), 'Routine added');
  }

  async deleteRecurrence(id: number): Promise<void> {
    await this.commit(() => api.deleteRecurrence(id), 'Routine removed');
  }

  async createStudyPlan(input: CreateStudyPlanInput): Promise<void> {
    await this.commit(() => api.createStudyPlan(input), 'Study plan materialized');
  }

  async deleteStudyPlan(id: number): Promise<void> {
    await this.commit(() => api.deleteStudyPlan(id), 'Study plan removed');
  }

  async updateSettings(input: UpdateSettingsInput): Promise<void> {
    await this.commit(() => api.updateSettings(input), 'Settings applied');
  }

  async addCalendarBlock(input: AddCalendarBlockInput): Promise<void> {
    await this.commit(() => api.addCalendarBlock(input), 'Calendar block added');
  }

  async removeCalendarBlock(id: number): Promise<void> {
    await this.commit(() => api.removeCalendarBlock(id), 'Calendar block removed');
  }

  async runAutoSchedule(): Promise<void> {
    if (this.reviewingReplan) return;
    await this.commit(() => api.runAutoSchedule(), 'Schedule recomputed');
  }

  async recordExecution(input: ExecutionRecordInput): Promise<void> {
    await this.commit(
      () => api.recordExecution(input),
      input.completed ? 'Session completed' : 'Progress logged',
    );
  }

  async dynamicReplan(input: DynamicReplanInput): Promise<void> {
    if (!await this.commit(() => api.dynamicReplan(input), 'Schedule replanned')) {
      await this.init();
    }
  }

  async loadSampleWorkspace(): Promise<void> {
    await this.commit(() => api.loadSampleWorkspace({ onboarded: true }), 'Sample week loaded');
  }

  async resetWorkspace(): Promise<void> {
    if (await this.commit(() => api.resetWorkspace(), 'Workspace reset')) {
      this.showOnboarding = true;
    }
  }
}

export const store = new WorkspaceStore();
