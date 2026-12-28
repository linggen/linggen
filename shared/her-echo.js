// Whose voice the microphone hears while she speaks: hers, back through the speaker, or theirs. The Mac page's copy of the phone's
// lib/services/live/her_echo.dart (linggen-mobile), where the rule, its numbers and what was measured stand: change it there first.
// Both run tests/shared/her_echo_cases.json. Used by live-talk.js, in Chat and in Work.
import { SPEECH_RATE } from './hold-to-talk.js';
import { MIC_PIECE_MS, SOUND_LATE_MS, VOICE_RATE } from './live-wire.js';

const ECHO_IS_HERS = 0.35;
const ECHO_IS_THEIRS = 0.2;
const LATE_MOST_MS = 500;
const LONGEST_MS = 500;
const RUN_PIECES = LONGEST_MS / MIC_PIECE_MS;

// Whether a piece is voice, by the room's level (the phone's live_wire.dart `VoiceCheck`, floorLeast, voiceOverFloor, floorRise).
const FLOOR_LEAST = 0.0025;
const VOICE_OVER_FLOOR = 4;
const FLOOR_RISE = 1.05;
const SPEAKS_OVER_PIECES = 5;
const VOICE_GAP_PIECES = 2;

const levelOf = samples => Math.sqrt(samples.reduce((sum, v) => sum + v * v, 0) / (samples.length || 1));
const msOf = samples => samples.length / VOICE_RATE * 1000;

function samplesOf(pcm) {
  const view = ArrayBuffer.isView(pcm) ? new DataView(pcm.buffer, pcm.byteOffset, pcm.byteLength) : new DataView(pcm);
  return Float32Array.from({ length: view.byteLength >> 1 }, (_, i) => view.getInt16(2 * i, true) / 32768);
}

/** The sound the page plays of her: 24 kHz, on the talk's clock in ms. */
function herSound() {
  let pieces = [];
  return {
    plays(samples, at) { pieces.push({ at, samples }); },
    stops(at) {
      pieces = pieces.filter(p => p.at < at);
      const last = pieces.at(-1);
      if (last) last.samples = last.samples.subarray(0, Math.max(0, Math.round((at - last.at) * VOICE_RATE / 1000)));
    },
    forget() { pieces = []; },
    /** How much of `mic` (pieces in a row, the last of which came `now`) is her sound: 0 none, 1 all of it. */
    share(mic, now) {
      pieces = pieces.filter(p => p.at + msOf(p.samples) >= now - LONGEST_MS - 2 * LATE_MOST_MS);
      let x = Float64Array.from(mic.flatMap(piece => Array.from(piece)));
      const most = LONGEST_MS * SPEECH_RATE / 1000;
      if (x.length > most) x = x.subarray(x.length - most);
      return x.length < FRAME ? 0 : shareOf(x, newest(pieces, x.length + LATE_MOST_MS * SPEECH_RATE / 1000, now));
    },
  };
}

/** Her newest `n` samples up to `now`, at the microphone's rate (silence where nothing played). */
function newest(pieces, n, now) {
  const edge = 8;
  const from = now - n / SPEECH_RATE * 1000;
  const raw = new Float64Array(Math.floor(n * 3 / 2) + 2 * edge); // VOICE_RATE is three to two of SPEECH_RATE
  for (const p of pieces) {
    const start = Math.round((p.at - from) * VOICE_RATE / 1000) + edge;
    for (let i = Math.max(0, -start); i < p.samples.length && start + i < raw.length; i++) raw[start + i] = p.samples[i];
  }
  const out = new Float64Array(n);
  for (let i = 0; i < n; i++) {
    const taps = TAPS[i & 1];
    const first = Math.floor(i * 3 / 2) + edge - 5;
    for (let k = 0; k < taps.length; k++) out[i] += raw[first + k] * taps[k];
  }
  return out;
}
// Three samples become two: a low-pass for each of the two places a new sample falls.
const TAPS = [0, 0.5].map(at => {
  const taps = Array.from({ length: 12 }, (_, i) => {
    const d = i - 5 - at;
    return (d === 0 ? 1 : Math.sin(Math.PI * d * 2 / 3) / (Math.PI * d * 2 / 3)) * (0.5 + 0.5 * Math.cos(Math.PI * d / 7));
  });
  const sum = taps.reduce((a, b) => a + b);
  return taps.map(t => t / sum);
});

const FRAME = 1024;
const HOP = 256;
const LOW_HZ = 300;
const HIGH_HZ = 3600;
const HANN = Float64Array.from({ length: FRAME }, (_, i) => 0.5 - 0.5 * Math.cos(2 * Math.PI * i / FRAME));

/** First the delay at which `hers` (longer, both end together) fits `mic` best, by phase alone; there, the coherence of the two, each
 *  frequency counted by what the microphone has in it. */
function shareOf(mic, hers) {
  const n = mic.length;
  const reach = hers.length - n;
  let size = 1;
  while (size < hers.length) size <<= 1;
  const [x, xi, y, yi, g, gi] = Array.from({ length: 6 }, () => new Float64Array(size));
  x.set(mic);
  y.set(hers);
  fft(x, xi);
  fft(y, yi);
  for (let f = Math.floor(LOW_HZ * size / SPEECH_RATE); f < Math.floor(HIGH_HZ * size / SPEECH_RATE); f++) {
    const a = y[f] * x[f] + yi[f] * xi[f];
    const b = yi[f] * x[f] - y[f] * xi[f];
    const m = Math.hypot(a, b);
    if (m < 1e-9) continue;
    g[f] = g[size - f] = a / m;
    gi[f] = b / m;
    gi[size - f] = -b / m;
  }
  fft(gi, g); // real and imaginary changed over: the way back
  let at = 0;
  for (let k = 1; k <= reach; k++) if (Math.abs(g[k]) > Math.abs(g[at])) at = k;

  const [xx, yy, re, im] = Array.from({ length: 4 }, () => new Float64Array(FRAME / 2));
  for (let s = 0; s + FRAME <= n; s += HOP) {
    const [a, ai, b, bi] = Array.from({ length: 4 }, () => new Float64Array(FRAME));
    for (let i = 0; i < FRAME; i++) {
      a[i] = mic[s + i] * HANN[i];
      b[i] = hers[at + s + i] * HANN[i];
    }
    fft(a, ai);
    fft(b, bi);
    for (let f = 0; f < FRAME / 2; f++) {
      xx[f] += a[f] * a[f] + ai[f] * ai[f];
      yy[f] += b[f] * b[f] + bi[f] * bi[f];
      re[f] += a[f] * b[f] + ai[f] * bi[f];
      im[f] += ai[f] * b[f] - a[f] * bi[f];
    }
  }
  const chance = 1 / (1 + 1.9 * (n - FRAME) / FRAME); // few frames agree by chance: that much is taken off
  let hersIn = 0;
  let all = 0;
  for (let f = Math.floor(LOW_HZ * FRAME / SPEECH_RATE); f < Math.floor(HIGH_HZ * FRAME / SPEECH_RATE); f++) {
    all += xx[f];
    if (xx[f] < 1e-12 || yy[f] < 1e-9) continue;
    hersIn += xx[f] * Math.max(0, ((re[f] * re[f] + im[f] * im[f]) / (xx[f] * yy[f]) - chance) / (1 - chance));
  }
  return all < 1e-9 ? 0 : hersIn / all;
}

/** In place; the length is a power of 2. */
function fft(re, im) {
  const n = re.length;
  for (let i = 1, j = 0; i < n; i++) {
    let bit = n >> 1;
    for (; j & bit; bit >>= 1) j ^= bit;
    j ^= bit;
    if (i < j) { [re[i], re[j]] = [re[j], re[i]]; [im[i], im[j]] = [im[j], im[i]]; }
  }
  for (let half = 1; half < n; half <<= 1) {
    for (let k = 0; k < half; k++) {
      const c = Math.cos(Math.PI * k / half);
      const s = -Math.sin(Math.PI * k / half);
      for (let i = k; i < n; i += half << 1) {
        const j = i + half;
        const r = re[j] * c - im[j] * s;
        const m = re[j] * s + im[j] * c;
        re[j] = re[i] - r;
        im[j] = im[i] - m;
        re[i] += r;
        im[i] += m;
      }
    }
  }
}

/**
 * The microphone on its way to the service. A run of voice while her sound plays waits here until it is known whose it is, 300 to
 * 500 ms: theirs goes on as it was, hers as silence, so the service never takes her for them. A run of one or two pieces is asked about
 * once, when it is over. Everything else passes at once.
 */
export function createEchoGate() {
  const her = herSound();
  let run = [];
  let held = [];
  let voiced = 0;
  let gap = 0;
  let share = 0;
  let last = 0;
  let whose = null; // 'theirs' | 'hers', once known
  let floor = FLOOR_LEAST;
  let playEnd = 0;
  let heardThem = false;

  function judge(now) {
    const was = share;
    share = her.share(run, now);
    if (whose === 'hers') { if (share < ECHO_IS_THEIRS && was < ECHO_IS_THEIRS) whose = 'theirs'; return; }
    if (voiced >= SPEAKS_OVER_PIECES) whose = share < ECHO_IS_HERS ? 'theirs' : 'hers';
    else if (whose === null && share < ECHO_IS_THEIRS) whose = 'theirs';
  }
  function letGo() {
    const out = held.map(piece => whose === 'hers' ? new Float32Array(piece.length) : piece);
    held = [];
    return out;
  }
  function end() {
    if (whose === null && voiced > 0 && voiced < 3) share = her.share(run, last);
    if (whose === null && share >= ECHO_IS_HERS) whose = 'hers';
    const out = letGo();
    run = [];
    voiced = gap = share = 0;
    whose = null;
    return out;
  }
  return {
    /** `pcm` (16-bit, 24 kHz) begins to play at `at`. */
    plays(pcm, at) {
      const samples = samplesOf(pcm);
      her.plays(samples, at);
      playEnd = at + msOf(samples);
    },
    stops(now) { her.stops(now); playEnd = 0; },
    /** The next piece of the microphone, come `now`: what goes to the service. */
    next(piece, now) {
      last = now;
      const level = levelOf(piece);
      const isVoice = level >= floor * VOICE_OVER_FLOOR;
      floor = Math.max(FLOOR_LEAST, Math.min(level, floor * FLOOR_RISE));
      if (!playEnd || now >= playEnd + SOUND_LATE_MS) { // nothing of hers is on the microphone
        if (isVoice) heardThem = true;
        return [...end(), piece];
      }
      if (!isVoice && !run.length) return [piece];
      run = [...run, piece].slice(-RUN_PIECES);
      held.push(piece);
      if (isVoice) {
        voiced++;
        gap = 0;
        if (voiced >= 3 && (whose !== 'theirs' || voiced === SPEAKS_OVER_PIECES)) judge(now);
        if (whose === 'theirs') heardThem = true;
      } else if (++gap > VOICE_GAP_PIECES) return end();
      return whose === null ? [] : letGo();
    },
    end,
    /** Her sound plays, or did within `ms`. */
    soundedWithin: (ms, now) => playEnd > 0 && now < playEnd + ms,
    /** Whether the page heard a voice of theirs since this was last asked. */
    heardThem() { const was = heardThem; heardThem = false; return was; },
    forget() { end(); her.forget(); playEnd = 0; heardThem = false; },
    share: () => share,
  };
}

/** A caption that is nearly her own words (`hers`: what of her line had played), misheard by a letter in three at most. For a turn in
 *  which the page heard no voice but hers: alone it proves nothing, since a person may answer in her words. In a Chinese caption a
 *  foreign word counts as one letter: her "Ling" and "Linggen" come back as 灵 and 灵泉.
 *  `long`: twice the letters at least. So much of her line, said while she says it, is her echo whatever the sound looked like. */
export function nearHerWords(theirs, hers, long = false) {
  const chinese = Array.from(theirs).some(ch => ch >= '\u2e80');
  const letters = text => text.toLowerCase().match(chinese ? /[a-z0-9]+|[^\s\p{P}]/gu : /[^\s\p{P}]/gu) ?? [];
  const a = letters(theirs);
  const b = letters(hers);
  if (a.length < (chinese ? 4 : 8) * (long ? 2 : 1)) return false;
  let row = Array(b.length + 1).fill(0); // the fewest changes that make it some stretch of hers
  a.forEach((ch, i) => {
    const next = [i + 1];
    b.forEach((own, j) => next.push(Math.min(row[j + 1] + 1, next[j] + 1, row[j] + (ch === own ? 0 : 1))));
    row = next;
  });
  return Math.min(...row) * 3 <= a.length;
}
