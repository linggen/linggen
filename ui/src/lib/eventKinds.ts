/**
 * Canonical list of UiEvent `kind` values exchanged between the Rust server
 * and the Web UI over the WebRTC transport.
 *
 * Changing this list is a wire-protocol change — the Rust side must add or
 * rename the matching `UI_KIND_*` constant in `server/mod.rs` (and wherever
 * control-channel messages such as `page_state` / `user_info` are emitted).
 *
 * The TS dispatcher uses this list for exhaustiveness checking, so any kind
 * the server sends that is missing here will fail to type-check on the
 * handler map. This is the single source of truth for the union type.
 */
export const EVENT_KINDS = [
  // Chat / streaming
  'message',
  'token',
  'text_segment',
  'content_block',
  'turn_complete',
  // The next questions a reply offers, shown as buttons above the input.
  'followups',

  // Activity / lifecycle
  'activity',
  'queue',
  'tasks',
  'run',

  // Interactive widgets
  'ask_user',
  'widget_resolved',
  // A notice Yinyue said aloud while the person was away: the reply or the
  // waiting card it is about shows a folded mark of it.
  'notice_told',

  // Notifications / fallbacks
  'notification',
  'model_fallback',
  'tool_progress',
  'app_launched',
  'working_folder',

  // Pet — pushed "speak" cue (global); the surface plays the voice.
  'pet_speak',
  // Pet expression — emotion / one-shot gesture for the avatar (global).
  'pet_express',
  'pet_voice',
  // Pet presenter — per-peer push: does THIS surface hold the FCFS singleton
  // lock (render + voice) or stay blank.
  'yinyue_present',

  // Control-channel pushes (not strictly UiEvent, but routed through the same
  // dispatcher because they carry a `kind` discriminator).
  'page_state',
  'user_info',
  'room_chat',
  // Device-to-device control topics (dj, media, …) relayed by the daemon.
  // The console doesn't act on them today — the phone and Mac apps do.
  'device_topic',
  // A skill's cloud save was pulled (global). The console has nothing to
  // redraw; an embed chat relays it to its skill page as `save_changed`.
  'skill_save_changed',
  // An app's quest facts changed (global). An embed chat relays it to its
  // skill page as `quests_changed`; the console shows no quests.
  'quests_changed',
  // What the person wants left alone changed (global, no content): a phone
  // joins its list again. The console shows no list.
  'leave_alone_changed',
  // A turn was refused on a spent Linggen Cloud allowance (session-scoped).
  // The chat shows the refusal's own row; an embed relays this fact to its
  // skill page as `allowance_spent`, for turns the page ran unseen.
  'allowance_spent',
] as const;

export type EventKind = (typeof EVENT_KINDS)[number];

/** Narrow an unknown kind string to a known `EventKind`, or null. */
export function asEventKind(kind: unknown): EventKind | null {
  return typeof kind === 'string' && (EVENT_KINDS as readonly string[]).includes(kind)
    ? (kind as EventKind)
    : null;
}
