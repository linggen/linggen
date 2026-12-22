/** What the chat says of Ling and Yinyue, always: the one place of these words (Chinese: strings-zh.ts). Yinyue is not
 *  named before the person has met her. The phone says the same (linggen-mobile lib/widgets/ai_note.dart). */
export const aiNoteText = (yinyueIsHere: boolean): string =>
  yinyueIsHere ? 'Ling and Yinyue are AI, not people.' : 'Ling is an AI, not a person.';

export const SAFETY_URL = 'https://linggen.dev/safety';
