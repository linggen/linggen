import React from 'react';

/** What a remote page shows until its connection to the engine stands. */
export const ConnectingScreen: React.FC = () => (
  <div className="h-screen flex items-center justify-center bg-white dark:bg-[#0b0e14]">
    <div className="text-center space-y-4">
      <div className="inline-block animate-spin rounded-full h-10 w-10 border-4 border-slate-200 dark:border-slate-700 border-t-emerald-500" />
      <p className="text-slate-500 dark:text-slate-400 text-sm">Connecting to linggen server…</p>
    </div>
  </div>
);
