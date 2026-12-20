/**
 * The page's side of a tap on one of her offers (`tapOffer`,
 * lib/petOffers.mts): the engine's routes, and where this window opens an
 * app (lib/appHost.ts). Her bubble and a chat row both tap through here.
 */
import { tapOffer, type OfferButtonLike, type TapDeps } from './petOffers.mts';
import { openApp } from './appHost';

const pageDeps: TapDeps = {
  post: async (url, body) => {
    const resp = await fetch(url, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
    });
    return { ok: resp.ok, text: await resp.text() };
  },
  // In the desktop app her bubble is in her own window, which leaves the
  // opening to the main window's `app_launched`.
  open: (skill, url) => { openApp({ skill, url }); },
};

/** Tap `o` on this page; `problem` only for a condition's line. */
export function tapOnPage(o: OfferButtonLike, problem?: string): Promise<{ ok: boolean; result: unknown }> {
  return tapOffer(o, problem, pageDeps);
}
