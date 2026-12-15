<script lang="ts">
  // SPDX-License-Identifier: AGPL-3.0-only
  import { styleForActivity } from '../lib/mockEngine';
  import { store } from '../lib/store.svelte';
  import { formatDayTime, formatDuration, formatRange } from '../lib/time';
  import Icon from './Icon.svelte';

  const block = $derived(store.inspectedBlock);
  const project = $derived(
    block?.project_id != null ? store.projectsById.get(block.project_id) : undefined,
  );
  const style = $derived(block ? styleForActivity(block.kind, project?.color) : null);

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

{#if block && style}
  <div
    class="fixed inset-0 z-50 flex items-center justify-center bg-ink/40 p-4 backdrop-blur-[2px]"
    role="presentation"
    onclick={(e) => {
      if (e.target === e.currentTarget) store.inspectBlock(null);
    }}
  >
    <div
      class="w-full max-w-md rounded-xl border border-line-strong bg-surface p-5 shadow-xl"
      role="dialog"
      aria-modal="true"
      aria-labelledby="inspector-title"
    >
      <div class="flex items-start justify-between gap-3">
        <div class="min-w-0">
          <div class="flex flex-wrap items-center gap-2">
            <span
              class="inline-flex items-center rounded px-2 py-0.5 text-xs font-medium"
              style:background-color={block.kind === 'Task' ? '#ece8df' : style.badge}
              style:color={block.kind === 'Task' ? '#1c1917' : style.text}
            >
              {block.kind}
            </span>
            <span class="font-mono text-xs text-ink-3">{block.protection}</span>
            {#if project}
              <span class="inline-flex items-center gap-1.5 text-xs font-medium text-ink-2">
                <span
                  class="h-2 w-2 rounded-full"
                  style:background-color={project.color}
                  aria-hidden="true"
                ></span>
                {project.name}
              </span>
            {/if}
          </div>
          <h2 id="inspector-title" class="mt-2 font-serif text-xl font-medium text-ink">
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

      <dl class="mt-4 grid grid-cols-3 gap-2 rounded-lg border border-line bg-canvas/70 p-3 text-xs">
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
