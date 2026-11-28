import { create } from "zustand";
import {
  formatSyncSurfaceLabel,
  type SessionDraftDto,
  type SyncPresenceClientDto,
} from "@mitsuro/api";

export interface LiveDraftEntry {
  text: string;
  revision: number;
  cursorOffset: number | null;
  updatedBySurface: string | null;
  updatedByClientId: string | null;
  updatedAt: string | null;
  source: "local" | "remote";
}

export interface DraftsStoreState {
  draftsByKey: Record<string, LiveDraftEntry>;
  remoteTypistByKey: Record<string, string | null>;
  applyRemoteDraft: (draft: SessionDraftDto) => void;
  setLocalDraft: (
    draftKey: string,
    text: string,
    cursorOffset?: number | null,
  ) => void;
  clearDraft: (draftKey: string) => void;
  applyPresence: (
    sessionId: string,
    clients: SyncPresenceClientDto[],
    ownClientId: string,
  ) => void;
  seedActiveDrafts: (drafts: SessionDraftDto[]) => void;
  reset: () => void;
}

/**
 * Dedicated narrow store for live composer drafts and remote typing indicators.
 *
 * Kept strictly separate from `SessionStoreState` so high-frequency remote
 * keystrokes only re-render `ChatBar` and never re-render `ChatTranscript` or
 * the outer app shell.
 */
export function createDraftsStore() {
  return create<DraftsStoreState>((set) => ({
    draftsByKey: {},
    remoteTypistByKey: {},

    applyRemoteDraft(draft) {
      if (!draft?.draft_key) return;
      set((state) => {
        const existing = state.draftsByKey[draft.draft_key];
        if (
          existing &&
          draft.revision > 0 &&
          draft.revision < existing.revision
        ) {
          return state;
        }
        const nextEntry: LiveDraftEntry = {
          text: draft.text,
          revision: draft.revision,
          cursorOffset: draft.cursor_offset ?? null,
          updatedBySurface: draft.updated_by_surface ?? null,
          updatedByClientId: draft.updated_by_client_id ?? null,
          updatedAt: draft.updated_at ?? null,
          source: "remote",
        };
        const nextTypist =
          draft.text.length > 0 && draft.updated_by_surface
            ? formatSyncSurfaceLabel(draft.updated_by_surface)
            : null;
        return {
          draftsByKey: {
            ...state.draftsByKey,
            [draft.draft_key]: nextEntry,
          },
          remoteTypistByKey: {
            ...state.remoteTypistByKey,
            [draft.draft_key]: nextTypist,
          },
        };
      });
    },

    setLocalDraft(draftKey, text, cursorOffset = null) {
      if (!draftKey) return;
      set((state) => {
        const existing = state.draftsByKey[draftKey];
        if (
          existing &&
          existing.source === "local" &&
          existing.text === text &&
          state.remoteTypistByKey[draftKey] == null
        ) {
          return state;
        }
        return {
          draftsByKey: {
            ...state.draftsByKey,
            [draftKey]: {
              text,
              revision: existing?.revision ?? 0,
              cursorOffset,
              updatedBySurface: null,
              updatedByClientId: null,
              updatedAt: new Date().toISOString(),
              source: "local",
            },
          },
          remoteTypistByKey:
            state.remoteTypistByKey[draftKey] != null
              ? { ...state.remoteTypistByKey, [draftKey]: null }
              : state.remoteTypistByKey,
        };
      });
    },

    clearDraft(draftKey) {
      if (!draftKey) return;
      set((state) => {
        const existing = state.draftsByKey[draftKey];
        return {
          draftsByKey: {
            ...state.draftsByKey,
            [draftKey]: {
              text: "",
              revision: (existing?.revision ?? 0) + 1,
              cursorOffset: 0,
              updatedBySurface: null,
              updatedByClientId: null,
              updatedAt: new Date().toISOString(),
              source: "local",
            },
          },
          remoteTypistByKey: {
            ...state.remoteTypistByKey,
            [draftKey]: null,
          },
        };
      });
    },

    applyPresence(sessionId, clients, ownClientId) {
      const typist = clients.find(
        (client) => client.client_id !== ownClientId && client.typing,
      );
      const nextLabel = typist ? formatSyncSurfaceLabel(typist.surface) : null;
      set((state) => {
        if ((state.remoteTypistByKey[sessionId] ?? null) === nextLabel) {
          return state;
        }
        return {
          remoteTypistByKey: {
            ...state.remoteTypistByKey,
            [sessionId]: nextLabel,
          },
        };
      });
    },

    seedActiveDrafts(drafts) {
      if (!drafts?.length) return;
      set((state) => {
        let changed = false;
        const nextDrafts = { ...state.draftsByKey };
        for (const draft of drafts) {
          if (!draft?.draft_key) continue;
          const existing = nextDrafts[draft.draft_key];
          if (existing && draft.revision <= existing.revision) continue;
          nextDrafts[draft.draft_key] = {
            text: draft.text,
            revision: draft.revision,
            cursorOffset: draft.cursor_offset ?? null,
            updatedBySurface: draft.updated_by_surface ?? null,
            updatedByClientId: draft.updated_by_client_id ?? null,
            updatedAt: draft.updated_at ?? null,
            source: "remote",
          };
          changed = true;
        }
        return changed ? { draftsByKey: nextDrafts } : state;
      });
    },

    reset() {
      set({ draftsByKey: {}, remoteTypistByKey: {} });
    },
  }));
}
