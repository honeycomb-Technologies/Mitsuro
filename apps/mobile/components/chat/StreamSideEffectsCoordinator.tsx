import { memo, useEffect, useMemo, useRef, type MutableRefObject } from "react";
import type { SessionType } from "@mitsuro/api";
import { beginMitsuroPerformanceSpan } from "@mitsuro/state";
import { useShallow } from "zustand/react/shallow";

import * as Haptics from "../../platform/haptics";
import { useNotifications } from "../../hooks/useNotifications";
import { useSessionStore } from "../../hooks/useStores";
import { createStreamEffectSelector } from "./streamEffectsModel";

interface StreamSideEffectsCoordinatorProps {
  activeMode: SessionType;
  suppressCompletionRef: MutableRefObject<boolean>;
}

function StreamSideEffectsCoordinatorComponent({
  activeMode,
  suppressCompletionRef,
}: StreamSideEffectsCoordinatorProps) {
  const selector = useMemo(createStreamEffectSelector, [activeMode]);
  const view = useSessionStore(useShallow(selector), activeMode);
  const previousStreamingRef = useRef(false);
  const currentStreamSessionIdRef = useRef<string | null>(null);
  const streamStartedAtRef = useRef<number | null>(null);
  const finishStreamSpanRef = useRef<(() => number | null) | null>(null);
  const notifiedApprovalIdsRef = useRef<Set<string>>(new Set());

  const {
    notificationLevel,
    notifyToolApproval,
    notifyStreamComplete,
  } = useNotifications();

  const awaitingApprovalCalls = useMemo(
    () =>
      view.currentTurnToolCalls.filter(
        (toolCall) => toolCall.status === "awaiting_approval",
      ),
    [view.currentTurnToolCalls],
  );

  useEffect(() => {
    const nextNotifiedIds = new Set<string>();
    if (!view.sessionId) {
      notifiedApprovalIdsRef.current = nextNotifiedIds;
      return;
    }

    for (const toolCall of awaitingApprovalCalls) {
      nextNotifiedIds.add(toolCall.id);
      if (notifiedApprovalIdsRef.current.has(toolCall.id)) continue;
      void notifyToolApproval(toolCall.id, toolCall.name, view.sessionId);
      if (notificationLevel !== "silent") {
        void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Warning);
      }
    }
    notifiedApprovalIdsRef.current = nextNotifiedIds;
  }, [
    notificationLevel,
    notifyToolApproval,
    awaitingApprovalCalls,
    view.sessionId,
  ]);

  useEffect(() => {
    const awaitingApproval =
      awaitingApprovalCalls[awaitingApprovalCalls.length - 1] ?? null;
    const shouldKeepActivity =
      Boolean(view.sessionId) && (view.isStreaming || Boolean(awaitingApproval));

    if (view.isStreaming && !previousStreamingRef.current) {
      suppressCompletionRef.current = false;
      currentStreamSessionIdRef.current = view.sessionId;
      streamStartedAtRef.current = Date.now();
      finishStreamSpanRef.current?.();
      finishStreamSpanRef.current = beginMitsuroPerformanceSpan(
        "stream.finish",
        view.sessionId ?? undefined,
      );
    }

    if (
      previousStreamingRef.current &&
      !view.isStreaming &&
      !awaitingApproval &&
      !suppressCompletionRef.current &&
      currentStreamSessionIdRef.current &&
      currentStreamSessionIdRef.current === view.sessionId
    ) {
      const startedAt = streamStartedAtRef.current ?? Date.now();
      void notifyStreamComplete(
        currentStreamSessionIdRef.current,
        view.title || "Chat",
        view.tokenCount,
        Math.max(0, Math.floor((Date.now() - startedAt) / 1000)),
      );
    }

    if (previousStreamingRef.current && !view.isStreaming) {
      finishStreamSpanRef.current?.();
      finishStreamSpanRef.current = null;
    }

    if (!shouldKeepActivity && !view.isStreaming) {
      suppressCompletionRef.current = false;
      currentStreamSessionIdRef.current = null;
      streamStartedAtRef.current = null;
    }
    previousStreamingRef.current = view.isStreaming;
  }, [
    awaitingApprovalCalls,
    notifyStreamComplete,
    suppressCompletionRef,
    view.isStreaming,
    view.sessionId,
    view.title,
    view.tokenCount,
  ]);

  useEffect(
    () => () => {
      finishStreamSpanRef.current?.();
      finishStreamSpanRef.current = null;
    },
    [],
  );

  return null;
}

export const StreamSideEffectsCoordinator = memo(
  StreamSideEffectsCoordinatorComponent,
);
