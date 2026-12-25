// First run: a real first install — no config folder at all (`noConfig`), so
// the engine runs on its own defaults: no models of the person's, Linggen
// Cloud the default, signed out. What a new user sees. The world stays
// hermetic without a config: its port comes from `--port`, and its memory is
// the store it hosts on that port. Never click a sign-in button here: the daemon would open the
// system browser.
import type { Page } from '@playwright/test';
import { existsSync } from 'node:fs';
import path from 'node:path';
import { test, expect, expectWebRtc, expectTurnOver, chat, send } from '../support/world';

test.use({ scenario: { noConfig: true } });

/** The chat's inline sign-in prompt (a turn that needs linggen.dev). */
const signInPrompt = (page: Page) => chat(page).getByTestId('auth-required');

test('a new install shows an empty chat and asks to sign in on the first message', async ({ page, world, httpRequests }) => {
  expect(existsSync(path.join(world.linggenHome, 'config')), 'a first install has no config folder').toBe(false);
  await page.goto(world.url);
  await expectWebRtc(page, httpRequests);
  await expect(page.getByTestId('session-list-empty')).toBeVisible();
  await expect(page.getByTestId('account-sign-in')).toBeVisible();
  // The model card moved to Settings; the first-run starter is still offered there.
  await page.getByTitle('Settings', { exact: true }).click();
  await page.getByRole('button', { name: 'Models', exact: true }).click();
  await expect(page.getByText('qwen3.8-flash').first()).toBeVisible();
  await page.goto(world.url);
  await expectWebRtc(page, httpRequests);

  await send(page, 'Hello?');
  const c = chat(page);
  await expect(c.getByText('Hello?').first()).toBeVisible();
  await expect(signInPrompt(page)).toHaveAttribute('data-provider', 'linggen');
  await expect(signInPrompt(page).getByRole('button', { name: 'Sign in — free trial', exact: true })).toBeVisible();
  await expect(c.getByText(/failed to send/i)).toHaveCount(0);
  // No model was called: there is none to call before signing in.
  expect(await world.calls()).toEqual([]);

  // A reload shows the session and its one sign-in prompt — checked on the
  // second load's own transport (the request list starts again on reload).
  await expectTurnOver(page);
  await page.reload();
  expect(httpRequests[0]).toBe('GET /');
  await expectWebRtc(page, httpRequests);
  await expect(signInPrompt(page)).toHaveCount(1);
  await expectTurnOver(page);
  await expect(signInPrompt(page)).toHaveCount(1);
});

// Found by this suite (2026-10-05): a failed turn's line was sent twice live
// (once unsaved by the run wrapper, once saved by the turn) — two sign-in
// prompts until a reload. One owner sends it now.
test('the first sign-in prompt shows once', async ({ page, world, httpRequests }) => {
  await page.goto(world.url);
  await expectWebRtc(page, httpRequests);
  await send(page, 'Hello?');
  await expect(signInPrompt(page)).toHaveCount(1);
  await expectTurnOver(page);
  await expect(signInPrompt(page)).toHaveCount(1);
});

// A first open with a model that can answer (doc/session.md § A first open on
// the Mac): her words follow the card, with no tool row and no question card,
// and an answer tapped under them is a line of theirs she takes up.
test.describe('her greeting', () => {
  test.use({
    scenario: {
      fixture: 'fresh',
      noConfig: false,
      scripts: { ling: [{ text: "I'm Ling. What has been keeping you busy?" }, { text: 'Work, then. Which part?' }] },
    },
  });

  test('is words alone, and an answer tapped is sent as theirs', async ({ page, world, httpRequests }) => {
    await page.goto(world.url);
    await expectWebRtc(page, httpRequests);
    const c = chat(page);
    const work = /^(Work and projects|工作和项目)$/; // the page speaks this Mac's language
    await expect(c.getByText('What has been keeping you busy?').first()).toBeVisible();
    await expect(c.getByTestId('welcome-card')).toHaveCount(0);
    await expect(c.getByTestId('tool-call')).toHaveCount(0);
    await expect(c.getByTestId('permission-card')).toHaveCount(0);
    await expect(c.getByTestId('welcome-name')).toHaveCount(0);
    await c.getByTestId('welcome-survey').getByRole('button', { name: work }).click();
    await expect(c.getByText('Work, then. Which part?').first()).toBeVisible();
    await expect(c.getByText(work).filter({ visible: true })).toHaveCount(1);
    await expect(c.getByTestId('welcome-survey')).toHaveCount(0);
    expect((await world.calls()).length).toBeGreaterThanOrEqual(2);
  });
});
