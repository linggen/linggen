// Consent and the hint follow the signed-in person on this browser, not a talk.
type StoragePort = Pick<Storage, 'getItem' | 'setItem'>;

export function createTalkPreferences(storage: () => StoragePort) {
  const seen = new Set<string>();
  const asking = new Map<string, Promise<boolean>>();
  const key = (kind: string, person: string) => `linggen.voice.${kind}.v1:${person}`;
  const has = (id: string) => {
    if (seen.has(id)) return true;
    try { return storage().getItem(id) === '1'; } catch { return false; }
  };
  const remember = (id: string) => {
    seen.add(id);
    try { storage().setItem(id, '1'); } catch { /* use in-page memory */ }
  };
  return {
    consent(person: string, ask: () => Promise<boolean>): boolean | Promise<boolean> {
      const id = key('consent', person);
      if (has(id)) return true;
      const pending = asking.get(id);
      if (pending) return pending;
      const answer = ask().then(yes => {
        if (yes) remember(id);
        return yes;
      }).finally(() => asking.delete(id));
      asking.set(id, answer);
      return answer;
    },
    claimHint(person: string): boolean {
      const id = key('headphones', person);
      if (has(id)) return false;
      remember(id);
      return true;
    },
  };
}
