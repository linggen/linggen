// A spoken talk in Work mode goes on while Ling works, whatever folder her
// work moves to. A session's first Bash always tells the page its folder
// (`working_folder`), and a `cd` tells it a new one: neither is a hang-up.
// The voice service is played here (its token door by a loopback server, its
// two sockets in the browser): no key, no request leaves this machine.
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { existsSync, mkdirSync, readdirSync, readFileSync } from 'node:fs';
import path from 'node:path';
import type { Page, WebSocketRoute } from '@playwright/test';
import { test as base, expect, expectWebRtc, expectTurnOver, chat, composer, shown, type Reply, type World } from '../support/world';
import { standInForShell } from '../support/shell';

const ANSWER = 'The pace is right now.';

const test = base.extend<{ steps: Reply[]; tokens: string }>({
  steps: [[], { option: true }],
  tokens: async ({}, use) => {
    const server: Server = createServer((_, res) => {
      res.setHeader('content-type', 'application/json');
      res.end(JSON.stringify({ token: 'st-fake-not-real', expires_at: 4_000_000_000 }));
    });
    await new Promise<void>((ready) => server.listen(0, '127.0.0.1', ready));
    await use(`http://127.0.0.1:${(server.address() as AddressInfo).port}`);
    server.close();
  },
  scenario: async ({ steps, tokens }, use) => {
    await use({
      scripts: { ling: [...steps, { text: ANSWER }] },
      env: { LINGGEN_LIVE_DEV: '1', LINGGEN_LIVE_ALIBABA_KEY: 'sk-fake-not-real', LINGGEN_LIVE_ALIBABA_BASE: tokens },
    });
  },
});

/** The voice service's two sockets: `hear` tells the page a line was said,
 *  `speak` answers each task with silence and keeps the words it was given. */
async function playVoice(page: Page) {
  const spoken: string[] = [];
  let ear: WebSocketRoute | undefined;
  await page.routeWebSocket(/qwencloudapi\.com/, (ws) => {
    const tell = (frame: object) => ws.send(JSON.stringify(frame));
    if (ws.url().includes('/realtime')) {
      ear = ws;
      ws.onMessage((data) => {
        if (JSON.parse(String(data)).type === 'session.update') tell({ type: 'session.updated' });
      });
      tell({ type: 'session.created' });
      return;
    }
    ws.onMessage((data) => {
      const { header, payload } = JSON.parse(String(data));
      const event = (name: string) => tell({ header: { event: name, task_id: header.task_id }, payload: {} });
      if (header.action === 'run-task') event('task-started');
      if (header.action === 'continue-task') spoken.push(payload.input.text.trim());
      if (header.action === 'finish-task') {
        ws.send(Buffer.alloc(4800)); // a tenth of a second of silence
        event('task-finished');
      }
    });
  });
  return {
    spoken,
    says: (transcript: string) =>
      ear!.send(JSON.stringify({ type: 'conversation.item.input_audio_transcription.completed', transcript })),
  };
}

/** A chat in a project folder of its own: a talk there starts in Work mode. */
async function projectChat(world: World) {
  const root = path.join(world.work, 'run-log');
  mkdirSync(path.join(root, 'site'), { recursive: true });
  const made = await fetch(`${world.url}/api/sessions`, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ title: 'Run log', project_root: root, user_type: 'owner' }),
  });
  return (await made.json()).id as string;
}

async function talkThroughTheWork(page: Page, voice: Awaited<ReturnType<typeof playVoice>>, world: World) {
  const c = chat(page);
  await c.getByRole('button', { name: 'Start voice chat' }).click();
  await page.getByRole('button', { name: 'OK', exact: true }).click();
  const mode = c.getByRole('group', { name: 'Voice mode' });
  await expect(mode.getByRole('button', { name: 'Work' })).toHaveAttribute('aria-pressed', 'true');
  await expect(c.getByText('Listening…')).toBeVisible();

  voice.says('The pace on my run page looks wrong. Can you fix it?');
  const card = c.getByTestId('permission-card');
  await expect(card.or(shown(page, ANSWER)).first()).toBeVisible();
  if (await card.isVisible()) await card.getByTestId('permission-directory').last().click();
  await expect(shown(page, ANSWER)).toHaveCount(1);
  await expectTurnOver(page);

  await expect(c.getByRole('button', { name: 'End call' }), 'the talk is still open').toBeVisible();
  await expect.poll(() => voice.spoken.join(' '), 'her answer is read aloud').toContain(ANSWER);
  expect(world.engineLog()).not.toMatch(/\[live\] talk-\S+ in \S+ ended/);
}

// It takes a moment, as real work does: the page learns that a turn is to be
// read aloud from the run's row in its state, pushed while the run goes on.
const bash = (cmd: string): Reply => ({ tool: 'Bash', args: { cmd: `${cmd} && sleep 3`, description: 'Look at the page' } });

test.describe('a chat opened by its link', () => {
  test.use({ steps: [bash('ls')] });
  test('her first command does not end the talk', async ({ page, world, httpRequests }) => {
    const voice = await playVoice(page);
    await page.goto(`${world.url}/?session=${await projectChat(world)}`);
    await expectWebRtc(page, httpRequests);
    await talkThroughTheWork(page, voice, world);
  });
});

test.describe('a chat picked in the list', () => {
  test.use({ steps: [bash('cd site && ls')] });
  test('moving to another folder does not end the talk', async ({ page, world, httpRequests }) => {
    const voice = await playVoice(page);
    await projectChat(world);
    await page.goto(world.url);
    await expectWebRtc(page, httpRequests);
    await page.getByText('Run log').first().click();
    await talkThroughTheWork(page, voice, world);
  });
});

// She opens an app by voice: its tab comes to the front, and the call is
// neither cut nor hidden: its bar stands over the app, with End on it.
test.describe('an app she opens in the desktop app', () => {
  test.use({ steps: [[{ tool: 'use_tool', args: { name: 'dice/open' } }, bash('ls')], { option: true }] });
  test('comes to the front with nobody asked, and the talk goes on over it', async ({ page, world, httpRequests }) => {
    const voice = await playVoice(page);
    await standInForShell(page);
    await page.goto(`${world.url}/?session=${await projectChat(world)}`);
    await expectWebRtc(page, httpRequests);
    await chat(page).getByRole('button', { name: 'Start voice chat' }).click();
    await page.getByRole('button', { name: 'OK', exact: true }).click();
    await expect(page.getByText('Listening…')).toBeVisible();

    voice.says('Open the dice table.');
    const tabs = page.getByRole('navigation', { name: 'Tabs' });
    await expect(tabs.getByRole('button', { name: 'dice', exact: true })).toHaveAttribute('aria-current', 'page');
    await expect(chat(page)).toBeHidden();
    await expect.poll(() => voice.spoken.join(' '), 'her answer is read aloud over the app').toContain(ANSWER);
    await expect(page.getByTestId('permission-card')).toHaveCount(0);

    await expect(page.getByText('Voice call')).toHaveCount(1);
    await page.getByRole('button', { name: 'End call' }).click();
    await expect(page.getByText('Voice call')).toHaveCount(0);
  });
});

// A browser opens a new tab only for the person's own click. Refused one, the
// window says nothing, so she is told the page did not come up.
for (const refused of [true, false]) {
  test.describe(`a browser that ${refused ? 'refuses' : 'opens'} the new tab`, () => {
    test.use({ steps: [[{ tool: 'use_tool', args: { name: 'dice/open' } }], { option: true }] });
    test('she is told what came of it', async ({ page, world, httpRequests }) => {
      if (refused) await page.addInitScript(() => { window.open = () => null; });
      await page.goto(`${world.url}/?session=${await projectChat(world)}`);
      await expectWebRtc(page, httpRequests);
      await composer(chat(page)).fill('Open the dice table.');
      await composer(chat(page)).press('Enter');
      await expect(shown(page, ANSWER)).toHaveCount(1);
      const told = readdirSync(path.join(world.linggenHome, 'sessions'))
        .map((id) => path.join(world.linggenHome, 'sessions', id, 'messages.jsonl'))
        .filter(existsSync).map((file) => readFileSync(file, 'utf8')).join('');
      expect(told).toContain(refused ? 'no Linggen window has shown the page of' : 'is open in front of them');
    });
  });
}
