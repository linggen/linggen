import { rolePreview } from '../lib/people.mts';
import React from 'react';
import { User } from 'lucide-react';
import { ApiError, apiErrorMessage } from '../lib/api';
import { peopleApi, usesApi } from '../lib/endpoints';
import {
  WORDS, appChoices, appRows, personTitle, personRole, replyRoles, roleUnknown, rolesSupported, settingsOfRole,
  arrivalLine, deviceLabel,
  type AppChoice, type PeopleReply, type Person, type PersonPatch, type Role,
} from '../lib/people.mts';
import { useServerStore } from '../stores/serverStore';
import type { UseOption } from '../lib/modelUses';
import { W } from '../lib/modelsWords.mts';
import { nativeModelLabel } from './models/UseOptionLabel';
import { Section, sectionCls } from './settings/kit';
import { SettingsFields, labelCls } from './RoleFields';
import { RoleSelect } from './RoleSelect';
import { RolesPanel } from './RoleEditor';

const POLL_MS = 5000;
const OWNER_KEY = 'owner';
const ROLE_KEY = 'role';

/** The household as the engine answers it, kept current; `save` sends one change and shows what the engine then says. */
function usePeople() {
  const [reply, setReply] = React.useState<PeopleReply | null>(null);
  const [busy, setBusy] = React.useState<ReadonlySet<string>>(new Set());
  const [refused, setRefused] = React.useState(false);
  const [error, setError] = React.useState<string | null>(null);

  // Replies can land out of order (the poll, a save's refresh): only the latest ask is shown.
  const asked = React.useRef(0);
  const refresh = React.useCallback(async () => {
    const mine = ++asked.current;
    try {
      const next = await peopleApi.list();
      if (mine !== asked.current) return;
      setReply(next);
      setRefused(false);
    } catch (e) {
      // Below admin the engine refuses the list: the page is not at this Mac.
      if (e instanceof ApiError && e.status === 403) setRefused(true);
    }
  }, []);

  React.useEffect(() => {
    refresh();
    const t = setInterval(refresh, POLL_MS);
    return () => clearInterval(t);
  }, [refresh]);

  const save = React.useCallback(async (key: string, change: () => Promise<unknown>) => {
    setBusy((now) => new Set(now).add(key));
    setError(null);
    try {
      await change();
      return true;
    } catch (e) {
      if (e instanceof ApiError && e.status === 403) setRefused(true);
      else setError(apiErrorMessage(e));
      return false;
    } finally {
      await refresh();
      setBusy((now) => {
        const next = new Set(now);
        next.delete(key);
        return next;
      });
    }
  }, [refresh]);

  return { reply, busy, refused, error, save };
}

/** This Mac's chat models as the Models page lists them (`GET /api/uses`): the readable name and its source.
 *  Null until the engine has answered. Read again when the Mac's model list changes. */
function useMacModels(): UseOption[] | null {
  const [options, setOptions] = React.useState<UseOption[] | null>(null);
  const changed = useServerStore((s) => s.models.map((m) => m.id).join());
  React.useEffect(() => {
    let live = true;
    usesApi.list().then((uses) => { if (live) setOptions(uses.chat.options); }).catch(() => {});
    return () => { live = false; };
  }, [changed]);
  return options;
}

/** A model chip's words: its readable name and source, as the Models page says them. A model
 *  this Mac no longer has has no name to give — never its internal id. */
function modelLabel(id: string, options: readonly UseOption[] | null): string {
  const option = options?.find((o) => o.id === id);
  return option ? nativeModelLabel(option) : W.modelMissing;
}

const busyKeyOf = (busy: ReadonlySet<string>) => (key: string) => busy.has(key);

export const PeopleTab: React.FC = () => {
  const { reply, busy, refused, error, save } = usePeople();
  const macModels = useMacModels();
  const skills = useServerStore((s) => s.skills);
  const busyKey = busyKeyOf(busy);

  if (refused || (reply && !reply.at_this_mac)) {
    return <Section title={WORDS.title}><p className="text-xs text-slate-500 dark:text-slate-400">{WORDS.notHere}</p></Section>;
  }
  if (!reply) {
    return <Section title={WORDS.title}><p className="text-xs text-slate-400">{WORDS.loading}</p></Section>;
  }

  const mineOnly = reply.owner.mine_only;
  const apps = appChoices(reply.apps, skills);
  const roles = replyRoles(reply);
  const withRoles = rolesSupported(reply);
  const label = (id: string) => modelLabel(id, macModels);
  const setPerson = (person: Person, patch: PersonPatch) => save(person.id, () => peopleApi.set(person.id, patch));
  const setRoleOf = (person: Person, roleId: string) => save(person.id, () => peopleApi.setRole(person.id, roleId));
  return (
    <div className="space-y-6">
      <Section title={WORDS.title} desc={WORDS.intro}>
        {error && <p role="alert" className="text-xs text-red-500">{error}</p>}
        {reply.people.length === 0 && <p className="text-xs text-slate-500 dark:text-slate-400">{WORDS.none}</p>}
      </Section>
      {withRoles && (
        <RolesPanel
          roles={roles}
          people={reply.people}
          apps={apps}
          mineOnly={mineOnly}
          macModels={macModels}
          modelLabel={label}
          busyKey={key => busyKey(`${ROLE_KEY}:${key}`)}
          onSave={(key, role, expected) => save(`${ROLE_KEY}:${key}`, () => peopleApi.saveRole(role, expected))}
          onDelete={(key, id, expected) => save(`${ROLE_KEY}:${key}`, () => peopleApi.deleteRole(id, expected))}
        />
      )}
      {reply.people.map((person) => (
        <PersonCard
          key={person.id}
          person={person}
          title={personTitle(person, reply.people)}
          apps={apps}
          mineOnly={mineOnly}
          macModels={macModels}
          roles={withRoles ? roles : null}
          busy={busy.has(person.id)}
          onRoleChange={(roleId) => setRoleOf(person, roleId)}
          onChange={(patch) => setPerson(person, patch)}
        />
      ))}
      <OwnerSide apps={apps} mineOnly={mineOnly} busy={busy.has(OWNER_KEY)}
        onChange={(next) => save(OWNER_KEY, () => peopleApi.keepForOwner(next))} />
    </div>
  );
};

const PersonCard: React.FC<{
  person: Person;
  title: string;
  apps: AppChoice[];
  mineOnly: string[];
  macModels: UseOption[] | null;
  /** The roles this engine offers; null when it knows none (an older engine). */
  roles: readonly Role[] | null;
  busy: boolean;
  onRoleChange: (roleId: string) => void;
  onChange: (patch: PersonPatch) => void;
}> = ({ person, title, apps, mineOnly, macModels, roles, busy, onRoleChange, onChange }) => {
  const { settings } = person;
  const arrival = arrivalLine(settings.arrival);
  const role = roles ? personRole(person, roles) : null;
  const unknown = roles ? roleUnknown(person, roles) : false;
  // A role replaces legacy individual settings.
  const byRole = roles !== null && person.role_id != null;
  const shown = role ? settingsOfRole(role) : { level: person.level, apps: settings.apps ?? null, models: settings.models, daily_tokens: settings.daily_tokens ?? null };
  return (
    <section className={sectionCls} data-testid="person" data-person={person.id}>
      <div className="flex items-center gap-2">
        <User size={16} className="text-slate-400 shrink-0" />
        <h3 className="text-sm font-semibold text-slate-800 dark:text-slate-200">{title}</h3>
      </div>
      <ul className="mt-1 ml-6 text-[11px] text-slate-400">
        {person.devices.map(d => {
          const preview = role && rolePreview(role, d, apps.filter(a => !mineOnly.includes(a.name)).map(a => a.name));
          return <li key={d.id} className="flex flex-wrap items-center gap-2">
            {deviceLabel(d)}
            {preview && <span className="font-medium">
              {preview.mode === 'auto' ? WORDS.modeAuto : WORDS.modeAsk}
              {' · '}{WORDS.maximumMode} {preview.maximum === 'auto' ? WORDS.modeAuto : WORDS.modeAsk}
            </span>}
          </li>;
        })}
      </ul>
      {arrival && (
        <p className="mt-3 flex items-center gap-2 text-xs text-amber-700 dark:text-amber-400" data-testid="arrival">
          <span>{arrival}</span>
          <button className="underline" onClick={() => onChange({ arrival: null })}>{WORDS.dismiss}</button>
        </p>
      )}
      {roles !== null && (
        <fieldset disabled={busy} className="mt-4 disabled:opacity-70">
          <RoleSelect
            personId={person.id}
            roleId={person.role_id ?? null}
            roles={roles}
            unknown={unknown}
            onAssign={onRoleChange}
          />
        </fieldset>
      )}
      {byRole && (
        <p className={`${labelCls} mt-4`} data-testid="set-by-role">{WORDS.setByRole}</p>
      )}

      {(role || !byRole) && (
        <fieldset disabled={busy || byRole} className="mt-4 space-y-5 min-w-0 disabled:opacity-70">
          <SettingsFields
            values={shown}
            onChange={onChange}
            apps={apps}
            mineOnly={mineOnly}
            macModels={macModels}
            modelLabel={(id) => modelLabel(id, macModels)}
            used={person.used_today}
          />
        </fieldset>
      )}
    </section>
  );
};

/** The apps no one else uses — one list, for everyone. */
const OwnerSide: React.FC<{
  apps: AppChoice[];
  mineOnly: string[];
  busy: boolean;
  onChange: (next: string[]) => void;
}> = ({ apps, mineOnly, busy, onChange }) => {
  const rows = appRows(apps, [], mineOnly);
  return (
    <Section title={WORDS.mineOnly} desc={WORDS.mineOnlyHint}>
      <div data-testid="mine-only">
        <div className="flex flex-wrap gap-1.5">
          {rows.map((row) => (
            <button
              key={row.name}
              data-app={row.name}
              aria-pressed={row.on}
              disabled={busy}
              onClick={() => onChange(row.on ? mineOnly.filter((n) => n !== row.name) : [...mineOnly, row.name])}
              className={`px-2 py-1 rounded-md text-[11px] font-medium border transition-colors ${
                row.on
                  ? 'bg-blue-600/10 border-blue-500/40 text-blue-600 dark:text-blue-400'
                  : 'border-slate-200 dark:border-white/10 text-slate-500 hover:border-slate-300 dark:hover:border-white/20'
              }`}
            >
              {row.on ? '✓ ' : ''}{row.label}
              {row.gone && <span className="ml-1 text-slate-400">{WORDS.gone}</span>}
            </button>
          ))}
        </div>
      </div>
      {apps.length === 0 && mineOnly.length === 0 && <p className="text-[11px] text-slate-400 mt-1">{WORDS.noApps}</p>}
    </Section>
  );
};
