/** The launcher's name for an app: what its SKILL.md `app.title` declares,
 *  else the skill's own name. The engine names no app (skill-spec § App skills). */
export const appLabel = (s: { name: string; app?: { title?: string } | null }): string =>
  s.app?.title?.trim() || s.name;

/** Whether the launcher lists an app: `list: false` in its SKILL.md keeps an
 *  unfinished app out of the sidebar's tab bar and out of the People page.
 *  The one rule both read; a skill with no app page is never hidden by it. */
export const appListed = (s: { app?: { list?: boolean } | null }): boolean => s.app?.list !== false;

/** Curated menu order — products first; anything else falls to the end
 *  alphabetically (by label) so new apps still appear deterministically. */
const PREFERRED_ORDER = ['cfo', 'apple-shifu', 'mac-shifu', 'sys-doctor', 'pulse', 'dj'];
const orderIndex = (name: string) => {
  const i = PREFERRED_ORDER.indexOf(name);
  return i === -1 ? Number.MAX_SAFE_INTEGER : i;
};

type AppLike = { name: string; app?: { title?: string; launcher?: string; list?: boolean } | null };

/** The web apps in the launcher's order: the tab bar's list, and the one the
 *  welcome card's pills are drawn from. */
export function launcherApps<T extends AppLike>(skills: T[]): T[] {
  return skills.filter((s) => s.app?.launcher === 'web')
    .sort((a, b) => orderIndex(a.name) - orderIndex(b.name) || appLabel(a).localeCompare(appLabel(b)));
}
