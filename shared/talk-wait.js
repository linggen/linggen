// A SOUND WHILE THEY WAIT (doc/session.md § A sound while they wait). The one place on a page that says when it sounds; the talk
// says what they wait for (live-talk.js `waits`). The phone's copy, times and all: lib/services/live/talk_wait.dart.

/** What they wait for: her answer to what they just said, or work of hers that goes on after she spoke, told of rarely. */
export const WAITS = Object.freeze({
  no: null,
  answer: Object.freeze({ first: 1_500, every: 2_800 }),
  work: Object.freeze({ first: 6_000, every: 8_000 }),
});
export const LINE_AFTER_MS = 8_000;

/** `waits()` gives one of WAITS; `tone()` sounds; `line()` says one short line, true when it began (it is asked once an answer). */
export function createWaitSound({ waits, tone, line, setTimer = setTimeout, clearTimer = clearTimeout }) {
  let now = WAITS.no;
  let next = null;
  let lineAt = null;
  function stop() {
    clearTimer(next);
    clearTimer(lineAt);
    next = lineAt = null;
    now = WAITS.no;
  }
  /** The talk changed. */
  function look() {
    const wanted = waits();
    if (wanted === now) return;
    stop();
    if (!wanted) return;
    now = wanted;
    next = setTimer(sound, wanted.first);
    if (wanted === WAITS.answer) lineAt = setTimer(say, LINE_AFTER_MS);
  }
  function sound() {
    next = null;
    look();
    if (!now || next !== null) return;
    tone();
    next = setTimer(sound, now.every);
  }
  function say() {
    lineAt = null;
    look();
    if (now === WAITS.answer && line()) look();
  }
  return { look, stop };
}

/** Her line that she is still on it, in the language they just spoke. */
export const waitWords = theirs => /[\u3400-\u9fff]/.test(theirs) ? '稍等，还在想。' : 'One moment, still on it.';

// The sounds are made here: 24 kHz mono PCM16, as her voice is.
const RATE = 24_000;
const LOUDEST = 0.1;
function notes(pitches, each) {
  const n = Math.round(each * RATE);
  const out = new DataView(new ArrayBuffer(n * pitches.length * 2));
  pitches.forEach((pitch, k) => {
    for (let i = 0; i < n; i++) {
      const t = i / RATE;
      const shape = Math.min(1, t / 0.012) * Math.exp(-t * 9) * (n - i) / n; // no click at either end
      const wave = 0.8 * Math.sin(2 * Math.PI * pitch * t) + 0.2 * Math.sin(4 * Math.PI * pitch * t);
      out.setInt16((k * n + i) * 2, Math.round(LOUDEST * shape * wave * 32767), true);
    }
  });
  return new Uint8Array(out.buffer);
}
export const TONES = Object.freeze({
  wait: notes([660], 0.28), // she is on it: one soft bell
  failed: notes([523, 392], 0.24), // it did not work: two falling notes
});
