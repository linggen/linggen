// node --test ui/tests/*.test.mts
// The home page's 任务墙 card (components/TaskWallCard.tsx): it counts and lists
// the wall's tasks by the wall's own grouping, opens the wall at a lane or on a
// card, and the 模型 card it replaced stays gone.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { buildBoard, wallGlance } from '../src/components/memory/boardLanes.mts';
import type { TaskItem } from '../src/components/memory/memoryApi.mts';
import { translateFrom } from '../src/lib/i18nMatch.mts';

const task = (id: string, status: TaskItem['status'], more: Partial<TaskItem> = {}): TaskItem =>
  ({ id, status, title: `task ${id}`, touched: '2026-12-14', ...more });
const src = (path: string) => readFileSync(new URL(`../src/${path}`, import.meta.url), 'utf8');

const OPEN = [
  task('T1', 'todo'), task('A1', 'active'), task('W1', 'waiting'), task('T2', 'todo'),
  task('A2', 'active'), task('W2', 'waiting'), task('C1', 'close'),
];

test('the card\'s counts are the wall\'s lanes: one grouping, buildBoard', () => {
  const { lanes } = buildBoard(OPEN, [], [], '2026-12-14');
  const glance = wallGlance(OPEN, '2026-12-14');
  assert.deepEqual(glance.counts, { waiting: lanes.waiting.length, active: lanes.active.length, todo: lanes.todo.length });
  assert.deepEqual(glance.counts, { waiting: 2, active: 2, todo: 2 }, 'a closed task is in no count');
});

test('every open task, in a list that scrolls (Hanli 2026-12-14: 「任务墙也加上滚动条吧, 做成和skills等高」): waiting first, then active, then todo, each in the wall\'s own order', () => {
  assert.deepEqual(wallGlance(OPEN).rows.map((r) => [r.id, r.lane]), [['W1', 'waiting'], ['W2', 'waiting'], ['A1', 'active'], ['A2', 'active'], ['T1', 'todo'], ['T2', 'todo']]);
  assert.deepEqual(wallGlance([task('T1', 'todo'), task('A1', 'active')]).rows.map((r) => r.id), ['A1', 'T1']);
  assert.deepEqual(wallGlance([]), { counts: { waiting: 0, active: 0, todo: 0 }, rows: [] });
});

test('a row shows the store\'s title, the first line', () => {
  assert.equal(wallGlance([task('T1', 'todo', { title: 'Hive scale' })]).rows[0].title, 'Hive scale');
});

test('the card and its hook never group tasks themselves', () => {
  for (const file of ['components/TaskWallCard.tsx', 'hooks/useWallGlance.ts']) {
    assert.doesNotMatch(src(file), /buildBoard|\bLANES\b|\.status\b|\.filter\(/, file);
  }
  assert.match(src('hooks/useWallGlance.ts'), /wallGlance\(open\.tasks\)/);
  assert.match(src('hooks/useWallGlance.ts'), /memory\.tasks\(\)/);
});

test('the card is read again on return from Settings, and a forbidden device is not asked twice', () => {
  const hook = src('hooks/useWallGlance.ts');
  assert.match(hook, /useLocation\(\)\.pathname\.startsWith\('\/settings'\)/);
  assert.match(hook, /\[denied, inSettings\]/, 'the effect starts again when the path or the permission changes');
  assert.match(hook, /e\.forbidden\) setDenied\(true\)/);
  assert.match(src('components/TaskWallCard.tsx'), /if \(denied\) return null;/);
});

test('a count opens the wall at its lane, a row on its card, "All" at the wall', () => {
  const card = src('components/TaskWallCard.tsx');
  assert.match(card, /onOpen\(\{ lane \}\)/);
  assert.match(card, /onOpen\(\{ card: row\.id \}\)/);
  assert.match(card, /onClick=\{\(\) => onOpen\(\{\}\)\}/, '「全部」 names the wall: no target would open the memory list');
  assert.match(src('apps/MainApp.tsx'), /openSettings\('memory', wall\)/);
  assert.match(src('hooks/useOpenSettings.ts'), /\{ tab, wall \}/);
});

test('the home panel holds the wall and skills cards; the 模型 card and its default toggle are gone', () => {
  assert.equal(existsSync(new URL('../src/components/ModelsCard.tsx', import.meta.url)), false);
  const panel = src('components/InfoPanel.tsx');
  assert.match(panel, /<TaskWallCard /);
  assert.match(panel, /<SkillsCard /);
  assert.doesNotMatch(panel, /Models|onToggleDefault|defaultModels/);
  assert.doesNotMatch(src('stores/serverStore.ts'), /toggleDefaultModel|ollamaStatus/);
});

test('the card\'s words read in Chinese, none over twenty words', () => {
  const ZH: Record<string, string> = new Function(src('lib/strings-zh.ts').replace(/^export const ZH[^=]*=/m, 'return '))();
  for (const [en, zh] of [
    ['Task wall', '任务墙'], ['Waiting for you', '等你'], ['In progress', '在做'], ['To do', '待办'], ['All', '全部'],
    ['No open tasks.', '没有未完成的任务。'], ['Could not read the tasks.', '读不到任务。'], ['Make default', '设为默认'],
  ]) {
    assert.equal(translateFrom(ZH, en), zh);
    assert.ok(en.split(/\s+/).length <= 20);
  }
});

test('the wall card and the skills card share the right column equally; the list scrolls inside', () => {
  const read = (f: string) => readFileSync(new URL(`../src/${f}`, import.meta.url), 'utf8');
  assert.match(read('components/TaskWallCard.tsx'), /defaultOpen shareColumn\b/);
  assert.match(read('components/InfoPanel.tsx'), /defaultOpen shareColumn\n/);
  assert.match(read('components/CollapsibleCard.tsx'), /open \? 'flex-1 basis-0 min-h-48' : 'shrink-0'/);
  assert.match(read('components/TaskWallCard.tsx'), /min-h-0 flex-1 space-y-1\.5 overflow-y-auto/);
});

test('全部 opens the task wall, not the memory list (Hanli 2026-12-14: 「全部按钮没有跳转到任务墙页面」)', () => {
  const card = readFileSync(new URL('../src/components/TaskWallCard.tsx', import.meta.url), 'utf8');
  const tab = readFileSync(new URL('../src/components/memory/MemoryTab.tsx', import.meta.url), 'utf8');
  assert.match(tab, /useState<View>\(wall \? 'Task wall' : 'Memory'\)/, 'the tab opens the wall only when a target is given');
  assert.match(card, /data-testid="wall-all"[^>]*onClick=\{\(\) => onOpen\(\{\}\)\}/);
  assert.doesNotMatch(card, /onOpen\(\)/, 'no call without a target');
  // Hanli 2026-12-16: 「全部去掉」, 「和技能card一致」 — the way in is the header icon, as on the skills card; no footer link.
  assert.match(card, /headerAction=\{[\s\S]*data-testid="wall-all"/);
  assert.doesNotMatch(card, /<span>All<\/span> →/);
});
