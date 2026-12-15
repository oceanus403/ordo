<script lang="ts">
  // SPDX-License-Identifier: AGPL-3.0-only
  import { store } from '../lib/store.svelte';
  import { DAY_NAMES, formatDayTime, formatRange, makeMinute } from '../lib/time';
  import type { Chronotype } from '../lib/types';
  import Icon from '../components/Icon.svelte';

  const ws = $derived(store.workspace);

  let blockTitle = $state('');
  let blockKind = $state<'Meeting' | 'Blocked'>('Blocked');
  let blockDay = $state(0);
  let blockStart = $state('14:00');
  let blockEnd = $state('15:00');

  const chronotypes: Array<{ id: Chronotype; label: string; detail: string }> = [
    { id: 'early_bird', label: 'Early Bird', detail: 'Peak 09:00 · Sleep 22:00' },
    { id: 'balanced', label: 'Balanced', detail: 'Peak 10:30 · Sleep 23:00' },
    { id: 'night_owl', label: 'Night Owl', detail: 'Peak 14:30 · Sleep 00:30' },
  ];

  async function setChronotype(c: Chronotype) {
    await store.updateSettings({ chronotype: c });
  }

  async function toggleHolistic() {
    if (!ws) return;
    await store.updateSettings({ holistic_24h: !ws.settings.holistic_24h });
  }

  async function updateFocusCap(event: Event) {
    const val = Number((event.currentTarget as HTMLInputElement).value);
    if (!Number.isNaN(val)) {
      await store.updateSettings({ sustainable_focus_cap_min: val });
    }
  }

  async function updateSleepTarget(event: Event) {
    const val = Number((event.currentTarget as HTMLInputElement).value);
    if (!Number.isNaN(val)) {
      await store.updateSettings({ target_sleep_min: Math.round(val * 60) });
    }
  }

  async function addBlock(event: SubmitEvent) {
    event.preventDefault();
    if (!blockTitle.trim()) return;
    const start = makeMinute(blockDay, blockStart);
    const end = Math.max(start + 15, makeMinute(blockDay, blockEnd));
    await store.addCalendarBlock({
      title: blockTitle.trim(),
      kind: blockKind,
      start,
      end,
    });
    blockTitle = '';
  }

  function exportWorkspace() {
    if (!ws) return;
    const blob = new Blob([JSON.stringify(ws, null, 2)], { type: 'application/json' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = 'ordo-workspace.json';
    a.click();
    URL.revokeObjectURL(url);
    store.flash('Workspace exported');
  }
</script>

{#if ws}
  <div class="space-y-6">
    <!-- Header -->
    <div class="border-b border-line pb-4">
      <p class="font-mono text-xs uppercase tracking-[0.14em] text-ink-3">
        Physiology &amp; Constraints
      </p>
      <h1 class="mt-1 font-serif text-3xl font-medium tracking-tight text-ink">
        Settings
      </h1>
    </div>

    <div class="grid grid-cols-1 gap-6 xl:grid-cols-12">
      <!-- Left: Rhythm & Constraints -->
      <section aria-labelledby="rhythm-heading" class="space-y-5 rounded-xl border border-line bg-surface p-5 xl:col-span-6">
        <h2 id="rhythm-heading" class="font-serif text-xl font-medium text-ink">
          Rhythm &amp; Focus Guardrails
        </h2>

        <fieldset>
          <legend class="text-xs font-medium text-ink-2">Chronotype</legend>
          <div class="mt-2 grid grid-cols-1 gap-2 sm:grid-cols-3">
            {#each chronotypes as item}
              <button
                type="button"
                onclick={() => setChronotype(item.id)}
                aria-pressed={ws.settings.chronotype === item.id}
                class="rounded-lg border p-3 text-left transition-colors {ws.settings.chronotype ===
                item.id
                  ? 'border-accent bg-accent-soft text-ink'
                  : 'border-line bg-canvas/40 text-ink-2 hover:border-line-strong'}"
              >
                <span class="block text-sm font-semibold text-ink">{item.label}</span>
                <span class="mt-1 block font-mono text-[11px] text-ink-3">{item.detail}</span>
              </button>
            {/each}
          </div>
        </fieldset>

        <div class="flex items-center justify-between rounded-lg border border-line bg-canvas/50 px-3.5 py-3">
          <div>
            <p class="text-sm font-medium text-ink">Holistic 24h Mode</p>
            <p class="text-xs text-ink-3">Schedule sleep, meals, recovery, and discretionary rest</p>
          </div>
          <button
            type="button"
            role="switch"
            aria-checked={ws.settings.holistic_24h}
            aria-label="Toggle holistic 24h mode"
            onclick={toggleHolistic}
            class="relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors {ws
              .settings.holistic_24h
              ? 'bg-accent'
              : 'bg-line-strong'}"
          >
            <span
              class="inline-block h-4 w-4 transform rounded-full bg-white transition-transform {ws
                .settings.holistic_24h
                ? 'translate-x-6'
                : 'translate-x-1'}"
            ></span>
          </button>
        </div>

        <div class="grid grid-cols-1 gap-4 sm:grid-cols-2">
          <div>
            <label for="set-sleep" class="flex items-center justify-between text-xs font-medium text-ink-2">
              <span>Sleep Target</span>
              <span class="font-mono tabular-nums">{(ws.settings.target_sleep_min / 60).toFixed(1)} h</span>
            </label>
            <input
              id="set-sleep"
              type="range"
              min="6"
              max="9.5"
              step="0.5"
              value={ws.settings.target_sleep_min / 60}
              onchange={updateSleepTarget}
              class="mt-2 w-full accent-accent"
            />
          </div>

          <div>
            <label for="set-cap" class="flex items-center justify-between text-xs font-medium text-ink-2">
              <span>Sustainable Focus Cap</span>
              <span class="font-mono tabular-nums">{ws.settings.sustainable_focus_cap_min} min</span>
            </label>
            <input
              id="set-cap"
              type="range"
              min="45"
              max="150"
              step="15"
              value={ws.settings.sustainable_focus_cap_min}
              onchange={updateFocusCap}
              class="mt-2 w-full accent-accent"
            />
          </div>
        </div>

        <!-- Workspace Actions -->
        <div class="space-y-3 border-t border-line pt-4">
          <p class="font-mono text-xs font-semibold uppercase tracking-[0.12em] text-ink-3">
            Workspace
          </p>
          <div class="flex flex-wrap gap-2">
            <button
              type="button"
              onclick={() => store.loadSampleWorkspace()}
              class="rounded-lg border border-line-strong bg-surface px-3 py-1.5 text-xs font-medium text-ink hover:bg-muted"
            >
              Load Sample Week
            </button>
            <button
              type="button"
              onclick={() => store.openOnboarding()}
              class="rounded-lg border border-line-strong bg-surface px-3 py-1.5 text-xs font-medium text-ink hover:bg-muted"
            >
              Setup Wizard
            </button>
            <button
              type="button"
              onclick={exportWorkspace}
              class="inline-flex items-center gap-1.5 rounded-lg border border-line-strong bg-surface px-3 py-1.5 text-xs font-medium text-ink hover:bg-muted"
            >
              <Icon name="download" size={14} />
              Export JSON
            </button>
            <button
              type="button"
              onclick={() => store.resetWorkspace()}
              class="rounded-lg border border-danger/40 bg-danger-soft px-3 py-1.5 text-xs font-medium text-danger hover:brightness-95"
            >
              Reset Workspace
            </button>
          </div>
        </div>
      </section>

      <!-- Right: Blocked Calendar Windows -->
      <section aria-labelledby="blocks-heading" class="space-y-4 rounded-xl border border-line bg-surface p-5 xl:col-span-6">
        <h2 id="blocks-heading" class="font-serif text-xl font-medium text-ink">
          Fixed Meetings &amp; Blocked Windows
        </h2>

        <ul class="space-y-2">
          {#each ws.calendar_blocks as cb (cb.id)}
            <li class="flex items-center justify-between gap-3 rounded-lg border border-line bg-canvas/50 px-3 py-2.5">
              <div class="min-w-0">
                <p class="truncate text-sm font-medium text-ink">{cb.title}</p>
                <p class="mt-0.5 font-mono text-xs text-ink-3 tabular-nums">
                  {cb.kind} · {formatDayTime(cb.start)} ({formatRange(cb.start, cb.end)})
                </p>
              </div>
              <button
                type="button"
                onclick={() => store.removeCalendarBlock(cb.id)}
                class="rounded p-1.5 text-ink-3 hover:bg-danger-soft hover:text-danger"
                aria-label={`Remove calendar block ${cb.title}`}
              >
                <Icon name="trash" size={15} />
              </button>
            </li>
          {/each}
        </ul>

        <form onsubmit={addBlock} class="space-y-3 border-t border-line pt-4">
          <p class="font-mono text-xs font-semibold uppercase tracking-[0.12em] text-ink-3">
            Add Calendar Window
          </p>
          <div class="grid grid-cols-1 gap-3 sm:grid-cols-3">
            <div class="sm:col-span-2">
              <label for="cb-title" class="block text-xs font-medium text-ink-2">Title</label>
              <input
                id="cb-title"
                type="text"
                required
                placeholder="Focus hold / Appointment"
                bind:value={blockTitle}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-3 py-1.5 text-sm text-ink"
              />
            </div>
            <div>
              <label for="cb-kind" class="block text-xs font-medium text-ink-2">Kind</label>
              <select
                id="cb-kind"
                bind:value={blockKind}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-2.5 py-1.5 text-sm text-ink"
              >
                <option value="Blocked">Blocked</option>
                <option value="Meeting">Meeting</option>
              </select>
            </div>
          </div>

          <div class="grid grid-cols-3 gap-3">
            <div>
              <label for="cb-day" class="block text-xs font-medium text-ink-2">Day</label>
              <select
                id="cb-day"
                bind:value={blockDay}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-2.5 py-1.5 text-sm text-ink"
              >
                {#each DAY_NAMES as dName, idx}
                  <option value={idx}>{dName}</option>
                {/each}
              </select>
            </div>
            <div>
              <label for="cb-start" class="block text-xs font-medium text-ink-2">Start</label>
              <input
                id="cb-start"
                type="time"
                bind:value={blockStart}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-2.5 py-1.5 font-mono text-sm text-ink tabular-nums"
              />
            </div>
            <div>
              <label for="cb-end" class="block text-xs font-medium text-ink-2">End</label>
              <input
                id="cb-end"
                type="time"
                bind:value={blockEnd}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-2.5 py-1.5 font-mono text-sm text-ink tabular-nums"
              />
            </div>
          </div>

          <div class="flex justify-end">
            <button
              type="submit"
              disabled={store.busy}
              class="rounded-lg bg-accent px-4 py-2 text-sm font-medium text-white hover:bg-accent-hover disabled:opacity-50"
            >
              Add Window
            </button>
          </div>
        </form>
      </section>
    </div>
  </div>
{/if}
