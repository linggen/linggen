import type { SessionMember } from '../lib/sessionMembers.mts';
import type { OfferButton } from '../types/generated/OfferButton';
/**
 * UI navigation, overlays, and transient chrome state.
 */
import { create } from 'zustand';
import type { CronMission } from '../types';

/** Top-level view discriminator. Drives MainApp vs ConsumerApp selection
 *  in the entry router; page navigation within the main view is now handled
 *  by react-router-dom routes. */
export type Page = 'main' | 'consumer';
export type SidebarTab = 'projects' | 'missions';

export interface Toast {
  id: string;
  message: string;
  variant: 'success' | 'error' | 'info';
  /** Auto-dismiss after this many ms (default 5000). 0 = no auto-dismiss. */
  duration?: number;
  /** Optional callback when the toast is clicked. */
  onClick?: () => void;
}

/** Yinyue's current spoken line — shown as a transient in-character bubble,
 *  driven by the `yinyue_speak` event (paired with her voice). */
export interface YinyueSpeech {
  id: string;
  text: string;
  emotion: string;
  /** Her offers under her labels — the bubble's buttons — and the problem
   *  the line raised, if it raised one. Absent for a line with neither. */
  raised?: SpeechRaised;
  /** Telling of a wait: the waiting question, whose own card the bubble
   *  shows (`PendingAskCard`). */
  questionId?: string;
}

export interface SpeechRaised {
  /** A condition's key: absent on an app moment's line, whose offers only open. */
  problem?: string;
  offers: OfferButton[];
}

/** What a line carries beside its words (`lib/petCue.mts`). */
export type SpeechAbout = import('../lib/petCue.mts').SpeechAbout<OfferButton>;

/** A pet expression directive (emotion and/or one-shot gesture), driven by
 *  the `pet_express` event. Generic across pets/mascots. */
export interface PetExpress {
  id: string;
  emotion?: string;
  action?: string;
}

interface UiState {
  // Page navigation
  currentPage: Page;
  sidebarTab: SidebarTab;

  // Mission editor
  editingMission: CronMission | null;
  missionRefreshKey: number;

  // Overlays & modals
  overlay: string | null;
  modelPickerOpen: boolean;
  showAgentSpecEditor: boolean;

  // File preview
  selectedFileContent: string | null;
  selectedFilePath: string | null;

  // The model the session keeps for the member this chat speaks with (not
  // persisted — resets on session change)
  sessionModel: string | null;
  // The active session's members (`agents`), the lead first
  sessionMembers: SessionMember[];
  /** A tap on a speaker's name above their line: the composer's next line goes
   *  to them (ChatInput takes it into its chip, then clears it). */
  replyTo: string | null;

  // Session permission mode (chat/read/edit/admin — pushed by server page_state)
  sessionMode: string | null;
  /** The mode of the session's all-folders grant (`*`), or null when it has none. */
  sessionAllMode: string | null;
  /** The open session's grants as its permission file keeps them (page state `session_permission.path_modes`):
   *  the remembered card answers the where panel lists, each removable. */
  sessionGrants: { path: string; mode: string; declared?: boolean }[];

  // Chat UI
  verboseMode: boolean;
  copyChatStatus: 'idle' | 'copied' | 'error';

  // Toasts
  toasts: Toast[];
  addToast: (toast: Omit<Toast, 'id'>) => void;
  removeToast: (id: string) => void;

  // Yinyue speech bubble (driven by the `yinyue_speak` event)
  yinyueSpeech: YinyueSpeech | null;
  showYinyueSpeech: (text: string, emotion: string, minVisibleMs?: number, about?: SpeechAbout) => void;
  clearYinyueSpeech: () => void;

  // Pet expression (driven by the `pet_express` event)
  petExpress: PetExpress | null;
  pushPetExpress: (emotion?: string, action?: string) => void;

  // Pet thinking — true while a reply is in flight; drives the pondering pose.
  petThinking: boolean;
  setPetThinking: (v: boolean) => void;

  // Pet speaking — true while her voice is playing; drives the talking body loop.
  petSpeaking: boolean;
  setPetSpeaking: (v: boolean) => void;

  // Her voice muted on this Mac (`pet.muted`): read once when her avatar mounts,
  // then kept by the `pet_voice` event (handlePetVoice). null = not known yet.
  petMuted: boolean | null;
  setPetMuted: (v: boolean) => void;

  // Yinyue presenter — true when THIS surface holds the server's FCFS singleton
  // lock and should render her avatar + bubble + play her voice. Set by the
  // `yinyue_present` control push. Others stay false (blank + silent).
  yinyuePresenter: boolean;
  setYinyuePresenter: (v: boolean) => void;

  // Actions
  setCurrentPage: (page: Page) => void;
  setSidebarTab: (tab: SidebarTab) => void;
  openMissionEditor: (mission: CronMission | null) => void;
  closeMissionEditor: () => void;
  bumpMissionRefreshKey: () => void;

  setOverlay: (overlay: string | null) => void;
  setModelPickerOpen: (open: boolean) => void;
  setSessionModel: (model: string | null) => void;
  setSessionMembers: (members: SessionMember[]) => void;
  setReplyTo: (agent: string | null) => void;
  setSessionMode: (mode: string | null) => void;
  setSessionAllMode: (mode: string | null) => void;
  setSessionGrants: (grants: { path: string; mode: string; declared?: boolean }[]) => void;
  setShowAgentSpecEditor: (show: boolean) => void;

  setSelectedFileContent: (content: string | null) => void;
  setSelectedFilePath: (path: string | null) => void;
  closeFilePreview: () => void;

  setVerboseMode: (mode: boolean) => void;
  setCopyChatStatus: (status: 'idle' | 'copied' | 'error') => void;
}

const VERBOSE_MODE_STORAGE_KEY = 'linggen:verbose-mode';

export const useUiStore = create<UiState>((set) => ({
  currentPage: 'main',
  sidebarTab: 'projects',
  editingMission: null,
  missionRefreshKey: 0,
  overlay: null,
  modelPickerOpen: false,
  sessionModel: null,
  sessionMembers: [],
  replyTo: null,
  sessionMode: null,
  sessionAllMode: null,
  sessionGrants: [],
  showAgentSpecEditor: false,
  selectedFileContent: null,
  selectedFilePath: null,
  verboseMode: typeof window !== 'undefined' ? window.localStorage.getItem(VERBOSE_MODE_STORAGE_KEY) === 'true' : false,
  copyChatStatus: 'idle',
  toasts: [],
  addToast: (toast) => {
    const id = `toast-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
    const duration = toast.duration ?? 5000;
    set((s) => ({ toasts: [...s.toasts, { ...toast, id }] }));
    if (duration > 0) {
      setTimeout(() => {
        set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) }));
      }, duration);
    }
  },
  removeToast: (id) => set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) })),

  yinyueSpeech: null,
  showYinyueSpeech: (text, emotion, minVisibleMs, about) => {
    const id = `ys-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
    const raised = about?.raised;
    const questionId = about?.questionId;
    set({ yinyueSpeech: { id, text, emotion, ...(raised ? { raised } : {}), ...(questionId ? { questionId } : {}) } });
    // Dismiss countdown runs ONLY while this tab is visible — heralds
    // often fire while the user is on another tab, and the bubble must
    // still be waiting when they switch over. The clock starts (or
    // resumes) on visibility; click dismisses anytime; newer speech
    // supersedes (the id check makes stale timers no-ops).
    // The reading-time formula is calibrated for silent text; when her
    // voice is playing, the caller passes the clip's real duration and
    // the bubble may never hide before the audio finishes.
    // A line with buttons stays long enough to read them and reach for one.
    const floor = raised || questionId ? 60000 : 15000;
    const reading = Math.min(Math.max(45000, floor), Math.max(floor, 2500 + text.length * 55));
    const ms = Math.max(reading, minVisibleMs ?? 0);
    let remaining = ms;
    let timer: number | undefined;
    let startedAt = 0;
    const alive = () => useUiStore.getState().yinyueSpeech?.id === id;
    const cleanup = () => {
      document.removeEventListener('visibilitychange', onVis);
      if (timer !== undefined) clearTimeout(timer);
      timer = undefined;
    };
    const pause = () => {
      if (timer === undefined) return;
      clearTimeout(timer);
      timer = undefined;
      remaining -= Date.now() - startedAt;
    };
    const resume = () => {
      if (timer !== undefined || document.visibilityState !== 'visible') return;
      startedAt = Date.now();
      timer = window.setTimeout(() => {
        cleanup();
        set((s) => (s.yinyueSpeech?.id === id ? { yinyueSpeech: null } : {}));
      }, Math.max(1000, remaining));
    };
    const onVis = () => {
      if (!alive()) return cleanup();
      if (document.visibilityState === 'visible') resume();
      else pause();
    };
    document.addEventListener('visibilitychange', onVis);
    resume();
  },
  clearYinyueSpeech: () => set({ yinyueSpeech: null }),

  yinyuePresenter: false,
  setYinyuePresenter: (v) => set({ yinyuePresenter: v }),

  petExpress: null,
  pushPetExpress: (emotion, action) => {
    const id = `px-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
    set({ petExpress: { id, emotion, action } });
  },

  petThinking: false,
  setPetThinking: (v) => set({ petThinking: v }),

  petSpeaking: false,
  setPetSpeaking: (v) => set({ petSpeaking: v }),

  petMuted: null,
  setPetMuted: (v) => set({ petMuted: v }),

  setCurrentPage: (page) => set({ currentPage: page }),
  setSidebarTab: (tab) => set({ sidebarTab: tab }),
  openMissionEditor: (mission) => set({ editingMission: mission }),
  closeMissionEditor: () => set({ editingMission: null }),
  bumpMissionRefreshKey: () => set((s) => ({ missionRefreshKey: s.missionRefreshKey + 1 })),

  setOverlay: (overlay) => set({ overlay }),
  setModelPickerOpen: (open) => set({ modelPickerOpen: open }),
  setSessionModel: (model) => set({ sessionModel: model }),
  setSessionMembers: (members) => set({ sessionMembers: members }),
  setReplyTo: (agent) => set({ replyTo: agent }),
  setSessionMode: (mode: string | null) => set({ sessionMode: mode }),
  setSessionAllMode: (mode: string | null) => set({ sessionAllMode: mode }),
  setSessionGrants: (grants) => set({ sessionGrants: grants }),
  setShowAgentSpecEditor: (show) => set({ showAgentSpecEditor: show }),

  setSelectedFileContent: (content) => set({ selectedFileContent: content }),
  setSelectedFilePath: (path) => set({ selectedFilePath: path }),
  closeFilePreview: () => set({ selectedFileContent: null, selectedFilePath: null }),

  setVerboseMode: (mode) => {
    window.localStorage.setItem(VERBOSE_MODE_STORAGE_KEY, String(mode));
    set({ verboseMode: mode });
  },
  setCopyChatStatus: (status) => set({ copyChatStatus: status }),
}));
