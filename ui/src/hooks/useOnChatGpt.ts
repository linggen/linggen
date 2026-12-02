import { useServerStore } from '../stores/serverStore';
import { useUiStore } from '../stores/uiStore';

/** The ChatGPT allowance is the account's: it applies while this chat runs on a ChatGPT model. */
export function useOnChatGpt(): boolean {
  const chosen = useUiStore((s) => s.sessionModel);
  const fallback = useServerStore((s) => s.defaultModels[0]);
  const modelId = chosen || fallback;
  return useServerStore((s) => s.models.find((m) => m.id === modelId)?.signs_in_with_chatgpt === true);
}
