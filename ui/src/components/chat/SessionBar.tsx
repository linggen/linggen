import { approvalLabels, localChat, useApproval, type ApprovalMode } from '../../lib/chatApproval';
/**
 * The chat's top bar: three things on one row — where (folder or app, origin),
 * what it may do (permission), who answers (model and its thinking). What each
 * shows is lib/sessionBar.mts's decision; this draws it and opens a small
 * panel for each. Every control calls the one action of sessionBarActions.ts.
 */
import React, { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Check, ChevronDown, Copy, Folder, Settings, Star } from 'lucide-react';
import { cn } from '../../lib/cn';
import { BAR, PERMISSION_MODES, barView, type BarView, type ModelChoice, type WhereTag } from '../../lib/sessionBar.mts';
import { buildModelMenu } from '../../lib/modelMenu.mts';
import { placeName } from '../../lib/dayFold.mts';
import { EffortSlider } from '../models/EffortSlider';
import { useServerStore } from '../../stores/serverStore';
import { useSessionStore } from '../../stores/sessionStore';
import { useUiStore } from '../../stores/uiStore';
import { useUserStore } from '../../stores/userStore';
import { useSessionDefaultModel } from '../../hooks/useSessionDefaultModel';
import { useCodexUsage } from '../../hooks/useCodexUsage';
import { useOnChatGpt } from '../../hooks/useOnChatGpt';
import { useOpenSettings } from '../../hooks/useOpenSettings';
import { SessionContextUse } from './SessionStats';
import { SessionSpend } from './SessionSpend';
import { makeDefaultModel, pickSessionEffort, pickSessionMode, pickSessionModel, setSessionAllFolders, setSessionCoding, setSessionFallback } from './sessionBarActions';
import type { SessionInfo } from '../../types';

type PanelId = 'where' | 'permission' | 'model';

const MODE_TONE: Record<string, string> = {
  chat: 'text-slate-500 dark:text-slate-400',
  read: 'text-emerald-600 dark:text-emerald-400',
  edit: 'text-blue-600 dark:text-blue-400',
  admin: 'text-amber-600 dark:text-amber-400',
};

const PILL = 'inline-flex h-6 shrink-0 items-center gap-1.5 rounded-full border border-slate-200 bg-white px-2.5 text-[11px] hover:bg-slate-50 dark:border-white/10 dark:bg-black/30 dark:hover:bg-white/5';
const TAG: Record<WhereTag['kind'], string> = {
  mission: 'bg-amber-100 text-amber-600 dark:bg-amber-500/10 dark:text-amber-400',
  origin: 'bg-purple-100 text-purple-600 dark:bg-purple-500/10 dark:text-purple-400',
  coding: 'bg-blue-50 text-blue-600 dark:bg-blue-500/10 dark:text-blue-400',
};
const DIM = 'text-slate-500 dark:text-slate-400';

/** What the engine's default model for a session may follow: the routing list,
 *  each model's sign-in, and the session's own skill and switch. A change in
 *  any asks the engine again. */
const engineDefaultChanged = (
  defaultModels: string[],
  models: { id: string; auth_ok?: boolean }[],
  session: SessionInfo | undefined,
) => [
  defaultModels.join(),
  models.map((m) => `${m.id}:${m.auth_ok}`).join(),
  session?.skill ?? '',
  session?.model_fallback === false ? 'fixed' : '',
].join('|');

/** The width of the row the pills share, kept current. */
function useWidth(ref: React.RefObject<HTMLElement | null>): number {
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    setWidth(el.clientWidth);
    if (typeof ResizeObserver === 'undefined') return;
    const watch = new ResizeObserver(() => setWidth(el.clientWidth));
    watch.observe(el);
    return () => watch.disconnect();
  }, [ref]);
  return width;
}

/** Everything the bar's view is made from, read from the stores in one place. */
function useBarView(sessionId: string, width: number): BarView {
  const models = useServerStore((s) => s.models);
  const defaultModels = useServerStore((s) => s.defaultModels);
  const skills = useServerStore((s) => s.skills);
  const agentContext = useServerStore((s) => s.agentContext[sessionId]);
  const pickedModel = useUiStore((s) => s.sessionModel);
  const mode = useUiStore((s) => s.sessionMode);
  const allMode = useUiStore((s) => s.sessionAllMode);
  const userType = useUserStore((s) => s.userType);
  const roomPermission = useUserStore((s) => s.userPermission);
  const session = useSessionStore((s) => s.allSessions.find((item) => item.id === sessionId) ?? s.appSessions.find((item) => item.id === sessionId));
  const appSkill = useSessionStore((s) => (s.isSkillSession ? s.activeSkillName : null));
  const consumer = userType === 'consumer';
  const engineDefault = useSessionDefaultModel(consumer ? null : sessionId, engineDefaultChanged(defaultModels, models, session));
  const onChatGpt = useOnChatGpt();
  const { windows } = useCodexUsage(onChatGpt);
  return barView({
    width, session: session ?? null, appName: appSkill ? placeName(appSkill, skills) : null, consumer, models,
    pickedModel, engineDefault, routing: defaultModels, mode, roomPermission, allMode,
    windows: onChatGpt ? windows.map((w) => ({ seconds: w.limit_window_seconds, usedPercent: w.used_percent })) : [],
    context: agentContext ? { tokens: agentContext.tokens, limit: agentContext.tokenLimit ?? 0 } : null,
  });
}

const Switch: React.FC<{ on: boolean; label: string; onToggle: () => void }> = ({ on, label, onToggle }) => (
  <button type="button" role="switch" aria-checked={on} aria-label={label} onClick={onToggle}
    className={cn('relative h-4 w-7 shrink-0 rounded-full transition-colors', on ? 'bg-blue-600' : 'bg-slate-300 dark:bg-slate-600')}>
    <span className={cn('absolute top-0.5 h-3 w-3 rounded-full bg-white transition-all', on ? 'left-[14px]' : 'left-0.5')} />
  </button>
);

/** A panel under its pill, kept inside the row (so nothing is clipped at 370 px). It wraps its own text: the bar it
    hangs from is `whitespace-nowrap` (ChatPanel's session-bar), and a hint that inherits that runs off the panel. */
const Panel: React.FC<{ id: string; anchor: React.RefObject<HTMLElement | null>; row: React.RefObject<HTMLElement | null>; children: React.ReactNode }> = ({ id, anchor, row, children }) => {
  const [place, setPlace] = useState<{ left: number; width: number }>({ left: 0, width: 0 });
  useLayoutEffect(() => {
    const room = row.current?.clientWidth ?? 0;
    const width = Math.min(320, room);
    const left = Math.max(0, Math.min(anchor.current?.offsetLeft ?? 0, room - width));
    setPlace({ left, width });
  }, [anchor, row]);
  return (
    <div id={id} role="dialog" data-bar-panel style={place.width ? { left: place.left, width: place.width } : { visibility: 'hidden' }}
      className="absolute top-full z-30 mt-1 max-h-[70vh] overflow-y-auto whitespace-normal rounded-xl border border-slate-200 bg-white p-3 text-[12px] text-slate-700 shadow-lg dark:border-white/10 dark:bg-slate-800 dark:text-slate-200">
      {children}
    </div>
  );
};

const Row: React.FC<{ label: React.ReactNode; children: React.ReactNode; className?: string }> = ({ label, children, className }) => (
  <div className={cn('flex items-start justify-between gap-3 py-1', className)}>
    <span className={cn('shrink-0', DIM)}>{label}</span>
    <span className="min-w-0 text-right">{children}</span>
  </div>
);

/** The session's id, copied whole on a click (Hanli 2026-12-15: 「top bar给我一个id, 点击copy」): in the bar its tail
    (`short`), in the where panel all of it. */
const CopyId: React.FC<{ id: string; short?: boolean; className?: string }> = ({ id, short, className }) => {
  const [copied, setCopied] = useState(false);
  const copy = () => {
    void navigator.clipboard.writeText(id).then(() => { setCopied(true); setTimeout(() => setCopied(false), 1500); }).catch(() => {});
  };
  return (
    <button type="button" onClick={copy} title={`${BAR.copy} ${id}`} data-testid={short ? 'session-id' : undefined}
      className={cn('inline-flex items-start gap-1 font-mono text-[11px] hover:text-blue-600', className)}>
      <span className={short ? 'whitespace-nowrap' : 'break-all'} data-no-i18n>{short ? id.slice(-8) : id}</span>
      {copied ? <><Check size={11} /><span className="font-sans">{BAR.copied}</span></> : <Copy size={11} aria-label={BAR.copy} />}
    </button>
  );
};

const WherePanel: React.FC<{ where: BarView['where'] }> = ({ where }) => {
  return (
    <>
      {where.path && <Row label={BAR.folder}><span className="break-all font-mono text-[11px]" data-no-i18n>{where.path}</span></Row>}
      <Row label={BAR.from}>
        <span>{where.origin}</span>
        {where.skill && <span className={DIM}> · <span data-no-i18n>{where.skill}</span></span>}
      </Row>
      {where.sessionId && (
        <Row label={BAR.session}>
          <CopyId id={where.sessionId} className="text-right" />
        </Row>
      )}
      {where.parentId && <Row label=""><a href={`/?session=${where.parentId}`} className="text-blue-500">{BAR.parentChat}</a></Row>}
    </>
  );
};

const choices = {
  ask: 'Ask before going beyond current grants.',
  auto: 'Reviews limited project actions using structured intent; falls back to asking.',
  full: 'Whole computer for this chat. Protected rules still apply.',
};

function Approvals({ sessionId }: { sessionId: string }) {
  const mode = useApproval(s => s.choices.get(sessionId) ?? 'auto');
  return <div className="max-w-72 space-y-1 pb-2">
    {(Object.keys(choices) as ApprovalMode[]).map(value => (
      <button key={value} type="button" aria-pressed={mode === value}
        className="block w-full rounded-lg p-2 text-left hover:bg-slate-100 aria-pressed:bg-blue-500/10 dark:hover:bg-white/5"
        onClick={() => {
          if (value === 'full' && mode !== value && !window.confirm('Allow whole-computer access for future messages in this chat until reload?')) return;
          useApproval.getState().pick(sessionId, value);
        }}>
        <b>{approvalLabels[value]}</b>
        <span className="block text-xs text-slate-500">{choices[value]}</span>
      </button>
    ))}
  </div>;
}

const PermissionPanel: React.FC<{ permission: NonNullable<BarView['permission']>; sessionId: string; local: boolean }> = ({ permission, sessionId, local }) => (
  <>
    {local && <Approvals sessionId={sessionId} />}
    <details open={!local}>
    <summary className="cursor-pointer py-1 text-xs text-slate-500">Folder permissions</summary>
    <div role="group" aria-label={BAR.permissionMode} className="space-y-0.5">
      {PERMISSION_MODES.map((m) => (
        <button key={m.value} type="button" aria-pressed={permission.mode === m.value} onClick={() => pickSessionMode(m.value)}
          className={cn('flex w-full items-center justify-between rounded-lg px-2 py-1 text-left hover:bg-slate-100 dark:hover:bg-white/5', permission.mode === m.value && 'bg-blue-50 dark:bg-blue-500/10')}>
          <span><span className={cn('font-semibold', MODE_TONE[m.value])}>{m.value}</span> <span className={DIM}>{m.line}</span></span>
          {permission.mode === m.value && <Check size={12} className="text-blue-600" />}
        </button>
      ))}
    </div>
    <div className="mt-2 border-t border-slate-200 pt-2 dark:border-white/10">
      <div className="flex items-center justify-between gap-3 py-1">
        <span><span className={DIM}>{BAR.scope}</span> <span>{permission.allMode ? BAR.allFolders : BAR.thisFolderOnly}</span>
          {permission.allMode && permission.allMode !== permission.mode && <> <span className={cn('font-semibold', MODE_TONE[permission.allMode])}>{permission.allMode}</span></>}</span>
        <Switch on={Boolean(permission.allMode)} label={BAR.allFolders} onToggle={() => { void setSessionAllFolders(!permission.allMode); }} />
      </div>
      {permission.allMode === 'admin' && <p className={cn('max-w-[18rem] text-[11px]', DIM)}>{BAR.allFoldersHint}</p>}
      {permission.coding && (
        // The switch sits beside the title, the hint on its own line under them: the panel has no fixed width, so a hint
        // beside the switch set the panel's width by itself and pushed the switch out of sight (2026-12-16).
        <div className="py-1">
          <div className="flex items-center justify-between gap-3">
            <span className="font-semibold">{BAR.coding}</span>
            <Switch on={permission.coding.on} label={BAR.coding} onToggle={() => setSessionCoding(sessionId, !permission.coding?.on)} />
          </div>
          <p className={cn('mt-0.5 max-w-[18rem] text-[11px]', DIM)}>{BAR.codingHint}</p>
        </div>
      )}
    </div>
    </details>
  </>
);

/** One model in the panel: pick it for this chat, and a star that makes it the
 *  default (filled on the default; Hanli 2026-12-14 「每个模型后面加一个设为默认的star图标」).
 *  Visible on every row, so a mouse and a finger use it the same way. */
const ModelChoiceRow: React.FC<{ choice: ModelChoice }> = ({ choice }) => (
  <div className={cn('group flex w-full items-center gap-1 rounded-lg hover:bg-slate-100 dark:hover:bg-white/5', choice.picked && 'bg-blue-50 dark:bg-blue-500/10')}>
    <button type="button" aria-pressed={choice.picked} onClick={() => pickSessionModel(choice.value || null)}
      className="flex min-w-0 flex-1 items-center justify-between gap-2 px-2 py-1 text-left">
      <span className="min-w-0">
        {choice.value === '' ? <><span>{BAR.default}</span> <span className={DIM} data-no-i18n>{choice.name}</span></>
          : <span data-no-i18n>{choice.name}</span>}
        {choice.peakTag && <span data-testid="model-peak-tag" className="ml-1 inline-block rounded bg-amber-100 px-1 text-[10px] font-medium text-amber-700 dark:bg-amber-500/15 dark:text-amber-400">{choice.peakTag}</span>}
        {choice.source && <span className={cn('ml-1 text-[10px]', DIM)} data-no-i18n>{choice.source}</span>}
        {choice.needsSignIn && <span className="ml-1 text-[10px] text-amber-600">{BAR.signInRequired}</span>}
      </span>
      {choice.picked && <Check size={12} className="shrink-0 text-blue-600" />}
    </button>
    {(choice.isDefault || choice.canMakeDefault) && (
      <button type="button" data-testid="model-make-default" aria-pressed={choice.isDefault} disabled={choice.isDefault}
        title={choice.isDefault ? BAR.default : BAR.makeDefault} aria-label={choice.isDefault ? BAR.default : BAR.makeDefault}
        onClick={() => makeDefaultModel(choice.value)}
        className="mr-1 shrink-0 rounded p-1 hover:bg-white disabled:hover:bg-transparent dark:hover:bg-white/10">
        <Star size={13} className={choice.isDefault ? 'fill-amber-400 text-amber-400' : 'text-slate-300 hover:text-amber-400 dark:text-slate-600'} />
      </button>
    )}
  </div>
);

const ModelPanel: React.FC<{ model: NonNullable<BarView['model']>; sessionId: string; level: string | null; onClose: () => void }> = ({ model, sessionId, level, onClose }) => {
  const [query, setQuery] = useState('');
  const openSettings = useOpenSettings();
  const menu = buildModelMenu(model.choices, query);
  return (
    <>
      {menu.searchable && (
        <div className="mb-1.5">
          <input
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && menu.firstMatch) {
                e.preventDefault();
                pickSessionModel(menu.firstMatch.value || null);
                onClose();
              }
            }}
            placeholder={BAR.searchModels}
            aria-label={BAR.searchModels}
            autoFocus
            className="w-full rounded-lg border border-slate-200 bg-slate-50 px-2 py-1 text-[12px] text-slate-700 outline-none focus:border-blue-400 focus:bg-white dark:border-white/10 dark:bg-white/5 dark:text-slate-200 dark:focus:border-blue-400"
          />
        </div>
      )}
      <div role="group" aria-label={BAR.model} className="max-h-44 space-y-0.5 overflow-y-auto">
        {menu.defaultChoice && <ModelChoiceRow choice={menu.defaultChoice} />}
        {menu.groups.length === 0 ? (
          <div className={cn('px-2 py-2 text-center text-[11px]', DIM)}>{BAR.noMatchingModels}</div>
        ) : (
          menu.groups.map((group) => (
            <div key={group.provider || '__none__'}>
              {group.provider && (
                <div className="px-2 pt-1.5 pb-0.5 text-[10px] font-semibold uppercase tracking-wide text-slate-400 dark:text-slate-500" data-no-i18n>
                  {group.provider}
                </div>
              )}
              {group.choices.map((choice) => <ModelChoiceRow key={choice.value} choice={choice} />)}
            </div>
          ))
        )}
      </div>
      {model.levels.length > 0 && level && (
        <div className="mt-2 border-t border-slate-200 pt-2 dark:border-white/10">
          <EffortSlider id="session-effort" name={model.fullName} values={model.levels} choice={level} onPick={(value) => pickSessionEffort(sessionId, value)} />
          <div className={cn('mt-1 text-[11px]', DIM)}>{BAR.thisChatOnly}</div>
        </div>
      )}
      <div className="mt-2 border-t border-slate-200 pt-2 dark:border-white/10">
        <div className="flex items-center justify-between gap-3 py-1">
          <span className="flex items-center gap-2">
            {BAR.fallback}
            {model.canSetFallbacks && (
              <button type="button" onClick={() => { onClose(); openSettings('models'); }} data-testid="session-set-fallbacks"
                className="inline-flex items-center gap-1 text-[11px] text-blue-600 hover:underline dark:text-blue-400">
                {BAR.setFallbacks}<Settings size={11} />
              </button>
            )}
          </span>
          <Switch on={model.fallbackOn} label={BAR.fallback} onToggle={() => setSessionFallback(sessionId, !model.fallbackOn)} />
        </div>
        <Row label={BAR.context} className="has-[.session-bar-stats:empty]:hidden"><SessionContextUse /></Row>
        <Row label={BAR.usage} className="has-[.session-bar-spend:empty]:hidden">
          <span className="session-bar-spend font-mono empty:hidden"><SessionSpend leading={false} allowance={model.usageInPanel} /></span>
        </Row>
      </div>
    </>
  );
};

/** The three controls of the chat's top bar. `sessionId` is the open session. */
export const SessionBar: React.FC<{ sessionId: string }> = ({ sessionId }) => {
  const row = useRef<HTMLDivElement>(null);
  const width = useWidth(row);
  const view = useBarView(sessionId, width);
  const local = useSessionStore(s => !s.isSkillSession && !s.isMissionSession && localChat(sessionId, s.allSessions.find(item => item.id === sessionId)?.creator));
  const approval = useApproval(s => s.choices.get(sessionId) ?? 'auto');
  const [open, setOpen] = useState<PanelId | null>(null);
  const pills = { where: useRef<HTMLButtonElement>(null), permission: useRef<HTMLButtonElement>(null), model: useRef<HTMLButtonElement>(null) };

  // One panel at a time; a click elsewhere or Escape closes it (Escape returns to its pill).
  useEffect(() => {
    if (!open) return;
    const outside = (event: PointerEvent) => {
      const target = event.target as Element | null;
      if (!target?.closest('[data-bar-panel], [data-bar-pill]')) setOpen(null);
    };
    const escape = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      setOpen(null);
      pills[open].current?.focus();
    };
    document.addEventListener('pointerdown', outside);
    document.addEventListener('keydown', escape);
    return () => { document.removeEventListener('pointerdown', outside); document.removeEventListener('keydown', escape); };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- the refs are stable
  }, [open]);
  // A different session starts with every panel closed.
  useEffect(() => setOpen(null), [sessionId]);

  const toggle = (id: PanelId) => setOpen((now) => (now === id ? null : id));
  const pillProps = (id: PanelId, label: string) => ({
    ref: pills[id], type: 'button' as const, 'data-bar-pill': id, 'aria-haspopup': 'dialog' as const, 'aria-expanded': open === id,
    'aria-controls': `bar-panel-${id}`, title: label, onClick: () => toggle(id),
  });
  const { where, permission, model } = view;
  const level = model?.thinking?.level ?? null;

  return (
    <div ref={row} className="relative flex min-w-0 flex-1 items-center gap-1.5">
      <button {...pillProps('where', where.path ?? where.name)} data-testid="session-where"
        className="inline-flex h-6 min-w-0 shrink-[4] items-center gap-1.5 rounded-md px-1.5 text-[11px] hover:bg-slate-100 dark:hover:bg-white/5">
        {where.path && <Folder size={12} className="shrink-0 text-slate-400" />}
        <span className="min-w-0 truncate font-semibold" data-no-i18n={where.path ? true : undefined}>{where.name}</span>
        {where.tags.map((tag) => <span key={tag.kind} className={cn('shrink-0 rounded px-1.5 py-0.5 text-[10px] font-medium', TAG[tag.kind])}>{tag.text}</span>)}
      </button>
      {open === 'where' && <Panel id="bar-panel-where" anchor={pills.where} row={row}><WherePanel where={where} /></Panel>}
      {where.sessionId && <CopyId id={where.sessionId} short className={cn('h-6 shrink-0 items-center rounded-md px-1.5 hover:bg-slate-100 dark:hover:bg-white/5', DIM)} />}
      <span className="flex-1" />

      {permission && (permission.readOnly
        ? <span className={cn(PILL, 'hover:bg-white dark:hover:bg-black/30')} title={`${BAR.permissionMode}: ${permission.mode}`} data-testid="session-permission">
          <b className={cn('font-semibold', MODE_TONE[permission.mode])}>{permission.mode}</b>
        </span>
        : <>
          <button {...pillProps('permission', BAR.permissionMode)} data-testid="session-permission" className={PILL}>
            {local ? <b>{approvalLabels[approval]}</b> : <><b className={cn('font-semibold', MODE_TONE[permission.mode])}>{permission.mode}</b>
            {permission.scope && <span className={DIM}>· {permission.scope}</span>}
            {permission.scopeMode && <span className={cn('font-semibold', MODE_TONE[permission.scopeMode])}>{permission.scopeMode}</span>}</>}
            <ChevronDown size={10} className="text-slate-400" />
          </button>
          {open === 'permission' && <Panel id="bar-panel-permission" anchor={pills.permission} row={row}><PermissionPanel local={local} permission={permission} sessionId={sessionId} /></Panel>}
        </>)}

      {model && (
        <>
          <button {...pillProps('model', BAR.model)} data-testid="session-model" data-choice={level ?? undefined} className={cn(PILL, 'min-w-0 shrink')}>
            <b className="min-w-0 truncate font-semibold" data-no-i18n={model.name ? true : undefined}>{model.name || BAR.default}</b>
            {model.peakTag && <span data-testid="session-model-peak" className="shrink-0 rounded bg-amber-100 px-1 text-[10px] font-medium text-amber-700 dark:bg-amber-500/15 dark:text-amber-400">{model.peakTag}</span>}
            {model.thinking && (
              <span className={cn('shrink-0', DIM)}>·{' '}
                {model.thinking.prefixed && <><span>{BAR.thinking}</span>{' '}</>}
                <span>{model.thinking.word}</span>
              </span>
            )}
            {model.usage.length > 0 && (
              <span className="shrink-0 font-mono text-[11px]" data-testid="session-usage" data-no-i18n>
                {model.usage.map((figure, index) => (
                  <span key={figure.text} className={figure.low ? 'font-semibold text-red-600 dark:text-red-400' : DIM}>{index > 0 ? ' ' : ''}{figure.text}</span>
                ))}
              </span>
            )}
            {model.context && <span className={cn('shrink-0', model.context.low ? 'font-semibold text-red-600 dark:text-red-400' : DIM)} data-testid={model.context.low ? 'session-low' : 'session-context'}>{model.context.text}</span>}
            <ChevronDown size={10} className="shrink-0 text-slate-400" />
          </button>
          {open === 'model' && <Panel id="bar-panel-model" anchor={pills.model} row={row}><ModelPanel model={model} sessionId={sessionId} level={level} onClose={() => setOpen(null)} /></Panel>}
        </>
      )}
    </div>
  );
};
