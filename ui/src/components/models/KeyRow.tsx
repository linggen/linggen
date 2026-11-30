/**
 * One provider the person pays with a key. Under its head: the key (pasted
 * once; the page only ever learns that it is set), the models the person
 * added — one input that suggests ids from the provider's own list — and the address of a provider the person typed. Ollama is
 * the same row with an address and no key. The ⋯
 * menu removes the provider. Every action calls its route (lib/endpoints `providersApi`).
 */
import React, { useEffect, useState } from 'react';
import { X } from 'lucide-react';
import { providersApi, type PullStatus } from '../../lib/endpoints';
import { confirmDialog } from '../../lib/confirmDialog';
import { W, say } from '../../lib/modelsWords.mts';
import { chatModels, heldDefaults, isChatgpt, isOllama, offersDownload, pullLine, readTyping, suggestionsAsk, type Provider, type Suggestion } from '../../lib/providers.mts';
import { RowMenu, Row, Tag, ghostBtn, hintCls, inputCls, primaryBtn, sectionLabel, sectionRule } from './shell';
import type { Run } from './useProviders';

type Props = {
  provider: Provider;
  open: boolean;
  onToggle: () => void;
  run: Run;
  busy: boolean;
  makeDefault: (modelId: string) => Promise<void>;
  /** The default chat chain, first model first: what the remove confirm names. */
  chain: string[];
  /** Counts the keys saved on this row: a new key is a new question to the provider (ModelInput). */
  keyEpoch?: number;
};

/** The head's second line: the models added, or what is missing. */
function summary(p: Provider): string {
  if (!isOllama(p) && !p.key?.set) return W.noKeyYet;
  const names = chatModels(p).map((m) => m.name);
  return names.length ? names.join(' · ') : W.noModelsAdded;
}

export const KeyRow: React.FC<Props> = (props) => {
  const { provider: p, open, onToggle, run, busy, chain } = props;
  const [keyEpoch, setKeyEpoch] = useState(0);
  const removeProvider = async () => {
    const held = heldDefaults(p, chain);
    const lines = [say(W.removeProviderAsk, { provider: p.label })];
    if (held.first) lines.push(W.removeHoldsDefault);
    if (held.fallbacks.length) lines.push(say(W.removeHoldsFallbacks, { n: held.fallbacks.length }));
    if (await confirmDialog(lines.join(' '))) await run(() => providersApi.remove(p.id));
  };
  return (
    <Row testId={p.provider} name={p.label} way={p.way} subtitle={summary(p)} open={open} onToggle={onToggle}
      tags={<>{p.used_by.includes('chat') && <Tag tone="blue">{W.chat}</Tag>}{p.used_by.includes('live_voice') && <Tag tone="blue">{W.liveVoice}</Tag>}</>}
      right={<RowMenu disabled={busy} items={[{ label: W.removeProvider, run: () => void removeProvider() }]} />}
      detail={isOllama(p) ? <span>{W.free}</span> : p.key?.set ? <span>{say(W.billedBy, { provider: p.label })}</span> : <span className="rounded-md border border-slate-200 bg-white px-2 py-0.5 font-semibold dark:border-white/10 dark:bg-white/5">{W.fillKey}</span>}>
      {!isOllama(p) && <KeyField {...props} onSaved={() => setKeyEpoch((n) => n + 1)} />}
      <Models {...props} keyEpoch={keyEpoch} />
      {!p.listed && <Address {...props} />}
    </Row>
  );
};

/** The key: 已设置密钥 · 更换, or one field to paste it. Removing goes with the provider (⋯). */
const KeyField: React.FC<Props & { onSaved: () => void }> = ({ provider: p, run, busy, onSaved }) => {
  const [text, setText] = useState('');
  const [replacing, setReplacing] = useState(false);
  const save = async () => {
    if (!text.trim()) return;
    if (await run(() => providersApi.setKey(p.id, text.trim()))) {
      setText('');
      setReplacing(false);
      onSaved();
    }
  };
  if (p.key?.conflict) {
    return (
      <div className="flex flex-wrap items-center gap-2" data-testid="key-conflict">
        <span className="text-xs font-semibold text-amber-700 dark:text-amber-300">{W.keyConflict}</span>
        {p.key.can_keep_model_key
          ? <button type="button" className={ghostBtn} disabled={busy} onClick={() => void run(() => providersApi.keepModelKey(p.id))}>{W.keepModelKey}</button>
          : <span className={hintCls}>{W.keysInUse}</span>}
      </div>
    );
  }
  const set = !!p.key?.set;
  return (
    <div className={`${sectionRule} flex flex-wrap items-center gap-2`}>
      <span className={sectionLabel}>{W.keyLabel}</span>
      {set && !replacing ? (
        <span className={`${hintCls} flex items-center gap-1.5`}>
          <span data-testid="key-set">{W.keySet}</span>
          <span aria-hidden>·</span>
          <button type="button" className="font-semibold text-blue-600 hover:text-blue-700 dark:text-blue-400" disabled={busy} onClick={() => setReplacing(true)}>{W.replaceKey}</button>
        </span>
      ) : (
        <>
          <input
            type="password"
            autoComplete="off"
            data-testid="key-input"
            className={`${inputCls} w-64 max-w-full flex-1`}
            placeholder={W.pasteKey}
            aria-label={W.pasteKey}
            value={text}
            onChange={(e) => setText(e.target.value)}
            onKeyDown={(e) => { if (e.key === 'Enter') void save(); }}
          />
          <button type="button" className={primaryBtn} disabled={busy || !text.trim()} onClick={() => void save()}>{W.saveKey}</button>
        </>
      )}
    </div>
  );
};

/** The models: what was added (✕ removes), one input with suggestions, and for a key provider the note that these are chat models. */
export const Models: React.FC<Props> = (props) => {
  // The ChatGPT card has no key: its list of models is the same, its input suggests ChatGPT's own ids.
  const { provider: p, run, busy, makeDefault } = props;
  const added = chatModels(p);
  return (
    <div className={`${sectionRule} grid gap-2 sm:grid-cols-[4rem_minmax(0,1fr)]`}>
      <span className={sectionLabel}>{W.models}</span>
      <div className="min-w-0 flex-1">
        {added.map((m) => (
          <div key={m.id} className="flex items-center gap-2 py-1 text-xs" data-testid="added-model">
            <span className="min-w-0 flex-1 truncate font-semibold" data-no-i18n title={m.model}>{m.name}</span>
            <button type="button" className="text-[11px] font-semibold text-blue-600 hover:text-blue-700 disabled:opacity-50 dark:text-blue-400" disabled={busy || !m.ready} onClick={() => void makeDefault(m.id)}>{W.makeDefault}</button>
            <button type="button" aria-label={say(W.removeModelNamed, { model: m.model })} className="rounded p-0.5 text-slate-400 hover:bg-slate-100 hover:text-red-600 disabled:opacity-50 dark:hover:bg-white/10" disabled={busy} onClick={() => void run(() => providersApi.removeModel(p.id, m.id))}>
              <X size={12} />
            </button>
          </div>
        ))}
        {(p.key?.set || isOllama(p) || isChatgpt(p)) && <ModelInput {...props} />}
        {!p.key?.set && !isOllama(p) && !isChatgpt(p) && !added.length && <p className={hintCls}>{W.keyFirst}</p>}
        {!isOllama(p) && !isChatgpt(p) && <p className={`${hintCls} mt-1`} data-testid="chat-models-note">{W.chatModelsNote}</p>}
      </div>
    </div>
  );
};

/** Type a few letters: the provider's own ids that match are listed; a click adds one.
 *  A full id + Enter adds it even when the list could not be read. The list is
 *  asked again whenever the row opens with another address or key
 *  (`keyEpoch`) — the one place that decides when to ask. */
const ModelInput: React.FC<Props> = ({ provider: p, run, busy, keyEpoch = 0 }) => {
  const [typed, setTyped] = useState('');
  const [list, setList] = useState<Suggestion[] | null | undefined>(undefined);
  const [why, setWhy] = useState<string | undefined>(undefined);
  useEffect(() => {
    let live = true;
    setList(undefined);
    setWhy(undefined);
    providersApi.suggestions(p.id)
      .then((r) => { if (live) { setList(r.models); setWhy(r.why); } })
      .catch(() => { if (live) setList(null); });
    return () => { live = false; };
  }, [suggestionsAsk(p, keyEpoch)]);
  const typing = readTyping(list, typed, p.models.map((m) => m.model), isOllama(p));
  const { shown } = typing;
  const add = async (id: string) => {
    if (!id.trim()) return;
    if (await run(() => providersApi.addModel(p.id, id.trim()))) setTyped('');
  };
  return (
    <div className="relative mt-1" data-testid="model-input">
      <input
        className={`${inputCls} w-72 max-w-full`}
        placeholder={W.modelInput}
        aria-label={W.modelInput}
        value={typed}
        disabled={busy}
        onChange={(e) => setTyped(e.target.value)}
        onKeyDown={(e) => { if (e.key === 'Enter' && typing.enterAdds) void add(typed); }}
      />
      {shown.length > 0 && (
        <div role="listbox" className="absolute left-0 top-8 z-10 w-72 max-w-full rounded-lg border border-slate-200 bg-white p-1 shadow-lg dark:border-white/10 dark:bg-[#1c1c1c]" data-testid="model-suggestions">
          {shown.map((s) => (
            <button key={s.id} type="button" role="option" aria-selected={false} disabled={busy} onClick={() => void add(s.id)} className="block w-full truncate rounded px-2.5 py-1.5 text-left text-xs hover:bg-slate-100 dark:hover:bg-white/10" data-no-i18n>
              {s.id}{s.name && s.name !== s.id && <span className="ml-1.5 text-slate-400">{s.name}</span>}
            </button>
          ))}
        </div>
      )}
      {isOllama(p) && <Download provider={p} list={list} typed={typed} run={run} busy={busy} onDone={() => setTyped('')} />}
      {isOllama(p) && <a href="https://ollama.com/library" target="_blank" rel="noreferrer" className="mt-1 inline-block text-[11px] font-semibold text-blue-600 hover:text-blue-700 dark:text-blue-400" data-testid="browse-ollama">{W.browseOllama}</a>}
      {list === null && <p data-testid="no-suggestions" className={`${hintCls} mt-1`}>{isOllama(p) ? W.ollamaNotRunning : why === 'key_rejected' ? W.keyRejected : W.noSuggestions}</p>}
      {/* Ollama offers a download instead of "add as typed". */}
      {typing.state === 'added' && <p data-testid="already-added" className={`${hintCls} mt-1`}>{typing.names.length > 2 ? say(W.allMatchesAdded, { n: typing.names.length }) : say(W.alreadyAdded, { models: typing.names.join(', ') })}</p>}
      {!isOllama(p) && typing.state === 'none' && <p data-testid="no-match" className={`${hintCls} mt-1`}>{W.noMatch}</p>}
    </div>
  );
};

/** Ollama: a name typed that is not downloaded gets one line and a button; the engine downloads it
 *  (`providersApi.pullStart`), progress is read while it runs, and the model is added when whole. */
const Download: React.FC<{ provider: Props['provider']; list: Suggestion[] | null | undefined; typed: string; run: Run; busy: boolean; onDone: () => void }> = ({ provider: p, list, typed, run, busy, onDone }) => {
  const [pull, setPull] = useState<PullStatus>({ state: 'none' });
  const [error, setError] = useState<'not_running' | 'failed' | null>(null);
  const pulling = pull.state === 'pulling';
  // One read when the row opens (a download may already run), then every second while one does.
  useEffect(() => {
    let live = true;
    const read = () => providersApi.pullStatus(p.id).then((r) => {
      if (!live) return;
      if (r.state === 'failed') setError(r.why);
      if (r.state === 'done') { setError(null); onDone(); void run(async () => providersApi.list()); }
      setPull(r.state === 'pulling' ? r : { state: 'none' });
    }).catch(() => {});
    void read();
    if (!pulling) return () => { live = false; };
    const timer = setInterval(read, 1000);
    return () => { live = false; clearInterval(timer); };
  }, [p.id, pulling]);
  if (pull.state === 'pulling') {
    return (
      <p className={`${hintCls} mt-1 flex items-center gap-2`} data-testid="pulling">
        <span>{say(W.downloading, { model: pull.model, progress: pullLine(pull.completed, pull.total) })}</span>
        <button type="button" className="font-semibold text-blue-600 hover:text-blue-700 dark:text-blue-400" onClick={() => void providersApi.pullCancel(p.id).then(() => setPull({ state: 'none' }))}>{W.cancelDownload}</button>
      </p>
    );
  }
  const start = async () => {
    setError(null);
    try { setPull(await providersApi.pullStart(p.id, typed.trim()).then(() => ({ state: 'pulling', model: typed.trim(), completed: 0, total: 0 }) as PullStatus)); } catch { setError('failed'); }
  };
  return (
    <>
      {offersDownload(p, list, typed) && (
        <p className={`${hintCls} mt-1 flex items-center gap-2`} data-testid="not-downloaded">
          <span>{W.notOnThisMac}</span>
          <button type="button" className={ghostBtn} disabled={busy} onClick={() => void start()}>{W.download}</button>
        </p>
      )}
      {error && <p className={`${hintCls} mt-1 text-red-600`} data-testid="download-failed">{error === 'not_running' ? W.downloadNotRunning : W.downloadFailed}</p>}
    </>
  );
};

const Address: React.FC<Props> = ({ provider: p, run, busy }) => {
  const [url, setUrl] = useState(p.url);
  return (
        <div data-testid="provider-address" className={`${sectionRule} sm:pl-[4.5rem]`}>
          <div className={hintCls}>{W.address}</div>
          <div className="mt-1 flex flex-wrap items-center gap-2">
            <input className={`${inputCls} w-64 max-w-full flex-1 font-mono`} aria-label={W.address} value={url} onChange={(e) => setUrl(e.target.value)} />
            <button type="button" className={ghostBtn} disabled={busy || !url.trim() || url.trim() === p.url} onClick={() => void run(async () => providersApi.setAddress(p.id, url.trim(), !p.key?.set || (await confirmDialog(W.keepKeyAsk))))}>{W.saveAddress}</button>
          </div>
          <div className={`${hintCls} mt-1`}>{p.key ? W.addressNote : W.addressNoteNoKey}</div>
        </div>
  );
};
