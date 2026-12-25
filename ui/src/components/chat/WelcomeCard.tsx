import React from 'react';
import { useServerStore } from '../../stores/serverStore';
import { useOpenSettings } from '../../hooks/useOpenSettings';
import { appLabel, appListed, launcherApps } from '../../apps/appLabel.mts';
import { appPage, openApp } from '../../lib/appHost';
import { welcomeApi, type WelcomeAct } from '../../lib/endpoints';
import { translate } from '../../lib/i18n';
import {
  PURPOSE_IDS,
  PURPOSE_WORDS,
  QUESTION_WORDS,
  questionsLeft,
  tipDoorPath,
  welcomeOrder,
  type QuestionId,
  type WelcomeView,
} from '../../lib/welcome.mts';
import { SignInButton } from './SignInButton';

/** Ling's welcome in the empty home chat at the Mac's first open (mac-1):
 *  who she is, what Linggen holds, where Yinyue is, and — while no model can
 *  answer — the sign-in. Whether it shows is the engine's
 *  (src/server/welcome.rs); this draws it. */
export const WelcomeCard: React.FC<{ view: WelcomeView }> = ({ view }) => {
  const openSettings = useOpenSettings();
  const skills = useServerStore((s) => s.skills);
  const apps = welcomeOrder(launcherApps(skills).filter(appListed));
  return (
    <div data-testid="welcome-card" className="self-center mt-10 w-full max-w-xl rounded-2xl border border-slate-200 dark:border-white/10 bg-white dark:bg-slate-900/60 px-6 py-5 space-y-4">
      <div className="flex items-center gap-3">
        <div aria-hidden className="w-12 h-12 shrink-0 rounded-full bg-[radial-gradient(circle_at_35%_30%,#bfdbfe,#3b82f6_55%,#1d4ed8)] shadow-[0_0_18px_rgba(59,130,246,0.45)]" />
        <div>
          <div className="text-xl font-semibold text-slate-900 dark:text-slate-50">Hello, I'm Ling.</div>
          <div className="text-sm text-slate-500 dark:text-slate-400">Welcome to Linggen</div>
        </div>
      </div>
      <p className="text-[15px] leading-relaxed text-slate-700 dark:text-slate-200">
        Linggen is your AI companion on this Mac. Books, music, languages, games — all in one app; just tell me.
      </p>
      {apps.length > 0 && (
        <div className="flex flex-wrap gap-2">
          {apps.map((a) => (
            <button
              key={a.name}
              type="button"
              onClick={() => { const url = appPage(a); if (url) openApp({ skill: a.name, url }); }}
              className="px-3 py-1 rounded-full border border-slate-300 dark:border-white/15 text-[13px] text-slate-700 dark:text-slate-200 hover:bg-slate-50 dark:hover:bg-white/5"
            >
              {appLabel(a)}
            </button>
          ))}
        </div>
      )}
      <div className="border-l-[3px] border-violet-400 pl-3 text-[15px] text-slate-700 dark:text-slate-200">
        Yinyue is in Lingjing, waiting for you to find her.
      </div>
      {!view.can_speak && (
        <div className="space-y-2.5">
          <SignInButton
            provider="linggen"
            label="Sign in — free trial"
            className="rounded-lg bg-blue-600 hover:bg-blue-700 px-5 py-2 text-white text-[15px] font-semibold"
            done={() => <div className="text-sm text-green-700 dark:text-green-400">Signed in</div>}
          />
          <div className="text-xs text-slate-500 dark:text-slate-400">
            <span>Have your own model?</span>{' '}
            <button type="button" onClick={() => openSettings('models')} className="text-blue-600 dark:text-blue-400 hover:underline">
              Settings → Models
            </button>
          </div>
        </div>
      )}
    </div>
  );
};

/** The questions not yet asked, under her greeting (mac-2). Each is sent as
 *  the person's own line, in the page's language, marked with its id. */
export const WelcomeQuestions: React.FC<{
  view: WelcomeView;
  onAsk: (text: string, question: QuestionId) => void;
}> = ({ view, onAsk }) => (
  <div data-testid="welcome-questions" className="flex flex-wrap gap-2 px-3 py-1">
    {questionsLeft(view).map((q) => {
      const en = QUESTION_WORDS[q];
      return (
        <button
          key={q}
          type="button"
          onClick={() => onAsk(translate(en) ?? en, q)}
          className="px-3 py-1.5 rounded-full border border-slate-300 dark:border-white/15 text-[13px] text-slate-700 dark:text-slate-200 hover:bg-slate-50 dark:hover:bg-white/5"
        >
          {en}
        </button>
      );
    })}
  </div>
);

/** Round two of the first meeting: the answers to tap under her first
 *  question (with skip), the optional name field of a later day, and the
 *  day's starter tip with its stop control. `welcomeApi.act` carries each;
 *  the engine decides whether it is due. An answer tapped is also sent as the
 *  person's own line (`onSay`), so she takes it up, as on the phone. */
export const WelcomeRoundTwo: React.FC<{ view: WelcomeView; onSay: (text: string) => void }> = ({ view, onSay }) => {
  const key = view.key;
  const openSettings = useOpenSettings();
  const [name, setName] = React.useState('');
  const [busy, setBusy] = React.useState(false);
  const [failed, setFailed] = React.useState(false);
  const send = React.useCallback(
    (action: WelcomeAct, then?: () => void) => {
      if (!key || busy) return;
      setBusy(true);
      setFailed(false);
      welcomeApi.act(key, action).then(then).catch(() => setFailed(true)).finally(() => setBusy(false));
    },
    [key, busy],
  );
  if (!key) return null;
  const tip = view.tip;
  const door = tip ? tipDoorPath(tip.door) : null;
  return (
    <div data-testid="welcome-round-two" className="flex flex-col gap-2 px-3 py-1">
      {view.ask_name && (
        <div data-testid="welcome-name" className="flex items-center gap-2">
          <span className="text-[13px] text-slate-600 dark:text-slate-300">What should Ling call you?</span>
          <input
            value={name}
            onChange={(e) => setName(e.target.value)}
            maxLength={40}
            placeholder={translate('Your name') ?? 'Your name'}
            className="flex-1 min-w-0 px-3 py-1.5 rounded-lg border border-slate-300 dark:border-white/15 bg-white dark:bg-transparent text-[13px] text-slate-800 dark:text-slate-100"
          />
          <button
            type="button"
            disabled={busy}
            onClick={() => send({ kind: 'name', value: name })}
            className="px-3 py-1.5 rounded-full bg-blue-600 hover:bg-blue-700 text-white text-[13px]"
          >
            {translate('Continue') ?? 'Continue'}
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={() => send({ kind: 'name', value: '' })}
            className="px-3 py-1.5 rounded-full border border-slate-300 dark:border-white/15 text-[13px] text-slate-700 dark:text-slate-200 hover:bg-slate-50 dark:hover:bg-white/5"
          >
            {translate('Skip') ?? 'Skip'}
          </button>
        </div>
      )}
      {view.ask_survey && (
        <div data-testid="welcome-survey" className="flex flex-wrap gap-2">
          {PURPOSE_IDS.map((p) => (
            <button
              key={p}
              type="button"
              disabled={busy}
              onClick={() => send({ kind: 'survey', purpose: p }, () => onSay(translate(PURPOSE_WORDS[p]) ?? PURPOSE_WORDS[p]))}
              className="px-3 py-1.5 rounded-full border border-slate-300 dark:border-white/15 text-[13px] text-slate-700 dark:text-slate-200 hover:bg-slate-50 dark:hover:bg-white/5"
            >
              {translate(PURPOSE_WORDS[p]) ?? PURPOSE_WORDS[p]}
            </button>
          ))}
          <button
            type="button"
            disabled={busy}
            onClick={() => send({ kind: 'survey_skip' })}
            className="px-3 py-1.5 text-[13px] text-slate-500 dark:text-slate-400 hover:underline"
          >
            {translate('Skip') ?? 'Skip'}
          </button>
        </div>
      )}
      {tip && door && (
        <div data-testid="welcome-tip" className="flex items-center gap-2">
          <button
            type="button"
            disabled={busy}
            onClick={() => {
              send({ kind: 'tip' });
              if (door.app) {
                const skill = useServerStore.getState().skills.find((s) => s.name === door.app);
                const url = skill ? appPage(skill) : null;
                if (url) openApp({ skill: door.app, url });
              } else if (door.settings) {
                openSettings(door.settings);
              }
            }}
            className="px-3 py-1.5 rounded-full border border-amber-300 dark:border-amber-400/40 text-[13px] text-slate-700 dark:text-slate-200 hover:bg-amber-50 dark:hover:bg-amber-400/10"
          >
            {translate("Today's tip") ?? "Today's tip"}
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={() => send({ kind: 'stop_tips' })}
            className="px-2 py-1.5 text-[12px] text-slate-500 dark:text-slate-400 hover:underline"
          >
            {translate('No more tips') ?? 'No more tips'}
          </button>
        </div>
      )}
      {failed && (
        <div data-testid="welcome-failed" role="status" className="text-[12px] text-rose-600 dark:text-rose-400">
          {translate("That didn't save. Try again.") ?? "That didn't save. Try again."}
        </div>
      )}
    </div>
  );
};
