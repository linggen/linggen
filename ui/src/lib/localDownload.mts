/**
 * A local model chosen in Settings → Models → Default model: the confirm panel
 * before anything is saved, and the row's progress after. The engine decides
 * every fact (runtime.rs `LaneView`: the lane's needs, this Mac's memory and
 * free disk, the gate's reason, the fetch); this file only puts them into the
 * page's words. models/LocalDownload.tsx draws it; ui/tests/localDownload.test.mts
 * holds it.
 */
import type { UseOption, UseRow, Uses } from './modelUses';
import { W, say } from './modelsWords.mts';
import { pullLine } from './providers.mts';

/** What the row shows for a local option: before saving, or while and after it is fetched. */
export type LocalStep = {
  option: UseOption;
  show: 'confirm' | 'refused' | 'progress' | 'failed';
  /** The person picked it just now and nothing is saved: 取消 closes the panel. */
  cancellable: boolean;
};

/**
 * The step of `row`: the option picked just now (`picked`, nothing saved yet), else the saved choice when it is a
 * local model not yet on this Mac. A running fetch shows its progress; a lane the gate refuses shows why; a failed
 * fetch shows why and Retry; otherwise the confirm panel, which is how a saved choice whose fetch stopped (an engine
 * restart) is started again.
 */
export function localStep(row: UseRow, picked: string | null): LocalStep | null {
  const pick = picked ? row.options.find((o) => o.id === picked && o.lane) : undefined;
  const option = pick ?? row.options.find((o) => o.id === row.choice && o.lane);
  const lane = option?.lane;
  if (!option || !lane) return null;
  const cancellable = !!pick && pick.id !== row.choice;
  if (lane.fetch && lane.fetch.state !== 'failed') return { option, show: 'progress', cancellable: false };
  if (lane.refused) return { option, show: 'refused', cancellable };
  if (lane.fetch?.state === 'failed') return { option, show: 'failed', cancellable };
  return { option, show: 'confirm', cancellable };
}

export type Confirm = {
  /** The question, or the refusal's lead; `reason` is the gate's own words, its own text node (strings-zh). */
  title: string;
  reason: string | null;
  needs: string;
  has: string;
  /** Only an admitted lane offers 开始下载. */
  canStart: boolean;
};

/** The confirm panel of a local option: the model and its download size, its needs, this Mac, and the gate's verdict. */
export function confirmPanel(option: UseOption): Confirm | null {
  const lane = option.lane;
  if (!lane) return null;
  const size = option.source.size_gb == null ? '…' : say(W.gb, { n: option.source.size_gb });
  const refused = lane.refused ?? null;
  return {
    title: refused ? say(W.localRefused, { model: option.name }) : say(W.localAsk, { model: option.name, size }),
    reason: refused,
    needs: say(W.localNeeds, { memory: lane.needs_memory_gb, disk: lane.needs_disk_gb }),
    has: lane.disk_free_gb == null
      ? say(W.localHasMemory, { memory: lane.memory_gb })
      : say(W.localHas, { memory: lane.memory_gb, disk: lane.disk_free_gb }),
    canStart: !refused,
  };
}

export type Progress =
  | { kind: 'waiting'; line: string }
  /** `percent`: null until bytes are known (a venv's packages have none) — the bar then only pulses. A retry is a
   *  page word (`retrying`, put into the person's language) with the fetch's own sentence as its detail (`note`). */
  | { kind: 'downloading'; percent: number | null; line: string; retrying: string | null; note: string | null }
  /** `line` is the page's word; `reason` the fetch's own sentence, shown after it as the detail. */
  | { kind: 'failed'; line: string; reason: string };

/** The bar and its line, from the fetch the engine reports in `/api/uses` (runtime.rs `LaneFetch`). */
export function progressOf(option: UseOption): Progress | null {
  const fetch = option.lane?.fetch;
  if (!fetch) return null;
  if (fetch.state === 'waiting') return { kind: 'waiting', line: W.waitingForSlot };
  if (fetch.state === 'failed') return { kind: 'failed', line: W.downloadStopped, reason: fetch.reason };
  const total = fetch.total_bytes ?? 0;
  const known = total > 0 && fetch.done_bytes != null;
  const done = Math.min(fetch.done_bytes ?? 0, total);
  return {
    kind: 'downloading',
    percent: known ? Math.floor((done / total) * 100) : null,
    line: known ? say(W.downloading, { model: option.name, progress: pullLine(done, total) }) : say(W.preparingModel, { model: option.name }),
    retrying: fetch.note ? W.downloadRetrying : null,
    note: fetch.note ?? null,
  };
}

/** Is a local fetch waiting or running? The Models page reads `/api/uses` again every 2 s while one is. */
export function fetchRunning(uses: Uses | null): boolean {
  if (!uses) return false;
  return [uses.speak, uses.draw].some((row) => row.options.some((o) => o.lane?.fetch && o.lane.fetch.state !== 'failed'));
}
