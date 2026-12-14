import { useEffect, useState } from 'react';
import { memory } from '../components/memory/memoryApi.mts';
import { wallGlance, type Glance } from '../components/memory/boardLanes.mts';

/** How often the home card asks the store again while the page is in view. */
export const WALL_REFRESH_MS = 20_000;

/** The task wall's open tasks as the home card shows them: read when the card
 *  appears, again when the page comes back into view, and every
 *  {@link WALL_REFRESH_MS} while it is. The grouping is boardLanes' own. */
export function useWallGlance(): { glance: Glance | null; failed: boolean } {
  const [glance, setGlance] = useState<Glance | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let live = true;
    const load = () => {
      memory.tasks()
        .then((open) => { if (live) { setGlance(wallGlance(open.tasks)); setFailed(false); } })
        .catch(() => { if (live) setFailed(true); });
    };
    const reload = () => { if (document.visibilityState === 'visible') load(); };
    load();
    const timer = setInterval(reload, WALL_REFRESH_MS);
    document.addEventListener('visibilitychange', reload);
    return () => { live = false; clearInterval(timer); document.removeEventListener('visibilitychange', reload); };
  }, []);
  return { glance, failed };
}
