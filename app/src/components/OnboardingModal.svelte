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
  let step = $state(1);
  let holistic = $state(true);

  $effect(() => {
    if (initial && !initialized) {
      chronotype = initial.chronotype;
      targetSleepHours = Number((initial.target_sleep_min / 60).toFixed(1));
      focusCapMin = initial.sustainable_focus_cap_min;
      holistic = initial.holistic_24h;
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
        holistic_24h: holistic,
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
      class="w-full max-w-2xl rounded-md border border-line-strong bg-surface p-6 shadow-xl"
      role="dialog"
      aria-modal="true"
      aria-labelledby="onboarding-title"
    >
      <div class="flex items-start justify-between gap-4">
        <div>
          <h2 id="onboarding-title" class="page-title">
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

      <ol aria-label="Setup steps" class="mt-4 flex gap-4 border-b border-line pb-3 text-xs">
        <li aria-current={step === 1 ? 'step' : undefined}>Chronotype</li>
        <li aria-current={step === 2 ? 'step' : undefined}>Guardrails</li>
      </ol>
      <div class="mt-6 space-y-5">
        {#if step === 1}
        <fieldset>
          <legend class="section-title">When are you most alert?</legend>
          <div class="mt-2 divide-y divide-line border-y border-line">
            {#each chronotypes as item}
              <label
                class="flex flex-wrap items-center gap-3 px-2 py-3 hover:bg-muted"
              >
                <input
                  type="radio"
                  name="onboarding-chronotype"
                  value={item.id}
                  bind:group={chronotype}
                  class="accent-accent"
                />
                <span class="text-sm font-semibold text-ink">{item.label}</span>
                <span class="ml-auto text-xs text-ink-3">{item.window}</span>
              </label>
            {/each}
          </div>
        </fieldset>
        {:else}
        <h3 class="section-title">Set your planning guardrails</h3>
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
        <label class="flex items-center justify-between border-y border-line py-3">
          Include sleep, meals and recovery
          <input type="checkbox" role="switch" bind:checked={holistic} class="accent-accent" />
        </label>
        {/if}
      </div>

      <div class="mt-7 flex flex-wrap items-center justify-end gap-2.5 border-t border-line pt-4">
        {#if step === 1}
        <button type="button" class="button primary order-last" onclick={() => step = 2}>Continue</button>
        {:else}
        <button type="button" class="button mr-auto" onclick={() => step = 1}>Back</button>
        <button
          type="button"
          disabled={store.busy}
          onclick={() => finish(false)}
          class="button primary order-last"
        >
          {store.workspace?.tasks.length ? 'Keep current tasks' : 'Start with empty workspace'}
        </button>
        {/if}
        <button
          type="button"
          disabled={store.busy}
          onclick={() => finish(true)}
          class="button"
        >
          Load Sample Week
        </button>
      </div>
    </div>
  </div>
{/if}
