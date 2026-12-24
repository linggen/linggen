/**
 * The words on one of her offer buttons, in the page's language
 * (`offerText`, lib/petOffers.mts). Her bubble and a chat row both read it.
 */
import { appLabel } from '../apps/appLabel.mts';
import { useServerStore } from '../stores/serverStore';
import { translate } from './i18n';
import { offerText, type OfferButtonLike } from './petOffers.mts';

export function useOfferWords(): (o: OfferButtonLike) => string {
  const skills = useServerStore((s) => s.skills);
  return (o) => {
    const app = skills.find((s) => s.name === o.skill);
    const text = offerText(o, app && appLabel(app));
    return o.label.trim() ? text : translate(text) ?? text;
  };
}
