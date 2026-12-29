// The offers her line carries — buttons under her label, each running one
// declared thing as the person's own tap (`doc/perception-spec.md` §5). A
// tool runs through the skill-tool route a page button uses; a place opens
// through the app launch route. Neither agent acts here.
//
// Her labels ride her reply as `[offer N: label]` markers; the engine takes
// them out and keeps the offers beside her words — on her bubble's cue and
// on her row (`offers`). A row saved before 2026-12-20 holds the markers in
// its words: the engine strips them as it serves the row (`api::row_meta`),
// and `stripOfferMarkers` stays for any that reach a page another way.
//
// One tap for every surface ([`tapOffer`]): the bubble's buttons and a chat
// row's. Only a condition's line (a `problem`) is answered afterwards.

export type OfferButtonLike = {
  label: string;
  kind: string;
  skill: string;
  tool: string | null;
  args: Record<string, unknown> | null;
  tier: string | null;
  view: string | null;
};

const MARKER = /\s*\[offer \d+:\s*([^\]]{1,40})\]/g;

/** Her reply without its offer markers, and the labels they carried. */
export function stripOfferMarkers(text: string): { text: string; labels: string[] } {
  const labels: string[] = [];
  const rest = text.replace(MARKER, (_m, label: string) => {
    labels.push(label.trim());
    return '';
  });
  return { text: rest.trim(), labels };
}

/** The words on a button: her label, else — she named none — the page's own,
 *  a key of the page's string table ("Open {app}"). `app`: the app's shown name. */
export function offerText(o: Pick<OfferButtonLike, 'label' | 'skill'>, app: string | undefined): string {
  return o.label.trim() || `Open ${app || o.skill}`;
}

/** A tool that changes anything asks before it runs; a read and a place do not. */
export function needsConfirm(o: OfferButtonLike): boolean {
  return o.kind === 'tool' && o.tier !== 'read';
}

/** The one request a tap sends. `here`: this window opens the page itself, so
 *  the engine tells no other window to. */
export function offerRequest(o: OfferButtonLike, here = false): { url: string; body: unknown } {
  if (o.kind === 'tool' && o.tool) {
    const url = `/api/skills/${encodeURIComponent(o.skill)}/tools/${encodeURIComponent(o.tool)}`;
    return { url, body: o.args ?? {} };
  }
  return { url: '/api/apps/launch', body: { skill: o.skill, view: o.view ?? undefined, ...(here ? { here } : {}) } };
}

/** What a tap came to, from the route's answer: a tool's own exit code. */
export function outcomeOf(o: OfferButtonLike, ok: boolean, result: unknown): 'done' | 'failed' {
  if (!ok) return 'failed';
  if (o.kind !== 'tool') return 'done';
  const code = (result as { exit_code?: number } | null)?.exit_code;
  return code === undefined || code === 0 ? 'done' : 'failed';
}

/** A chat row's buttons: places to open only. A tool must not run from a
 *  row read days later, and only her live bubble answers a condition. */
export function rowOffers<O extends Pick<OfferButtonLike, 'kind'>>(offers: readonly O[] | null | undefined): O[] {
  return (offers ?? []).filter((o) => o.kind === 'open');
}

/** What a tap needs from its page: the network, and where this window
 *  opens an app (`lib/appHost.ts` `openAppLater`). `open` is asked in the
 *  click itself, before the launch route answers — a browser gives a new tab
 *  only then — and what it returns is told the page to show, or null.
 *  Passed in, so the rule is tested alone. */
export type TapDeps = {
  post: (url: string, body: unknown) => Promise<{ ok: boolean; text: string }>;
  open: (skill: string) => (url: string | null) => void;
  /** Whether this window opens apps itself (`lib/appHost.ts` `opensHere`). */
  opensHere: () => boolean;
};

/** One tap on an offer: run it as the person's own tap, open the page an
 *  `open` launched, and — only for a condition's line (`problem`) — keep
 *  the answer on the problem's record, which starts her result turn. A row's
 *  tap and an app moment's bubble pass no problem: they record nothing. */
export async function tapOffer(o: OfferButtonLike, problem: string | undefined, deps: TapDeps): Promise<{ ok: boolean; result: unknown }> {
  const { url, body } = offerRequest(o, deps.opensHere());
  const land = o.kind === 'open' ? deps.open(o.skill) : null;
  let launched: string | null = null;
  let ok = false;
  let result: unknown;
  try {
    const resp = await deps.post(url, body);
    ok = resp.ok;
    result = resp.text;
    try { result = JSON.parse(resp.text); } catch { /* plain text refusal */ }
    if (ok) launched = (result as { url?: string } | null)?.url ?? null;
  } catch (e) {
    result = String(e);
  }
  land?.(launched);
  if (problem) {
    await deps.post('/api/yinyue/answer', { problem, answer: outcomeOf(o, ok, result), result, label: o.label }).catch(() => undefined);
  }
  return { ok, result };
}
