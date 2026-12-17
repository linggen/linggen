/**
 * Time-banded peak pricing helpers for Linggen Cloud models.
 * `hours_utc` holds half-open UTC hour ranges `[start, end)` (e.g. `[[0, 14]]`).
 */
export interface CloudPeak {
  hours_utc: [number, number][];
  ratio: number;
}

/** Whether `now` falls inside any `[start, end)` UTC-hour peak window (supports crossing midnight). */
export function isInPeak(peak: CloudPeak | null | undefined, now: Date = new Date()): boolean {
  const windows = peak?.hours_utc;
  if (!windows?.length) return false;
  const h = now.getUTCHours();
  return windows.some(([start, end]) =>
    start < end ? h >= start && h < end : start > end ? h >= start || h < end : false,
  );
}

/** Format a UTC hour (0–24) as local 24h `HH:MM`, given JS `Date#getTimezoneOffset()` minutes (UTC - local). */
function utcHourToLocalHHMM(utcHour: number, tzOffsetMinutes: number): string {
  const total = (((utcHour * 60 - tzOffsetMinutes) % 1440) + 1440) % 1440;
  const hh = Math.floor(total / 60);
  const mm = total % 60;
  return `${String(hh).padStart(2, '0')}:${String(mm).padStart(2, '0')}`;
}

/** Format `peak.hours_utc` in the browser's local time as `HH:MM–HH:MM` (24 h). */
export function formatPeakWindowsLocal(
  peak: CloudPeak,
  tzOffsetMinutes: number = new Date().getTimezoneOffset(),
): string {
  return peak.hours_utc
    .map(([start, end]) => `${utcHourToLocalHHMM(start, tzOffsetMinutes)}–${utcHourToLocalHHMM(end, tzOffsetMinutes)}`)
    .join(', ');
}

/** Format multiplier cleanly (e.g. `2` -> `"2"`, `1.5` -> `"1.5"`). */
export function formatPeakRatio(ratio: number): string {
  const rounded = Math.round(ratio * 10) / 10;
  return Number.isInteger(rounded) ? String(rounded) : String(rounded);
}
