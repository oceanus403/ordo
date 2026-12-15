<script lang="ts">
  // SPDX-License-Identifier: AGPL-3.0-only
  import { store } from '../lib/store.svelte';
  import {
    DAY_NAMES,
    formatClock,
    formatDayTime,
    formatDuration,
    formatWeekMask,
    makeMinute,
    parseClockToMinutes,
  } from '../lib/time';
  import type {
    ActivityKind,
    ProtectionTier,
    RecurrenceRule,
  } from '../lib/types';
  import Icon from '../components/Icon.svelte';

  const ws = $derived(store.workspace);

  const KINDS: ActivityKind[] = ['Routine', 'Meal', 'Recovery', 'Discretionary', 'Sleep', 'Task'];
  const TIERS: ProtectionTier[] = ['Essential', 'Committed', 'Flexible', 'Discretionary'];

  // Recurrence form
  let recName = $state('');
  let recKind = $state<ActivityKind>('Routine');
  let recTier = $state<ProtectionTier>('Committed');
  let recDuration = $state(30);
  let recRuleType = $state<'Daily' | 'Weekly' | 'EveryNDays'>('Daily');
  let recWeekMask = $state(0x1f); // Weekdays
  let recInterval = $state(2);
  let recWinStart = $state('08:00');
  let recWinEnd = $state('10:00');

  // Study plan form
  let spName = $state('');
  let spProjectId = $state<number | null>(null);
  let spSessions = $state(4);
  let spDuration = $state(60);
  let spMinSpacingHrs = $state(18);
  let spMaxSpacingHrs = $state(48);
  let spDeadlineDay = $state(5);
  let spDeadlineTime = $state('18:00');

  function toggleDayBit(dayIdx: number) {
    recWeekMask = recWeekMask ^ (1 << dayIdx);
  }

  function describeRule(rule: RecurrenceRule): string {
    if (rule.type === 'Daily') return 'Daily';
    if (rule.type === 'Weekly') return formatWeekMask(rule.days_mask);
    return `Every ${rule.interval} days`;
  }

  async function addRecurrence(event: SubmitEvent) {
    event.preventDefault();
    if (!recName.trim()) return;
    const rule: RecurrenceRule =
      recRuleType === 'Daily'
        ? { type: 'Daily' }
        : recRuleType === 'Weekly'
          ? { type: 'Weekly', days_mask: recWeekMask || 0x7f }
          : { type: 'EveryNDays', interval: Math.max(1, recInterval) };

    const winStart = parseClockToMinutes(recWinStart);
    const winEnd = Math.max(winStart + recDuration, parseClockToMinutes(recWinEnd));

    await store.createRecurrence({
      name: recName.trim(),
      kind: recKind,
      protection: recTier,
      duration_min: recDuration,
      cognitive_load: recKind === 'Task' ? 0.6 : 0.1,
      rule,
      window_start: winStart,
      window_end: winEnd,
    });
    recName = '';
  }

  async function addStudyPlan(event: SubmitEvent) {
    event.preventDefault();
    if (!spName.trim()) return;
    const minSpacing = Math.max(60, spMinSpacingHrs * 60);
    const maxSpacing = Math.max(minSpacing, spMaxSpacingHrs * 60);
    const ideal = Array.from({ length: Math.max(0, spSessions - 1) }, (_, idx) =>
      Math.min(maxSpacing, Math.round(minSpacing * (1 + idx * 0.25))),
    );

    await store.createStudyPlan({
      name: spName.trim(),
      project_id: spProjectId,
      target_deadline: makeMinute(spDeadlineDay, spDeadlineTime),
      session_count: spSessions,
      session_duration: spDuration,
      min_spacing: minSpacing,
      max_spacing: maxSpacing,
      ideal_spacing_minutes: ideal,
    });
    spName = '';
  }
</script>

{#if ws}
  <div class="space-y-6">
    <!-- Header -->
    <div class="border-b border-line pb-4">
      <p class="font-mono text-xs uppercase tracking-[0.14em] text-ink-3">
        {ws.recurrences.length} recurring · {ws.study_plans.length} study plans
      </p>
      <h1 class="mt-1 font-serif text-3xl font-medium tracking-tight text-ink">
        Routines &amp; Study Plans
      </h1>
    </div>

    <div class="grid grid-cols-1 gap-6 xl:grid-cols-2">
      <!-- Recurring Activities -->
      <section aria-labelledby="rec-heading" class="space-y-4 rounded-xl border border-line bg-surface p-5">
        <div class="flex items-center justify-between">
          <h2 id="rec-heading" class="font-serif text-xl font-medium text-ink">
            Recurring Activities
          </h2>
          <Icon name="repeat" size={18} class="text-ink-3" />
        </div>

        <ul class="space-y-2">
          {#each ws.recurrences as rec (rec.id)}
            <li class="flex items-center justify-between gap-3 rounded-lg border border-line bg-canvas/50 px-3 py-2.5">
              <div class="min-w-0">
                <p class="truncate text-sm font-medium text-ink">{rec.name}</p>
                <p class="mt-0.5 font-mono text-xs text-ink-3 tabular-nums">
                  {rec.kind} · {rec.protection} · {formatDuration(rec.duration_min)} · {describeRule(rec.rule)} · {formatClock(rec.window_start)}–{formatClock(rec.window_end)}
                </p>
              </div>
              <button
                type="button"
                onclick={() => store.deleteRecurrence(rec.id)}
                class="rounded p-1.5 text-ink-3 hover:bg-danger-soft hover:text-danger"
                aria-label={`Delete routine ${rec.name}`}
              >
                <Icon name="trash" size={15} />
              </button>
            </li>
          {/each}
        </ul>

        <form onsubmit={addRecurrence} class="space-y-3 border-t border-line pt-4">
          <p class="font-mono text-xs font-semibold uppercase tracking-[0.12em] text-ink-3">
            Add Recurring Activity
          </p>
          <div class="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div>
              <label for="r-name" class="block text-xs font-medium text-ink-2">Name</label>
              <input
                id="r-name"
                type="text"
                required
                placeholder="Strength training"
                bind:value={recName}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-3 py-1.5 text-sm text-ink"
              />
            </div>
            <div>
              <label for="r-dur" class="block text-xs font-medium text-ink-2">Duration (min)</label>
              <input
                id="r-dur"
                type="number"
                min="10"
                max="240"
                step="5"
                bind:value={recDuration}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-3 py-1.5 font-mono text-sm text-ink tabular-nums"
              />
            </div>
          </div>

          <div class="grid grid-cols-3 gap-3">
            <div>
              <label for="r-kind" class="block text-xs font-medium text-ink-2">Kind</label>
              <select
                id="r-kind"
                bind:value={recKind}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-2.5 py-1.5 text-sm text-ink"
              >
                {#each KINDS as k}
                  <option value={k}>{k}</option>
                {/each}
              </select>
            </div>
            <div>
              <label for="r-tier" class="block text-xs font-medium text-ink-2">Protection</label>
              <select
                id="r-tier"
                bind:value={recTier}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-2.5 py-1.5 text-sm text-ink"
              >
                {#each TIERS as tier}
                  <option value={tier}>{tier}</option>
                {/each}
              </select>
            </div>
            <div>
              <label for="r-rule" class="block text-xs font-medium text-ink-2">Cadence</label>
              <select
                id="r-rule"
                bind:value={recRuleType}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-2.5 py-1.5 text-sm text-ink"
              >
                <option value="Daily">Daily</option>
                <option value="Weekly">Weekly</option>
                <option value="EveryNDays">Every N Days</option>
              </select>
            </div>
          </div>

          {#if recRuleType === 'Weekly'}
            <div class="flex flex-wrap gap-1.5" role="group" aria-label="Days of week">
              {#each DAY_NAMES as dName, idx}
                {@const active = (recWeekMask & (1 << idx)) !== 0}
                <button
                  type="button"
                  onclick={() => toggleDayBit(idx)}
                  aria-pressed={active}
                  class="rounded-md border px-2.5 py-1 font-mono text-xs {active
                    ? 'border-accent bg-accent text-white'
                    : 'border-line-strong bg-surface text-ink-2 hover:bg-muted'}"
                >
                  {dName}
                </button>
              {/each}
            </div>
          {:else if recRuleType === 'EveryNDays'}
            <div>
              <label for="r-int" class="block text-xs font-medium text-ink-2">Interval (days)</label>
              <input
                id="r-int"
                type="number"
                min="1"
                max="7"
                bind:value={recInterval}
                class="mt-1 w-28 rounded-lg border border-line-strong bg-surface px-3 py-1.5 font-mono text-sm text-ink tabular-nums"
              />
            </div>
          {/if}

          <div class="grid grid-cols-2 gap-3">
            <div>
              <label for="r-wstart" class="block text-xs font-medium text-ink-2">Window Start</label>
              <input
                id="r-wstart"
                type="time"
                bind:value={recWinStart}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-3 py-1.5 font-mono text-sm text-ink tabular-nums"
              />
            </div>
            <div>
              <label for="r-wend" class="block text-xs font-medium text-ink-2">Window End</label>
              <input
                id="r-wend"
                type="time"
                bind:value={recWinEnd}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-3 py-1.5 font-mono text-sm text-ink tabular-nums"
              />
            </div>
          </div>

          <div class="flex justify-end">
            <button
              type="submit"
              disabled={store.busy}
              class="rounded-lg bg-accent px-4 py-2 text-sm font-medium text-white hover:bg-accent-hover disabled:opacity-50"
            >
              Add Routine
            </button>
          </div>
        </form>
      </section>

      <!-- Spaced-Repetition Study Plans -->
      <section aria-labelledby="study-heading" class="space-y-4 rounded-xl border border-line bg-surface p-5">
        <div class="flex items-center justify-between">
          <h2 id="study-heading" class="font-serif text-xl font-medium text-ink">
            Spaced-Repetition Study Plans
          </h2>
          <Icon name="book" size={18} class="text-ink-3" />
        </div>

        {#if ws.study_plans.length === 0}
          <p class="rounded-lg border border-dashed border-line-strong bg-canvas/40 p-4 text-sm text-ink-2">
            No study plans yet. Build one below to materialize spaced sessions.
          </p>
        {:else}
          <ul class="space-y-2">
            {#each ws.study_plans as plan (plan.id)}
              {@const linked = ws.tasks.filter((t) => t.study_plan_id === plan.id)}
              {@const doneCount = linked.filter((t) => t.completed).length}
              <li class="flex items-center justify-between gap-3 rounded-lg border border-line bg-canvas/50 px-3 py-2.5">
                <div class="min-w-0">
                  <p class="truncate text-sm font-medium text-ink">{plan.name}</p>
                  <p class="mt-0.5 font-mono text-xs text-ink-3 tabular-nums">
                    {doneCount}/{plan.session_count} sessions · {formatDuration(plan.session_duration)} each · Gap {Math.round(plan.min_spacing / 60)}–{Math.round(plan.max_spacing / 60)}h · Due {formatDayTime(plan.target_deadline)}
                  </p>
                </div>
                <button
                  type="button"
                  onclick={() => store.deleteStudyPlan(plan.id)}
                  class="rounded p-1.5 text-ink-3 hover:bg-danger-soft hover:text-danger"
                  aria-label={`Delete study plan ${plan.name}`}
                >
                  <Icon name="trash" size={15} />
                </button>
              </li>
            {/each}
          </ul>
        {/if}

        <form onsubmit={addStudyPlan} class="space-y-3 border-t border-line pt-4">
          <p class="font-mono text-xs font-semibold uppercase tracking-[0.12em] text-ink-3">
            Build Study Plan
          </p>

          <div class="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div>
              <label for="sp-name" class="block text-xs font-medium text-ink-2">Topic</label>
              <input
                id="sp-name"
                type="text"
                required
                placeholder="Linear Programming Duality"
                bind:value={spName}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-3 py-1.5 text-sm text-ink"
              />
            </div>
            <div>
              <label for="sp-proj" class="block text-xs font-medium text-ink-2">Project</label>
              <select
                id="sp-proj"
                bind:value={spProjectId}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-2.5 py-1.5 text-sm text-ink"
              >
                <option value={null}>None</option>
                {#each ws.projects as proj}
                  <option value={proj.id}>{proj.name}</option>
                {/each}
              </select>
            </div>
          </div>

          <div class="grid grid-cols-2 gap-3 sm:grid-cols-4">
            <div>
              <label for="sp-count" class="block text-xs font-medium text-ink-2">Sessions</label>
              <input
                id="sp-count"
                type="number"
                min="2"
                max="10"
                bind:value={spSessions}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-2.5 py-1.5 font-mono text-sm text-ink tabular-nums"
              />
            </div>
            <div>
              <label for="sp-dur" class="block text-xs font-medium text-ink-2">Each (min)</label>
              <input
                id="sp-dur"
                type="number"
                min="15"
                max="120"
                step="15"
                bind:value={spDuration}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-2.5 py-1.5 font-mono text-sm text-ink tabular-nums"
              />
            </div>
            <div>
              <label for="sp-min" class="block text-xs font-medium text-ink-2">Min Gap (h)</label>
              <input
                id="sp-min"
                type="number"
                min="4"
                max="72"
                bind:value={spMinSpacingHrs}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-2.5 py-1.5 font-mono text-sm text-ink tabular-nums"
              />
            </div>
            <div>
              <label for="sp-max" class="block text-xs font-medium text-ink-2">Max Gap (h)</label>
              <input
                id="sp-max"
                type="number"
                min="6"
                max="120"
                bind:value={spMaxSpacingHrs}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-2.5 py-1.5 font-mono text-sm text-ink tabular-nums"
              />
            </div>
          </div>

          <div class="grid grid-cols-2 gap-3">
            <div>
              <label for="sp-day" class="block text-xs font-medium text-ink-2">Target Day</label>
              <select
                id="sp-day"
                bind:value={spDeadlineDay}
                class="mt-1 w-full rounded-lg border border-line-strong bg-surface px-2.5 py-1.5 text-sm text-ink"
              >
                {#each DAY_NAMES as dName, idx}
                  <option value={idx}>{dName}</option>
                {/each}
              </select>
            </div>
            <div>
              <label for="sp-time" class="block text-xs font-medium text-ink-2">Target Time</label>
              <input
                id="sp-time"
                type="time"
                bind:value={spDeadlineTime}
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
              Create Study Plan
            </button>
          </div>
        </form>
      </section>
    </div>
  </div>
{/if}
