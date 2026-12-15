// SPDX-License-Identifier: AGPL-3.0-only

import { isTauri } from '@tauri-apps/api/core';
import { desktop } from './desktop';
import { mockEngine } from './mockEngine';

type WorkspaceApi = typeof desktop;

export const api: WorkspaceApi = isTauri()
  ? desktop
  : {
      ...mockEngine,
      getWorkspaceState: async () => mockEngine.getWorkspaceState(),
      createProject: async (...args) => mockEngine.createProject(...args),
      deleteProject: async (...args) => mockEngine.deleteProject(...args),
      createTask: async (...args) => mockEngine.createTask(...args),
      updateTask: async (...args) => mockEngine.updateTask(...args),
      deleteTask: async (...args) => mockEngine.deleteTask(...args),
      createRecurrence: async (...args) => mockEngine.createRecurrence(...args),
      deleteRecurrence: async (...args) => mockEngine.deleteRecurrence(...args),
      createStudyPlan: async (...args) => mockEngine.createStudyPlan(...args),
      deleteStudyPlan: async (...args) => mockEngine.deleteStudyPlan(...args),
      updateSettings: async (...args) => mockEngine.updateSettings(...args),
      addCalendarBlock: async (...args) => mockEngine.addCalendarBlock(...args),
      removeCalendarBlock: async (...args) => mockEngine.removeCalendarBlock(...args),
      runAutoSchedule: async () => mockEngine.runAutoSchedule(),
      recordExecution: async (...args) => mockEngine.recordExecution(...args),
      dynamicReplan: async (...args) => mockEngine.dynamicReplan(...args),
      getGapDispatch: async () => mockEngine.getGapDispatch(),
      loadSampleWorkspace: async (...args) => mockEngine.loadSampleWorkspace(...args),
      resetWorkspace: async () => mockEngine.resetWorkspace(),
    };
