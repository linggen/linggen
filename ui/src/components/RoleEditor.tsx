/**
 * Settings → People → Roles: the household's roles, each a set of settings a
 * person may be given. The panel lists them, starts a new one from a preset or
 * from nothing, edits one in place and deletes one nobody is given together.
 * A role's name is a label for the owner; what it allows is only its fields.
 */
import React from 'react';
import { Plus, Trash2 } from 'lucide-react';
import {
  LEVELS, MODES, ROLE_PRESETS, WORDS, canDeleteRole, emptyRole, modeLabel, normalizedRole, personTitle, roleHolders, roleNameOk,
  withDefaultMode, withMaximumMode,
  type AppChoice, type Person, type Role,
} from '../lib/people.mts';
import { SettingsFields, chipCls, labelCls, type SettingsValues } from './RoleFields';
import { Section, inputCls, sectionCls } from './settings/kit';
import type { UseOption } from '../lib/modelUses';

/** What the panel is doing: nothing, or editing a role (its id "" means it is new). */
type Editing = { role: Role } | null;

/** Who the role reaches today, said before a save since one change is everyone's. */
const FALLBACK = 'New members use this role. It cannot be deleted.';
const ROLE_HOLDERS_LABEL = 'Given to {names}. Saving changes their settings too.';

/** The roles list and its editor. `onSave` sends a whole role to the engine; `onDelete` removes one by id. */
export const RolesPanel: React.FC<{
  roles: readonly Role[];
  people: readonly Person[];
  apps: readonly AppChoice[];
  mineOnly: readonly string[];
  macModels: UseOption[] | null;
  modelLabel: (id: string) => string;
  busyKey: (key: string) => boolean;
  onSave: (key: string, role: Role, expected?: Role) => Promise<boolean>;
  onDelete: (key: string, id: string, expected: Role) => Promise<boolean>;
}> = ({ roles, people, apps, mineOnly, macModels, modelLabel, busyKey, onSave, onDelete }) => {
  const [editing, setEditing] = React.useState<Editing>(null);
  const presetKeys = new Set(roles.map(r => r.id));
  return (
    <Section title={WORDS.roles} desc={WORDS.rolesIntro}>
      {roles.length === 0 && <p className="text-xs text-slate-500 dark:text-slate-400">{WORDS.noRoles}</p>}
      <ul className="space-y-2" data-testid="roles-list">
        {roles.map((role) => (
          <li key={role.id} className="flex items-center gap-2">
            <span className="text-sm text-slate-800 dark:text-slate-200">{role.name}</span>
            <span className="text-[11px] text-slate-400">
              {LEVELS.find((l) => l.id === role.level)?.label ?? role.level} · {modeLabel(role.default_mode)}/{modeLabel(role.maximum_mode)}
              {roleHolders(role.id, people).length > 0 && ` · ${roleHolders(role.id, people).length}`}
            </span>
            <button
              type="button"
              className="ml-auto text-[11px] text-slate-500 underline"
              disabled={busyKey(role.id)}
              aria-expanded={editing?.role.id === role.id}
              onClick={() => setEditing(now => (now?.role.id === role.id ? null : { role }))}
            >
              {editing?.role.id === role.id ? WORDS.collapse : WORDS.edit}
            </button>
          </li>
        ))}
      </ul>

      <div className="mt-3 flex flex-wrap gap-1.5">
        <button
          type="button"
          className={chipCls(false)}
          disabled={busyKey('new')}
          aria-expanded={editing?.role.id === ''}
          onClick={() => setEditing(now => (now?.role.id === '' ? null : { role: emptyRole() }))}
        >
          <Plus size={11} className="inline mr-1" />{WORDS.newRole}
        </button>
        {ROLE_PRESETS.filter(p => !presetKeys.has(p.key)).map((preset) => (
          <button
            key={preset.key}
            type="button"
            data-preset={preset.key}
            className={chipCls(false)}
            disabled={roles.some(r => r.name.toLowerCase() === preset.role.name.toLowerCase()) || busyKey('new')}
            onClick={() => onSave('new', preset.role)}
          >
            {WORDS.presetAdd.replace('{name}', preset.label)}
          </button>
        ))}
      </div>

      {editing && (
        <RoleForm
          key={editing.role.id || 'new'}
          role={editing.role}
          people={people}
          apps={apps}
          mineOnly={mineOnly}
          macModels={macModels}
          modelLabel={modelLabel}
          busy={busyKey(editing.role.id || 'new')}
          onCancel={() => setEditing(null)}
          onSave={async role => {
            if (await onSave(role.id || 'new', normalizedRole(role), role.id ? editing.role : undefined)) setEditing(now => now === editing ? null : now);
          }}
          onDelete={async id => { if (await onDelete(id, id, editing.role)) setEditing(now => now === editing ? null : now); }}
        />
      )}
    </Section>
  );
};

const RoleForm: React.FC<{
  role: Role;
  people: readonly Person[];
  apps: readonly AppChoice[];
  mineOnly: readonly string[];
  macModels: UseOption[] | null;
  modelLabel: (id: string) => string;
  busy: boolean;
  onCancel: () => void;
  onSave: (role: Role) => void;
  onDelete: (id: string) => void;
}> = ({ role: given, people, apps, mineOnly, macModels, modelLabel, busy, onCancel, onSave, onDelete }) => {
  const [role, setRole] = React.useState<Role>(given);
  const set = (patch: Partial<Role>) => setRole((now) => ({ ...now, ...patch }));
  const setSettings = (patch: Partial<SettingsValues>) => setRole((now) => ({ ...now, ...patch }));
  const values: SettingsValues = {
    level: role.level, apps: role.apps, models: role.models, daily_tokens: role.daily_tokens,
  };
  const deletable = canDeleteRole(role, people);
  /** Who shares this role now: shown before a save, since a change to it reaches every one of them. */
  const holders = role.id === '' ? [] : roleHolders(role.id, people);
  return (
    <div className={`${sectionCls} mt-3`} data-testid="role-editor" data-role={role.id || 'new'}>
      <div>
        <label className={labelCls} htmlFor="role-name">{WORDS.name}</label>
        <input
          id="role-name"
          className={`${inputCls} mt-1`}
          value={role.name}
          onChange={(e) => set({ name: e.target.value })}
        />
      </div>
      <fieldset disabled={busy} className="mt-4 space-y-5 min-w-0 disabled:opacity-70">
        <ModeRow label={WORDS.defaultMode} mode={role.default_mode} maximum={role.maximum_mode} onPick={(m) => setRole((now) => withDefaultMode(now, m))} />
        <ModeRow label={WORDS.maximumMode} mode={role.maximum_mode} onPick={(m) => setRole((now) => withMaximumMode(now, m))} />
        <SettingsFields
          shared
          values={values}
          onChange={setSettings}
          apps={apps}
          mineOnly={mineOnly}
          macModels={macModels}
          modelLabel={modelLabel}
        />
      </fieldset>
      {holders.length > 0 && (
        <p className="text-[11px] text-slate-500 dark:text-slate-400 mt-4" data-testid="role-holders">
          {ROLE_HOLDERS_LABEL.replace('{names}', holders.map((p) => personTitle(p, people)).join(', '))}
        </p>
      )}
      <div className="mt-4 flex items-center gap-2">
        <button
          type="button"
          className={chipCls(true)}
          disabled={busy || !roleNameOk(role)}
          onClick={() => onSave(role)}
        >
          {WORDS.save}
        </button>
        <button type="button" className={chipCls(false)} disabled={busy} onClick={onCancel}>{WORDS.cancel}</button>
        {role.id !== '' && (
          <button
            type="button"
            className={`ml-auto ${chipCls(false)} inline-flex items-center gap-1`}
            disabled={busy || !deletable}
            title={deletable ? undefined : role.id === 'guest' ? FALLBACK : WORDS.roleHeld}
            onClick={() => { if (window.confirm('Delete this role?')) onDelete(role.id); }}
          >
            <Trash2 size={11} />{WORDS.delete}
          </button>
        )}
      </div>
      {role.id !== '' && !deletable && <p className="text-[11px] text-slate-400 mt-1">{role.id === 'guest' ? FALLBACK : WORDS.roleHeld}</p>}
    </div>
  );
};

/** One mode a role carries: Ask or Auto. */
const ModeRow: React.FC<{ label: string; mode: Role['default_mode']; maximum?: Role['maximum_mode']; onPick: (mode: Role['default_mode']) => void }> = ({ label, mode, maximum, onPick }) => (
  <div>
    <span className={labelCls}>{label}</span>
    <div className="mt-1 inline-flex rounded-md border border-slate-200 dark:border-white/10 overflow-hidden" role="group" aria-label={label}>
      {MODES.map((id) => (
        <button
          key={id}
          type="button"
          disabled={maximum === 'ask' && id === 'auto'}
          aria-pressed={mode === id}
          onClick={() => onPick(id)}
          className={`px-3 py-1 text-[11px] font-medium transition-colors disabled:opacity-40 ${
            mode === id ? 'bg-blue-600 text-white' : 'text-slate-500 hover:bg-slate-100 dark:hover:bg-white/10'
          }`}
        >
          {modeLabel(id)}
        </button>
      ))}
    </div>
  </div>
);
