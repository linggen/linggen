// A button under her line on a chat row (doc/perception-spec.md §5 "On a chat
// row"), tapped on real pages in a browser. In an app's own chat the app's page
// moves to the view: no reload, no second tab. On Linggen's main page the app
// opens in a new tab at the view, and the tab is there from the click itself,
// so a slow launch is not a popup the browser refuses.
import { mkdirSync, writeFileSync, appendFileSync } from 'node:fs';
import type { APIRequestContext } from '@playwright/test';
import { test, expect, shown, type World } from '../support/world';

const LINE = 'The herbs on the terrace are ripe.';
const LABEL = 'Go to the field';

/** A made-up app whose page holds its own chat and says which view it was asked for. */
function installGarden(world: World, day: string) {
  const dir = `${world.linggenHome}/skills/garden`;
  mkdirSync(dir, { recursive: true });
  writeFileSync(`${dir}/SKILL.md`, '---\nname: garden\ndescription: A made-up garden.\napp:\n  launcher: web\n  entry: index.html\n---\n\nYou run the garden.\n');
  writeFileSync(`${dir}/index.html`, `<!doctype html><title>Garden</title>
<p id="view">none</p><div id="chat" style="width:600px;height:600px"></div>
<script type="module">
  import { mount } from '/shared/chat-bridge.js';
  const say = (v) => { document.getElementById('view').textContent = v; };
  say(new URLSearchParams(location.search).get('view') ?? 'none');
  addEventListener('message', (e) => { if (e.data?.type === 'linggen:view') say('told ' + e.data.view); });
  mount(document.getElementById('chat'), { skillName: 'garden', sessionId: ${JSON.stringify(day)} });
</script>`);
}

/** The day's session holding her line with one place to open, as her row writer leaves it. */
async function herLine(request: APIRequestContext, world: World): Promise<string> {
  const config = await (await request.get(`${world.url}/api/config`)).json();
  config.agent.daily_session = true;
  await request.post(`${world.url}/api/config`, { data: config });
  const day = (await (await request.get(`${world.url}/api/sessions/day`)).json()).id as string;
  installGarden(world, day);
  await request.post(`${world.url}/api/skills/reload`, { data: {} });
  const row = {
    agent_id: 'yinyue', from_id: 'yinyue', to_id: 'user', content: LINE, timestamp: Math.floor(Date.now() / 1000), is_observation: false,
    place: 'garden', offers: [{ label: LABEL, offer: { kind: 'open', skill: 'garden', view: 'field' } }],
  };
  mkdirSync(`${world.linggenHome}/sessions/${day}`, { recursive: true });
  appendFileSync(`${world.linggenHome}/sessions/${day}/messages.jsonl`, `${JSON.stringify(row)}\n`);
  return day;
}

test("in the app's own chat, her button moves the page it sits in", async ({ page, context, world, request }) => {
  await herLine(request, world);
  await page.goto(`${world.url}/apps/garden/index.html`);
  const button = page.frameLocator('#chat iframe').getByRole('button', { name: LABEL });
  await expect(button).toBeVisible();
  await expect(page.locator('#view')).toHaveText('none');
  await page.evaluate(() => { (window as unknown as { __same: boolean }).__same = true; });
  await button.click();
  await expect(page.locator('#view')).toHaveText('told field');
  expect(await page.evaluate(() => (window as unknown as { __same?: boolean }).__same), 'the page was not reloaded').toBe(true);
  expect(context.pages()).toHaveLength(1);
});

test('on the main page, her button opens the app in a tab that is there from the click', async ({ page, context, world, request }) => {
  const day = await herLine(request, world);
  await page.addInitScript(() => {
    const w = window as unknown as { __inClick: boolean[] };
    w.__inClick = [];
    let clicking = false;
    addEventListener('click', () => { clicking = true; setTimeout(() => { clicking = false; }); }, true);
    const open = window.open.bind(window);
    window.open = (...a) => { w.__inClick.push(clicking); return open(...a); };
  });
  await page.goto(`${world.url}/?session=${day}`);
  // Another place's stretch is folded on the main page (dayFold): opened by the person.
  await page.locator('main').getByRole('button', { name: /garden/i }).first().click();
  await expect(shown(page, LINE)).toHaveCount(1);
  const opened = context.waitForEvent('page');
  await page.getByRole('button', { name: LABEL }).click();
  const tab = await opened;
  await expect(tab.locator('#view')).toHaveText('field');
  expect(await page.evaluate(() => (window as unknown as { __inClick: boolean[] }).__inClick)).toEqual([true]);
  expect(context.pages()).toHaveLength(2);
});
