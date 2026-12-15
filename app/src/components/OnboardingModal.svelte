<script lang="ts">
  // SPDX-License-Identifier: AGPL-3.0-only
  import { store } from '../lib/store.svelte';
  import type { Chronotype } from '../lib/types';
  import Icon from './Icon.svelte';

  const initial = $derived(store.workspace?.settings);

  let chronotype = $state<Chronotype>('balanced');
  let targetSleepHours = $state(8);
  let focusCapMin = $state(120);
  let initialized = $state(false);

  $effect(() => {
    if (initial && !initialized) {
      chronotype = initial.chronotype;
      targetSleepHours = Number((initial.target_sleep_min / 60).toFixed(1));
      focusCapMin = initial.sustainable_focus_cap_min;
      initialized = true;
    }
  });

  const chronotypes: Array<{ id: Chronotype; label: string; window: string }> = [
    { id: 'early_bird', label: 'Early Bird', window: 'Peak 09:00 · Sleep 22:00' },
    { id: 'balanced', label: 'Balanced', window: 'Peak 10:30 · Sleep 23:00' },
    { id: 'night_owl', label: 'Night Owl', window: 'Peak 14:30 · Sleep 00:30' },
  ];

  async function finish(loadSample: boolean) {
    await store.completeOnboarding(
      {
        chronotype,
        target_sleep_min: Math.round(targetSleepHours * 60),
        sustainable_focus_cap_min: focusCapMin,
        holistic_24h: true,
      },
      loadSample,
    );
  }
</script>

{#if store.showOnboarding}
  <div
    class="fixed inset-0 z-50 flex items-center justify-center bg-ink/45 p-4 backdrop-blur-[2px]"
    role="presentation"
  >
    <div
      class="w-full max-w-lg rounded-xl border border-line-strong bg-surface p-6 shadow-xl"
      role="dialog"
      aria-modal="true"
      aria-labelledby="onboarding-title"
    >
      <div class="flex items-start justify-between gap-4">
        <div>
          <p class="font-mono text-xs uppercase tracking-[0.14em] text-ink-3">Ordo Setup</p>
          <h2 id="onboarding-title" class="mt-1 font-serif text-2xl font-medium text-ink">
            Configure your rhythm
          </h2>
        </div>
        {#if store.workspace?.settings.onboarded}
          <button
            type="button"
            onclick={() => store.closeOnboarding()}
            class="rounded-md p-1.5 text-ink-2 hover:bg-muted hover:text-ink"
            aria-label="Close setup"
          >
            <Icon name="x" size={18} />
          </button>
        {/if}
      </div>

      <div class="mt-6 space-y-5">
        <fieldset>
          <legend class="text-sm font-medium text-ink">Chronotype</legend>
          <div class="mt-2 grid grid-cols-1 gap-2 sm:grid-cols-3">
            {#each chronotypes as item}
              <label
                class="flex flex-col rounded-lg border p-3 transition-colors {chronotype === item.id
                  ? 'border-accent bg-accent-soft text-ink'
                  : 'border-line bg-canvas/50 text-ink-2 hover:border-line-strong'}"
              >
                <input
                  type="radio"
                  name="onboarding-chronotype"
                  value={item.id}
                  bind:group={chronotype}
                  class="sr-only"
                />
                <span class="text-sm font-semibold text-ink">{item.label}</span>
                <span class="mt-1 font-mono text-[11px] text-ink-3">{item.window}</span>
              </label>
            {/each}
          </div>
        </fieldset>

        <div class="grid grid-cols-1 gap-4 sm:grid-cols-2">
          <div>
            <label for="onb-sleep" class="flex items-center justify-between text-sm font-medium text-ink">
              <span>Sleep Target</span>
              <span class="font-mono text-xs text-ink-2 tabular-nums">{targetSleepHours.toFixed(1)} h</span>
            </label>
            <input
              id="onb-sleep"
              type="range"
              min="6"
              max="9.5"
              step="0.5"
              bind:value={targetSleepHours}
              class="mt-2 w-full accent-accent"
            />
          </div>

          <div>
            <label for="onb-focus" class="flex items-center justify-between text-sm font-medium text-ink">
              <span>Sustainable Focus Cap</span>
              <span class="font-mono text-xs text-ink-2 tabular-nums">{focusCapMin} min</span>
            </label>
            <input
              id="onb-focus"
              type="range"
              min="45"
              max="150"
              step="15"
              bind:value={focusCapMin}
              class="mt-2 w-full accent-accent"
            />
          </div>
        </div>
      </div>

      <div class="mt-7 flex flex-wrap items-center justify-end gap-2.5 border-t border-line pt-4">
        <button
          type="button"
          disabled={store.busy}
          onclick={() => finish(false)}
          class="rounded-lg border border-line-strong bg-surface px-4 py-2 text-sm font-medium text-ink hover:bg-muted disabled:opacity-50"
        >
          Keep Current Tasks
        </button>
        <button
          type="button"
          disabled={store.busy}
          onclick={() => finish(true)}
          class="rounded-lg bg-accent px-4 py-2 text-sm font-medium text-white hover:bg-accent-hover disabled:opacity-50"
        >
          Load Sample Week
        </button>
      </div>
    </div>
  </div>
{/if}
