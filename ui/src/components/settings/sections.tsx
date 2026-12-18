import { useState, type ReactNode } from 'react';
import type { AppConfig } from '../../types';
import type { SettingsSectionId, SettingsRequirements } from '../../lib/settingsSections.mts';
import type { useAutoSaveConfig } from '../../pages/Settings/useAutoSaveConfig';
import { useSessionStore } from '../../stores/sessionStore';
import { GeneralTab } from '../GeneralTab';
import { AgentsPage } from '../AgentsPage';
import { ModelsTab } from '../ModelsTab';
import { SessionTab } from '../SessionTab';
import { SkillsTab } from '../SkillsTab';
import { ToolsTab } from '../ToolsTab';
import { MissionPage } from '../MissionPage';
import { PeopleTab } from '../PeopleTab';
import { OpenLanCard } from '../OpenLanCard';
import { PhoneTab } from '../PhoneTab';
import { RoomTab } from '../RoomTab';
import type { WallTarget } from '../memory/boardLanes.mts';
import { MemoryTab } from '../memory/MemoryTab';
import { StoragePage } from '../StoragePage';
import { AccountSection } from './AccountSection';
import { DesktopSection } from './DesktopSection';

type ConfigSave = ReturnType<typeof useAutoSaveConfig>;
type SectionProps = {
  initialDevices?: boolean;
  save: ConfigSave;
  projectRoot: string;
  requirements: SettingsRequirements;
  canOpenRun: boolean;
  /** Set when the home card sent the person to the task wall. */
  wall?: WallTarget;
};

function Scroll({ children, wide = false }: { children: ReactNode; wide?: boolean }) {
  return <div className="h-full overflow-y-auto p-3 md:p-6">
    <div className={`${wide ? 'max-w-6xl' : 'max-w-4xl'} mx-auto`}>{children}</div>
  </div>;
}

function configSection(render: (props: SectionProps, config: AppConfig) => ReactNode) {
  return (props: SectionProps) => {
    const { config, error } = props.save;
    if (config) return render(props, config);
    return <div className="flex h-full items-center justify-center text-slate-500">
      {error ? <p className="text-red-500">{error}</p> : <p>Loading config...</p>}
    </div>;
  };
}

function MembersAndDevices({ save, initialDevices, children }: SectionProps & { children: ReactNode }) {
  const [devices, setDevices] = useState(!!initialDevices);
  return <Scroll>
    <div className="mb-5 flex gap-1 rounded-xl bg-slate-200/60 p-1 dark:bg-white/5">
      {['Members & roles', 'Devices'].map((label, index) => (
        <button type="button" key={label} aria-pressed={devices === !!index}
          className="flex-1 rounded-lg px-3 py-2 text-sm font-medium aria-pressed:bg-white aria-pressed:shadow-sm dark:aria-pressed:bg-white/10"
          onClick={() => setDevices(!!index)}>{label}</button>
      ))}
    </div>
    {devices ? <div className="space-y-6">
      {save.config ? <PhoneTab config={save.config} onChange={save.setConfig} /> :
        <p role="status">{save.error || 'Loading config...'}</p>}
      <OpenLanCard />
    </div> : children}
  </Scroll>;
}

const sections = {
  general: configSection(({ save }, config) => <Scroll><GeneralTab config={config} onChange={save.setConfig} /></Scroll>),
  agents: configSection(({ save, projectRoot }, config) => <Scroll><AgentsPage config={config} onChange={save.setConfig} projectRoot={projectRoot} reload={save.reload} /></Scroll>),
  models: configSection(({ save }) => <Scroll><ModelsTab reload={save.reload} /></Scroll>),
  session: configSection(({ save }, config) => <Scroll><SessionTab config={config} onChange={save.setConfig} /></Scroll>),
  skills: ({ projectRoot }) => <div className="h-full overflow-y-auto px-3 md:px-6 py-4 md:py-5"><div className="max-w-6xl mx-auto h-full"><SkillsTab projectRoot={projectRoot} /></div></div>,
  tools: () => <Scroll><ToolsTab /></Scroll>,
  mission: ({ projectRoot }) => <MissionPage projectRoot={projectRoot} />,
  people: (props) => <MembersAndDevices {...props}><PeopleTab /></MembersAndDevices>,
  room: () => <div className="h-full overflow-y-auto p-3 md:p-5"><RoomTab /></div>,
  memory: ({ canOpenRun, wall }) => <Scroll wide><MemoryTab canOpenRun={canOpenRun} wall={wall} /></Scroll>,
  storage: () => <StoragePage />,
  account: () => <Scroll><AccountSection /></Scroll>,
  desktop: ({ requirements }) => <Scroll><DesktopSection companion={requirements.companion} /></Scroll>,
} satisfies Record<SettingsSectionId, (props: SectionProps) => ReactNode>;

export function SettingsSectionBody({ id, ...props }: Omit<SectionProps, 'projectRoot'> & { id: SettingsSectionId }) {
  const projectRoot = useSessionStore((s) => s.selectedProjectRoot);
  const Section = sections[id];
  return <Section {...props} projectRoot={projectRoot} />;
}
