// The Linggen Cloud sign-in a turn needed: never signed in, or a sign-in that
// expired. Read from the engine's two fixed texts (crates/linggen-engine
// provider/models/mod.rs `check_provider_auth`), pinned by tests/authRequired.test.mts.
export type LinggenAuth = 'signed_out' | 'expired';

export function linggenAuth(message: string): LinggenAuth {
  return /sign-in expired/i.test(message) ? 'expired' : 'signed_out';
}
