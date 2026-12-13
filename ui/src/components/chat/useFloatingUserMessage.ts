// The sticky "You: …" banner: the nearest user message scrolled above the
// top of the chat. Which line that is: lib/floatingLine.mts. It is read
// again whenever the messages change, not only on a scroll — a layout that
// moves without a scroll event left it naming what it read before.
import { useEffect, useRef, useState } from 'react';
import type { ChatMessage } from '../../types';
import { nearestLineAbove } from '../../lib/floatingLine.mts';

export function useFloatingUserMessage(
  scrollRef: React.RefObject<HTMLDivElement | null>,
  userMsgRefs: React.RefObject<Map<number, HTMLDivElement>>,
  messages: ChatMessage[],
  sessionId: string | null | undefined,
) {
  const [floating, setFloating] = useState<{ index: number; text: string } | null>(null);

  // A new session starts without the previous one's banner.
  useEffect(() => {
    setFloating(null);
    userMsgRefs.current?.clear();
  }, [sessionId, userMsgRefs]);

  const messagesRef = useRef(messages);
  const updateRef = useRef<() => void>(() => {});
  useEffect(() => {
    messagesRef.current = messages;
    updateRef.current();
  }, [messages]);

  useEffect(() => {
    const container = scrollRef.current;
    if (!container) return;
    let rafId = 0;
    const update = () => {
      const rows = [...(userMsgRefs.current?.entries() ?? [])]
        .map(([index, el]) => ({ index, top: el.getBoundingClientRect().top }));
      const bestIdx = nearestLineAbove(container.scrollTop, container.getBoundingClientRect().top, rows);
      const msg = bestIdx >= 0 ? messagesRef.current[bestIdx] : undefined;
      setFloating((prev) => {
        if (!msg) return prev === null ? prev : null;
        if (prev?.index === bestIdx && prev.text === msg.text) return prev;
        return { index: bestIdx, text: msg.text };
      });
    };
    const onScroll = () => {
      cancelAnimationFrame(rafId);
      rafId = requestAnimationFrame(update);
    };
    container.addEventListener('scroll', onScroll, { passive: true });
    updateRef.current = onScroll;
    update();
    return () => {
      container.removeEventListener('scroll', onScroll);
      cancelAnimationFrame(rafId);
      updateRef.current = () => {};
    };
  }, [scrollRef, userMsgRefs]);

  return floating;
}
