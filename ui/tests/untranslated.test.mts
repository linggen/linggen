/**
 * The chat page and Settings → Memory hold no English without its 简体中文.
 * The page's translator puts its table's words over each text node, title,
 * placeholder and aria-label (lib/i18n.ts), so this reads those off the
 * components' own JSX and looks each up as the page does. A new string there
 * with no entry in strings-zh.ts fails here.
 *
 * Seen: text and literals written in JSX, with `?:`, `&&`, `??` and templates
 * followed. Not seen: words a component is handed by a variable; those
 * modules test their own (sessionBar, memoryBoard, …).
 */
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { test } from 'node:test';
import ts from 'typescript';
import { translateFrom } from '../src/lib/i18nMatch.mts';

const at = (path: string) => new URL(`../src/${path}`, import.meta.url);
const ZH: Record<string, string> = new Function(
  readFileSync(at('lib/strings-zh.ts'), 'utf8').replace(/^export const ZH[^=]*=/m, 'return '),
)();

const DIRS = ['components/chat', 'components/memory'];
/** What stands around the chat on its page: the list, the cards, the asks. */
const AROUND = [
  'SessionList', 'SessionListFilters', 'HeaderBar', 'InfoPanel', 'CollapsibleCard', 'SkillsCard', 'TaskWallCard',
  'AskUserCard', 'PendingAskCard', 'ToolPermissionCard', 'DirectoryPermissionChoices', 'ItemMenu', 'WeatherChip',
];
const SAID_ATTRS = new Set(['title', 'placeholder', 'aria-label', 'label', 'hint', 'any', 'badge', 'confirmLabel']);
/** Elements the translator skips (SKIP in lib/i18n.ts). */
const SKIPPED = new Set(['pre', 'code', 'script', 'style']);

/** Every text an expression can put on the page; a hole reads as a number.
 *  A name is followed to the `const` of this file that holds its words. */
function texts(node: ts.Expression): string[] {
  if (ts.isIdentifier(node)) {
    const held = consts.get(node.text);
    if (!held) return [];
    consts.delete(node.text); // once a file: a name in its own words would never end
    return texts(held);
  }
  if (ts.isStringLiteralLike(node)) return [node.text];
  if (ts.isParenthesizedExpression(node)) return texts(node.expression);
  // `zh ? '发给 …' : 'To …'`: the component says both itself.
  if (ts.isConditionalExpression(node) && node.condition.getText() === 'zh') return [];
  if (ts.isConditionalExpression(node)) return [...texts(node.whenTrue), ...texts(node.whenFalse)];
  if (ts.isBinaryExpression(node)) {
    const op = node.operatorToken.kind;
    if (op === ts.SyntaxKind.AmpersandAmpersandToken) return texts(node.right);
    if (op === ts.SyntaxKind.BarBarToken || op === ts.SyntaxKind.QuestionQuestionToken) return [...texts(node.left), ...texts(node.right)];
    return [];
  }
  if (ts.isTemplateExpression(node)) {
    return node.templateSpans.reduce<string[]>(
      (said, span) => {
        const inner = texts(span.expression);
        const holes = inner.length ? inner : ['7'];
        return said.flatMap((head) => holes.map((hole) => head + hole + span.literal.text));
      },
      [node.head.text],
    );
  }
  return [];
}

/** The file being read: its `const` words by name. */
const consts = new Map<string, ts.Expression>();
const gather = (node: ts.Node) => {
  if (ts.isVariableDeclaration(node) && ts.isIdentifier(node.name) && node.initializer) consts.set(node.name.text, node.initializer);
  node.forEachChild(gather);
};

/** The text of a JSX child as the page holds it: lines joined, ends trimmed. */
const jsxText = (raw: string) => raw.split('\n').map((l) => l.trim()).filter(Boolean).join(' ')
  .replace(/&(?:#x[0-9A-F]+|nbsp);/gi, ' ').replace(/&apos;/g, "'").replace(/&amp;/g, '&');

function said(path: string): string[] {
  const file = ts.createSourceFile(path, readFileSync(at(path), 'utf8'), ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
  consts.clear();
  gather(file);
  const out: string[] = [];
  const visit = (node: ts.Node) => {
    if (ts.isJsxElement(node) || ts.isJsxSelfClosingElement(node)) {
      const open = ts.isJsxElement(node) ? node.openingElement : node;
      const attrs = open.attributes.properties.filter(ts.isJsxAttribute);
      if (SKIPPED.has(open.tagName.getText()) || attrs.some((a) => a.name.getText() === 'data-no-i18n')) return;
      for (const a of attrs) {
        if (!SAID_ATTRS.has(a.name.getText()) || !a.initializer) continue;
        if (ts.isStringLiteral(a.initializer)) out.push(a.initializer.text);
        else if (ts.isJsxExpression(a.initializer) && a.initializer.expression) out.push(...texts(a.initializer.expression));
      }
    }
    // A list of tabs or choices: { key, label: 'All' }.
    if (ts.isPropertyAssignment(node) && SAID_ATTRS.has(node.name.getText())) out.push(...texts(node.initializer));
    if (ts.isJsxText(node)) out.push(jsxText(node.text));
    if (ts.isJsxExpression(node) && node.expression && !ts.isJsxAttribute(node.parent)) out.push(...texts(node.expression));
    node.forEachChild(visit);
  };
  visit(file);
  return out;
}

/** Said the same in both languages: a key to press, a form to fill. */
const SAME = new Set(['7   ⇥ Tab / →', 'YYYY-MM-DD', 'CC', 'Linggen', 'VS Code']);
const isWords = (text: string) => /[A-Za-z]{2}/.test(text) && !SAME.has(text.trim());
/** In Chinese on the page; a hole that chose "1 row" over "7 rows" counts. */
const isSaid = (text: string) => [text, text.replace('7', '1'), text.replace(/7$/, 'Today')].some((t) => translateFrom(ZH, t) !== null);

test('the chat page and Settings → Memory are Chinese in Chinese', () => {
  const left: string[] = [];
  const files = [
    ...DIRS.flatMap((dir) => readdirSync(at(dir)).filter((f) => f.endsWith('.tsx')).map((f) => `${dir}/${f}`)),
    ...AROUND.map((name) => `components/${name}.tsx`),
    'apps/EmbedApp.tsx', // the chat inside an app
  ];
  for (const file of files) {
    for (const text of new Set(said(file))) {
      if (isWords(text) && !isSaid(text)) left.push(`${file}: ${text}`);
    }
  }
  assert.deepEqual(left, []);
});

test('the lines the chat builds in code have their Chinese', () => {
  const verbs = readFileSync(at('components/chat/useRunSpinner.ts'), 'utf8').match(/const VERBS = \[([^\]]+)\]/)![1];
  const lines = [
    ...[...verbs.matchAll(/'(\w+)'/g)].map((m) => m[1]),
    // SessionList: relativeTime, sessionKind
    'now', 'agent', 'mission', 'skill',
    // sessionStatusText (lib/runStatus.mts)
    'Thinking (local)', 'Model Loading', 'Working', 'Idle', 'Compacting conversation',
    // TurnSummaryFooter
    '12 tools · 5.8k tokens · 11.5s', '1 tool · 812 tokens · 2.0s', '3 tools · 4.1s', '1 tool · 4.1s', '5.2k tokens · 8.7s',
  ];
  assert.deepEqual(lines.filter((line) => translateFrom(ZH, line) === null), []);
  assert.equal(translateFrom(ZH, '12 tools · 5.8k tokens · 11.5s'), '12 次工具 · 5.8k tokens · 11.5 秒');
  assert.equal(translateFrom(ZH, '2 memories recalled'), '想起 2 条记忆');
});
