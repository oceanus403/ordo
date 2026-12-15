<script lang="ts">
  // SPDX-License-Identifier: AGPL-3.0-only
  import { circadianAlertness } from '../lib/mockEngine';
  import { store } from '../lib/store.svelte';
  import { expectedPertMinutes, formatDayTime, formatDuration, formatRange, minuteOfDay, WEEK_MIN } from '../lib/time';
  import Icon from './Icon.svelte';

  const block = $derived(store.inspectedBlock);
  const project = $derived(
    block?.project_id != null ? store.projectsById.get(block.project_id) : undefined,
  );
  const ws = $derived(store.workspace);
  const task = $derived(block?.task_id == null ? undefined : store.tasksById.get(block.task_id));
  const perturbation = $derived(block && ws ? ws.schedule.filter((entry) =>
    entry.id !== block.id && entry.start < block.end + 15 && entry.end > block.end
  ) : []);
  const deadlineRisk = $derived(!!(block && task?.deadline != null && block.end + 15 > task.deadline));
  const horizonRisk = $derived(!!(block && block.end + 15 > WEEK_MIN));

  let effortMin = $state(30);
  let overrunMin = $state(0);

  $effect(() => {
    if (block) {
      effortMin = Math.max(15, block.end - block.start);
      overrunMin = 0;
    }
  });

  async function logProgress(completed: boolean) {
    if (!block || block.task_id === null) return;
    await store.recordExecution({
      task_id: block.task_id,
      start: block.start,
      end: block.end + overrunMin,
      effort_minutes: effortMin,
      completed,
      overrun_minutes: overrunMin,
    });
    store.inspectBlock(null);
  }

  function jumpToReplan() {
    store.inspectBlock(null);
    store.setView('today');
  }
</script>

{#if block && ws}
  <div
    class="fixed inset-0 z-50 flex justify-end bg-ink/30"
    role="presentation"
    onclick={(e) => {
      if (e.target === e.currentTarget) store.inspectBlock(null);
    }}
  >
    <div
      class="h-full w-full max-w-[430px] overflow-y-auto border-l border-line bg-surface p-6"
      role="dialog"
      aria-modal="true"
      aria-labelledby="inspector-title"
    >
      <div class="flex items-start justify-between gap-3">
        <div class="min-w-0">
          <div class="flex flex-wrap items-center gap-2">
            <span class="text-xs text-ink-3">{block.kind}</span>
            <span class="font-mono text-xs text-ink-3">{block.protection}</span>
            {#if project}
              <span class="inline-flex items-center gap-1.5 text-xs font-medium text-ink-2">

                {project.name}
              </span>
            {/if}
          </div>
          <h2 id="inspector-title" class="mt-2 page-title">
            {block.title}
          </h2>
          <p class="mt-1 font-mono text-xs text-ink-2 tabular-nums">
            {formatDayTime(block.start)} · {formatRange(block.start, block.end)} ({formatDuration(block.end - block.start)})
          </p>
        </div>

        <button
          type="button"
          onclick={() => store.inspectBlock(null)}
          class="rounded-md p-1.5 text-ink-2 hover:bg-muted hover:text-ink"
          aria-label="Close inspector"
        >
          <Icon name="x" size={18} />
        </button>
      </div>

      <dl class="mt-4 grid grid-cols-3 gap-2 border-y border-line py-3 text-xs">
        <div>
          <dt class="text-ink-3">Cognitive Load</dt>
          <dd class="mt-0.5 font-mono font-medium text-ink tabular-nums">
            {Math.round(block.cognitive_load * 100)}%
          </dd>
        </div>
        <div>
          <dt class="text-ink-3">Progress</dt>
          <dd class="mt-0.5 font-mono font-medium text-ink tabular-nums">
            {formatDuration(block.progress_done)} / {formatDuration(block.expected_duration)}
          </dd>
        </div>
        <div>
          <dt class="text-ink-3">Status</dt>
          <dd class="mt-0.5 font-medium text-ink">
            {block.completed ? 'Done' : 'Scheduled'}
          </dd>
        </div>
      </dl>

      <section class="mt-4" aria-labelledby="why-here-heading">
        <h3 id="why-here-heading" class="section-title">Why here</h3>
        <dl class="mt-2 divide-y divide-line text-xs">
          <div class="flex justify-between gap-3 py-2"><dt>Estimated circadian alertness</dt><dd>{Math.round(circadianAlertness(ws.settings.chronotype, minuteOfDay(block.start)) * 100)}%</dd></div>
          {#if task}
            <div class="flex justify-between gap-3 py-2"><dt>Deadline</dt><dd>{task.deadline === null ? 'None' : formatDayTime(task.deadline)}</dd></div>
            <div class="flex justify-between gap-3 py-2"><dt>Dependencies</dt><dd class="text-right">{task.dependencies.map((id) => {
              const dependency = store.tasksById.get(id);
              const slots = ws.schedule.filter((entry) => entry.task_id === id);
              const satisfied = dependency?.completed || (slots.length > 0 && slots.every((entry) => entry.end <= block.start));
              return (dependency?.name ?? '#' + id) + (satisfied ? ' ✓' : ' (unresolved)');
            }).join(', ') || 'None'}</dd></div>
            {#if task.deadline !== null}
              {@const slack = task.deadline - Math.max(block.end, ...ws.schedule.filter((entry) => entry.task_id === task.id).map((entry) => entry.end))}
              <div class="flex justify-between gap-3 py-2"><dt>Remaining slack</dt><dd class:text-danger={slack < 0}>{slack} min</dd></div>
            {/if}
          {:else}
            <div class="flex justify-between gap-3 py-2"><dt>Placement</dt><dd>{block.kind === 'Blocked' || block.kind === 'Meeting' ? 'Fixed calendar time' : 'Scheduled activity'}</dd></div>
          {/if}
        </dl>
      </section>
      {#if task}
        {@const max = Math.max(task.duration.pessimistic, 1)}
        <section class="mt-4 border-t border-line pt-3">
          <h3 class="section-title">PERT range</h3>
          <p class="mt-1 text-xs text-ink-3">{task.duration.optimistic} / {task.duration.likely} / {task.duration.pessimistic} min</p>
          <div class="relative my-2 h-1 bg-line" aria-hidden="true">
            <span class="absolute inset-y-0 right-0 bg-quiet" style:left={task.duration.optimistic/max*100+'%'}></span>
            <span class="absolute -top-0.5 h-2 w-px bg-ink" style:left={Math.min(100, expectedPertMinutes(task.duration)/max*100)+'%'}></span>
          </div>
        </section>
      {/if}
      <section class="mt-4 border-t border-line pt-3">
        <h3 class="section-title">Schedule impact · +15 min</h3>
        <p class="mt-1 text-xs">New end: {formatDayTime(block.end + 15)}</p>
        {#if horizonRisk}<p class="mt-1 text-xs text-danger">Extends beyond this week.</p>{/if}
        {#if deadlineRisk}<p class="mt-1 text-xs text-danger">Extends past the deadline.</p>{/if}
        {#each perturbation as entry (entry.id)}
          <p class="mt-1 text-xs text-danger">Overlaps {entry.title} · {formatRange(entry.start, entry.end)}{entry.protection === 'Flexible' || entry.protection === 'Discretionary' ? ' (would need to move)' : ' (protected)'}</p>
        {:else}
          {#if !horizonRisk && !deadlineRisk}<p class="mt-1 text-xs text-ink-3">No overlap with another block.</p>{/if}
        {/each}
      </section>

      {#if block.task_id !== null && !block.completed}
        <div class="mt-4 space-y-3 border-t border-line pt-4">
          <div class="grid grid-cols-2 gap-3">
            <div>
              <label for="insp-effort" class="block text-xs font-medium text-ink-2">
                Log Effort (min)
              </label>
              <input
                id="insp-effort"
                type="number"
                min="5"
                max="360"
                step="5"
                bind:value={effortMin}
                class="mt-1 w-full rounded-md border border-line-strong bg-surface px-2.5 py-1.5 font-mono text-sm text-ink tabular-nums"
              />
            </div>
            <div>
              <label for="insp-overrun" class="block text-xs font-medium text-ink-2">
                Overrun (min)
              </label>
              <input
                id="insp-overrun"
                type="number"
                min="0"
                max="180"
                step="5"
                bind:value={overrunMin}
                class="mt-1 w-full rounded-md border border-line-strong bg-surface px-2.5 py-1.5 font-mono text-sm text-ink tabular-nums"
              />
            </div>
          </div>

          <div class="flex flex-wrap items-center justify-between gap-2 pt-1">
            <button
              type="button"
              onclick={jumpToReplan}
              class="rounded-md border border-line-strong bg-surface px-3 py-1.5 text-xs font-medium text-ink hover:bg-muted"
            >
              Dynamic Replan
            </button>
            <div class="flex items-center gap-2">
              <button
                type="button"
                disabled={store.busy}
                onclick={() => logProgress(false)}
                class="rounded-md border border-line-strong bg-surface px-3 py-1.5 text-xs font-medium text-ink hover:bg-muted"
              >
                Log Progress
              </button>
              <button
                type="button"
                disabled={store.busy}
                onclick={() => logProgress(true)}
                class="rounded-md bg-accent px-3 py-1.5 text-xs font-medium text-white hover:bg-accent-hover"
              >
                Mark Complete
              </button>
            </div>
          </div>
        </div>
      {:else}
        <div class="mt-4 flex justify-end border-t border-line pt-3">
          <button
            type="button"
            onclick={() => store.inspectBlock(null)}
            class="rounded-md border border-line-strong bg-surface px-3.5 py-1.5 text-xs font-medium text-ink hover:bg-muted"
          >
            Done
          </button>
        </div>
      {/if}
    </div>
  </div>
{/if}
