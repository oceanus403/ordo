// SPDX-License-Identifier: AGPL-3.0-only

import AxeBuilder from '@axe-core/playwright';
import { expect, test } from '@playwright/test';

async function assertNoSeriousA11yViolations(page: import('@playwright/test').Page, label: string) {
  const results = await new AxeBuilder({ page })
    .withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'])
    .analyze();

  const serious = results.violations.filter(
    (v) => v.impact === 'critical' || v.impact === 'serious',
  );

  if (serious.length > 0) {
    const details = serious
      .map(
        (v) =>
          `[${v.impact}] ${v.id}: ${v.help}\n` +
          v.nodes.map((n) => `  - ${n.target.join(' ')} :: ${n.failureSummary}`).join('\n'),
      )
      .join('\n');
    throw new Error(`WCAG 2.1 AA violations in ${label}:\n${details}`);
  }

  expect(serious).toHaveLength(0);
}

test.describe('Ordo WCAG 2.1 AA accessibility & interactive flows', () => {
  test('Onboarding modal and all five main views pass axe-core WCAG 2.1 AA', async ({ page }) => {
    await page.goto('/');
    const nav = page.getByRole('navigation', { name: 'Primary' });

    // 1. Onboarding modal on first run
    await expect(page.getByRole('dialog', { name: 'Configure your rhythm' })).toBeVisible();
    await assertNoSeriousA11yViolations(page, 'Onboarding Modal');

    // Load sample week via onboarding
    await page.getByRole('button', { name: 'Load Sample Week' }).click();
    await expect(page.getByRole('dialog', { name: 'Configure your rhythm' })).toBeHidden();

    // 2. Today / Focus View
    await expect(page.getByRole('heading', { name: 'Today & Focus', level: 1 })).toBeVisible();
    await assertNoSeriousA11yViolations(page, 'Today View');

    // 3. 7-Day Holistic Calendar View + Block Inspector
    await nav.getByRole('button', { name: 'Calendar', exact: true }).click();
    await expect(page.getByRole('heading', { name: 'Calendar', level: 1 })).toBeVisible();
    await expect(page.getByRole('button', { name: 'Waking (06–23)' })).toHaveAttribute('aria-pressed', 'true');
    await page.getByRole('button', { name: '24 h' }).click();
    await assertNoSeriousA11yViolations(page, 'Calendar View (24h)');

    await page.getByRole('button', { name: 'Waking (06–23)' }).click();
    await assertNoSeriousA11yViolations(page, 'Calendar View (Waking)');

    // Open a scheduled block to test BlockInspectorModal accessibility
    const firstBlock = page.locator('div[aria-label="Mon schedule"] button').first();
    await firstBlock.click();
    await expect(page.getByRole('dialog')).toBeVisible();
    await assertNoSeriousA11yViolations(page, 'Block Inspector Modal');
    await page.keyboard.press('Escape');
    await expect(page.getByRole('dialog')).toBeHidden();

    // 4. Tasks & Projects View + Task Editor Modal
    await nav.getByRole('button', { name: /Tasks/ }).click();
    await expect(page.getByRole('heading', { name: 'Tasks & Projects', level: 1 })).toBeVisible();
    await assertNoSeriousA11yViolations(page, 'Tasks View');

    await page.getByRole('button', { name: 'New Task' }).click();
    await expect(page.getByRole('dialog', { name: 'New Task' })).toBeVisible();
    await assertNoSeriousA11yViolations(page, 'Task Editor Modal');
    await page.getByRole('button', { name: 'Cancel' }).click();

    // 5. Routines & Study Plans View
    await nav.getByRole('button', { name: 'Routines', exact: true }).click();
    await expect(page.getByRole('heading', { name: 'Routines & Study Plans', level: 1 })).toBeVisible();
    await assertNoSeriousA11yViolations(page, 'Routines View');

    // 6. Settings View
    await nav.getByRole('button', { name: 'Settings', exact: true }).click();
    await expect(page.getByRole('heading', { name: 'Settings', level: 1 })).toBeVisible();
    await assertNoSeriousA11yViolations(page, 'Settings View');
  });

  test('Interactive execution logging, dynamic replan, and task creation work end-to-end', async ({
    page,
  }) => {
    await page.goto('/');
    const nav = page.getByRole('navigation', { name: 'Primary' });

    await page.getByRole('button', { name: 'Load Sample Week' }).click();

    // Log progress in Session Execution Logger
    await page.getByRole('button', { name: 'Start', exact: true }).click();
    await expect(page.getByRole('button', { name: 'Pause' })).toBeVisible();
    await page.getByRole('button', { name: '+15m' }).click();
    await expect(page.getByText(/Elapsed .* \/ 60:00 · ends/)).toBeVisible();
    await page.getByRole('button', { name: 'Pause' }).click();
    await expect(page.getByRole('button', { name: 'Log Progress' })).toBeHidden();
    await page.getByRole('button', { name: 'Log custom progress' }).click();
    await page.getByRole('button', { name: 'Log Progress' }).click();
    await expect(page.getByRole('status')).toContainText('Progress logged');

    // Dynamic Replan with an urgent task
    await page.getByLabel('Disruption').selectOption('urgent_task');
    await page.getByRole('button', { name: 'Review changes' }).click();
    await page.getByLabel('Task Title').fill('Verify MILP warm-start');
    await page.getByRole('button', { name: 'Replan Schedule' }).click();
    await expect(page.getByRole('status')).toContainText('Schedule replanned');

    // Verify new urgent task appears in Tasks view
    await nav.getByRole('button', { name: /Tasks/ }).click();
    await expect(page.getByText('Verify MILP warm-start')).toBeVisible();

    // Toggle chronotype in Settings
    await nav.getByRole('button', { name: 'Settings', exact: true }).click();
    await page.getByRole('button', { name: /Early Bird/ }).click();
    await expect(page.getByRole('button', { name: /Early Bird/ })).toHaveAttribute(
      'aria-pressed',
      'true',
    );
  });

  test('Empty Today opens the task editor and Quick actions handles no matches', async ({ page }) => {
    await page.goto('/');
    await page.getByRole('button', { name: 'Continue' }).click();
    await page.getByRole('button', { name: 'Start with empty workspace' }).click();
    await expect(page.getByRole('button', { name: 'Auto-schedule' })).toBeDisabled();
    await page.getByRole('button', { name: 'Create first task' }).click();
    await expect(page.getByRole('dialog', { name: 'New Task' })).toBeVisible();
    await page.getByRole('button', { name: 'Cancel' }).click();
    await page.keyboard.press('Control+k');
    const palette = page.getByRole('dialog', { name: 'Quick actions' });
    await assertNoSeriousA11yViolations(page, 'Quick actions');
    const search = palette.getByRole('textbox', { name: 'Search commands or tasks' });
    await search.fill('nothing matches this');
    await expect(palette.getByText('No matches')).toBeVisible();
    await search.press('Enter');
    await expect(palette).toBeVisible();
    await search.fill('Go to Calendar');
    await search.press('Enter');
    await expect(palette).toBeHidden();
    await expect(page.getByRole('heading', { name: 'Calendar', level: 1 })).toBeVisible();
  });

  test('A conflicting fixed meeting can be dismissed or moved to the suggested slot', async ({ page }) => {
    await page.goto('/');
    await page.getByRole('button', { name: 'Load Sample Week' }).click();
    await expect(page.getByLabel('Disruption')).toHaveValue('sudden_meeting');
    await page.getByRole('button', { name: 'Review changes' }).click();
    await page.getByLabel('Meeting Title').fill('Project sync');
    await page.getByLabel('Start', { exact: true }).fill('11:15');
    await page.getByLabel('End', { exact: true }).fill('11:30');
    await page.getByRole('button', { name: 'Replan Schedule' }).click();
    const dialog = page.getByRole('dialog', { name: 'Meeting overlaps protected time' });
    await expect(dialog.getByText('Weekly Planning Sync')).toBeVisible();
    await expect(page.getByRole('button', { name: 'Auto-schedule' })).toBeDisabled();
    await dialog.getByRole('button', { name: 'Edit meeting' }).click();
    await expect(page.getByLabel('Meeting Title')).toHaveValue('Project sync');
    await page.getByRole('button', { name: 'Replan Schedule' }).click();
    await dialog.getByRole('button', { name: /^Use \d{2}:\d{2}/ }).click();
    await expect(dialog).toBeHidden();
    await expect(page.getByRole('status')).toContainText('Schedule replanned');
  });

  test('Calendar navigation preserves the planning week and labels short events without clipping', async ({ page }) => {
    await page.goto('/');
    await page.getByRole('button', { name: 'Load Sample Week' }).click();
    await page.getByRole('navigation', { name: 'Primary' }).getByRole('button', { name: 'Calendar' }).click();
    const calendar = page.getByRole('heading', { name: 'Calendar' });
    const weekLabel = await calendar.textContent();
    const breakfast = page.locator('[aria-label="Mon schedule"]').getByRole('button', { name: /^Breakfast/ });
    await expect(breakfast).toBeVisible();
    expect(await breakfast.evaluate((button) => button.clientHeight)).toBeGreaterThanOrEqual(20);
    await page.getByRole('button', { name: 'Next week' }).click();
    await expect(calendar).not.toHaveText(weekLabel ?? '');
    await expect(breakfast).toBeHidden();
    await page.getByRole('button', { name: 'Previous week' }).click();
    await expect(calendar).toHaveText(weekLabel ?? '');
    await page.getByRole('button', { name: 'Previous week' }).click();
    await page.getByRole('group', { name: 'Week navigation' }).getByRole('button', { name: 'Today' }).click();
    await expect(breakfast).toBeVisible();
  });
});
