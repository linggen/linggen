import React from 'react';
import { InfoPanel } from '../../components/InfoPanel';
import { useSessionStore } from '../../stores/sessionStore';
import { useServerStore } from '../../stores/serverStore';
import { useOpenSettings } from '../../hooks/useOpenSettings';
import { recordSkillUsage } from '../../lib/skillUsage';
import type { SkillInfo } from '../../types';

/** Bare /info-panel route — for skill apps to iframe the models/skills
 *  sidebar alone. Transport is owned by the entry Root. */
export const BareInfoPanel: React.FC = () => {
  const projectRoot = useSessionStore((s) => s.selectedProjectRoot);
  const skills = useServerStore((s) => s.skills);
  const skillsLoaded = useServerStore((s) => s.skillsLoaded);
  const reloadingSkills = useServerStore((s) => s.reloadingSkills);
  const openSettings = useOpenSettings();
  const server = useServerStore.getState();

  const onClickSkill = (skill: SkillInfo) => {
    recordSkillUsage(skill.name);
  };

  return (
    <div className="h-screen w-screen overflow-y-auto bg-white dark:bg-[#0f0f0f] p-3 md:p-4 flex flex-col gap-3">
      <InfoPanel
        skills={skills}
        skillsLoaded={skillsLoaded}
        reloadingSkills={reloadingSkills}
        projectRoot={projectRoot}
        onReloadSkills={() => server.reloadSkills()}
        onOpenSettings={openSettings}
        onOpenWall={(wall) => openSettings('memory', wall)}
        onClickSkill={onClickSkill}
      />
    </div>
  );
};
