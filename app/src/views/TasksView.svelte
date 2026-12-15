<script lang="ts">
  // SPDX-License-Identifier: AGPL-3.0-only
  import { store } from '../lib/store.svelte';
  import {
    DAY_NAMES,
    dayOf,
    expectedPertMinutes,
    formatClock,
    formatDayTime,
    formatDuration,
    makeMinute,
    minuteOfDay,
  } from '../lib/time';
  import type {
    ActivityKind,
    DeadlineKind,
    ProtectionTier,
    Task,
  } from '../lib/types';
  import Icon from '../components/Icon.svelte';

  const ws = $derived(store.workspace);

  const PROJECT_SWATCHES = ['#1d4e56', '#8c3b28', '#364173', '#3f5728', '#6b335c', '#7a5219'];
  const ACTIVITY_KINDS: ActivityKind[] = [
    'Task',
    'Sleep',
    'Meal',
    'Recovery',
    'Routine',
    'Discretionary',
  ];
  const PROTECTION_TIERS: ProtectionTier[] = [
    'Essential',
    'Committed',
    'Flexible',
    'Discretionary',
  ];

  let selectedProjectId = $state<number | 'all'>('all');
  let newProjectName = $state('');
  let newProjectColor = $state(PROJECT_SWATCHES[0]);

  // Task editor modal state
  let showEditor = $state(false);
  let editingTaskId = $state<number | null>(null);
  let taskName = $state('');
  let taskProjectId = $state<number | null>(null);
  let pertOpt = $state(45);
  let pertLikely = $state(60);
  let pertPess = $state(90);
  let hasDeadline = $state(true);
  let deadlineDay = $state(2);
  let deadlineTime = $state('17:00');
  let deadlineKind = $state<DeadlineKind>('Hard');
  let priority = $state(4);
  let cognitiveLoadPct = $state(75);
  let dependencies = $state<number[]>([]);
  let kind = $state<ActivityKind>('Task');
  let protection = $state<ProtectionTier>('Flexible');

  const filteredTasks = $derived.by(() => {
    const list = ws?.tasks ?? [];
    if (selectedProjectId === 'all') return list;
    return list.filter((t) => t.project_id === selectedProjectId);
  });

  function openNewTask() {
    editingTaskId = null;
    taskName = '';
    taskProjectId = selectedProjectId === 'all' ? (ws?.projects[0]?.id ?? null) : selectedProjectId;
    pertOpt = 45;
    pertLikely = 60;
    pertPess = 90;
    hasDeadline = true;
    deadlineDay = 2;
    deadlineTime = '17:00';
    deadlineKind = 'Hard';
    priority = 4;
    cognitiveLoadPct = 75;
    dependencies = [];
    kind = 'Task';
    protection = 'Flexible';
    showEditor = true;
  }

  function openEditTask(task: Task) {
    editingTaskId = task.id;
    taskName = task.name;
    taskProjectId = task.project_id;
    pertOpt = task.duration.optimistic;
    pertLikely = task.duration.likely;
    pertPess = task.duration.pessimistic;
    hasDeadline = task.deadline !== null;
    deadlineDay = task.deadline !== null ? dayOf(task.deadline) : 2;
    deadlineTime = task.deadline !== null ? formatClock(minuteOfDay(task.deadline)) : '17:00';
    deadlineKind = task.deadline_kind;
    priority = task.priority;
    cognitiveLoadPct = Math.round(task.cognitive_load * 100);
    dependencies = [...task.dependencies];
    kind = task.kind;
    protection = task.protection;
    showEditor = true;
  }

  $effect(() => {
    const request = store.editTaskRequest;
    if (!request) return;
    const task = request.id === undefined ? undefined : store.tasksById.get(request.id);
    if (task) openEditTask(task);
    else if (request.id === undefined) openNewTask();
    store.editTaskRequest = null;
  });

  function toggleDependency(depId: number) {
    if (dependencies.includes(depId)) {
      dependencies = dependencies.filter((d) => d !== depId);
    } else {
      dependencies = [...dependencies, depId];
    }
  }

  async function saveTask(event: SubmitEvent) {
    event.preventDefault();
    if (!taskName.trim()) return;

    const opt = Math.max(5, Math.min(pertOpt, pertLikely));
    const likely = Math.max(opt, pertLikely);
    const pess = Math.max(likely, pertPess);
    const deadline = hasDeadline ? makeMinute(deadlineDay, deadlineTime) : null;

    if (editingTaskId === null) {
      await store.createTask({
        name: taskName.trim(),
        project_id: taskProjectId,
        duration: { optimistic: opt, likely, pessimistic: pess },
        priority,
        deadline,
        deadline_kind: deadlineKind,
        cognitive_load: cognitiveLoadPct / 100,
        dependencies,
        kind,
        protection,
      });
    } else {
      await store.updateTask({
        id: editingTaskId,
        name: taskName.trim(),
        project_id: taskProjectId,
        duration: { optimistic: opt, likely, pessimistic: pess },
        priority,
        deadline,
        deadline_kind: deadlineKind,
        cognitive_load: cognitiveLoadPct / 100,
        dependencies,
        kind,
        protection,
      });
    }
    showEditor = false;
  }

  async function addProject(event: SubmitEvent) {
    event.preventDefault();
    if (!newProjectName.trim()) return;
    await store.createProject(newProjectName.trim(), newProjectColor);
    newProjectName = '';
  }

  async function toggleComplete(task: Task) {
    const expected = expectedPertMinutes(task.duration);
    await store.updateTask({
      id: task.id,
      completed: !task.completed,
      progress_done: !task.completed ? expected : 0,
    });
  }
</script>

{#if ws}
  <div class="space-y-6">
    <!-- Header -->
    <div class="flex flex-wrap items-end justify-between gap-4 border-b border-line pb-4">
      <div>
        <p class="font-mono text-xs text-ink-3">
          {ws.tasks.filter((t) => !t.completed).length} active · {ws.tasks.filter((t) => t.completed).length} done
        </p>
        <h1 class="page-title">
          Tasks &amp; Projects
        </h1>
      </div>
      <button
        type="button"
        onclick={openNewTask}
        class="button primary"
      >
        <Icon name="plus" size={16} />
        New Task
      </button>
    </div>

    <div class="grid grid-cols-1 gap-6 lg:grid-cols-12">
      <!-- Project Sidebar -->
      <aside aria-label="Projects" class="space-y-4 lg:col-span-4 xl:col-span-3">
        <div class="lg:border-r lg:border-line lg:pr-4">
          <h2 class="font-mono text-xs font-semibold text-ink-3">
            Projects
          </h2>

          <ul class="mt-3 space-y-1">
            <li>
              <button
                type="button"
                onclick={() => (selectedProjectId = 'all')}
                class="flex w-full items-center justify-between rounded-lg px-2.5 py-2 text-sm font-medium {selectedProjectId ===
                'all'
                  ? 'bg-accent-soft text-accent'
                  : 'text-ink-2 hover:bg-muted hover:text-ink'}"
              >
                <span>All Projects</span>
                <span class="font-mono text-xs tabular-nums">{ws.tasks.length}</span>
              </button>
            </li>
            {#each ws.projects as proj (proj.id)}
              {@const count = ws.tasks.filter((t) => t.project_id === proj.id).length}
              <li class="flex items-center gap-1">
                <button
                  type="button"
                  onclick={() => (selectedProjectId = proj.id)}
                  class="flex min-w-0 flex-1 items-center justify-between rounded-lg px-2.5 py-2 text-sm font-medium {selectedProjectId ===
                  proj.id
                    ? 'bg-accent-soft text-accent'
                    : 'text-ink-2 hover:bg-muted hover:text-ink'}"
                >
                  <span class="flex min-w-0 items-center gap-2">
                    <span
                      class="h-2.5 w-2.5 shrink-0 rounded-full"
                      style:background-color={proj.color}
                      aria-hidden="true"
                    ></span>
                    <span class="truncate">{proj.name}</span>
                  </span>
                  <span class="font-mono text-xs tabular-nums">{count}</span>
                </button>
                <button
                  type="button"
                  onclick={() => {
                    if (selectedProjectId === proj.id) selectedProjectId = 'all';
                    store.deleteProject(proj.id);
                  }}
                  class="rounded p-1.5 text-ink-3 hover:bg-danger-soft hover:text-danger"
                  aria-label={`Delete project ${proj.name}`}
                >
                  <Icon name="trash" size={14} />
                </button>
              </li>
            {/each}
          </ul>

          <form onsubmit={addProject} class="mt-4 space-y-2.5 border-t border-line pt-4">
            <label for="new-project-name" class="block text-xs font-medium text-ink-2">
              Add Project
            </label>
            <input
              id="new-project-name"
              type="text"
              placeholder="Project name"
              bind:value={newProjectName}
              class="w-full rounded-lg border border-line-strong bg-surface px-2.5 py-1.5 text-sm text-ink"
            />
            <div class="flex items-center justify-between gap-2">
              <div class="flex items-center gap-1.5" role="group" aria-label="Project color">
                {#each PROJECT_SWATCHES as color}
                  <button
                    type="button"
                    onclick={() => (newProjectColor = color)}
                    aria-label={`Select color ${color}`}
                    aria-pressed={newProjectColor === color}
                    class="h-5 w-5 rounded-full border-2 {newProjectColor === color
                      ? 'border-ink scale-110'
                      : 'border-transparent'}"
                    style:background-color={color}
                  ></button>
                {/each}
              </div>
              <button
                type="submit"
                disabled={store.busy || !newProjectName.trim()}
                class="button primary"
              >
                Add
              </button>
            </div>
          </form>
        </div>
      </aside>

      <div class="overflow-x-auto lg:col-span-8 xl:col-span-9">
        <table class="w-full min-w-[660px] text-left">
          <thead class="border-y border-line text-xs text-ink-3"><tr>
            {#each ['Task', 'PERT', 'Deadline', 'Load', 'Protection', 'Dependencies', 'Slack', 'Actions'] as column}
              <th scope="col" class="px-2 py-2 font-normal" class:text-right={column === 'PERT'}><span class:sr-only={column === 'Actions'}>{column}</span></th>
            {/each}
          </tr></thead>
          <tbody class="divide-y divide-line border-b border-line">
          {#each filteredTasks as task (task.id)}
            {@const est = expectedPertMinutes(task.duration)}
            {@const max = Math.max(120, task.duration.pessimistic)}
            {@const plannedEnd = Math.max(ws.settings.current_time, ...ws.schedule.filter((b) => b.task_id === task.id).map((b) => b.end))}
            {@const slack = task.deadline === null || task.completed ? null : task.deadline-plannedEnd}
            <tr class="hover:bg-muted">
              <td class="px-2 py-2">
                <div class="flex min-w-40 items-center gap-2">
                  <input type="checkbox" checked={task.completed} onchange={() => toggleComplete(task)} aria-label={'Complete '+task.name} class="accent-accent" />
                  <div><button type="button" class="text-left font-medium hover:underline" onclick={() => openEditTask(task)}>{task.name}</button>
                    <p class="text-xs text-ink-3">{task.project_id === null ? 'No project' : store.projectsById.get(task.project_id)?.name ?? 'No project'}{task.progress_done ? ' · '+formatDuration(task.progress_done)+' logged' : ''}</p></div>
                </div>
              </td>
              <td class="px-2 text-right">
                <span class="whitespace-nowrap font-medium">{est} min</span>
                <div class="relative ml-auto mt-1.5 h-0.5 w-12 bg-line" aria-hidden="true">
                  <span class="absolute h-0.5 bg-quiet" style:left={task.duration.optimistic/max*100+'%'} style:width={(task.duration.pessimistic-task.duration.optimistic)/max*100+'%'}></span>
                  <span class="absolute -top-0.5 h-1.5 w-px bg-ink" style:left={est/max*100+'%'}></span>
                </div>
              </td>
              <td class="whitespace-nowrap px-2 text-xs" class:text-danger={slack !== null && slack < 0}>{task.deadline === null ? '—' : formatDayTime(task.deadline)}</td>
              <td class="px-2 text-xs text-ink-3">{Math.round(task.cognitive_load*100)}%</td>
              <td class="whitespace-nowrap px-2 text-xs"><span aria-hidden="true">{task.protection === 'Flexible' || task.protection === 'Discretionary' ? '◦' : '•'}</span> {task.protection}</td>
              <td class="px-2 text-xs text-ink-3">{task.dependencies.map((id) => store.tasksById.get(id)?.name ?? '#'+id).join(', ') || '—'}</td>
              <td class="whitespace-nowrap px-2 text-xs" class:text-danger={slack !== null && slack < 0}>{slack === null ? '—' : (slack < 0 ? '−' : '')+formatDuration(Math.abs(slack))}</td>
              <td class="px-2"><button type="button" class="flex size-[30px] items-center justify-center rounded-md text-ink-3 hover:bg-hover" aria-label={'Delete '+task.name} onclick={() => store.deleteTask(task.id)}><Icon name="trash" size={14} /></button></td>
            </tr>
          {:else}
            <tr><td colspan="8" class="py-5 text-ink-3">No tasks in this view.</td></tr>
          {/each}
          </tbody>
        </table>
      </div>
    </div>
  </div>

  {#if showEditor}
    <div
      class="fixed inset-0 z-50 flex justify-end bg-ink/30"
      role="presentation"
      onclick={(e) => {
        if (e.target === e.currentTarget) showEditor = false;
      }}
    >
      <div
        class="h-full w-full max-w-[440px] overflow-y-auto border-l border-line bg-surface p-6"
        role="dialog"
        aria-modal="true"
        aria-labelledby="task-editor-title"
      >
        <div class="flex items-center justify-between">
          <h2 id="task-editor-title" class="page-title">
            {editingTaskId === null ? 'New Task' : 'Edit Task'}
          </h2>
          <button
            type="button"
            onclick={() => (showEditor = false)}
            class="rounded-md p-1.5 text-ink-2 hover:bg-muted hover:text-ink"
            aria-label="Close task form"
          >
            <Icon name="x" size={18} />
          </button>
        </div>

        <form onsubmit={saveTask} class="mt-5 space-y-4">
          <div class="grid grid-cols-1 gap-3 sm:grid-cols-3">
            <div class="sm:col-span-2">
              <label for="t-name" class="block text-xs font-medium text-ink-2">Name</label>
              <input
                id="t-name"
                type="text"
                required
                bind:value={taskName}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-3 py-2 text-sm text-ink"
              />
            </div>
            <div>
              <label for="t-project" class="block text-xs font-medium text-ink-2">Project</label>
              <select
                id="t-project"
                bind:value={taskProjectId}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-3 py-2 text-sm text-ink"
              >
                <option value={null}>None</option>
                {#each ws.projects as proj}
                  <option value={proj.id}>{proj.name}</option>
                {/each}
              </select>
            </div>
          </div>

          <fieldset class="border-t border-line pt-3">
            <legend class="px-1 text-xs font-medium text-ink-2">PERT Duration (minutes)</legend>
            <div class="mt-1 grid grid-cols-3 gap-3">
              <div>
                <label for="t-opt" class="block text-xs text-ink-3">Optimistic</label>
                <input
                  id="t-opt"
                  type="number"
                  min="5"
                  step="5"
                  bind:value={pertOpt}
                  class="mt-1 w-full rounded-md border border-line-strong bg-surface px-2.5 py-1.5 font-mono text-sm text-ink tabular-nums"
                />
              </div>
              <div>
                <label for="t-likely" class="block text-xs text-ink-3">Likely</label>
                <input
                  id="t-likely"
                  type="number"
                  min="5"
                  step="5"
                  bind:value={pertLikely}
                  class="mt-1 w-full rounded-md border border-line-strong bg-surface px-2.5 py-1.5 font-mono text-sm text-ink tabular-nums"
                />
              </div>
              <div>
                <label for="t-pess" class="block text-xs text-ink-3">Pessimistic</label>
                <input
                  id="t-pess"
                  type="number"
                  min="5"
                  step="5"
                  bind:value={pertPess}
                  class="mt-1 w-full rounded-md border border-line-strong bg-surface px-2.5 py-1.5 font-mono text-sm text-ink tabular-nums"
                />
              </div>
            </div>
          </fieldset>

          <div class="grid grid-cols-1 gap-3 sm:grid-cols-3">
            <div>
              <label for="t-priority" class="block text-xs font-medium text-ink-2">
                Priority (1–5)
              </label>
              <input
                id="t-priority"
                type="number"
                min="1"
                max="5"
                bind:value={priority}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-3 py-2 font-mono text-sm text-ink tabular-nums"
              />
            </div>
            <div>
              <label for="t-kind" class="block text-xs font-medium text-ink-2">Activity Kind</label>
              <select
                id="t-kind"
                bind:value={kind}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-3 py-2 text-sm text-ink"
              >
                {#each ACTIVITY_KINDS as k}
                  <option value={k}>{k}</option>
                {/each}
              </select>
            </div>
            <div>
              <label for="t-prot" class="block text-xs font-medium text-ink-2">Protection Tier</label>
              <select
                id="t-prot"
                bind:value={protection}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-3 py-2 text-sm text-ink"
              >
                {#each PROTECTION_TIERS as tier}
                  <option value={tier}>{tier}</option>
                {/each}
              </select>
            </div>
          </div>

          <div>
            <label for="t-load" class="flex items-center justify-between text-xs font-medium text-ink-2">
              <span>Cognitive Load</span>
              <span class="font-mono tabular-nums">{cognitiveLoadPct}%</span>
            </label>
            <input
              id="t-load"
              type="range"
              min="5"
              max="100"
              step="5"
              bind:value={cognitiveLoadPct}
              class="mt-1.5 w-full accent-accent"
            />
          </div>

          <div class="border-t border-line pt-3">
            <label class="flex items-center gap-2 text-xs font-medium text-ink">
              <input type="checkbox" bind:checked={hasDeadline} class="accent-accent" />
              Deadline
            </label>
            {#if hasDeadline}
              <div class="mt-2.5 grid grid-cols-3 gap-3">
                <div>
                  <label for="t-dead-day" class="block text-xs text-ink-3">Day</label>
                  <select
                    id="t-dead-day"
                    bind:value={deadlineDay}
                    class="mt-1 w-full rounded-md border border-line-strong bg-surface px-2.5 py-1.5 text-sm text-ink"
                  >
                    {#each DAY_NAMES as dName, idx}
                      <option value={idx}>{dName}</option>
                    {/each}
                  </select>
                </div>
                <div>
                  <label for="t-dead-time" class="block text-xs text-ink-3">Time</label>
                  <input
                    id="t-dead-time"
                    type="time"
                    bind:value={deadlineTime}
                    class="mt-1 w-full rounded-md border border-line-strong bg-surface px-2.5 py-1.5 font-mono text-sm text-ink tabular-nums"
                  />
                </div>
                <div>
                  <label for="t-dead-kind" class="block text-xs text-ink-3">Kind</label>
                  <select
                    id="t-dead-kind"
                    bind:value={deadlineKind}
                    class="mt-1 w-full rounded-md border border-line-strong bg-surface px-2.5 py-1.5 text-sm text-ink"
                  >
                    <option value="Hard">Hard</option>
                    <option value="Soft">Soft</option>
                  </select>
                </div>
              </div>
            {/if}
          </div>

          {#if ws.tasks.filter((t) => t.id !== editingTaskId).length > 0}
            <fieldset class="border-t border-line pt-3">
              <legend class="px-1 text-xs font-medium text-ink-2">Dependencies</legend>
              <div class="mt-1 grid max-h-32 grid-cols-1 gap-1.5 overflow-y-auto sm:grid-cols-2">
                {#each ws.tasks.filter((t) => t.id !== editingTaskId) as other}
                  <label class="flex items-center gap-2 text-xs text-ink-2">
                    <input
                      type="checkbox"
                      checked={dependencies.includes(other.id)}
                      onchange={() => toggleDependency(other.id)}
                      class="accent-accent"
                    />
                    <span class="truncate">{other.name}</span>
                  </label>
                {/each}
              </div>
            </fieldset>
          {/if}

          <div class="flex justify-end gap-2.5 border-t border-line pt-4">
            <button
              type="button"
              onclick={() => (showEditor = false)}
              class="rounded-lg border border-line-strong bg-surface px-4 py-2 text-sm font-medium text-ink hover:bg-muted"
            >
              Cancel
            </button>
            <button
              type="submit"
              disabled={store.busy}
              class="button primary"
            >
              {editingTaskId === null ? 'Create & Schedule' : 'Save Changes'}
            </button>
          </div>
        </form>
      </div>
    </div>
  {/if}
{/if}
