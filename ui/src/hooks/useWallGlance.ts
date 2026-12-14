import { useEffect, useState } from 'react';
import { useLocation } from 'react-router-dom';
import { MemoryError, memory } from '../components/memory/memoryApi.mts';
import { wallGlance, type Glance } from '../components/memory/boardLanes.mts';

/** How often the home card asks the store again while the page is in view. */
export const WALL_REFRESH_MS = 20_000;

/** The task wall's open tasks as the home card shows them: read when the card
 *  appears, when the page comes back into view, when the person returns from
 *  Settings (where the wall is worked), and every {@link WALL_REFRESH_MS} while
 *  it is in view. The grouping is boardLanes' own. A device memory forbids
 *  (`denied`) is not asked again. */
export function useWallGlance(): { glance: Glance | null; failed: boolean; denied: boolean } {
  const [glance, setGlance] = useState<Glance | null>(null);
  const [failed, setFailed] = useState(false);
  const [denied, setDenied] = useState(false);
  const inSettings = useLocation().pathname.startsWith('/settings');
  useEffect(() => {
    if (denied || inSettings) return;
    let live = true;
    const load = () => {
      memory.tasks()
        .then((open) => { if (live) { setGlance(wallGlance(open.tasks)); setFailed(false); } })
        .catch((e) => {
          if (!live) return;
          if (e instanceof MemoryError && e.forbidden) setDenied(true);
          else setFailed(true);
        });
    };
    const reload = () => { if (document.visibilityState === 'visible') load(); };
    load();
    const timer = setInterval(reload, WALL_REFRESH_MS);
    document.addEventListener('visibilitychange', reload);
    return () => { live = false; clearInterval(timer); document.removeEventListener('visibilitychange', reload); };
  }, [denied, inSettings]);
  return { glance, failed, denied };
}
