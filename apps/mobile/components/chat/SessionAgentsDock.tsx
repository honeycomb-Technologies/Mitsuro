import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useRouter } from "expo-router";
import {
  ActivityIndicator,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from "react-native";
import {
  AlertCircle,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  Users,
  XCircle,
} from "lucide-react-native";

import type { ChatMessage, SessionChildAgentResponse } from "@mitsuro/api";
import { useConnection } from "../../hooks/useConnection";
import * as Haptics from "../../platform/haptics";
import { AdaptiveMaterial } from "../ui/AdaptiveMaterial";
import { useThemeContext } from "../../hooks/useTheme";
import {
  prefetchChildSession,
  rememberChildAgentMetadata,
} from "./childSessionCache";
import {
  buildSessionAgentsDockModel,
  formatCompactTokens,
  type DockAgentItem,
} from "./sessionAgentsDockModel";

interface SessionAgentsDockProps {
  sessionId: string | null;
  childAgents: SessionChildAgentResponse[];
  messages: ChatMessage[];
  onHeightChange?: (height: number) => void;
}

export const SessionAgentsDock = memo(function SessionAgentsDock({
  sessionId,
  childAgents,
  messages,
  onHeightChange,
}: SessionAgentsDockProps) {
  const { theme } = useThemeContext();
  const { client } = useConnection();
  const t = theme.colors;
  const router = useRouter();
  const [expanded, setExpanded] = useState(false);
  const lastSessionIdRef = useRef(sessionId);
  const lastReportedHeightRef = useRef(0);

  const model = useMemo(
    () => buildSessionAgentsDockModel(childAgents, messages),
    [childAgents, messages],
  );

  useEffect(() => {
    if (childAgents.length > 0) {
      rememberChildAgentMetadata(childAgents);
    }
  }, [childAgents]);

  // Pre-warm the top child conversations the moment the user expands the dock
  // (or while only 1-2 active children exist) so tapping opens instantaneously.
  useEffect(() => {
    if (!expanded || !client || !model) return;
    for (const agent of model.agents.slice(0, 4)) {
      if (agent.childSessionId) {
        void prefetchChildSession(
          client,
          agent.childSessionId,
          agent.status === "running",
        );
      }
    }
  }, [client, expanded, model]);

  useEffect(() => {
    if (lastSessionIdRef.current === sessionId) return;
    lastSessionIdRef.current = sessionId;
    setExpanded(false);
  }, [sessionId]);

  useEffect(() => {
    if (model || lastReportedHeightRef.current === 0) return;
    lastReportedHeightRef.current = 0;
    onHeightChange?.(0);
  }, [model, onHeightChange]);

  const handleLayout = useCallback(
    ({ nativeEvent }: { nativeEvent: { layout: { height: number } } }) => {
      const nextHeight = Math.ceil(nativeEvent.layout.height);
      if (lastReportedHeightRef.current === nextHeight) return;
      lastReportedHeightRef.current = nextHeight;
      onHeightChange?.(nextHeight);
    },
    [onHeightChange],
  );

  const toggleExpanded = useCallback(() => {
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    setExpanded((current) => !current);
  }, []);

  const openAgent = useCallback(
    (agent: DockAgentItem) => {
      if (!sessionId || !agent.childSessionId) return;
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
      router.push({
        pathname: "/agent/[sessionId]/[groupId]/[taskId]",
        params: {
          sessionId,
          groupId: "child-session",
          taskId: agent.childSessionId,
          name: agent.title,
          fromParent: "1",
        },
      } as never);
    },
    [router, sessionId],
  );

  if (!model) return null;

  const isRunning = model.runningCount > 0;
  const hasStackBackLayers = !expanded && model.totalCount > 1;
  const accentColor = isRunning
    ? t.pulse
    : model.failedCount > 0 && model.completedCount === 0
      ? t.error
      : t.success;

  return (
    <View
      style={[styles.wrapper, hasStackBackLayers && styles.wrapperStacked]}
      onLayout={handleLayout}
    >
      {hasStackBackLayers && model.totalCount > 2 ? (
        <View
          pointerEvents="none"
          style={[
            styles.stackLayerFar,
            {
              borderColor: t.glass.border,
              backgroundColor: t.surface,
            },
          ]}
        />
      ) : null}

      {hasStackBackLayers ? (
        <View
          pointerEvents="none"
          style={[
            styles.stackLayerNear,
            {
              borderColor: isRunning ? `${t.pulse}38` : t.glass.border,
              backgroundColor: t.surface,
            },
          ]}
        />
      ) : null}

      <View
        style={[
          styles.card,
          {
            borderColor: isRunning ? `${t.pulse}52` : t.glass.border,
          },
        ]}
      >
        <AdaptiveMaterial tone="elevated" borderRadius={14} />

        {expanded ? (
          <View style={styles.expandedContent}>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Collapse active agents card"
              onPress={toggleExpanded}
              style={({ pressed }) => [
                styles.expandedHeader,
                { borderBottomColor: t.border },
                pressed && styles.pressed,
              ]}
            >
              <View style={styles.leadingIcon}>
                {isRunning ? (
                  <ActivityIndicator size="small" color={t.pulse} />
                ) : (
                  <Users size={15} color={accentColor} strokeWidth={2} />
                )}
              </View>
              <View style={styles.headerText}>
                <Text
                  numberOfLines={1}
                  style={[styles.headline, { color: t.foreground }]}
                >
                  {model.headline}
                </Text>
                <Text
                  numberOfLines={1}
                  style={[styles.subtitle, { color: t.mutedForeground }]}
                >
                  Tap an agent to view its conversation
                </Text>
              </View>
              <View
                style={[
                  styles.counterPill,
                  {
                    backgroundColor: `${accentColor}1c`,
                    borderColor: `${accentColor}40`,
                  },
                ]}
              >
                <Text style={[styles.counterText, { color: accentColor }]}>
                  {model.counterLabel}
                </Text>
              </View>
              <ChevronDown size={15} color={t.mutedForeground} />
            </Pressable>

            <ScrollView
              style={styles.agentScroll}
              contentContainerStyle={styles.agentScrollContent}
              nestedScrollEnabled
              showsVerticalScrollIndicator={false}
            >
              {model.agents.map((agent) => {
                const canOpen = Boolean(sessionId && agent.childSessionId);
                const rowColor =
                  agent.status === "running"
                    ? t.pulse
                    : agent.status === "completed"
                      ? t.success
                      : t.error;
                const tokenText = formatCompactTokens(agent.tokensUsed);
                const metaParts = [
                  agent.status === "running" && agent.currentTool
                    ? `running ${agent.currentTool}`
                    : agent.status,
                  agent.toolCalls > 0
                    ? `${agent.toolCalls} ${agent.toolCalls === 1 ? "tool" : "tools"}`
                    : null,
                  tokenText,
                ].filter(Boolean);

                return (
                  <Pressable
                    key={agent.id}
                    accessibilityRole={canOpen ? "button" : undefined}
                    accessibilityLabel={`Inspect agent ${agent.title}`}
                    disabled={!canOpen}
                    onPressIn={() => {
                      if (client && agent.childSessionId) {
                        void prefetchChildSession(
                          client,
                          agent.childSessionId,
                          agent.status === "running",
                        );
                      }
                    }}
                    onPress={() => openAgent(agent)}
                    style={({ pressed }) => [
                      styles.agentRow,
                      { borderColor: t.border, backgroundColor: `${t.background}88` },
                      pressed && canOpen && styles.pressed,
                    ]}
                  >
                    <View style={styles.rowIcon}>
                      {agent.status === "running" ? (
                        <ActivityIndicator size="small" color={t.pulse} />
                      ) : agent.status === "completed" ? (
                        <CheckCircle2 size={15} color={t.success} strokeWidth={2} />
                      ) : (
                        <XCircle size={15} color={t.error} strokeWidth={2} />
                      )}
                    </View>
                    <View style={styles.rowBody}>
                      <Text
                        numberOfLines={1}
                        style={[styles.rowTitle, { color: t.foreground }]}
                      >
                        {agent.title}
                      </Text>
                      <Text
                        numberOfLines={1}
                        style={[styles.rowMeta, { color: t.mutedForeground }]}
                      >
                        {metaParts.join(" · ")}
                      </Text>
                    </View>
                    <View style={styles.rowTrail}>
                      <Text style={[styles.rowStatusBadge, { color: rowColor }]}>
                        {agent.status === "running" ? "LIVE" : agent.status.toUpperCase()}
                      </Text>
                      {canOpen ? (
                        <ChevronRight size={14} color={t.mutedForeground} />
                      ) : null}
                    </View>
                  </Pressable>
                );
              })}
            </ScrollView>
          </View>
        ) : (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={`${model.headline}. Tap to expand agents`}
            onPressIn={() => {
              if (!client) return;
              for (const agent of model.agents.slice(0, 2)) {
                if (agent.childSessionId) {
                  void prefetchChildSession(
                    client,
                    agent.childSessionId,
                    agent.status === "running",
                  );
                }
              }
            }}
            onPress={toggleExpanded}
            style={({ pressed }) => [
              styles.collapsedRow,
              pressed && styles.pressed,
            ]}
          >
            <View style={styles.leadingIcon}>
              {isRunning ? (
                <ActivityIndicator size="small" color={t.pulse} />
              ) : model.failedCount > 0 && model.completedCount === 0 ? (
                <AlertCircle size={16} color={t.error} strokeWidth={2} />
              ) : (
                <CheckCircle2 size={16} color={t.success} strokeWidth={2} />
              )}
            </View>
            <View style={styles.headerText}>
              <Text
                numberOfLines={1}
                style={[styles.headline, { color: t.foreground }]}
              >
                {model.headline}
              </Text>
              <Text
                numberOfLines={1}
                style={[styles.subtitle, { color: t.mutedForeground }]}
              >
                {model.subtitle}
              </Text>
            </View>
            <View
              style={[
                styles.counterPill,
                {
                  backgroundColor: `${accentColor}1c`,
                  borderColor: `${accentColor}40`,
                },
              ]}
            >
              <Text style={[styles.counterText, { color: accentColor }]}>
                {model.counterLabel}
              </Text>
            </View>
            <ChevronUp size={15} color={t.mutedForeground} />
          </Pressable>
        )}
      </View>
    </View>
  );
});

const styles = StyleSheet.create({
  wrapper: {
    position: "relative",
    width: "100%",
  },
  wrapperStacked: {
    paddingTop: 7,
  },
  stackLayerFar: {
    position: "absolute",
    top: 0,
    left: 16,
    right: 16,
    height: 18,
    borderRadius: 12,
    borderWidth: StyleSheet.hairlineWidth,
    opacity: 0.55,
  },
  stackLayerNear: {
    position: "absolute",
    top: 3,
    left: 8,
    right: 8,
    height: 18,
    borderRadius: 13,
    borderWidth: StyleSheet.hairlineWidth,
    opacity: 0.82,
  },
  card: {
    borderRadius: 14,
    borderWidth: 1,
    overflow: "hidden",
  },
  collapsedRow: {
    flexDirection: "row",
    alignItems: "center",
    paddingHorizontal: 12,
    paddingVertical: 9,
    gap: 10,
  },
  expandedContent: {
    overflow: "hidden",
  },
  expandedHeader: {
    flexDirection: "row",
    alignItems: "center",
    paddingHorizontal: 12,
    paddingVertical: 10,
    gap: 10,
    borderBottomWidth: StyleSheet.hairlineWidth,
  },
  leadingIcon: {
    width: 20,
    height: 20,
    alignItems: "center",
    justifyContent: "center",
  },
  headerText: {
    flex: 1,
    minWidth: 0,
    gap: 1,
  },
  headline: {
    fontSize: 13,
    lineHeight: 17,
    fontWeight: "600",
  },
  subtitle: {
    fontSize: 11,
    lineHeight: 15,
  },
  counterPill: {
    paddingHorizontal: 8,
    paddingVertical: 3,
    borderRadius: 999,
    borderWidth: StyleSheet.hairlineWidth,
  },
  counterText: {
    fontSize: 11,
    lineHeight: 14,
    fontWeight: "700",
    fontVariant: ["tabular-nums"],
  },
  agentScroll: {
    maxHeight: 220,
  },
  agentScrollContent: {
    padding: 8,
    gap: 6,
  },
  agentRow: {
    flexDirection: "row",
    alignItems: "center",
    paddingHorizontal: 10,
    paddingVertical: 9,
    borderRadius: 10,
    borderWidth: StyleSheet.hairlineWidth,
    gap: 9,
  },
  rowIcon: {
    width: 18,
    height: 18,
    alignItems: "center",
    justifyContent: "center",
  },
  rowBody: {
    flex: 1,
    minWidth: 0,
    gap: 2,
  },
  rowTitle: {
    fontSize: 12,
    lineHeight: 16,
    fontWeight: "600",
  },
  rowMeta: {
    fontSize: 11,
    lineHeight: 14,
    fontVariant: ["tabular-nums"],
  },
  rowTrail: {
    flexDirection: "row",
    alignItems: "center",
    gap: 4,
  },
  rowStatusBadge: {
    fontSize: 9,
    lineHeight: 12,
    fontWeight: "800",
    letterSpacing: 0.3,
  },
  pressed: {
    opacity: 0.72,
  },
});
