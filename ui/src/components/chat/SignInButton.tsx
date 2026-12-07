import React from 'react';
import { modelsApi, providerAuth } from '../../lib/endpoints';
import { ringWelcome } from '../../lib/welcomeRing';
import { cn } from '../../lib/cn';
import { LOGIN_FLOWS } from '../../lib/loginFlows';

type LoginState = 'idle' | 'waiting' | 'done';

/** The sign-in button and its flow, used by every chat card that asks for a
 *  sign-in (AuthRequiredBlock, WelcomeCard). When it is done it draws `done`
 *  (with the one line a sign-in leaves when it made another model the
 *  default) and rings for Ling's welcome greeting — the engine decides
 *  whether one is due (src/server/welcome.rs). */
export const SignInButton: React.FC<{
  provider: string;
  label?: string;
  className?: string;
  done: (defaultLine: string | null) => React.ReactNode;
}> = ({ provider, label, className, done }) => {
  const [state, setState] = React.useState<LoginState>('idle');
  const [defaultLine, setDefaultLine] = React.useState<string | null>(null);
  const pollRef = React.useRef<ReturnType<typeof setInterval> | null>(null);
  const flow = LOGIN_FLOWS[provider];

  React.useEffect(() => () => {
    if (pollRef.current) clearInterval(pollRef.current);
  }, []);

  if (!flow) return null;

  const handleLogin = async () => {
    setState('waiting');
    try {
      // The daemon opens the system browser itself; only pop a fallback tab
      // if it explicitly reports it couldn't.
      const out = await providerAuth.login(flow.loginUrl);
      if (out && out.opened === false && out.url) window.open(out.url, '_blank', 'noopener');
    } catch {
      setState('idle');
      return;
    }
    if (pollRef.current) clearInterval(pollRef.current);
    pollRef.current = setInterval(async () => {
      try {
        const data = await providerAuth.status<{ authenticated?: boolean; signed_in?: boolean }>(flow.statusUrl);
        if (flow.isDone(data)) {
          if (pollRef.current) clearInterval(pollRef.current);
          setState('done');
          modelsApi.signedInDefault().then(made => setDefaultLine(made?.line ?? null)).catch(() => {});
          ringWelcome();
        }
      } catch { /* keep polling */ }
    }, 2000);
    // Stop polling after the backend's 5-minute login window.
    setTimeout(() => {
      if (pollRef.current) clearInterval(pollRef.current);
      setState(s => (s === 'waiting' ? 'idle' : s));
    }, 300_000);
  };

  if (state === 'done') return <>{done(defaultLine)}</>;
  return (
    <button
      type="button"
      onClick={handleLogin}
      disabled={state === 'waiting'}
      className={cn('disabled:opacity-60', className)}
    >
      {state === 'waiting' ? 'Waiting for browser login…' : (label ?? flow.label)}
    </button>
  );
};
