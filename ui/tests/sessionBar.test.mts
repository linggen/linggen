// node --test ui/tests/*.test.mts
// What the chat's top bar shows (lib/sessionBar.mts): three things on one row,
// at a wide and at a narrow width — and who may call what the bar's controls call.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { APPROVAL_MODES, BAR, LOW_BELOW, NARROW_BELOW, barView, contextNote, picksMode, shortModelName, usageFigures, type BarFacts, type BarModel } from '../src/lib/sessionBar.mts';
import { translateFrom } from '../src/lib/i18nMatch.mts';

const ZH: Record<string, string> = new Function(
  readFileSync(new URL('../src/lib/strings-zh.ts', import.meta.url), 'utf8').replace(/^export const ZH[^=]*=/m, 'return '),
)();

const terra: BarModel = { id: 'terra', name: 'gpt-6.1-terra', provided_by: 'ChatGPT', effort: ['low', 'medium', 'high'], remembered_effort: 'medium' };
const flat: BarModel = { id: 'local', name: 'local-llama', effort: [] };
const WIDE = 1000;
const NARROW = 270;

const facts = (over: Partial<BarFacts> = {}): BarFacts => ({
  width: WIDE,
  session: { id: 'sess-1790000002-c0ac7ed2', cwd: '/Users/a/work/skills-wt', creator: 'external', skill: null, coding: true },
  appName: null, consumer: false, models: [terra, flat], pickedModel: null, engineDefault: 'terra', routing: ['terra', 'local'],
  mode: 'edit', roomPermission: 'read', allMode: null, picksMode: false, pickedApproval: null, defaultApproval: 'auto',
  windows: [], context: null, ...over,
});

test('wide: where, a permission pill and a model pill, the level right after the model', () => {
  const v = barView(facts());
  assert.equal(v.narrow, false);
  assert.equal(v.where.name, 'skills-wt');
  assert.equal(v.where.path, '/Users/a/work/skills-wt');
  assert.deepEqual(v.where.tags, [{ kind: 'origin', text: BAR.originExternal }, { kind: 'coding', text: BAR.coding }]);
  assert.deepEqual(v.permission, { kind: 'line', who: BAR.sentTask, reach: 'Edits only in skills-wt' });
  assert.equal(v.model?.name, 'gpt-6.1-terra');
  assert.deepEqual(v.model?.thinking, { level: 'medium', word: 'Medium effort', prefixed: true });
  assert.equal(v.model?.context, null, 'no turn yet: no context figure');
});

test('narrow: the same three things, names shortened, tags and who left to the panels', () => {
  const v = barView(facts({ width: NARROW }));
  assert.equal(v.narrow, true);
  assert.deepEqual(v.where.tags, []);
  assert.deepEqual(v.permission, { kind: 'line', who: null, reach: 'Edits only in skills-wt' });
  assert.equal(v.model?.name, 'terra');
  assert.equal(v.model?.fullName, 'gpt-6.1-terra');
  assert.equal(v.model?.thinking?.level, 'medium');
  assert.ok(NARROW < NARROW_BELOW && WIDE >= NARROW_BELOW);
});

test('a width not measured yet is the wide form', () => {
  assert.equal(barView(facts({ width: 0 })).narrow, false);
});

const OWNERS = { id: 's', cwd: '/Users/a/notes', creator: 'user', takes_approval: true };

test('the owner\'s own chat: only Ask / Auto / Full Access, starting from the engine\'s default', () => {
  assert.deepEqual(APPROVAL_MODES.map((m) => m.value), ['ask', 'auto', 'full']);
  const owner = (over: Partial<BarFacts>) => barView(facts({ session: OWNERS, picksMode: true, ...over })).permission;
  assert.deepEqual(owner({}), { kind: 'modes', mode: 'auto', heldByCard: false }, 'a fresh page: the default');
  assert.deepEqual(owner({ defaultApproval: 'ask' }), { kind: 'modes', mode: 'ask', heldByCard: false });
  assert.deepEqual(owner({ defaultApproval: null }), { kind: 'modes', mode: 'ask', heldByCard: false }, 'not told yet: the least');
  assert.deepEqual(owner({ pickedApproval: 'full' }), { kind: 'modes', mode: 'full', heldByCard: false }, 'a pick wins');
  assert.deepEqual(owner({ pickedApproval: 'ask', allMode: 'admin' }), { kind: 'modes', mode: 'full', heldByCard: true },
    'a card\'s Full Access holds whatever is picked');
  assert.deepEqual(owner({ consumer: true }).kind, 'line', 'a room consumer never picks');
});

test('a session that takes no mode: one read-only line of what its grants allow', () => {
  const line = (over: Partial<BarFacts>) => barView(facts(over)).permission;
  assert.deepEqual(line({ allMode: 'admin' }), { kind: 'line', who: BAR.sentTask, reach: BAR.allFolders });
  assert.deepEqual(line({ mode: 'read' }), { kind: 'line', who: BAR.sentTask, reach: 'Reads only in skills-wt' });
  assert.deepEqual(line({ mode: 'chat', allMode: 'read' }), { kind: 'line', who: BAR.sentTask, reach: BAR.readsEverywhere });
  assert.deepEqual(line({ session: { id: 's', cwd: '/m/n', creator: 'mission' }, mode: 'admin' }),
    { kind: 'line', who: BAR.originMission, reach: 'Runs programs in n' });
  assert.deepEqual(line({ session: { id: 's', cwd: '/m/n', creator: 'skill' }, mode: 'chat' }), { kind: 'line', who: null, reach: BAR.chatOnly });
  assert.equal(translateFrom(ZH, 'Edits only in skills-wt'), '只在 skills-wt 里能改');
});

test('only the owner\'s own chat, at its home place, on a page at this Mac, picks a mode', () => {
  assert.equal(picksMode(OWNERS, false, 'localhost'), true);
  assert.equal(picksMode(OWNERS, true, 'localhost'), false, 'an app\'s or a mission\'s panel');
  assert.equal(picksMode(OWNERS, false, 'mac.local'), false, 'a page from elsewhere');
  assert.equal(picksMode({ takes_approval: false }, false, 'localhost'), false, 'a sent task, a mission, an app chat');
  assert.equal(picksMode(null, false, 'localhost'), false);
});

test('an app panel names the app, not the folder; the folder stays in the panel', () => {
  const v = barView(facts({ width: NARROW, appName: 'Lingyu' }));
  assert.equal(v.where.name, 'Lingyu');
  assert.equal(v.where.path, '/Users/a/work/skills-wt');
});

test('a coding session carries the tag (its folder is a project, engine session_spec::codes); the bar has no switch for it', () => {
  assert.deepEqual(barView(facts()).where.tags.at(-1), { kind: 'coding', text: BAR.coding });
  const v = barView(facts({ session: { id: 's', cwd: '/x/y', coding: false } }));
  assert.deepEqual(v.where.tags, []);
  const bar = readFileSync(new URL('../src/components/chat/SessionBar.tsx', import.meta.url), 'utf8');
  assert.doesNotMatch(bar, /setSessionCoding|setSessionAllFolders|BAR\.coding\b.*Switch/);
});

test('a model that offers no levels has no thinking part and no slider', () => {
  const v = barView(facts({ pickedModel: 'local' }));
  assert.equal(v.model?.name, 'local-llama');
  assert.equal(v.model?.thinking, null);
  assert.deepEqual(v.model?.levels, []);
});

test('the level in force is the conversation\'s own, else the model\'s remembered one', () => {
  const own = barView(facts({ session: { id: 's', cwd: '/x/y', effort: 'high' } }));
  assert.equal(own.model?.thinking?.level, 'high');
  assert.deepEqual(own.model?.levels, ['low', 'medium', 'high']);
  const kept = barView(facts({ session: { id: 's', cwd: '/x/y', effort: 'ultra' } }));
  assert.equal(kept.model?.thinking?.level, 'medium', 'a kept level this model does not offer is not in force');
});

test('"off" is said as its word alone', () => {
  const off: BarModel = { id: 'o', name: 'o-model', effort: ['off', 'low'], remembered_effort: 'off' };
  const t = barView(facts({ models: [off], engineDefault: 'o' })).model?.thinking;
  assert.deepEqual([t?.level, t?.prefixed], ['off', false]);
});

test('the allowance is written as "5h 6%" figures (share left): every window when wide, only the low ones when narrow', () => {
  const windows = [{ seconds: 18000, usedPercent: 94 }, { seconds: 604800, usedPercent: 7 }];
  assert.deepEqual(barView(facts({ windows })).model?.usage, [{ text: '5h 6%', low: true }, { text: '7d 93%', low: false }]);
  assert.deepEqual(barView(facts({ windows, width: NARROW })).model?.usage, [{ text: '5h 6%', low: true }], 'narrow: no room for a window that is fine');
  assert.deepEqual(barView(facts({ windows: [{ seconds: 604800, usedPercent: 7 }], width: NARROW })).model?.usage, []);
  assert.deepEqual(usageFigures([{ seconds: 18000, usedPercent: 100 - LOW_BELOW }], false), [{ text: '5h 15%', low: false }], 'exactly 15% left is not low');
  assert.deepEqual(usageFigures([{ seconds: 18000, usedPercent: 100 - LOW_BELOW + 1 }], false), [{ text: '5h 14%', low: true }]);
  assert.deepEqual(usageFigures([{ seconds: 43200, usedPercent: 97.4 }], false), [{ text: '12h 3%', low: true }], 'another span is named in hours; a whole number');
  assert.deepEqual(usageFigures([], false), [], 'a model with no allowance shows none');
});

test('a context nearly full is called out; no limit known says nothing', () => {
  assert.deepEqual(contextNote({ tokens: 93_000, limit: 100_000 }, false, true), { text: 'Context 7% left', low: true });
  assert.deepEqual(contextNote({ tokens: 93_000, limit: 100_000 }, true, true), { text: '7% left', low: true });
  assert.equal(contextNote({ tokens: 93_000, limit: 0 }, false, false), null);
  assert.equal(contextNote({ tokens: 20_000, limit: 100_000 }, false, true), null, 'ChatGPT: windows shown, context only when low');
});

test('every note is put into Chinese by the page\'s own table', () => {
  for (const text of ['Context 7% left', '6% left']) {
    assert.ok(translateFrom(ZH, text), text);
  }
});

test('an old Claude session has no permission and no model control, only where', () => {
  const v = barView(facts({ session: { id: 's', runtime: 'claude_agent_sdk' }, models: [terra] }));
  assert.equal(v.permission, null);
  assert.equal(v.model, null);
  assert.equal(v.where.name, BAR.claudeSession);
});

test('a mission session: its tag, amber', () => {
  const v = barView(facts({ session: { id: 's', cwd: '/m/n', creator: 'mission' } }));
  assert.deepEqual(v.where.tags, [{ kind: 'mission', text: BAR.originMission }]);
});

test('a session of the person themself has no origin tag', () => {
  const v = barView(facts({ session: { id: 's', cwd: '/m/n', creator: 'user' } }));
  assert.deepEqual(v.where.tags, []);
  assert.equal(v.where.origin, BAR.you);
});

test('a session with several members: the model in use is the picked member\'s', () => {
  const v = barView(facts({ pickedModel: 'local' }));
  assert.equal(v.model?.name, 'local-llama');
  assert.deepEqual(v.model?.choices.map((c) => [c.value, c.picked]), [['', false], ['terra', false], ['local', true]]);
});

test('no model chosen: the engine\'s default is named; while unknown the pill names none', () => {
  const v = barView(facts());
  assert.equal(v.model?.name, 'gpt-6.1-terra');
  assert.deepEqual(v.model?.choices[0], { value: '', name: 'gpt-6.1-terra', source: null, isDefault: false, canMakeDefault: false, needsSignIn: false, peakTag: null, picked: true });
  assert.equal(v.model?.choices[1].isDefault, true);
  const unknown = barView(facts({ engineDefault: null }));
  assert.equal(unknown.model?.name, '');
  assert.equal(unknown.model?.thinking, null);
});

test('"Make default" is offered on every model but the routing default, and never to a room consumer', () => {
  const offered = (over: Partial<BarFacts>) => barView(facts(over)).model?.choices.map((c) => [c.value, c.canMakeDefault]);
  assert.deepEqual(offered({}), [['', false], ['terra', false], ['local', true]]);
  assert.deepEqual(offered({ routing: ['local', 'terra'] }), [['', false], ['terra', true], ['local', false]]);
  assert.deepEqual(offered({ consumer: true, engineDefault: null }), [['', false], ['terra', false], ['local', false]]);
});

test('the mark and "Make default" follow the stored default; the pill follows the engine\'s answer', () => {
  // A session pinned to another model by its skill: the engine runs 'terra', Settings shows 'local'.
  const v = barView(facts({ engineDefault: 'terra', routing: ['local', 'terra'] }));
  assert.equal(v.model?.name, 'gpt-6.1-terra');
  assert.deepEqual(v.model?.choices.map((c) => [c.value, c.isDefault, c.canMakeDefault]), [['', false, false], ['terra', false, true], ['local', true, false]]);
  assert.deepEqual(barView(facts({ consumer: true, engineDefault: null })).model?.choices.map((c) => c.isDefault), [false, false, false]);
});

test('a model that needs a sign-in says so', () => {
  const v = barView(facts({ models: [{ ...terra, auth_ok: false }] }));
  assert.equal(v.model?.choices[1].needsSignIn, true);
});

test('a room consumer: no path, a read-only mode, the first shared model is the default', () => {
  const v = barView(facts({ consumer: true, mode: null, roomPermission: 'read', engineDefault: null, models: [flat, terra] }));
  assert.equal(v.where.path, null);
  assert.equal(v.where.name, BAR.session);
  assert.deepEqual(v.permission, { kind: 'line', who: null, reach: BAR.canRead });
  assert.equal(v.model?.name, 'local-llama');
});

test('the fallback switch reads the session: on unless it says false', () => {
  assert.equal(barView(facts()).model?.fallbackOn, true);
  assert.equal(barView(facts({ session: { id: 's', cwd: '/a/b', model_fallback: false } })).model?.fallbackOn, false);
});

test('short names keep a tail with letters in it, never a bare version number', () => {
  assert.equal(shortModelName('gpt-6.1-terra'), 'terra');
  assert.equal(shortModelName('deepseek-flash'), 'flash');
  assert.equal(shortModelName('claude-sonnet-4-5'), 'sonnet-4-5');
  assert.equal(shortModelName('gpt-6.2-sol'), 'gpt-6.2-sol');
  assert.equal(shortModelName('terra'), 'terra');
  assert.equal(shortModelName('Llama 3.1 70B Instruct'), 'Llama 3.1 70B Instruct');
  assert.equal(shortModelName(''), '');
});

test('every word of the bar has its Chinese, none over twenty words, slots match', () => {
  const slots = (s: string) => [...s.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();
  for (const word of Object.values(BAR)) {
    assert.ok(ZH[word] !== undefined, `no 简体中文 for: ${word}`);
    assert.ok(word.split(/\s+/).length <= 20, word);
    assert.deepEqual(slots(ZH[word]), slots(word), word);
  }
});

test('Thinking is 思考', () => {
  assert.equal(ZH[BAR.thinking], '思考');
});

test('each control has one caller of its API call, and the bar draws no select or inline toggle', () => {
  const src = (path: string) => readFileSync(new URL(`../src/${path}`, import.meta.url), 'utf8');
  const callers = (call: string): string[] => {
    const found: string[] = [];
    const walk = (dir: string) => {
      for (const entry of readdirSync(new URL(`../src/${dir}`, import.meta.url), { withFileTypes: true })) {
        const at = `${dir}${entry.name}`;
        if (entry.isDirectory()) walk(`${at}/`);
        else if (/\.(tsx?|mts)$/.test(entry.name) && src(at).includes(call)) found.push(at);
      }
    };
    walk('');
    return found;
  };
  for (const call of ['sessionApi.setModelFallback(', 'sessionApi.removePermission(']) {
    assert.deepEqual(callers(call), ['components/chat/sessionBarActions.ts'], call);
  }
  assert.deepEqual(callers('sessionApi.setEffort('), ['components/chat/sessionBarActions.ts', 'hooks/useChatActions.ts']);
  assert.deepEqual(callers('.setDefaultModel('), ['components/chat/sessionBarActions.ts']);
  const bar = src('components/chat/SessionBar.tsx');
  assert.doesNotMatch(bar, /<select|<option/);
  assert.doesNotMatch(src('components/chat/ChatPanel.tsx'), /overflow-x-auto/);
});

test('a session on a model this machine no longer has is shown on the default, by name', () => {
  const v = barView(facts({ pickedModel: 'removed-model' }));
  assert.equal(v.model?.fullName, barView(facts({ pickedModel: null })).model?.fullName);
  assert.notEqual(v.model?.name, '');
  assert.equal(v.model?.choices.find((c) => c.value === '')?.picked, true);
  assert.equal(v.model?.choices.some((c) => c.value !== '' && c.picked), false);
});

test('the panel lists the allowance only when the pill left a window out', () => {
  const windows = [{ seconds: 18000, usedPercent: 10 }, { seconds: 604800, usedPercent: 31 }];
  assert.equal(barView(facts({ windows })).model?.usageInPanel, false, 'wide: the pill shows both');
  assert.equal(barView(facts({ windows, width: NARROW })).model?.usageInPanel, true, 'narrow: neither is low, the pill shows none');
  assert.equal(barView(facts({ windows: [] })).model?.usageInPanel, false, 'no windows, nothing to list');
});

test('each model row carries the default star, filled on the default, the same for mouse and finger (Hanli 2026-12-14)', () => {
  const bar = readFileSync(new URL('../src/components/chat/SessionBar.tsx', import.meta.url), 'utf8');
  assert.match(bar, /\(choice\.isDefault \|\| choice\.canMakeDefault\) && \(/);
  assert.match(bar, /<Star size=\{13\} className=\{choice\.isDefault \? 'fill-amber-400/);
  assert.doesNotMatch(bar, /group-hover:opacity-100/, 'no hover-only control: a finger has no hover');
});

test('peak tag appears in dropdown and on wide chip only inside peak window, and translates to Chinese', () => {
  const ds: BarModel = { id: 'ds', name: 'DeepSeek V4.1 Flash', effort: [], peak: { hours_utc: [[0, 14]], ratio: 2 } };
  const inPeak = new Date('2026-12-17T08:00:00Z');
  const offPeak = new Date('2026-12-17T16:00:00Z');

  const widePeak = barView(facts({ models: [ds, flat], engineDefault: 'ds', routing: ['ds', 'local'], now: inPeak }));
  assert.equal(widePeak.model?.peakTag, 'Peak ×2');
  assert.equal(widePeak.model?.choices[0].peakTag, 'Peak ×2');
  assert.equal(widePeak.model?.choices[1].peakTag, 'Peak ×2');
  assert.equal(widePeak.model?.choices[2].peakTag, null);
  assert.equal(translateFrom(ZH, 'Peak ×2'), '高峰 ×2');

  const narrowPeak = barView(facts({ width: NARROW, models: [ds, flat], engineDefault: 'ds', routing: ['ds', 'local'], now: inPeak }));
  assert.equal(narrowPeak.model?.peakTag, null, 'narrow chip omits peak tag to avoid crowding');
  assert.equal(narrowPeak.model?.choices[1].peakTag, 'Peak ×2', 'dropdown still marks peak');

  const wideOff = barView(facts({ models: [ds, flat], engineDefault: 'ds', routing: ['ds', 'local'], now: offPeak }));
  assert.equal(wideOff.model?.peakTag, null);
  assert.equal(wideOff.model?.choices[0].peakTag, null);
  assert.equal(wideOff.model?.choices[1].peakTag, null);
});

test('the fallback row links to Settings → Models for the owner only', () => {
  assert.equal(barView(facts()).model?.canSetFallbacks, true);
  assert.equal(barView(facts({ consumer: true, engineDefault: null })).model?.canSetFallbacks, false);
});

test('a model with no allowance windows always shows its context left in the pill (wide)', () => {
  assert.deepEqual(contextNote({ tokens: 20_000, limit: 100_000 }, false, false), { text: 'Context 80% left', low: false });
  assert.equal(contextNote({ tokens: 20_000, limit: 100_000 }, true, false), null, 'narrow: only when low');
  assert.equal(contextNote({ tokens: 0, limit: 100_000 }, false, false), null, 'no turn yet');
});
