// What a hearing service is told beside the sound, measured 2026-12-24 (linggen-mobile doc/ling.md § What the hearing is told): never a
// language, which it takes as a hint and cannot be given again in a talk; a context instead, so that the apps' names and one-word lines
// come out right and no third language appears. ONE text, kept here and copied word for word by the phone
// (lib/services/live/hearing_context.dart, held to this file by its test) and by the site's lesson hearing (functions/api/_lib/cloudHear.ts).

const SENTENCES = [
  'The person speaks English or Chinese, sometimes both in one sentence',
  '说的是英语或中文，有时一句话里都有',
  'App names: Lingyu (灵语), Lingjing (灵境), Yinyue (银月), Linggen, DJ, CFO, Shifu',
];
export const HEARING_CONTEXT = `${SENTENCES[0]}. ${SENTENCES[1]}。${SENTENCES[2]}.`;

// The names we made up, which no one says for anything else, for the live voice's caption: 50 is the service's weight that asks for the word.
export const CAPTION_NAMES = Object.freeze({ Lingyu: 50, 灵语: 50, Lingjing: 50, 灵境: 50, Yinyue: 50, 银月: 50, Shifu: 50 });

// A shorter piece of the context may be a real line: "Lingyu", "English or Chinese".
const MIN_ECHO = 20;
const letters = text => text.toLowerCase().replace(/[^\p{L}\p{N}]/gu, '');

/// Nobody's words: the context given back (it does that on a sound with little speech in it), or a line in neither Chinese nor English.
export function notTheirWords(text) {
  const heard = letters(text);
  if (!heard) return true;
  if (SENTENCES.some(s => heard.includes(letters(s)))) return true;
  if (heard.length >= MIN_ECHO && letters(HEARING_CONTEXT).includes(heard)) return true;
  const all = heard.match(/\p{L}/gu) ?? [];
  const known = heard.match(/[\p{Script=Latin}\p{Script=Han}]/gu) ?? [];
  return all.length > 0 && known.length * 2 < all.length;
}
