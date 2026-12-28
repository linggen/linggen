/** What stands before the person's own bubble: their name; with none known, the stand-in once Yinyue is here to explain it
 *  (agents/yinyue.md), and nothing before that (Hanli 2026-12-28). The phone's is `CoreIdentity.ownTag` (core_identity.dart). */
export function ownTag(name: string | null | undefined, yinyueHere: boolean): string | null {
  return name ?? (yinyueHere ? 'Hanli' : null);
}
