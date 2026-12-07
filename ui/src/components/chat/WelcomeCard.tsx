import React from 'react';
import { useServerStore } from '../../stores/serverStore';
import { useOpenSettings } from '../../hooks/useOpenSettings';
import { appLabel, appListed, launcherApps } from '../../apps/appLabel.mts';
import { appPage, openApp } from '../../lib/appHost';
import { translate } from '../../lib/i18n';
import { QUESTION_WORDS, questionsLeft, welcomeOrder, type QuestionId, type WelcomeView } from '../../lib/welcome.mts';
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
