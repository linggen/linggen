/**
 * Task wall + Skills info panel — shared between desktop right sidebar and mobile drawer.
 */
import React from 'react';
import { RefreshCw, Settings, Zap } from 'lucide-react';
import { CollapsibleCard } from './CollapsibleCard';
import { SkillsCard } from './SkillsCard';
import { TaskWallCard } from './TaskWallCard';
import type { SkillInfo } from '../types';
import type { SettingsTab } from '../lib/settingsSections.mts';
import type { WallTarget } from './memory/boardLanes.mts';

export interface InfoPanelProps {
  skills: SkillInfo[];
  /** The skill list has arrived — until then its card shimmers and shows no count. */
  skillsLoaded: boolean;
  reloadingSkills: boolean;
  projectRoot: string;
  onReloadSkills: () => void;
  onOpenSettings: (tab: SettingsTab) => void;
  /** Open Settings → Memory → Task wall, at a lane or on a card. */
  onOpenWall: (target?: WallTarget) => void;
  onClickSkill: (skill: SkillInfo) => void;
}

export const InfoPanel: React.FC<InfoPanelProps> = ({
  skills, skillsLoaded, reloadingSkills,
  projectRoot, onReloadSkills,
  onOpenSettings, onOpenWall, onClickSkill,
}) => (
  <>
    <TaskWallCard onOpen={onOpenWall} />
    <CollapsibleCard title="SKILLS" icon={<Zap size={12} />} iconColor="text-amber-500" badge={skillsLoaded ? `${skills.length} loaded` : undefined} defaultOpen shareColumn
      headerAction={
        <div className="flex items-center gap-0.5">
          <button onClick={onReloadSkills} disabled={reloadingSkills}
            className="p-1 hover:bg-slate-100 dark:hover:bg-white/5 rounded transition-colors text-slate-400 hover:text-blue-500 disabled:opacity-50" title="Reload skills from disk">
            <RefreshCw size={12} className={reloadingSkills ? 'animate-spin' : ''} />
          </button>
          <button onClick={() => onOpenSettings('skills')}
            className="p-1 hover:bg-slate-100 dark:hover:bg-white/5 rounded transition-colors text-slate-400 hover:text-blue-500" title="Manage Skills">
            <Settings size={12} />
          </button>
        </div>
      }>
      <SkillsCard skills={skills} loaded={skillsLoaded} projectRoot={projectRoot} onClickSkill={onClickSkill} />
    </CollapsibleCard>
  </>
);
