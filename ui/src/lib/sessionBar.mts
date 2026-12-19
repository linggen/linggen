// What the chat's top bar shows, as data — the one place that decides it
// (components/chat/SessionBar.tsx only draws it). Three things on one row:
//   where   — the folder (or, in an app's panel, the app), its origin and coding tags;
//             its panel lists the session's allowed folders (remembered card answers);
//   permission — the owner's own chat: Ask / Auto / Full Access (Claude Code's modes);
//             any other session: one read-only line of what its grants let it do;
//   model   — the model's short name, then "Thinking <level>", and a short red
//             the allowance figures ("5h 6%", share left) and a note when the context is nearly full.
// Pure: the facts come in, a view goes out. Every word is English and is put
// into the person's language by the page (lib/i18n.ts, strings-zh.ts), one
// text node at a time — so a view hands over parts, never a composed sentence.
import { formatPeakRatio, isInPeak, type CloudPeak } from './cloudPeak.mts';
import { effortInForce, effortWord, type EffortModel } from './effortChip.mts';
import { modelInUse } from './defaultModel.mts';
import { modelSource } from './modelSource.mts';
import { isOldClaude } from './oldClaude.mts';
import { sessionFolderLabel } from './sessionRoot.mts';
import { W, say } from './modelsWords.mts';

/** Every fixed word of the bar and its panels (each has its 简体中文; tests/sessionBar.test.mts holds the rules). */
export const BAR = {
  session: 'Session',
  claudeSession: 'Claude session',
  parentChat: 'Parent chat',
  folder: 'Folder',
  from: 'From',
  you: 'You',
  copy: 'Copy',
  copied: 'Copied',
  originMission: 'Mission',
  originSkill: 'Skill',
  originExternal: 'External agent',
  /** A session the engine made itself — the day's session (the builder: 「系统自建每日会话」). */
  originAgent: 'Made by Linggen',
  permissionMode: 'Permission mode',
  allFolders: 'Whole computer',
  /** The tag of a coding session: its folder is a project (engine `session_spec::codes`). */
  coding: 'Coding',
  /** A read-only pill's who, before what its grants allow (Hanli's example: 「派来的任务 · 只在 <folder> 里能改」). */
  sentTask: 'Sent task',
  readsIn: 'Reads only in {folder}',
  editsIn: 'Edits only in {folder}',
  runsIn: 'Runs programs in {folder}',
  readsEverywhere: 'Reads everywhere',
  editsEverywhere: 'Edits everywhere',
  /** The modes' own lines in the menu. */
  askLine: 'Ask before going beyond current grants.',
  autoLine: 'A reviewer model decides instead of asking you; asks only when no reviewer answers.',
  fullLine: 'Whole computer for this chat. Protected rules still apply.',
  /** Full Access tapped on a card holds whatever mode is picked (permission-spec § Approval mode). */
  fullHeld: 'Full Access was allowed on a card. Remove it from Allowed folders in the folder panel.',
  allowedFolders: 'Allowed folders',
  noAllowedFolders: 'None yet',
  fromAnApp: 'From an app',
  remove: 'Remove',
  thinking: W.thinking,
  thisChatOnly: 'This chat only',
  fallback: 'Auto-switch',
  setFallbacks: 'Set fallbacks',
  usage: 'Usage',
  context: 'Context',
  default: 'Default',
  makeDefault: W.makeDefault,
  signInRequired: 'Sign-in required',
  peakTag: 'Peak ×{ratio}',
  model: 'Model',
  searchModels: 'Search models',
  noMatchingModels: 'No matching models',
  chatOnly: 'Chat only',
  canRead: 'Can read files',
  canEdit: 'Can edit files',
  canRun: 'Can run programs',
};

/** Below this width (px) of the bar itself the narrow form is shown (an app's side panel is about 370). */
export const NARROW_BELOW = 520;
/** A usage window with less than this share left is called out in the model pill. */
export const LOW_BELOW = 15;

const ORIGIN_WORD: Record<string, string> = {
  mission: BAR.originMission, skill: BAR.originSkill, external: BAR.originExternal, agent: BAR.originAgent,
};

/** The three modes of the owner's own chat, each with its line (Claude Code's default / auto / bypass). */
export const APPROVAL_MODES = [
  { value: 'ask', line: BAR.askLine },
  { value: 'auto', line: BAR.autoLine },
  { value: 'full', line: BAR.fullLine },
] as const;
export type ApprovalWord = (typeof APPROVAL_MODES)[number]['value'];

export interface BarSession {
  id: string;
  runtime?: string;
  creator?: string;
  project?: string;
  cwd?: string;
  skill?: string | null;
  parent_session_id?: string | null;
  /** A coding session (engine `session_spec::codes`: its folder is a project). */
  coding?: boolean;
  /** The owner's own chat, which takes a mode (engine `Preset::takes_approval`). */
  takes_approval?: boolean;
  effort?: string | null;
  /** false: a failed model call is not answered by another model (absent = true). */
  model_fallback?: boolean;
}

export interface BarModel extends EffortModel {
  id: string;
  name?: string;
  provider?: string;
  provided_by?: string | null;
  auth_ok?: boolean;
  peak?: CloudPeak | null;
}

/** A usage window of the ChatGPT account (the engine's `used_percent` over a span of seconds). */
export interface UsageWindow { seconds: number; usedPercent: number }

export interface BarFacts {
  /** The bar's own width in px. */
  width: number;
  session: BarSession | null;
  /** The app's display name when this is an app's panel, else null. */
  appName: string | null;
  /** A room consumer: no folder path, a read-only mode, the first shared model is the default. */
  consumer: boolean;
  models: readonly BarModel[];
  /** The model this member picked for the session, if any. */
  pickedModel: string | null;
  /** The engine's answer for "which model runs when nothing is picked" (null while unknown). */
  engineDefault: string | null;
  /** The routing list (Settings → Models → Default model). Only a model row's "Default" mark and its "Make default" read it
   *  (`choicesOf`); the pill and the "Default (name)" option are the engine's answer above. */
  routing: readonly string[];
  /** The session's mode (null = chat) and a consumer's room permission. */
  mode: string | null;
  roomPermission: string;
  /** The mode of the grant on every folder, when there is one. */
  allMode: string | null;
  /** This page picks a mode for the session (lib/chatApproval.ts `picksMode`). */
  picksMode: boolean;
  /** The mode this page picked for the session, else null. */
  pickedApproval: ApprovalWord | null;
  /** The engine's starting mode (page state `default_approval_mode`); null until told. */
  defaultApproval: ApprovalWord | null;
  /** The ChatGPT windows, only while this chat runs on a ChatGPT model. */
  windows: readonly UsageWindow[];
  context: { tokens: number; limit: number } | null;
  /** Clock for time-banded peak tags; defaults to `new Date()`. */
  now?: Date;
}

export interface WhereTag { kind: 'mission' | 'origin' | 'coding'; text: string }

export interface ModelChoice {
  /** '' is "follow the default". */
  value: string;
  name: string;
  /** Provider label for grouping and search (from provided_by or provider). */
  provider?: string;
  source: string | null;
  /** The routing list's first model: the one Settings shows as the default. */
  isDefault: boolean;
  /** "Make default" is offered: any other model, to someone who may set it. */
  canMakeDefault: boolean;
  needsSignIn: boolean;
  /** Non-null only when the model is currently inside its peak pricing window. */
  peakTag: string | null;
  picked: boolean;
}

export interface BarView {
  narrow: boolean;
  where: {
    name: string;
    /** Folder path for the panel; null for a consumer (paths are not shown to room consumers) or when unknown. */
    path: string | null;
    tags: WhereTag[];
    /** Where the session came from: its creator word, and the skill it is bound to. */
    origin: string;
    skill: string | null;
    parentId: string | null;
    sessionId: string | null;
  };
  /** Null when the session has no permission of its own (an old Claude session). */
  permission: null | {
    /** The owner's own chat at this Mac: the three modes, the one in force pressed. */
    kind: 'modes';
    /** The pick, else the engine's default; Full Access while a card's Full Access holds. */
    mode: ApprovalWord;
    /** A card's Full Access (`*` at admin) holds whatever mode is picked. */
    heldByCard: boolean;
  } | {
    /** Any other session: no picker, one line of what its grants let it do. */
    kind: 'line';
    /** Who it works for, before the line (a sent task, a mission), else null. */
    who: string | null;
    /** What its grants let it do, as one translatable text. */
    reach: string;
  };
  /** Null when the session has no model control (an old Claude session). */
  model: null | {
    /** The name in the pill ('' while the engine has not named the default). */
    name: string;
    fullName: string;
    /** Peak tag on the chosen-model chip when inside peak window and bar is wide enough; null otherwise. */
    peakTag: string | null;
    thinking: null | { level: string; word: string; prefixed: boolean };
    /** Levels the model offers, for the slider (empty: no thinking part). */
    levels: string[];
    /** The allowance windows, "5h 6%" each (share left); empty when the model has none or, narrow, when none is low. */
    usage: { text: string; low: boolean }[];
    /** The pill left a window out (narrow shows only the low ones): the panel lists them. When the pill shows every
     *  window the panel does not say them again. */
    usageInPanel: boolean;
    /** The context figure (`contextNote`), else null; `low` is drawn red. */
    context: null | { text: string; low: boolean };
    choices: ModelChoice[];
    fallbackOn: boolean;
    /** The fallback row links to Settings → Models (owner only: a consumer cannot set the list). */
    canSetFallbacks: boolean;
  };
}

export const isNarrow = (width: number): boolean => width > 0 && width < NARROW_BELOW;

/** "gpt-6.1-terra" → "terra", "claude-sonnet-4-5" → "sonnet-4-5": the tail of the name that still has four letters
 *  (so a trailing version number never stands alone). A short name, or one that does not split, stays whole. */
export function shortModelName(name: string): string {
  if (name.length <= 10) return name;
  const parts = name.split('-');
  const letters = (text: string) => (text.match(/[A-Za-z]/g) ?? []).length;
  for (let from = parts.length - 1; from > 0; from--) {
    const tail = parts.slice(from).join('-');
    if (letters(tail) >= 4) return tail;
  }
  return name;
}

/** "5h", "7d", else hours. */
export function windowLabel(seconds: number): string {
  if (seconds === 18000) return '5h';
  if (seconds === 604800) return '7d';
  return `${Math.round(seconds / 3600)}h`;
}

/** The share of a window still free, 0–100. */
export const windowLeft = (usedPercent: number): number => Math.max(0, Math.min(100, 100 - usedPercent));

/** The context's share used, whole percent (0 when the limit is unknown). */
export function contextPercent(tokens: number, limit: number): number {
  return limit > 0 ? Math.round((tokens / limit) * 100) : 0;
}

/** The ChatGPT allowance as the bar writes it, one figure a window: "5h 6%" is the share still LEFT of the five-hour
 *  window (the builder, 2026-12-02: 「改成现在的 5h 6%, 7d 93%」). A window under LOW_BELOW is marked low (drawn red).
 *  Wide shows every window; narrow has no room, so it shows only the low ones. */
export function usageFigures(windows: readonly UsageWindow[], narrow: boolean): { text: string; low: boolean }[] {
  const all = windows.map((w) => {
    const left = Math.round(windowLeft(w.usedPercent));
    return { text: `${windowLabel(w.seconds)} ${left}%`, low: left < LOW_BELOW };
  });
  return narrow ? all.filter((figure) => figure.low) : all;
}

/** The context figure in the model pill, as share LEFT like the allowance windows. A model with no allowance
 *  windows (DeepSeek, a key, local) always shows it when there is room — Hanli 2026-12-17: 「选deepseek等其他模型时,
 *  确保显示ctx 百分比吧」; one with windows (ChatGPT) shows it only when nearly full (under LOW_BELOW left), so the pill
 *  stays short. Narrow keeps only the low figure. Null before the first turn (no tokens yet). */
export function contextNote(context: BarFacts['context'], narrow: boolean, hasWindows: boolean): { text: string; low: boolean } | null {
  if (!context || context.limit <= 0 || context.tokens <= 0) return null;
  const left = Math.max(0, 100 - contextPercent(context.tokens, context.limit));
  const low = left < LOW_BELOW;
  if (!low && (narrow || hasWindows)) return null;
  return { text: (narrow ? '{left}% left' : 'Context {left}% left').replace('{left}', String(left)), low };
}

function whereOf(f: BarFacts, narrow: boolean): BarView['where'] {
  const s = f.session;
  const creator = s?.creator && s.creator !== 'user' ? s.creator : '';
  const origin = creator ? (ORIGIN_WORD[creator] ?? creator) : BAR.you;
  const path = f.consumer ? null : (s?.cwd || s?.project || null);
  const folder = f.consumer ? '' : sessionFolderLabel(s);
  const tags: WhereTag[] = [];
  if (!narrow && creator) tags.push({ kind: creator === 'mission' ? 'mission' : 'origin', text: origin });
  if (!narrow && s?.coding) tags.push({ kind: 'coding', text: BAR.coding });
  return {
    name: f.appName || folder || (isOldClaude(s) ? BAR.claudeSession : BAR.session),
    path, tags, origin, skill: s?.skill ?? null, parentId: s?.parent_session_id ?? null, sessionId: s?.id ?? null,
  };
}

function permissionOf(f: BarFacts, narrow: boolean): BarView['permission'] {
  if (isOldClaude(f.session)) return null;
  if (f.picksMode && !f.consumer) {
    const heldByCard = f.allMode === 'admin';
    // Before page state names the default, the pill says the least: Ask.
    const mode = heldByCard ? 'full' : (f.pickedApproval ?? f.defaultApproval ?? 'ask');
    return { kind: 'modes', mode, heldByCard };
  }
  const creator = f.session?.creator;
  const who = narrow || f.consumer ? null : creator === 'external' ? BAR.sentTask : creator === 'mission' ? BAR.originMission : null;
  return { kind: 'line', who, reach: reachOf(f) };
}

const AT_THIS_MAC = ['localhost', '127.0.0.1', '[::1]'];

/** Whether this page picks a mode (Ask / Auto / Full Access) for the session: the owner's own chat
 *  (`takes_approval`, engine `Preset::takes_approval`), at its home place (not an app's or a mission's
 *  panel), on a page at this Mac — the only turns the engine takes a page's mode for (`TurnStart::accepts_approval`).
 *  The one place the page decides it: the bar and the chat request both ask here. */
export function picksMode(
  session: { takes_approval?: boolean } | null | undefined,
  atAPlace: boolean,
  hostname: string = typeof location === 'undefined' ? '' : location.hostname,
): boolean {
  return !!session?.takes_approval && !atAPlace && AT_THIS_MAC.includes(hostname);
}

/** What a session's grants let it do, in one line: the whole computer, else the mode on its own folder named by
 *  the folder's last part, else the mode everywhere. A room consumer's is its room's level, with no folder. */
export function reachOf(f: Pick<BarFacts, 'consumer' | 'mode' | 'roomPermission' | 'allMode' | 'session'>): string {
  if (f.consumer) return LEVEL_WORD[f.mode || f.roomPermission] ?? BAR.chatOnly;
  if (f.allMode === 'admin') return BAR.allFolders;
  const mode = f.mode || 'chat';
  const folder = sessionFolderLabel(f.session);
  const inFolder = IN_FOLDER[mode];
  if (inFolder && folder) return say(inFolder, { folder });
  return EVERYWHERE[f.allMode ?? ''] ?? LEVEL_WORD[mode] ?? BAR.chatOnly;
}

const LEVEL_WORD: Record<string, string> = { chat: BAR.chatOnly, read: BAR.canRead, edit: BAR.canEdit, admin: BAR.canRun };
const IN_FOLDER: Record<string, string> = { read: BAR.readsIn, edit: BAR.editsIn, admin: BAR.runsIn };
const EVERYWHERE: Record<string, string> = { read: BAR.readsEverywhere, edit: BAR.editsEverywhere };

/** The session's pick, while this machine still has that model. A session
 *  on a model that was removed follows the default — the engine's rule
 *  (`follow_default_model`), so the bar names the default and marks it. */
function standingPick(f: BarFacts): string | null {
  return f.pickedModel && f.models.some((m) => m.id === f.pickedModel) ? f.pickedModel : null;
}

function peakTagOf(m: BarModel | undefined, now: Date): string | null {
  if (!m?.peak || !isInPeak(m.peak, now)) return null;
  return say(BAR.peakTag, { ratio: formatPeakRatio(m.peak.ratio) });
}

function choicesOf(f: BarFacts, defaultId: string | null, now: Date): ModelChoice[] {
  const byId = (id: string) => f.models.find((m) => m.id === id);
  const nameOf = (id: string) => byId(id)?.name ?? id;
  const picked = standingPick(f);
  const own: ModelChoice[] = f.models.map((m) => ({
    value: m.id, name: m.name ?? m.id, provider: modelSource({ provider: m.provider ?? '', provided_by: m.provided_by }),
    source: m.provided_by ?? null, isDefault: !f.consumer && f.routing[0] === m.id,
    canMakeDefault: !f.consumer && f.routing[0] !== m.id, needsSignIn: m.auth_ok === false, peakTag: peakTagOf(m, now), picked: picked === m.id,
  }));
  const follow: ModelChoice = {
    value: '', name: defaultId ? nameOf(defaultId) : '', source: null, isDefault: false, canMakeDefault: false, needsSignIn: false,
    peakTag: defaultId ? peakTagOf(byId(defaultId), now) : null, picked: !picked,
  };
  return [follow, ...own];
}

function modelOf(f: BarFacts, narrow: boolean): BarView['model'] {
  const s = f.session;
  if (isOldClaude(s)) return null;
  const now = f.now ?? new Date();
  // A room's consumer cannot ask the engine: the first shared model is theirs.
  const defaultId = f.consumer ? (f.models[0]?.id ?? null) : f.engineDefault;
  const inUse = f.models.find((m) => m.id === modelInUse(standingPick(f), defaultId));
  const fullName = inUse ? (inUse.name ?? inUse.id) : '';
  const level = s ? effortInForce(inUse, s.effort) : null;
  return {
    name: narrow ? shortModelName(fullName) : fullName,
    fullName,
    peakTag: narrow ? null : peakTagOf(inUse, now),
    thinking: level ? { level, word: effortWord(level), prefixed: level !== 'off' } : null,
    levels: s && inUse?.effort ? [...inUse.effort] : [],
    usage: usageFigures(f.windows, narrow),
    usageInPanel: usageFigures(f.windows, narrow).length < f.windows.length,
    context: contextNote(f.context, narrow, f.windows.length > 0),
    choices: choicesOf(f, defaultId, now),
    fallbackOn: s?.model_fallback !== false,
    canSetFallbacks: !f.consumer,
  };
}

/** What the bar shows for these facts, at the bar's width. */
export function barView(f: BarFacts): BarView {
  const narrow = isNarrow(f.width);
  return { narrow, where: whereOf(f, narrow), permission: permissionOf(f, narrow), model: modelOf(f, narrow) };
}
