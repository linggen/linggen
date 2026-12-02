import { useCodexUsage } from '../hooks/useCodexUsage';
import { windowLabel, windowLeft } from '../lib/sessionBar.mts';

export function CodexUsage() {
  const { windows, credits } = useCodexUsage();
  if (!windows.length) return null;
  return <span className="ml-2 text-slate-500" title="Codex account allowance remaining">
    {windows.map(w => {
      const label = windowLabel(w.limit_window_seconds);
      const reset = w.reset_at ? `; resets ${new Date(w.reset_at * 1000).toLocaleString()}` : '';
      return <span key={w.limit_window_seconds} className="ml-1" title={`${label} allowance${reset}`}>{label} {windowLeft(w.used_percent)}%</span>;
    })}
    {credits != null && <span className="ml-1">Credits {credits}</span>}
  </span>;
}
