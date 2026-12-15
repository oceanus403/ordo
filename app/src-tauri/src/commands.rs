// SPDX-License-Identifier: AGPL-3.0-only

use std::sync::{Arc, Mutex};

use ordo::{
    ExecutedInterval, Schedule, ScheduleEvent, Task, TaskId,
    model::{Minute, ProjectId, RecurringActivity, StudyPlan, StudyPlanId, TimeWindow},
};
use tauri::{Manager, State};

use crate::workspace::{
    CalendarLabel, GapSuggestion, Prerequisite, WorkspaceError, WorkspaceResult, WorkspaceSettings,
    WorkspaceState, WorkspaceStore,
};

pub type AppState = Arc<Mutex<WorkspaceStore>>;

async fn access<T: Send + 'static>(
    state: State<'_, AppState>,
    action: impl FnOnce(&mut WorkspaceStore) -> WorkspaceResult<T> + Send + 'static,
) -> WorkspaceResult<T> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let mut store = state
            .lock()
            .map_err(|_| WorkspaceError::invalid("workspace lock poisoned"))?;
        action(&mut store)
    })
    .await
    .map_err(|error| WorkspaceError::invalid(format!("workspace worker failed: {error}")))?
}

#[tauri::command]
pub async fn get_workspace_state(state: State<'_, AppState>) -> WorkspaceResult<WorkspaceState> {
    access(state, |store| Ok(store.workspace().state())).await
}

#[tauri::command]
pub async fn create_project(
    state: State<'_, AppState>,
    name: String,
    color: String,
) -> WorkspaceResult<ProjectId> {
    access(state, move |store| {
        store.edit(|workspace| workspace.create_colored_project(name, color))
    })
    .await
}

#[tauri::command]
pub async fn delete_project(state: State<'_, AppState>, id: ProjectId) -> WorkspaceResult<()> {
    access(state, move |store| {
        store.edit(|workspace| workspace.delete_project(id))
    })
    .await
}

#[tauri::command]
pub async fn create_task(
    state: State<'_, AppState>,
    task: Task,
    prerequisites: Vec<Prerequisite>,
) -> WorkspaceResult<TaskId> {
    access(state, move |store| {
        store.edit(|workspace| workspace.create_task(task, prerequisites))
    })
    .await
}

#[tauri::command]
pub async fn update_task(
    state: State<'_, AppState>,
    task: Task,
    prerequisites: Vec<Prerequisite>,
    completed: Option<bool>,
) -> WorkspaceResult<()> {
    access(state, move |store| {
        store.edit(|workspace| {
            let id = task.id;
            workspace.update_task(task, prerequisites)?;
            if let Some(completed) = completed {
                workspace.set_task_completion(id, completed)?;
            }
            Ok(())
        })
    })
    .await
}

#[tauri::command]
pub async fn delete_task(state: State<'_, AppState>, id: TaskId) -> WorkspaceResult<()> {
    access(state, move |store| {
        store.edit(|workspace| workspace.delete_task(id))
    })
    .await
}

#[tauri::command]
pub async fn create_recurrence(
    state: State<'_, AppState>,
    activity: RecurringActivity,
) -> WorkspaceResult<usize> {
    access(state, move |store| {
        store.edit(|workspace| workspace.create_recurrence(activity))
    })
    .await
}

#[tauri::command]
pub async fn delete_recurrence(state: State<'_, AppState>, id: usize) -> WorkspaceResult<()> {
    access(state, move |store| {
        store.edit(|workspace| workspace.delete_recurrence(id))
    })
    .await
}

#[tauri::command]
pub async fn create_study_plan(
    state: State<'_, AppState>,
    plan: StudyPlan,
    project_id: Option<ProjectId>,
) -> WorkspaceResult<StudyPlanId> {
    access(state, move |store| {
        store.edit(|workspace| workspace.create_project_study_plan(plan, project_id))
    })
    .await
}

#[tauri::command]
pub async fn delete_study_plan(state: State<'_, AppState>, id: StudyPlanId) -> WorkspaceResult<()> {
    access(state, move |store| {
        store.edit(|workspace| workspace.delete_study_plan(id))
    })
    .await
}

#[tauri::command]
pub async fn update_settings(
    state: State<'_, AppState>,
    settings: WorkspaceSettings,
    now_minute: Option<Minute>,
) -> WorkspaceResult<()> {
    access(state, move |store| {
        store.edit(|workspace| {
            workspace.update_settings(settings)?;
            if let Some(now_minute) = now_minute {
                workspace.advance_clock(now_minute)?;
            }
            Ok(())
        })
    })
    .await
}

#[tauri::command]
pub async fn add_calendar_block(
    state: State<'_, AppState>,
    window: TimeWindow,
    title: String,
    kind: String,
) -> WorkspaceResult<()> {
    access(state, move |store| {
        store.edit(|workspace| {
            workspace.add_calendar_block(window)?;
            workspace.label_calendar_block(CalendarLabel {
                window,
                title,
                kind,
            })
        })
    })
    .await
}

#[tauri::command]
pub async fn remove_calendar_block(
    state: State<'_, AppState>,
    window: TimeWindow,
) -> WorkspaceResult<()> {
    access(state, move |store| {
        store.edit(|workspace| workspace.remove_calendar_block(window))
    })
    .await
}

#[tauri::command]
pub async fn run_auto_schedule(state: State<'_, AppState>) -> WorkspaceResult<Schedule> {
    access(state, |store| {
        store.edit(|workspace| workspace.run_auto_schedule())
    })
    .await
}

#[tauri::command]
pub async fn record_execution(
    state: State<'_, AppState>,
    intervals: Vec<ExecutedInterval>,
    overrun: Option<(TaskId, Minute)>,
) -> WorkspaceResult<()> {
    access(state, move |store| {
        store.edit(|workspace| {
            workspace.record_execution(intervals)?;
            if let Some((task_id, extra)) = overrun {
                workspace.record_overrun(task_id, extra)?;
            }
            Ok(())
        })
    })
    .await
}

#[tauri::command]
pub async fn dynamic_replan(
    state: State<'_, AppState>,
    now_minute: Minute,
    events: Vec<ScheduleEvent>,
    meeting: Option<CalendarLabel>,
) -> WorkspaceResult<Schedule> {
    access(state, move |store| {
        store
            .edit(|workspace| {
                let result = workspace.dynamic_replan(now_minute, events)?;
                if let Some(meeting) = meeting {
                    workspace.label_calendar_block(meeting)?;
                }
                Ok(result)
            })?
            .map_err(WorkspaceError::from)
    })
    .await
}

#[tauri::command]
pub async fn get_gap_dispatch(
    state: State<'_, AppState>,
) -> WorkspaceResult<Option<GapSuggestion>> {
    access(state, |store| Ok(store.workspace().gap_suggestion())).await
}

#[tauri::command]
pub async fn load_sample_workspace(
    state: State<'_, AppState>,
    settings: Option<WorkspaceSettings>,
) -> WorkspaceResult<WorkspaceState> {
    access(state, |store| {
        store.edit(|workspace| {
            workspace.load_sample_with_settings(settings)?;
            Ok(workspace.state())
        })
    })
    .await
}

#[tauri::command]
pub async fn reset_workspace(state: State<'_, AppState>) -> WorkspaceResult<WorkspaceState> {
    access(state, |store| {
        store.edit(|workspace| {
            workspace.reset_workspace();
            Ok(workspace.state())
        })
    })
    .await
}

pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let store = WorkspaceStore::open(app.path().app_local_data_dir()?)?;
            app.manage(Arc::new(Mutex::new(store)));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_workspace_state,
            create_project,
            delete_project,
            create_task,
            update_task,
            delete_task,
            create_recurrence,
            delete_recurrence,
            create_study_plan,
            delete_study_plan,
            update_settings,
            add_calendar_block,
            remove_calendar_block,
            run_auto_schedule,
            record_execution,
            dynamic_replan,
            get_gap_dispatch,
            load_sample_workspace,
            reset_workspace,
        ])
        .run(tauri::generate_context!())
        .expect("failed to run the Ordo desktop backend");
}
