<script lang="ts">
  // SPDX-License-Identifier: AGPL-3.0-only
  import { circadianAlertness } from '../lib/mockEngine';
  import type { ScheduledBlock } from '../lib/types';
  import { store } from '../lib/store.svelte';
  import {
    DAY_FULL_NAMES,
    DAY_MIN,
    dayOf,
    expectedPertMinutes,
    formatClock,
    formatDuration,
    formatRange,
    makeMinute,
    minuteOfDay,
  } from '../lib/time';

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

  let intervalStart = $state<number | null>(null);
  let elapsed = $state(0);
  let nowTick = $state(0);
  const seconds = $derived(elapsed + (intervalStart === null ? 0 : Math.floor((nowTick - intervalStart) / 1000)));
  $effect(() => {
    if (intervalStart === null) return;
    const timer = window.setInterval(() => { nowTick = Date.now(); }, 250);
    return () => window.clearInterval(timer);
  });
  function resetTimer() { intervalStart = null; elapsed = 0; }
  function toggleTimer() {
    if (intervalStart === null) intervalStart = nowTick = Date.now();
    else { elapsed += Math.floor((Date.now() - intervalStart) / 1000); intervalStart = null; }
  }
  function timerText(value: number) {
    return String(Math.floor(value / 60)).padStart(2, '0') + ':' + String(value % 60).padStart(2, '0');
  }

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
  let blocked = $state<{ title: string; start: number; end: number; conflicts: ScheduledBlock[]; alternative: number | null } | null>(null);
  const unplaced = $derived(pendingTasks.filter((task) => task.deadline !== null &&
    !ws?.schedule.some((block) => block.task_id === task.id)));
  $effect(() => {
    store.reviewingReplan = blocked !== null;
    return () => { store.reviewingReplan = false; };
  });

  async function applyMeeting(title: string, start: number, end: number) {
    blocked = null;
    await store.dynamicReplan({ kind: 'sudden_meeting', title, start, end });
    meetingTitle = '';
  }

  function focusGapTask() {
    if (!store.gapDispatch) return;
    resetTimer();
    selectedTaskId = store.gapDispatch.task_id;
    logMinutes = Math.max(15, store.gapDispatch.duration_min);
    overrunMinutes = 0;
  }

  async function submitExecution(completed: boolean) {
    if (!ws || !selectedTaskId || !logMinutes) return;
    const now = ws.settings.current_time;
    await store.recordExecution({
      task_id: selectedTaskId,
      start: now,
      end: now + logMinutes + (overrunMinutes || 0),
      effort_minutes: logMinutes,
      completed,
      overrun_minutes: overrunMinutes || 0,
    });
    resetTimer();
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
      const fixed = (ws.schedule ?? []).filter((block) =>
        block.kind === 'Meeting' || block.kind === 'Blocked' || block.protection === 'Essential');
      const conflicts = fixed.filter((block) => start < block.end && end > block.start);
      if (!conflicts.length) {
        await applyMeeting(meetingTitle.trim(), start, end);
        return;
      }
      const duration = end - start;
      let next = start;
      for (const block of [...ws.schedule].sort((a, b) => a.start - b.start)) {
        if (next + duration <= block.start) break;
        if (next < block.end) next = block.end;
      }
      blocked = { title: meetingTitle.trim(), start, end, conflicts, alternative: next + duration <= (currentDay + 1) * DAY_MIN ? next : null };
    }
  }
</script>

{#if ws && phys}
  <div class="grid lg:grid-cols-[minmax(0,1fr)_296px]">
    <div class="min-w-0 lg:pr-6">
      <h1 aria-label="Today & Focus" class="page-title">{DAY_FULL_NAMES[currentDay]}</h1>
      <p class="mt-1 text-xs text-ink-3">Today · {formatClock(minuteOfDay(ws.settings.current_time))}</p>
      {#if ws.tasks.length === 0}
        <h2 class="section-title mt-12">Your day is open</h2>
        <button type="button" class="button primary mt-3" onclick={() => { store.editTaskRequest = {}; store.setView('tasks'); }}>Create first task</button>
      {:else}
        {#if pendingTasks.length}
          <section class="mt-5 bg-muted p-3.5" aria-labelledby="focus-title">
            <div class="flex flex-wrap items-center justify-between gap-3">
              <h2 id="focus-title" class="section-title">Focus session</h2>
              <span class="text-xs text-ink-3">Elapsed {timerText(seconds)} / {timerText(((logMinutes || 0) + (overrunMinutes || 0)) * 60)}</span>
            </div>
            <div class="mt-2 flex flex-wrap items-end gap-2">
              <label class="min-w-[160px] flex-1">
                <span class="sr-only">Active task</span>
                <select class="h-[30px] w-full rounded-md border border-line-strong bg-white px-2" bind:value={selectedTaskId} onchange={resetTimer}>
                  {#each pendingTasks as task}
                    <option value={task.id}>{task.name} ({formatDuration(task.progress_done)} / {formatDuration(expectedPertMinutes(task.duration))})</option>
                  {/each}
                </select>
              </label>
              <button class="button" type="button" onclick={toggleTimer}>{intervalStart !== null ? 'Pause' : elapsed ? 'Resume' : 'Start'}</button>
              <button class="button" type="button" onclick={() => overrunMinutes = Math.min(180, (overrunMinutes || 0) + 15)}>+15m</button>
              <button class="button primary" type="button" disabled={store.busy || !logMinutes} onclick={() => submitExecution(true)}>Done</button>
            </div>
            <div class="mt-2 flex flex-wrap items-end gap-2">
              <label class="grid gap-1 text-xs text-ink-3">Effective effort (min)
                <input type="number" min="5" max="240" bind:value={logMinutes} class="h-[30px] w-28 rounded-md border border-line-strong bg-white px-2 text-ink" />
              </label>
              <label class="grid gap-1 text-xs text-ink-3">Overrun (min)
                <input type="number" min="0" max="180" bind:value={overrunMinutes} class="h-[30px] w-24 rounded-md border border-line-strong bg-white px-2 text-ink" />
              </label>
              <button class="button" type="button" disabled={store.busy || !logMinutes} onclick={() => submitExecution(false)}>Log Progress</button>
            </div>
          </section>
        {/if}
        <section class="flex flex-wrap items-center gap-4 border-b border-line py-5">
          <h2 class="section-title">Next up</h2>
          {#if store.gapDispatch}
            <div class="flex-1">
              <p class="font-medium">{store.gapDispatch.task_name}</p>
              <p class="text-xs text-ink-3">{formatRange(store.gapDispatch.recommended_start, store.gapDispatch.recommended_end)} · {formatDuration(store.gapDispatch.duration_min)}</p>
            </div>
            <button type="button" class="button" onclick={focusGapTask}>Use this gap</button>
          {:else}<p class="text-xs text-ink-3">No available gap</p>{/if}
        </section>
        <h2 class="section-title mb-2 mt-5">Timeline</h2>
        <ul class="divide-y divide-line border-y border-line" aria-label="Timeline">
          {#each todayBlocks as block (block.id)}
            <li>
              <button type="button" class="grid min-h-11 w-full grid-cols-[58px_3px_minmax(0,1fr)_auto] items-center gap-2 text-left hover:bg-muted" onclick={() => store.inspectBlock(block)}>
                <span class="text-xs text-ink-3">{formatClock(minuteOfDay(block.start))}</span>
                <span class="h-full bg-ink" title="Estimated circadian alertness" style:opacity={circadianAlertness(ws.settings.chronotype, minuteOfDay(block.start))}></span>
                <span class="min-w-0 py-2"><span class="block truncate font-medium">{block.title}</span><span class="text-xs text-ink-3">{formatDuration(block.end-block.start)} · {block.protection}</span></span>
                <span class="pr-2 text-xs text-ink-3">{block.completed ? 'Done' : block.kind === 'Blocked' || block.kind === 'Meeting' ? 'Fixed' : 'Planned'}</span>
              </button>
            </li>
          {:else}<li class="py-4 text-xs text-ink-3">Nothing scheduled today</li>{/each}
        </ul>
        {#if ws.last_scheduled_at !== null && unplaced.length}
          <section class="mt-5" aria-labelledby="triage-title">
            <h2 class="section-title" id="triage-title">Review unscheduled tasks</h2>
            <ul class="mt-2 divide-y divide-line border-y border-line">
              {#each unplaced as task (task.id)}
                <li class="flex items-center justify-between gap-2 py-2">
                  <div><p>{task.name}</p><p class="text-xs text-ink-3">Has a deadline but no scheduled block.</p></div>
                  <button type="button" class="button" onclick={() => { store.editTaskRequest = { id: task.id }; store.setView('tasks'); }}>Review task</button>
                </li>
              {/each}
            </ul>
          </section>
        {/if}
      {/if}
    </div>
    <aside class="mt-6 border-t border-line pt-4 lg:mt-0 lg:border-l lg:border-t-0 lg:pl-6 lg:pt-1" aria-labelledby="readiness-title">
      <h2 id="readiness-title" class="section-title">Readiness</h2>
      {#if ws.tasks.length === 0}<p class="mt-3 text-xs text-ink-3">No plan yet</p>
      {:else}
        <dl class="my-3 divide-y divide-line border-y border-line">
          {#each [['Sleep debt',formatDuration(phys.sleep_debt_min)],['Circadian alertness',Math.round(phys.circadian_alertness*100)+'%'],['Duration bias',phys.bias_factor.toFixed(2)+'×'],['Essential protection',phys.essential_protected ? 'Protected' : 'Strained']] as [name,value]}
            <div class="flex justify-between gap-3 py-2.5"><dt class="text-xs text-ink-3">{name}</dt><dd>{value}</dd></div>
          {/each}
        </dl>
        <!-- Dynamic Replan -->
        <section
          aria-labelledby="replan-heading"
          class="border-t border-line pt-4"
        >
          <div class="flex flex-wrap items-center justify-between gap-2">
            <h2 id="replan-heading" class="font-mono text-xs font-semibold text-ink-3">
              Quick replan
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

              <div class="grid grid-cols-1 gap-3 grid-cols-2">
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
                class="button primary"
              >
                Replan Schedule
              </button>
            </div>
          </form>
        </section>
      {/if}
    </aside>
  </div>
{/if}

{#if blocked}
  {@const proposed = blocked}
  <div class="fixed inset-0 z-40 flex items-center justify-center bg-ink/30 p-4">
    <div role="dialog" aria-modal="true" aria-labelledby="blocked-title" class="w-full max-w-xl rounded-md border border-line-strong bg-white p-5">
      <h2 class="page-title" id="blocked-title">Meeting overlaps protected time</h2>
      <p class="mt-1 text-xs text-ink-3">The current plan is unchanged.</p>
      <dl class="my-4 divide-y divide-line border-y border-line">
        <div class="flex justify-between gap-3 py-2"><dt>{proposed.title} (proposed)</dt><dd class="text-danger">{formatRange(proposed.start, proposed.end)}</dd></div>
        {#each proposed.conflicts as conflict (conflict.id)}
          <div class="flex justify-between gap-3 py-2"><dt>{conflict.title}</dt><dd>{formatRange(conflict.start, conflict.end)}</dd></div>
        {/each}
      </dl>
      <div class="flex flex-wrap gap-2">
        {#if proposed.alternative !== null}
          {@const nextStart = proposed.alternative}
          {@const nextEnd = nextStart + proposed.end - proposed.start}
          <button type="button" class="button primary" onclick={() => applyMeeting(proposed.title, nextStart, nextEnd)}>Use {formatRange(nextStart, nextEnd)}</button>
        {:else}<p class="w-full text-xs text-ink-3">No open slot of that length remains today.</p>{/if}
        <button type="button" class="button" onclick={() => blocked = null}>Edit meeting</button>
        <button type="button" class="button" onclick={() => { blocked = null; meetingTitle = ''; }}>Cancel replan</button>
      </div>
    </div>
  </div>
{/if}
