// A new chat: the message goes over the data channel, the fake model's
// scripted reply renders.
import {
  test, expect, expectWebRtc, expectScriptedCalls, expectTurnOver, chat, send, shown, newChat,
  holdReplies, held, heldEvents, release, composer,
} from '../support/world';
import type { Page } from '@playwright/test';

test.use({ scenario: { scripts: { ling: [{ text: 'Hello from the fake model.' }] } } });

test('a sent message gets the scripted reply', async ({ page, world, httpRequests }) => {
  await page.goto(world.url);
  await expectWebRtc(page, httpRequests);
  await newChat(page).click();
  await send(page, 'Say hello.');

  await expect(shown(page, 'Hello from the fake model.')).toHaveCount(1);
  await expectTurnOver(page);
  await expect(shown(page, 'Say hello.')).toHaveCount(1);
  await expect(shown(page, 'Hello from the fake model.')).toHaveCount(1);
  await expect(shown(page, '[Ling]')).toHaveCount(1);
  // The new session is listed under its first message.
  await expect(page.getByTestId('session-row').filter({ hasText: 'Say hello.' })).toHaveCount(1);
  await expectScriptedCalls(world, ['ling']);
});

// Found by this suite (2026-10-05, ~2 in 10 runs), two ways a new chat
// showed the session before it:

// 1. The page's load of the session it opened on answered after New chat,
//    and its rows landed in the new chat. Here that load is held until the
//    new chat's own load is back.
test('a late load of the previous session never lands in a new chat', async ({ page, world, httpRequests }) => {
  await page.addInitScript(holdReplies, { asked: [{ method: 'GET', path: '/api/workspace/state' }] });
  await page.goto(world.url);
  await expectWebRtc(page, httpRequests);
  await expect.poll(() => held(page)).not.toEqual([]);
  const [previous] = await held(page);

  await newChat(page).click();
  await expect.poll(async () => (await held(page)).some((s) => s !== previous)).toBe(true);
  const fresh = (await held(page)).find((s) => s !== previous)!;
  await release(page, [fresh, previous]);

  await send(page, 'Say hello.');
  await expect(shown(page, 'Hello from the fake model.')).toHaveCount(1);
  // The late load was handled long before this turn ended: had its rows
  // (tests/fixtures/home/sessions) landed, they would show now.
  await expectTurnOver(page);
  await expect(shown(page, 'Hello from the fake model.')).toHaveCount(1);
  await expect(shown(page, '[Ling]')).toHaveCount(1);
  await expect(shown(page, 'Say hello.')).toHaveCount(1);
  await expect(shown(page, 'Harbor Table. Alex rolled a 4.')).toHaveCount(0);
  await expect(shown(page, 'Four is a fine number.')).toHaveCount(0);
});

// 2. A message sent while New chat was still being made went to the session
//    before it — the chat then moved to the new, empty one. Here the new
//    session's creation is held while the message is sent.
test('a message sent while New chat is being made goes to the new chat', async ({ page, world, httpRequests }) => {
  await page.addInitScript(holdReplies, { asked: [{ method: 'POST', path: '/api/sessions' }] });
  await page.goto(world.url);
  await expectWebRtc(page, httpRequests);
  await expect(shown(page, 'Harbor Table. Alex rolled a 4.')).toHaveCount(1);

  await newChat(page).click();
  await expect.poll(() => held(page)).toEqual(['/api/sessions']);
  await send(page, 'Say hello.');
  await release(page);

  await expect(shown(page, 'Hello from the fake model.')).toHaveCount(1);
  await expectTurnOver(page);
  await expect(shown(page, 'Hello from the fake model.')).toHaveCount(1);
  await expect(shown(page, 'Say hello.')).toHaveCount(1);
  await expect(shown(page, '[Ling]')).toHaveCount(1);
  await expect(shown(page, 'Harbor Table. Alex rolled a 4.')).toHaveCount(0);
  await expectScriptedCalls(world, ['ling']);
});

// 2b. Found on a loaded machine (2026-11-19): words typed while New chat
//    was being made were taken away when the new session arrived (the box
//    is made anew per session and kept them as the session before's
//    draft), so the Enter after it sent nothing. A draft typed in a New
//    chat is that new chat's.
test('words typed while New chat is being made stay in the new chat', async ({ page, world, httpRequests }) => {
  await page.addInitScript(holdReplies, { asked: [{ method: 'POST', path: '/api/sessions' }] });
  await page.goto(world.url);
  await expectWebRtc(page, httpRequests);
  await expect(shown(page, 'Harbor Table. Alex rolled a 4.')).toHaveCount(1);

  await newChat(page).click();
  await expect.poll(() => held(page)).toEqual(['/api/sessions']);
  await composer(page).fill('Say hello.');
  await release(page);
  await expect(page.getByTestId('session-row').filter({ hasText: /^Chat / })).toHaveCount(1);
  await expect(composer(page)).toHaveValue('Say hello.');

  await composer(page).press('Enter');
  await expect(shown(page, 'Hello from the fake model.')).toHaveCount(1);
  await expectTurnOver(page);
  await expect(shown(page, 'Say hello.')).toHaveCount(1);
  await expect(shown(page, 'Harbor Table. Alex rolled a 4.')).toHaveCount(0);
  await expectScriptedCalls(world, ['ling']);
});

// 3. The engine sent a turn's TurnComplete (and Idle) straight to the page,
//    while the run's own last events (its text block, its message) were still
//    queued: the page finalized the reply, the late block opened a second
//    [Ling] bubble and the message filled it. Here the new chat's events are
//    held until the turn is over, and their order is read.
test('a turn ends after its reply', async ({ page, world, httpRequests }) => {
  await page.addInitScript(holdReplies, { events: true });
  await page.goto(world.url);
  await expectWebRtc(page, httpRequests);
  await newChat(page).click();
  await send(page, 'Say hello.');
  await expect.poll(() => heldEvents(page)).toContain('turn_complete');

  const events = await heldEvents(page);
  const ended = events.indexOf('turn_complete');
  expect(events.indexOf('message:Hello from the fake model.')).toBeGreaterThanOrEqual(0);
  expect(events.slice(ended)).not.toContain('message:Hello from the fake model.');
  expect(events.slice(ended)).not.toContain('content_block');
  expect(events.slice(ended)).not.toContain('text_segment');

  await release(page);
  await expect(shown(page, 'Hello from the fake model.')).toHaveCount(1);
  await expectTurnOver(page);
  await expect(shown(page, 'Hello from the fake model.')).toHaveCount(1);
  await expect(shown(page, 'Say hello.')).toHaveCount(1);
  await expect(shown(page, '[Ling]')).toHaveCount(1);
});

test.describe('a live run', () => {
  test.use({
    scenario: {
      scripts: {
        ling: [{ tool: 'Bash', args: { cmd: 'echo started > started.txt; sleep 120', timeout_ms: 180_000 } }, { text: 'Back again.' }],
      },
    },
  });

  /** A new chat whose run sits in a two-minute Bash, stopped from the box. */
  async function stopLiveRun(page: Page) {
    await newChat(page).click();
    await send(page, 'Wait a while.');
    const c = chat(page);
    await c.getByTestId('permission-card').getByTestId('permission-directory').last().click();
    await expect(c.locator('[data-testid="tool-call"][data-tool="Bash"]')).toHaveAttribute('data-status', 'running');
    await expect(c.getByTestId('chat-input')).toHaveAttribute('data-busy', 'true');
    await c.getByRole('button', { name: 'Stop agent' }).click();
    await expectTurnOver(page);
  }

  test('Stop ends it, marks it interrupted, and the chat goes on', async ({ page, world, httpRequests }) => {
    await page.goto(world.url);
    await expectWebRtc(page, httpRequests);
    await stopLiveRun(page);

    const c = chat(page);
    await expect(c.getByTestId('interrupted-marker')).toHaveCount(1);
    await expect(c.getByRole('button', { name: 'Stop agent' })).toHaveCount(0);
    // The box takes the next message, and it runs.
    await send(page, 'Still there?');
    await expect(shown(page, 'Back again.')).toHaveCount(1);
    await expectTurnOver(page);
    await expectScriptedCalls(world, ['ling', 'ling']);
  });

  // Found by this suite (2026-10-06): live, the stopped Bash still showed
  // running and a second, empty [Ling] bubble opened; a reload showed one
  // bubble and the call finished. The Stop request said Idle before the run
  // had ended, so the run's own last events landed after the page closed
  // the turn; now only the run's own end says Idle.
  test('a stopped run shows live as after a reload', async ({ page, world, httpRequests }) => {
    await page.goto(world.url);
    await expectWebRtc(page, httpRequests);
    await stopLiveRun(page);

    const c = chat(page);
    await expect(c.locator('[data-testid="tool-call"][data-tool="Bash"]')).not.toHaveAttribute('data-status', 'running', { timeout: 5_000 });
    await expect(shown(page, '[Ling]')).toHaveCount(1, { timeout: 5_000 });
    await expect(c.locator('[data-testid="tool-call"][data-tool="Bash"]')).toHaveAttribute('data-status', 'failed');

    // The saved call says it failed, as the live one did.
    await page.reload();
    await expectWebRtc(page, httpRequests);
    await expect(c.locator('[data-testid="tool-call"][data-tool="Bash"]')).toHaveAttribute('data-status', 'failed');
    await expect(shown(page, '[Ling]')).toHaveCount(1);
  });
});

// Found live (2026-10-22): a picture asked for, stopped mid-tool, then asked
// for again. The second turn's tool row, picture and answer showed under
// BOTH messages, and the stopped call showed ✓. Each turn keeps its own.
test.describe('a stopped run, then a turn with a tool', () => {
  test.use({
    scenario: {
      scripts: {
        ling: [
          { tool: 'Bash', args: { cmd: 'echo started > started.txt; sleep 120', timeout_ms: 180_000 } },
          // The same tool again, as the picture was asked for again.
          { tool: 'Bash', args: { cmd: 'echo drawn' } },
          { text: 'Drawn this time.' },
        ],
      },
    },
  });

  test("each message keeps its own reply, and the stopped call stays failed", async ({ page, world, httpRequests }) => {
    await page.goto(world.url);
    await expectWebRtc(page, httpRequests);
    await newChat(page).click();
    // From the start of a second, so the stop and the next message fall in it
    // too: saved rows carry whole seconds, and the stopped call was drawn
    // under that message (2026-12-22).
    await page.waitForFunction(() => Date.now() % 1000 < 40, undefined, { polling: 5 });
    await send(page, 'Draw a half-auto one.');
    const c = chat(page);
    await c.getByTestId('permission-card').getByTestId('permission-directory').last().click();
    const bash = c.locator('[data-testid="tool-call"][data-tool="Bash"]');
    await expect(bash.first()).toHaveAttribute('data-status', 'running');
    await c.getByRole('button', { name: 'Stop agent' }).click();
    await expectTurnOver(page);

    // `echo` runs unasked in chat mode.
    await send(page, 'Draw a full-auto one.');
    await expect(shown(page, 'Drawn this time.')).toHaveCount(1);
    await expectTurnOver(page);

    const live = async () => {
      await expect(shown(page, 'Drawn this time.')).toHaveCount(1);
      await expect(bash).toHaveCount(2);
      await expect(bash.nth(0)).toHaveAttribute('data-status', 'failed');
      await expect(bash.nth(1)).toHaveAttribute('data-status', 'done');
      await expect(c.getByTestId('interrupted-marker')).toHaveCount(1);
      // The answer sits after the second message, the stopped call before it.
      const order = await c.evaluate((root) => {
        const text = root.textContent || '';
        return {
          first: text.indexOf('Draw a half-auto one.'),
          stopped: text.indexOf('sleep 120'),
          second: text.indexOf('Draw a full-auto one.'),
          drawn: text.indexOf('echo drawn'),
          answer: text.indexOf('Drawn this time.'),
        };
      });
      expect(order.first).toBeLessThan(order.stopped);
      expect(order.stopped).toBeLessThan(order.second);
      expect(order.second).toBeLessThan(order.drawn);
      expect(order.drawn).toBeLessThan(order.answer);
    };
    await live();
    await page.reload();
    await expectWebRtc(page, httpRequests);
    await live();
    await expectScriptedCalls(world, ['ling', 'ling', 'ling']);
  });
});

// A run binds to its own bubble by run id (session.md § Runs): away to
// another session while it works, back before it ends — its call and answer
// stay under its own message, once, live and after a reload.
test.describe('a mid-turn switch to another session and back', () => {
  test.use({
    scenario: {
      scripts: { ling: [{ tool: 'Bash', args: { cmd: 'echo started > started.txt; sleep 4' } }, { text: 'Slept well.' }] },
    },
  });

  test('the run keeps its call and answer under its own message', async ({ page, world, httpRequests }) => {
    await page.goto(world.url);
    await expectWebRtc(page, httpRequests);
    await newChat(page).click();
    await send(page, 'Take a nap.');
    const c = chat(page);
    await c.getByTestId('permission-card').getByTestId('permission-directory').last().click();
    const bash = c.locator('[data-testid="tool-call"][data-tool="Bash"]');
    await expect(bash).toHaveAttribute('data-status', 'running');

    const rows = page.getByTestId('session-row');
    await rows.filter({ hasText: 'Ferry notes' }).click();
    await expect(shown(page, 'Every thirty minutes on Sundays.')).toHaveCount(1);
    await rows.filter({ hasText: 'Take a nap.' }).click();

    const kept = async () => {
      await expect(shown(page, 'Slept well.')).toHaveCount(1, { timeout: 15_000 });
      await expectTurnOver(page);
      await expect(shown(page, 'Take a nap.')).toHaveCount(1);
      await expect(shown(page, '[Ling]')).toHaveCount(1);
      await expect(bash).toHaveCount(1);
      await expect(bash).toHaveAttribute('data-status', 'done');
      await expect(shown(page, 'Every thirty minutes on Sundays.')).toHaveCount(0);
      const order = await c.evaluate((root) => {
        const text = root.textContent || '';
        return [text.indexOf('Take a nap.'), text.indexOf('sleep 4'), text.indexOf('Slept well.')];
      });
      expect(order[0]).toBeLessThan(order[1]);
      expect(order[1]).toBeLessThan(order[2]);
    };
    await kept();
    await page.reload();
    await expectWebRtc(page, httpRequests);
    await kept();
    await expectScriptedCalls(world, ['ling', 'ling']);
  });
});

// Words typed while a question form is open answer it, and are a line of
// theirs in the thread all the same (server/chat/admin.rs `keep_words`).
test.describe('a line typed over an open question', () => {
  test.use({
    scenario: {
      scripts: {
        ling: [
          { tool: 'AskUser', args: { questions: [{ question: 'Which box?', header: 'Box', options: [{ label: 'Red' }, { label: 'Blue' }] }] } },
          { text: 'Neither, then.' },
        ],
      },
    },
  });

  test('stands as their own bubble, live and after a reload', async ({ page, world, httpRequests }) => {
    await page.goto(world.url);
    await expectWebRtc(page, httpRequests);
    await newChat(page).click();
    await send(page, 'Pick a box');
    const question = page.getByText('Which box?', { exact: true }).filter({ visible: true });
    await expect(question).toHaveCount(1);
    await send(page, 'I slept badly.');

    const c = chat(page);
    const drawn = async () => {
      await expect(shown(page, 'Neither, then.')).toHaveCount(1);
      await expectTurnOver(page);
      await expect(question).toHaveCount(0);
      const theirs = c.locator('.chat-row.justify-end');
      await expect(theirs).toHaveCount(2);
      await expect(theirs.nth(1)).toContainText('I slept badly.');
      const at = await c.evaluate((root) => ['Pick a box', 'I slept badly.', 'Neither, then.'].map((t) => (root.textContent || '').indexOf(t)));
      expect(at).toEqual([...at].sort((a, b) => a - b));
    };
    await drawn();
    await page.reload();
    await expectWebRtc(page, httpRequests);
    await drawn();
    await expectScriptedCalls(world, ['ling', 'ling']);
  });
});
