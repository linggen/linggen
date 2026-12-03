// The chat bar's model picker: "Default (…)" is the model the engine says the
// session runs on (`GET /api/sessions/default-model`, the turn's own rule),
// and that model is the one marked "default" in the list.
import { test, expect, expectWebRtc } from '../support/world';
import { openModelPanel } from '../support/session-model';

const FERRY = 'sess-1790000002-c0ac7ed2';

test.use({ viewport: { width: 1280, height: 1000 } });

test('Default names the model the engine says this session runs on', async ({ page, world, httpRequests }) => {
  await page.goto(`${world.url}/?session=${FERRY}`);
  await expectWebRtc(page, httpRequests);
  const picker = page.getByTestId('session-model');
  await expect(picker).toBeVisible();
  const panel = await openModelPanel(page);
  const rows = panel.getByRole('group', { name: 'Model' }).getByRole('button');
  // The first row follows the default; exactly one other row marks that model.
  const marked = rows.locator('span').filter({ hasText: /^Default$/ }).filter({ hasNot: page.locator('[data-no-i18n]') });
  await expect(marked).toHaveCount(2);
  const name = (await marked.nth(1).locator('..').locator('[data-no-i18n]').first().textContent())!.trim();
  await expect(rows.first()).toContainText(`Default ${name}`);
  await expect(rows.first()).toHaveAttribute('aria-pressed', 'true');
  await expect(picker).toContainText(name);
});
