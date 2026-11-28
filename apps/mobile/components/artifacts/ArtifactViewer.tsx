import { memo, useCallback, useMemo, useState } from "react";
import {
  Modal,
  Platform,
  Pressable,
  ScrollView,
  Share,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { GestureHandlerRootView } from "react-native-gesture-handler";
import { WebView } from "react-native-webview";
import {
  BookmarkPlus,
  Check,
  Copy,
  FileCode2,
  FileJson,
  FileText,
  GitFork,
  Globe2,
  Maximize2,
  Share2,
  Sparkles,
  X,
} from "lucide-react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useThemeContext } from "../../hooks/useTheme";
import { useConnection } from "../../hooks/useConnection";
import * as Clipboard from "../../platform/clipboard";
import * as Haptics from "../../platform/haptics";
import { MarkdownContent } from "../chat/MarkdownContent";
import {
  type ArtifactItem,
  type ArtifactKind,
  artifactKindLabel,
  artifactSupportsPreview,
  buildArtifactPreviewHtml,
} from "./artifactModel";

interface ArtifactViewerProps {
  artifact: ArtifactItem;
  /** Compact embeds omit fullscreen header chrome when already inside a modal. */
  isFullscreen?: boolean;
  onRequestFullscreen?: () => void;
}

export function artifactKindAccent(
  kind: ArtifactKind,
  colors: ReturnType<typeof useThemeContext>["theme"]["colors"],
): string {
  switch (kind) {
    case "html":
      return colors.warning;
    case "svg":
    case "diagram":
      return colors.pulse;
    case "code":
      return colors.success;
    case "json":
      return colors.warning;
    case "document":
    default:
      return colors.thinking;
  }
}

export function ArtifactKindIcon({
  kind,
  size = 15,
  color,
}: {
  kind: ArtifactKind;
  size?: number;
  color: string;
}) {
  const props = { size, color, strokeWidth: 1.9 } as const;
  switch (kind) {
    case "html":
      return <Globe2 {...props} />;
    case "svg":
      return <Sparkles {...props} />;
    case "diagram":
      return <GitFork {...props} />;
    case "json":
      return <FileJson {...props} />;
    case "code":
      return <FileCode2 {...props} />;
    case "document":
    default:
      return <FileText {...props} />;
  }
}

function formatProjectLabel(path?: string | null): string | null {
  if (!path) return null;
  const parts = path.split("/").filter(Boolean);
  return parts.length <= 2 ? path : parts.slice(-2).join("/");
}

function formatTimestamp(value?: string | null): string {
  if (!value) return "";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return "";
  return date.toLocaleString([], {
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
  });
}

function ArtifactViewerComponent({
  artifact,
  isFullscreen = false,
  onRequestFullscreen,
}: ArtifactViewerProps) {
  const { theme } = useThemeContext();
  const { client } = useConnection();
  const t = theme.colors;
  const canPreview = artifactSupportsPreview(artifact.kind);
  const [viewMode, setViewMode] = useState<"preview" | "source">(
    canPreview ? "preview" : "source",
  );
  const [copied, setCopied] = useState(false);
  const [promoting, setPromoting] = useState(false);
  const [promoted, setPromoted] = useState(false);

  const accent = artifactKindAccent(artifact.kind, t);
  const kindLabel = artifactKindLabel(artifact.kind, artifact.language);
  const projectLabel = formatProjectLabel(artifact.projectDir);
  const timestamp = formatTimestamp(artifact.createdAt);

  const previewHtml = useMemo(() => {
    if (
      artifact.kind !== "html" &&
      artifact.kind !== "svg" &&
      artifact.kind !== "diagram"
    ) {
      return null;
    }
    return buildArtifactPreviewHtml(artifact, theme.scheme);
  }, [artifact, theme.scheme]);

  const codeLines = useMemo(() => artifact.content.split("\n"), [artifact.content]);

  const handleCopy = useCallback(() => {
    void Clipboard.setStringAsync(artifact.content);
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    setCopied(true);
    setTimeout(() => setCopied(false), 1400);
  }, [artifact.content]);

  const handleShare = useCallback(() => {
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    void Share.share({
      title: artifact.title,
      message: artifact.content,
    }).catch(() => {});
  }, [artifact.content, artifact.title]);

  const handlePromote = useCallback(async () => {
    if (!client || !artifact.reportId || promoting || promoted) return;
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
    setPromoting(true);
    try {
      await client.promoteReportToMemory(artifact.reportId, { memoryType: "project" });
      setPromoted(true);
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
    } catch {
      // Keep promote button retryable.
    } finally {
      setPromoting(false);
    }
  }, [artifact.reportId, client, promoted, promoting]);

  return (
    <View style={styles.root}>
      {/* Action & mode toolbar */}
      <View style={[styles.toolbar, { borderBottomColor: t.border }]}>
        <Text style={[styles.kindLabelText, { color: accent }]}>
          {kindLabel}
        </Text>

        <View style={styles.toolbarRight}>
          {canPreview ? (
            <View
              style={[
                styles.modeSegment,
                {
                  backgroundColor: t.surface,
                  borderColor: t.border,
                },
              ]}
            >
              <Pressable
                accessibilityRole="button"
                accessibilityState={{ selected: viewMode === "preview" }}
                onPress={() => {
                  void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
                  setViewMode("preview");
                }}
                style={[
                  styles.segmentBtn,
                  viewMode === "preview" && {
                    backgroundColor: `${accent}26`,
                  },
                ]}
              >
                <Text
                  style={[
                    styles.segmentLabel,
                    {
                      color:
                        viewMode === "preview" ? t.foreground : t.mutedForeground,
                    },
                  ]}
                >
                  Preview
                </Text>
              </Pressable>
              <Pressable
                accessibilityRole="button"
                accessibilityState={{ selected: viewMode === "source" }}
                onPress={() => {
                  void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
                  setViewMode("source");
                }}
                style={[
                  styles.segmentBtn,
                  viewMode === "source" && {
                    backgroundColor: `${accent}26`,
                  },
                ]}
              >
                <Text
                  style={[
                    styles.segmentLabel,
                    {
                      color:
                        viewMode === "source" ? t.foreground : t.mutedForeground,
                    },
                  ]}
                >
                  Source
                </Text>
              </Pressable>
            </View>
          ) : null}

          <Pressable
            accessibilityRole="button"
            accessibilityLabel={copied ? "Artifact copied" : "Copy artifact"}
            onPress={handleCopy}
            hitSlop={6}
            style={({ pressed }) => [
              styles.toolBtn,
              { opacity: pressed ? 0.65 : 1 },
            ]}
          >
            {copied ? (
              <Check size={15} color={t.success} strokeWidth={2.2} />
            ) : (
              <Copy size={15} color={t.mutedForeground} strokeWidth={1.8} />
            )}
          </Pressable>

          {Platform.OS !== "web" ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Share artifact"
              onPress={handleShare}
              hitSlop={6}
              style={({ pressed }) => [
                styles.toolBtn,
                { opacity: pressed ? 0.65 : 1 },
              ]}
            >
              <Share2 size={15} color={t.mutedForeground} strokeWidth={1.8} />
            </Pressable>
          ) : null}

          {artifact.reportId && client ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={
                promoted ? "Saved to memory" : "Save artifact to project memory"
              }
              onPress={() => void handlePromote()}
              disabled={promoting || promoted}
              hitSlop={6}
              style={({ pressed }) => [
                styles.toolBtn,
                { opacity: pressed ? 0.65 : 1 },
              ]}
            >
              {promoted ? (
                <Check size={15} color={t.success} strokeWidth={2.2} />
              ) : (
                <BookmarkPlus size={15} color={t.thinking} strokeWidth={1.8} />
              )}
            </Pressable>
          ) : null}

          {!isFullscreen && onRequestFullscreen ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Open artifact fullscreen"
              onPress={onRequestFullscreen}
              hitSlop={6}
              style={({ pressed }) => [
                styles.toolBtn,
                { opacity: pressed ? 0.65 : 1 },
              ]}
            >
              <Maximize2 size={15} color={t.mutedForeground} strokeWidth={1.8} />
            </Pressable>
          ) : null}
        </View>
      </View>

      {/* Body canvas */}
      {viewMode === "preview" && previewHtml ? (
        <View
          style={[
            styles.webCanvas,
            isFullscreen && styles.webCanvasFullscreen,
            { backgroundColor: t.background },
          ]}
        >
          <WebView
            source={{ html: previewHtml }}
            style={styles.webView}
            containerStyle={styles.webView}
            originWhitelist={["about:blank"]}
            javaScriptEnabled
            domStorageEnabled={false}
            incognito
            sharedCookiesEnabled={false}
            thirdPartyCookiesEnabled={false}
            allowFileAccess={false}
            allowFileAccessFromFileURLs={false}
            allowUniversalAccessFromFileURLs={false}
            setSupportMultipleWindows={false}
            onShouldStartLoadWithRequest={(request) =>
              request.url === "about:blank" || request.url === "about:blank#"
            }
          />
        </View>
      ) : viewMode === "preview" && artifact.kind === "document" ? (
        <ScrollView
          style={styles.docScroll}
          contentContainerStyle={styles.docContent}
          showsVerticalScrollIndicator={false}
        >
          {(projectLabel || timestamp || artifact.tags.length > 0) ? (
            <View style={styles.metaBlock}>
              {(projectLabel || timestamp) ? (
                <View style={styles.metaRow}>
                  {projectLabel ? (
                    <Text
                      numberOfLines={1}
                      style={[styles.metaText, { color: t.mutedForeground }]}
                    >
                      {projectLabel}
                    </Text>
                  ) : null}
                  {timestamp ? (
                    <Text style={[styles.metaTextRight, { color: t.mutedForeground }]}>
                      {timestamp}
                    </Text>
                  ) : null}
                </View>
              ) : null}
              {artifact.tags.length > 0 ? (
                <View style={styles.tagRow}>
                  {artifact.tags.map((tag) => (
                    <View
                      key={tag}
                      style={[
                        styles.tagPill,
                        {
                          backgroundColor: `${accent}16`,
                          borderColor: `${accent}36`,
                        },
                      ]}
                    >
                      <Text style={[styles.tagText, { color: accent }]}>{tag}</Text>
                    </View>
                  ))}
                </View>
              ) : null}
            </View>
          ) : null}

          <MarkdownContent content={artifact.content} />

          {artifact.sources.length > 0 ? (
            <View style={[styles.sourcesSection, { borderTopColor: t.border }]}>
              <Text style={[styles.sourcesTitle, { color: t.mutedForeground }]}>
                Sources
              </Text>
              {artifact.sources.map((source) => (
                <Text
                  key={source}
                  selectable
                  style={[styles.sourceItem, { color: t.foreground }]}
                >
                  {source}
                </Text>
              ))}
            </View>
          ) : null}
        </ScrollView>
      ) : (
        <ScrollView
          style={[styles.codeScroll, { backgroundColor: t.codeSurface }]}
          contentContainerStyle={styles.codeScrollContent}
          showsVerticalScrollIndicator={false}
        >
          <ScrollView horizontal nestedScrollEnabled showsHorizontalScrollIndicator>
            <View style={styles.codeTable}>
              {codeLines.slice(0, 600).map((line, index) => (
                <View key={index} style={styles.codeLineRow}>
                  <Text style={[styles.codeLineNum, { color: `${t.mutedForeground}75` }]}>
                    {index + 1}
                  </Text>
                  <Text selectable style={[styles.codeLineText, { color: t.foreground }]}>
                    {line || " "}
                  </Text>
                </View>
              ))}
              {codeLines.length > 600 ? (
                <Text style={[styles.codeTruncated, { color: t.mutedForeground }]}>
                  … {codeLines.length - 600} more lines (tap Copy for full source)
                </Text>
              ) : null}
            </View>
          </ScrollView>
        </ScrollView>
      )}
    </View>
  );
}

export const ArtifactViewer = memo(ArtifactViewerComponent);

export function ArtifactFullscreenModal({
  artifact,
  visible,
  onClose,
}: {
  artifact: ArtifactItem | null;
  visible: boolean;
  onClose: () => void;
}) {
  const { theme } = useThemeContext();
  const insets = useSafeAreaInsets();
  const t = theme.colors;

  if (!artifact) return null;

  return (
    <Modal
      visible={visible}
      animationType="slide"
      statusBarTranslucent
      onRequestClose={onClose}
    >
      <GestureHandlerRootView
        style={[
          styles.modalRoot,
          {
            backgroundColor: t.background,
            paddingTop: Math.max(insets.top, 12),
            paddingBottom: Math.max(insets.bottom, 12),
          },
        ]}
      >
        <View style={[styles.modalHeader, { borderBottomColor: t.border }]}>
          <Text
            numberOfLines={1}
            style={[styles.modalTitle, { color: t.foreground }]}
          >
            {artifact.title}
          </Text>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Close artifact viewer"
            onPress={onClose}
            hitSlop={8}
            style={styles.modalCloseBtn}
          >
            <X size={18} color={t.mutedForeground} strokeWidth={2} />
          </Pressable>
        </View>
        <ArtifactViewer artifact={artifact} isFullscreen />
      </GestureHandlerRootView>
    </Modal>
  );
}

const styles = StyleSheet.create({
  root: {
    flex: 1,
    minHeight: 0,
  },
  toolbar: {
    minHeight: 38,
    paddingHorizontal: 14,
    paddingVertical: 5,
    borderBottomWidth: StyleSheet.hairlineWidth,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
  },
  kindLabelText: {
    fontSize: 11,
    fontWeight: "700",
    letterSpacing: 0.4,
    textTransform: "uppercase",
  },
  toolbarRight: {
    flexDirection: "row",
    alignItems: "center",
    gap: 4,
  },
  modeSegment: {
    flexDirection: "row",
    alignItems: "center",
    borderRadius: 8,
    borderWidth: StyleSheet.hairlineWidth,
    padding: 2,
    gap: 2,
    marginRight: 4,
  },
  segmentBtn: {
    paddingHorizontal: 9,
    paddingVertical: 4,
    borderRadius: 6,
  },
  segmentLabel: {
    fontSize: 11,
    fontWeight: "600",
  },
  toolBtn: {
    width: 30,
    height: 30,
    alignItems: "center",
    justifyContent: "center",
  },
  webCanvas: {
    flex: 1,
    minHeight: 340,
  },
  webCanvasFullscreen: {
    minHeight: 0,
  },
  webView: {
    flex: 1,
    backgroundColor: "transparent",
  },
  docScroll: {
    flex: 1,
  },
  docContent: {
    paddingHorizontal: 16,
    paddingTop: 14,
    paddingBottom: 40,
  },
  metaBlock: {
    marginBottom: 14,
    gap: 8,
  },
  metaRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 12,
  },
  metaText: {
    flex: 1,
    fontSize: 12,
    fontWeight: "500",
  },
  metaTextRight: {
    fontSize: 12,
  },
  tagRow: {
    flexDirection: "row",
    flexWrap: "wrap",
    gap: 6,
  },
  tagPill: {
    paddingHorizontal: 8,
    paddingVertical: 3,
    borderRadius: 8,
    borderWidth: StyleSheet.hairlineWidth,
  },
  tagText: {
    fontSize: 11,
    fontWeight: "600",
  },
  sourcesSection: {
    marginTop: 24,
    paddingTop: 14,
    borderTopWidth: StyleSheet.hairlineWidth,
    gap: 6,
  },
  sourcesTitle: {
    fontSize: 12,
    fontWeight: "700",
    textTransform: "uppercase",
    letterSpacing: 0.6,
    marginBottom: 2,
  },
  sourceItem: {
    fontSize: 13,
    lineHeight: 19,
  },
  codeScroll: {
    flex: 1,
  },
  codeScrollContent: {
    paddingVertical: 12,
    paddingHorizontal: 12,
    paddingBottom: 40,
  },
  codeTable: {
    minWidth: "100%",
  },
  codeLineRow: {
    flexDirection: "row",
    alignItems: "flex-start",
    gap: 12,
    minHeight: 20,
  },
  codeLineNum: {
    width: 34,
    textAlign: "right",
    fontFamily: "Courier",
    fontSize: 12,
    lineHeight: 20,
    userSelect: "none" as never,
  },
  codeLineText: {
    fontFamily: "Courier",
    fontSize: 13,
    lineHeight: 20,
  },
  codeTruncated: {
    marginTop: 10,
    fontSize: 12,
    fontStyle: "italic",
  },
  modalRoot: {
    flex: 1,
  },
  modalHeader: {
    minHeight: 44,
    paddingHorizontal: 14,
    borderBottomWidth: StyleSheet.hairlineWidth,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 10,
  },
  modalTitle: {
    flex: 1,
    fontSize: 15,
    fontWeight: "600",
  },
  modalCloseBtn: {
    width: 32,
    height: 32,
    alignItems: "center",
    justifyContent: "center",
  },
});
