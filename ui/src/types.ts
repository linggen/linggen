import type { SessionMember } from './lib/sessionMembers.mts';
import type { PermissionMode } from './types/generated/PermissionMode';
// Wire types generated from the Rust structs (scripts/gen-types.sh).
export type { UiEvent, UiEventOf, UiEventByKind, RunEvent, RunEventOf, ContentBlockEvent, PageState } from './types/uiEvents';
export type { QueuedChatItem } from './types/generated/QueuedChatItem';
export type { BackgroundTask } from './types/generated/BackgroundTask';
export type { Plan } from './types/generated/Plan';
export type { PlanItem } from './types/generated/PlanItem';
export type { PlanStatus } from './types/generated/PlanStatus';
export type { AskUserOption } from './types/generated/AskUserOption';
export type { AskUserQuestion } from './types/generated/AskUserQuestion';
export type { AskUserAnswer } from './types/generated/AskUserAnswer';
import type { AgentRunRecord } from './types/generated/AgentRunRecord';
/** A run as page state lists it. In a day's session the running top-level
 *  run names the place its turn stands in (lib/dayFold.mts). */
export type AgentRunInfo = AgentRunRecord & { place?: string };
import type { AskUserQuestion } from './types/generated/AskUserQuestion';


export interface SubagentToolStep {
  blockId?: string;
  toolName: string;
  args: string;
  /** Client-side stamp for ordering/diagnostics. */
  timestampMs?: number;
  status: 'running' | 'done' | 'failed';
}

export interface SubagentTreeEntry {
  subagentId: string;
  agentName: string;
  task: string;
  status: 'running' | 'done' | 'failed';
  toolCount: number;
  contextTokens: number;
  currentActivity: string | null;
  toolSteps: SubagentToolStep[];
  /** Final text the subagent returned (status line, summary, etc.). Captured
   * from the subagent's terminal Message event so it can be revealed in the
   * expand-on-click view instead of leaking into the parent chat. */
  resultText?: string;
  /** The final report a Claude child handed back (SubagentHandback); when
   *  present it is the child's result, ahead of resultText. */
  report?: string;
  /** Client-side stamp for ordering/diagnostics (set when subagent is spawned). */
  timestampMs?: number;
}

export interface MessageSegment {
  type: 'text' | 'tools';
  text?: string;         // for 'text' segments
  entries?: string[];    // for 'tools' segments
}

/** Structured content block — Claude Code-style message model. */
export interface ContentBlock {
  type: 'text' | 'tool_use' | 'tool_result' | 'thinking';
  /** Client-side stamp (ms) set when the block is first inserted. Used for
   * ordering diagnostics — the renderer uses array insertion order, not this. */
  timestampMs?: number;
  id?: string;           // unique block ID (for tool_use blocks)
  text?: string;         // for text/thinking blocks
  tool?: string;         // for tool_use: "Read", "Edit", "Bash"
  args?: string;         // for tool_use: compact arg summary
  summary?: string;      // for tool_result: one-line result summary
  status?: 'running' | 'done' | 'failed';  // for tool_use lifecycle
  isError?: boolean;     // for tool_result
  output?: string[];     // accumulated stdout/stderr lines (Bash)
  diffData?: {           // Edit/Write diff data
    diff_type: 'edit' | 'write';
    path: string;
    old_string?: string;
    new_string?: string;
    new_content?: string;
    start_line?: number;
    lines_written?: number;
  };
}

export interface ChatMessage {
  role: 'user' | 'agent';
  from?: string;
  to?: string;
  text: string;
  /** The person said this aloud and it was heard — to Yinyue (her door), or at an app's page that holds the microphone (the chat bridge's `send(text, {heard})`): the saved row's `heard`. */
  heard?: boolean;
  timestamp: string;
  timestampMs?: number;
  /** A saved row's place in the session's history, as loaded: same-second
   *  rows keep this order (lib/timeOrder.mts). */
  rowOrder?: number;
  isGenerating?: boolean;
  isThinking?: boolean;
  /** Finalized from a frozen mid-stream bubble (terminal events lost while
   *  the session channel was closed). Marks it claimable by the persisted
   *  row that holds the same turn's full text — see mergeChatMessages. */
  wasFrozenStream?: boolean;
  activitySummary?: string;
  activityEntries?: string[];
  contextTokens?: number;
  messageCount?: number;
  toolCount?: number;
  durationMs?: number;
  images?: string[];
  imageCount?: number;
  subagentTree?: SubagentTreeEntry[];
  segments?: MessageSegment[];
  liveText?: string;
  /** Structured content blocks (new message model). */
  content?: ContentBlock[];
  /** True when the message represents an error (agent loop failure, etc.). */
  isError?: boolean;
  /** The reply was the spoken contract's silence: no words show, its tool
   *  calls may. */
  silent?: boolean;
  /** In a day's session, the place the row was written in: an app's name,
   *  or `:home` (lib/dayFold.mts). */
  place?: string;
  /** A line of hers: her offers, each a button under her label (the row's
   *  `offers`). A row draws only the places to open (`rowOffers`). */
  offers?: import('./types/generated/OfferButton').OfferButton[];
  /** On a "Message failed to send" line: what was sent, so a tap can resend it. */
  resend?: { text: string; agentId: string; images?: string[]; persisted?: boolean; clientId?: string; heard?: boolean };
  /** A run that ended without a reply: its tool calls, then a short note. */
  interrupted?: boolean;
  /** When an interrupted run's last row was written (ms). */
  runEndedMs?: number;
  /** A person's message: the id this surface gave its bubble, sent with it
   *  and kept on the saved row — the bubble and its row match by it. */
  clientId?: string;
  /** The session's own agent continuing the user's task from another device
   *  ("iphone"): a hand-off, shown as "<Agent> · from iPhone". */
  via?: string;
  /** The hand-off in the agent's own voice ("Let me check…"), shown instead of the request. */
  viaNote?: string;
  /** The run that wrote it (`run_id` on its events and saved row): a run's
   *  bubble and its saved rows bind by it alone (lib/runBinding.mts). */
  runId?: string;
  /** Built on this page from a run's events — a bubble, not a saved row. */
  live?: boolean;
  /** A run's bubble: how many of its run's saved rows were on screen when it
   *  took the run (a reload mid-run) — those rows show; the rest are its. */
  seenSaved?: number;
  /** Yinyue told of this reply aloud while the person was away: its folded
   *  mark, on the run's last row (`lib/toldAloud.mts`). */
  toldAloud?: import('./lib/toldAloud.mts').ToldAloud;
}



export interface FileEntry {
  name: string;
  isDir: boolean;
  path: string;
}

/** A persisted transcript row's header. */
export interface PersistedMeta {
  from: string;
  to?: string;
  ts: number;
  /** A person's message: the sending surface's id for its bubble. */
  client_id?: string | null;
  /** Device the session's agent continues the user's task from. */
  via?: string | null;
  via_note?: string | null;
  /** A day's session: the place the row was written in (lib/dayFold.mts). */
  place?: string;
  /** A person's message: the engine's URLs for the pictures it kept. */
  images?: string[];
  /** A run's last row: Yinyue told of its reply aloud while the person was
   *  away (lib/toldAloud.mts), Unix seconds, and her line. */
  told_aloud_at?: number;
  told_aloud_line?: string;
  [key: string]: unknown;
}

export interface SessionState {
  /** What the session's model calls used and cost (lib/spend.mts). */
  usage?: import('./lib/spend.mts').SessionSpend;
  active_task: [PersistedMeta, string] | null;
  user_stories: [PersistedMeta, string] | null;
  tasks: [PersistedMeta, string][];
  messages: [PersistedMeta, string][];
  /** What the answers' `[turn2image1]` numbers resolve to (lib/answerRefs.mts). */
  refs?: Record<string, import('./lib/answerRefs.mts').AnswerRef>;
  agent_status?: string;
  plan_status?: string;
}

export interface AgentTreeItem {
  type: 'file' | 'dir';
  agent?: string;
  status?: string;
  path?: string;
  last_modified?: number;
  children?: Record<string, AgentTreeItem>;
}

export interface AgentWorkInfo {
  path: string;
  file: string;
  folder: string;
  status: string;
  activeCount: number;
}

export interface SubagentInfo {
  id: string;
  status: string;
  path: string;
  file: string;
  folder: string;
  activeCount: number;
  paths: string[];
}

/** @deprecated Use SkillInfoFull instead */
export type SkillInfo = SkillInfoFull;

export interface AgentInfo {
  name: string;
  description: string;
  model?: string | null;
  /** Other names a message may address it by (`@银月`). */
  aliases?: string[];
  /** Not addressable by a person — kept out of the `@` / `@@` lists. */
  internal?: boolean;
}

export interface AgentFileInfo {
  agent_id: string;
  name: string;
  description: string;
  path: string;
}

export interface ModelInfo {
  id: string;
  provider: string;
  model: string;
  url: string;
  reasoning_effort?: string | null;
  provided_by?: string | null;
  /** Runtime reading from /api/models: credentials present right now.
   *  Absent on older payloads — treat undefined as usable. */
  auth_ok?: boolean;
  /** The thinking-effort values this model offers (the engine's answer, `effort_choices`); none or absent: the chat shows no chip. */
  effort?: string[];
  remembered_effort?: string | null;
  name?: string;
  /** The engine's answer (`ModelConfig::sign_in`): this model runs on the ChatGPT sign-in. */
  signs_in_with_chatgpt?: boolean;
  /** Time-banded peak pricing window for a Linggen Cloud model; absent on flat-rate or own-key models. */
  peak?: import('./lib/cloudPeak.mts').CloudPeak;
}

/** A row of GET /api/models: what page_state sends plus the fields only the
 *  settings screens need (built-in flag, sign-in mode). */
export interface RuntimeModelInfo extends Partial<ModelInfo> {
  id: string;
  is_builtin?: boolean;
  auth_mode?: string | null;
  /** A ChatGPT built-in whose family moved to a newer model. */
  moved?: ModelMove;
}

/** Where a ChatGPT family moved: `current` is its newest model that has
 *  answered, `previous` what it was on; `staying` when the person chose to
 *  stay there, `can_stay` while the backend still lists it. */
export interface ModelMove {
  family: string;
  current: string;
  previous: string;
  since?: number | null;
  staying: boolean;
  can_stay: boolean;
}

export interface AppConfig {
  models: ModelConfigUI[];
  /** Engine default, separate from the saved choice in agent.daily_session. */
  daily_session_default?: boolean;
  /** BCP-47 tag ("en", "zh-Hans"); null/absent = Auto (follows the Mac). */
  language?: string | null;
  /** `url` is "host:port"; `host`/`port` are the legacy pair. Use lib/serverAddr. */
  server: { url?: string | null; port?: number; host?: string };
  agent: { max_iters: number; write_safety_mode: string; default_permission_mode?: PermissionMode | null; default_approval_mode?: 'ask' | 'auto' | null; reviewer_model?: string | null; prompt_loop_breaker?: string | null; compact_threshold?: number | null; memory_inject_min_score?: number; memory_recall_count?: number; suggest_followups?: boolean; daily_session?: boolean };
  logging: { level?: string | null; directory?: string | null; retention_days?: number | null };
  agents: { id: string; spec_path: string; model?: string | null }[];
  routing?: { default_models?: string[]; model_fallback?: boolean };
  /** Yinyue's settings. The key stays `pet` on disk so old files and phones keep working. */
  pet?: { enabled?: boolean; pet?: string; show_text?: boolean; recall_count?: number; recall_min_score?: number; model?: string; voice?: string; muted?: boolean; unprompted_per_hour?: number; quiet_hours?: string };
}

export type ModelHealthStatus = 'healthy' | 'quota_exhausted' | 'down' | 'unknown';

export interface ModelHealthInfo {
  id: string;
  health: ModelHealthStatus;
  last_error?: string | null;
  since_secs?: number | null;
  context_window?: number | null;
}

export interface ModelConfigUI {
  id: string;
  provider: string;
  url: string;
  model: string;
  api_key?: string | null;
  keep_alive?: string | null;
  context_window?: number | null;
  tags?: string[];
  auth_mode?: string | null;
  reasoning_effort?: string | null;
}

export interface SessionInfo {
  /** Absent for a Linggen session; an old Claude session's is read by lib/oldClaude.mts. */
  runtime?: string;
  parent_session_id?: string | null;
  id: string;
  repo_path: string;
  title: string;
  created_at: number;
  updated_at?: number; // last transcript activity (server-derived); created_at fallback
  creator?: string;         // "user" | "mission" | "skill"
  project?: string;         // full project path
  project_name?: string;    // short name (last path segment)
  skill?: string | null;    // bound skill name
  mission_id?: string | null; // set when the session is bound to a mission (creator "mission", or a user-opened attended session)
  cwd?: string;             // current working directory
  agents?: SessionMember[]; // the agents at the session's table, the lead first
  permission_mode?: string | null; // effective permission mode (read/edit/admin)
  params?: Record<string, string> | null; // the values a skill session is bound to (its session params)
  effort?: string | null;   // the conversation's thinking effort; absent = the chat default
  model_fallback?: boolean; // false: a failed model call is not answered by another model (absent = true)
  coding?: boolean;         // server-derived: a coding session — its folder is a project (engine session_spec::codes)
  takes_approval?: boolean; // server-derived: the owner's own chat, which takes Ask / Auto / Full Access (engine Preset::takes_approval)
  day?: boolean;            // server-derived: the day's session (doc/session.md § Linggen's daily session)
}


export interface SkillToolParamDef {
  type: string;
  required: boolean;
  default?: unknown;
  description: string;
}

export interface SkillToolDef {
  name: string;
  description: string;
  cmd: string;
  args: Record<string, SkillToolParamDef>;
  returns?: string | null;
  timeout_ms: number;
}

export interface SkillAppConfig {
  launcher: 'web' | 'bash' | 'url';
  entry: string;
  /** A relative path to this web app's settings page. */
  settings?: string;
  /** The launcher's name for the app; absent → the skill's name. */
  title?: string;
  /** `false` keeps an installed-but-unfinished app out of the tab bar. */
  list?: boolean;
  width?: number;
  height?: number;
  /** Device features the page may use, e.g. `['camera']`; others are denied. */
  allow?: string[];
}

export interface SkillPermission {
  mode: 'read' | 'edit' | 'admin';
  paths?: string[];
  warning?: string | null;
}

export interface SkillInfoFull {
  name: string;
  description: string;
  content: string;
  source: { type: 'Global' | 'Project' | 'Compat' };
  tool_defs: SkillToolDef[];
  user_invocable?: boolean;
  allowed_tools?: string[];
  argument_hint?: string | null;
  model?: string | null;
  trigger?: string | null;
  agent?: string | null;
  app?: SkillAppConfig | null;
  permission?: SkillPermission | null;
  /** Starter prompts shown as buttons above the skill's chat. */
  suggestions?: string[];
}

export interface SkillFileInfo {
  name: string;
  path: string;
  source: string;
}

export interface MarketplaceSkill {
  skill_id: string;
  name: string;
  url: string;
  description?: string | null;
  install_count: number;
  git_ref?: string | null;
  content?: string | null;
  updated_at?: string | null;
  source_registry?: string | null;
}

export interface BuiltInSkillInfo {
  name: string;
  description: string;
  installed: boolean;
}

// --- Mission types (cron-based) ---

/** Permission block — mirrors SkillPermission. See doc/mission-spec.md.
 *  The backend returns per-path grants `{path, mode}` (no top-level
 *  mode). The editor displays paths bare and uses a separate dropdown
 *  for the default mode applied at save time. */
export interface MissionPermission {
  /** Per-path grants — each entry carries its own mode. */
  paths?: Array<{ path: string; mode: string }>;
  /** Warning shown in UI before enabling. */
  warning?: string | null;
}

export interface CronMission {
  id: string;
  name?: string | null;
  description?: string;
  schedule: string;
  enabled: boolean;
  agent_id: string;

  /** Markdown body — step-by-step instructions. */
  prompt: string;

  /** Working directory. */
  cwd?: string | null;
  /** Model override. */
  model?: string | null;
  /** Ordered user-turn messages seeded into the session at run start.
   *  Item 0 fires immediately; later items drain one-per-assistant-final-reply
   *  via the engine's kickoff queue. Empty → generic fallback line. */
  kickoff?: string[];

  /** Explicit tool allowlist. Empty → unrestricted. */
  allowed_tools?: string[];
  /** Permission block (mode + paths + warning). */
  permission?: MissionPermission | null;

  /** Legacy project field — kept for back-compat. Prefer `cwd`. */
  project?: string | null;

  /** The skill that ships this mission. Its file is the skill's; the user
   *  owns only on/off and the schedule. */
  skill?: string | null;

  created_at: number;

  /** The newest run that ran (skips left out); absent before the first. */
  last_run?: MissionLastRun | null;
}

/** A mission's newest run, as the mission list shows it. */
export interface MissionLastRun {
  run_id: string;
  triggered_at: number;
  /** running | completed | failed | cancelled | interrupted */
  status: string;
  /** Tool calls in the run that ended in failure. */
  failure_count: number;
  /** The run stopped at its step limit rather than on a final reply. */
  hit_limit: boolean;
  session_id?: string | null;
}

// --- Storage browser types ---

export interface StorageRoot {
  label: string;
  path: string;
}

export interface StorageEntry {
  name: string;
  path: string;
  is_dir: boolean;
  size?: number | null;
  modified?: number | null;
  children_count?: number | null;
}

export interface PendingAskUser {
  questionId: string;
  agentId: string;
  questions: AskUserQuestion[];
  /** When its live event came; a restored ask has none. */
  receivedAtMs?: number;
  /** In a day's session, the place of the turn that asked it, as the
   *  engine told it (`lib/dayFold.mts` `askedElsewhere`). Absent elsewhere. */
  place?: string;
  /** Yinyue told of this wait aloud while the person was away: the card's
   *  folded mark (`lib/toldAloud.mts`). */
  toldAloud?: import('./lib/toldAloud.mts').ToldAloud;
}
