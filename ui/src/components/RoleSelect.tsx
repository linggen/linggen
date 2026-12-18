/** Assign a role by ID. Legacy individual settings are shown until the first assignment. */
import React from 'react';
import { WORDS, type Role } from '../lib/people.mts';
import { labelCls } from './RoleFields';
import { inputCls } from './settings/kit';

export const RoleSelect: React.FC<{
  personId: string;
  roleId: string | null;
  roles: readonly Role[];
  /** The engine's roles no longer hold the person's id: the page says so. */
  unknown: boolean;
  onAssign: (roleId: string) => void;
}> = ({ personId, roleId, roles, unknown, onAssign }) => (
  <div>
    <label className={labelCls} htmlFor={`role-${personId}`}>{WORDS.role}</label>
    <div className="mt-1">
      <select
        id={`role-${personId}`}
        data-testid="role-select"
        className={`${inputCls} !w-auto min-w-48`}
        value={roleId ?? ''}
        onChange={(e) => onAssign(e.target.value)}
      >
        <option value="" disabled>{WORDS.ownSettings}</option>
        {unknown && <option value={roleId ?? ''}>{WORDS.unknownRole}</option>}
        {roles.map((role) => <option key={role.id} value={role.id}>{role.name}</option>)}
      </select>
    </div>
    {unknown && <p className="text-[11px] text-amber-600 dark:text-amber-400 mt-1">{WORDS.roleMissing}</p>}
  </div>
);
