export type TalkMode = 'realtime' | 'cascade';
export type TalkOffer = { default: TalkMode; allowed: TalkMode[] };
export type TalkSnapshot = {
  state: 'idle' | 'starting' | 'live' | 'switching' | 'paused' | 'reconnecting' | 'ending' | 'ended';
  mode: TalkMode | null;
  code: string | null;
  activity: 'listening' | 'thinking' | 'speaking' | 'working';
  tool: string | null;
  muted: boolean;
};

export const talkActive = (view: TalkSnapshot) => view.state !== 'idle' && view.state !== 'ended';

const activityLabels = {
  listening: 'Listening…', thinking: 'Thinking…', speaking: 'Speaking…', working: 'Working…',
};

export function talkStatus(view: TalkSnapshot): string {
  switch (view.state) {
    case 'starting': return 'Starting voice…';
    case 'switching': return 'Switching mode…';
    case 'reconnecting': return 'Reconnecting voice…';
    case 'ending': return 'Ending call…';
    case 'paused': return 'Voice paused';
    default: return view.muted && view.activity === 'listening' ? 'Mic muted' : activityLabels[view.activity];
  }
}
