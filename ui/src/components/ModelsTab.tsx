/**
 * Settings → Models: 「Default model」, the Linggen Cloud row, then
 * 「Providers」, always open (key providers, Ollama, the ChatGPT sign-in once added). The page draws what
 * the engine answers (`GET /api/providers`) and decides nothing: every button
 * calls its route and the list is redrawn from the answer (models/useProviders).
 * What a key provider shows, and how, is models/KeyRow; the words are
 * lib/modelsWords.mts; reading the answer is lib/providers.mts.
 */
import React, { useCallback, useEffect, useMemo, useState } from 'react';
import { Plus } from 'lucide-react';
import type { ModelMove } from '../types';
import type { UseEdit, Uses } from '../lib/modelUses';
import { useServerStore } from '../stores/serverStore';
import { modelsApi, providersApi, usesApi } from '../lib/endpoints';
import { W, say } from '../lib/modelsWords.mts';
import { fetchRunning } from '../lib/localDownload.mts';
import { isChatgpt, isOllama, ownProviders, readyToUse, sameAddress, type Preset, type ProvidersAnswer } from '../lib/providers.mts';
import { AddProvider, type Typed } from './models/AddProvider';
import { DefaultCard } from './models/DefaultCard';
import { KeyRow } from './models/KeyRow';
import { ChatgptRow, signInChatgpt } from './models/ChatgptRow';
import { ReadyRow } from './models/ReadyRows';
import { cardCls, headingCls, hintCls, linkBtn } from './models/shell';
import { useProviders } from './models/useProviders';

export const ModelsTab: React.FC<{
  /** Read the config again: a route of the engine changed it (Settings holds one copy). */
  reload: () => Promise<void>;
}> = ({ reload }) => {
  const { answer, loadFailed, problem, busy, load, run } = useProviders(reload);
  const [uses, setUses] = useState<Uses | null>(null);
  const [usesFailed, setUsesFailed] = useState(false);
  const loadUses = useCallback(async () => {
    try {
      setUses(await usesApi.list());
      setUsesFailed(false);
    } catch {
      setUsesFailed(true);
    }
  }, []);
  useEffect(() => { if (!busy) void loadUses(); }, [answer, busy, loadUses]);
  // A local model downloading: read the defaults again every 2 s until it is ready or stopped.
  useEffect(() => {
    if (!fetchRunning(uses)) return;
    const timer = setTimeout(() => void loadUses(), 2000);
    return () => clearTimeout(timer);
  }, [uses, loadUses]);
  const [open, setOpen] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  // The own-providers fold: shut unless a provider has a problem, until the person decides.
  // A sign-in that made another model the default: one line says so.
  const [signInLine, setSignInLine] = useState<string | null>(null);

  // The engine's note on a ChatGPT built-in whose family moved (`/api/models`).
  const runtimeModels = useServerStore((s) => s.runtimeModels);
  const refreshRuntimeModels = () => { void useServerStore.getState().refreshRuntimeModels(); };
  useEffect(refreshRuntimeModels, []);
  const moved = useMemo(() => Object.fromEntries(runtimeModels.map((m) => [m.id, m.moved as ModelMove | undefined])), [runtimeModels]);

  /** A sign-in, sign-out or stay happened: read the list again, and say what it made the default. */
  const signedInChanged = async () => {
    await run(() => providersApi.list());
    refreshRuntimeModels();
    const made = await modelsApi.signedInDefault().catch(() => null);
    if (!made) return;
    await reload();
    setSignInLine(made.line);
  };

  const pickUse = (edit: UseEdit) => run(async () => {
    setUses(await usesApi.put(edit));
    setUsesFailed(false);
    if (edit.use === 'chat' || edit.use === 'chat_fallbacks') return providersApi.list();
  }).then(() => undefined);
  const makeDefault = (choice: string) => pickUse({ use: 'chat', choice });

  /** 用 ChatGPT 登录: the existing browser sign-in; on success the provider row appears, opened. */
  const addChatgpt = async () => {
    if (!(await signInChatgpt().catch(() => false))) return;
    const made = await providersApi.list();
    await signedInChanged();
    const row = made.providers.find(isChatgpt);
    if (row) setOpen(row.id);
    setAdding(false);
  };

  /** A preset and its key: the provider is filed only now, with the key; the row opens. */
  const addPreset = async (preset: Preset, key: string) => {
    const find = (a: ProvidersAnswer) => a.providers.find((p) => (p.way === 'key' || isOllama(p)) && p.provider === preset.name && sameAddress(p.url, preset.url));
    let made: ProvidersAnswer | void = undefined;
    const done = await run(async () => {
      made = await providersApi.create(preset.label);
      const row = find(made);
      return row && key ? (made = await providersApi.setKey(row.id, key)) : made;
    });
    const row = done && made ? find(made as ProvidersAnswer) : undefined;
    if (row) setOpen(row.id);
    if (done) setAdding(false);
  };

  /** 其他…: file the typed provider, then its key; the row opens. */
  const addTyped = async (typed: Typed) => {
    let made: ProvidersAnswer | void = undefined;
    const done = await run(async () => {
      made = await providersApi.createTyped(typed.name, typed.url, typed.style);
      const row = made.providers.find((p) => p.way === 'key' && sameAddress(p.url, typed.url));
      return row ? providersApi.setKey(row.id, typed.key) : made;
    });
    const row = done && made ? (made as ProvidersAnswer).providers.find((p) => p.way === 'key' && sameAddress(p.url, typed.url)) : undefined;
    if (row) setOpen(row.id);
    if (done) setAdding(false);
  };

  if (loadFailed && !answer) {
    return (
      <section className={cardCls}>
        <p data-testid="providers-load-failed" className="text-xs text-red-600 dark:text-red-400">
          <span>{W.providersFailed}</span>{' '}
          <button type="button" className="underline" onClick={() => void load()}>{W.retry}</button>
        </p>
      </section>
    );
  }
  if (!answer) return <p className={hintCls}>{W.loading}</p>;

  const { providers } = answer;
  const chain = uses?.chain ?? [];
  // Ollama is offered once, whatever address its row has; a key preset once per address.
  const addable = answer.presets.filter((p) => (p.way === 'key' || p.way === 'local' || p.way === 'subscription') && !providers.some((q) => q.way === p.way && q.provider === p.name && (p.way !== 'key' || sameAddress(q.url, p.url))));
  const connected = ownProviders(providers).filter((p) => p.connected).length;
  return (
    <div className="space-y-6" data-testid="models-page">
      <DefaultCard view={uses} busy={busy} failed={usesFailed} retry={() => void loadUses()} pick={(edit) => void pickUse(edit)} />
      {problem && <p role="alert" data-testid="models-problem" className="text-xs text-red-600 dark:text-red-400">{problem}</p>}
      {signInLine && <p data-testid="signed-in-default" className="text-xs text-green-700 dark:text-green-400">{signInLine}</p>}
      <section className={cardCls} data-testid="ready-to-use">
        <div className="space-y-1.5">
          {readyToUse(providers).map((p) => <ReadyRow key={p.id} provider={p} changed={signedInChanged} run={run} busy={busy} makeDefault={makeDefault} open={open === p.id} onToggle={() => setOpen(open === p.id ? null : p.id)} />)}
        </div>
      </section>
      <section className={cardCls} data-testid="own-providers">
        <div className="flex items-center gap-2">
          <h2 className={headingCls}>{W.ownProviders}</h2>
          <span className={hintCls}>{say(W.nConnected, { n: connected })}</span>
        </div>
        {(
          <div className="mt-3">
            <div className="flex flex-wrap items-baseline justify-between gap-2">
              <p className={`${hintCls} min-w-0`}>{W.providersHint}</p>
              <button type="button" data-testid="add-provider-button" className={`${linkBtn} flex items-center gap-1`} onClick={() => setAdding(!adding)}>
                <Plus size={12} />{W.addProvider}
              </button>
            </div>
            <div className="mt-4">
              {adding && <AddProvider presets={addable} busy={busy} onAdd={(p, k) => void addPreset(p, k)} onTyped={(t) => void addTyped(t)} onSignIn={addChatgpt} onClose={() => setAdding(false)} />}
              <div className="space-y-1.5">
                {ownProviders(providers).map((p) => isChatgpt(p) ? (
                  <ChatgptRow key={p.id} provider={p} moved={moved} changed={signedInChanged} run={run} busy={busy} open={open === p.id} onToggle={() => setOpen(open === p.id ? null : p.id)} chain={chain} makeDefault={makeDefault} />
                ) : (
                  <KeyRow key={p.id} provider={p} open={open === p.id} onToggle={() => setOpen(open === p.id ? null : p.id)} run={run} busy={busy} makeDefault={makeDefault} chain={chain} />
                ))}
              </div>
            </div>
          </div>
        )}
      </section>
    </div>
  );
};
