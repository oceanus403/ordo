<script lang="ts">
  // SPDX-License-Identifier: AGPL-3.0-only
  import { styleForActivity } from '../lib/mockEngine';
  import { store } from '../lib/store.svelte';
  import {
    DAY_FULL_NAMES,
    dayOf,
    expectedPertMinutes,
    formatClock,
    formatDuration,
    formatRange,
    makeMinute,
    minuteOfDay,
  } from '../lib/time';
  import Icon from '../components/Icon.svelte';

  const ws = $derived(store.workspace);
  const phys = $derived(ws?.physiology);
  const currentDay = $derived(ws ? dayOf(ws.settings.current_time) : 0);

  const todayBlocks = $derived(
    (ws?.schedule ?? []).filter((b) => dayOf(b.start) === currentDay),
  );

  const pendingTasks = $derived(
    (ws?.tasks ?? []).filter((t) => !t.completed),
  );

  // Active session logger state
  let selectedTaskId = $state<number>(0);
  let logMinutes = $state(45);
  let overrunMinutes = $state(0);

  $effect(() => {
    const gap = store.gapDispatch;
    if (selectedTaskId === 0 || !pendingTasks.some((t) => t.id === selectedTaskId)) {
      selectedTaskId = gap?.task_id ?? pendingTasks[0]?.id ?? 0;
    }
  });

  // Dynamic replan state
  let replanMode = $state<'urgent_task' | 'sudden_meeting'>('urgent_task');
  let urgentName = $state('');
  let urgentDuration = $state(45);
  let urgentDeadlineTime = $state('17:00');
  let urgentProjectId = $state<number | null>(null);
  let urgentLoad = $state(0.8);

  let meetingTitle = $state('');
  let meetingStart = $state('13:30');
  let meetingEnd = $state('14:15');

  function focusGapTask() {
    if (!store.gapDispatch) return;
    selectedTaskId = store.gapDispatch.task_id;
    logMinutes = Math.max(15, store.gapDispatch.duration_min);
    overrunMinutes = 0;
  }

  async function submitExecution(completed: boolean) {
    if (!ws || !selectedTaskId) return;
    const now = ws.settings.current_time;
    await store.recordExecution({
      task_id: selectedTaskId,
      start: now,
      end: now + logMinutes + overrunMinutes,
      effort_minutes: logMinutes,
      completed,
      overrun_minutes: overrunMinutes,
    });
    overrunMinutes = 0;
  }

  async function submitReplan(event: SubmitEvent) {
    event.preventDefault();
    if (!ws) return;
    if (replanMode === 'urgent_task') {
      if (!urgentName.trim()) return;
      await store.dynamicReplan({
        kind: 'urgent_task',
        name: urgentName.trim(),
        duration_min: urgentDuration,
        deadline: makeMinute(currentDay, urgentDeadlineTime),
        project_id: urgentProjectId,
        cognitive_load: urgentLoad,
      });
      urgentName = '';
    } else {
      if (!meetingTitle.trim()) return;
      const start = makeMinute(currentDay, meetingStart);
      const end = Math.max(start + 15, makeMinute(currentDay, meetingEnd));
      await store.dynamicReplan({
        kind: 'sudden_meeting',
        title: meetingTitle.trim(),
        start,
        end,
      });
      meetingTitle = '';
    }
  }
</script>

{#if ws && phys}
  <div class="space-y-6">
    <!-- Header -->
    <div class="flex flex-wrap items-end justify-between gap-4 border-b border-line pb-4">
      <div>
        <p class="font-mono text-xs uppercase tracking-[0.14em] text-ink-3">
          {DAY_FULL_NAMES[currentDay]} · {formatClock(minuteOfDay(ws.settings.current_time))}
        </p>
        <h1 class="mt-1 font-serif text-3xl font-medium tracking-tight text-ink">
          Today &amp; Focus
        </h1>
      </div>
      <button
        type="button"
        disabled={store.busy}
        onclick={() => store.runAutoSchedule()}
        class="inline-flex items-center gap-2 rounded-lg border border-line-strong bg-surface px-3.5 py-2 text-sm font-medium text-ink hover:bg-muted disabled:opacity-50"
      >
        <Icon name="refresh" size={16} />
        Auto-Schedule
      </button>
    </div>

    <!-- Physiological Status Strip -->
    <section aria-label="Physiological status" class="grid grid-cols-2 gap-3 lg:grid-cols-4">
      <div class="rounded-xl border border-line bg-surface p-4">
        <p class="text-xs font-medium text-ink-3">Sleep Debt</p>
        <p class="mt-1.5 font-mono text-2xl font-semibold text-ink tabular-nums">
          {Math.round(phys.sleep_debt_min)}m
        </p>
        <p class="mt-1 text-xs text-ink-3">
          Target {formatDuration(ws.settings.target_sleep_min)} / night
        </p>
      </div>

      <div class="rounded-xl border border-line bg-surface p-4">
        <p class="text-xs font-medium text-ink-3">Circadian Alertness</p>
        <p class="mt-1.5 font-mono text-2xl font-semibold text-ink tabular-nums">
          {Math.round(phys.circadian_alertness * 100)}%
        </p>
        <div class="mt-2 h-1.5 w-full overflow-hidden rounded-full bg-muted">
          <div
            class="h-full rounded-full bg-accent"
            style:width={`${Math.round(phys.circadian_alertness * 100)}%`}
          ></div>
        </div>
      </div>

      <div class="rounded-xl border border-line bg-surface p-4">
        <p class="text-xs font-medium text-ink-3">Bias Factor</p>
        <p class="mt-1.5 font-mono text-2xl font-semibold text-ink tabular-nums">
          {phys.bias_factor.toFixed(2)}×
        </p>
        <p class="mt-1 text-xs text-ink-3">Learned duration multiplier</p>
      </div>

      <div class="rounded-xl border border-line bg-surface p-4">
        <p class="text-xs font-medium text-ink-3">Essential Protection</p>
        <p class="mt-1.5 flex items-center gap-2 text-lg font-semibold text-ink">
          <span
            class="inline-flex h-2.5 w-2.5 rounded-full {phys.essential_protected
              ? 'bg-accent'
              : 'bg-danger'}"
            aria-hidden="true"
          ></span>
          {phys.essential_protected ? 'Protected' : 'Strained'}
        </p>
        <p class="mt-1 text-xs text-ink-3">
          Focus cap {ws.settings.sustainable_focus_cap_min}m
        </p>
      </div>
    </section>

    <!-- Primary two-column workspace -->
    <div class="grid grid-cols-1 gap-6 xl:grid-cols-12">
      <!-- Left: Next Up + Active Session Logger + Dynamic Replan -->
      <div class="space-y-6 xl:col-span-7">
        <!-- Next Up Gap Dispatch -->
        <section
          aria-labelledby="next-up-heading"
          class="rounded-xl border border-line-strong bg-surface p-5"
        >
          <div class="flex items-center justify-between gap-2">
            <h2 id="next-up-heading" class="font-mono text-xs font-semibold uppercase tracking-[0.12em] text-ink-3">
              Next Up · Gap Dispatch
            </h2>
            {#if store.gapDispatch}
              <span class="rounded bg-accent-soft px-2 py-0.5 font-mono text-xs font-medium text-accent tabular-nums">
                {store.gapDispatch.fit_score}% fit
              </span>
            {/if}
          </div>

          {#if store.gapDispatch}
            {@const proj =
              store.gapDispatch.project_id != null
                ? store.projectsById.get(store.gapDispatch.project_id)
                : undefined}
            <div class="mt-3 flex flex-wrap items-start justify-between gap-4">
              <div class="min-w-0 flex-1">
                <h3 class="font-serif text-xl font-medium text-ink">
                  {store.gapDispatch.task_name}
                </h3>
                <p class="mt-1 font-mono text-xs text-ink-2 tabular-nums">
                  {formatRange(store.gapDispatch.recommended_start, store.gapDispatch.recommended_end)}
                  · {formatDuration(store.gapDispatch.duration_min)}
                  {#if proj}
                    · {proj.name}
                  {/if}
                </p>
                <p class="mt-2 text-sm text-ink-2">{store.gapDispatch.reason}</p>
              </div>
              <button
                type="button"
                onclick={focusGapTask}
                class="inline-flex items-center gap-1.5 rounded-lg bg-accent px-3.5 py-2 text-sm font-medium text-white hover:bg-accent-hover"
              >
                <Icon name="zap" size={16} />
                Stage Session
              </button>
            </div>
          {:else}
            <p class="mt-3 text-sm text-ink-2">
              All scheduled tasks are complete. Add a task or load the sample week.
            </p>
          {/if}
        </section>

        <!-- Active Session Execution Logger -->
        <section
          aria-labelledby="logger-heading"
          class="rounded-xl border border-line bg-surface p-5"
        >
          <h2 id="logger-heading" class="font-mono text-xs font-semibold uppercase tracking-[0.12em] text-ink-3">
            Session Execution Logger
          </h2>

          {#if pendingTasks.length > 0}
            <div class="mt-4 space-y-4">
              <div>
                <label for="exec-task" class="block text-xs font-medium text-ink-2">
                  Active Task
                </label>
                <select
                  id="exec-task"
                  bind:value={selectedTaskId}
                  class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-3 py-2 text-sm text-ink"
                >
                  {#each pendingTasks as task}
                    <option value={task.id}>
                      {task.name} ({formatDuration(task.progress_done)} / {formatDuration(expectedPertMinutes(task.duration))})
                    </option>
                  {/each}
                </select>
              </div>

              <div class="grid grid-cols-2 gap-3">
                <div>
                  <label for="exec-effort" class="block text-xs font-medium text-ink-2">
                    Progress Logged (min)
                  </label>
                  <input
                    id="exec-effort"
                    type="number"
                    min="5"
                    max="240"
                    step="5"
                    bind:value={logMinutes}
                    class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-3 py-2 font-mono text-sm text-ink tabular-nums"
                  />
                </div>
                <div>
                  <label for="exec-overrun" class="block text-xs font-medium text-ink-2">
                    Overrun Reported (min)
                  </label>
                  <input
                    id="exec-overrun"
                    type="number"
                    min="0"
                    max="180"
                    step="5"
                    bind:value={overrunMinutes}
                    class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-3 py-2 font-mono text-sm text-ink tabular-nums"
                  />
                </div>
              </div>

              <div class="flex flex-wrap items-center justify-end gap-2.5 pt-1">
                <button
                  type="button"
                  disabled={store.busy}
                  onclick={() => submitExecution(false)}
                  class="rounded-lg border border-line-strong bg-surface px-3.5 py-2 text-sm font-medium text-ink hover:bg-muted disabled:opacity-50"
                >
                  Log Progress
                </button>
                <button
                  type="button"
                  disabled={store.busy}
                  onclick={() => submitExecution(true)}
                  class="inline-flex items-center gap-1.5 rounded-lg bg-accent px-3.5 py-2 text-sm font-medium text-white hover:bg-accent-hover disabled:opacity-50"
                >
                  <Icon name="check" size={16} />
                  Mark Complete
                </button>
              </div>
            </div>
          {:else}
            <p class="mt-3 text-sm text-ink-2">No open tasks remaining.</p>
          {/if}
        </section>

        <!-- Dynamic Replan -->
        <section
          aria-labelledby="replan-heading"
          class="rounded-xl border border-line bg-surface p-5"
        >
          <div class="flex flex-wrap items-center justify-between gap-2">
            <h2 id="replan-heading" class="font-mono text-xs font-semibold uppercase tracking-[0.12em] text-ink-3">
              Quick Dynamic Replan
            </h2>
            <div class="inline-flex rounded-lg border border-line bg-canvas p-0.5" role="group" aria-label="Replan type">
              <button
                type="button"
                onclick={() => (replanMode = 'urgent_task')}
                class="rounded-md px-2.5 py-1 text-xs font-medium {replanMode === 'urgent_task'
                  ? 'bg-surface text-ink shadow-xs'
                  : 'text-ink-2 hover:text-ink'}"
              >
                Urgent Task
              </button>
              <button
                type="button"
                onclick={() => (replanMode = 'sudden_meeting')}
                class="rounded-md px-2.5 py-1 text-xs font-medium {replanMode === 'sudden_meeting'
                  ? 'bg-surface text-ink shadow-xs'
                  : 'text-ink-2 hover:text-ink'}"
              >
                Sudden Meeting
              </button>
            </div>
          </div>

          <form onsubmit={submitReplan} class="mt-4 space-y-3">
            {#if replanMode === 'urgent_task'}
              <div>
                <label for="urgent-name" class="block text-xs font-medium text-ink-2">
                  Task Title
                </label>
                <input
                  id="urgent-name"
                  type="text"
                  required
                  placeholder="Hotfix solver regression"
                  bind:value={urgentName}
                  class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-3 py-2 text-sm text-ink"
                />
              </div>

              <div class="grid grid-cols-1 gap-3 sm:grid-cols-3">
                <div>
                  <label for="urgent-dur" class="block text-xs font-medium text-ink-2">
                    Duration (min)
                  </label>
                  <input
                    id="urgent-dur"
                    type="number"
                    min="15"
                    max="240"
                    step="15"
                    bind:value={urgentDuration}
                    class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-3 py-2 font-mono text-sm text-ink tabular-nums"
                  />
                </div>
                <div>
                  <label for="urgent-dead" class="block text-xs font-medium text-ink-2">
                    Deadline Today
                  </label>
                  <input
                    id="urgent-dead"
                    type="time"
                    bind:value={urgentDeadlineTime}
                    class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-3 py-2 font-mono text-sm text-ink tabular-nums"
                  />
                </div>
                <div>
                  <label for="urgent-proj" class="block text-xs font-medium text-ink-2">
                    Project
                  </label>
                  <select
                    id="urgent-proj"
                    bind:value={urgentProjectId}
                    class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-3 py-2 text-sm text-ink"
                  >
                    <option value={null}>None</option>
                    {#each ws.projects as proj}
                      <option value={proj.id}>{proj.name}</option>
                    {/each}
                  </select>
                </div>
              </div>
            {:else}
              <div>
                <label for="meet-title" class="block text-xs font-medium text-ink-2">
                  Meeting Title
                </label>
                <input
                  id="meet-title"
                  type="text"
                  required
                  placeholder="Unplanned sync"
                  bind:value={meetingTitle}
                  class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-3 py-2 text-sm text-ink"
                />
              </div>

              <div class="grid grid-cols-2 gap-3">
                <div>
                  <label for="meet-start" class="block text-xs font-medium text-ink-2">
                    Start
                  </label>
                  <input
                    id="meet-start"
                    type="time"
                    bind:value={meetingStart}
                    class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-3 py-2 font-mono text-sm text-ink tabular-nums"
                  />
                </div>
                <div>
                  <label for="meet-end" class="block text-xs font-medium text-ink-2">
                    End
                  </label>
                  <input
                    id="meet-end"
                    type="time"
                    bind:value={meetingEnd}
                    class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-3 py-2 font-mono text-sm text-ink tabular-nums"
                  />
                </div>
              </div>
            {/if}

            <div class="flex justify-end pt-1">
              <button
                type="submit"
                disabled={store.busy}
                class="rounded-lg bg-ink px-4 py-2 text-sm font-medium text-surface hover:bg-ink-2 disabled:opacity-50"
              >
                Replan Schedule
              </button>
            </div>
          </form>
        </section>
      </div>

      <!-- Right: Today's Holistic Timeline -->
      <section
        aria-labelledby="today-timeline-heading"
        class="rounded-xl border border-line bg-surface p-5 xl:col-span-5"
      >
        <div class="flex items-center justify-between">
          <h2 id="today-timeline-heading" class="font-mono text-xs font-semibold uppercase tracking-[0.12em] text-ink-3">
            {DAY_FULL_NAMES[currentDay]} Timeline
          </h2>
          <span class="font-mono text-xs text-ink-3 tabular-nums">
            {todayBlocks.length} blocks
          </span>
        </div>

        <ul class="mt-4 space-y-2">
          {#each todayBlocks as block (block.id)}
            {@const proj =
              block.project_id != null ? store.projectsById.get(block.project_id) : undefined}
            {@const st = styleForActivity(block.kind, proj?.color)}
            {@const isCurrent =
              block.start <= ws.settings.current_time && block.end > ws.settings.current_time}
            <li>
              <button
                type="button"
                onclick={() => store.inspectBlock(block)}
                class="flex w-full items-center justify-between gap-3 rounded-lg border px-3 py-2.5 text-left transition-colors hover:brightness-[0.98]"
                style:background-color={st.bg}
                style:border-color={isCurrent ? st.border : '#ded8cc'}
                style:border-left-width="4px"
                style:border-left-color={st.border}
              >
                <div class="min-w-0 flex-1">
                  <div class="flex items-center gap-2">
                    <span class="truncate text-sm font-medium" style:color={st.text}>
                      {block.title}
                    </span>
                    {#if isCurrent}
                      <span class="rounded bg-accent px-1.5 py-0.5 font-mono text-[10px] font-medium text-white">
                        NOW
                      </span>
                    {/if}
                  </div>
                  <p class="mt-0.5 font-mono text-xs text-ink-3 tabular-nums">
                    {formatRange(block.start, block.end)} · {block.kind}
                    {#if proj}
                      · {proj.name}
                    {/if}
                  </p>
                </div>
                <span class="shrink-0 font-mono text-xs text-ink-2 tabular-nums">
                  {formatDuration(block.end - block.start)}
                </span>
              </button>
            </li>
          {/each}
        </ul>
      </section>
    </div>
  </div>
{/if}
