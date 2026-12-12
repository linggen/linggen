import React, { useEffect, useRef } from 'react';
import { MoreHorizontal } from 'lucide-react';

/**
 * An item's one menu, two entrances (the item-menu rule: a visible dim ⋯ and
 * a long-press open the same menu; no swipe, no drag). The item holds the
 * open state; `useLongPress` goes on the item itself, `ItemMenu` beside it.
 * The chat's debug menu (`chat/ChatPanel.tsx` ChatDebugActions) and the
 * session list's row menu predate this and keep their own copy.
 */
export interface ItemVerb {
  label: string;
  run: () => void;
  /** Destructive: shown last, in red. */
  danger?: boolean;
}

const HOLD_MS = 500;

/** Long-press (and right-click) handlers that open the menu. A click that ends
 *  a long press is swallowed, so it does not also act on the item. */
export function useLongPress(open: () => void) {
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pressed = useRef(false);
  const stop = () => { if (timer.current) clearTimeout(timer.current); timer.current = null; };
  useEffect(() => stop, []);
  return {
    onPointerDown: (e: React.PointerEvent) => {
      if (e.button !== 0) return;
      pressed.current = false;
      stop();
      timer.current = setTimeout(() => { pressed.current = true; open(); }, HOLD_MS);
    },
    onPointerUp: stop,
    onPointerLeave: stop,
    onPointerCancel: stop,
    onContextMenu: (e: React.MouseEvent) => { e.preventDefault(); stop(); open(); },
    onClickCapture: (e: React.MouseEvent) => {
      if (!pressed.current) return;
      pressed.current = false;
      e.stopPropagation();
      e.preventDefault();
    },
  };
}

export const ItemMenu: React.FC<{
  verbs: ItemVerb[];
  open: boolean;
  setOpen: (open: boolean) => void;
}> = ({ verbs, open, setOpen }) => {
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const away = (e: PointerEvent) => { if (!box.current?.contains(e.target as Node)) setOpen(false); };
    const key = (e: KeyboardEvent) => { if (e.key === 'Escape') setOpen(false); };
    document.addEventListener('pointerdown', away);
    document.addEventListener('keydown', key);
    return () => { document.removeEventListener('pointerdown', away); document.removeEventListener('keydown', key); };
  }, [open, setOpen]);
  if (verbs.length === 0) return null;
  const ordered = [...verbs.filter((v) => !v.danger), ...verbs.filter((v) => v.danger)];
  return (
    <div ref={box} className="relative shrink-0" onPointerDown={(e) => e.stopPropagation()}>
      <button type="button" aria-label="More actions" aria-haspopup="menu" aria-expanded={open}
        className="p-1 rounded text-slate-400 hover:text-slate-600 hover:bg-slate-100 dark:hover:bg-white/5 dark:hover:text-slate-200"
        onClick={(e) => { e.stopPropagation(); setOpen(!open); }}>
        <MoreHorizontal size={14} />
      </button>
      {open && (
        <div role="menu" className="absolute top-full right-0 mt-1 z-30 min-w-[150px] py-1 rounded-md shadow-lg border border-slate-200 dark:border-white/10 bg-white dark:bg-slate-800">
          {ordered.map((v) => (
            <button key={v.label} role="menuitem" type="button"
              className={`w-full text-left px-3 py-1.5 text-xs ${v.danger ? 'text-red-600 dark:text-red-400 hover:bg-red-50 dark:hover:bg-red-500/10' : 'text-slate-700 dark:text-slate-200 hover:bg-slate-100 dark:hover:bg-white/5'}`}
              onClick={(e) => { e.stopPropagation(); setOpen(false); v.run(); }}>
              {v.label}
            </button>
          ))}
        </div>
      )}
    </div>
  );
};
