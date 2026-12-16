<script lang="ts">
  // SPDX-License-Identifier: AGPL-3.0-only
  import { circadianAlertness } from '../lib/mockEngine';
  import type { ScheduledBlock } from '../lib/types';
  import { store } from '../lib/store.svelte';
  import {
    DAY_MIN,
    dayOf,
    workspaceDate,
    formatClock,
    formatRange,
    makeMinute,
    parseClockToMinutes,
    minuteOfDay,
  } from '../lib/time';

  const ws = $derived(store.workspace);
  const phys = $derived(ws?.physiology);
  const currentDay = $derived(ws ? dayOf(ws.settings.current_time) : 0);

  const localDate = $derived(workspaceDate(currentDay));
  const gap = $derived(store.gapDispatch &&
    dayOf(store.gapDispatch.recommended_start) === currentDay ? store.gapDispatch : null);

  const todayBlocks = $derived(
    (ws?.schedule ?? []).filter((b) => dayOf(b.start) === currentDay).sort((a, b) => a.start - b.start),
  );

  const pendingTasks = $derived(
    (ws?.tasks ?? []).filter((t) => !t.completed),
  );

  const timeline = $derived.by(() => {
    const entries = todayBlocks.map((block) => ({
      id: block.id, start: block.start, end: block.end, title: block.title,
      block, suggested: gap?.task_id === block.task_id && gap?.recommended_start === block.start,
    }));
    if (gap && !entries.some((entry) => entry.start < gap.recommended_end && entry.end > gap.recommended_start)) {
      return [...entries, { id: 'suggested-gap', start: gap.recommended_start, end: gap.recommended_end,
        title: gap.task_name, block: null, suggested: true }].sort((a, b) => a.start - b.start);
    }
    return entries;
  });

  function alertnessTint(value: number) {
    return value >= .85 ? '#A8A8A4' : value >= .75 ? '#D4D4D0' : '#E4E4E0';
  }

  function minutesLabel(value: number) {
    return Math.round(value) + ' min';
  }

  // Active session logger state
  let selectedTaskId = $state<number>(0);
  let logMinutes = $state(45);
  let overrunMinutes = $state(0);
  let showProgress = $state(false);
  let focusStart = $state<number | null>(null);
  const selectedTask = $derived(pendingTasks.find((task) => task.id === selectedTaskId));
  const sessionMinutes = $derived((logMinutes || 0) + (overrunMinutes || 0));
  const sessionEnd = $derived((focusStart ?? ws?.settings.current_time ?? 0) + sessionMinutes);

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
  function resetTimer() { intervalStart = null; elapsed = 0; focusStart = null; }
  function toggleTimer() {
    if (intervalStart === null) {
      focusStart ??= ws?.settings.current_time ?? 0;
      intervalStart = nowTick = Date.now();
    }
    else { elapsed += Math.floor((Date.now() - intervalStart) / 1000); intervalStart = null; }
  }
  function timerText(value: number) {
    return String(Math.floor(value / 60)).padStart(2, '0') + ':' + String(value % 60).padStart(2, '0');
  }

  // Dynamic replan state
  let replanMode = $state<'urgent_task' | 'sudden_meeting'>('sudden_meeting');
  let showReplan = $state(false);
  let urgentName = $state('');
  let urgentDuration = $state(45);
  let urgentDeadlineTime = $state('17:00');
  let urgentProjectId = $state<number | null>(null);
  let urgentLoad = $state(0.8);

  let meetingTitle = $state('');
  let meetingStart = $state('14:00');
  let meetingEnd = $state('14:45');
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
    showReplan = false;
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
    const now = focusStart ?? ws.settings.current_time;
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
    showProgress = false;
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
      showReplan = false;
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
    <div class="min-w-0 lg:pr-[24px]">
      <h1 aria-label="Today & Focus" class="page-title">{localDate.toLocaleDateString('en-GB', { weekday: 'long' })}, {localDate.toLocaleDateString('en-GB', { day: 'numeric', month: 'long' })}</h1>
      <p class="mt-[4px] text-xs leading-[15px] text-ink-3">Today</p>
      {#if ws.tasks.length === 0}
        <h2 class="section-title mt-12">Your day is open</h2>
        <button type="button" class="button primary mt-3" onclick={() => { store.editTaskRequest = {}; store.setView('tasks'); }}>Create first task</button>
      {:else}
        {#if pendingTasks.length}
          <section class="mt-[26px] rounded-[8px] bg-muted px-[20px] py-[16px]" aria-labelledby="focus-title">
            <div class="flex flex-wrap items-center justify-between gap-x-3 text-xs leading-[15px] text-ink-3">
              <h2 id="focus-title">Focus session</h2>
              <span>Elapsed {timerText(seconds)} / {timerText(sessionMinutes * 60)} · ends {formatClock(sessionEnd)}</span>
            </div>
            <div class="mt-[5px] flex flex-wrap items-center justify-between gap-[8px]">
              {#if pendingTasks.length > 1}
                <label class="min-w-0 flex-1">
                  <span class="sr-only">Active task</span>
                  <select class="max-w-full truncate rounded-sm bg-transparent text-lg font-semibold hover:bg-hover" bind:value={selectedTaskId} onchange={resetTimer}>
                    {#each pendingTasks as task (task.id)}
                      <option value={task.id}>{task.name}</option>
                    {/each}
                  </select>
                </label>
              {:else}
                <p class="section-title">{selectedTask?.name}</p>
              {/if}
              <div class="ml-auto flex gap-[8px]">
                <button class="button min-w-[64px]" type="button" onclick={toggleTimer}>{intervalStart !== null ? 'Pause' : elapsed ? 'Resume' : 'Start'}</button>
                <button class="button min-w-[64px]" type="button" onclick={() => overrunMinutes = Math.min(180, (overrunMinutes || 0) + 15)}>+15m</button>
                <button class="button primary min-w-[74px]" type="button" disabled={store.busy || !logMinutes} onclick={() => submitExecution(true)}>Done</button>
              </div>
            </div>
          </section>
          <div class="relative">
            <button type="button" class="absolute right-0 top-1 rounded-sm text-xs text-ink-3 hover:underline" aria-expanded={showProgress} aria-controls="custom-progress" onclick={() => showProgress = !showProgress}>Log custom progress</button>
            <div id="custom-progress" hidden={!showProgress} class="flex flex-wrap items-end gap-2 pt-7">
              <label class="grid gap-1 text-xs text-ink-3">Effective effort (min)
                <input type="number" min="5" max="240" bind:value={logMinutes} class="focus-field w-28" />
              </label>
              <label class="grid gap-1 text-xs text-ink-3">Overrun (min)
                <input type="number" min="0" max="180" bind:value={overrunMinutes} class="focus-field w-24" />
              </label>
              <button class="button" type="button" disabled={store.busy || !logMinutes} onclick={() => submitExecution(false)}>Log Progress</button>
            </div>
          </div>
        {/if}
        <section class="flex flex-wrap items-start gap-x-[16px] gap-y-2 border-b border-line pb-[20px] pt-[30px]">
          <h2 class="section-title min-w-[72px]">Next up</h2>
          {#if gap}
            <div class="flex-1">
              <p class="font-medium">{gap.task_name}</p>
              <p class="mt-1 text-xs text-ink-3">{formatRange(gap.recommended_start, gap.recommended_end)} · {minutesLabel(gap.duration_min)}</p>
            </div>
            <button type="button" class="button min-w-[110px]" onclick={focusGapTask}>Use this gap</button>
          {:else}<p class="text-xs text-ink-3">No available gap</p>{/if}
        </section>
        <div class="overflow-x-auto">
          <table class="timeline w-full min-w-[490px] table-fixed text-left">
            <colgroup><col class="w-[76px]" /><col /><col class="w-[84px]" /><col class="w-[25%]" /></colgroup>
            <thead>
              <tr class="h-[54px] border-b border-line align-middle">
                <th scope="col"><h2 class="section-title">Timeline</h2></th>
                <th scope="col" class="pl-[18px] text-xs font-normal text-ink-3">Alertness</th>
                <th scope="col" class="text-right text-xs font-normal text-ink-3">Protection</th>
                <th scope="col" class="pr-3 text-right text-xs font-normal text-ink-3">Status</th>
              </tr>
            </thead>
            <tbody class="divide-y divide-line border-b border-line">
              {#each timeline as { id, start, end, title, block, suggested } (id)}
                {@const inProgress = !!block && !block.completed && start <= (focusStart ?? ws.settings.current_time) && end > (focusStart ?? ws.settings.current_time) && (focusStart === null ? block.kind === 'Task' : block.task_id === selectedTaskId)}
                {@const tier = block?.kind === 'Meeting' || block?.kind === 'Blocked' ? 'Fixed' : block?.protection ?? 'Flexible'}
                {@const status = block?.completed || end <= ws.settings.current_time ? 'Done' : inProgress ? 'In progress' : suggested ? 'Suggested' : tier === 'Essential' ? 'Protected' : 'Upcoming'}
                {@const alertness = circadianAlertness(ws.settings.chronotype, minuteOfDay(start))}
                <tr>
                  <td class="h-[48px] text-xs text-ink-3">{formatClock(start)}</td>
                  <td class="relative pl-[18px]">
                    <span class="absolute inset-y-0 left-0 w-0.5" style:background={alertnessTint(alertness)} title={'Estimated alertness: ' + Math.round(alertness * 100) + '%'}></span>
                    <span class="sr-only">Estimated alertness: {Math.round(alertness * 100)}%</span>
                    <button type="button" class="flex h-[36px] w-full items-center justify-between gap-2 rounded-md border border-transparent px-[10px] text-left hover:bg-muted"
                      class:bg-muted={inProgress} class:flexible-row={!inProgress && (tier === 'Flexible' || suggested)}
                      onclick={() => block ? store.inspectBlock(block) : focusGapTask()}>
                      <span class="truncate font-medium" title={title}>{title}</span>
                      <span class="shrink-0 text-xs text-ink-3">{minutesLabel(end - start)}</span>
                    </button>
                  </td>
                  <td class="text-right text-xs text-ink-3">{tier}</td>
                  <td class="pr-3 text-right text-xs text-ink-3">{status}</td>
                </tr>
              {:else}<tr><td colspan="4" class="py-4 text-xs text-ink-3">Nothing scheduled today</td></tr>{/each}
            </tbody>
          </table>
        </div>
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
    <aside class="mt-6 border-t border-line pt-4 lg:mt-0 lg:relative lg:border-t-0 lg:pl-[24px] lg:pt-[5px] lg:before:absolute lg:before:inset-y-[-22px] lg:before:left-0 lg:before:border-l lg:before:border-line" aria-labelledby="readiness-title">
      <h2 id="readiness-title" class="section-title">Readiness</h2>
      {#if ws.tasks.length === 0}<p class="mt-3 text-xs text-ink-3">No plan yet</p>
      {:else}
        <dl class="mt-[17px] divide-y divide-line border-y border-line">
          {#each [['Sleep debt',minutesLabel(phys.sleep_debt_min)],['Circadian alertness',Math.round(phys.circadian_alertness*100)+'%'],['Duration bias',phys.bias_factor.toFixed(2)+'×']] as [name,value]}
            <div class="flex min-h-[44px] items-center justify-between gap-3"><dt class="text-xs text-ink-3">{name}</dt><dd>{value}</dd></div>
          {/each}
        </dl>
        <section aria-labelledby="replan-heading" class="mt-[27px]">
          <h2 id="replan-heading" class="section-title">Quick replan</h2>
          <label class="mt-[11px] grid gap-[4px] text-xs text-ink-3">
            Disruption
            <select class="focus-field w-full" bind:value={replanMode} onchange={() => showReplan = false}>
              <option value="sudden_meeting">Fixed meeting</option>
              <option value="urgent_task">Urgent task</option>
            </select>
          </label>
          <div class="mt-[14px]">
            <label for="replan-window" class="mb-1 block text-xs text-ink-3">Window</label>
            <button id="replan-window" type="button" class="focus-field w-full text-left" aria-expanded={showReplan} aria-controls="replan-form" onclick={() => showReplan = !showReplan}>
              {replanMode === 'sudden_meeting'
                ? 'Today · ' + formatRange(parseClockToMinutes(meetingStart), parseClockToMinutes(meetingEnd))
                : 'Today · due ' + urgentDeadlineTime}
            </button>
          </div>
          {#if !showReplan}
            <button type="button" class="button mt-[18px] w-full" aria-expanded="false" aria-controls="replan-form" onclick={() => showReplan = true}>Review changes</button>
          {/if}
          <form id="replan-form" hidden={!showReplan} onsubmit={submitReplan} class="mt-4 space-y-3">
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
                  class="focus-field mt-1 w-full"
                />
              </div>

              <div class="grid grid-cols-2 gap-3">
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
                    class="focus-field mt-1 w-full"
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
                    class="focus-field mt-1 w-full"
                  />
                </div>
                <div>
                  <label for="urgent-proj" class="block text-xs font-medium text-ink-2">
                    Project
                  </label>
                  <select
                    id="urgent-proj"
                    bind:value={urgentProjectId}
                    class="focus-field mt-1 w-full"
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
                  class="focus-field mt-1 w-full"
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
                    class="focus-field mt-1 w-full"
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
                    class="focus-field mt-1 w-full"
                  />
                </div>
              </div>
            {/if}

            <div class="flex gap-2 pt-1">
              <button type="button" class="button" onclick={() => showReplan = false}>Cancel</button>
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

<style>
  [hidden] { display: none; }
  .focus-field {
    height: 30px;
    border: 1px solid var(--color-line-strong);
    border-radius: 6px;
    background: white;
    padding-inline: 9px;
    color: var(--color-ink);
    font-size: 13px;
  }
  .flexible-row { border: 1px dashed #d4d4d0; }
</style>
