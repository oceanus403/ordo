<script lang="ts">
  // SPDX-License-Identifier: AGPL-3.0-only
  import { circadianAlertness } from '../lib/mockEngine';
  import { store } from '../lib/store.svelte';
  import { DAY_MIN, DAY_NAMES, dayOf, formatClock, formatRange, minuteOfDay, workspaceDate } from '../lib/time';

  const ws = $derived(store.workspace);
  let mode = $state<'24h' | 'waking'>('waking');
  let weekOffset = $state(0);
  const dates = $derived(DAY_NAMES.map((_, day) => workspaceDate(weekOffset * 7 + day)));
  const weekLabel = $derived.by(() => {
    const first = dates[0], last = dates[6];
    const formatDate = (date: Date) => date.toLocaleDateString('en-GB', { day: 'numeric', month: 'long' });
    return (first.getMonth() === last.getMonth() ? first.getDate() : formatDate(first)) + '–' + formatDate(last);
  });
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
  const daySegments = $derived(DAY_NAMES.map((_, day) => {
    const origin = day*DAY_MIN;
    return (weekOffset === 0 ? ws?.schedule ?? [] : []).flatMap(block => {
      const from = Math.max(0, block.start-origin), to = Math.min(DAY_MIN, block.end-origin);
      return to > from ? [{block,from,to}] : [];
    });
  }));
  const visibleSegments = $derived(daySegments.map((segments) => segments.filter(({from, to, block}) =>
    to > start && from < end && !(mode === 'waking' && block.kind === 'Sleep' && (from < start || to > end)))));
  const gridPositions = $derived.by(() => {
    const labelHeight = 22;
    const rates = Array.from({length: end - start}, (_, i) =>
      mode === 'waking' && start + i >= 660 && start + i < 840 ? 72 / 60 : 28 / 60);
    const occupied = new Uint8Array(rates.length);
    const baseHeight = rates.reduce((sum, rate) => sum + rate, 0);
    // All columns share the same scale, including any short interval expanded to fit its label.
    for (const segments of visibleSegments) {
      for (const {from, to} of segments) {
        const low = Math.max(start, from) - start;
        const high = Math.min(end, to) - start;
        const first = Math.floor(low), last = Math.ceil(high);
        let height = 0;
        for (let i = first; i < last; i++) {
          occupied[i] = 1;
          height += rates[i] * (Math.min(high, i + 1) - Math.max(low, i));
        }
        if (height < labelHeight) {
          const minRate = labelHeight / (high - low);
          for (let i = first; i < last; i++) rates[i] = Math.max(rates[i], minRate);
        }
      }
    }
    const excess = rates.reduce((sum, rate) => sum + rate, 0) - baseHeight;
    const canCompress = (rate: number, i: number) => !occupied[i] && rate === 28 / 60 &&
      (mode !== 'waking' || i < rates.length - 30);
    const spare = rates.reduce((count, rate, i) => count + Number(canCompress(rate, i)), 0);
    const reduceBy = spare ? Math.min(Math.max(0, excess) / spare, 10 / 60) : 0;
    const positions = [0];
    rates.forEach((rate, i) => {
      positions.push(positions[positions.length - 1] + rate - (canCompress(rate, i) ? reduceBy : 0));
    });
    return positions;
  });
  function y(minute: number) {
    const offset = minute - start;
    const index = Math.floor(offset);
    return gridPositions[index] + (offset % 1 ? (gridPositions[index + 1] - gridPositions[index]) * (offset % 1) : 0);
  }
  function tint(alertness: number) {
    return alertness >= .85 ? '#9A9A96' : alertness >= .75 ? '#C8C8C4' : '#E5E5E2';
  }
</script>

{#if ws}
  <h1 class="page-title" aria-label="Calendar">{weekLabel}</h1>
  <p class="mt-[4px] text-xs leading-[15px] text-ink-3">{mode === 'waking' ? 'Local time · 06:00–23:30 · 11:00–14:00 expanded' : 'Local time · 24-hour view'}</p>
  <div class="mb-[25px] mt-[26px] flex flex-wrap items-center gap-[12px]">
    <div class="flex items-center gap-1.5" role="group" aria-label="Week navigation">
      <button type="button" class="button min-w-[64px]" onclick={() => weekOffset = 0}>Today</button>
      {#each [-1, 1] as direction}
        <button type="button" class="button week-arrow" aria-label={direction < 0 ? 'Previous week' : 'Next week'} onclick={() => weekOffset += direction}>
          <svg aria-hidden="true" width="10" height="14" viewBox="0 0 10 14" fill="none">
            <path d={direction < 0 ? 'M7 1 3 7l4 6' : 'M3 1l4 6-4 6'} stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" />
          </svg>
        </button>
      {/each}
    </div>
    <ul class="flex flex-wrap gap-x-2.5 gap-y-1 text-xs text-ink-3" aria-label="Calendar categories">
      {#each categories as [label,kind]}
        <li class="flex items-center gap-1.5"><span class="calendar-tone size-2 rounded-xs border" data-kind={kind}></span>{label}</li>
      {/each}
    </ul>
    <div class="ml-auto flex gap-1.5" role="group" aria-label="Calendar hours range">
      <button class="button min-w-[52px]" type="button" aria-pressed={mode === '24h'} onclick={() => mode = '24h'}>24 h</button>
      <button class="button min-w-[70px]" type="button" aria-pressed={mode === 'waking'} onclick={() => mode = 'waking'} aria-label="Waking (06–23)">Waking</button>
    </div>
  </div>
  {#if weekOffset !== 0}
    <p class="mb-2 text-xs text-ink-3">Only the current planning week has a schedule.</p>
  {/if}
  <div class="overflow-x-auto">
    <div class="min-w-[840px] border border-line">
      <div class="calendar-grid border-b border-line text-xs">
        <span></span>
        {#each DAY_NAMES as name, day}
          <span class="border-l border-line px-2 leading-[22px]" class:bg-muted={weekOffset === 0 && day === today}>{name} {dates[day].getDate()}</span>
        {/each}
      </div>
      {#if mode === 'waking'}
        <div class="calendar-grid calendar-tone border-b !border-line text-xs" data-kind="sleep">
          <span class="px-2 leading-[20px]">Sleep</span>
          {#each daySegments as segments, day}
            {@const morning = segments.find(({block, from}) => block.kind === 'Sleep' && from < start)}
            {@const priorEvening = daySegments[day - 1]?.find(({block, to}) => block.kind === 'Sleep' && to === DAY_MIN)}
            {@const evening = segments.find(({block, to}) => block.kind === 'Sleep' && to > end)}
            {@const overnight = morning ?? evening}
            <div class="min-w-0 border-l border-line px-2 leading-[20px]">
              {#if overnight}
                {@const nightStart = priorEvening && morning?.from === 0 ? priorEvening.block.start : overnight.block.start}
                <button type="button" class="block w-full truncate text-left hover:underline" onclick={() => store.inspectBlock(overnight.block)}>{formatRange(nightStart, overnight.block.end)}</button>
              {:else}
                <span aria-label="No sleep scheduled">—</span>
              {/if}
            </div>
          {/each}
        </div>
      {/if}
      <div class="calendar-grid">
        <div class="relative" style:height={y(end)+'px'}>
          {#each hours as hour}
            <div class="absolute inset-x-0 border-t border-line pl-[6px] pt-px text-xs leading-[14px] text-ink-3" style:top={y(hour)+'px'}>{formatClock(hour)}</div>
            <div class="absolute right-[2px] w-[3px]" aria-hidden="true" title="Estimated circadian alertness"
              style:top={y(hour)+'px'} style:height={y(Math.min(hour+60,end))-y(hour)+'px'}
              style:background={tint(circadianAlertness(ws.settings.chronotype, hour))}></div>
          {/each}
          {#if weekOffset === 0 && nowMinute >= start && nowMinute < end}
            <span class="absolute right-[5px] z-10 -translate-y-1/2 rounded-[4px] bg-danger px-[2px] text-xs leading-[17px] text-white" style:top={y(nowMinute)+'px'}>{formatClock(nowMinute)}</span>
          {/if}
        </div>
        {#each DAY_NAMES as name, day}
          <div class="relative border-l border-line" aria-label={name+' schedule'} style:height={y(end)+'px'}>
            {#each hours as hour}<div class="pointer-events-none absolute inset-x-0 border-t border-line" style:top={y(hour)+'px'}></div>{/each}
            {#if weekOffset === 0 && day === today && nowMinute >= start && nowMinute < end}
              <div class="pointer-events-none absolute inset-x-0 border-t border-danger" style:top={y(nowMinute)+'px'}></div>
            {/if}
            {#each visibleSegments[day] as {block,from,to} (block.id)}
              {@const top = y(Math.max(start,from))}
              {@const height = y(Math.min(end,to))-top}
              <button type="button" data-kind={activity[block.kind]}
                class="calendar-tone absolute inset-x-[3px] flex items-start overflow-hidden rounded-md border px-1.5 py-[3px] text-left text-xs leading-[14px] hover:z-10 focus:z-10"
                class:border-dashed={block.protection === 'Flexible' || block.protection === 'Discretionary'}
                style:top={top+'px'} style:height={height+'px'}
                aria-label={block.title+' · '+formatRange(block.start,block.end)} title={block.title+' · '+formatRange(block.start,block.end)}
                onclick={() => store.inspectBlock(block)}>
                <span class="min-w-0 truncate">{block.title}</span>
              </button>
            {/each}
          </div>
        {/each}
      </div>
    </div>
    <p class="pl-[6px] text-xs leading-[14px] text-ink-3">{mode === 'waking' ? '23:30' : '24:00'}</p>
  </div>
{/if}

<style>
  .calendar-grid { display: grid; grid-template-columns: 85px repeat(7, minmax(0, 1fr)); }
  .week-arrow { width: 30px; padding-inline: 0; }
</style>
