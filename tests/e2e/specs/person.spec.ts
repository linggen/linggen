// A day is its own person's (doc/session.md § Linggen's daily session). A
// phone paired to this Mac and signed in to another account reaches it the
// way a phone on the LAN does: its channel opened with the phone's token,
// every request riding that channel. It is given its own person's day, a
// message it sends naming the builder's day is refused, and nothing of the
// builder's day streams to it.
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { test, expect, expectWebRtc, send, composer } from '../support/world';

const PHONE = { id: 'phone-friend', token: 'tok-friend-phone', account: 'u-friend' };

test.use({ scenario: { scripts: { ling: [{ text: 'Rolled for the friend.' }, { text: 'BUILDER-ONLY reply.' }] } } });

/** The friend's phone, paired to this Mac and signed in to their account. */
function pairFriendsPhone(home: string) {
  // The relay vouched for the account: an unvouched claim is its device, not a person.
  const row = {
    id: PHONE.id, name: "Friend's phone", secret: PHONE.token, created_at: 0, kind: 'phone',
    account: { id: PHONE.account, name: 'Friend' }, verified_account: PHONE.account,
  };
  writeFileSync(`${home}/paired-devices.json`, JSON.stringify([row]));
}

/** The owner gives the friend the app these tests open, at read: a person
 *  nobody set anything for is a Guest, with Lingjing and DJ
 *  (doc/permission-spec.md § People). Without it every request naming the app is
 *  refused `not_your_app`, whoever's day it names. */
async function giveDice(world: { url: string }, request: import('@playwright/test').APIRequestContext) {
  const set = await request.put(`${world.url}/api/people/${PHONE.account}`, { data: { apps: ['dice'], level: 'read' } });
  expect(set.status()).toBe(200);
}

/** The owner shares the Mac's fake model with the friend, at this Mac: a person
 *  nobody shared a model with takes no turn here (doc/permission-spec.md § People). */
async function shareTheModel(world: { url: string }, request: import('@playwright/test').APIRequestContext) {
  const set = await request.put(`${world.url}/api/people/${PHONE.account}`, { data: { models: ['fake-ling'] } });
  expect(set.status()).toBe(200);
}

const rows = (home: string, sid: string) => {
  try {
    return readFileSync(`${home}/sessions/${sid}/messages.jsonl`, 'utf8');
  } catch {
    return '';
  }
};

test("another person's paired phone, over the channel, gets its own day and never the builder's", async ({ page, world, request, httpRequests }) => {
  pairFriendsPhone(world.linggenHome);
  // The Mac knows the phone once its token is answered.
  await expect
    .poll(async () => (await request.get(`${world.url}/api/pair/me`, { headers: { 'x-linggen-device': PHONE.token } })).status())
    .toBe(200);
  await giveDice(world, request);
  await shareTheModel(world, request);
  const config = await (await request.get(`${world.url}/api/config`)).json();
  config.agent.daily_session = true;
  await request.post(`${world.url}/api/config`, { data: config });
  const mine: string = (await (await request.get(`${world.url}/api/sessions/day`)).json()).id;

  // The channel is opened as the phone's: its token, from off this Mac.
  await page.route('**/api/rtc/whip', (route) =>
    route.continue({
      headers: { ...route.request().headers(), 'x-linggen-device': PHONE.token, 'x-linggen-actor-device': PHONE.id },
    }));
  await page.goto(`${world.url}/embed?skill=dice&session=${mine}&hide_toolbar=1`);
  await expectWebRtc(page, httpRequests);
  await expect(composer(page)).toBeVisible();

  const theirs: string = await page.evaluate(async () => (await (await fetch('/api/sessions/day')).json()).id);
  expect(theirs, "the phone was handed the builder's day").not.toBe(mine);
  expect(theirs).toMatch(/^sess-day-\d{4}-\d{2}-\d{2}-p-[0-9a-f]+$/);

  // A message from a page pinned to the builder's day is refused; one with
  // no session lands in the phone's own day.
  await send(page, 'FRIEND-WORDS roll for me');
  const own = await page.evaluate(async (work) => {
    const r = await fetch('/api/chat', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ project_root: work, message: 'FRIEND-OWN roll', skill_name: 'dice' }),
    });
    return (await r.json()).session_id;
  }, world.work);
  expect(own).toBe(theirs);
  await expect.poll(() => rows(world.linggenHome, theirs)).toContain('FRIEND-OWN');
  // Its answer first: the scripted replies are handed out in the order the
  // model is called, so the builder's turn must not start before this one ends.
  await expect.poll(() => rows(world.linggenHome, theirs)).toContain('Rolled for the friend.');
  expect(rows(world.linggenHome, mine), "the phone wrote into the builder's day").not.toContain('FRIEND-');

  // The builder talks in their own day, on this Mac: the phone, pinned to
  // that day's id, is streamed none of it.
  await request.post(`${world.url}/api/chat`, {
    data: { session_id: mine, project_root: world.work, message: 'BUILDER-ONLY words', skill_name: 'dice' },
  });
  await expect.poll(() => rows(world.linggenHome, mine)).toContain('BUILDER-ONLY reply.');
  await page.waitForTimeout(500);
  await expect(page.getByText('BUILDER-ONLY')).toHaveCount(0);
});

/** Records every page_state the engine pushes on the page's channels. */
function recordPageStates() {
  const seen: unknown[] = [];
  (window as unknown as { __pageStates: unknown[] }).__pageStates = seen;
  const desc = Object.getOwnPropertyDescriptor(RTCDataChannel.prototype, 'onmessage')!;
  Object.defineProperty(RTCDataChannel.prototype, 'onmessage', {
    configurable: true,
    get() {
      return desc.get!.call(this);
    },
    set(fn: ((e: MessageEvent) => unknown) | null) {
      desc.set!.call(this, function (this: RTCDataChannel, e: MessageEvent) {
        try {
          const msg = JSON.parse(e.data);
          if (msg.kind === 'page_state') seen.push(msg.data);
        } catch {
          // not JSON: not a page state
        }
        return fn?.call(this, e);
      });
    },
  });
}

test.describe('page state and notes', () => {
  test.use({
    scenario: {
      scripts: {
        ling: [
          {
            tool: 'AskUser',
            args: { questions: [{ question: 'BUILDER-QUESTION which box?', header: 'Box', options: [{ label: 'Red' }, { label: 'Blue' }] }] },
          },
          { text: 'Red.' },
        ],
      },
    },
  });

  test("another person's phone, over the channel, is shown nothing of the builder's day and none of their notes", async ({ page, world, request, httpRequests }) => {
    pairFriendsPhone(world.linggenHome);
    await expect
      .poll(async () => (await request.get(`${world.url}/api/pair/me`, { headers: { 'x-linggen-device': PHONE.token } })).status())
      .toBe(200);
    await giveDice(world, request);
    const config = await (await request.get(`${world.url}/api/config`)).json();
    config.agent.daily_session = true;
    await request.post(`${world.url}/api/config`, { data: config });
    const mine: string = (await (await request.get(`${world.url}/api/sessions/day`)).json()).id;
    mkdirSync(`${world.linggenHome}/notes`, { recursive: true });
    const note = { id: 'n1', text: 'BUILDER-NOTE the parcel', written_at: 0, device: 'mac' };
    writeFileSync(`${world.linggenHome}/notes/yinyue.json`, JSON.stringify({ next: 2, notes: [note] }));
    const own = await (await request.get(`${world.url}/api/notes?agent=yinyue`)).json();
    expect(own.notes, "the builder's own notes").toHaveLength(1);

    // The builder's day waits on a question.
    await request.post(`${world.url}/api/chat`, {
      data: { session_id: mine, project_root: world.work, message: 'Pick a box', skill_name: 'dice' },
    });
    await expect
      .poll(async () => JSON.stringify(await (await request.get(`${world.url}/api/pending-ask-user?skill=dice`)).json()))
      .toContain('BUILDER-QUESTION');

    // The friend's phone opens a page that says it views the builder's day.
    await page.addInitScript(recordPageStates);
    await page.route('**/api/rtc/whip', (route) =>
      route.continue({
        headers: { ...route.request().headers(), 'x-linggen-device': PHONE.token, 'x-linggen-actor-device': PHONE.id },
      }));
    await page.goto(`${world.url}/embed?skill=dice&session=${mine}&hide_toolbar=1`);
    await expectWebRtc(page, httpRequests);
    await expect(composer(page)).toBeVisible();
    await expect.poll(() => page.evaluate(() => (window as unknown as { __pageStates: unknown[] }).__pageStates.length)).toBeGreaterThan(0);
    await page.waitForTimeout(1000);

    const states = await page.evaluate(() => JSON.stringify((window as unknown as { __pageStates: unknown[] }).__pageStates));
    const notes = await page.evaluate(async () => (await (await fetch('/api/notes?agent=yinyue')).json()).notes);
    const wrong: string[] = [];
    if (states.includes(`"session_id":"${mine}"`)) wrong.push("a page state shows the builder's day");
    if (states.includes('BUILDER-QUESTION')) wrong.push("a page state shows the builder's question");
    if (JSON.stringify(notes).includes('BUILDER-NOTE')) wrong.push("the builder's notes were read");
    expect(wrong).toEqual([]);
  });
});

test.describe('every route', () => {
  test.use({
    scenario: {
      scripts: {
        ling: [
          {
            tool: 'AskUser',
            args: { questions: [{ question: 'BUILDER-QUESTION which box?', header: 'Box', options: [{ label: 'Red' }, { label: 'Blue' }] }] },
          },
          { text: 'Red.' },
        ],
      },
    },
  });

  test("another person's phone, over the channel, is refused the builder's day by every kind of route", async ({ page, world, request, httpRequests }) => {
    pairFriendsPhone(world.linggenHome);
    await expect
      .poll(async () => (await request.get(`${world.url}/api/pair/me`, { headers: { 'x-linggen-device': PHONE.token } })).status())
      .toBe(200);
    await giveDice(world, request);
    const config = await (await request.get(`${world.url}/api/config`)).json();
    config.agent.daily_session = true;
    await request.post(`${world.url}/api/config`, { data: config });
    const mine: string = (await (await request.get(`${world.url}/api/sessions/day`)).json()).id;
    await request.post(`${world.url}/api/chat`, {
      data: { session_id: mine, project_root: world.work, message: 'BUILDER-WORDS pick a box', skill_name: 'dice' },
    });
    await expect
      .poll(async () => JSON.stringify(await (await request.get(`${world.url}/api/pending-ask-user?skill=dice`)).json()))
      .toContain('BUILDER-QUESTION');
    const asks = await (await request.get(`${world.url}/api/pending-ask-user?skill=dice`)).json();
    const qid: string = asks[0].question_id;

    await page.route('**/api/rtc/whip', (route) =>
      route.continue({
        headers: { ...route.request().headers(), 'x-linggen-device': PHONE.token, 'x-linggen-actor-device': PHONE.id },
      }));
    await page.goto(`${world.url}/embed?skill=dice&hide_toolbar=1`);
    await expectWebRtc(page, httpRequests);
    await expect(composer(page)).toBeVisible();

    const seen = await page.evaluate(
      async ({ mine, qid, work }) => {
        const call = async (method: string, url: string, body?: unknown) => {
          const init: RequestInit = { method, headers: { 'content-type': 'application/json' } };
          if (body !== undefined) init.body = JSON.stringify(body);
          try {
            const r = await fetch(url, init);
            return { status: r.status, text: await r.text() };
          } catch (e) {
            return { status: 0, text: String(e) };
          }
        };
        const q = encodeURIComponent(mine);
        return {
          read: await call('GET', '/api/pending-ask-user?skill=dice'),
          answer: await call('POST', '/api/ask-user-response', { question_id: qid, answers: [{ question_index: 0, selected: ['Red'], custom_text: null }] }),
          clear: await call('POST', '/api/chat/clear', { session_id: mine }),
          plan: await call('POST', '/api/plan/approve', { session_id: mine }),
          permission: await call('PATCH', '/api/sessions/permission', { session_id: mine, path: work, mode: 'admin' }),
          pictures: await call('GET', `/api/sessions/images?session_id=${q}&name=x.png`),
          prompt: await call('GET', `/api/chat/system-prompt?session_id=${q}&agent_id=ling&project_root=${encodeURIComponent(work)}`),
          her: await call('POST', '/api/yinyue/chat', { text: 'hi' }),
          remove: await call('DELETE', '/api/sessions/all', { session_id: mine }),
        };
      },
      { mine, qid, work: world.work },
    );
    const wrong: string[] = [];
    if (seen.read.text.includes('BUILDER-QUESTION')) wrong.push('read the question');
    for (const [what, r] of Object.entries(seen)) {
      // A question it may not answer looks like an unknown one (404).
      const refused = what === 'answer' ? [403, 404] : [403];
      if (what !== 'read' && !refused.includes(r.status)) wrong.push(`${what}: ${r.status} ${r.text.slice(0, 80)}`);
    }
    const still = JSON.stringify(await (await request.get(`${world.url}/api/pending-ask-user?skill=dice`)).json());
    if (!still.includes('BUILDER-QUESTION')) wrong.push('the question was answered');
    if (!rows(world.linggenHome, mine).includes('BUILDER-WORDS')) wrong.push('the day was cleared or deleted');
    expect(wrong).toEqual([]);
  });
});

/** Keeps the page's control channel (`window.__control`) and every line she
 *  is given to speak on it (`window.__heard`). */
function keepControlAndHer() {
  const w = window as unknown as { __control?: RTCDataChannel; __heard: string[] };
  w.__heard = [];
  const make = RTCPeerConnection.prototype.createDataChannel;
  RTCPeerConnection.prototype.createDataChannel = function (this: RTCPeerConnection, label: string, init?: RTCDataChannelInit) {
    const dc = make.call(this, label, init);
    if (label === 'control') {
      w.__control = dc;
      dc.addEventListener('message', (e: MessageEvent) => {
        try {
          const msg = JSON.parse(e.data);
          if (msg.kind === 'pet_speak') w.__heard.push(String(msg.text ?? ''));
        } catch {
          // not JSON: not her line
        }
      });
    }
    return dc;
  };
}

/** Opens the friend's phone's page on its own channel. */
async function openFriendsPage(page: import('@playwright/test').Page, url: string, httpRequests: string[]) {
  await page.addInitScript(keepControlAndHer);
  await page.route('**/api/rtc/whip', (route) =>
    route.continue({
      headers: { ...route.request().headers(), 'x-linggen-device': PHONE.token, 'x-linggen-actor-device': PHONE.id },
    }));
  await page.goto(`${url}/embed?skill=dice&hide_toolbar=1`);
  await expectWebRtc(page, httpRequests);
  await expect(composer(page)).toBeVisible();
}

/** Turns the setting on, with the friend's phone paired; the builder's day. */
async function dayOnWithFriend(world: { url: string; linggenHome: string }, request: import('@playwright/test').APIRequestContext) {
  pairFriendsPhone(world.linggenHome);
  await expect
    .poll(async () => (await request.get(`${world.url}/api/pair/me`, { headers: { 'x-linggen-device': PHONE.token } })).status())
    .toBe(200);
  await giveDice(world, request);
  const config = await (await request.get(`${world.url}/api/config`)).json();
  config.agent.daily_session = true;
  await request.post(`${world.url}/api/config`, { data: config });
  return (await (await request.get(`${world.url}/api/sessions/day`)).json()).id as string;
}

test.describe('her stage', () => {
  test.use({ scenario: { scripts: { yinyue: [{ text: 'HER-LINE for the builder.' }] } } });

  test("another person's phone holding her stage is given none of the builder's words nor her lines to them", async ({ page, world, request, httpRequests }) => {
    const mine = await dayOnWithFriend(world, request);
    await openFriendsPage(page, world.url, httpRequests);
    const theirs: string = await page.evaluate(async () => (await (await fetch('/api/sessions/day')).json()).id);
    expect(theirs).not.toBe(mine);
    // The phone's app opens her stage, on its own day — as its stage page does.
    await page.evaluate((session) => {
      const w = window as unknown as { __control: RTCDataChannel };
      w.__control.send(JSON.stringify({ type: 'yinyue_subscribe', stage: true, session }));
    }, theirs);
    await page.waitForTimeout(500);

    // The builder talks to her on this Mac.
    await request.post(`${world.url}/api/yinyue/chat`, { data: { text: 'BUILDER-TO-HER hello' } });
    await expect.poll(async () => (await world.calls()).filter((c) => c.agent === 'yinyue').length).toBeGreaterThan(0);
    await page.waitForTimeout(1500);

    const heard: string[] = await page.evaluate(() => (window as unknown as { __heard: string[] }).__heard);
    const wrong: string[] = [];
    if (rows(world.linggenHome, theirs).includes('BUILDER-TO-HER')) wrong.push("the builder's words landed in the phone's day");
    if (heard.some((l) => l.includes('HER-LINE'))) wrong.push("the phone was given her line to the builder");
    expect(wrong).toEqual([]);
  });
});

test.describe('an app moment', () => {
  test.use({ scenario: { scripts: { yinyue: [{ text: 'HER-ANSWER to the moment.' }] } } });

  test("another person's app moment does not wake her in the builder's day", async ({ page, world, request, httpRequests }) => {
    const mine = await dayOnWithFriend(world, request);
    await openFriendsPage(page, world.url, httpRequests);
    const status = await page.evaluate(async () => {
      const r = await fetch('/api/yinyue/event', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ app: 'dice', text: 'FRIEND-MOMENT the die rolled a six', asked: true }),
      });
      return r.status;
    });
    // An asked moment wakes her at once; give a busy machine time to.
    await page.waitForTimeout(10_000);
    const woken = (await world.calls()).filter((c) => c.agent === 'yinyue').length;
    const wrong: string[] = [];
    if (woken > 0) wrong.push(`she was woken ${woken} time(s) (the moment answered ${status})`);
    if (rows(world.linggenHome, mine).includes('HER-ANSWER')) wrong.push("her answer is in the builder's day");
    expect(wrong).toEqual([]);
  });
});

test.describe("the builder's own stage", () => {
  test.use({ scenario: { scripts: { yinyue: [{ text: 'HER-LINE to the builder.' }] } } });

  test("the builder's page holds her and keeps its readings; another person's phone keeps none", async ({ page, world, request, httpRequests, browser }) => {
    await dayOnWithFriend(world, request);
    // The builder's own page on this Mac: its stage holds her for the builder.
    await page.addInitScript(keepControlAndHer);
    await page.goto(`${world.url}/embed?skill=dice&hide_toolbar=1`);
    await expectWebRtc(page, httpRequests);
    await expect(composer(page)).toBeVisible();
    await page.evaluate(() => {
      const w = window as unknown as { __control: RTCDataChannel };
      w.__control.send(JSON.stringify({ type: 'yinyue_subscribe', stage: true }));
      w.__control.send(JSON.stringify({ type: 'topic_publish', topic: 'phone', op: 'status', payload: { who: 'BUILDER' }, retain: true }));
    });
    // The friend's phone, on its own channel, holds a stage and publishes too.
    const friend = await (await browser.newContext()).newPage();
    await friend.addInitScript(keepControlAndHer);
    await friend.route('**/api/rtc/whip', (route) =>
      route.continue({
        headers: { ...route.request().headers(), 'x-linggen-device': PHONE.token, 'x-linggen-actor-device': PHONE.id },
      }));
    await friend.goto(`${world.url}/embed?skill=dice&hide_toolbar=1`);
    await expect(composer(friend)).toBeVisible();
    await expect
      .poll(() => friend.evaluate(() => (window as unknown as { __control?: RTCDataChannel }).__control?.readyState))
      .toBe('open');
    await friend.evaluate(() => {
      const w = window as unknown as { __control: RTCDataChannel };
      w.__control.send(JSON.stringify({ type: 'yinyue_subscribe', stage: true }));
      w.__control.send(JSON.stringify({ type: 'topic_publish', topic: 'phone', op: 'status', payload: { who: 'FRIEND' }, retain: true }));
    });
    await page.waitForTimeout(500);

    await request.post(`${world.url}/api/yinyue/chat`, { data: { text: 'hello' } });
    await expect
      .poll(() => page.evaluate(() => (window as unknown as { __heard: string[] }).__heard.join('|')))
      .toContain('HER-LINE');
    const kept = await (await request.get(`${world.url}/api/topic/latest?topic=phone&op=status`)).text();
    const friendHeard: string[] = await friend.evaluate(() => (window as unknown as { __heard: string[] }).__heard);
    const wrong: string[] = [];
    if (!kept.includes('BUILDER')) wrong.push(`the builder's reading was not kept: ${kept}`);
    if (kept.includes('FRIEND')) wrong.push("the friend's reading was kept");
    if (friendHeard.length > 0) wrong.push("the friend's phone was given her line");
    expect(wrong).toEqual([]);
  });
});
