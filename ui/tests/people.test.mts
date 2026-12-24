// Settings → People: the rules the page keeps (lib/people.mts) and what it says.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import {
  rolePreview, LEVELS, MODES, ROLE_PRESETS, WORDS, appChoices, appRows, personTitle, splitApps, appsAfterToggle, arrivalLine, deviceLabel, limitFromText, limitText,
  modelRows, modelsAfterToggle, offeredApps, usedLine,
  canDeleteRole, emptyRole, modeLabel, normalizedRole, personRole, replyRoles, roleHolders, roleNameOk, roleUnknown, rolesSupported,
  settingsOfRole, withDefaultMode, withMaximumMode,
  type PeopleReply, type Role,
} from '../src/lib/people.mts';
import { translateFrom } from '../src/lib/i18nMatch.mts';

const ZH: Record<string, string> = new Function(
  readFileSync(new URL('../src/lib/strings-zh.ts', import.meta.url), 'utf8').replace(/^export const ZH[^=]*=/m, 'return '),
)();

/** Every sentence of `WORDS`, flat — what the tests walk. */
function allWords(): string[] {
  const out: string[] = [];
  const walk = (value: unknown) => {
    if (typeof value === 'string') out.push(value);
    else if (value && typeof value === 'object') Object.values(value).forEach(walk);
  };
  walk(WORDS);
  return out;
}

const installed = [
  { name: 'dice', label: 'Dice', app: true, listed: true },
  { name: 'music', label: 'Music', app: true, listed: true },
  { name: 'money', label: 'Money', app: true, listed: true },
];

test('every sentence is at most twenty words and has a Chinese entry', () => {
  for (const text of allWords()) {
    assert.ok(text.split(/\s+/).length <= 20, `too long: ${text}`);
  }
  const shown = [...allWords(), ...LEVELS.map((l) => l.label), ...ROLE_PRESETS.map((p) => p.label), usedLine(1200, null), usedLine(1200, 200000)];
  for (const text of shown) {
    const zh = translateFrom(ZH, text);
    assert.ok(zh && /\p{Script=Han}/u.test(zh), `no Chinese for: ${text}`);
  }
  assert.equal(translateFrom(ZH, usedLine(1200, 200000)), '今日已用：1,200／200,000');
});

test('three levels are offered, admin never', () => {
  assert.deepEqual(LEVELS.map((l) => l.id), ['chat', 'read', 'edit']);
});

test('apps: all means every app the owner has not kept; a kept app is shown, never a choice', () => {
  const rows = appRows(installed, ['money'], null);
  assert.deepEqual(rows.map((r) => [r.name, r.on, r.kept]), [['dice', true, false], ['music', true, false], ['money', false, true]]);
  assert.deepEqual(offeredApps(installed, ['money']).map((a) => a.name), ['dice', 'music']);
});

test('apps: switching one off from "all" lists the others; an app no longer installed stays, to be removed', () => {
  const offered = offeredApps(installed, ['money']);
  assert.deepEqual(appsAfterToggle(null, offered, 'music'), ['dice']);
  assert.deepEqual(appsAfterToggle(['dice'], offered, 'music'), ['dice', 'music']);
  const rows = appRows(installed, [], ['dice', 'old-app']);
  assert.deepEqual(rows.filter((r) => r.on).map((r) => [r.name, r.gone]), [['dice', false], ['old-app', true]]);
  assert.deepEqual(appsAfterToggle(['dice', 'old-app'], offered, 'old-app'), ['dice']);
});

test('models: none is a valid state; one this Mac no longer has stays, to be removed', () => {
  assert.deepEqual(modelRows(['a', 'b'], []).map((r) => r.on), [false, false]);
  assert.deepEqual(modelRows(['a'], ['a', 'old']).map((r) => [r.id, r.on, r.gone]), [['a', true, false], ['old', true, true]]);
  assert.deepEqual(modelsAfterToggle(['a'], 'b'), ['a', 'b']);
  assert.deepEqual(modelsAfterToggle(['a', 'b'], 'a'), ['b']);
  assert.deepEqual(modelsAfterToggle(['a'], 'a'), []);
  assert.equal(WORDS.noModel, 'No model of this Mac — they use their own');
});

test('a limit: blank is none, a whole number is a limit, anything else is refused', () => {
  assert.deepEqual(limitFromText(''), { limit: null });
  assert.deepEqual(limitFromText('  '), { limit: null });
  assert.deepEqual(limitFromText('200000'), { limit: 200000 });
  assert.deepEqual(limitFromText('200,000'), { limit: 200000 });
  for (const text of ['abc', '-5', '1.5', '2k', '1e6']) assert.deepEqual(limitFromText(text), { bad: true });
  assert.equal(limitText(null), '');
  assert.equal(limitText(undefined), '');
  assert.equal(limitText(200000), '200000');
});

test('what was used today is shown with or without a limit', () => {
  assert.equal(usedLine(0, null), 'Used today: 0');
  assert.equal(usedLine(1200, 200000), 'Used today: 1,200 of 200,000');
});

test('a sign-in that moved or kept settings is told once, in one line; none says nothing', () => {
  assert.equal(arrivalLine(undefined), null);
  assert.equal(arrivalLine('moved'), WORDS.arrival.moved);
  assert.equal(arrivalLine('kept'), WORDS.arrival.kept);
  assert.notEqual(WORDS.arrival.moved, WORDS.arrival.kept);
});

test('a device under a person is named with its kind', () => {
  assert.equal(deviceLabel({ id: '1', name: "Friend's phone", kind: 'phone' }), "Friend's phone · Phone");
  assert.equal(deviceLabel({ id: '2', name: 'Studio', kind: 'machine' }), 'Studio · Computer');
  assert.equal(translateFrom(ZH, deviceLabel({ id: '1', name: "Friend's phone", kind: 'phone' })), "Friend's phone · 手机");
  assert.equal(translateFrom(ZH, deviceLabel({ id: '2', name: 'Studio', kind: 'machine' })), 'Studio · 电脑');
});

const role = (over: Partial<Role> = {}): Role => ({
  id: 'r1', name: 'Guest', level: 'chat', apps: ['lingjing'], models: [], daily_tokens: null,
  default_mode: 'ask', maximum_mode: 'ask', ...over,
});

const person = (id: string, role_id: string | null) => ({
  id, name: id, level: 'chat' as const, used_today: 0, settings: { models: [] }, devices: [], role_id,
});

test('roles an older engine does not know leave everyone on their own settings', () => {
  const old = { owner: { mine_only: [] }, people: [], apps: [], at_this_mac: true } as unknown as PeopleReply;
  assert.equal(rolesSupported(old), false);
  assert.deepEqual(replyRoles(old), []);
  const now = { ...old, roles: [role()] } as PeopleReply;
  assert.equal(rolesSupported(now), true);
  assert.equal(replyRoles(now).length, 1);
  // A person with no role_id field at all keeps their own settings.
  assert.equal(personRole(person('a', null), replyRoles(now)), null);
  assert.equal(personRole(person('a', 'r1'), replyRoles(now))?.id, 'r1');
  // An id the roles no longer hold fails closed and is said.
  assert.equal(personRole(person('a', 'gone'), replyRoles(now)), null);
  assert.equal(roleUnknown(person('a', 'gone'), replyRoles(now)), true);
  assert.equal(roleUnknown(person('a', 'r1'), replyRoles(now)), false);
});

test('the presets are editable data: guest is chat with lingjing and dj, and asks; family is chat, no apps, auto', () => {
  const guest = ROLE_PRESETS.find((p) => p.key === 'guest')!.role;
  assert.deepEqual([guest.level, guest.apps, guest.default_mode, guest.maximum_mode], ['chat', ['lingjing', 'dj'], 'ask', 'ask']);
  const family = ROLE_PRESETS.find((p) => p.key === 'family')!.role;
  assert.deepEqual([family.level, family.apps, family.default_mode, family.maximum_mode], ['chat', [], 'auto', 'auto']);
  // A preset is an empty id: saving it creates a role.
  assert.equal(guest.id, '');
  assert.equal(family.id, '');
  // Never authorize by name: two roles may be called anything, fields decide; a name is only required to be there.
  assert.equal(roleNameOk(role({ name: 'Guest', level: 'edit' })), true);
  assert.equal(roleNameOk(role({ name: '  ' })), false);
  assert.deepEqual(MODES, ['ask', 'auto']);
});

test('a role\'s default mode never sits above its maximum', () => {
  assert.equal(modeLabel('ask'), WORDS.modeAsk);
  assert.equal(modeLabel('auto'), WORDS.modeAuto);
  assert.equal(normalizedRole(role({ default_mode: 'auto', maximum_mode: 'ask' })).default_mode, 'ask');
  // Choosing a default respects the existing maximum; lowering the maximum brings the default down.
  const raised = withDefaultMode(role({ default_mode: 'ask', maximum_mode: 'ask' }), 'auto');
  assert.deepEqual([raised.default_mode, raised.maximum_mode], ['ask', 'ask']);
  const lowered = withMaximumMode(role({ default_mode: 'auto', maximum_mode: 'auto' }), 'ask');
  assert.deepEqual([lowered.default_mode, lowered.maximum_mode], ['ask', 'ask']);
  const kept = withDefaultMode(role({ default_mode: 'ask', maximum_mode: 'auto' }), 'auto');
  assert.deepEqual([kept.default_mode, kept.maximum_mode], ['auto', 'auto']);
});

test('a role in use cannot be deleted; a new one and an unused one can', () => {
  const people = [person('a', 'r1'), person('b', null)];
  assert.equal(roleHolders('r1', people).length, 1);
  assert.equal(canDeleteRole(role(), people), false);
  assert.equal(canDeleteRole(role({ id: 'r2' }), people), true);
  assert.equal(canDeleteRole(emptyRole(), people), false);
  // What a role holds is shown as a person's settings shape.
  assert.deepEqual(settingsOfRole(role()), { level: 'chat', apps: ['lingjing'], models: [], daily_tokens: null });
});

test('the checklist is exactly the engine\'s list: apps first, every other skill apart, none left out', () => {
  const sent = [
    { name: 'notes', app: false },
    { name: 'dice', app: true },
    { name: 'plain', app: false },
    { name: 'abacus', app: true },
  ];
  const rows = appRows(appChoices(sent), [], null);
  assert.deepEqual(new Set(rows.map((r) => r.name)), new Set(sent.map((s) => s.name)));
  const { apps, others } = splitApps(rows);
  assert.deepEqual(apps.map((r) => r.name), ['dice', 'abacus']);
  assert.deepEqual(others.map((r) => r.name), ['notes', 'plain']);
  // A list holding a plain skill can be ticked back: it is a row, on or off.
  const held = appRows(appChoices(sent), [], ['notes']);
  assert.deepEqual(held.filter((r) => r.on).map((r) => r.name), ['notes']);
  assert.deepEqual(appsAfterToggle(['notes'], offeredApps(appChoices(sent), []), 'dice'), ['notes', 'dice']);
});

test('signed-out phones are told apart by their device only when there are several', () => {
  const one = (id: string, name: string, device: string) => ({
    id, name, level: 'read' as const, used_today: 0, settings: { models: [] },
    devices: [{ id: `d-${device}`, name: device, kind: 'phone' }],
  });
  const lone = [one('device:a', 'Guest', "Ana's phone"), one('u-friend', 'Friend', 'Friend phone')];
  assert.equal(personTitle(lone[0], lone), 'Signed-out phone');
  assert.equal(translateFrom(ZH, personTitle(lone[0], lone)), '未登录的手机');
  const two = [...lone, one('device:b', 'Guest', "Ben's phone")];
  assert.equal(personTitle(two[0], two), "Signed-out phone · Ana's phone");
  assert.equal(personTitle(two[2], two), "Signed-out phone · Ben's phone");
  assert.equal(personTitle(two[1], two), 'Friend');
  assert.equal(translateFrom(ZH, personTitle(two[0], two)), "未登录的手机 · Ana's phone");
  assert.equal(translateFrom(ZH, WORDS.more), '更多');
});

test('apps carry the name the sidebar shows; an unlisted app is held in the lists but never drawn', () => {
  const sent = [
    { name: 'apple-shifu', app: true },
    { name: 'lingyu', app: true },
    { name: 'weather', app: false },
  ];
  const skills = [
    { name: 'apple-shifu', app: { title: 'Apple Shifu' } },
    { name: 'lingyu', app: { list: false } },
    { name: 'weather' },
  ];
  const choices = appChoices(sent, skills);
  assert.deepEqual(choices.map((c) => [c.name, c.label, c.listed]), [
    ['apple-shifu', 'Apple Shifu', true], ['lingyu', 'lingyu', false], ['weather', 'weather', true],
  ]);
  const rows = appRows(choices, [], null);
  const { apps, others } = splitApps(rows);
  assert.deepEqual(apps.map((r) => r.name), ['apple-shifu']);
  assert.deepEqual(others.map((r) => r.name), ['weather']);
  // Switching one off from "all" lists what is drawn; a list that already holds the unlisted app keeps it.
  assert.deepEqual(appsAfterToggle(null, offeredApps(choices, []), 'weather'), ['apple-shifu']);
  assert.deepEqual(appsAfterToggle(['lingyu', 'weather'], offeredApps(choices, []), 'weather'), ['lingyu']);
  // A list holding an unlisted app does not show it as "not installed".
  assert.deepEqual(appRows(choices, [], ['lingyu']).filter((r) => r.gone), []);
});


test('device caps narrow approval without widening the app list or file access', () => {
  const guest = ROLE_PRESETS[0].role;
  const device = { id: 'd', kind: 'phone', name: 'Phone' };
  const preview = rolePreview(guest, device, ['lingjing', 'private']);
  assert.deepEqual(preview.resources, { chat: true, fileRead: false, fileWrite: false, apps: ['lingjing'] });
  const family = ROLE_PRESETS[1].role;
  assert.deepEqual(family.apps, []);
  assert.equal(rolePreview(family, device, []).mode, 'auto');
  assert.equal(rolePreview(family, { ...device, approval_maximum: 'ask' }, []).mode, 'ask');
  assert.equal(canDeleteRole({ ...guest, id: 'guest' }, []), false);
});
