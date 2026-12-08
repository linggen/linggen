/**
 * Auto-scroll hook — follows the list down to its bottom while it grows.
 *
 * What grows is watched in the DOM (a MutationObserver on the list), not
 * guessed from message fields: a new chat's first reply streamed with an
 * extra row after it in the store and was never followed. `place` names what
 * the list shows (a session); a new one starts at the bottom, following.
 *
 * Whether it follows is decided in lib/followBottom.mts after every scroll the
 * reader makes, whatever moved it (wheel, trackpad, touch, scrollbar,
 * keyboard). A wheel or drag upward also stops the follow at once, before its
 * scroll lands, so a token arriving in between cannot pull the reader back.
 * A scroll this hook makes is known by the position it left (ownTopRef), not
 * by time: while tokens stream it scrolls every frame, and a reader's drag in
 * those frames must still count.
 */
import { useEffect, useRef, useCallback, useState } from 'react';
import { followsAfter } from '../lib/followBottom.mts';

export function useAutoScroll(place?: string | null) {
  const chatEndRef = useRef<HTMLDivElement>(null);
  const isNearBottomRef = useRef(true);
  const ownTopRef = useRef<number | null>(null);
  const [showScrollButton, setShowScrollButton] = useState(false);

  const doScrollToBottom = useCallback(() => {
    const end = chatEndRef.current;
    end?.scrollIntoView({ behavior: 'auto', block: 'nearest', inline: 'nearest' });
    // 'auto' lands at once: the scroll event that follows reports this top.
    ownTopRef.current = end?.parentElement?.scrollTop ?? null;
  }, []);

  const updateScrollButton = useCallback((container: Element) => {
    const { scrollTop, scrollHeight, clientHeight } = container;
    const distanceFromBottom = scrollHeight - scrollTop - clientHeight;
    const contentOverflows = scrollHeight > clientHeight * 1.5;
    setShowScrollButton(!isNearBottomRef.current && distanceFromBottom > 100 && contentOverflows);
  }, []);

  useEffect(() => {
    const endEl = chatEndRef.current;
    if (!endEl) return;
    const container = endEl.parentElement;
    if (!container) return;

    // Upward intent stops the follow before the scroll itself lands.
    const onWheel = (e: WheelEvent) => {
      if (e.deltaY < 0) isNearBottomRef.current = false;
    };
    let lastTouchY = 0;
    const onTouchStart = (e: TouchEvent) => { lastTouchY = e.touches[0].clientY; };
    const onTouchMove = (e: TouchEvent) => {
      const y = e.touches[0].clientY;
      if (y > lastTouchY) isNearBottomRef.current = false; // finger down = content up
      lastTouchY = y;
    };

    let lastTop = container.scrollTop;
    const onScroll = () => {
      const top = container.scrollTop;
      const fromTop = lastTop;
      lastTop = top;
      if (top === ownTopRef.current) return;
      const fromBottom = container.scrollHeight - top - container.clientHeight;
      isNearBottomRef.current = followsAfter({ following: isNearBottomRef.current, fromTop, top, fromBottom });
      updateScrollButton(container);
    };

    // Follow any change in the list, at most once a frame.
    let frame = 0;
    const grown = new MutationObserver(() => {
      if (!isNearBottomRef.current || frame) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        if (isNearBottomRef.current) doScrollToBottom();
      });
    });
    grown.observe(container, { childList: true, subtree: true, characterData: true });

    container.addEventListener('wheel', onWheel, { passive: true });
    container.addEventListener('touchstart', onTouchStart, { passive: true });
    container.addEventListener('touchmove', onTouchMove, { passive: true });
    container.addEventListener('scroll', onScroll, { passive: true });
    return () => {
      grown.disconnect();
      cancelAnimationFrame(frame);
      container.removeEventListener('wheel', onWheel);
      container.removeEventListener('touchstart', onTouchStart);
      container.removeEventListener('touchmove', onTouchMove);
      container.removeEventListener('scroll', onScroll);
    };
  }, [updateScrollButton, doScrollToBottom]);

  // Another session shown: start at its bottom, following.
  useEffect(() => {
    isNearBottomRef.current = true;
    setShowScrollButton(false);
    doScrollToBottom();
  }, [place, doScrollToBottom]);

  const scrollToBottom = useCallback(() => {
    isNearBottomRef.current = true;
    setShowScrollButton(false);
    doScrollToBottom();
  }, [doScrollToBottom]);

  return { chatEndRef, scrollToBottom, showScrollButton };
}
