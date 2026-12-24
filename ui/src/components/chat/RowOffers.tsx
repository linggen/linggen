// Her offers under her line in the chat: the places to open, each a button
// under her label, or the page's own words (`rowOffers`, lib/petOffers.mts). A tap only opens — it
// records nothing and starts no turn; a condition's tool stays on her live
// bubble, never on a row read later.
import React from 'react';
import { rowOffers } from '../../lib/petOffers.mts';
import { tapOnPage } from '../../lib/offerTap';
import { useOfferWords } from '../../lib/offerWords';
import type { OfferButton } from '../../types/generated/OfferButton';

export const RowOffers: React.FC<{ offers?: OfferButton[] }> = ({ offers }) => {
  const words = useOfferWords();
  const shown = rowOffers(offers);
  if (!shown.length) return null;
  return (
    <div className="mt-1.5 flex flex-wrap gap-1.5" data-testid="row-offers">
      {shown.map((o) => (
        <button
          key={`${o.skill}-${o.view ?? ''}`}
          type="button"
          data-no-i18n
          onClick={() => void tapOnPage(o)}
          className="rounded-full bg-violet-500/80 px-3 py-0.5 text-[12px] font-medium text-white hover:bg-violet-500"
        >
          {words(o)}
        </button>
      ))}
    </div>
  );
};
