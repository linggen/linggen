import React, { useEffect, useRef } from 'react';
import { createPortal } from 'react-dom';
import { X } from 'lucide-react';
import { watchTopDialogEscape } from '../../lib/dialogEscape.mts';

/** The frame the Memory dialogs share: a dimmed overlay and one card.
 *  Escape or a click outside closes it. */
export const ModalShell: React.FC<{ title: string; onClose: () => void; children: React.ReactNode; wide?: boolean }> = ({ title, onClose, children, wide }) => {
  const dialog = useRef<HTMLDivElement>(null);
  useEffect(() => watchTopDialogEscape(dialog.current!, onClose), [onClose]);
  return createPortal(
    <div className="fixed inset-0 z-[900] flex items-center justify-center bg-black/40 p-3" onClick={onClose}>
      <div
        ref={dialog}
        role="dialog"
        aria-modal="true"
        aria-label={title}
        onClick={(e) => e.stopPropagation()}
        className={`w-full ${wide ? 'max-w-2xl' : 'max-w-lg'} max-h-[90vh] overflow-y-auto rounded-xl bg-white dark:bg-[#1c1c1c] border border-slate-200 dark:border-white/10 shadow-xl p-5 space-y-4`}
      >
        <div className="flex items-center justify-between gap-2">
          <h2 className="text-xs font-bold uppercase tracking-wider text-slate-700 dark:text-slate-300">{title}</h2>
          {/* One way to close the dialog, apart from the moves at its foot (2026-12-16: 「关闭」 sat next to 「完成」). */}
          <button type="button" aria-label="Close" data-testid="modal-close" onClick={onClose}
            className="p-1 -m-1 rounded text-slate-400 hover:text-slate-600 hover:bg-slate-100 dark:hover:bg-white/5 dark:hover:text-slate-200">
            <X size={16} />
          </button>
        </div>
        {children}
      </div>
    </div>,
    document.body,
  );
};
