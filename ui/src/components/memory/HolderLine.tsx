import React from 'react';
import { holderAge, type Holder } from './boardLanes.mts';

/** One line on an active task: which session is working it and how long ago it
 *  last wrote; past a day, 「可能没人在做」 — so the person can move it back to
 *  to-do when that session has died. The wall's cards and the home card both
 *  draw it, from boardLanes' own words. */
export const HolderLine: React.FC<{ holder: Holder; className?: string }> = ({ holder, className = '' }) => {
  const { age, idle } = holderAge(holder);
  const who = [holder.program, holder.session].filter(Boolean).join(' · ');
  return (
    <p data-testid="holder-line" data-idle={idle || undefined} className={`text-[11.5px] text-slate-500 dark:text-slate-400 ${className}`}>
      <span data-no-i18n>{who}</span> · <span>{age}</span>
      {idle && <span className="text-red-600 dark:text-red-400" data-testid="holder-idle"> · <span>Maybe nobody is on it</span></span>}
    </p>
  );
};
