// The chat's recall chip reads what a turn's recall showed the model. The
// line format is memory's (`crates/linggen-memory/src/ops/reminders.rs`
// `recall_line`); `ui/tests/fixtures/recall-line.txt` is that function's
// output, read by a test on each side.

export interface ParsedRow {
  type: string;
  from: string | null;
  host: string;
  date: string;
  score: number | null;
  id: string;
  content: string;
}

export interface ParsedRecall {
  rows: ParsedRow[];
  trailer: string;
}

// `from=` and `score=` are optional so old persisted messages from before
// those fields were added still parse. New backend output carries both.
const ROW_RE = /^From memory \(([^,]+), (?:from=([^,]+), )?([^,]+), ([^,]+)(?:, happened [0-9-]+)?(?:, not settled)?(?:, score=([0-9.]+))?, id=([^)]+)\): (.+)$/;

export function parseRecallText(text: string): ParsedRecall {
  const rows: ParsedRow[] = [];
  const trailerLines: string[] = [];
  for (const line of text.split('\n')) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const m = trimmed.match(ROW_RE);
    if (m) {
      const score = m[5] != null ? Number.parseFloat(m[5]) : null;
      rows.push({
        type: m[1],
        from: m[2] ?? null,
        host: m[3],
        date: m[4],
        score: Number.isFinite(score) ? score : null,
        id: m[6],
        content: m[7],
      });
    } else {
      trailerLines.push(trimmed);
    }
  }
  return { rows, trailer: trailerLines.join('\n') };
}
