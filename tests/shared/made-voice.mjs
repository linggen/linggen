// A made-up voice, one per seed: the same samples as the phone's test/support/made_voice.dart, so both read her_echo_cases.json.
export class MadeVoice {
  constructor(seed, seconds) {
    let x = seed;
    const next = () => (x = (Math.imul(x, 1103515245) + 12345) & 0x7fffffff) / 0x80000000;
    this.wave = new Float64Array(seconds * 48000);
    let low = 0, loud = 0, goal = 0;
    for (let i = 0; i < this.wave.length; i++) {
      if (i % 7200 === 0) goal = next() < 0.25 ? 0.05 : 0.4 + 0.6 * next();
      loud += (goal - loud) * 0.001;
      low += (next() * 2 - 1 - low) * 0.3;
      this.wave[i] = low * loud;
    }
  }
  at(rate, from, seconds) {
    const step = 48000 / rate, first = Math.round(from * 48000);
    return Float64Array.from({ length: Math.round(seconds * rate) }, (_, i) => {
      let sum = 0;
      for (let k = 0; k < step; k++) sum += this.wave[first + i * step + k] ?? 0;
      return sum / step;
    });
  }
  /** `seconds` of it from `from` as the voice service sends hers: 16-bit, 24 kHz. */
  pcm(from, seconds) {
    return new Uint8Array(Int16Array.from(this.at(24000, from, seconds), v => Math.round(Math.max(-1, Math.min(1, v)) * 32767)).buffer);
  }
  /** 100 ms of the microphone, ending `now` seconds after `her` began: her echo at the level `echo`, `lateMs` late, and `him` at `voice`. */
  static mic(her, him, now, { echo = 0, voice = 0, lateMs = 180 } = {}) {
    const rms = x => Math.sqrt(x.reduce((s, v) => s + v * v, 0) / x.length);
    const loud = (x, level) => x.map(v => v * level / Math.max(rms(x), 1e-9));
    const e = loud(her.at(16000, now - 0.1 - lateMs / 1000, 0.1), echo), h = loud(him.at(16000, now - 0.1, 0.1), voice);
    return Float32Array.from(e, (v, i) => Math.round(Math.max(-1, Math.min(1, v + h[i])) * 32767) / 32768);
  }
}
