import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ActivityIndicator,
  Alert,
  Modal,
  Pressable,
  Text,
  TextInput,
  useWindowDimensions,
  View,
} from "react-native";
import { Gesture, GestureDetector } from "react-native-gesture-handler";
import { SafeAreaView } from "react-native-safe-area-context";
import { router, useLocalSearchParams } from "expo-router";
import { useIsFocused } from "@react-navigation/native";
import { Toolbox } from "lucide-react-native";
import * as Haptics from "../../platform/haptics";
import { useThemeContext } from "../../hooks/useTheme";
import { useConnection } from "../../hooks/useConnection";
import { useBreakpoint } from "../../hooks/useBreakpoint";
import {
  useSessionsStore,
  useSessionStore,
  useStores,
  useWorkspaceStore,
} from "../../hooks/useStores";
import { useShallow } from "zustand/react/shallow";
import {
  type Attachment as ChatBarAttachment,
  ChatBar,
} from "../../components/chat/ChatBar";
import { SessionDrawer } from "../../components/chat/SessionDrawer";
import { DesktopShell } from "../../components/layout/DesktopShell";
import { ToolboxPanel } from "../../components/ToolboxPanel";
import { MobileAppHeader } from "../../components/navigation/MobileAppHeader";
import {
  AdaptiveMaterialBlurTargetProvider,
  AdaptiveMaterialMotionGate,
} from "../../components/ui/AdaptiveMaterial";
import { StreamSideEffectsCoordinator } from "../../components/chat/StreamSideEffectsCoordinator";
import { modeForHorizontalSwipe } from "../../components/navigation/modeSwipe";
import { createLatestIntentScheduler } from "../../components/navigation/latestIntentScheduler";
import { resolveRouteNavigationIntent } from "../../components/navigation/routeNavigationIntent";
import { displayThreadTitle } from "../../components/navigation/threadTitle";
import { useSplashState } from "../../hooks/useSplashState";
import { useEntranceAnimation } from "../../hooks/useEntranceAnimation";
import Animated, { runOnJS } from "react-native-reanimated";

import {
  draftKeyForContext,
  type SessionResponse,
  type SessionType,
} from "@mitsuro/api";
import type {
  Attachment as SessionAttachment,
  PermissionMode,
  ThinkingLevel,
} from "@mitsuro/state";
import {
  beginMitsuroPerformanceSpan,
  modelKeysEqual,
  supportsFastMode,
} from "@mitsuro/state";

import { ChatBootScreen } from "../../components/chat-screen/BootScreen";
import {
  CHAT_BAR_ZONE,
  sessionTypeForTab,
  tabForSessionType,
} from "../../components/chat-screen/helpers";
import {
  DESKTOP_CHAT_MAX_WIDTH,
  resolveDesktopChatMaxWidth,
  styles,
  TOOLBOX_DOCK_WIDTH,
} from "../../components/chat-screen/styles";
import { useSessionActions } from "../../components/chat-screen/useSessionActions";
import { useSessionController } from "../../components/chat-screen/useSessionController";
import { ActiveConversationSurface } from "../../components/chat-screen/ActiveConversationSurface";

type LoadedStores = NonNullable<ReturnType<typeof useStores>>;
type MobileSheet = "threads" | "toolbox" | null;

export default function ChatScreen() {
  const {
    status,
    error: connectionError,
    reconnect,
    isConfigured,
  } = useConnection();
  const stores = useStores();
  const { splashDone } = useSplashState();

  if (!stores) {
    return (
      <ChatBootScreen
        status={status}
        isConfigured={isConfigured}
        connectionError={connectionError}
        showLogo={!splashDone}
        onRetryConnection={() => {
          void reconnect();
        }}
        onOpenSetup={() => {
          router.replace("/onboarding");
        }}
      />
    );
  }

  return <ChatScreenContent stores={stores} />;
}

function ChatScreenContent({ stores }: { stores: LoadedStores }) {
  const routeParams = useLocalSearchParams<{
    sessionId?: string | string[];
    focus?: string | string[];
    messageId?: string | string[];
    reportId?: string | string[];
  }>();
  const isFocused = useIsFocused();
  const { theme } = useThemeContext();
  const { client, isConnected } = useConnection();
  const { isDesktop } = useBreakpoint();
  const { width: windowWidth } = useWindowDimensions();
  const { splashDone } = useSplashState();
  const entrance = useEntranceAnimation(splashDone);

  const [requestedMode, setRequestedMode] = useState<SessionType>("code");
  const [activeMode, setActiveMode] = useState<SessionType>("code");
  const activeModeRef = useRef(activeMode);
  activeModeRef.current = activeMode;
  const finishModeSwitchSpanRef = useRef<(() => number | null) | null>(null);
  // Header selection responds immediately; heavy surface/store work waits for
  // a short quiet window and commits only the latest requested mode. A hard
  // deadline here admitted another expensive surface every 80ms during
  // sustained stress input, allowing surface activations to accumulate.
  const modeIntentSchedulerRef = useRef<
    ReturnType<
      typeof createLatestIntentScheduler<SessionType>
    > | null
  >(null);
  if (!modeIntentSchedulerRef.current) {
    modeIntentSchedulerRef.current = createLatestIntentScheduler({
      quietDelayMs: 72,
      onFlush: (mode) => {
        if (mode === activeModeRef.current) {
          finishModeSwitchSpanRef.current?.();
          finishModeSwitchSpanRef.current = null;
          return;
        }
        // The scheduler has already coalesced bursty input. Commit the winner
        // synchronously so continuous transcript updates cannot starve the
        // actual surface change behind an immediately-updated header pill.
        setActiveMode(mode);
      },
    });
  }
  useEffect(() => {
    const scheduler = modeIntentSchedulerRef.current;
    return () => {
      scheduler?.cancel();
    };
  }, []);
  const finishToolboxOpenSpanRef = useRef<(() => number | null) | null>(null);
  const [renameOpen, setRenameOpen] = useState(false);
  const [renameDraft, setRenameDraft] = useState("");
  const [renameSaving, setRenameSaving] = useState(false);
  // Every action/store binding follows the committed deferred mode. Only the
  // header reflects requestedMode immediately, so a rapid send can never pair
  // the destination tab with the previous mode's session store.
  const activeTab = tabForSessionType(activeMode);
  const navigationIntentGenerationRef = useRef(0);
  const setActiveTab = useCallback((index: number) => {
    navigationIntentGenerationRef.current += 1;
    const mode = sessionTypeForTab(index);
    setRequestedMode(mode);
    modeIntentSchedulerRef.current?.submit(mode);
  }, []);
  const {
    session: sessionStore,
    workspace,
  } = stores.modes[activeMode];
  const { sessions: sessionsStore } = stores;

  const sessions = useSessionsStore(
    (state) => state.sessions,
  ) as SessionResponse[];
  // Shell chrome only. Live transcript messages stay in ActiveConversationSurface
  // so stream tokens do not re-render the whole product shell.
  const sessionView = useSessionStore(
    useShallow((state) => ({
      sessionId: state.sessionId,
      title: state.title,
      isStreaming: state.isStreaming,
      model: state.model,
      modelKey: state.modelKey,
      thinkingLevel: state.thinkingLevel,
      permissionMode: state.permissionMode,
      fastModeEnabled: state.fastModeEnabled,
      mode: state.mode,
      tokenCount: state.tokenCount,
      error: state.error,
    })),
    activeMode,
  );
  const sessionId = sessionView.sessionId ?? null;
  const sessionTitle = sessionView.title ?? null;
  const isStreaming = sessionView.isStreaming ?? false;
  const model = sessionView.model ?? null;
  const modelKey = sessionView.modelKey ?? null;
  const thinkingLevel = sessionView.thinkingLevel ?? "medium";
  const permissionMode = sessionView.permissionMode ?? "autonomous";
  const fastModeStoreEnabled = sessionView.fastModeEnabled ?? false;
  const mode = sessionView.mode ?? "build";
  const tokenCount = sessionView.tokenCount ?? 0;
  const error = sessionView.error ?? null;
  const workspaceDirectory =
    useWorkspaceStore((state) => state.directory, activeMode) ?? null;
  const workspaceTargetBranch =
    useWorkspaceStore((state) => state.targetBranch, activeMode) ?? null;
  const [activeToolCallId, setActiveToolCallId] = useState<string | null>(null);
  const [activeSheet, setActiveSheet] = useState<MobileSheet>(null);
  const [desktopToolboxOpen, setDesktopToolboxOpen] = useState(false);
  const drawerOpen = activeSheet === "threads";
  const setDrawerOpen = useCallback((open: boolean) => {
    setActiveSheet(open ? "threads" : null);
  }, []);
  const toolboxOpen = isDesktop
    ? desktopToolboxOpen
    : activeSheet === "toolbox";
  const backdropSuspended = drawerOpen || toolboxOpen || !isFocused;
  const screenActive = isFocused && !drawerOpen && !toolboxOpen;
  useEffect(() => {
    if (!toolboxOpen) return;
    finishToolboxOpenSpanRef.current?.();
    finishToolboxOpenSpanRef.current = null;
  }, [toolboxOpen]);
  const [toolboxTabByMode, setToolboxTabByMode] = useState<
    Record<SessionType, number>
  >({
    chat: 0,
    code: 0,
    hive: 0,
  });
  const toolboxTab = toolboxTabByMode[activeMode];
  const setToolboxTab = useCallback(
    (tab: number) => {
      setToolboxTabByMode((current) => ({
        ...current,
        [activeMode]: tab,
      }));
    },
    [activeMode],
  );
  const [bottomControlsOpen, setBottomControlsOpen] = useState(false);
  const [composerReserveHeight, setComposerReserveHeight] = useState(
    CHAT_BAR_ZONE,
  );
  const [mobileHeaderHeight, setMobileHeaderHeight] = useState(88);
  const [errorBannerHeight, setErrorBannerHeight] = useState(0);
  /** Measured desktop chat pane width (split host, before soft-cap). */
  const [desktopPaneWidth, setDesktopPaneWidth] = useState(0);
  const {
    models,
    ensureModelReady,
    recordSharedModelSelection,
    lastSessionIdByTypeRef,
  } = useSessionController({
    client,
    isConnected,
    activeMode,
    sessionStore,
    sessionsStore,
    modeStores: stores.modes,
    sessions,
    liveSync: stores.liveSync,
  });

  const selectedModelInfo = useMemo(
    () =>
      (modelKey
        ? models.find((candidate) => modelKeysEqual(candidate.key, modelKey))
        : models.find((candidate) => candidate.id === model)) ?? null,
    [model, modelKey, models],
  );
  const fastModeSupported = supportsFastMode(
    selectedModelInfo ?? model,
    selectedModelInfo?.provider ?? null,
  );
  const fastModeEnabled = fastModeSupported && fastModeStoreEnabled;

  useEffect(() => {
    if (!model || !selectedModelInfo) {
      return;
    }
    const current = sessionStore.getState();
    const sameModelInfo =
      current.modelInfo === selectedModelInfo ||
      (current.modelInfo !== null &&
        current.modelInfo.id === selectedModelInfo.id &&
        current.modelInfo.provider === selectedModelInfo.provider &&
        current.modelInfo.context_window === selectedModelInfo.context_window &&
        current.modelInfo.supports_thinking === selectedModelInfo.supports_thinking &&
        current.modelInfo.supports_tools === selectedModelInfo.supports_tools &&
        current.modelInfo.supports_vision === selectedModelInfo.supports_vision);
    if (
      current.model === model &&
      modelKeysEqual(current.modelKey, selectedModelInfo.key ?? null) &&
      current.modelProvider === (selectedModelInfo.provider ?? null) &&
      sameModelInfo
    ) {
      return;
    }
    current.setModel(model, selectedModelInfo.provider, selectedModelInfo);
  }, [model, selectedModelInfo, sessionStore]);

  const suppressCompletionRef = useRef(false);
  const handledRouteIntentKeyRef = useRef<string | null>(null);

  const handleToolApprovalAction = useCallback(
    async (targetSessionId: string, toolCallId: string, approved: boolean) => {
      if (!targetSessionId || activeToolCallId) {
        return;
      }

      const currentSessionId = sessionStore.getState().sessionId;
      if (!currentSessionId && !client) {
        return;
      }

      setActiveToolCallId(toolCallId);
      try {
        if (currentSessionId === targetSessionId) {
          await sessionStore.getState().submitToolApproval(
            toolCallId,
            approved,
          );
        } else if (client) {
          await client.submitToolApproval(
            targetSessionId,
            toolCallId,
            approved,
          );
        }
      } catch {
        if (
          currentSessionId === targetSessionId &&
          sessionStore.getState().sessionId === targetSessionId
        ) {
          await sessionStore.getState().loadSession(targetSessionId, true);
        }
      } finally {
        setActiveToolCallId(null);
      }
    },
    [activeToolCallId, client, sessionStore],
  );

  const handleNotificationNavigate = useCallback(
    async (_route: string, params?: Record<string, string>) => {
      const targetSessionId = params?.sessionId;
      const targetType: SessionType = "code";

      setActiveTab(tabForSessionType(targetType));
      if (!targetSessionId) {
        return;
      }

      try {
        await stores.modes[targetType].session
          .getState()
          .loadSession(targetSessionId, true);
      } catch {
        void sessionsStore.getState().loadSessions();
      }
    },
    [sessionsStore, setActiveTab, stores.modes],
  );

  useEffect(() => {
    const intent = resolveRouteNavigationIntent(routeParams);
    if (!intent) {
      handledRouteIntentKeyRef.current = null;
      return;
    }
    if (handledRouteIntentKeyRef.current === intent.key) return;

    handledRouteIntentKeyRef.current = intent.key;
    void handleNotificationNavigate("/(tabs)", intent.params);
  }, [
    handleNotificationNavigate,
    routeParams.focus,
    routeParams.messageId,
    routeParams.reportId,
    routeParams.sessionId,
  ]);

  const t = theme.colors;

  const {
    stopCurrentStream,
    loadSession,
    loadSessionById,
    openProjectInCode,
    handleNewSession,
    handleDirectorySelected,
    handleDeleteSession,
    handleSetSessionPinned,
    handleSetSessionArchived,
    handleSetProjectPinned,
    handleSetProjectArchived,
    handleDeleteProjectSessions,
    handleInteractiveToolResult,
    handlePlanConfirm,
    handleSend,
    handleModelSelect,
    handleFastModeToggle,
    cancelPendingSessionSelection,
  } = useSessionActions({
    client,
    activeTab,
    activeToolCallId,
    setActiveToolCallId,
    setActiveTab,
    setDrawerOpen,
    ensureModelReady,
    sessionStore,
    sessionsStore,
    workspace,
    modeStores: stores.modes,
    sessions,
    models,
    onSharedModelSelect: recordSharedModelSelection,
    suppressCompletionRef,
    lastSessionIdByTypeRef,
    navigationIntentGenerationRef,
  });

  const handleOpenSession = useCallback(
    (session: SessionResponse) => {
      void loadSession(session);
    },
    [loadSession],
  );

  const handleOpenSessionById = useCallback(
    (targetSessionId: string) => {
      return loadSessionById(targetSessionId);
    },
    [loadSessionById],
  );

  const handleSessionToolApproval = useCallback(
    (targetSessionId: string, toolCallId: string, approved: boolean) => {
      void handleToolApprovalAction(targetSessionId, toolCallId, approved);
    },
    [handleToolApprovalAction],
  );
  const handleApproveTranscriptTool = useCallback(
    (targetSessionId: string, toolCallId: string) => {
      handleSessionToolApproval(targetSessionId, toolCallId, true);
    },
    [handleSessionToolApproval],
  );
  const handleDenyTranscriptTool = useCallback(
    (targetSessionId: string, toolCallId: string) => {
      handleSessionToolApproval(targetSessionId, toolCallId, false);
    },
    [handleSessionToolApproval],
  );
  const handleSubmitTranscriptTool = useCallback(
    (targetSessionId: string, toolCallId: string, result: string) => {
      void handleInteractiveToolResult(targetSessionId, toolCallId, result);
    },
    [handleInteractiveToolResult],
  );
  const handleTranscriptPlanConfirm = useCallback(
    (
      targetSessionId: string,
      toolCallId: string,
      choice: "execute" | "abandon",
    ) => {
      void handlePlanConfirm(targetSessionId, toolCallId, choice);
    },
    [handlePlanConfirm],
  );

  const handleStop = useCallback(() => {
    stopCurrentStream();
  }, [stopCurrentStream]);

  const composerDraftKey = useMemo(
    () => draftKeyForContext(sessionId, workspaceDirectory),
    [sessionId, workspaceDirectory],
  );

  const handleChatBarSend = useCallback(
    async (content: string, attachments: ChatBarAttachment[] = []) => {
      const normalizedAttachments = attachments.map((attachment) => ({
        ...attachment,
        mimeType: attachment.mimeType ?? "application/octet-stream",
      })) as SessionAttachment[];

      await handleSend(content, normalizedAttachments, {
        assertCurrent: () => {},
        sendOptions: { draftKey: composerDraftKey },
      });
    },
    [composerDraftKey, handleSend],
  );

  const handleRenameSession = useCallback(() => {
    if (!sessionId) {
      return;
    }
    setRenameDraft((sessionTitle || "").trim() || "Untitled");
    setRenameOpen(true);
  }, [sessionId, sessionTitle]);

  const handleRenameCancel = useCallback(() => {
    if (renameSaving) return;
    setRenameOpen(false);
  }, [renameSaving]);

  const handleRenameSave = useCallback(async () => {
    if (!sessionId || renameSaving) return;
    const nextTitle = renameDraft.trim();
    const currentTitle = (sessionTitle || "").trim();
    if (!nextTitle) {
      Alert.alert("Title required", "Enter a session title to continue.");
      return;
    }
    if (nextTitle === currentTitle) {
      setRenameOpen(false);
      return;
    }

    setRenameSaving(true);
    try {
      sessionStore.getState().setTitle(nextTitle);
      await sessionStore.getState().updateTitle(sessionId, nextTitle);
      setRenameOpen(false);
    } catch (error) {
      Alert.alert(
        "Rename failed",
        error instanceof Error
          ? error.message
          : "Could not update session title.",
      );
    } finally {
      setRenameSaving(false);
    }
  }, [renameDraft, renameSaving, sessionId, sessionStore, sessionTitle]);

  const handleToolboxClose = useCallback(() => {
    if (isDesktop) {
      setDesktopToolboxOpen(false);
    } else {
      setActiveSheet(null);
    }
  }, [isDesktop]);
  const handleToolboxOpen = useCallback(() => {
    finishToolboxOpenSpanRef.current?.();
    finishToolboxOpenSpanRef.current = beginMitsuroPerformanceSpan(
      "toolbox.open",
      activeMode,
    );
    if (isDesktop) {
      setDesktopToolboxOpen(true);
    } else {
      setActiveSheet("toolbox");
    }
  }, [activeMode, isDesktop]);

  // Prefer measured host; fall back to window so the band never full-bleeds.
  const effectivePaneWidth = useMemo(() => {
    if (desktopPaneWidth > 0) return desktopPaneWidth;
    if (!isDesktop) return windowWidth;
    const toolboxSlice = toolboxOpen ? TOOLBOX_DOCK_WIDTH : 0;
    return Math.max(0, windowWidth - toolboxSlice);
  }, [desktopPaneWidth, isDesktop, toolboxOpen, windowWidth]);

  const desktopChatMaxWidth = resolveDesktopChatMaxWidth(effectivePaneWidth);

  // Empty and placeholder sessions stay visually quiet. A real persisted title
  // appears only after the conversation has one.
  const displayTitle = displayThreadTitle(sessionTitle);
  // The selected pill reflects requestedMode immediately while expensive
  // surface activation waits for the quiet window. Read the requested store's
  // already-known title during that short gap so Code never appears above the
  // previous mode's title. The committed selector resumes ownership once both
  // modes agree.
  const requestedModeDisplayTitle = requestedMode === activeMode
    ? displayTitle
    : displayThreadTitle(
      stores.modes[requestedMode].session.getState().title,
    );

  const handleModeChange = useCallback(
    (mode: SessionType) => {
      if (mode === requestedMode) return;
      cancelPendingSessionSelection();
      finishModeSwitchSpanRef.current?.();
      finishModeSwitchSpanRef.current = beginMitsuroPerformanceSpan(
        "mode.switch",
        `${activeMode}->${mode}`,
      );
      setActiveSheet(null);
      setActiveTab(tabForSessionType(mode));
    },
    [
      activeMode,
      cancelPendingSessionSelection,
      requestedMode,
      setActiveTab,
    ],
  );
  useEffect(() => {
    finishModeSwitchSpanRef.current?.();
    finishModeSwitchSpanRef.current = null;
  }, [activeMode]);

  const modeSwipeBlocked = isDesktop || drawerOpen || toolboxOpen ||
    bottomControlsOpen;
  const modeSwipeBlockedRef = useRef(modeSwipeBlocked);
  modeSwipeBlockedRef.current = modeSwipeBlocked;
  const handleModeSwipe = useCallback(
    (translationX: number, velocityX: number) => {
      // A pan can begin before a drawer, toolbox, or composer overlay claims
      // the interaction. Re-check current ownership when its native end event
      // returns to JS so stale gestures cannot close newly opened chrome.
      if (modeSwipeBlockedRef.current) return;
      const nextMode = modeForHorizontalSwipe(
        requestedMode,
        translationX,
        velocityX,
      );
      if (!nextMode) {
        return;
      }
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
      handleModeChange(nextMode);
    },
    [handleModeChange, requestedMode],
  );
  const modeSwipeGesture = useMemo(
    () =>
      Gesture.Pan()
        .enabled(!modeSwipeBlocked)
        .activeOffsetX([-28, 28])
        .failOffsetY([-20, 20])
        .onEnd((event) => {
          runOnJS(handleModeSwipe)(event.translationX, event.velocityX);
        }),
    [
      handleModeSwipe,
      modeSwipeBlocked,
    ],
  );

  const handleOpenThreads = useCallback(() => {
    setActiveSheet("threads");
  }, []);
  const handleCloseDrawer = useCallback(() => {
    setDrawerOpen(false);
  }, [setDrawerOpen]);
  const handleMobileHeaderHeightChange = useCallback((nextHeight: number) => {
    setMobileHeaderHeight((current) =>
      current === nextHeight ? current : nextHeight
    );
  }, []);
  const handleErrorBannerHeightChange = useCallback((nextHeight: number) => {
    setErrorBannerHeight((current) =>
      current === nextHeight ? current : nextHeight
    );
  }, []);
  const handleThinkingChange = useCallback(
    (level: ThinkingLevel) => {
      sessionStore.getState().setThinkingLevel(level);
    },
    [sessionStore],
  );
  const handlePermissionModeToggle = useCallback(() => {
    sessionStore.getState().togglePermissionMode();
  }, [sessionStore]);
  const handleWorkModeToggle = useCallback(() => {
    const state = sessionStore.getState();
    state.setMode(state.mode === "build" ? "plan" : "build");
  }, [sessionStore]);
  const handleOpenSettingsSheet = useCallback(() => {
    setActiveSheet(null);
    router.navigate("/(tabs)/settings");
  }, []);
  const handleOpenSettingsDesktop = useCallback(() => {
    router.navigate("/(tabs)/settings");
  }, []);
  const handleOpenHiveRun = useCallback(
    (id: string) => {
      void handleOpenSessionById(id);
    },
    [handleOpenSessionById],
  );
  const handleOpenProject = useCallback(
    (path: string, branch?: string | null) => {
      void openProjectInCode(path, branch);
    },
    [openProjectInCode],
  );
  const handleNewSessionForType = useCallback(
    (type: SessionType) => {
      void handleNewSession(type);
    },
    [handleNewSession],
  );
  const handleNewCodeSession = useCallback(() => {
    void handleNewSession("code");
  }, [handleNewSession]);
  const handleNewSessionWithDir = useCallback(
    (path: string) => {
      void handleDirectorySelected(path);
    },
    [handleDirectorySelected],
  );
  const handleDesktopTabChange = useCallback(
    (index: number) => {
      handleModeChange(sessionTypeForTab(index));
    },
    [handleModeChange],
  );

  const topBar = isDesktop
    ? (
      <Animated.View
        style={[
          styles.topBar,
          styles.topBarDesktop,
          entrance.settled ? null : entrance.topBarStyle,
        ]}
      >
        <Pressable
          onPress={handleRenameSession}
          style={[
            styles.titleBtn,
            displayTitle
              ? {
                borderColor: t.glass.border,
                backgroundColor: t.glass.background,
              }
              : { borderColor: "transparent", backgroundColor: "transparent" },
          ]}
          disabled={!sessionId || !displayTitle}
          accessibilityRole="button"
          accessibilityLabel="Rename thread"
        >
          <Text
            style={[
              styles.title,
              {
                color: displayTitle ? t.foreground : "transparent",
              },
            ]}
            numberOfLines={1}
          >
            {displayTitle || " "}
          </Text>
        </Pressable>

        <View style={styles.topBarActions}>
          <Pressable
            onPress={() => {
              void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
              if (toolboxOpen) {
                handleToolboxClose();
              } else {
                handleToolboxOpen();
              }
            }}
            style={[
              styles.toolboxCornerBtn,
              toolboxOpen ? { backgroundColor: `${t.thinking}22` } : null,
            ]}
            accessibilityRole="button"
            accessibilityLabel={toolboxOpen ? "Close toolbox" : "Open toolbox"}
          >
            <Toolbox
              size={20}
              color={toolboxOpen ? t.thinking : t.mutedForeground}
              strokeWidth={1.8}
            />
          </Pressable>
        </View>
      </Animated.View>
    )
    : (
      <Animated.View
        style={[
          styles.mobileTopBarOverlay,
          entrance.settled ? null : entrance.topBarStyle,
        ]}
      >
        <MobileAppHeader
          mode={requestedMode}
          title={requestedModeDisplayTitle}
          onModeChange={handleModeChange}
          onOpenThreads={handleOpenThreads}
          onOpenToolbox={handleToolboxOpen}
          onHeightChange={handleMobileHeaderHeightChange}
          onTitlePress={requestedMode === activeMode &&
              sessionId &&
              requestedModeDisplayTitle &&
              activeMode !== "hive"
            ? handleRenameSession
            : undefined}
        />
      </Animated.View>
    );

  const sharedComposer = (
    <Animated.View
      pointerEvents="box-none"
      style={[
        {
          position: "absolute",
          top: 0,
          right: 0,
          bottom: 0,
          left: 0,
          overflow: "visible",
          zIndex: 300,
        },
        entrance.settled ? null : entrance.bottomBarStyle,
      ]}
    >
      <ChatBar
        draftKey={composerDraftKey}
        sessionId={sessionId}
        onSend={handleChatBarSend}
        onStop={handleStop}
        onHeightChange={setComposerReserveHeight}
        isStreaming={isStreaming}
        disabled={!isConnected}
        thinkingLevel={thinkingLevel as ThinkingLevel}
        onThinkingChange={handleThinkingChange}
        permissionMode={permissionMode as PermissionMode}
        onPermissionModeToggle={handlePermissionModeToggle}
        fastModeEnabled={fastModeEnabled}
        fastModeSupported={fastModeSupported}
        onFastModeToggle={handleFastModeToggle}
        mode={mode}
        onModeToggle={handleWorkModeToggle}
        onModelSelect={handleModelSelect}
        model={model}
        modelKey={modelKey}
        models={models}
        sessionType={sessionTypeForTab(activeTab)}
        workspaceDirectory={workspaceDirectory}
        targetBranch={workspaceTargetBranch}
        tokenCount={tokenCount}
        onOverlayOpenChange={setBottomControlsOpen}
        screenActive={screenActive}
        contentMaxWidth={isDesktop ? desktopChatMaxWidth : undefined}
      />
    </Animated.View>
  );

  // One transcript tree only. Keeping three absolute FlatLists mounted for
  // "warm modes" crashed native on mode switch (especially leaving chat).
  // Session switches still avoid remount via no key + scroll restore.
  // Messages and their primitive Worker-control projection are both owned by
  // ActiveConversationSurface; the outer shell never subscribes to messages.
  const chatTranscriptSurface = (
    <Animated.View
      style={[
        styles.flex,
        entrance.settled
          ? null
          : entrance.contentStyle,
      ]}
    >
      <ActiveConversationSurface
        activeMode={activeMode}
        sessionType={activeMode}
        activeToolCallId={activeToolCallId}
        bottomPadding={composerReserveHeight}
        topFadeHeight={isDesktop ? undefined : mobileHeaderHeight + 36}
        topFadeOffset={isDesktop ? undefined : 0}
        topContentPadding={isDesktop ? undefined : mobileHeaderHeight + 16}
        hideJumpToLatest={bottomControlsOpen}
        showPlanTracker={true}
        hidePlanTracker={bottomControlsOpen}
        errorBannerHeight={errorBannerHeight}
        onErrorBannerHeightChange={handleErrorBannerHeightChange}
        onApproveTool={handleApproveTranscriptTool}
        onDenyTool={handleDenyTranscriptTool}
        onSubmitToolResult={handleSubmitTranscriptTool}
        onPlanConfirm={handleTranscriptPlanConfirm}
      />
    </Animated.View>
  );

  const transcriptAndComposer = (
    <View style={styles.flex}>
      {chatTranscriptSurface}
      {sharedComposer}
    </View>
  );

  const chatMain = (
    <View style={styles.flex}>
      {isDesktop
        ? (
          <View
            style={styles.desktopChatColumnHost}
            onLayout={(event) => {
              const next = Math.round(event.nativeEvent.layout.width);
              setDesktopPaneWidth((prev) => (prev === next ? prev : next));
            }}
          >
            {/* Full-pane chrome: title + toolbox button in the true top-right. */}
            {topBar}
            {/* Messages + composer share a centered soft-capped band. */}
            <View
              style={[
                styles.desktopChatColumn,
                {
                  maxWidth: desktopChatMaxWidth || DESKTOP_CHAT_MAX_WIDTH,
                  width: "100%",
                },
              ]}
            >
              {transcriptAndComposer}
            </View>
          </View>
        )
        : (
          <>
            {topBar}
            {transcriptAndComposer}
          </>
        )}
    </View>
  );

  const chatContent = (
    <SafeAreaView
      style={[styles.container, { backgroundColor: t.background }]}
      edges={isDesktop ? [] : ["top"]}
    >
      {isDesktop
        ? (
          // Desktop: chat fills remaining width; toolbox is a fixed-width rail.
          <View style={styles.desktopSplit}>
            <View style={styles.desktopSplitChat}>{chatMain}</View>
            {toolboxOpen
              ? (
                <ToolboxPanel
                  variant="dock"
                  visible={toolboxOpen}
                  onClose={handleToolboxClose}
                  activeTab={toolboxTab}
                  onTabChange={setToolboxTab}
                  sessionType={activeMode}
                  projectDirectory={workspaceDirectory}
                  onOpenSettings={() => router.navigate("/(tabs)/settings")}
                  onOpenHiveRun={(id) => void handleOpenSessionById(id)}
                  onOpenProject={(path, branch) =>
                    void openProjectInCode(path, branch)}
                />
              )
              : null}
          </View>
        )
        : (
          <>
            {chatMain}
            <ToolboxPanel
              variant="overlay"
              visible={toolboxOpen}
              onClose={handleToolboxClose}
              activeTab={toolboxTab}
              onTabChange={setToolboxTab}
              sessionType={activeMode}
              projectDirectory={workspaceDirectory}
              onOpenSettings={() => {
                setActiveSheet(null);
                router.navigate("/(tabs)/settings");
              }}
              onOpenHiveRun={(id) => void handleOpenSessionById(id)}
              onOpenProject={(path, branch) =>
                void openProjectInCode(path, branch)}
            />
          </>
        )}
    </SafeAreaView>
  );

  const mobileConversationSurface = (
    <GestureDetector gesture={modeSwipeGesture}>
      <View
        style={[
          styles.flex,
          {
            overflow: "hidden",
            backgroundColor: t.background,
          },
        ]}
      >
        <View
          style={{
            flex: 1,
            backgroundColor: t.background,
          }}
        >
          {chatTranscriptSurface}
        </View>
      </View>
    </GestureDetector>
  );

  const mobileContent = (
    <AdaptiveMaterialBlurTargetProvider suspended={backdropSuspended}>
      <SafeAreaView
        style={[styles.container, { backgroundColor: t.background }]}
        edges={["top"]}
      >
        {mobileConversationSurface}
        {topBar}
        {sharedComposer}
        <ToolboxPanel
          variant="overlay"
          visible={toolboxOpen}
          onClose={handleToolboxClose}
          activeTab={toolboxTab}
          onTabChange={setToolboxTab}
          sessionType={activeMode}
          projectDirectory={workspaceDirectory}
          onOpenSettings={handleOpenSettingsSheet}
          onOpenHiveRun={handleOpenHiveRun}
          onOpenProject={handleOpenProject}
        />
      </SafeAreaView>
    </AdaptiveMaterialBlurTargetProvider>
  );

  const renameModal = (
    <Modal
      visible={renameOpen}
      transparent
      animationType="fade"
      onRequestClose={handleRenameCancel}
    >
      <Pressable style={styles.renameBackdrop} onPress={handleRenameCancel}>
        <Pressable
          style={[
            styles.renameCard,
            {
              backgroundColor: t.background,
              borderColor: t.border,
            },
          ]}
          onPress={(event) => event.stopPropagation()}
        >
          <Text style={[styles.renameTitle, { color: t.foreground }]}>
            Rename session
          </Text>
          <TextInput
            value={renameDraft}
            onChangeText={setRenameDraft}
            autoFocus
            editable={!renameSaving}
            placeholder="Session title"
            placeholderTextColor={t.mutedForeground}
            style={[
              styles.renameInput,
              {
                color: t.foreground,
                borderColor: t.border,
                backgroundColor: t.background,
              },
            ]}
            onSubmitEditing={() => {
              void handleRenameSave();
            }}
          />
          <View style={styles.renameActions}>
            <Pressable
              onPress={handleRenameCancel}
              disabled={renameSaving}
              style={[styles.renameButton, { borderColor: t.border }]}
            >
              <Text
                style={[styles.renameButtonText, { color: t.mutedForeground }]}
              >
                Cancel
              </Text>
            </Pressable>
            <Pressable
              onPress={() => {
                void handleRenameSave();
              }}
              disabled={renameSaving}
              style={[
                styles.renameButton,
                styles.renameButtonPrimary,
                { backgroundColor: t.userMessage },
              ]}
            >
              <Text style={[styles.renameButtonText, { color: t.onAccent }]}>
                {renameSaving ? "Saving…" : "Save"}
              </Text>
            </Pressable>
          </View>
        </Pressable>
      </Pressable>
    </Modal>
  );

  return (
    <DesktopShell
      sessions={sessions}
      activeSessionId={sessionId}
      onSelectSession={handleOpenSession}
      onNewSession={handleNewCodeSession}
      onNewSessionWithDir={handleNewSessionWithDir}
      onDeleteSession={handleDeleteSession}
      onOpenSettings={handleOpenSettingsDesktop}
      activeTab={activeTab}
      onTabChange={handleDesktopTabChange}
    >
      <AdaptiveMaterialMotionGate safe={entrance.materialSafe}>
        <StreamSideEffectsCoordinator
          activeMode={activeMode}
          suppressCompletionRef={suppressCompletionRef}
        />
        {renameModal}
        {isDesktop ? chatContent : mobileContent}

        {!isDesktop && (
          <SessionDrawer
            isOpen={drawerOpen}
            onClose={handleCloseDrawer}
            sessions={sessions}
            activeSessionId={sessionId}
            onSelectSession={handleOpenSession}
            onNewSession={handleNewSessionForType}
            onNewSessionWithDir={handleNewSessionWithDir}
            onDeleteSession={handleDeleteSession}
            onSetSessionPinned={handleSetSessionPinned}
            onSetSessionArchived={handleSetSessionArchived}
            onSetProjectPinned={handleSetProjectPinned}
            onSetProjectArchived={handleSetProjectArchived}
            onDeleteProjectSessions={handleDeleteProjectSessions}
            onOpenSettings={handleOpenSettingsSheet}
            activeMode={activeMode}
          />
        )}
      </AdaptiveMaterialMotionGate>
    </DesktopShell>
  );
}
