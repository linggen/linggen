import { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { createLiveTalk, type TalkController } from '@linggen/live-talk';
import { requestOnPageChannel } from '../lib/channelHost';
import { toResponse } from '../lib/channelFetch.mts';
import { confirmDialog } from '../lib/confirmDialog';
import { language } from '../lib/i18n';
import { TALK_CONSENT, talkNotice } from '../lib/talkCopy.mts';
import { talkPage, watchTalkEvents, watchTalkPage } from '../lib/talkEvents.mts';
import { createTalkPreferences } from '../lib/talkPreferences.mts';
import { talkActive, type TalkSnapshot } from '../lib/talkView.mts';
import { effectiveProjectRoot, useSessionStore } from '../stores/sessionStore';
import { useUiStore } from '../stores/uiStore';
import { useUserStore } from '../stores/userStore';

const preferences = createTalkPreferences(() => localStorage);
const idle: TalkSnapshot = { state: 'idle', activity: 'listening', muted: false, mode: null, code: null, tool: null };

async function post(path: string, body: unknown, budgetMs?: number) {
  // The same shared/channel.js host used by skill pages, on THIS chat's peer.
  const reply = await requestOnPageChannel({ method: 'POST', path, body: JSON.stringify(body), contentType: 'application/json', budgetMs });
  return { status: reply.status, body: await toResponse(reply).json().catch(() => null) };
}

export function useChatTalk(sessionId: string | null | undefined, root: string | null | undefined, visible: boolean) {
  const app = useSessionStore(s => s.isSkillSession ? s.activeSkillName : null);
  const person = useUserStore(s => s.userId);
  const page = useSyncExternalStore(watchTalkPage, talkPage);
  const offer = visible && person && sessionId && page?.session_id === sessionId ? page.takes_talk : undefined;
  const allowed = !!offer;
  const [rendered, setRendered] = useState<{ controller: TalkController; view: TalkSnapshot; hint: boolean }>();
  const controllerRef = useRef<TalkController | null>(null);
  // Read as each spoken line is sent. The folder moves while she works (her
  // first Bash, a `cd`): it is never a reason to end the talk, so it is not
  // among the effect's dependencies below.
  const rootRef = useRef(root);
  rootRef.current = root;

  useEffect(() => {
    if (!sessionId || !person || !allowed) return;
    const account = person;
    const controller = createLiveTalk({
      sessionId, app: app ?? undefined, language: language(),
      chat: { get project_root() { return effectiveProjectRoot(rootRef.current); }, get model_id() { return useUiStore.getState().sessionModel ?? undefined; } },
      consent: () => preferences.consent(account, () => confirmDialog(TALK_CONSENT)),
    }, { post });
    controllerRef.current = controller;
    const initial = talkPage();
    if (initial?.session_id === sessionId) controller.updatePage(initial);
    let hint = false;
    let hintChecked = false;
    const unsubscribe = controller.subscribe(view => {
      if (!hintChecked && view.state === 'live') {
        hintChecked = true;
        hint = preferences.claimHint(account);
      }
      if (!talkActive(view)) hint = false;
      setRendered({ controller, view, hint });
    });
    const unwatch = watchTalkEvents(item => {
      if (item.kind === 'page_state') {
        if (item.data?.session_id === sessionId) controller.updatePage(item.data);
      } else {
        controller.event(item);
      }
    });
    const leave = () => { void controller.end(); };
    window.addEventListener('pagehide', leave);
    return () => {
      controllerRef.current = null;
      window.removeEventListener('pagehide', leave);
      unwatch();
      unsubscribe();
      if (talkActive(controller.view())) leave();
    };
  }, [sessionId, app, person, allowed]);

  const shown = allowed && rendered?.controller === controllerRef.current ? rendered : undefined;
  const view = shown?.view ?? idle;
  return {
    offer, view, active: talkActive(view), hint: shown?.hint ?? false, notice: talkNotice(view.code),
    start: () => { if (offer) void controllerRef.current?.start(offer.default); },
    switchMode: (mode: NonNullable<TalkSnapshot['mode']>) => { void controllerRef.current?.switchMode(mode); },
    mute: () => { controllerRef.current?.toggleMute(); },
    resume: () => { controllerRef.current?.resume(); },
    end: () => { void controllerRef.current?.end(); },
  };
}
