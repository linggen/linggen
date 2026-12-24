// Provider wire only. The caller owns grants, reconnects, chat turns and playback.
// Realtime follows Lingyu's scripts/live.mjs (Alibaba); hear/speak follow the S0 probes.
import { CAPTION_NAMES, HEARING_CONTEXT, notTheirWords } from './hearing-context.js';
import { encodeWav, SPEECH_RATE, toBase64 } from './hold-to-talk.js';

export const MIC_PIECE_MS = 100;
const MIC_PIECE_SAMPLES = SPEECH_RATE * MIC_PIECE_MS / 1000;
export const VOICE_RATE = 24000;
const LING_VOICE = 'longanqian_v3.1';
const ASR = 'qwen3-asr-flash-realtime';
const TTS = 'qwen-audio-3.1-tts-flash';
const ROOT = 'wss://ap-southeast-1.maas.qwencloudapi.com/api-ws/v1';

const isObject = value => value !== null && typeof value === 'object' && !Array.isArray(value);
const isText = value => typeof value === 'string' && value.length > 0;
const amount = value => Number.isFinite(value) && value >= 0 ? value : 0;
const offset = value => Number.isFinite(value) && value >= 0 ? value : null;
const mic = audio => ({ type: 'input_audio_buffer.append', audio });
const reply = () => ({ type: 'response.create' });
const session = fields => ({ type: 'session.update', session: fields });
const toolFields = tools => ({ tools: tools.map(t => ({ ...t, type: 'function' })), tool_choice: 'auto' });
const message = (role, text, after) => ({
  type: 'conversation.item.create', ...(isText(after) ? { previous_item_id: after } : {}),
  item: { type: 'message', role, content: [{ type: 'input_text', text }] },
});

function frameObject(data) {
  if (data instanceof ArrayBuffer || ArrayBuffer.isView(data)) data = new TextDecoder().decode(data);
  if (typeof data === 'string') {
    try { data = JSON.parse(data); } catch { return null; }
  }
  return isObject(data) ? data : null;
}

// Only the silent check asks for words alone, so the reply itself says which one it is.
const isSilent = response => Array.isArray(response?.modalities) && response.modalities.length === 1 && response.modalities[0] === 'text';

function usageOfTalk(usage) {
  return {
    text_in: amount(usage.input_tokens_details?.text_tokens), audio_in: amount(usage.input_tokens_details?.audio_tokens),
    text_out: amount(usage.output_tokens_details?.text_tokens), audio_out: amount(usage.output_tokens_details?.audio_tokens),
  };
}

// Add the dialect's usage event (event.usage) into its own total, across sockets.
// Seed with the same dialect's noUsage(); never guess missing token splits.
export function addUsage(sum, usage) {
  return Object.fromEntries(Object.keys(sum).map(field => [field, sum[field] + amount(usage?.[field])]));
}

export const talk = Object.freeze({
  micRate: SPEECH_RATE,
  voiceRate: VOICE_RATE,
  noUsage: () => usageOfTalk({}),
  // The grant supplies the URL. Send setup after `greeted`, and mic after `ready`.
  setup: ({ instruction, tools = [] }) => session({
    modalities: ['text', 'audio'], voice: LING_VOICE,
    audio: { input: { format: { type: 'pcm', sample_rate: SPEECH_RATE } }, output: { format: { type: 'pcm', sample_rate: VOICE_RATE } } },
    input_audio_transcription: { model: ASR, corpus: { vocabulary: CAPTION_NAMES } }, turn_detection: { type: 'smart_turn' },
    instructions: instruction, ...(tools.length ? toolFields(tools) : {}),
  }),
  change: ({ instruction, tools = [] }) => [session({ instructions: instruction, ...toolFields(tools) })],
  mic,
  text: text => [message('user', text), reply()],
  tool: (answers, goOn) => answers.map(a => ({ type: 'conversation.item.create', item: { type: 'function_call_output', call_id: a.id, output: a.output } })).concat(goOn ? [reply()] : []),
  stop: () => [{ type: 'response.cancel' }],
  nudge: () => [reply()],
  // A reply nobody hears: words only, its own instruction in place of the session's (measured 2026-12-22: about 0.5 s and
  // 750 tokens; the session's tools stay in force, a list of its own is ignored). Refused while another reply is being made.
  silent: instructions => [{ type: 'response.create', response: { modalities: ['text'], instructions, tool_choice: 'auto' } }],
  note: text => [message('system', text), reply()],
  aside: text => [message('system', text)],
  cut: (after, { heard, unheard }) => [message('user', cutText(heard, unheard), after)],
  forget: ids => ids.map(id => ({ type: 'conversation.item.delete', item_id: id })),
  meaning(data) {
    const frame = frameObject(data);
    switch (frame?.type) {
      case 'session.created': return [{ kind: 'greeted' }];
      case 'session.updated': return [{ kind: 'ready' }];
      case 'input_audio_buffer.speech_started': return [{ kind: 'student_starts', at_ms: offset(frame.audio_start_ms) }, { kind: 'cut_off' }];
      case 'input_audio_buffer.speech_stopped': return frame.reason === 'turn_invalid' ? [{ kind: 'turn_withdrawn' }] : [];
      case 'input_audio_buffer.committed': return [{ kind: 'student_done', after: isText(frame.previous_item_id) ? frame.previous_item_id : null }];
      case 'conversation.item.created': {
        const item = frame.item;
        return isText(item?.id) && (item.role === 'assistant' || item.type === 'function_call') ? [{ kind: 'ling_item', id: item.id }] : [];
      }
      case 'conversation.item.input_audio_transcription.completed': return isText(frame.transcript) ? [{ kind: 'student_text', text: frame.transcript }] : [];
      case 'response.created': return [{ kind: isSilent(frame.response) ? 'silent_starts' : 'ling_starts' }];
      case 'response.audio_transcript.delta': return isText(frame.delta) ? [{ kind: 'ling_text', text: frame.delta }] : [];
      case 'response.audio.delta': return isText(frame.delta) ? [{ kind: 'ling_audio', data: frame.delta, rate: VOICE_RATE }] : [];
      case 'response.function_call_arguments.done': return isText(frame.call_id) && isText(frame.name) ? [{ kind: 'tool_call', id: frame.call_id, ...(isText(frame.item_id) ? { item: frame.item_id } : {}), name: frame.name, args: isText(frame.arguments) ? frame.arguments : '{}' }] : [];
      case 'response.done': {
        const out = [frame.response?.status === 'cancelled' ? { kind: 'turn_over', cut: true } : { kind: 'turn_over' }];
        if (isObject(frame.response?.usage)) out.push({ kind: 'usage', usage: usageOfTalk(frame.response.usage) });
        return out;
      }
      case 'error': return frame.error?.param === 'response.cancel' ? [] : [{ kind: 'refused', ...(frame.error?.param === 'response.create' ? { reply: true } : {}) }];
      default: return [];
    }
  },
});

export const hear = Object.freeze({
  model: ASR,
  micRate: SPEECH_RATE,
  url: key => `${ROOT}/realtime?model=${ASR}&api_key=${encodeURIComponent(key)}`,
  noUsage: () => ({ seconds: 0 }),
  setup: () => session({
    input_audio_format: 'pcm', sample_rate: SPEECH_RATE,
    input_audio_transcription: { corpus: { text: HEARING_CONTEXT } },
    // As measured in S0 (clean synthesized speech). Unproven in a real room:
    // tune threshold and silence by ear with a person and a fan (slice S7).
    turn_detection: { type: 'server_vad', threshold: 0, silence_duration_ms: 500 },
  }),
  mic,
  finish: () => ({ type: 'session.finish' }),
  meaning(data) {
    const frame = frameObject(data);
    switch (frame?.type) {
      case 'session.created': return [{ kind: 'greeted' }];
      case 'session.updated': return [{ kind: 'ready' }];
      case 'input_audio_buffer.speech_started': return [{ kind: 'speech_started', at_ms: offset(frame.audio_start_ms) }];
      case 'input_audio_buffer.speech_stopped': return [{ kind: 'speech_stopped', at_ms: offset(frame.audio_end_ms) }];
      case 'conversation.item.input_audio_transcription.completed': return [{
        kind: 'transcript', text: typeof frame.transcript === 'string' && !notTheirWords(frame.transcript) ? frame.transcript.trim() : '',
        heardInAll: amount(frame.usage?.duration),
      }];
      case 'conversation.item.input_audio_transcription.failed': return [{ kind: 'transcription_failed' }];
      case 'error': return [{ kind: 'refused' }];
      default: return [];
    }
  },
});

const taskFrame = (action, task_id, payload) => ({ header: { action, task_id, streaming: 'duplex' }, payload });
export const speak = Object.freeze({
  model: TTS,
  voiceRate: VOICE_RATE,
  url: key => `${ROOT}/inference?api_key=${encodeURIComponent(key)}`,
  noUsage: () => ({ characters: 0 }),
  run: id => taskFrame('run-task', id, {
    task_group: 'audio', task: 'tts', function: 'SpeechSynthesizer', model: TTS,
    parameters: { text_type: 'PlainText', voice: LING_VOICE, format: 'pcm', sample_rate: VOICE_RATE }, input: {},
  }),
  text: (id, text) => taskFrame('continue-task', id, { input: { text: text.trimEnd() + ' ' } }),
  finish: (id, cancel = false) => taskFrame('finish-task', id, { input: cancel ? { directive: 'cancel' } : {} }),
  meaning(data) {
    if (data instanceof ArrayBuffer || ArrayBuffer.isView(data)) return [{ kind: 'audio', data, rate: VOICE_RATE }];
    const frame = frameObject(data);
    const id = frame?.header?.task_id;
    if (!isText(id)) return [];
    switch (frame.header.event) {
      case 'task-started': return [{ kind: 'task_started', id }];
      case 'task-finished': return [{ kind: 'task_finished', id, usage: { characters: amount(frame.payload?.usage?.characters) } }];
      case 'task-failed': return [{ kind: 'task_failed', id }];
      default: return [];
    }
  },
});

const browserSocket = url => new WebSocket(url);
function wireSocket(url, openSocket, onEvent, onMessage) {
  const ws = openSocket(url);
  ws.binaryType = 'arraybuffer';
  ws.onopen = () => onEvent({ kind: 'socket_open' });
  ws.onmessage = ({ data }) => onMessage(data);
  ws.onerror = () => onEvent({ kind: 'socket_error' });
  ws.onclose = ({ code }) => onEvent({ kind: 'socket_closed', code });
  return {
    send(frame) {
      if (ws.readyState !== 1) return false;
      ws.send(JSON.stringify(frame));
      return true;
    },
    close() {
      ws.onopen = ws.onmessage = ws.onerror = ws.onclose = null;
      ws.close();
    },
  };
}

// Talk's caller chooses when to send its frames. Socket notifications never expose the URL.
export function openTalkSocket(url, { onEvent, openSocket = browserSocket }) {
  return wireSocket(url, openSocket, onEvent, data => {
    for (const event of talk.meaning(data)) onEvent(event);
  });
}

// `append` takes mono 16 kHz floats (e.g. one 100 ms mic piece). No buffering
// before ready or between calls: a larger piece is split, a smaller one sent at once.
// The service tells the seconds heard since the connection began, on every line: each line's `usage` is what came since the last.
export function openHearSocket(key, { onEvent, openSocket = browserSocket }) {
  let ready = false;
  let greeted = false;
  let told = 0;
  const wire = wireSocket(hear.url(key), openSocket, onEvent, data => {
    for (const event of hear.meaning(data)) {
      if (event.kind === 'greeted' && !greeted) greeted = wire.send(hear.setup());
      if (event.kind === 'ready') ready = true;
      if (event.kind !== 'transcript') { onEvent(event); continue; }
      const { heardInAll, ...line } = event;
      onEvent({ ...line, usage: { seconds: Math.max(0, heardInAll - told) } });
      told = Math.max(told, heardInAll);
    }
  });
  return {
    append(samples) {
      if (!ready || !samples.length) return false;
      for (let at = 0; at < samples.length; at += MIC_PIECE_SAMPLES) {
        const pcm = encodeWav(samples.subarray(at, at + MIC_PIECE_SAMPLES)).subarray(44);
        if (!wire.send(hear.mic(toBase64(pcm)))) return false;
      }
      return true;
    },
    finish() { ready = false; return wire.send(hear.finish()); },
    close: wire.close,
  };
}

// Start after `socket_open`. One task at a time: audio is untagged, so reuse
// only after its terminal event. Text and finish may queue while run-task starts.
// `dropAudio` should cut the player's queue, even if the provider already finished.
export function openSpeakSocket(key, { onEvent, dropAudio = () => {}, openSocket = browserSocket, newTaskId = () => crypto.randomUUID().replace(/-/g, '') }) {
  let task = null;
  const wire = wireSocket(speak.url(key), openSocket, onEvent, data => {
    for (const event of speak.meaning(data)) {
      if (!task) continue;
      if (event.kind === 'audio') {
        if (task.started && !task.cancelled) onEvent({ ...event, id: task.id });
        continue;
      }
      if (event.id !== task.id) continue;
      if (event.kind === 'task_started') {
        if (task.started) continue;
        task.started = true;
        for (const frame of task.pending) wire.send(frame);
        task.pending = [];
      } else {
        event.cancelled = task.cancelled;
        task = null;
      }
      onEvent(event);
    }
  });
  function send(frame) {
    if (task.started) return wire.send(frame);
    task.pending.push(frame);
    return true;
  }
  return {
    start() {
      if (task) return null;
      const id = newTaskId();
      if (!wire.send(speak.run(id))) return null;
      task = { id, started: false, finishing: false, cancelled: false, pending: [] };
      return id;
    },
    text(text) {
      return Boolean(task && !task.finishing && !task.cancelled && text.trim() && send(speak.text(task.id, text)));
    },
    finish() {
      if (!task || task.finishing || task.cancelled) return false;
      task.finishing = true;
      return send(speak.finish(task.id));
    },
    cancel() {
      let sent = false;
      if (task && !task.cancelled) {
        task.cancelled = true;
        task.pending = [];
        sent = send(speak.finish(task.id, true));
      }
      dropAudio();
      return sent;
    },
    close() { task = null; wire.close(); dropAudio(); },
  };
}

// Lingyu's conservative estimate of what reached the ear; callers cap `unheard`
// for their own transport. `pace` is characters/ms from the last whole reply.
const ALMOST_ALL_MS = 1000;
const FIRST_PACE = 0.005;
export const SOUND_LATE_MS = 300;
const inWord = ch => ch !== undefined && ch > ' ' && ch < '\u2e80';
export function heardOf({ text, spokenMs, leftMs, whole, pace }) {
  if (whole && leftMs < ALMOST_ALL_MS) return { heard: text, unheard: '' };
  const heardMs = Math.max(0, spokenMs - leftMs - SOUND_LATE_MS);
  const rate = whole && spokenMs > 0 ? text.length / spokenMs : pace || FIRST_PACE;
  let at = Math.min(text.length, Math.floor(heardMs * rate));
  while (at > 0 && inWord(text[at - 1]) && inWord(text[at])) at--;
  if (/[\uD800-\uDBFF]/.test(text[at - 1] ?? '') && /[\uDC00-\uDFFF]/.test(text[at] ?? '')) at--;
  return { heard: text.slice(0, at).trim(), unheard: text.slice(at).trim() };
}
const cutText = (heard, unheard) => '[cut off] Your voice stopped here. '
  + (heard ? 'The last words the student heard: "…' + heard.slice(-80) + '"' : 'The student heard nothing of it.')
  + ' They did not hear: "' + unheard + '" If they only show that they follow (yes, okay, right, no, hm) or say nothing, say what they did not hear, from there, without starting again. If they answer, ask or tell you something, respond to that.';

// Only listening: a bare “no” counts; an objection (“no, no”, “不对”) does not.
const FOLLOWS = /^(?:(?:(?:yes|yeah|yep|yup|uh huh|uh|um|huh|aha|ah+|oh+|m+h+m+|m+|h+m+|okay|ok|right|all right|alright|sure|good|very good|great|nice|cool|fine|wow|true|exactly|absolutely|definitely|of course|really|interesting|i see|i know|i understand|i agree|i think so too|i think so|understood|got it|makes sense|go on|please|that s (?:right|true|good|nice|great|interesting))\b|嗯|哦|噢|喔|啊|呃|唔|哈|对的|对|是的|是啊|是吗|是|好的|好吧|好|行|可以|没错|明白了|明白|懂了|知道了|我知道|我明白|了解|原来如此|继续|接着说|真的吗|真的|当然|有道理|同意|うん|ん)\s*)+$/;
const ONE_NO = /^(?:no|nope|nah|不是|不|没有)$/;
export function isListening(text) {
  const words = String(text || '').toLowerCase().replace(/[\s!-/:-@[-`{-~\u00a1-\u00bf\u2010-\u2027\u3000-\u303f\uff00-\uff20]+/g, ' ').trim();
  return FOLLOWS.test(words) || ONE_NO.test(words);
}
