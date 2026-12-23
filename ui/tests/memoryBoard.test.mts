// node --test ui/tests/*.test.mts
// The task wall (Settings → Memory → Task wall): which card goes in which
// lane, what a card carries, and that the old Review tab stays gone.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { datedLine, textAndLog } from '../src/components/memory/memoryFormat.mts';
import { buildBoard, checkCard, dayBefore, detailLane, looksLikeId, matchesSearch, foldedLine, holderAge, holderOf, inScope, LANES, linkGroups, movesFrom, needsReason, reasonLine, scopeNames, taskCard, wallGlance } from '../src/components/memory/boardLanes.mts';
import { memory, updateBody, type MemoryRow, type TaskItem } from '../src/components/memory/memoryApi.mts';
import { translateFrom } from '../src/lib/i18nMatch.mts';

const W = '/Users/alex/work';
const task = (id: string, status: TaskItem['status'], more: Partial<TaskItem> = {}): TaskItem =>
  ({ id, status, title: `task ${id}`, touched: '2026-12-12', ...more });
const doubt = (id: string, content: string, more: Partial<MemoryRow> = {}): MemoryRow =>
  ({ id, content, type: 'fact', tier: 'semantic', from: 'agent', status: 'todo', ...more });

test('the five lanes: 等你 first (Hanli 2026-12-13), then the prototype order', () => {
  assert.deepEqual(LANES, ['waiting', 'todo', 'active', 'check', 'close']);
});

test('a waiting task sits in 等你, is never marked untouched, and goes back to Ling with his answer', () => {
  const b = buildBoard([task('W1', 'waiting', { untouched_days: 5, waiting_for: 'Try the router', next: 'Ready' }), task('T1', 'todo')], [], [], '2026-12-13');
  assert.deepEqual(b.lanes.waiting.map((c) => c.id), ['W1']);
  assert.equal(b.lanes.waiting[0].untouched, undefined);
  assert.equal(b.lanes.waiting[0].waitingFor, 'Try the router');
  const board = readFileSync(new URL('../src/components/memory/MemoryBoard.tsx', import.meta.url), 'utf8');
  assert.ok(board.indexOf('data-testid="board-waiting-for"') < board.indexOf('{card.next && !done'));
  assert.match(board, /data-testid="board-waiting-for"[^\n]*text-amber-700/);
  assert.deepEqual(movesFrom('waiting'), ['todo', 'active', 'close']);
  assert.equal(needsReason('todo'), true);
  assert.equal(needsReason('waiting'), true);
});

test('open tasks go to their lane, rows to check to theirs, done only from the last seven days', () => {
  const b = buildBoard(
    [task('T1', 'todo'), task('A1', 'active'), task('T2', 'todo')],
    [task('C1', 'close', { touched: '2026-12-12' }), task('C2', 'close', { touched: '2026-12-06' }), task('C3', 'close', { touched: '2026-12-05' })],
    [doubt('K1', 'Alex keeps three hives\n[2026-12-10] he said four on 12-09')],
    '2026-12-12',
  );
  const ids = (lane: keyof typeof b.lanes) => b.lanes[lane].map((c) => c.id);
  assert.deepEqual(ids('todo'), ['T1', 'T2']);
  assert.deepEqual(ids('active'), ['A1']);
  assert.deepEqual(ids('check'), ['K1']);
  assert.deepEqual(ids('close'), ['C1', 'C2'], 'C3 is eight days old');
  assert.equal(dayBefore('2026-03-01', 1), '2026-02-28');
});

test('a todo the store says cannot start yet carries its 开始 value; a ready one carries none', () => {
  assert.equal(taskCard(task('T1', 'todo', { starts: '2999-01-01', ready: false })).notYet, '2999-01-01');
  assert.equal(taskCard(task('T2', 'todo', { starts: '2000-01-01', ready: true })).notYet, undefined);
  assert.equal(taskCard(task('T3', 'todo')).notYet, undefined);
  assert.equal(taskCard(task('T4', 'active', { starts: '等 vljrYDeHfM', ready: false })).notYet, undefined);
});

test('a card is marked untouched only when the store says so, and never once done', () => {
  assert.equal(taskCard(task('T1', 'todo', { untouched_days: 3 })).untouched, 3);
  assert.equal(taskCard(task('T2', 'active')).untouched, undefined);
  assert.equal(taskCard(task('C1', 'close', { untouched_days: 9 })).untouched, undefined);
});

test('a task card carries the store\'s title, next step, reason, scope and link chips', () => {
  const c = taskCard(task('T1', 'active', {
    title: 'Hive scale', next: 'wire the second sensor', last: '[2026-12-11] first sensor reads', scope: `${W}/hives`, links: [{ id: 'Ab3dEf9hJk' }],
  }));
  assert.deepEqual(
    [c.lane, c.title, c.next, c.why, c.scope, c.links],
    ['active', 'Hive scale', 'wire the second sensor', '12-11 · first sensor reads', `${W}/hives`, [{ id: 'Ab3dEf9hJk' }]],
  );
  assert.deepEqual(taskCard(task('T2', 'todo')).links, []);
  assert.equal(reasonLine('[2026-12-16 13:25] asked Hanli'), '12-16 13:25 · asked Hanli');
  assert.equal(reasonLine('no date here'), 'no date here');
  assert.equal(reasonLine('  '), undefined);
});

test('a row to check: its first line, its doubt, the rows the doubt names, whose words', () => {
  const c = checkCard(doubt('K1Abc2Defg', 'Alex drinks tea\nevery morning\n[2026-12-01] opened\n[2026-12-10] Xy7pQr2sTu says coffee now', {
    from: 'user', links: ['Mn4bVc8xZq'], scope: `${W}/home`,
  }));
  assert.equal(c.lane, 'check');
  assert.equal(c.title, 'Alex drinks tea');
  assert.equal(c.why, '12-10 · Xy7pQr2sTu says coffee now');
  assert.deepEqual(c.about, ['Mn4bVc8xZq', 'Xy7pQr2sTu']);
  assert.deepEqual(c.links, [], 'its list carries no statuses: nothing is folded as a rule');
  assert.equal(c.theirs, true);
  assert.equal(checkCard(doubt('K2', 'x')).theirs, false);
});

test('a card shows a linked task as one status chip and folds a linked rule into one line', () => {
  const c = taskCard(task('P1', 'todo', { links: [{ id: 'Rule000001' }, { id: 'Kid0000001', status: 'active', title: 'Weigh the hive' }] }));
  const { tasks, folded } = linkGroups(c.links);
  assert.deepEqual(tasks, [{ id: 'Kid0000001', status: 'active', title: 'Weigh the hive' }]);
  assert.deepEqual(folded, [{ id: 'Rule000001' }]);
  assert.equal(foldedLine(folded.length), '1 more rule or decision');
  assert.equal(foldedLine(3), '3 more rules and decisions');
  // The card draws its links only through that split: one dot per linked
  // task, one fold line for the rest, and the folded ids only once opened.
  const board = readFileSync(new URL('../src/components/memory/MemoryBoard.tsx', import.meta.url), 'utf8');
  assert.match(board, /const links = linkGroups\(card\.links\)/);
  assert.doesNotMatch(board, /card\.links\.map/);
  assert.equal(board.match(/data-testid="board-link-task"/g)?.length, 1);
  assert.equal(board.match(/data-testid="board-link-fold"/g)?.length, 1);
  assert.match(board, /\(rules \? links\.folded\.map/);
});

test('the folder filter keeps one directory and those under it, in every lane', () => {
  const b = buildBoard([task('T1', 'todo', { scope: `${W}/hives` }), task('T2', 'todo', { scope: `${W}/hives-old` })], [],
    [doubt('K1', 'a\n[2026-12-10] b', { scope: `${W}/hives/scale` })], '2026-12-12', `${W}/hives`);
  assert.deepEqual(b.lanes.todo.map((c) => c.id), ['T1']);
  assert.deepEqual(b.lanes.check.map((c) => c.id), ['K1']);
  assert.deepEqual(b.scopes, [`${W}/hives`, `${W}/hives-old`, `${W}/hives/scale`]);
  assert.equal(inScope(undefined, `${W}/hives`), false);
  assert.equal(inScope(undefined, null), true);
});

test('folder names are as short as tells them apart', () => {
  assert.deepEqual(scopeNames([`${W}/garden`, `${W}/skills/hives`]), { [`${W}/garden`]: 'garden', [`${W}/skills/hives`]: 'skills/hives' });
  assert.deepEqual(scopeNames([`${W}/garden`]), { [`${W}/garden`]: 'garden' });
  assert.deepEqual(scopeNames([]), {});
});

test('a move is a status; back to to-do must give a reason', () => {
  assert.deepEqual(movesFrom('todo'), ['active', 'close']);
  assert.deepEqual(movesFrom('active'), ['todo', 'close']);
  assert.deepEqual(movesFrom('close'), ['todo']);
  assert.deepEqual(movesFrom('check'), []);
  assert.equal(needsReason('todo'), true);
  assert.equal(needsReason('close'), false);
});

test('the wall reads the store\'s task lists, and a move sends the status with its reason line', async () => {
  const sent: { path: string; body: unknown }[] = [];
  (globalThis as { fetch?: unknown }).fetch = async (path: string, init: { body: string }) => {
    sent.push({ path, body: JSON.parse(init.body) });
    return { ok: true, status: 200, json: async () => ({ ok: true, data: { total: 0, tasks: [], id: 'T1' } }) };
  };
  await memory.tasks();
  await memory.tasks('close');
  await memory.update('T1', { status: 'todo', log_line: 'the vet moved the visit' });
  assert.deepEqual(sent, [
    { path: '/api/memory/tasks', body: { count: 1000 } },
    { path: '/api/memory/tasks', body: { task_status: 'close', count: 1000 } },
    { path: '/api/memory/update', body: { id: 'T1', user_directed: true, status: 'todo', log_line: 'the vet moved the visit' } },
  ]);
});

test('a long card folds: title 3 lines, next and reason 2; the card opens the dialog, never a panel below the wall (Hanli 2026-12-13, 12-14, 12-16)', () => {
  const board = readFileSync(new URL('../src/components/memory/MemoryBoard.tsx', import.meta.url), 'utf8');
  assert.equal(board.match(/\$\{clamp\([23]\)\}/g)?.length, 5); // title, waiting, not yet, next, reason
  assert.match(board, /lines === 3 \? 'line-clamp-3' : 'line-clamp-2'/);
  assert.doesNotMatch(board, /board-card-fold|>Show all</, 'the card itself opens the dialog; no 展开 button (Hanli 2026-12-16)');
  // The row in full is a dialog (ModalShell), and its text is shown once: no raw <pre> copy beside it.
  assert.match(board, /<ModalShell wide title=/);
  assert.doesNotMatch(board, /<pre /);
  assert.doesNotMatch(board, /scrollIntoView\?\.\(\{ block: 'nearest'/);
});

test('a card\'s id copies on one click, on the card and in its dialog (Hanli 2026-12-14)', () => {
  const board = readFileSync(new URL('../src/components/memory/MemoryBoard.tsx', import.meta.url), 'utf8');
  assert.equal(board.match(/<CopyId id=/g)?.length, 2);
  assert.match(board, /navigator\.clipboard\?\.writeText\(id\)/);
  assert.doesNotMatch(board, /font-mono px-1 rounded bg-stone-100[^"]*">\{card\.id\}/);
});

test('the board\'s words read in Chinese', () => {
  const ZH: Record<string, string> = new Function(
    readFileSync(new URL('../src/lib/strings-zh.ts', import.meta.url), 'utf8').replace(/^export const ZH[^=]*=/m, 'return '),
  )();
  for (const [en, zh] of [['Task wall', '任务墙'], ['To check · long-term', '待审 · 长期记忆'], ['3 days untouched', '3 天没动'], ['Let Ling handle it', '让 Ling 处理'], ['4 more rules and decisions', '另有 4 条规矩和决定'], ['1 more rule or decision', '另有 1 条规矩和决定'], ['Show all', '展开'], ['Waiting for you', '等你'], ['Hand back to Ling', '交回 Ling'], ['Maybe nobody is on it', '可能没人在做'], ['12m ago', '12 分钟前'], ['3h ago', '3 小时前'], ['2d ago', '2 天前'], ['Mark done', '标记完成'], ['Task', '任务'], ['Close', '关闭']]) {
    assert.equal(translateFrom(ZH, en), zh);
  }
});

test('the old Review tab stays gone: the wall is its only home', () => {
  const dir = new URL('../src/components/memory/', import.meta.url);
  assert.equal(existsSync(new URL('MemoryReview.tsx', dir)), false);
  const tab = readFileSync(new URL('MemoryTab.tsx', dir), 'utf8');
  assert.doesNotMatch(tab, /'Review'/);
  assert.match(tab, /<MemoryBoard /);
});

// ── who holds an active task, and since when (NZkHndklMd) ───────────────────

const NOW = Date.parse('2026-12-16T12:00:00Z');
const wroteAt = (minutesAgo: number, host: string | null = 'claude-code', session = 'a1b2c3d4-0000-4e5f'): TaskItem['writer'] =>
  ({ host, session, age: '', at: new Date(NOW - minutesAgo * 60_000).toISOString() });

test('an active card names the program, the first 8 characters of the session, and how long ago', () => {
  const card = taskCard(task('A1', 'active', { writer: wroteAt(12) }));
  assert.deepEqual(card.holder && { program: card.holder.program, session: card.holder.session }, { program: 'Claude Code', session: 'a1b2c3d4' });
  assert.deepEqual(holderAge(card.holder!, NOW), { age: '12m ago', idle: false });
  assert.equal(holderOf(task('A2', 'active', { writer: wroteAt(5, 'codex') }))?.program, 'Codex');
  assert.equal(holderOf(task('A3', 'active', { writer: wroteAt(5, 'linggen') }))?.program, 'Linggen');
  assert.equal(holderOf(task('A4', 'active', { writer: wroteAt(5, null) }))?.program, '', 'an old row has no host: the session alone');
});

test('over a day since its last write: 「可能没人在做」; a day or less is not', () => {
  assert.equal(holderAge(holderOf(task('A', 'active', { writer: wroteAt(24 * 60) }))!, NOW).idle, false);
  assert.deepEqual(holderAge(holderOf(task('A', 'active', { writer: wroteAt(24 * 60 + 1) }))!, NOW), { age: '1d ago', idle: true });
  assert.deepEqual(holderAge(holderOf(task('A', 'active', { writer: wroteAt(3 * 24 * 60) }))!, NOW), { age: '3d ago', idle: true });
});

test('only an active task carries a holder; one the store names no writer for carries none', () => {
  assert.equal(taskCard(task('T1', 'todo', { writer: wroteAt(5) })).holder, undefined);
  assert.equal(taskCard(task('A1', 'active')).holder, undefined);
  assert.equal(holderOf(task('A1', 'active', { writer: { host: 'codex', session: 'x', age: '', at: 'not a time' } })), undefined);
});

test('the home card\'s rows carry the holder from the wall\'s own card', () => {
  const rows = wallGlance([task('A1', 'active', { writer: wroteAt(5) }), task('T1', 'todo')]).rows;
  assert.equal(rows.find((r) => r.id === 'A1')?.holder?.session, 'a1b2c3d4');
  assert.equal(rows.find((r) => r.id === 'T1')?.holder, undefined);
});

test('setting it back to todo is the page\'s own write: no session, so the store never refuses it', () => {
  const body = updateBody('A1', { status: 'todo', log_line: 'its session died' });
  assert.equal('writer_session' in body || 'writer_host' in body || 'source_session' in body, false);
  assert.deepEqual(movesFrom('active'), ['todo', 'close']);
  assert.equal(needsReason('todo'), true);
});

test('the wall\'s card and the home card draw one HolderLine', () => {
  const read = (p: string) => readFileSync(new URL(`../src/${p}`, import.meta.url), 'utf8');
  assert.match(read('components/memory/MemoryBoard.tsx'), /<HolderLine holder=\{card\.holder\}/);
  assert.match(read('components/TaskWallCard.tsx'), /<HolderLine holder=\{row\.holder\}/);
});

// Hanli 2026-12-16: 「任务墙加一个搜索功能, 根据内容或者id搜」.
test('the search keeps the cards whose id or words hold it, case ignored', () => {
  const open = [task('Abc123XyZ9', 'todo', { title: 'Release 3.2.0' }), task('T2', 'active', { title: 'Onboarding', next: 'slice 3b landed' })];
  const ids = (search: string) => Object.values(buildBoard(open, [], [], '2026-12-16', null, search).lanes).flat().map((c) => c.id);
  assert.deepEqual(ids('release'), ['Abc123XyZ9']);
  assert.deepEqual(ids('abc123'), ['Abc123XyZ9'], 'part of an id, any case');
  assert.deepEqual(ids('SLICE 3B'), ['T2'], 'what holds now is searched too');
  assert.equal(ids('').length, 2, 'empty keeps all');
  assert.equal(matchesSearch(taskCard(task('X', 'waiting', { waiting_for: 'try the router' })), 'router'), true);
});

test('while searching, the done lane holds every closed task read, not only this week', () => {
  const closed = [task('OLD', 'close', { title: 'shipped long ago', touched: '2026-10-01' })];
  assert.equal(buildBoard([], closed, [], '2026-12-16').lanes.close.length, 0);
  assert.deepEqual(buildBoard([], closed, [], '2026-12-16', null, 'shipped').lanes.close.map((c) => c.id), ['OLD']);
});

test('a whole id opens its row on Enter, even when the wall has no card for it', () => {
  assert.equal(looksLikeId('sAKZLBmHZY'), true);
  assert.equal(looksLikeId(' sAKZLBmHZY '), true);
  assert.equal(looksLikeId('release'), false);
  const board = readFileSync(new URL('../src/components/memory/MemoryBoard.tsx', import.meta.url), 'utf8');
  assert.match(board, /data-testid="board-search"[\s\S]*?looksLikeId\(search\)\) setDetail\(\{ id: search\.trim\(\)/);
});

test('a dated line is read in both forms, day-only and with the hour', () => {
  assert.deepEqual(datedLine('[2026-12-04] old'), { date: '2026-12-04', time: undefined, text: 'old' });
  assert.deepEqual(datedLine('[2026-12-16 13:25] new'), { date: '2026-12-16', time: '13:25', text: 'new' });
  assert.equal(datedLine('[2026-12-16 1:25] no'), undefined);
  assert.deepEqual(textAndLog('title\n[2026-12-04] a\n[2026-12-16 13:25] b').log, ['[2026-12-04] a', '[2026-12-16 13:25] b']);
});

// 2026-12-16: a reopened task still showed as 完成 in its dialog, read off a wall that had not reloaded.
test('a dialog shows the status it just read, not the stale card lane; a row to check stays one', () => {
  const card = taskCard(task('E1', 'close'));
  assert.equal(detailLane(card, { ...doubt('E1', 'x'), tier: 'episodic', status: 'waiting' }), 'waiting');
  assert.equal(detailLane(card, undefined), 'close', 'until the row is read, the card says');
  assert.equal(detailLane(checkCard(doubt('C1', 'x')), { ...doubt('C1', 'x'), status: 'todo' }), 'check');
  assert.equal(detailLane(undefined, { ...doubt('Z1', 'x'), tier: 'episodic', status: 'active' }), 'active', 'opened by id, not on the wall');
});

test('the dialog: a status pill, 等你 lines in amber, moves by the fresh status, one × to close, a wall that reads again', () => {
  const src = readFileSync(new URL('../src/components/memory/MemoryBoard.tsx', import.meta.url), 'utf8');
  const shell = readFileSync(new URL('../src/components/memory/ModalShell.tsx', import.meta.url), 'utf8');
  assert.match(src, /data-testid="board-detail-status"/);
  assert.match(src, /WAITING_LINE\.test\(line\) \? 'font-medium text-amber-700/);
  assert.match(src, /const lane = detailLane\(card, row\);\s*const actions = actionsFor\(lane\);/);
  assert.doesNotMatch(src, />Close<\/button>/, 'no 「关闭」 at the foot beside 「标记完成」');
  assert.match(shell, /data-testid="modal-close"/);
  assert.match(src, /setInterval\(again, 30_000\)/);
});
