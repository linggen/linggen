/**
 * The settings one person or one role holds — level, apps, models, daily limit —
 * drawn once and used by both: the People page edits a person's own settings
 * with these, and the Roles panel edits a role's with the same fields.
 */
import React from 'react';
import {
  LEVELS, WORDS, appRows, appsAfterToggle, limitFromText, limitText, modelRows, modelsAfterToggle, offeredApps, splitApps, usedLine,
  type AppChoice, type AppRow, type Level,
} from '../lib/people.mts';
import { inputCls } from './settings/kit';
import type { UseOption } from '../lib/modelUses';

export const chipCls = (on: boolean, locked = false) =>
  `px-2 py-1 rounded-md text-[11px] font-medium border transition-colors ${
    on
      ? 'bg-blue-600/10 border-blue-500/40 text-blue-600 dark:text-blue-400'
      : 'border-slate-200 dark:border-white/10 text-slate-500 hover:border-slate-300 dark:hover:border-white/20'
  } ${locked ? 'opacity-60 cursor-not-allowed' : ''}`;
export const labelCls = 'text-[11px] font-bold uppercase tracking-wider text-slate-500 dark:text-slate-400';
export const hintCls = 'text-[11px] text-slate-400 mt-1';

/** A role's settings are shared: with no model of this Mac chosen, each person still runs on their own. */
const NO_SHARED_MODEL = 'Choose a model to let members chat using this Mac.';
/** How many skills the checklist offers before a filter is worth its line. */
const APP_FILTER_OVER = 6;
const APP_FILTER_LABEL = 'Filter apps';
const APP_FILTER_PLACEHOLDER = 'Filter apps';
const APP_FILTER_NONE = 'No app or skill matches.';

/** The four settings a person's own settings and a role both carry. */
export interface SettingsValues {
  level: Level;
  apps: string[] | null;
  models: string[];
  daily_tokens: number | null;
}

/** The settings fields, in the order the page has always drawn them.
 *  The caller decides whether they are live (`onChange`) or shown read-only under a disabled fieldset. */
export const SettingsFields: React.FC<{
  values: SettingsValues;
  onChange: (patch: Partial<SettingsValues>) => void;
  apps: readonly AppChoice[];
  mineOnly: readonly string[];
  macModels: UseOption[] | null;
  /** A model's words, as the Models page says them (`nativeModelLabel`). */
  modelLabel: (id: string) => string;
  /** A person's use today; absent when these settings belong to a role. */
  used?: number;
  /** These settings are a role's, shared by everyone given it: say what empty models mean there. */
  shared?: boolean;
}> = ({ values, onChange, apps, mineOnly, macModels, modelLabel, used, shared }) => {
  const offered = offeredApps(apps, mineOnly);
  return (
    <>
      <div>
        <span className={labelCls}>{WORDS.level}</span>
        <div className="mt-1 inline-flex rounded-md border border-slate-200 dark:border-white/10 overflow-hidden" role="group" aria-label={WORDS.level}>
          {LEVELS.map(({ id, label }) => (
            <button
              key={id}
              type="button"
              aria-pressed={values.level === id}
              onClick={() => onChange({ level: id })}
              className={`px-3 py-1 text-[11px] font-medium transition-colors ${
                values.level === id ? 'bg-blue-600 text-white' : 'text-slate-500 hover:bg-slate-100 dark:hover:bg-white/10'
              }`}
            >
              {label}
            </button>
          ))}
        </div>
      </div>

      <div>
        <span className={labelCls}>{WORDS.apps}</span>
        <GroupedApps
          filterable
          rows={appRows(apps, mineOnly, values.apps)}
          lead={(
            <button
              type="button"
              aria-pressed={values.apps == null}
              onClick={() => onChange({ apps: null })}
              className={chipCls(values.apps == null)}
            >
              {WORDS.allApps}
            </button>
          )}
          chip={(row) => (
            <button
              key={row.name}
              type="button"
              data-app={row.name}
              aria-pressed={row.on}
              disabled={row.kept}
              onClick={() => onChange({ apps: appsAfterToggle(values.apps, offered, row.name) })}
              className={chipCls(row.on, row.kept)}
            >
              {row.on ? '✓ ' : ''}{row.label}
              {row.kept && <span className="ml-1 text-slate-400">{WORDS.keptForYou}</span>}
              {row.gone && <span className="ml-1 text-slate-400">{WORDS.gone}</span>}
            </button>
          )}
        />
        {apps.length === 0 && <p className={hintCls}>{WORDS.noApps}</p>}
      </div>

      <div>
        <span className={labelCls}>{WORDS.models}</span>
        <p className={hintCls}>{WORDS.modelsHint}</p>
        <div className="mt-1.5 flex flex-wrap gap-1.5">
          {macModels && modelRows(macModels.map((o) => o.id), values.models).map((row) => (
            <button
              key={row.id}
              type="button"
              data-model={row.id}
              aria-pressed={row.on}
              onClick={() => onChange({ models: modelsAfterToggle(values.models, row.id) })}
              className={chipCls(row.on)}
            >
              {row.on ? '✓ ' : ''}{modelLabel(row.id)}
              {row.gone && <span className="ml-1 text-slate-400">{WORDS.gone}</span>}
            </button>
          ))}
        </div>
        {values.models.length === 0 && (
          <>
            {!shared && <p className="text-[11px] text-slate-500 dark:text-slate-400 mt-1.5">{WORDS.noModel}</p>}
            {shared && <p className={hintCls} data-testid="shared-no-model">{NO_SHARED_MODEL}</p>}
          </>
        )}
      </div>

      <LimitField limit={values.daily_tokens} used={used} onCommit={(limit) => onChange({ daily_tokens: limit })} />
    </>
  );
};

/** The daily limit: typed, and sent when the field is left or Enter is pressed. */
const LimitField: React.FC<{
  limit: number | null | undefined;
  used?: number;
  onCommit: (limit: number | null) => void;
}> = ({ limit, used, onCommit }) => {
  const [text, setText] = React.useState(limitText(limit));
  const [bad, setBad] = React.useState(false);
  // What the engine says wins whenever it changes (a save, another change).
  React.useEffect(() => {
    setText(limitText(limit));
    setBad(false);
  }, [limit]);

  const commit = () => {
    const read = limitFromText(text);
    if ('bad' in read) return setBad(true);
    setBad(false);
    if (read.limit !== (limit ?? null)) onCommit(read.limit);
  };
  return (
    <div>
      <span className={labelCls}>{WORDS.limit}</span>
      <div className="mt-1 flex items-center gap-2">
        <input
          aria-label={WORDS.limit}
          inputMode="numeric"
          className={`${inputCls} !w-40`}
          value={text}
          placeholder={WORDS.limitPlaceholder}
          onChange={(e) => setText(e.target.value)}
          onBlur={commit}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing || e.keyCode === 229) return;
            if (e.key === 'Enter') commit();
          }}
        />
        <span className="text-[11px] text-slate-500 dark:text-slate-400">{WORDS.tokensADay}</span>
      </div>
      {bad && <p className="text-[11px] text-red-500 mt-1">{WORDS.badNumber}</p>}
      {used !== undefined && <p className={hintCls} data-testid="used-today">{usedLine(used, limit)}</p>}
    </div>
  );
};

/** A checklist of skills: the ones with an app page first, the others folded under More (closed).
 *  With `filterable`, a list longer than six skills gets a box that narrows it by label or id. */
export const GroupedApps: React.FC<{
  rows: AppRow[];
  lead?: React.ReactNode;
  chip: (row: AppRow) => React.ReactNode;
  filterable?: boolean;
}> = ({ rows, lead, chip, filterable }) => {
  const { apps, others } = splitApps(rows);
  const [query, setQuery] = React.useState('');
  const offersFilter = filterable === true && apps.length + others.length > APP_FILTER_OVER;
  const needle = offersFilter ? query.trim().toLowerCase() : '';
  const keep = (row: AppRow) => !needle || row.label.toLowerCase().includes(needle) || row.name.toLowerCase().includes(needle);
  const shownApps = apps.filter(keep);
  const shownOthers = others.filter(keep);
  const noMatch = needle !== '' && shownApps.length === 0 && shownOthers.length === 0;
  return (
    <>
      {offersFilter && (
        <input
          type="search"
          aria-label={APP_FILTER_LABEL}
          placeholder={APP_FILTER_PLACEHOLDER}
          className={`${inputCls} !w-56 mt-1.5`}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
      )}
      <div className="mt-1 flex flex-wrap gap-1.5">{lead}{shownApps.map(chip)}</div>
      {noMatch && <p className={hintCls} data-testid="apps-no-match">{APP_FILTER_NONE}</p>}
      {shownOthers.length > 0 && (
        <details className="mt-3" data-testid="more-skills" open={needle !== ''}>
          <summary className={`${labelCls} cursor-pointer select-none`}>{WORDS.more}</summary>
          <div className="mt-1 flex flex-wrap gap-1.5">{shownOthers.map(chip)}</div>
        </details>
      )}
    </>
  );
};
