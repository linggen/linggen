// node --test ui/tests/*.test.mts (Node strips the types).
// A local model chosen in Settings → Models: the confirm panel from an option the engine sent, no start button when
// the lane gate refuses, and the bar from the fetch the engine reports (lib/localDownload.mts).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { confirmPanel, fetchRunning, localStep, progressOf } from '../src/lib/localDownload.mts';
import type { LaneFetch, UseOption, UseRow, Uses } from '../src/lib/modelUses';
import { translateFrom } from '../src/lib/i18nMatch.mts';

const ZH: Record<string, string> = new Function(
  readFileSync(new URL('../src/lib/strings-zh.ts', import.meta.url), 'utf8').replace(/^export const ZH[^=]*=/m, 'return '),
)();

// The Qwen voice as `/api/uses` sends it on a 32 GB Mac with 120 GB free (src/server/api/uses.rs `OptionRow::lane`).
const qwen = (lane: Partial<NonNullable<UseOption['lane']>> = {}, state: UseOption['state'] = 'download'): UseOption => ({
  id: 'qwen', name: 'Qwen3-TTS 0.6B', state, model_id: 'mlx-community/Qwen3-TTS-12Hz-0.6B-CustomVoice-bf16',
  source: { way: 'local', size_gb: 2.5, free: true },
  lane: { needs_memory_gb: 16, needs_disk_gb: 6, memory_gb: 32, disk_free_gb: 120, ...lane },
});
const cloud: UseOption = { id: 'linggen-cloud', name: 'cloud', state: 'ready', source: { way: 'account', provider: 'Linggen Cloud' } };
const speak = (option: UseOption, choice: string | null = null): UseRow => ({ choice, effective: 'linggen-cloud', options: [cloud, option] });

test('(a) the confirm panel says the model, its download, its needs and this Mac', () => {
  const panel = confirmPanel(qwen());
  assert.deepEqual(panel, {
    title: 'Download Qwen3-TTS 0.6B (2.5 GB) to this Mac?',
    reason: null,
    needs: 'Needs 16 GB memory and 6 GB free disk.',
    has: 'This Mac: 32 GB memory, 120 GB free.',
    canStart: true,
  });
  assert.equal(translateFrom(ZH, panel!.title), '把 Qwen3-TTS 0.6B（2.5 GB）下载到这台 Mac？');
  assert.equal(translateFrom(ZH, panel!.needs), '需要 16 GB 内存和 6 GB 可用磁盘。');
  assert.equal(translateFrom(ZH, panel!.has), '这台 Mac：32 GB 内存，120 GB 可用。');
  // Free disk the engine could not read is left out, not made up.
  assert.equal(confirmPanel(qwen({ disk_free_gb: null }))!.has, 'This Mac: 32 GB memory.');
  // Picking it opens the panel and saves nothing; 取消 is offered.
  assert.deepEqual(localStep(speak(qwen()), 'qwen'), { option: qwen(), show: 'confirm', cancellable: true });
  assert.equal(localStep(speak(qwen()), null), null, 'nothing picked, nothing chosen: no panel');
  // A ready option carries no lane: it switches at once, as before.
  const ready: UseOption = { ...qwen(), state: 'ready', lane: undefined };
  assert.equal(localStep(speak(ready), 'qwen'), null);
  assert.equal(confirmPanel(ready), null);
});

test('(b) a lane the gate refuses says why and offers no start button', () => {
  const reason = 'needs 16 GB of memory, this Mac has 8 GB';
  const small = qwen({ memory_gb: 8, refused: reason }, 'unavailable');
  const panel = confirmPanel(small)!;
  assert.equal(panel.canStart, false);
  assert.equal(panel.reason, reason);
  assert.equal(panel.title, 'This Mac can’t run Qwen3-TTS 0.6B:');
  assert.equal(localStep(speak(small), 'qwen')!.show, 'refused');
  // The gate's words read in Chinese (runtime.rs `gate`).
  assert.equal(translateFrom(ZH, panel.title), '这台 Mac 运行不了 Qwen3-TTS 0.6B：');
  assert.equal(translateFrom(ZH, reason), '需要 16 GB 内存，这台 Mac 只有 8 GB');
  assert.equal(translateFrom(ZH, 'needs 6 GB free on disk, 2 GB free now'), '需要 6 GB 可用磁盘，现在只有 2 GB');
  assert.equal(translateFrom(ZH, 'needs an Apple Silicon Mac'), '需要 Apple 芯片的 Mac');
});

const fetching = (fetch: LaneFetch) => qwen({ fetch });

test('(c) the bar comes from the fetch the engine reports', () => {
  const gb = 1e9;
  // The Hub's total for the voice (2,498,419,405 bytes) reads as the panel's 2.5 GB: one figure.
  const half = progressOf(fetching({ state: 'downloading', done_bytes: 1249209702, total_bytes: 2498419405 }));
  assert.deepEqual(half, { kind: 'downloading', percent: 49, line: 'Downloading Qwen3-TTS 0.6B… 49% · 1.2 GB / 2.5 GB', retrying: null, note: null });
  assert.equal(translateFrom(ZH, half!.line), '正在下载 Qwen3-TTS 0.6B… 49% · 1.2 GB / 2.5 GB');
  assert.ok(half!.line.endsWith(`/ ${confirmPanel(qwen())!.title.match(/\((.+?)\)/)![1]}`), 'the bar names the panel\'s size');
  // Before any byte is known (its packages first), the bar only pulses.
  const early = progressOf(fetching({ state: 'downloading' }));
  assert.deepEqual(early, { kind: 'downloading', percent: null, line: 'Preparing Qwen3-TTS 0.6B…', retrying: null, note: null });
  // More on disk than the Hub's total never reads past 100%.
  assert.equal((progressOf(fetching({ state: 'downloading', done_bytes: 3 * gb, total_bytes: 2.8 * gb })) as { percent: number }).percent, 100);
  // A retry is said in the page's words (Chinese on a Chinese page), the fetch's sentence after it as the detail.
  const note = 'Still fetching her voice model: the Hub is busy. Trying again (2 of 5).';
  const retry = progressOf(fetching({ state: 'downloading', done_bytes: 0, total_bytes: gb, note })) as { retrying: string; note: string };
  assert.equal(retry.note, note);
  assert.equal(translateFrom(ZH, retry.retrying), '下载遇到问题，正在重试。');
  // Waiting for the one download slot is said as such.
  assert.deepEqual(progressOf(fetching({ state: 'waiting' })), { kind: 'waiting', line: 'Waiting for another download to finish…' });
  // A failure says why; Retry is the row's.
  const reason = "Couldn't fetch her voice model: the connection dropped. Press Retry to try again.";
  assert.deepEqual(progressOf(fetching({ state: 'failed', reason })), { kind: 'failed', line: 'The download stopped.', reason });
  assert.equal(translateFrom(ZH, 'The download stopped.'), '下载中断了。');
  // The saved choice shows its fetch; a running one is not cancellable here.
  assert.deepEqual(localStep(speak(fetching({ state: 'waiting' }), 'qwen'), null)!.show, 'progress');
  assert.deepEqual(localStep(speak(fetching({ state: 'failed', reason }), 'qwen'), null)!.show, 'failed');
  // A saved choice with no fetch (the engine restarted mid-way) offers 开始下载 again.
  assert.deepEqual(localStep(speak(qwen(), 'qwen'), null), { option: qwen(), show: 'confirm', cancellable: false });
});

test('the page reads the defaults again only while a fetch waits or runs', () => {
  const row = (option: UseOption): UseRow => speak(option, 'qwen');
  const uses = (option: UseOption) => ({ speak: row(option), draw: { choice: null, effective: null, options: [] } }) as unknown as Uses;
  assert.equal(fetchRunning(uses(fetching({ state: 'downloading' }))), true);
  assert.equal(fetchRunning(uses(fetching({ state: 'waiting' }))), true);
  assert.equal(fetchRunning(uses(fetching({ state: 'failed', reason: 'x' }))), false);
  assert.equal(fetchRunning(uses(qwen())), false);
  assert.equal(fetchRunning(null), false);
});
