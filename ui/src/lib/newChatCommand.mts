// A new chat is a standalone command, never a prefix or an attachment.
export function isNewChatCommand(text: string, images?: readonly string[]): boolean {
  return text.trim() === '/new' && !images?.length;
}

export const newChatSuggestion = {
  key: 'cmd-new', label: '/new', description: 'Start a new chat (this one stays in the list)', isBuiltin: true,
};
