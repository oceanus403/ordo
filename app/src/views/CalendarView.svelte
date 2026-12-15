<script lang="ts">
  // SPDX-License-Identifier: AGPL-3.0-only
  import { styleForActivity } from '../lib/mockEngine';
  import { store } from '../lib/store.svelte';
  import {
    DAY_MIN,
    DAY_NAMES,
    dayOf,
    formatClock,
    formatRange,
    minuteOfDay,
  } from '../lib/time';
  import type { ScheduledBlock } from '../lib/types';
  import Icon from '../components/Icon.svelte';

  const ws = $derived(store.workspace);

  let mode = $state<'24h' | 'waking'>('24h');

  const startHour = $derived(mode === '24h' ? 0 : 6);
  const endHour = $derived(mode === '24h' ? 24 : 23);
  const totalHours = $derived(endHour - startHour);
  const hourHeight = $derived(mode === '24h' ? 40 : 52);
  const gridHeight = $derived(totalHours * hourHeight);

  const hours = $derived(
    Array.from({ length: totalHours }, (_, i) => startHour + i),
  );

  const blocksByDay = $derived.by(() => {
    const map: ScheduledBlock[][] = Array.from({ length: 7 }, () => []);
    for (const block of ws?.schedule ?? []) {
      const d = dayOf(block.start);
      if (d >= 0 && d < 7) map[d].push(block);
    }
    return map;
  });

  function blockTop(min: number): number {
    const m = minuteOfDay(min);
    return ((m - startHour * 60) / 60) * hourHeight;
  }

  function blockHeight(start: number, end: number): number {
    const clampedStart = Math.max(startHour * 60, minuteOfDay(start));
    const endMod = end % DAY_MIN === 0 && end > start ? DAY_MIN : minuteOfDay(end);
    const clampedEnd = Math.min(endHour * 60, endMod);
    return Math.max(18, ((clampedEnd - clampedStart) / 60) * hourHeight);
  }

  function isVisible(block: ScheduledBlock): boolean {
    const s = minuteOfDay(block.start);
    const e = block.end % DAY_MIN === 0 && block.end > block.start ? DAY_MIN : minuteOfDay(block.end);
    return e > startHour * 60 && s < endHour * 60;
  }

  const currentDay = $derived(ws ? dayOf(ws.settings.current_time) : 0);
  const currentTimeTop = $derived(
    ws ? ((minuteOfDay(ws.settings.current_time) - startHour * 60) / 60) * hourHeight : -1,
  );
</script>

{#if ws}
  <div class="space-y-4">
    <!-- Header -->
    <div class="flex flex-wrap items-end justify-between gap-4 border-b border-line pb-4">
      <div>
        <p class="font-mono text-xs uppercase tracking-[0.14em] text-ink-3">
          7-Day Holistic Horizon
        </p>
        <h1 class="mt-1 font-serif text-3xl font-medium tracking-tight text-ink">
          Calendar
        </h1>
      </div>

      <div class="flex flex-wrap items-center gap-2.5">
        <div class="inline-flex rounded-lg border border-line bg-surface p-0.5" role="group" aria-label="Calendar hours range">
          <button
            type="button"
            onclick={() => (mode = '24h')}
            class="rounded-md px-3 py-1.5 text-xs font-medium {mode === '24h'
              ? 'bg-ink text-surface'
              : 'text-ink-2 hover:text-ink'}"
          >
            24h Holistic
          </button>
          <button
            type="button"
            onclick={() => (mode = 'waking')}
            class="rounded-md px-3 py-1.5 text-xs font-medium {mode === 'waking'
              ? 'bg-ink text-surface'
              : 'text-ink-2 hover:text-ink'}"
          >
            Waking (06–23)
          </button>
        </div>

        <button
          type="button"
          disabled={store.busy}
          onclick={() => store.runAutoSchedule()}
          class="inline-flex items-center gap-1.5 rounded-lg border border-line-strong bg-surface px-3 py-1.5 text-xs font-medium text-ink hover:bg-muted disabled:opacity-50"
        >
          <Icon name="refresh" size={14} />
          Re-Schedule
        </button>
      </div>
    </div>

    <!-- Scrollable 7-day grid -->
    <div class="overflow-x-auto rounded-xl border border-line bg-surface">
      <div class="min-w-[820px]">
        <!-- Day headers -->
        <div class="grid grid-cols-[56px_repeat(7,minmax(0,1fr))] border-b border-line bg-canvas/70">
          <div class="px-2 py-2.5 font-mono text-[11px] text-ink-3">Time</div>
          {#each DAY_NAMES as dayName, dayIdx}
            <div
              class="border-l border-line px-2.5 py-2.5 text-center font-mono text-xs font-semibold {dayIdx ===
              currentDay
                ? 'bg-accent-soft text-accent'
                : 'text-ink'}"
            >
              {dayName}
            </div>
          {/each}
        </div>

        <!-- Time body -->
        <div class="grid grid-cols-[56px_repeat(7,minmax(0,1fr))]">
          <!-- Hour rail -->
          <div class="relative border-r border-line bg-canvas/40" style:height={`${gridHeight}px`}>
            {#each hours as hr, idx}
              <div
                class="absolute right-2 -translate-y-1/2 font-mono text-[11px] text-ink-3 tabular-nums"
                style:top={`${idx * hourHeight + 10}px`}
              >
                {formatClock(hr * 60)}
              </div>
            {/each}
          </div>

          <!-- 7 Day columns -->
          {#each DAY_NAMES as dayName, dayIdx}
            <div
              class="relative border-l border-line first:border-l-0"
              style:height={`${gridHeight}px`}
              aria-label={`${dayName} schedule`}
            >
              <!-- Hour guide lines -->
              {#each hours as _, idx}
                <div
                  class="pointer-events-none absolute inset-x-0 border-t border-line/60"
                  style:top={`${idx * hourHeight}px`}
                ></div>
              {/each}

              <!-- Current time line -->
              {#if dayIdx === currentDay && currentTimeTop >= 0 && currentTimeTop <= gridHeight}
                <div
                  class="pointer-events-none absolute inset-x-0 z-20 border-t-2 border-danger"
                  style:top={`${currentTimeTop}px`}
                  aria-hidden="true"
                ></div>
              {/if}

              <!-- Blocks -->
              {#each blocksByDay[dayIdx].filter(isVisible) as block (block.id)}
                {@const proj =
                  block.project_id != null
                    ? store.projectsById.get(block.project_id)
                    : undefined}
                {@const st = styleForActivity(block.kind, proj?.color)}
                {@const top = Math.max(0, blockTop(block.start))}
                {@const height = blockHeight(block.start, block.end)}
                <button
                  type="button"
                  onclick={() => store.inspectBlock(block)}
                  class="absolute inset-x-1 z-10 overflow-hidden rounded-md border px-1.5 py-1 text-left hover:z-30 hover:shadow-md {block.kind ===
                  'Blocked'
                    ? 'blocked-hatch'
                    : ''}"
                  style:top={`${top}px`}
                  style:height={`${height}px`}
                  style:background-color={block.kind === 'Blocked' ? undefined : st.bg}
                  style:border-color={st.border}
                  style:border-left-width="3px"
                  style:color={st.text}
                >
                  <p class="truncate text-[11px] font-semibold leading-tight">
                    {block.title}
                  </p>
                  {#if height >= 32}
                    <p class="mt-0.5 truncate font-mono text-[10px] opacity-85 tabular-nums">
                      {formatRange(block.start, block.end)}
                    </p>
                  {/if}
                  <span class="sr-only">
                    {height < 32 ? ` ${formatRange(block.start, block.end)}` : ''} ({block.kind}, {dayName})
                  </span>
                </button>
              {/each}
            </div>
          {/each}
        </div>
      </div>
    </div>
  </div>
{/if}
