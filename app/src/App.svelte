<script lang="ts">
  // SPDX-License-Identifier: AGPL-3.0-only
  import { onMount, tick } from 'svelte';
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
  let palette: HTMLDialogElement;
  let search: HTMLInputElement;
  let query = $state('');
  let paletteOpen = $state(false);
  const commands = $derived([
    { title: 'Auto-schedule', run: () => store.runAutoSchedule(), disabled: !store.pendingTaskCount || store.busy || store.reviewingReplan },
    { title: 'New task', disabled: !store.workspace, run: () => { store.editTaskRequest = {}; store.setView('tasks'); } },
    ...navItems.map((item) => ({ title: 'Go to ' + item.label, run: () => store.setView(item.id), disabled: false })),
    ...[...store.tasksById.values()].map((task) => ({
      title: task.name, disabled: false,
      run: () => { store.setView('tasks'); store.editTaskRequest = { id: task.id }; },
    })),
  ].filter((item) => item.title.toLowerCase().includes(query.trim().toLowerCase())));

  async function openPalette() {
    query = '';
    if (!palette.open) palette.showModal();
    paletteOpen = true;
    await tick();
    search.focus();
  }

  function runCommand(item?: (typeof commands)[number]) {
    if (!item || item.disabled) return;
    palette.close();
    void item.run();
  }

  onMount(() => {
    store.init();
  });

  function handleKeydown(event: KeyboardEvent) {
    if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k') {
      if (store.showOnboarding || store.inspectedBlock) return;
      event.preventDefault();
      if (palette.open) palette.close(); else void openPalette();
      return;
    }
    if (palette.open) return;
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
  <aside class="flex flex-col border-b border-line bg-muted px-[10px] pb-[19px] pt-[22px] md:sticky md:top-0 md:h-screen md:w-[220px] md:shrink-0 md:border-r md:border-b-0">
    <div class="section-title px-[10px] leading-5">Ordo</div>
    <nav aria-label="Primary" class="mt-[24px] flex flex-wrap gap-[4px] md:flex-col">
      {#each navItems as item}
        <button type="button" onclick={() => store.setView(item.id)}
          aria-current={store.activeView === item.id ? 'page' : undefined}
          class="flex h-[30px] items-center gap-[10px] rounded-md border border-transparent px-[10px] text-left hover:bg-hover aria-[current=page]:border-line aria-[current=page]:bg-white aria-[current=page]:font-medium">
          <Icon name={item.id === 'today' ? 'clock' : item.icon} size={14} />
          {item.label}
        </button>
      {/each}
    </nav>
    <div class="mx-[10px] mt-4 flex flex-col gap-[5px] border-t border-line pt-[14px] md:mt-auto">
      <span class="text-xs text-ink-3">Local workspace</span>
      <button type="button" class="button" onclick={openPalette} aria-keyshortcuts="Meta+K Control+K">Quick actions</button>
    </div>
  </aside>

  <div class="min-w-0 flex-1">
    <div class="flex h-[56px] items-center justify-between border-b border-line px-[24px]">
      <span class="text-xs text-ink-3">{navItems.find((item) => item.id === store.activeView)?.label}</span>
      <button type="button" class="button primary min-w-[136px]" disabled={store.busy || !store.pendingTaskCount || store.reviewingReplan}
        onclick={() => store.runAutoSchedule()}>Auto-schedule</button>
    </div>
    <main id="main-content" class="min-w-0 px-4 py-[22px] sm:px-[24px]">
      {#if !store.workspace}
        <p class="text-xs text-ink-3">Loading workspace…</p>
      {:else if store.activeView === 'today'}
        <TodayView />
      {:else if store.activeView === 'calendar'}
        <CalendarView />
      {:else if store.activeView === 'tasks'}
        <TasksView />
      {:else if store.activeView === 'routines'}
        <RoutinesView />
      {:else}
        <SettingsView />
      {/if}
    </main>
  </div>
</div>

<dialog bind:this={palette} onclose={() => paletteOpen = false} class="desktop-dialog fixed inset-0 m-auto w-[min(554px,calc(100%_-_2rem))] rounded-lg border border-line-strong bg-white p-5 shadow-xl" aria-labelledby="quick-actions-title">
  <div class="flex items-center justify-between">
    <h2 id="quick-actions-title" class="page-title">Quick actions</h2>
    <button type="button" class="button text-xs" onclick={() => palette.close()}>Close</button>
  </div>
  <form onsubmit={(event) => { event.preventDefault(); runCommand(commands.find((item) => !item.disabled)); }}>
    <label for="quick-search" class="sr-only">Search commands or tasks</label>
    <input id="quick-search" bind:this={search} bind:value={query} placeholder="Search commands or tasks…" class="my-3 h-9 w-full rounded-md border border-line-strong px-3" />
  </form>
  <ul class="max-h-[45vh] overflow-auto">
    {#if paletteOpen}
    {#each commands as item}
      <li class="border-t border-line">
        <button type="button" disabled={item.disabled} onclick={() => runCommand(item)} class="w-full px-3 py-3 text-left hover:bg-muted disabled:text-ink-3">{item.title}</button>
      </li>
    {:else}
      <li class="px-3 py-3 text-ink-3">No matches</li>
    {/each}
    {/if}
  </ul>
  <p class="mt-3 border-t border-line pt-3 text-xs text-ink-3">⌘K / Ctrl+K · Enter to run first match · Esc to close</p>
</dialog>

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
