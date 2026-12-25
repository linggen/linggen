/** An app as a list names it: what its SKILL.md declares under `app`. */
type Named = { name: string; app?: { title?: string | null; titles?: Record<string, string> } | null };

/** The page's language, as `i18n.ts` set it on the document at start. */
const pageLanguage = (): string => globalThis.document?.documentElement.lang ?? '';

/** The launcher's name for an app: what its SKILL.md declares for the page's
 *  language (`app.titles`), else its `app.title`, else the skill's own name.
 *  The engine and the page name no app (skill-spec § App skills). */
export const appLabel = (s: Named, lang: string = pageLanguage()): string =>
  s.app?.titles?.[lang]?.trim() || s.app?.title?.trim() || s.name;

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

type AppLike = Named & { app?: { launcher?: string; list?: boolean } | null };

/** The web apps in the launcher's order: the tab bar's list, and the one the
 *  welcome card's pills are drawn from. */
export function launcherApps<T extends AppLike>(skills: T[]): T[] {
  return skills.filter((s) => s.app?.launcher === 'web')
    .sort((a, b) => orderIndex(a.name) - orderIndex(b.name) || appLabel(a).localeCompare(appLabel(b)));
}
