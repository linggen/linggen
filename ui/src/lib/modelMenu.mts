// Ordering, grouping, and keyword filtering for the chat top-bar model dropdown.
// Pure: ModelChoice[] + query in, ModelMenuView out (SessionBar.tsx only draws it).
import type { ModelChoice } from './sessionBar.mts';

/** Show the keyword search box when the dropdown has more than this many models (excluding "Default"). */
export const MODEL_SEARCH_THRESHOLD = 10;

export interface ModelMenuGroup {
  /** Provider label ('' for models with no provider/source). */
  provider: string;
  choices: ModelChoice[];
}

export interface ModelMenuView {
  /** The "Default (name)" follow-default choice, always first and unaffected by search. */
  defaultChoice: ModelChoice | null;
  /** True when there are strictly more than MODEL_SEARCH_THRESHOLD non-default models. */
  searchable: boolean;
  /** Filtered models grouped by provider (groups alphabetical, models alphabetical by name within each group). */
  groups: ModelMenuGroup[];
  /** First matching model choice (for Enter to pick), or null when no models match. */
  firstMatch: ModelChoice | null;
}

const compareText = (a: string, b: string): number =>
  a.localeCompare(b, undefined, { sensitivity: 'base' });

const providerOf = (choice: ModelChoice): string =>
  (choice.provider ?? choice.source ?? '').trim();

/** Build the ordered, provider-grouped, and filtered model menu view. */
export function buildModelMenu(choices: readonly ModelChoice[], query = ''): ModelMenuView {
  const defaultChoice = choices.find((c) => c.value === '') ?? null;
  const models = choices.filter((c) => c.value !== '');
  const searchable = models.length > MODEL_SEARCH_THRESHOLD;

  const q = query.trim().toLowerCase();
  const matched = q
    ? models.filter((c) => {
        const provider = providerOf(c);
        return (
          c.name.toLowerCase().includes(q)
          || provider.toLowerCase().includes(q)
          || c.value.toLowerCase().includes(q)
        );
      })
    : models;

  const byProvider = new Map<string, ModelChoice[]>();
  for (const choice of matched) {
    const provider = providerOf(choice);
    const list = byProvider.get(provider);
    if (list) list.push(choice);
    else byProvider.set(provider, [choice]);
  }

  const providers = [...byProvider.keys()].sort((a, b) => {
    if (a === '' && b !== '') return 1;
    if (a !== '' && b === '') return -1;
    return compareText(a, b);
  });

  const groups: ModelMenuGroup[] = providers.map((provider) => ({
    provider,
    choices: byProvider.get(provider)!.sort((a, b) => compareText(a.name, b.name) || compareText(a.value, b.value)),
  }));

  return {
    defaultChoice,
    searchable,
    groups,
    firstMatch: groups[0]?.choices[0] ?? null,
  };
}
