/**
 * Yinyue's VRM avatar — her embodiment in the web UI, docked at the bottom of
 * the right sidebar (see MainApp). Renders her VRM via `PetStage` (render-only)
 * and feeds the mouth opening from the audio handler's live signal each frame
 * so lip-sync stays in step with the voice it doesn't own; expression follows
 * the current speech's emotion.
 *
 * Click her: a small menu — mute (or unmute), transform, chat, hide. Chat opens
 * a small input; the message is sent to the Yinyue agent (`lib/askYinyue.ts`);
 * her reply comes back over the event spine
 * (she speaks + the bubble). Hold her (or the space bar) to speak instead:
 * shared/hold-to-talk.js hears the line and sends it the same way, asked aloud. While a stage on an app page with a chat holds
 * her, the engine says it in that chat instead — as the user's `@银月 …` line,
 * answered there. The click also satisfies browser autoplay so her
 * voice can play.
 *
 * Mute is her voice off or on on this Mac (the one `pet.muted`, as /mute and
 * Settings); muted, a small speaker stays in her corner, and a tap there turns
 * it back on.
 *
 * Hide takes her body off this surface (kept in this browser's storage): the
 * renderer is taken down, her voice and bubble stay, and a small button in her
 * corner brings her back.
 *
 * Two forms: quiet, she is the fox (`/yinyue-fox.glb`); while she talks — her
 * voice playing or her words in the bubble — she is the girl. Double-click
 * (or the menu's Transform) switches by hand; her next start or end of talking goes back to that rule.
 * This component is the one place that decides the form; PetStage plays it.
 * Without the fox file she stays the girl. The fox is a third-party model
 * (CC BY 4.0): once it loads, her menu carries its credit (`foxCredit.ts`).
 *
 * Loads `/yinyue.vrm` — Yinyue's original VRoid model (authored in-house).
 * Audio is independent of the model, so the voice still works if it fails.
 */
import React, { useEffect, useLayoutEffect, useRef, useState } from 'react';
// Type-only: the renderer (three.js + three-vrm) is loaded on mount, in its own chunk.
import type { PetStage, EmotionName, ActionName, SeqStep, Form } from './PetStage';
import { loadIntents, pickClip, type PetIntent } from './petActions';
import { FOX_CREDIT, FOX_URL } from './foxCredit';
import { getMouthOpening } from '../../lib/eventHandlers/yinyue';
import { useUiStore } from '../../stores/uiStore';
import { postToParent } from '../../lib/parentFrame';
import { askYinyue, setYinyueVoice } from '../../lib/askYinyue';
import { appConfig } from '../../lib/endpoints';
import { Eye, VolumeX } from 'lucide-react';
import { talk, useTalk } from '../../lib/yinyueTalk';
import { DRAG_PX, isTalkKey, openMicrophoneSettings, WORDS } from '@linggen/hold-to-talk';

// Validate the wire strings against the renderer's vocabularies.
const EMOTION_NAMES: EmotionName[] = ['neutral', 'happy', 'angry', 'sad', 'relaxed'];
const ACTION_NAMES: ActionName[] = ['nod', 'shake', 'wave', 'bow', 'dance', 'cheer'];
const asEmotion = (e?: string): EmotionName | null =>
  (EMOTION_NAMES as string[]).includes(e ?? '') ? (e as EmotionName) : null;
const asAction = (a?: string): ActionName | null =>
  (ACTION_NAMES as string[]).includes(a ?? '') ? (a as ActionName) : null;

/** An intent's step for the girl, or null when she has nothing to play for it. */
function girlStep(intent: PetIntent): SeqStep | null {
  switch (intent.render) {
    case 'proc': {
      const a = asAction(intent.proc);
      return a ? { render: 'proc', proc: a } : null;
    }
    case 'visibility':
      return { render: 'visibility', visible: intent.visible !== false };
    case 'clip': {
      const url = pickClip(intent);
      if (!url) console.info(`[pet] '${intent.name}' has no clip yet — emotion only`);
      return url ? { render: 'clip', clipUrl: url } : null;
    }
  }
}

/** The pet window has no page around her: the space bar is hers there, whoever
 *  has focus (a field keeps it). On the page it is hers only while she has focus. */
const IN_PET_WINDOW = new URLSearchParams(window.location.search).get('pet') === '1';

/** Her body hidden on this surface: a view choice, so it lives in this browser's
 *  storage, one key for the pet window and the page alike (same origin). */
const BODY_HIDDEN_KEY = 'linggen.yinyue.bodyHidden';
const readBodyHidden = (): boolean => {
  try { return window.localStorage.getItem(BODY_HIDDEN_KEY) === '1'; } catch { return false; }
};

/** The click menu's width (px), to keep it inside her box; its height is measured. */
const MENU_W = 112;

/** After she stops talking, the girl stays this long before the fox returns. */
const FOX_RETURN_MS = 1500;

export const YinyueAvatar: React.FC = () => {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const stageRef = useRef<PetStage | null>(null);
  const wrapRef = useRef<HTMLDivElement>(null);
  const pressedAt = useRef<{ x: number; y: number } | null>(null);
  const swallowClick = useRef(false); // the click that ends a hold is not a tap
  const express = useUiStore((s) => s.petExpress);
  const thinking = useUiStore((s) => s.petThinking);
  const speaking = useUiStore((s) => s.petSpeaking);
  const talking = useUiStore((s) => s.petSpeaking || s.yinyueSpeech !== null);
  const [composing, setComposing] = useState(false);
  /** The click menu, where it opened (px in her box); null when closed. */
  const [menuAt, setMenuAt] = useState<{ x: number; y: number } | null>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  // Kept inside her box by its drawn height (the fox's credit makes it taller):
  // opened too low, it moves up before it is painted.
  useLayoutEffect(() => {
    const menu = menuRef.current;
    const box = wrapRef.current;
    if (!menuAt || !menu || !box) return;
    const lowest = Math.max(4, box.clientHeight - menu.offsetHeight - 4);
    if (menuAt.y > lowest) setMenuAt({ x: menuAt.x, y: lowest });
  }, [menuAt]);
  /** The fox model loaded here: her fox form exists, and so does its credit. */
  const [hasFox, setHasFox] = useState(false);
  const [draft, setDraft] = useState('');
  const { view: heardView, label: talkState } = useTalk();
  const muted = useUiStore((s) => s.petMuted);
  const setMuted = useUiStore((s) => s.setPetMuted);
  // Her voice switch as it stands on this Mac; `pet_voice` keeps it after.
  useEffect(() => {
    if (useUiStore.getState().petMuted !== null) return;
    appConfig.get().then((c) => { if (useUiStore.getState().petMuted === null) setMuted(Boolean(c.pet?.muted)); }).catch(() => {});
  }, [setMuted]);
  const [bodyHidden, setBodyHiddenState] = useState(readBodyHidden);
  function setBodyHidden(next: boolean) {
    setBodyHiddenState(next);
    setComposing(false);
    setMenuAt(null);
    try { window.localStorage.setItem(BODY_HIDDEN_KEY, next ? '1' : '0'); } catch { /* private mode: this visit only */ }
  }
  async function toggleVoice() {
    const next = !muted;
    setMuted(next); // shown at once; the event confirms it
    if (!(await setYinyueVoice(next))) setMuted(!next);
  }

  // Mount the renderer + drive the mouth from the live audio signal each frame.
  // The renderer module (three.js) is imported here so it stays out of the
  // main bundle; `stage` state lets the effects below re-apply once it exists.
  // Hidden, no renderer runs at all (no GPU, no model); shown again, it mounts afresh.
  const [stage, setStage] = useState<PetStage | null>(null);
  useEffect(() => {
    if (bodyHidden) return;
    let cancelled = false;
    let mounted: PetStage | null = null;
    let raf = 0;
    // A page that stands her in a place (an iframe host) holds a placeholder
    // until she is DRAWN — the iframe's own load fires long before: the peer
    // connects, the presenter lock arrives, then the model loads. Tell it.
    const tellHost = (event: 'ready' | 'gone') => {
      postToParent({ type: 'linggen-pet', event });
    };
    import('./PetStage')
      .then(({ PetStage }) => {
        if (cancelled || !canvasRef.current) return;
        const s = new PetStage(canvasRef.current);
        mounted = s;
        stageRef.current = s;
        setStage(s);
        s
          .load('/yinyue.vrm')
          .then(() => { if (stageRef.current === s) tellHost('ready'); })
          .catch((e) => console.warn('[yinyue] avatar model load failed', e));
        s.loadFox(FOX_URL)
          .then(() => { if (stageRef.current === s) setHasFox(true); })
          .catch((e) => console.info('[yinyue] no fox form here — she stays the girl', e));
        const tick = () => {
          raf = requestAnimationFrame(tick);
          s.setMouthTarget(getMouthOpening());
        };
        raf = requestAnimationFrame(tick);
      })
      .catch((e) => console.warn('[yinyue] avatar renderer load failed', e));

    return () => {
      cancelled = true;
      cancelAnimationFrame(raf);
      if (mounted) {
        mounted.dispose();
        stageRef.current = null;
        setStage(null);
        setHasFox(false);
        tellHost('gone');
      }
    };
  }, [bodyHidden]);

  // Express tool → set emotion (sustained) once, then play the action(s) as a
  // (possibly single-step) sequence dispatched by render kind. `action` may be a
  // comma-joined chain (e.g. "wave,tilt_head,shrug") from Express's `sequence`.
  useEffect(() => {
    if (!stage || !express) return;
    const { emotion, action } = express;
    void loadIntents().then((intents) => {
      if (stageRef.current !== stage) return; // remounted while loading
      const names = (action ?? '')
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean);

      // Emotion (sustained): explicit wins, else the first intent's default mood.
      const first = names.length ? intents.get(names[0]) : undefined;
      const e = asEmotion(emotion) ?? asEmotion(first?.emotion ?? undefined);
      if (e) stage.setEmotion(e);
      if (!names.length) return;

      const steps: SeqStep[] = [];
      for (const name of names) {
        const intent = intents.get(name);
        if (!intent) {
          // Back-compat: a bare action name → raw procedural gesture.
          const a = asAction(name);
          if (a) steps.push({ render: 'proc', proc: a });
          continue;
        }
        const step = girlStep(intent);
        // The fox's clip rides along; an intent with only a fox clip is a step too.
        if (step || intent.fox) steps.push({ ...(step ?? { render: 'clip' }), fox: intent.fox, loop: intent.type === 'loop' });
      }
      if (steps.length) void stage.playSequence(steps);
    });
    // Replays only when a new expression arrives (its id) or the renderer
    // first comes up, not when the store hands back an equal object.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [express?.id, stage]);

  // Her form: the girl while she talks, the fox once she has been quiet a moment.
  // A double-click picks one by hand until her next start or end of talking.
  const [quietForm, setQuietForm] = useState<Form>(talking ? 'human' : 'fox');
  const [handForm, setHandForm] = useState<Form | null>(null);
  useEffect(() => {
    setHandForm(null);
    if (talking) { setQuietForm('human'); return; }
    const t = window.setTimeout(() => setQuietForm('fox'), FOX_RETURN_MS);
    return () => window.clearTimeout(t);
  }, [talking]);
  const form = handForm ?? quietForm;
  useEffect(() => {
    stage?.setForm(form);
  }, [stage, form]);

  // A reply is in flight → hold the pondering pose until she responds.
  useEffect(() => {
    stage?.setThinking(thinking);
  }, [stage, thinking]);

  // Her voice is playing → run the talking body loop.
  useEffect(() => {
    stage?.setSpeaking(speaking);
  }, [stage, speaking]);

  // Close the talk-input when the window loses focus — clicking another window
  // (app switch) doesn't fire the input's own blur in a webview, so it would
  // otherwise stay open.
  useEffect(() => {
    const close = () => { setComposing(false); setMenuAt(null); };
    window.addEventListener('blur', close);
    return () => window.removeEventListener('blur', close);
  }, []);

  // Hold to talk (shared/hold-to-talk.js is the one control; this only binds it):
  // the space bar while she has focus (anywhere in the pet window), and the
  // press on her body below. Leaving ends a hold, so the microphone never stays.
  useEffect(() => {
    const target: HTMLElement | Window | null = IN_PET_WINDOW ? window : wrapRef.current;
    if (!target) return;
    const down = (e: Event) => {
      const k = e as KeyboardEvent;
      // A held key repeats: it is still hers (no scrolling the page), not a new press.
      if (!talk.offered()) return;
      if (k.repeat && isTalkKey({ code: k.code, repeat: false, metaKey: k.metaKey, ctrlKey: k.ctrlKey, altKey: k.altKey, target: k.target })) k.preventDefault();
      if (!isTalkKey(k)) return;
      k.preventDefault();
      talk.press('key');
    };
    const up = (e: Event) => {
      if ((e as KeyboardEvent).code === 'Space') talk.release('key');
    };
    target.addEventListener('keydown', down);
    target.addEventListener('keyup', up);
    return () => {
      target.removeEventListener('keydown', down);
      target.removeEventListener('keyup', up);
      talk.cancel();
    };
  }, []);

  function pressBody(e: React.PointerEvent<HTMLCanvasElement>) {
    if (e.button !== 0) return;
    pressedAt.current = { x: e.clientX, y: e.clientY };
    try { e.currentTarget.setPointerCapture(e.pointerId); } catch { /* a synthetic pointer: no capture */ }
    talk.press('pointer');
  }
  // Moving before the hold begins is a drag of the pet window, not a talk.
  function moveBody(e: React.PointerEvent<HTMLCanvasElement>) {
    const from = pressedAt.current;
    if (!from || talk.view().phase !== 'pressed') return;
    if (Math.hypot(e.clientX - from.x, e.clientY - from.y) > DRAG_PX) talk.cancel();
  }
  function releaseBody() {
    pressedAt.current = null;
    if (talk.release('pointer') !== 'talk') return;
    swallowClick.current = true;
    window.setTimeout(() => { swallowClick.current = false; }, 0);
  }

  async function send() {
    const text = draft.trim();
    setDraft('');
    setComposing(false);
    if (!text) return;
    await askYinyue(text);
  }

  /** Open the menu where she was clicked, kept inside her box. */
  function openMenu(e: React.MouseEvent<HTMLCanvasElement>) {
    const box = e.currentTarget.getBoundingClientRect();
    const x = Math.min(Math.max(e.clientX - box.left, 4), box.width - MENU_W - 4);
    const y = Math.max(e.clientY - box.top, 4); // moved up once drawn, if it would overflow
    setComposing(false);
    setMenuAt((m) => (m ? null : { x, y }));
  }
  const switchForm = () => setHandForm(form === 'fox' ? 'human' : 'fox');
  const MENU: { label: string; run: () => void }[] = [
    { label: muted ? 'Unmute' : 'Mute', run: () => { void toggleVoice(); } },
    { label: 'Transform', run: switchForm },
    { label: 'Chat', run: () => setComposing(true) },
    { label: 'Hide', run: () => setBodyHidden(true) },
  ];

  // Click her for the menu; Chat opens the input, which hides again on blur. Her
  // body is also a drag handle in the pet window, so the menu and input are data-no-drag.
  return (
    <div
      ref={wrapRef}
      tabIndex={0}
      className="relative h-full w-full outline-none"
      onBlur={(e) => { if (!e.currentTarget.contains(e.relatedTarget as Node | null)) talk.cancel(); }}
    >
      {bodyHidden ? (
        <button
          type="button"
          data-no-drag
          data-testid="yinyue-show"
          title="Show Yinyue"
          aria-label="Show Yinyue"
          onClick={() => setBodyHidden(false)}
          className="absolute bottom-2 right-2 rounded-full bg-zinc-900/80 p-1.5 text-zinc-300 ring-1 ring-violet-400/30 hover:bg-zinc-800"
        >
          <Eye className="size-3.5" />
        </button>
      ) : (
      <canvas
        ref={canvasRef}
        className="h-full w-full cursor-pointer touch-none select-none"
        title="Talk to Yinyue"
        onPointerDown={pressBody}
        onPointerMove={moveBody}
        onPointerUp={releaseBody}
        onPointerCancel={() => { pressedAt.current = null; talk.cancel(); }}
        onClick={(e) => { if (!swallowClick.current) openMenu(e); }}
        onDoubleClick={() => { setMenuAt(null); setComposing(false); switchForm(); }}
      />
      )}
      {!composing && (heardView.heard || heardView.note || talkState) && (
        <div data-testid="talk-status" className="pointer-events-none absolute inset-x-2 bottom-20 flex flex-col items-center gap-1 text-center">
          {heardView.heard && (
            <p data-testid="talk-heard" data-no-i18n className="rounded-lg bg-zinc-900/90 px-3 py-1 text-[12px] text-zinc-200 ring-1 ring-violet-400/30">
              “{heardView.heard}”
            </p>
          )}
          {(heardView.note ?? talkState) && (
            <p data-testid="talk-state" className="rounded-full bg-violet-500/80 px-3 py-0.5 text-[12px] font-medium text-white">
              {heardView.note ?? talkState}
            </p>
          )}
          {heardView.note === WORDS.micOffInSystem && (
            <button
              type="button"
              data-no-drag
              data-testid="talk-open-settings"
              onClick={() => { void openMicrophoneSettings(window); }}
              className="pointer-events-auto rounded-full bg-zinc-900/90 px-3 py-0.5 text-[12px] font-medium text-violet-200 ring-1 ring-violet-400/40 hover:bg-zinc-800"
            >
              {WORDS.openSettings}
            </button>
          )}
        </div>
      )}
      {muted && !composing && (
        <button
          type="button"
          data-no-drag
          data-testid="yinyue-unmute"
          title="Voice off — tap to turn on"
          aria-label="Turn Yinyue's voice on"
          onClick={() => { void toggleVoice(); }}
          className="absolute right-2 top-2 rounded-full bg-zinc-900/80 p-1.5 text-zinc-300 ring-1 ring-violet-400/30 hover:bg-zinc-800"
        >
          <VolumeX className="size-3.5" />
        </button>
      )}
      {menuAt && (
        <>
          {/* A press anywhere else closes it. */}
          <div className="absolute inset-0" data-no-drag onPointerDown={() => setMenuAt(null)} />
          <div
            ref={menuRef}
            role="menu"
            data-no-drag
            data-testid="yinyue-menu"
            className="absolute flex flex-col overflow-hidden rounded-lg bg-zinc-900/90 py-1 text-[13px] text-zinc-100 shadow-lg ring-1 ring-violet-400/40"
            style={{ left: menuAt.x, top: menuAt.y, width: MENU_W }}
            onKeyDown={(e) => { if (e.key === 'Escape') setMenuAt(null); }}
          >
            {MENU.map((item) => (
              <button
                key={item.label}
                type="button"
                role="menuitem"
                data-no-drag
                onClick={() => { setMenuAt(null); item.run(); }}
                className="px-3 py-1.5 text-left hover:bg-violet-500/30"
              >
                {item.label}
              </button>
            ))}
            {hasFox && (
              <p data-testid="yinyue-fox-credit" className="mt-1 border-t border-white/10 px-3 pt-1 text-[10px] leading-tight text-zinc-400">
                <a data-no-i18n href={FOX_CREDIT.source} target="_blank" rel="noopener noreferrer" className="hover:text-zinc-200">
                  Fox by {FOX_CREDIT.author}
                </a>
                <br />
                <a data-no-i18n href={FOX_CREDIT.licenceUrl} target="_blank" rel="noopener noreferrer" className="hover:text-zinc-200">
                  {FOX_CREDIT.licence}
                </a>
                {', '}{FOX_CREDIT.change}
              </p>
            )}
          </div>
        </>
      )}
      {composing && (
        <div className="absolute inset-x-2 bottom-2 flex items-center gap-1.5" data-no-drag>
          <input
            autoFocus
            data-no-drag
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => {
              // IME composition: Enter here commits the candidate (e.g.
              // pinyin -> DJ), not the message. keyCode 229 covers Safari.
              if (e.nativeEvent.isComposing || e.keyCode === 229) return;
              if (e.key === 'Enter') send();
              else if (e.key === 'Escape') setComposing(false);
            }}
            onBlur={() => setComposing(false)}
            placeholder="Talk to Yinyue…"
            className="min-w-0 flex-1 rounded-lg bg-zinc-900/90 px-3 py-1.5 text-[13px] text-zinc-100 outline-none ring-1 ring-violet-400/40 placeholder:text-zinc-500"
          />
        </div>
      )}
    </div>
  );
};
