<script lang="ts">
  // SPDX-License-Identifier: AGPL-3.0-only
  import { circadianAlertness } from '../lib/mockEngine';
  import { store } from '../lib/store.svelte';
  import { DAY_MIN, DAY_NAMES, dayOf, formatClock, formatRange, minuteOfDay } from '../lib/time';

  const ws = $derived(store.workspace);
  let mode = $state<'24h' | 'waking'>('waking');
  const start = $derived(mode === 'waking' ? 360 : 0);
  const end = $derived(mode === 'waking' ? 1410 : DAY_MIN);
  const hours = $derived(Array.from({length: Math.ceil((end-start)/60)}, (_, i) => start+i*60));
  const now = $derived(ws?.settings.current_time ?? 0);
  const today = $derived(dayOf(now));
  const nowMinute = $derived(minuteOfDay(now));
  const categories = [
    ['Task','task'], ['Sleep','sleep'], ['Meal','meal'], ['Recovery','recovery'],
    ['Discretionary','free'], ['Fixed meeting','fixed'],
  ];
  const activity = {Task:'task',Sleep:'sleep',Meal:'meal',Recovery:'recovery',Routine:'recovery',Discretionary:'free',Meeting:'fixed',Blocked:'fixed'};
  function y(minute: number) {
    const expanded = mode === 'waking' ? 44 * Math.min(3, Math.max(0, (minute-660)/60)) : 0;
    return (minute-start)/60 * 28 + expanded;
  }
  const daySegments = $derived(DAY_NAMES.map((_, day) => {
    const origin = day*DAY_MIN;
    return (ws?.schedule ?? []).flatMap(block => {
      const from = Math.max(0, block.start-origin), to = Math.min(DAY_MIN, block.end-origin);
      return to > from ? [{block,from,to}] : [];
    });
  }));
</script>

{#if ws}
  <h1 class="page-title">Calendar</h1>
  <p class="mt-1 text-xs text-ink-3">{mode === 'waking' ? 'Local time · 06:00–23:30 · 11:00–14:00 expanded' : 'Local time · 24-hour view'}</p>
  <div class="my-4 flex flex-wrap items-center justify-between gap-3">
    <ul class="flex flex-wrap gap-x-4 gap-y-1 text-xs text-ink-3" aria-label="Calendar categories">
      {#each categories as [label,kind]}
        <li class="flex items-center gap-1.5"><span class="calendar-tone size-2 rounded-xs border" data-kind={kind}></span>{label}</li>
      {/each}
    </ul>
    <div class="flex gap-1.5" role="group" aria-label="Calendar hours range">
      <button class="button" type="button" aria-pressed={mode === '24h'} onclick={() => mode = '24h'}>24 h</button>
      <button class="button" type="button" aria-pressed={mode === 'waking'} onclick={() => mode = 'waking'} aria-label="Waking (06–23)">Waking</button>
    </div>
  </div>
  <div class="overflow-x-auto border border-line">
    <div class="min-w-[840px]">
      <div class="calendar-grid border-b border-line text-xs">
        <span></span>
        {#each DAY_NAMES as name, day}
          <span class="border-l border-line px-2 py-1.5" class:bg-muted={day === today}>{name}</span>
        {/each}
      </div>
      {#if mode === 'waking'}
        <div class="calendar-grid calendar-tone border-b border-line text-xs" data-kind="sleep">
          <span class="px-2 py-1">Sleep</span>
          {#each daySegments as segments}
            {@const overnight = segments.filter(({block,from,to}) => block.kind === 'Sleep' && (from < start || to > end))}
            <div class="min-w-0 border-l border-line px-2 py-1">
              {#each overnight as {block} (block.id)}
                <button type="button" class="block truncate hover:underline" onclick={() => store.inspectBlock(block)}>{formatRange(block.start,block.end)}</button>
              {:else}
                <span aria-label="No sleep scheduled">—</span>
              {/each}
            </div>
          {/each}
        </div>
      {/if}
      <div class="calendar-grid">
        <div class="relative" style:height={y(end)+'px'}>
          {#each hours as hour}
            <div class="absolute inset-x-0 border-t border-line pl-2 pt-px text-xs text-ink-3" style:top={y(hour)+'px'}>{formatClock(hour)}</div>
            <div class="absolute right-0 w-[3px] bg-ink" aria-hidden="true" title="Estimated circadian alertness"
              style:top={y(hour)+'px'} style:height={y(Math.min(hour+60,end))-y(hour)+'px'}
              style:opacity={circadianAlertness(ws.settings.chronotype, hour)}></div>
          {/each}
          {#if nowMinute >= start && nowMinute < end}
            <span class="absolute right-1 z-10 -translate-y-1/2 rounded-sm bg-danger px-1 text-xs text-white" style:top={y(nowMinute)+'px'}>{formatClock(nowMinute)}</span>
          {/if}
        </div>
        {#each DAY_NAMES as name, day}
          <div class="relative border-l border-line" aria-label={name+' schedule'} style:height={y(end)+'px'}>
            {#each hours as hour}<div class="pointer-events-none absolute inset-x-0 border-t border-line" style:top={y(hour)+'px'}></div>{/each}
            {#if day === today && nowMinute >= start && nowMinute < end}
              <div class="pointer-events-none absolute inset-x-0 border-t border-danger" style:top={y(nowMinute)+'px'}></div>
            {/if}
            {#each daySegments[day].filter(({from,to,block}) => to > start && from < end && !(mode === 'waking' && block.kind === 'Sleep' && (from < start || to > end))) as {block,from,to} (block.id)}
              {@const top = y(Math.max(start,from))}
              {@const height = y(Math.min(end,to))-top}
              <button type="button" data-kind={activity[block.kind]}
                class="calendar-tone absolute inset-x-[3px] overflow-hidden rounded-md border px-1.5 text-left text-xs leading-[14px] hover:z-10 focus:z-10"
                class:border-dashed={block.protection === 'Flexible' || block.protection === 'Discretionary'}
                style:top={top+'px'} style:height={height+'px'}
                aria-label={block.title+' · '+formatRange(block.start,block.end)} title={block.title+' · '+formatRange(block.start,block.end)}
                onclick={() => store.inspectBlock(block)}>
                <span class="block truncate">{block.title}</span>
                {#if height >= 32}<span class="block truncate">{formatRange(block.start,block.end)}</span>{/if}
              </button>
            {/each}
          </div>
        {/each}
      </div>
    </div>
  </div>
{/if}
