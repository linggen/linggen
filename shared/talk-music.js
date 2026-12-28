// MUSIC IN A TALK, on a page (doc/session.md § Music in a talk). The one place here that says whether the talk waits for it. A page
// cannot know that its sound goes to earphones, so on a Mac the talk always waits, and comes back by itself once the music is over.
// The phone, which knows, decides in lib/services/live/talk_music.dart.
//
// Hers is the sound that begins while a tool of hers runs, or that the engine says one began. It is known by the document it plays
// in: a player makes a new element for each song. An app's own sound, there before, is never what the talk waits for.
const OVER_MS = 2_000; // a gap between two songs is shorter
const LATE_MS = 5_000; // a page may begin to play this long after her tool

/** The documents of this window, apps' frames too, that play something a person can hear. */
export function documentsWithSound(root = typeof window === 'undefined' ? null : window) {
  if (!root) return [];
  try { if (root.top.document) root = root.top; } catch { /* held by another site's page */ }
  const found = [];
  const visit = frame => {
    let doc;
    try { doc = frame.document; } catch { return; } // another site's
    if (!doc) return;
    if ([...doc.querySelectorAll('audio,video')].some(el => !el.paused && !el.ended && !el.muted && el.volume > 0)) found.push(doc);
    for (let i = 0; i < frame.frames.length; i++) visit(frame.frames[i]);
  };
  visit(root);
  return found;
}

export function createTalkMusic({ sounds = documentsWithSound, now = Date.now } = {}) {
  const hers = new WeakSet();
  let before = new Set();
  let waits = false;
  let meant = false; // they talk on over it
  let seen = false, saidAt = 0, workedAt = -Infinity, lastOn = -Infinity, looks = 0;
  function waitForIt() { waits = true; meant = false; }
  return {
    /** The person opens a talk: over what already plays, they mean to talk. */
    opens() { waits = false; meant = sounds().length > 0; },
    /** A tool of hers begins: what sounds now is not its doing. */
    toolBegins() { before = new Set(sounds().filter(doc => !hers.has(doc))); workedAt = now(); },
    /** The engine says a call of hers made this Mac play. */
    begins() { waitForIt(); seen = false; saidAt = now(); },
    /** The person takes the talk back while it plays. */
    talkOn() { if (waits) { waits = false; meant = true; } },
    /** Asked about once a second; `works`: a tool of hers runs. True while the talk waits. */
    look(works) {
      if (works) workedAt = now();
      const on = sounds();
      const awaited = waits && !seen;
      // Told that it plays, and nothing new does: it is one that already did.
      if (awaited && now() - saidAt >= LATE_MS) before.clear();
      const mine = on.filter(doc => hers.has(doc) || ((awaited || now() - workedAt < LATE_MS) && !before.has(doc)));
      if (!mine.length) {
        looks = 0;
        if (now() - lastOn >= OVER_MS) {
          if (seen) waits = seen = false;
          meant = false;
        }
        return waits;
      }
      lastOn = now();
      if (!waits && !meant && ++looks < 2 && !mine.some(doc => hers.has(doc))) return false; // a click is no music
      for (const doc of mine) hers.add(doc);
      seen = true;
      if (!meant) waitForIt();
      return waits;
    },
  };
}
