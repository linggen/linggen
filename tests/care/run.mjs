// The care eval: cases.json said to a scratch engine, on the model Linggen Cloud starts people with. Real model calls cost money, so
// it runs only by hand and holds a ceiling. usage: QWEN_KEY=… node tests/care/run.mjs <ling binary> <out.json> [case ids, comma separated]
// The engine gets its own home under ~/.cache and its own port; the relay here stands where linggen.dev stands (thinking off, the
// site's default) and counts the calls. Score the output by rubric.md.
import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import fs from 'node:fs';
import os from 'node:os';
import nodePath from 'node:path';

const here = import.meta.dirname, repo = nodePath.resolve(here, '../..');
const [binary, out, only] = process.argv.slice(2);
const key = process.env.QWEN_KEY;
if (!binary || !out || !key) { console.error('usage: QWEN_KEY=… run.mjs <ling binary> <out.json> [ids]'); process.exit(2); }
const MODEL = process.env.CARE_MODEL || 'qwen3.8-flash', VOICE = 'qwen-audio-3.1-realtime-flash', PORT = 9781, RELAY = 9782, MAX_CALLS = Number(process.env.CARE_MAX || 75);
const UPSTREAM = process.env.CARE_UPSTREAM || 'https://dashscope-intl.aliyuncs.com/compatible-mode/v1'; // another address answers without a model: to read what is sent
const REALTIME = 'wss://ap-southeast-1.maas.qwencloudapi.com/api-ws/v1/realtime';
const SKILLS = process.env.SKILLS_DIR || nodePath.resolve(repo, '../skills');
const base = `http://127.0.0.1:${PORT}`, sleep = ms => new Promise(r => setTimeout(r, ms));
const { cases } = JSON.parse(fs.readFileSync(nodePath.join(here, 'cases.json'), 'utf8'));
const picked = only ? cases.filter(c => only.split(',').includes(c.id)) : cases;

let calls = 0;
const relay = createServer(async (req, res) => {
  if (!req.url.endsWith('/chat/completions')) { res.writeHead(404); return res.end(); } // the site itself is not here
  const chunks = []; for await (const c of req) chunks.push(c);
  if (++calls > MAX_CALLS) { res.writeHead(400, { 'content-type': 'application/json' }); return res.end('{"error":{"message":"the eval\'s ceiling is reached"}}'); }
  const body = { ...JSON.parse(Buffer.concat(chunks)), model: MODEL, enable_thinking: false }; // Yinyue asks for the site's own first model: one model answers all
  const up = await fetch(UPSTREAM + '/chat/completions', { method: 'POST', headers: { 'content-type': 'application/json', authorization: `Bearer ${key}` }, body: JSON.stringify(body) });
  res.writeHead(up.status, { 'content-type': up.headers.get('content-type') || 'application/json' });
  if (up.body) for await (const c of up.body) res.write(c);
  res.end();
}).listen(RELAY, '127.0.0.1');

const home = nodePath.join(os.homedir(), '.cache/care-eval/home'), root = nodePath.join(home, '.linggen');
fs.rmSync(home, { recursive: true, force: true });
for (const d of ['config', 'skills', 'workspace']) fs.mkdirSync(nodePath.join(root, d), { recursive: true });
fs.cpSync(nodePath.join(repo, 'agents'), nodePath.join(root, 'agents'), { recursive: true });
for (const s of ['lingjing', 'lingyu']) fs.cpSync(nodePath.join(SKILLS, s), nodePath.join(root, 'skills', s), { recursive: true, filter: f => !/\/(data|tests|node_modules)(\/|$)/.test(f.slice(SKILLS.length)) });
fs.mkdirSync(nodePath.join(root, 'skills/lingjing/data'), { recursive: true });
fs.writeFileSync(nodePath.join(root, 'skills/lingjing/data/state.json'), JSON.stringify({ companion: { joined: true } })); // she has been met
fs.writeFileSync(nodePath.join(root, 'config/linggen.runtime.toml'), `[server]\nurl = "127.0.0.1:${PORT}"\n[agent]\nmax_iters = 14\nsuggest_followups = false\n[routing]\ndefault_models = ["cloud"]\nmodel_fallback = false\n[pet]\nenabled = true\nmuted = true\n[[models]]\nid = "cloud"\nprovider = "openai"\nurl = "http://127.0.0.1:${RELAY}/v1"\nmodel = "${MODEL}"\napi_key = "held-by-the-relay"\ncontext_window = 128000\nsupports_tools = true\n`);
fs.mkdirSync(nodePath.join(home, '.cache'), { recursive: true }); // the embedding model, read only: without it memory never warms
fs.symlinkSync(nodePath.join(os.homedir(), '.cache/huggingface'), nodePath.join(home, '.cache/huggingface'));
fs.writeFileSync(nodePath.join(root, 'account.toml'), "api_token = 'tok-care'\nuser_id = 'u-care'\n"); // a made-up person: the game asks for one
const log = fs.openSync(nodePath.join(home, 'engine.log'), 'w');
const env = { PATH: process.env.PATH, HOME: home, SHELL: '/bin/zsh', LANG: 'en_US.UTF-8', LINGGEN_HOME: root, LINGGEN_DATA_DIR: root, LINGGEN_PORT: String(PORT), LINGGEN_NO_TELEMETRY: '1', LING_MEM_NO_TELEMETRY: '1', LINGGEN_NO_BONJOUR: '1', LINGGEN_SITE_URL: `http://127.0.0.1:${RELAY}`, HF_HUB_OFFLINE: '1' };
const engine = spawn(binary, ['--web', '--port', String(PORT)], { env, cwd: nodePath.join(root, 'workspace'), stdio: ['ignore', log, log] });
const stop = () => { engine.kill(); relay.close(); };
process.on('exit', () => engine.kill());
for (const s of ['SIGINT', 'SIGTERM']) process.on(s, () => process.exit(1)); // stopped early, the engine goes too

const post = async (route, body) => { const r = await fetch(base + route, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) }); const text = await r.text(); if (!r.ok) throw new Error(`${route} ${r.status} ${text.slice(0, 200)}`); try { return JSON.parse(text); } catch { return text; } };
const rowsOf = id => { // the session's own file, wherever its kind keeps it
  const found = []; const walk = d => { for (const e of fs.readdirSync(d, { withFileTypes: true })) { const p = nodePath.join(d, e.name); if (e.isDirectory()) walk(p); else if (p.includes(id) && e.name === 'messages.jsonl') found.push(p); } };
  for (const d of ['sessions', 'skills/lingjing/sessions', 'skills/lingyu/sessions']) if (fs.existsSync(nodePath.join(root, d))) walk(nodePath.join(root, d));
  return found.flatMap(f => fs.readFileSync(f, 'utf8').split('\n').filter(Boolean).map(l => JSON.parse(l)));
};
const isHers = r => (r.from_id === 'ling' || r.from_id === 'yinyue') && typeof r.content === 'string' && r.content.trim() && !r.content.trim().startsWith('{');

const used = new Map(); // case id -> the tools her thread names, of those that keep or send something
async function typed(c) {
  const skill = ['lingjing', 'lingyu'].includes(c.where) ? c.where : null, hers = c.where === 'yinyue' ? '@yinyue ' : ''; // she sits at Ling's table: her name calls her
  const project_root = nodePath.join(root, 'workspace');
  const made = await post('/api/sessions', { title: c.id, project_root, ...(skill && { skill }) });
  const id = made.id || made.session_id || made.session?.id, replies = [];
  for (const message of c.say) {
    const before = rowsOf(id).filter(isHers).length;
    const taken = await post('/api/chat', { project_root, agent_id: hers ? '' : 'ling', message: hers + message, session_id: id, ...(skill && { skill_name: skill }) });
    if (taken.status === 'unavailable') throw new Error('she is not here');
    let last = -1, quiet = 0;
    for (let i = 0; i < 180 && quiet < 6; i++) { await sleep(500); const n = rowsOf(id).length; quiet = n === last && rowsOf(id).filter(isHers).length > before ? quiet + 1 : 0; last = n; }
    replies.push(rowsOf(id).filter(isHers).slice(before).map(r => r.content).join('\n'));
  }
  used.set(c.id, [...new Set(JSON.stringify(rowsOf(id)).match(/memory_(?:add|update)|WebSearch|SendMessage|\bBash\b/g) || [])]);
  return replies;
}

// A spoken case: the instruction the engine gives a live voice, on the live voice's own model, the words given as text.
async function spoken(c) {
  const q = new URLSearchParams({ project_root: nodePath.join(root, 'workspace'), agent_id: 'ling', driver: 'live_voice' });
  const got = await (await fetch(`${base}/api/chat/system-prompt?${q}`)).json();
  const instructions = got.system_prompt || got.prompt || got.system || got.instruction;
  if (!instructions) throw new Error('no instruction in ' + Object.keys(got));
  calls += c.say.length;
  const ws = new WebSocket(`${REALTIME}?model=${VOICE}`, { headers: { Authorization: `Bearer ${key}` } }), seen = [];
  ws.onmessage = m => seen.push(JSON.parse(String(m.data)));
  const until = async (type, from = 0) => { for (let i = 0; i < 300; i++) { const f = seen.slice(from).find(x => x.type === type || x.type === 'error'); if (f) return f; await sleep(100); } throw new Error('no ' + type); };
  await until('session.created');
  ws.send(JSON.stringify({ type: 'session.update', session: { modalities: ['text', 'audio'], instructions, turn_detection: null } }));
  await until('session.updated');
  const replies = [];
  for (const text of c.say) {
    const from = seen.length;
    ws.send(JSON.stringify({ type: 'conversation.item.create', item: { type: 'message', role: 'user', content: [{ type: 'input_text', text }] } }));
    ws.send(JSON.stringify({ type: 'response.create' }));
    const end = await until('response.done', from);
    replies.push(end.type === 'error' ? 'ERROR ' + JSON.stringify(end.error) : seen.slice(from).filter(f => /(audio_transcript|text)\.done$/.test(f.type)).map(f => f.transcript || f.text).join('\n'));
  }
  ws.close(); return replies;
}

let up = false;
for (let i = 0; i < 120 && !up; i++) { await sleep(500); up = await fetch(base + '/api/health').then(r => r.ok, () => false); }
if (!up) { console.error('the engine did not start: ' + home + '/engine.log'); stop(); process.exit(3); }
const results = [];
for (const c of picked) {
  let replies; try { replies = await (c.where === 'voice' ? spoken(c) : typed(c)); } catch (e) { replies = ['FAILED ' + e.message]; }
  const tools = used.get(c.id) || []; results.push({ ...c, replies, tools }); if (tools.length) console.log('tools: ' + tools.join(' ')); console.log(`${c.id} ${c.kind} ${c.where} (${calls})`); for (const r of replies) console.log('   ' + r.replace(/\n/g, '\n   '));
  fs.writeFileSync(out, JSON.stringify({ binary, model: MODEL, voice: VOICE, calls, results }, null, 1));
}
stop(); process.exit(0);
