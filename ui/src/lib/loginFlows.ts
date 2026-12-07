/** Per-provider sign-in wiring. Each reuses the daemon's browser-login + poll
 *  flow (the same one Settings uses), so the person signs in without leaving
 *  chat. `chatgpt` = Codex OAuth; `linggen` = linggen.dev account (the Linggen
 *  Cloud models). */
export const LOGIN_FLOWS: Record<string, {
  loginUrl: string;
  statusUrl: string;
  isDone: (data: { authenticated?: boolean; signed_in?: boolean }) => boolean;
  label: string;
}> = {
  chatgpt: {
    loginUrl: '/api/auth/codex/login',
    statusUrl: '/api/auth/codex/status',
    isDone: (d) => !!d.authenticated,
    label: 'Sign in with ChatGPT',
  },
  linggen: {
    loginUrl: '/api/account/login',
    statusUrl: '/api/account',
    isDone: (d) => !!d.signed_in,
    label: 'Sign in',
  },
};
