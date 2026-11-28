import { useEffect, useMemo, useState } from "react";
import {
  Pressable,
  StyleSheet,
  Text,
  View,
} from "react-native";
import {
  ChevronDown,
  ChevronRight,
  Layers,
  X,
} from "lucide-react-native";
import type { Report } from "@mitsuro/api";
import { useConnection } from "../../hooks/useConnection";
import { useThemeContext } from "../../hooks/useTheme";
import * as Haptics from "../../platform/haptics";
import { DetailPaneSkeleton } from "../ui/Skeleton";
import {
  artifactKindLabel,
  reportToArtifact,
} from "../artifacts/artifactModel";
import {
  ArtifactFullscreenModal,
  ArtifactKindIcon,
  ArtifactViewer,
  artifactKindAccent,
} from "../artifacts/ArtifactViewer";

interface InlineReportCardProps {
  reportId: string;
  defaultExpanded?: boolean;
  onDismiss?: () => void;
}

export function InlineReportCard({
  reportId,
  defaultExpanded = false,
  onDismiss,
}: InlineReportCardProps) {
  const { client } = useConnection();
  const { theme } = useThemeContext();
  const t = theme.colors;
  const [expanded, setExpanded] = useState(defaultExpanded);
  const [fullscreenOpen, setFullscreenOpen] = useState(false);
  const [report, setReport] = useState<Report | null>(null);
  const [isLoading, setIsLoading] = useState(defaultExpanded);
  const [error, setError] = useState<string | null>(null);

  const shouldLoad = expanded || fullscreenOpen;

  useEffect(() => {
    if (!shouldLoad || report?.id === reportId) {
      return;
    }
    if (!client) {
      setIsLoading(false);
      setError("Artifact is unavailable while disconnected.");
      return;
    }

    let cancelled = false;
    setIsLoading(true);
    setError(null);
    void client
      .getReport(reportId)
      .then((nextReport) => {
        if (!cancelled) {
          setReport(nextReport);
        }
      })
      .catch((loadError: unknown) => {
        if (!cancelled) {
          setError(
            loadError instanceof Error ? loadError.message : "Failed to load artifact.",
          );
        }
      })
      .finally(() => {
        if (!cancelled) {
          setIsLoading(false);
        }
      });

    return () => {
      cancelled = true;
    };
  }, [client, report?.id, reportId, shouldLoad]);

  const artifact = useMemo(
    () => (report ? reportToArtifact(report) : null),
    [report],
  );
  const accent = artifact ? artifactKindAccent(artifact.kind, t) : t.pulse;
  const kindLabel = artifact
    ? artifactKindLabel(artifact.kind, artifact.language)
    : "Artifact";

  return (
    <>
      <View
        style={[
          styles.card,
          {
            borderColor: `${accent}3c`,
            backgroundColor: t.surface,
          },
        ]}
      >
        <View style={styles.header}>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={expanded ? "Collapse artifact" : "Expand artifact"}
            onPress={() => {
              void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
              setExpanded((value) => !value);
            }}
            style={styles.toggle}
          >
            {artifact ? (
              <ArtifactKindIcon kind={artifact.kind} size={15} color={accent} />
            ) : (
              <Layers size={15} color={accent} strokeWidth={1.9} />
            )}
            <View style={styles.titleBlock}>
              <Text
                style={[styles.title, { color: t.foreground }]}
                numberOfLines={1}
              >
                {report?.title ?? "Artifact"}
              </Text>
              <Text
                style={[styles.summary, { color: t.mutedForeground }]}
                numberOfLines={1}
              >
                {!expanded && report?.summary ? `${kindLabel} · ${report.summary}` : kindLabel}
              </Text>
            </View>
            {expanded ? (
              <ChevronDown size={15} color={t.mutedForeground} />
            ) : (
              <ChevronRight size={15} color={t.mutedForeground} />
            )}
          </Pressable>

          {onDismiss ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Dismiss artifact"
              onPress={onDismiss}
              hitSlop={8}
              style={styles.actionBtn}
            >
              <X size={15} color={t.mutedForeground} />
            </Pressable>
          ) : null}
        </View>

        {expanded ? (
          <View style={[styles.content, { borderTopColor: t.border }]}>
            {isLoading ? <DetailPaneSkeleton /> : null}
            {error ? <Text style={[styles.error, { color: t.error }]}>{error}</Text> : null}
            {artifact ? (
              <View style={styles.viewerFrame}>
                <ArtifactViewer
                  artifact={artifact}
                  onRequestFullscreen={() => setFullscreenOpen(true)}
                />
              </View>
            ) : null}
          </View>
        ) : null}
      </View>

      {artifact ? (
        <ArtifactFullscreenModal
          artifact={artifact}
          visible={fullscreenOpen}
          onClose={() => setFullscreenOpen(false)}
        />
      ) : null}
    </>
  );
}

const styles = StyleSheet.create({
  card: {
    borderWidth: 1,
    borderRadius: 14,
    overflow: "hidden",
    marginVertical: 4,
  },
  header: {
    flexDirection: "row",
    alignItems: "center",
    paddingHorizontal: 12,
    paddingVertical: 10,
    gap: 8,
  },
  toggle: {
    flex: 1,
    minWidth: 0,
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
  },
  iconWell: {
    width: 32,
    height: 32,
    borderRadius: 9,
    borderWidth: StyleSheet.hairlineWidth,
    alignItems: "center",
    justifyContent: "center",
  },
  titleBlock: {
    flex: 1,
    minWidth: 0,
    gap: 2,
  },
  title: {
    fontSize: 13.5,
    fontWeight: "600",
  },
  metaRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 5,
  },
  kindLabel: {
    fontSize: 11,
    fontWeight: "700",
  },
  summary: {
    flex: 1,
    fontSize: 12,
  },
  actionBtn: {
    width: 28,
    height: 28,
    borderRadius: 8,
    alignItems: "center",
    justifyContent: "center",
  },
  content: {
    borderTopWidth: StyleSheet.hairlineWidth,
  },
  viewerFrame: {
    minHeight: 280,
    maxHeight: 460,
  },
  error: {
    padding: 12,
    fontSize: 12,
    lineHeight: 17,
  },
});
