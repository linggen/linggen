import React from 'react';
import { MarkdownContent } from './MarkdownContent';
import { providerAuth } from '../../lib/endpoints';
import { linggenAuth } from '../../lib/authRequired.mts';
import { useOpenSettings } from '../../hooks/useOpenSettings';
import { SignInButton } from './SignInButton';
import { LOGIN_FLOWS } from '../../lib/loginFlows';
import { useServerStore } from '../../stores/serverStore';

/** Inline sign-in shown when a turn fails because the model needs auth
 *  (OAuth session expired, or no linggen.dev sign-in), so the person signs in
 *  without leaving chat. A missing Linggen sign-in is the plain first-run case,
 *  so it asks gently (no warning); another provider's expired session keeps
 *  the amber card with its message.
 */
export const AuthRequiredBlock: React.FC<{
  provider: string;
  message: string;
}> = ({ provider, message }) => {
  const flow = LOGIN_FLOWS[provider];

  // Signed in since this turn failed (in Settings, or at the app's sign-in):
  // the card is history, and asks for nothing.
  const [signedInSince, setSignedInSince] = React.useState(false);
  React.useEffect(() => {
    if (!flow) return;
    providerAuth.status<{ authenticated?: boolean; signed_in?: boolean }>(flow.statusUrl)
      .then(d => { if (flow.isDone(d)) setSignedInSince(true); })
      .catch(() => {});
  }, [flow]);

  if (signedInSince) {
    return (
      <div data-testid="auth-required" data-provider={provider} data-signed-in="" className="text-xs text-slate-400 dark:text-slate-500">
        This turn needed a sign-in; you're signed in now.
      </div>
    );
  }

  if (provider === 'linggen') return <LinggenSignIn message={message} />;

  return (
    <div data-testid="auth-required" data-provider={provider} className="rounded-lg border border-amber-300 dark:border-amber-700 bg-amber-50 dark:bg-amber-950/40 px-4 py-3 text-sm text-amber-900 dark:text-amber-200">
      <div className="flex items-start gap-2">
        <span className="mt-0.5 shrink-0 text-amber-500 dark:text-amber-400">&#x26A0;</span>
        <div className="space-y-2">
          <MarkdownContent text={message} />
          <SignInButton
            provider={provider}
            className="rounded-md bg-green-600 hover:bg-green-700 px-3 py-1.5 text-white text-xs font-medium"
            done={(defaultLine) => (
              <div className="text-green-700 dark:text-green-400">
                Signed in{defaultLine ? `. ${defaultLine}` : ''} — send your message again.
              </div>
            )}
          />
        </div>
      </div>
    </div>
  );
};

/** The Linggen sign-in a turn needed: one line in her voice, the button, and
 *  the other way in (a model of their own). */
const LinggenSignIn: React.FC<{ message: string }> = ({ message }) => {
  const openSettings = useOpenSettings();
  const expired = linggenAuth(message) === 'expired';
  // A newcomer's sign-in rings Ling's greeting, which answers what they wrote.
  // Latched: the ring itself moves the welcome on while she answers.
  const welcomeNow = useServerStore((s) => s.welcome?.stage === 'welcome');
  const greetsRef = React.useRef(false);
  if (welcomeNow) greetsRef.current = true;
  const greets = greetsRef.current;
  return (
    <div data-testid="auth-required" data-provider="linggen" className="inline-block rounded-xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-slate-900/60 px-4 py-3 text-sm text-slate-800 dark:text-slate-100 space-y-2.5">
      <div>{expired ? 'Your sign-in expired. Sign in again and I can answer you.' : 'Sign in and I can answer you.'}</div>
      <SignInButton
        provider="linggen"
        label={expired ? 'Sign in' : 'Sign in — free trial'}
        className="rounded-lg bg-blue-600 hover:bg-blue-700 px-4 py-1.5 text-white text-sm font-semibold"
        done={(defaultLine) => (
          <div className="text-green-700 dark:text-green-400">
            {greets ? 'Signed in' : 'Signed in — send your message again.'}{defaultLine ? ` ${defaultLine}` : ''}
          </div>
        )}
      />
      <div className="text-xs text-slate-500 dark:text-slate-400">
        <span>Or add your own model:</span>{' '}
        <button type="button" onClick={() => openSettings('models')} className="text-blue-600 dark:text-blue-400 hover:underline">
          Settings → Models
        </button>
      </div>
    </div>
  );
};
