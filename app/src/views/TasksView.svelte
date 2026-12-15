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
        <p class="font-mono text-xs uppercase tracking-[0.14em] text-ink-3">
          {ws.tasks.filter((t) => !t.completed).length} active · {ws.tasks.filter((t) => t.completed).length} done
        </p>
        <h1 class="mt-1 font-serif text-3xl font-medium tracking-tight text-ink">
          Tasks &amp; Projects
        </h1>
      </div>
      <button
        type="button"
        onclick={openNewTask}
        class="inline-flex items-center gap-1.5 rounded-lg bg-accent px-4 py-2 text-sm font-medium text-white hover:bg-accent-hover"
      >
        <Icon name="plus" size={16} />
        New Task
      </button>
    </div>

    <div class="grid grid-cols-1 gap-6 lg:grid-cols-12">
      <!-- Project Sidebar -->
      <aside aria-label="Projects" class="space-y-4 lg:col-span-4 xl:col-span-3">
        <div class="rounded-xl border border-line bg-surface p-4">
          <h2 class="font-mono text-xs font-semibold uppercase tracking-[0.12em] text-ink-3">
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
                class="rounded-md bg-ink px-3 py-1 text-xs font-medium text-surface hover:bg-ink-2 disabled:opacity-40"
              >
                Add
              </button>
            </div>
          </form>
        </div>
      </aside>

      <!-- Task List -->
      <div class="space-y-3 lg:col-span-8 xl:col-span-9">
        {#if filteredTasks.length === 0}
          <div class="rounded-xl border border-dashed border-line-strong bg-surface p-8 text-center">
            <p class="text-sm text-ink-2">No tasks in this view.</p>
          </div>
        {:else}
          {#each filteredTasks as task (task.id)}
            {@const proj =
              task.project_id != null ? store.projectsById.get(task.project_id) : undefined}
            {@const expected = expectedPertMinutes(task.duration)}
            {@const pct = Math.min(100, Math.round((task.progress_done / Math.max(1, expected)) * 100))}
            <article class="rounded-xl border border-line bg-surface p-4">
              <div class="flex flex-wrap items-start justify-between gap-3">
                <div class="flex min-w-0 flex-1 items-start gap-3">
                  <button
                    type="button"
                    onclick={() => toggleComplete(task)}
                    aria-label={task.completed ? `Mark ${task.name} incomplete` : `Mark ${task.name} complete`}
                    class="mt-0.5 flex h-5 w-5 shrink-0 items-center justify-center rounded border {task.completed
                      ? 'border-accent bg-accent text-white'
                      : 'border-line-strong bg-surface hover:border-accent'}"
                  >
                    {#if task.completed}
                      <Icon name="check" size={13} />
                    {/if}
                  </button>

                  <div class="min-w-0 flex-1">
                    <div class="flex flex-wrap items-center gap-2">
                      <h3
                        class="text-sm font-semibold {task.completed
                          ? 'text-ink-3 line-through'
                          : 'text-ink'}"
                      >
                        {task.name}
                      </h3>
                      {#if proj}
                        <span class="inline-flex items-center gap-1 rounded bg-muted px-2 py-0.5 text-[11px] font-medium text-ink-2">
                          <span
                            class="h-1.5 w-1.5 rounded-full"
                            style:background-color={proj.color}
                            aria-hidden="true"
                          ></span>
                          {proj.name}
                        </span>
                      {/if}
                      <span class="rounded bg-canvas px-1.5 py-0.5 font-mono text-[11px] text-ink-3">
                        {task.kind} · {task.protection}
                      </span>
                    </div>

                    <div class="mt-1.5 flex flex-wrap items-center gap-x-4 gap-y-1 font-mono text-xs text-ink-3 tabular-nums">
                      <span>PERT {formatDuration(expected)} ({task.duration.optimistic}/{task.duration.likely}/{task.duration.pessimistic}m)</span>
                      <span>P{task.priority}</span>
                      <span>Load {Math.round(task.cognitive_load * 100)}%</span>
                      {#if task.deadline !== null}
                        <span>Due {formatDayTime(task.deadline)} ({task.deadline_kind})</span>
                      {/if}
                      {#if task.dependencies.length > 0}
                        <span>Deps: {task.dependencies.length}</span>
                      {/if}
                    </div>

                    <!-- Progress Bar -->
                    <div class="mt-2.5 flex items-center gap-3">
                      <div class="h-1.5 flex-1 overflow-hidden rounded-full bg-muted">
                        <div
                          class="h-full rounded-full bg-accent transition-all"
                          style:width={`${pct}%`}
                        ></div>
                      </div>
                      <span class="font-mono text-[11px] text-ink-3 tabular-nums">
                        {pct}%
                      </span>
                    </div>
                  </div>
                </div>

                <div class="flex items-center gap-1.5">
                  <button
                    type="button"
                    onclick={() => openEditTask(task)}
                    class="rounded-md border border-line-strong bg-surface px-2.5 py-1 text-xs font-medium text-ink hover:bg-muted"
                  >
                    Edit
                  </button>
                  <button
                    type="button"
                    onclick={() => store.deleteTask(task.id)}
                    class="rounded-md p-1.5 text-ink-3 hover:bg-danger-soft hover:text-danger"
                    aria-label={`Delete task ${task.name}`}
                  >
                    <Icon name="trash" size={15} />
                  </button>
                </div>
              </div>
            </article>
          {/each}
        {/if}
      </div>
    </div>
  </div>

  <!-- Task Create/Edit Modal -->
  {#if showEditor}
    <div
      class="fixed inset-0 z-50 flex items-center justify-center bg-ink/40 p-4 backdrop-blur-[2px]"
      role="presentation"
      onclick={(e) => {
        if (e.target === e.currentTarget) showEditor = false;
      }}
    >
      <div
        class="max-h-[90vh] w-full max-w-xl overflow-y-auto rounded-xl border border-line-strong bg-surface p-6 shadow-xl"
        role="dialog"
        aria-modal="true"
        aria-labelledby="task-editor-title"
      >
        <div class="flex items-center justify-between">
          <h2 id="task-editor-title" class="font-serif text-2xl font-medium text-ink">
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

          <fieldset class="rounded-lg border border-line bg-canvas/50 p-3">
            <legend class="px-1 text-xs font-medium text-ink-2">PERT Duration (minutes)</legend>
            <div class="mt-1 grid grid-cols-3 gap-3">
              <div>
                <label for="t-opt" class="block text-[11px] text-ink-3">Optimistic</label>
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
                <label for="t-likely" class="block text-[11px] text-ink-3">Likely</label>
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
                <label for="t-pess" class="block text-[11px] text-ink-3">Pessimistic</label>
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

          <div class="rounded-lg border border-line bg-canvas/50 p-3">
            <label class="flex items-center gap-2 text-xs font-medium text-ink">
              <input type="checkbox" bind:checked={hasDeadline} class="accent-accent" />
              Deadline
            </label>
            {#if hasDeadline}
              <div class="mt-2.5 grid grid-cols-3 gap-3">
                <div>
                  <label for="t-dead-day" class="block text-[11px] text-ink-3">Day</label>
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
                  <label for="t-dead-time" class="block text-[11px] text-ink-3">Time</label>
                  <input
                    id="t-dead-time"
                    type="time"
                    bind:value={deadlineTime}
                    class="mt-1 w-full rounded-md border border-line-strong bg-surface px-2.5 py-1.5 font-mono text-sm text-ink tabular-nums"
                  />
                </div>
                <div>
                  <label for="t-dead-kind" class="block text-[11px] text-ink-3">Kind</label>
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
            <fieldset class="rounded-lg border border-line bg-canvas/50 p-3">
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
              class="rounded-lg bg-accent px-4 py-2 text-sm font-medium text-white hover:bg-accent-hover disabled:opacity-50"
            >
              {editingTaskId === null ? 'Create & Schedule' : 'Save Changes'}
            </button>
          </div>
        </form>
      </div>
    </div>
  {/if}
{/if}
