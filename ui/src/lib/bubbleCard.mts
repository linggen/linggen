/** Whether a waiting question's card is already shown in the chat open on this
 *  page — when it is, Yinyue's speech bubble omits its own copy of the card. */
export function shownInOpenChat(
  questionSessionId: string | null | undefined,
  openSessionId: string | null | undefined,
): boolean {
  return Boolean(questionSessionId && openSessionId && questionSessionId === openSessionId);
}
