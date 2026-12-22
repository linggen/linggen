export const TALK_CONSENT = 'Qwen receives audio.\nChat: Your model reads the conversation.\nWork: Qwen transcribes speech and reads your model’s replies.';

const notices: Record<string, string> = {
  not_here: 'Voice isn’t available in this chat.',
  mode_not_here: 'This voice mode isn’t available here.',
  busy: 'Ling is still answering. Try again in a moment.',
  no_key: 'Add a Qwen key or enable Linggen Cloud for voice.',
  not_subscribed: 'Voice needs an active Linggen Cloud plan or a Qwen key.',
  trial_used: 'Your voice trial has ended.',
  trial_lesson_used: 'Your trial lesson has been used.',
  daily_cap: 'Today’s voice limit is reached.',
  lessons_used: 'Your voice allowance is used up.',
  slow_down: 'Voice is busy. Try again shortly.',
  key_refused: 'Qwen rejected the voice key.',
  request_refused: 'Qwen refused the voice request.',
  grant_failed: 'Couldn’t get voice access. Try again.',
  provider_down: 'Qwen is unavailable. Try again shortly.',
  unreachable: 'Couldn’t reach Qwen. Try again shortly.',
  chat_refused: 'Couldn’t send that spoken message.',
  mic_blocked: 'Allow microphone access to start a call.',
  mic_off_in_system: 'Enable microphone access in System Settings.',
  no_mic: 'No microphone is available.',
  mic_lost: 'Microphone disconnected.',
  sound_here: 'Voice paused while this Mac plays sound.',
  no_answer: 'No reply yet. Try speaking again.',
  opened_again: 'Another call took over.',
  stopped: 'The call was stopped.',
  end_unconfirmed: 'Microphone off. The call’s end couldn’t be confirmed.',
  usage_unconfirmed: 'The call ended. Voice usage couldn’t be confirmed.',
};

export function talkNotice(code: string | null): string | undefined {
  if (!code || code === 'ended' || code === 'consent_declined') return;
  return Object.hasOwn(notices, code) ? notices[code] : 'Voice connection failed. Try again.';
}
