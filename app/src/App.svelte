<script lang="ts">
  // SPDX-License-Identifier: AGPL-3.0-only
  import { onMount } from 'svelte';
  import BlockInspectorModal from './components/BlockInspectorModal.svelte';
  import Icon from './components/Icon.svelte';
  import OnboardingModal from './components/OnboardingModal.svelte';
  import { store, type NavView } from './lib/store.svelte';
  import CalendarView from './views/CalendarView.svelte';
  import RoutinesView from './views/RoutinesView.svelte';
  import SettingsView from './views/SettingsView.svelte';
  import TasksView from './views/TasksView.svelte';
  import TodayView from './views/TodayView.svelte';

  const navItems: Array<{
    id: NavView;
    label: string;
    icon: 'sun' | 'calendar' | 'check-square' | 'repeat' | 'sliders';
    shortcut: string;
  }> = [
    { id: 'today', label: 'Today', icon: 'sun', shortcut: '1' },
    { id: 'calendar', label: 'Calendar', icon: 'calendar', shortcut: '2' },
    { id: 'tasks', label: 'Tasks', icon: 'check-square', shortcut: '3' },
    { id: 'routines', label: 'Routines', icon: 'repeat', shortcut: '4' },
    { id: 'settings', label: 'Settings', icon: 'sliders', shortcut: '5' },
  ];

  onMount(() => {
    store.init();
  });

  function handleKeydown(event: KeyboardEvent) {
    if (event.key === 'Escape') {
      if (store.inspectedBlock) {
        store.inspectBlock(null);
      } else if (store.showOnboarding && store.workspace?.settings.onboarded) {
        store.closeOnboarding();
      }
      return;
    }

    const target = event.target as HTMLElement | null;
    if (
      target &&
      (target.tagName === 'INPUT' ||
        target.tagName === 'TEXTAREA' ||
        target.tagName === 'SELECT' ||
        target.isContentEditable)
    ) {
      return;
    }

    if (!event.metaKey && !event.ctrlKey && !event.altKey) {
      const match = navItems.find((n) => n.shortcut === event.key);
      if (match) {
        store.setView(match.id);
      }
    }
  }
</script>

<svelte:window onkeydown={handleKeydown} />

<a
  href="#main-content"
  class="sr-only focus:not-sr-only focus:fixed focus:top-3 focus:left-3 focus:z-50 focus:rounded-md focus:bg-accent focus:px-3 focus:py-2 focus:text-sm focus:font-medium focus:text-white"
>
  Skip to main content
</a>

<div class="flex min-h-screen flex-col bg-canvas text-ink md:flex-row">
  <!-- Editorial Navigation Rail -->
  <aside class="border-b border-line bg-surface md:w-56 md:shrink-0 md:border-r md:border-b-0">
    <div class="flex items-center justify-between px-4 py-4 md:block md:px-5 md:py-6">
      <div class="flex items-baseline gap-2">
        <span class="font-serif text-2xl font-medium tracking-tight text-ink">Ordo</span>
        <span class="font-mono text-[10px] uppercase tracking-[0.16em] text-ink-3">Holistic</span>
      </div>

      <nav aria-label="Primary" class="flex items-center gap-1 overflow-x-auto md:mt-8 md:flex-col md:items-stretch md:gap-1">
        {#each navItems as item}
          {@const active = store.activeView === item.id}
          <button
            type="button"
            onclick={() => store.setView(item.id)}
            aria-current={active ? 'page' : undefined}
            class="flex items-center justify-between gap-2 rounded-lg px-3 py-2 text-sm font-medium {active
              ? 'bg-accent text-white'
              : 'text-ink-2 hover:bg-muted hover:text-ink'}"
          >
            <span class="flex items-center gap-2.5">
              <Icon name={item.icon} size={17} />
              <span>{item.label}</span>
            </span>
            {#if item.id === 'tasks' && store.pendingTaskCount > 0}
              <span
                class="hidden rounded px-1.5 py-0.5 font-mono text-[11px] tabular-nums md:inline-block {active
                  ? 'bg-white/20 text-white'
                  : 'bg-muted text-ink-2'}"
              >
                {store.pendingTaskCount}
              </span>
            {/if}
          </button>
        {/each}
      </nav>
    </div>
  </aside>

  <!-- Main Workspace -->
  <main id="main-content" class="min-w-0 flex-1 px-4 py-6 sm:px-6 lg:px-8">
    <div class="mx-auto max-w-6xl">
      {#if !store.workspace}
        <p class="font-mono text-xs text-ink-3">Loading workspace…</p>
      {:else if store.activeView === 'today'}
        <TodayView />
      {:else if store.activeView === 'calendar'}
        <CalendarView />
      {:else if store.activeView === 'tasks'}
        <TasksView />
      {:else if store.activeView === 'routines'}
        <RoutinesView />
      {:else if store.activeView === 'settings'}
        <SettingsView />
      {/if}
    </div>
  </main>
</div>

<!-- Live region toast -->
{#if store.notice}
  <div
    role="status"
    aria-live="polite"
    class="fixed right-4 bottom-4 z-40 rounded-lg border border-line-strong bg-ink px-4 py-2.5 text-sm font-medium text-surface shadow-lg"
  >
    {store.notice}
  </div>
{/if}

<OnboardingModal />
<BlockInspectorModal />
