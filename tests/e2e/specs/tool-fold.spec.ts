// Finished tool calls share one line (ui/src/lib/toolFold.mts); the call
// running now stands below it with its output, and a reload shows the same.
// Pictures for the owner are taken too when TOOL_FOLD_SHOTS_DIR names a folder.
import { mkdirSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import type { Page } from '@playwright/test';
import { test, expect, expectWebRtc, expectTurnOver, chat, newChat, send, shown } from '../support/world';

const DIR = process.env.TOOL_FOLD_SHOTS_DIR;
/** Pictures of the page before the fold: no checks, `before-` names. */
const BEFORE = !!process.env.TOOL_FOLD_SHOTS_BEFORE;

const bash = (cmd: string, description: string) => ({ tool: 'Bash', args: { cmd, description, timeout_ms: 120_000 } });
const TABLE = 'cat src/harbor/tables/ferry-times.txt';

async function shots(page: Page, name: string) {
  if (!DIR) return;
  mkdirSync(DIR, { recursive: true });
  const size = page.viewportSize()!;
  for (const theme of ['light', 'dark'] as const) {
    for (const width of [1400, 420]) {
      await page.emulateMedia({ colorScheme: theme });
      await page.setViewportSize({ width, height: 900 });
      await page.waitForTimeout(600);
      const kind = width === 1400 ? 'wide' : 'narrow';
      await page.screenshot({ path: path.join(DIR, `${BEFORE ? 'before' : 'after'}-${name}-${theme}-${kind}.png`) });
    }
  }
  await page.emulateMedia({ colorScheme: 'light' });
  await page.setViewportSize(size);
}

test.use({
  scenario: {
    scripts: {
      ling: [
        { tool: 'Write', args: { path: 'src/harbor/tables/notes.md', content: '# Notes\n\nFerries every 30 minutes.\n' } },
        { tool: 'Read', args: { path: 'src/harbor/tables/ferry-times.txt' } },
        bash(TABLE, 'Show the ferry times'),
        { tool: 'Grep', args: { pattern: 'Sunday' } },
        bash('ls src/harbor/tables', 'List the tables'),
        bash('cat src/harbor/missing.txt', 'Read the winter table'),
        { tool: 'Read', args: { path: 'src/harbor/tables/notes.md' } },
        { tool: 'Edit', args: { path: 'src/harbor/tables/notes.md', old_string: 'every 30 minutes', new_string: 'every 20 minutes' } },
        bash('wc -l src/harbor/tables/*', 'Count the lines'),
        bash('head -5 src/harbor/tables/ferry-times.txt', 'Check the first five rows'),
        bash('for i in 1 2 3 4 5 6 7 8 9 10 11 12; do echo "check $i of 12 ok"; done; until [ -f go.txt ]; do sleep 0.2; done', 'Check every table'),
        { text: 'The ferry notes now say every 20 minutes, and all twelve checks pass.' },
      ],
    },
  },
});

test('finished calls share one line, live and after a reload', async ({ page, world, httpRequests }) => {
  if (DIR) test.setTimeout(300_000); // the pictures take their time
  await page.goto(world.url);
  await expectWebRtc(page, httpRequests);
  await newChat(page).click();
  const tables = path.join(world.linggenHome, 'workspace/src/harbor/tables');
  mkdirSync(tables, { recursive: true });
  const times = Array.from({ length: 14 }, (_, i) => `${String(8 + Math.floor(i / 2)).padStart(2, '0')}:${i % 2 ? '30' : '00'}  Sunday  pier ${1 + (i % 3)}`);
  writeFileSync(path.join(tables, 'ferry-times.txt'), `${times.join('\n')}\n`);

  await send(page, 'Bring the ferry notes up to date and check the tables.');
  const c = chat(page);
  const card = c.getByTestId('permission-card');
  await expect(card).toBeVisible();
  await card.getByTestId('permission-directory').last().click();

  const running = c.locator('[data-testid="tool-call"][data-status="running"]');
  // The last command asks: its card stays open below what already folded.
  await expect(card).toContainText('check 1 of 12 ok', { timeout: 60_000 });
  await shots(page, 'asking');
  await card.getByTestId('permission-directory').last().click();
  await expect(running.getByText('check 12 of 12 ok')).toBeVisible();
  await shots(page, 'running');
  const go = () => writeFileSync(path.join(world.linggenHome, 'workspace/go.txt'), '');
  const answer = 'The ferry notes now say every 20 minutes, and all twelve checks pass.';

  if (BEFORE) {
    go();
    await expect(shown(page, answer)).toHaveCount(1);
    await expectTurnOver(page);
    return shots(page, 'done');
  }

  const fold = c.getByTestId('tool-fold');
  const line = fold.getByRole('button').first();
  const calls = c.getByTestId('tool-call');
  await expect(line).toContainText('9 steps');
  await expect(line).toContainText('1 failed');
  // Beside the fold: the changed file, once, by its last change, and the call running now.
  await expect(calls).toHaveCount(2);

  go();
  await expect(shown(page, answer)).toHaveCount(1);
  await expectTurnOver(page);

  const ended = async () => {
    await expect(line).toContainText('10 steps');
    await expect(line).toContainText('1 failed');
    await expect(calls).toHaveCount(1);
    await expect(calls.nth(0)).toContainText('notes.md');
    await expect(shown(page, /^11 tools/)).toHaveCount(1);
    expect((await fold.boundingBox())!.height).toBeLessThan(30);
  };
  await ended();
  await shots(page, 'done');

  await line.click();
  await expect(calls).toHaveCount(11);
  await fold.getByText('Show the ferry times').click();
  await expect(fold.getByText('14:30 Sunday pier 2')).toBeVisible();
  await shots(page, 'open');

  await page.reload();
  await expectWebRtc(page, httpRequests);
  await expect(shown(page, answer)).toHaveCount(1);
  await ended();
  await shots(page, 'reloaded');
});

// An app's own panel keeps its one line for the whole reply, words between the
// calls or not, and names no tools; a command's output is in it too.
test.describe('an app panel', () => {
  test.use({
    scenario: { scripts: { ling: [bash('echo four', 'Roll a die'), bash('echo two', 'Roll again'), { text: 'A four and a two.' }] } },
  });

  test('folds the whole reply', async ({ page, world, httpRequests }) => {
    test.skip(BEFORE);
    await page.goto(`${world.url}/embed?skill=dice&session=sess-1790000001-5a1ed001`);
    await expectWebRtc(page, httpRequests);
    await page.getByTestId('chat-textarea').fill('Roll twice.');
    await page.getByTestId('chat-textarea').press('Enter');
    await expect(page.getByText('A four and a two.').filter({ visible: true })).toHaveCount(1);
    const line = page.getByTestId('tool-fold').getByRole('button').last(); // below the saved reply's own
    await expect(line).toHaveText('✓2 steps');
    const before = await page.getByTestId('tool-call').count();
    await shots(page, 'app');
    await line.click();
    await expect(page.getByTestId('tool-call')).toHaveCount(before + 2);
  });
});
