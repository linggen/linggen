import type { ChatMessage } from '../../types';
import { sanitizeAgentMessageText } from '../../lib/messageUtils';

export const visibleMessageText = (msg: ChatMessage) => {
  if (msg.role === 'user') return msg.text;
  const sanitized = sanitizeAgentMessageText(msg.text);
  return sanitized.split('\n')
    .filter(line => {
      const t = line.trimStart();
      return !t.startsWith('Used tool:') &&
             !t.startsWith('Tool done:') &&
             !t.startsWith('Tool tool_not_allowed:') &&
             !t.startsWith('Tool error:') &&
             !t.startsWith('tool_not_allowed:') &&
             !t.startsWith('Delegated task:');
    })
    .join('\n').replace(/\n{3,}/g, '\n\n').trim();
};
