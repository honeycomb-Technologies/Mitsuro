import { memo, useCallback, useMemo, useState } from "react";
import { useRouter } from "expo-router";
import {
  ActivityIndicator,
  Platform,
  Pressable,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { ChevronDown, ChevronRight, Users } from "lucide-react-native";
import type { ToolCall } from "@mitsuro/api";
import { useConnection } from "../../hooks/useConnection";
import { useThemeContext } from "../../hooks/useTheme";
import * as Haptics from "../../platform/haptics";
import { BashOutput } from "./BashOutput";
import { DotEchoIndicator } from "./DotEchoIndicator";
import { ToolDiffViewer } from "./ToolDiffViewer";
import { prefetchChildSession } from "./childSessionCache";
import { buildReadFilePresentation } from "./toolDiffModel";
import { presentTool } from "./toolPresentation";
import {
  formatAmpToolStepLine,
  stripLeadingThinkingHeading,
  summarizeWorkPhase,
  type AmpToolStepLine,
  type WorkPhaseStep,
} from "./workPhaseModel";
import { usePauseTranscriptAutoFollow } from "./transcriptAutoFollowContext";

const MONO_FONT = Platform.select({
  ios: "Menlo",
  android: "monospace",
  default: "monospace",
});

interface WorkPhaseAccordionProps {
  steps: WorkPhaseStep[];
  sessionId?: string | null;
  isStreaming: boolean;
}

export const WorkPhaseAccordion = memo(function WorkPhaseAccordion({
  steps,
  sessionId,
  isStreaming,
}: WorkPhaseAccordionProps) {
  const { theme } = useThemeContext();
  const { client } = useConnection();
  const router = useRouter();
  const pauseTranscriptAutoFollow = usePauseTranscriptAutoFollow();
  const t = theme.colors;

  const [expanded, setExpanded] = useState(false);
  const [expandedSteps, setExpandedSteps] = useState<Record<string, boolean>>({});

  const summary = useMemo(
    () => summarizeWorkPhase(steps, isStreaming),
    [isStreaming, steps],
  );

  // Filter out empty or redundant heading-only thought items inside the rail
  // so expanding a single-heading phase jumps straight into the 1-line steps.
  const railSteps = useMemo(() => {
    return steps.filter((step) => {
      if (step.kind === "tool") return true;
      const body = stripLeadingThinkingHeading(step.content);
      if (!body && (!step.heading || step.heading === summary.singleHeadingTitle)) {
        return false;
      }
      return Boolean(body || step.heading);
    });
  }, [steps, summary.singleHeadingTitle]);

  const canExpandPhase = railSteps.length > 0;

  const togglePhase = useCallback(() => {
    if (!canExpandPhase) return;
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    setExpanded((current) => {
      if (!current) {
        pauseTranscriptAutoFollow();
      }
      return !current;
    });
  }, [canExpandPhase, pauseTranscriptAutoFollow]);

  const toggleStep = useCallback(
    (stepId: string) => {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
      setExpandedSteps((current) => {
        if (!current[stepId]) {
          pauseTranscriptAutoFollow();
        }
        return {
          ...current,
          [stepId]: !current[stepId],
        };
      });
    },
    [pauseTranscriptAutoFollow],
  );

  const openChildAgent = useCallback(
    (childSessionId: string, title: string) => {
      if (!sessionId) return;
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
      router.push({
        pathname: "/agent/[sessionId]/[groupId]/[taskId]",
        params: {
          sessionId,
          groupId: "child-session",
          taskId: childSessionId,
          name: title,
          fromParent: "1",
        },
      } as never);
    },
    [router, sessionId],
  );

  return (
    <View style={styles.root}>
      <Pressable
        accessibilityRole={canExpandPhase ? "button" : undefined}
        accessibilityState={canExpandPhase ? { expanded } : undefined}
        disabled={!canExpandPhase}
        onPress={togglePhase}
        hitSlop={6}
        style={({ pressed }) => [
          styles.header,
          pressed && canExpandPhase && styles.pressed,
        ]}
      >
        {summary.isRunning ? (
          <View style={styles.liveDot}>
            <DotEchoIndicator color={t.pulse} />
          </View>
        ) : null}
        <Text
          numberOfLines={1}
          style={[
            styles.headerTitle,
            { color: summary.isRunning ? t.foreground : t.mutedForeground },
          ]}
        >
          {summary.title}
        </Text>
        {summary.errorCount > 0 ? (
          <Text style={[styles.errorBadge, { color: t.error }]} numberOfLines={1}>
            · {summary.errorCount} failed
          </Text>
        ) : null}
        {canExpandPhase ? (
          <View style={styles.chevron}>
            {expanded ? (
              <ChevronDown size={14} color={t.mutedForeground} />
            ) : (
              <ChevronRight size={14} color={t.mutedForeground} />
            )}
          </View>
        ) : null}
      </Pressable>

      {expanded && railSteps.length > 0 ? (
        <View style={[styles.rail, { borderLeftColor: `${t.border}cc` }]}>
          {railSteps.map((step) => {
            if (step.kind === "thought") {
              const body = stripLeadingThinkingHeading(step.content);
              const label =
                step.heading && step.heading !== summary.singleHeadingTitle
                  ? step.heading
                  : "Reasoning";
              const isOpen = Boolean(expandedSteps[step.id]);
              const canOpen = body.length > 0;
              return (
                <View key={step.id} style={styles.stepItem}>
                  <Pressable
                    accessibilityRole={canOpen ? "button" : undefined}
                    disabled={!canOpen}
                    onPress={() => toggleStep(step.id)}
                    hitSlop={4}
                    style={({ pressed }) => [
                      styles.stepRow,
                      pressed && canOpen && styles.pressed,
                    ]}
                  >
                    <Text
                      numberOfLines={1}
                      style={[styles.thoughtHeading, { color: t.mutedForeground }]}
                    >
                      {label}
                    </Text>
                    {canOpen ? (
                      <View style={styles.stepChevron}>
                        {isOpen ? (
                          <ChevronDown size={12} color={t.mutedForeground} />
                        ) : (
                          <ChevronRight size={12} color={t.mutedForeground} />
                        )}
                      </View>
                    ) : null}
                  </Pressable>
                  {isOpen && body ? (
                    <View
                      style={[
                        styles.detailBox,
                        { backgroundColor: t.surface, borderColor: t.border },
                      ]}
                    >
                      <Text
                        selectable
                        style={[styles.thoughtBody, { color: t.mutedForeground }]}
                      >
                        {body}
                      </Text>
                    </View>
                  ) : null}
                </View>
              );
            }

            const line = formatAmpToolStepLine(
              step.toolCall,
              isStreaming && step.toolCall.status === "running",
            );
            const isStepOpen = Boolean(expandedSteps[step.id]);
            const canJumpToAgent = Boolean(
              line.isAgent && line.childSessionId && sessionId,
            );
            return (
              <WorkPhaseToolRow
                key={step.id}
                stepId={step.id}
                toolCall={step.toolCall}
                line={line}
                isOpen={isStepOpen}
                canJumpToAgent={canJumpToAgent}
                onToggle={() => toggleStep(step.id)}
                onPrefetchAgent={() => {
                  if (client && line.childSessionId) {
                    void prefetchChildSession(
                      client,
                      line.childSessionId,
                      line.isRunning,
                    );
                  }
                }}
                onOpenAgent={() => {
                  if (line.childSessionId) {
                    openChildAgent(line.childSessionId, line.target || "Agent");
                  }
                }}
              />
            );
          })}
        </View>
      ) : null}
    </View>
  );
});

const WorkPhaseToolRow = memo(function WorkPhaseToolRow({
  toolCall,
  line,
  isOpen,
  canJumpToAgent,
  onToggle,
  onPrefetchAgent,
  onOpenAgent,
}: {
  stepId: string;
  toolCall: ToolCall;
  line: AmpToolStepLine;
  isOpen: boolean;
  canJumpToAgent: boolean;
  onToggle: () => void;
  onPrefetchAgent: () => void;
  onOpenAgent: () => void;
}) {
  const { theme } = useThemeContext();
  const t = theme.colors;

  const presentation = useMemo(
    () => presentTool(toolCall, { isStreaming: line.isRunning }),
    [line.isRunning, toolCall],
  );
  const canInspectInline =
    presentation.canExpand ||
    Boolean(toolCall.output) ||
    Boolean(presentation.diff);
  const interactive = canJumpToAgent || canInspectInline;

  const verbColor = line.isError
    ? t.error
    : line.isPolicyRedirect
      ? t.warning
      : t.mutedForeground;
  const targetColor = line.isError ? t.error : t.foreground;
  const metaColor = line.isError
    ? t.error
    : line.isPolicyRedirect
      ? t.warning
      : t.mutedForeground;

  return (
    <View style={styles.stepItem}>
      <Pressable
        accessibilityRole={interactive ? "button" : undefined}
        disabled={!interactive}
        onPressIn={canJumpToAgent ? onPrefetchAgent : undefined}
        onPress={canJumpToAgent ? onOpenAgent : onToggle}
        onLongPress={canJumpToAgent && canInspectInline ? onToggle : undefined}
        hitSlop={4}
        style={({ pressed }) => [
          styles.stepRow,
          pressed && interactive && styles.pressed,
        ]}
      >
        {line.isRunning ? (
          <View style={styles.stepSpinner}>
            <ActivityIndicator size="small" color={t.pulse} />
          </View>
        ) : line.isAgent ? (
          <Users
            size={12}
            color={line.isError ? t.error : t.mutedForeground}
            strokeWidth={1.8}
          />
        ) : null}

        <Text numberOfLines={1} style={styles.stepLineText}>
          <Text style={[styles.stepVerb, { color: verbColor }]}>{line.verb}</Text>
          {line.target ? (
            <Text
              style={[
                styles.stepTarget,
                line.monoTarget && styles.stepTargetMono,
                { color: targetColor },
              ]}
            >
              {` ${line.target}`}
            </Text>
          ) : null}
          {line.meta ? (
            <Text style={[styles.stepMeta, { color: metaColor }]}>
              {`  ${line.meta}`}
            </Text>
          ) : null}
        </Text>

        {canJumpToAgent ? (
          <View style={styles.stepChevron}>
            <ChevronRight size={12} color={t.mutedForeground} />
          </View>
        ) : null}
      </Pressable>

      {isOpen ? (
        <WorkPhaseToolDetail toolCall={toolCall} isRunning={line.isRunning} />
      ) : null}
    </View>
  );
});

function WorkPhaseToolDetail({
  toolCall,
  isRunning,
}: {
  toolCall: ToolCall;
  isRunning: boolean;
}) {
  const { theme } = useThemeContext();
  const t = theme.colors;
  const presentation = useMemo(
    () => presentTool(toolCall, { isStreaming: isRunning }),
    [isRunning, toolCall],
  );

  if (presentation.family === "bash") {
    const command =
      typeof toolCall.arguments?.command === "string"
        ? toolCall.arguments.command
        : undefined;
    return (
      <View style={styles.detailWrap}>
        <BashOutput
          command={command}
          output={toolCall.output ?? ""}
          mode="log"
        />
      </View>
    );
  }

  if (
    (presentation.family === "edit" || presentation.family === "write") &&
    presentation.diff
  ) {
    return (
      <View style={styles.detailWrap}>
        <ToolDiffViewer presentation={presentation.diff} />
      </View>
    );
  }

  if (presentation.family === "read") {
    const readPresentation = buildReadFilePresentation(toolCall);
    if (readPresentation) {
      return (
        <View style={styles.detailWrap}>
          <ToolDiffViewer presentation={readPresentation} />
        </View>
      );
    }
  }

  const output = toolCall.output?.trim();
  if (!output) {
    return (
      <View
        style={[
          styles.detailBox,
          { backgroundColor: t.surface, borderColor: t.border },
        ]}
      >
        <Text style={[styles.emptyDetail, { color: t.mutedForeground }]}>
          {isRunning ? "Running…" : "No output"}
        </Text>
      </View>
    );
  }

  return (
    <View
      style={[
        styles.detailBox,
        { backgroundColor: t.surface, borderColor: t.border },
      ]}
    >
      <Text
        selectable
        numberOfLines={45}
        style={[styles.outputMono, { color: t.foreground }]}
      >
        {output.slice(0, 4000)}
      </Text>
    </View>
  );
}

const styles = StyleSheet.create({
  root: {
    paddingVertical: 1,
  },
  header: {
    flexDirection: "row",
    alignItems: "center",
    alignSelf: "flex-start",
    maxWidth: "100%",
    gap: 5,
    paddingVertical: 4,
    paddingRight: 4,
  },
  pressed: {
    opacity: 0.65,
  },
  liveDot: {
    marginRight: 2,
  },
  headerTitle: {
    flexShrink: 1,
    fontSize: 14,
    lineHeight: 20,
    fontWeight: "400",
  },
  errorBadge: {
    fontSize: 12,
    lineHeight: 18,
    fontWeight: "500",
    flexShrink: 0,
  },
  chevron: {
    opacity: 0.72,
    flexShrink: 0,
    marginTop: 1,
  },
  rail: {
    marginTop: 3,
    marginLeft: 3,
    paddingLeft: 12,
    borderLeftWidth: 1,
    gap: 5,
  },
  stepItem: {
    gap: 4,
  },
  stepRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
    minHeight: 22,
    paddingVertical: 1,
  },
  stepSpinner: {
    transform: [{ scale: 0.65 }],
    width: 14,
    height: 14,
    alignItems: "center",
    justifyContent: "center",
  },
  stepLineText: {
    flex: 1,
    fontSize: 13.5,
    lineHeight: 19,
  },
  stepVerb: {
    fontSize: 13.5,
    fontWeight: "400",
  },
  stepTarget: {
    fontSize: 13.5,
    fontWeight: "400",
  },
  stepTargetMono: {
    fontFamily: MONO_FONT,
    fontSize: 12.5,
  },
  stepMeta: {
    fontSize: 12,
    fontFamily: MONO_FONT,
    opacity: 0.78,
  },
  stepChevron: {
    opacity: 0.65,
    flexShrink: 0,
  },
  thoughtHeading: {
    flexShrink: 1,
    fontSize: 12.5,
    lineHeight: 18,
    opacity: 0.85,
  },
  thoughtBody: {
    fontSize: 12.5,
    lineHeight: 18,
  },
  detailWrap: {
    marginTop: 2,
    marginBottom: 4,
  },
  detailBox: {
    marginTop: 2,
    marginBottom: 4,
    borderRadius: 8,
    borderWidth: StyleSheet.hairlineWidth,
    paddingHorizontal: 10,
    paddingVertical: 8,
  },
  outputMono: {
    fontFamily: MONO_FONT,
    fontSize: 11.5,
    lineHeight: 16.5,
  },
  emptyDetail: {
    fontSize: 12,
  },
});
