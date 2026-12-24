// Settings → Members & devices: the owner makes a role — level, apps, a model
// and a daily limit — and gives it to one person of the household, and it
// holds: the page shows the same after a reload, and that person's own view of
// the Mac is what was set.
// A second account's phone is paired as specs/person.spec.ts does it.
import { writeFileSync } from 'node:fs';
import type { APIRequestContext, Page } from '@playwright/test';
import { test, expect, expectWebRtc } from '../support/world';

const PHONE = { id: 'phone-friend', token: 'tok-friend-phone', account: 'u-friend' };
// Every app of tests/fixtures/home/skills: dice, abacus, fixture-options.
const KEEP = 'dice';

function pairFriendsPhone(home: string) {
  // The relay vouched for the account: an unvouched claim is its device, not a person.
  const row = {
    id: PHONE.id, name: "Friend's phone", secret: PHONE.token, created_at: 0, kind: 'phone',
    account: { id: PHONE.account, name: 'Friend' }, verified_account: PHONE.account,
  };
  writeFileSync(`${home}/paired-devices.json`, JSON.stringify([row]));
}

async function friendIsKnown(world: { url: string }, request: APIRequestContext) {
  await expect
    .poll(async () => (await request.get(`${world.url}/api/pair/me`, { headers: { 'x-linggen-device': PHONE.token } })).status())
    .toBe(200);
}

async function openPeople(page: Page, url: string, httpRequests: string[]) {
  await page.goto(`${url}/settings`);
  await expectWebRtc(page, httpRequests);
  await page.getByRole('button', { name: 'Members & devices', exact: true }).click();
}

const friend = (page: Page) => page.locator('[data-testid="person"][data-person="u-friend"]');

test('the owner sets a role once, gives it to a person, and it holds after a reload and in their own view', async ({ page, world, request, httpRequests }) => {
  pairFriendsPhone(world.linggenHome);
  await friendIsKnown(world, request);
  await openPeople(page, world.url, httpRequests);

  const card = friend(page);
  await expect(card).toBeVisible();
  await expect(card.getByText("Friend's phone · Phone")).toBeVisible();
  // Nothing set: the Guest role, shown on the card and not changed there.
  await expect(card.getByTestId('role-select')).toHaveValue('guest');
  await expect(card.getByTestId('set-by-role')).toBeVisible();
  await expect(card.getByRole('button', { name: 'Chat', exact: true })).toHaveAttribute('aria-pressed', 'true');
  await expect(card.getByRole('button', { name: 'Edit', exact: true })).toBeDisabled();

  await page.getByRole('button', { name: 'New role', exact: true }).click();
  const role = page.getByTestId('role-editor');
  await role.getByLabel('Name', { exact: true }).fill('Kid');
  await role.getByRole('button', { name: 'Edit', exact: true }).click();
  await expect(role.getByRole('button', { name: 'Edit', exact: true })).toHaveAttribute('aria-pressed', 'true');

  // Only one app: a new role starts with none.
  const apps = role.locator('[data-app]');
  const names = await apps.evaluateAll((els) => els.map((el) => el.getAttribute('data-app') as string));
  expect(names).toContain(KEEP);
  // A skill with no app page is in the list too, under its own label: the engine's list is what is offered.
  expect(names).toContain('quiet');
  // Other skills are folded under More, closed until opened; the sidebar's name for an app, not its folder's.
  const more = role.getByTestId('more-skills');
  await expect(more.getByText('More', { exact: true })).toBeVisible();
  await expect(role.locator('[data-app="quiet"]')).toBeHidden();
  await expect(role.locator(`[data-app="${KEEP}"]`)).toBeVisible();
  await expect(role.locator('[data-app="abacus"]')).toHaveText(/Abacus/);
  // Apps whose SKILL.md says `list: false` are not offered at all.
  expect(names).not.toContain('fixture-options');
  expect(names).not.toContain('model-lesson');
  await more.getByText('More', { exact: true }).click();
  await expect(role.locator('[data-app="quiet"]')).toBeVisible();
  await role.locator(`[data-app="${KEEP}"]`).click();
  for (const name of names) {
    await expect(role.locator(`[data-app="${name}"]`)).toHaveAttribute('aria-pressed', String(name === KEEP));
  }

  await expect(role.getByTestId('shared-no-model')).toBeVisible();
  const model = role.locator('[data-model]').first();
  const modelId = await model.getAttribute('data-model');
  // The model is said as the Models page says it: its name and its source, not its row id.
  await expect(model).toContainText(' · ');
  await model.click();
  await expect(model).toHaveAttribute('aria-pressed', 'true');
  await expect(role.getByTestId('shared-no-model')).toHaveCount(0);

  await role.getByLabel('Daily limit').fill('200000');
  await role.getByLabel('Daily limit').press('Enter');
  await role.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(role).toHaveCount(0);

  await card.getByTestId('role-select').selectOption({ label: 'Kid' });
  await expect(card.getByTestId('used-today')).toHaveText('Used today: 0 of 200,000');

  // A reload shows what the engine kept.
  await page.reload();
  await expectWebRtc(page, httpRequests);
  await page.getByRole('button', { name: 'Members & devices', exact: true }).click();
  await expect(card.getByTestId('role-select').locator('option:checked')).toHaveText('Kid');
  await expect(card.getByRole('button', { name: 'Edit', exact: true })).toHaveAttribute('aria-pressed', 'true');
  for (const name of names) {
    await expect(card.locator(`[data-app="${name}"]`)).toHaveAttribute('aria-pressed', String(name === KEEP));
  }
  await expect(card.locator(`[data-model="${modelId}"]`)).toHaveAttribute('aria-pressed', 'true');
  await expect(card.getByLabel('Daily limit')).toHaveValue('200000');

  // Their own view of this Mac: only the app they were given.
  const seen = await (await request.get(`${world.url}/api/skills`, { headers: { 'x-linggen-device': PHONE.token } })).json();
  expect((seen as { name: string }[]).map((s) => s.name)).toEqual([KEEP]);
});

test('an app the owner keeps is shown as kept in a person\'s list, not as a choice', async ({ page, world, request, httpRequests }) => {
  pairFriendsPhone(world.linggenHome);
  await friendIsKnown(world, request);
  // The friend has the app to begin with: a person nobody set anything for has
  // Lingjing and DJ, and a card set by a role is read-only as a whole.
  const given = await request.put(`${world.url}/api/people/${PHONE.account}`, { data: { apps: [KEEP] } });
  expect(given.status()).toBe(200);
  const theirSkills = async () => {
    const seen = await (await request.get(`${world.url}/api/skills`, { headers: { 'x-linggen-device': PHONE.token } })).json();
    return (seen as { name: string }[]).map((s) => s.name);
  };
  expect(await theirSkills()).toContain(KEEP);
  await openPeople(page, world.url, httpRequests);
  await expect(friend(page).locator(`[data-app="${KEEP}"]`)).toBeEnabled();

  await page.getByTestId('mine-only').locator(`[data-app="${KEEP}"]`).click();
  const mine = friend(page).locator(`[data-app="${KEEP}"]`);
  await expect(mine).toBeDisabled();
  await expect(mine).toContainText('kept for you');
  await expect.poll(theirSkills).not.toContain(KEEP);
});

test("the page opened from the owner's other computer says people are set at this Mac, and offers no control", async ({ page, world, request, httpRequests }) => {
  const machine = { id: 'machine-studio', token: 'tok-studio', account: null };
  writeFileSync(`${world.linggenHome}/paired-devices.json`, JSON.stringify([
    { id: PHONE.id, name: "Friend's phone", secret: PHONE.token, created_at: 0, kind: 'phone', account: { id: PHONE.account, name: 'Friend' }, verified_account: PHONE.account },
    { id: machine.id, name: 'Studio', secret: machine.token, created_at: 0, kind: 'machine' },
  ]));
  await expect
    .poll(async () => (await request.get(`${world.url}/api/pair/me`, { headers: { 'x-linggen-device': machine.token } })).status())
    .toBe(200);
  // Its channel is the computer's own: admin, but not at this Mac.
  await page.route('**/api/rtc/whip', (route) =>
    route.continue({
      headers: { ...route.request().headers(), 'x-linggen-device': machine.token, 'x-linggen-actor-device': machine.id },
    }));
  await openPeople(page, world.url, httpRequests);
  // The engine answers the list (it is admin) and says the asker is not at this Mac.
  expect(await page.evaluate(async () => (await (await fetch('/api/people')).json()).at_this_mac)).toBe(false);
  await expect(page.getByText('People are set at this Mac itself, not from here.')).toBeVisible();
  await expect(page.locator('[data-testid="person"]')).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Edit', exact: true })).toHaveCount(0);
  await expect(page.getByTestId('role-select')).toHaveCount(0);
  await expect(page.getByTestId('roles-list')).toHaveCount(0);
});

test('a phone with no account is one person, called a signed-out phone', async ({ page, world, request, httpRequests }) => {
  const token = 'tok-signed-out';
  writeFileSync(`${world.linggenHome}/paired-devices.json`, JSON.stringify([
    { id: 'phone-nobody', name: "Ana's phone", secret: token, created_at: 0, kind: 'phone' },
  ]));
  await expect
    .poll(async () => (await request.get(`${world.url}/api/pair/me`, { headers: { 'x-linggen-device': token } })).status())
    .toBe(200);
  await openPeople(page, world.url, httpRequests);
  const card = page.locator('[data-testid="person"][data-person="device:phone-nobody"]');
  await expect(card.getByRole('heading', { name: 'Signed-out phone' })).toBeVisible();
  // One person, titled so: "Guest" is a role they are given, not their name.
  await expect(page.locator('[data-testid="person"]').getByRole('heading')).toHaveText(['Signed-out phone']);
});
