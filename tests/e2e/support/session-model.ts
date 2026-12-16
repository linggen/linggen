import { expect, type Page } from '@playwright/test';

/** Open the model panel without closing it if it is already open. */
export async function openModelPanel(page: Page) {
  const pill = page.getByTestId('session-model');
  await expect(pill).toBeVisible();
  if (await pill.getAttribute('aria-expanded') !== 'true') await pill.click();
  const panel = page.locator('#bar-panel-model');
  await expect(panel).toBeVisible();
  return panel;
}

/** Model rows show the provider's model name, not its configuration id. */
export async function pickModel(page: Page, name: string) {
  const panel = await openModelPanel(page);
  const row = panel.locator('[role="group"] > div:not(:first-child) > button[aria-pressed]:not([data-testid="model-make-default"])').filter({ has: page.locator('[data-no-i18n]', { hasText: name }) });
  await expect(row).toHaveCount(1);
  await row.click();
  await expect(row).toHaveAttribute('aria-pressed', 'true');
}

export async function setThinking(page: Page, level: 'low' | 'medium' | 'high') {
  await openModelPanel(page);
  const effort = page.getByTestId('session-effort');
  const slider = effort.getByRole('slider');
  await slider.press(level === 'high' ? 'End' : 'Home');
  if (level === 'medium') await slider.press('ArrowRight');
  await expect(effort).toHaveAttribute('data-choice', level);
}
