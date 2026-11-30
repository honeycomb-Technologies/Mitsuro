import {
  MitsuroSyncClient,
  type MitsuroClient,
  type SessionType,
  type SyncServerMessage,
  type SyncSessionSummaryDto,
  type WorkspaceContinuityResponse,
} from "@mitsuro/api";
import type { createDraftsStore } from "./drafts";
import type { createSessionsStore, SessionListItem } from "./sessions";
import type { createSessionStore } from "./session";

type DraftsStore = ReturnType<typeof createDraftsStore>;
type SessionsStore = ReturnType<typeof createSessionsStore>;
type SessionStore = ReturnType<typeof createSessionStore>;

export interface GitChangedEvent {
  repo_root: string;
  branch?: string | null;
  reason?: string | null;
}

export interface LiveSyncController {
  connect: () => void;
  disconnect: () => void;
  isConnected: () => boolean;
  setActiveTarget: (
    sessionId: string | null,
    draftKey: string,
    focus?: boolean,
  ) => void;
  updateDraft: (
    draftKey: string,
    sessionId: string | null,
    text: string,
    cursorOffset?: number | null,
  ) => void;
  getLastContinuity: () => WorkspaceContinuityResponse | null;
  subscribeContinuity: (
    listener: (continuity: WorkspaceContinuityResponse) => void,
  ) => () => void;
  subscribeConnection: (listener: (connected: boolean) => void) => () => void;
  subscribeGitChanged: (listener: (event: GitChangedEvent) => void) => () => void;
}

function mapSyncSummaryToListItem(
  summary: SyncSessionSummaryDto,
): SessionListItem {
  const sessionType =
    summary.session_type === "chat" ||
    summary.session_type === "code" ||
    summary.session_type === "hive"
      ? summary.session_type
      : "code";
  const permissionMode =
    summary.permission_mode === "supervised" ||
    summary.permission_mode === "autonomous"
      ? summary.permission_mode
      : undefined;
  return {
    id: summary.id,
    title: summary.title,
    updated_at: summary.updated_at,
    token_count: summary.token_count,
    working_dir: summary.working_dir ?? null,
    project_dir: summary.project_dir ?? null,
    session_type: sessionType,
    permission_mode: permissionMode,
    pinned_at: summary.pinned ? summary.updated_at : null,
    archived_at: summary.archived ? summary.updated_at : null,
  };
}

export function createLiveSyncController(deps: {
  client: MitsuroClient;
  drafts: DraftsStore;
  sessions: SessionsStore;
  modeStores: Record<SessionType, { session: SessionStore }>;
}): LiveSyncController {
  const { client, drafts, sessions, modeStores } = deps;
  const continuityListeners = new Set<
    (continuity: WorkspaceContinuityResponse) => void
  >();
  const connectionListeners = new Set<(connected: boolean) => void>();
  const gitChangedListeners = new Set<(event: GitChangedEvent) => void>();
  let lastContinuity: WorkspaceContinuityResponse | null = null;
  let lastTargetKey: string | null = null;

  const matchingSessionStores = (sessionId: string): SessionStore[] => {
    const out: SessionStore[] = [];
    for (const mode of ["chat", "code", "hive"] as const) {
      const store = modeStores[mode]?.session;
      if (store && store.getState().sessionId === sessionId) {
        out.push(store);
      }
    }
    return out;
  };

  const handleMessage = (msg: SyncServerMessage) => {
    switch (msg.type) {
      case "welcome": {
        lastContinuity = msg.continuity;
        drafts.getState().seedActiveDrafts(msg.continuity.active_drafts);
        for (const listener of continuityListeners) {
          try {
            listener(msg.continuity);
          } catch {
            // Isolate consumer callback failures.
          }
        }
        break;
      }
      case "draft_synced":
      case "draft_updated": {
        drafts.getState().applyRemoteDraft(msg.draft);
        break;
      }
      case "presence_updated": {
        drafts
          .getState()
          .applyPresence(msg.session_id, msg.clients, client.getClientId());
        break;
      }
      case "session_synced": {
        if (msg.draft) {
          drafts.getState().applyRemoteDraft(msg.draft);
        }
        drafts
          .getState()
          .applyPresence(msg.session_id, msg.presence, client.getClientId());
        for (const store of matchingSessionStores(msg.session_id)) {
          store.getState().applyRemoteSessionSynced(msg);
        }
        break;
      }
      case "user_message_added": {
        for (const store of matchingSessionStores(msg.session_id)) {
          store
            .getState()
            .applyRemoteUserMessage(msg.session_id, msg.content);
        }
        break;
      }
      case "agent_event": {
        for (const store of matchingSessionStores(msg.session_id)) {
          store.getState().applyRemoteAgentEvent(msg.session_id, msg.event);
        }
        break;
      }
      case "approval_resolved": {
        for (const store of matchingSessionStores(msg.session_id)) {
          store
            .getState()
            .applyRemoteApprovalResolved(
              msg.session_id,
              msg.tool_call_id,
              msg.approved,
            );
        }
        break;
      }
      case "interaction_resolved": {
        for (const store of matchingSessionStores(msg.session_id)) {
          store
            .getState()
            .applyRemoteApprovalResolved(
              msg.session_id,
              msg.tool_call_id,
              true,
            );
        }
        break;
      }
      case "session_state_changed": {
        for (const store of matchingSessionStores(msg.session_id)) {
          store
            .getState()
            .applyRemoteSessionStateChanged(msg.session_id, msg.agent_state);
        }
        break;
      }
      case "session_created":
      case "session_updated": {
        const mapped = mapSyncSummaryToListItem(msg.session);
        if (msg.session.archived) {
          sessions.getState().setSessionArchived(msg.session.id, true);
        } else {
          sessions.getState().upsertSession(mapped);
        }
        break;
      }
      case "session_deleted": {
        sessions.getState().removeSession(msg.session_id);
        break;
      }
      case "git_changed": {
        const payload: GitChangedEvent = {
          repo_root: msg.repo_root,
          branch: msg.branch,
          reason: msg.reason,
        };
        for (const listener of gitChangedListeners) {
          try {
            listener(payload);
          } catch {
            // Isolate consumer callback failures.
          }
        }
        break;
      }
      default:
        break;
    }
  };

  const syncClient = new MitsuroSyncClient({
    getUrl: (signal) =>
      typeof client.resolveSyncWebSocketUrl === "function"
        ? client.resolveSyncWebSocketUrl(signal)
        : client.getSyncWebSocketUrl(),
    clientId: client.getClientId(),
    surface: client.getSurface(),
    onMessage: handleMessage,
    onConnectionChange: (connected) => {
      for (const listener of connectionListeners) {
        try {
          listener(connected);
        } catch {
          // Isolate subscriber errors.
        }
      }
    },
  });

  return {
    connect() {
      syncClient.connect();
    },
    disconnect() {
      syncClient.disconnect();
    },
    isConnected() {
      return syncClient.isConnected();
    },
    setActiveTarget(sessionId, draftKey, focus = true) {
      const targetKey = sessionId ? `s:${sessionId}` : `d:${draftKey}`;
      if (lastTargetKey === targetKey) return;
      lastTargetKey = targetKey;
      if (sessionId) {
        syncClient.subscribeSession(sessionId, { focus });
      } else if (draftKey) {
        syncClient.subscribeDraft(draftKey);
      }
    },
    updateDraft(draftKey, sessionId, text, cursorOffset = null) {
      syncClient.updateDraft(draftKey, sessionId, text, cursorOffset);
    },
    getLastContinuity() {
      return lastContinuity;
    },
    subscribeContinuity(listener) {
      continuityListeners.add(listener);
      if (lastContinuity) {
        listener(lastContinuity);
      }
      return () => {
        continuityListeners.delete(listener);
      };
    },
    subscribeConnection(listener) {
      connectionListeners.add(listener);
      return () => {
        connectionListeners.delete(listener);
      };
    },
    subscribeGitChanged(listener) {
      gitChangedListeners.add(listener);
      return () => {
        gitChangedListeners.delete(listener);
      };
    },
  };
}
