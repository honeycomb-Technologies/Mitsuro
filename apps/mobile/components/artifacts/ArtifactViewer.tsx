import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Image,
  Linking,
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
  ChevronLeft,
  ChevronRight,
  Copy,
  Download,
  ExternalLink,
  FileArchive,
  FileCode2,
  FileJson,
  FileText,
  Film,
  GitFork,
  Globe2,
  Image as ImageIcon,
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
  buildArtifactViewerUrl,
  formatArtifactByteSize,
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
    case "pdf":
      return colors.error;
    case "video":
    case "image":
    case "svg":
    case "diagram":
      return colors.pulse;
    case "binary":
      return colors.mutedForeground;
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
    case "video":
      return <Film {...props} />;
    case "image":
      return <ImageIcon {...props} />;
    case "binary":
      return <FileArchive {...props} />;
    case "svg":
      return <Sparkles {...props} />;
    case "diagram":
      return <GitFork {...props} />;
    case "json":
      return <FileJson {...props} />;
    case "code":
      return <FileCode2 {...props} />;
    case "pdf":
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

function isAllowedRemotePreviewUrl(
  requestUrl: string,
  allowedPrefix?: string,
  previewUrl?: string,
): boolean {
  if (!requestUrl) return false;
  if (
    requestUrl === "about:blank" ||
    requestUrl === "about:blank#" ||
    requestUrl.startsWith("data:") ||
    requestUrl.startsWith("blob:")
  ) {
    return true;
  }
  if (allowedPrefix && requestUrl.startsWith(allowedPrefix)) {
    return true;
  }
  if (previewUrl) {
    const baseWithoutQuery = previewUrl.split(/[?#]/, 1)[0] ?? previewUrl;
    if (
      requestUrl === previewUrl ||
      requestUrl.startsWith(`${baseWithoutQuery}#`) ||
      requestUrl.startsWith(`${baseWithoutQuery}?`)
    ) {
      return true;
    }
  }
  return false;
}

const MAX_CSV_PREVIEW_ROWS = 400;

function parseCsvTable(raw: string): { headers: string[]; rows: string[][]; truncated: boolean } | null {
  const text = raw.replace(/^\uFEFF/, "").trim();
  if (!text) return null;
  const parsed: string[][] = [];
  let row: string[] = [];
  let cell = "";
  let inQuotes = false;
  let truncated = false;

  for (let i = 0; i < text.length; i += 1) {
    const ch = text[i]!;
    if (inQuotes) {
      if (ch === '"') {
        if (text[i + 1] === '"') {
          cell += '"';
          i += 1;
        } else {
          inQuotes = false;
        }
      } else {
        cell += ch;
      }
      continue;
    }
    if (ch === '"') {
      inQuotes = true;
    } else if (ch === ",") {
      row.push(cell.trim());
      cell = "";
    } else if (ch === "\n" || ch === "\r") {
      if (ch === "\r" && text[i + 1] === "\n") i += 1;
      row.push(cell.trim());
      if (row.some((value) => value.length > 0)) {
        parsed.push(row);
      }
      row = [];
      cell = "";
      if (parsed.length > MAX_CSV_PREVIEW_ROWS) {
        truncated = true;
        break;
      }
    } else {
      cell += ch;
    }
  }

  if (!truncated && (cell.length > 0 || row.length > 0)) {
    row.push(cell.trim());
    if (row.some((value) => value.length > 0)) {
      parsed.push(row);
    }
  }

  if (parsed.length === 0) return null;
  const colCount = parsed.reduce((max, r) => Math.max(max, r.length), 0);
  const normalize = (r: string[]) =>
    Array.from({ length: colCount }, (_, idx) => r[idx] ?? "");
  return {
    headers: normalize(parsed[0]!),
    rows: parsed.slice(1).map(normalize),
    truncated,
  };
}

function ArtifactViewerComponent({
  artifact,
  isFullscreen = false,
  onRequestFullscreen,
}: ArtifactViewerProps) {
  const { theme } = useThemeContext();
  const { client } = useConnection();
  const t = theme.colors;
  const webViewRef = useRef<WebView | null>(null);
  const hasSourceText = artifact.content.trim().length > 0;
  const canPreview = artifactSupportsPreview(artifact.kind);
  const [viewMode, setViewMode] = useState<"preview" | "source">(
    canPreview ? "preview" : "source",
  );
  const [canGoBack, setCanGoBack] = useState(false);
  const [canGoForward, setCanGoForward] = useState(false);
  const [currentWebUrl, setCurrentWebUrl] = useState<string | null>(
    artifact.previewUrl ?? null,
  );
  const [copied, setCopied] = useState(false);
  const [promoting, setPromoting] = useState(false);
  const [promoted, setPromoted] = useState(false);

  useEffect(() => {
    setViewMode(artifactSupportsPreview(artifact.kind) ? "preview" : "source");
    setCanGoBack(false);
    setCanGoForward(false);
    setCurrentWebUrl(artifact.previewUrl ?? null);
  }, [artifact.id, artifact.kind, artifact.previewUrl]);

  const accent = artifactKindAccent(artifact.kind, t);
  const kindLabel = artifactKindLabel(artifact.kind, artifact.language);
  const projectLabel = formatProjectLabel(artifact.projectDir);
  const timestamp = formatTimestamp(artifact.createdAt);
  const sizeLabel = formatArtifactByteSize(artifact.sizeBytes);

  const useRemoteWebView = Boolean(
    artifact.previewUrl &&
      (artifact.kind === "html" ||
        artifact.kind === "video" ||
        artifact.kind === "pdf"),
  );
  const remoteWebViewUri = useMemo(() => {
    if (!useRemoteWebView || !artifact.previewUrl) return null;
    return buildArtifactViewerUrl(artifact.previewUrl, artifact.kind);
  }, [artifact.kind, artifact.previewUrl, useRemoteWebView]);
  const csvTable = useMemo(() => {
    if (artifact.kind !== "document" || artifact.language?.toLowerCase() !== "csv") {
      return null;
    }
    return parseCsvTable(artifact.content);
  }, [artifact.content, artifact.kind, artifact.language]);

  const previewHtml = useMemo(() => {
    if (useRemoteWebView) return null;
    if (
      artifact.kind !== "html" &&
      artifact.kind !== "svg" &&
      artifact.kind !== "diagram"
    ) {
      return null;
    }
    if (!artifact.content.trim()) return null;
    return buildArtifactPreviewHtml(artifact, theme.scheme);
  }, [artifact, theme.scheme, useRemoteWebView]);

  const imageSource = useMemo(() => {
    if (artifact.kind !== "image") return null;
    if (artifact.previewUrl) return { uri: artifact.previewUrl };
    if (artifact.workspacePath && client) {
      return client.getFilePreviewSource(artifact.workspacePath);
    }
    return null;
  }, [artifact.kind, artifact.previewUrl, artifact.workspacePath, client]);

  const codeLines = useMemo(() => artifact.content.split("\n"), [artifact.content]);

  const handleCopy = useCallback(() => {
    const value = artifact.content || artifact.previewUrl || artifact.workspacePath || "";
    if (!value) return;
    void Clipboard.setStringAsync(value);
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    setCopied(true);
    setTimeout(() => setCopied(false), 1400);
  }, [artifact.content, artifact.previewUrl, artifact.workspacePath]);

  const handleOpenExternal = useCallback(() => {
    const target = currentWebUrl || artifact.previewUrl || artifact.downloadUrl;
    if (!target) return;
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    void Linking.openURL(target).catch(() => {});
  }, [artifact.downloadUrl, artifact.previewUrl, currentWebUrl]);

  const handleDownload = useCallback(() => {
    const target = artifact.downloadUrl || artifact.previewUrl;
    if (!target) return;
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    void Linking.openURL(target).catch(() => {});
  }, [artifact.downloadUrl, artifact.previewUrl]);

  const handleShare = useCallback(() => {
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    const shareTarget = artifact.content || artifact.previewUrl || artifact.title;
    void Share.share({
      title: artifact.title,
      message: shareTarget,
      ...(artifact.previewUrl ? { url: artifact.previewUrl } : {}),
    }).catch(() => {});
  }, [artifact.content, artifact.previewUrl, artifact.title]);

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
        <View style={styles.toolbarLeft}>
          {useRemoteWebView && (canGoBack || canGoForward) ? (
            <View style={styles.navCluster}>
              <Pressable
                accessibilityRole="button"
                accessibilityLabel="Back in artifact"
                disabled={!canGoBack}
                onPress={() => {
                  void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
                  webViewRef.current?.goBack();
                }}
                hitSlop={6}
                style={({ pressed }) => [
                  styles.toolBtn,
                  { opacity: !canGoBack ? 0.3 : pressed ? 0.65 : 1 },
                ]}
              >
                <ChevronLeft size={16} color={t.foreground} strokeWidth={2} />
              </Pressable>
              <Pressable
                accessibilityRole="button"
                accessibilityLabel="Forward in artifact"
                disabled={!canGoForward}
                onPress={() => {
                  void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
                  webViewRef.current?.goForward();
                }}
                hitSlop={6}
                style={({ pressed }) => [
                  styles.toolBtn,
                  { opacity: !canGoForward ? 0.3 : pressed ? 0.65 : 1 },
                ]}
              >
                <ChevronRight size={16} color={t.foreground} strokeWidth={2} />
              </Pressable>
            </View>
          ) : null}
          <Text style={[styles.kindLabelText, { color: accent }]}>
            {kindLabel}
          </Text>
        </View>

        <View style={styles.toolbarRight}>
          {canPreview && hasSourceText ? (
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

          {artifact.previewUrl || artifact.downloadUrl ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Open externally"
              onPress={handleOpenExternal}
              hitSlop={6}
              style={({ pressed }) => [
                styles.toolBtn,
                { opacity: pressed ? 0.65 : 1 },
              ]}
            >
              <ExternalLink size={15} color={t.mutedForeground} strokeWidth={1.8} />
            </Pressable>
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
      {viewMode === "preview" && useRemoteWebView && remoteWebViewUri ? (
        <View
          style={[
            styles.webCanvas,
            isFullscreen && styles.webCanvasFullscreen,
            { backgroundColor: t.background },
          ]}
        >
          <WebView
            ref={webViewRef}
            source={{ uri: remoteWebViewUri }}
            style={styles.webView}
            containerStyle={styles.webView}
            originWhitelist={["http://*", "https://*", "about:blank", "data:*", "blob:*"]}
            javaScriptEnabled
            domStorageEnabled={false}
            allowsInlineMediaPlayback
            allowsFullscreenVideo
            mediaPlaybackRequiresUserAction={false}
            scalesPageToFit
            setBuiltInZoomControls
            setDisplayZoomControls={false}
            setSupportMultipleWindows={false}
            onNavigationStateChange={(navState) => {
              setCanGoBack(navState.canGoBack);
              setCanGoForward(navState.canGoForward);
              if (navState.url && navState.url !== "about:blank") {
                setCurrentWebUrl(navState.url);
              }
            }}
            onShouldStartLoadWithRequest={(request) => {
              if (
                isAllowedRemotePreviewUrl(
                  request.url,
                  artifact.allowedUrlPrefix,
                  artifact.previewUrl,
                )
              ) {
                return true;
              }
              if (/^https?:\/\//i.test(request.url)) {
                void Linking.openURL(request.url).catch(() => {});
              }
              return false;
            }}
          />
        </View>
      ) : viewMode === "preview" && artifact.kind === "image" && imageSource ? (
        <View
          style={[
            styles.imageCanvas,
            isFullscreen && styles.webCanvasFullscreen,
            { backgroundColor: t.background },
          ]}
        >
          <Image
            source={imageSource}
            style={styles.artifactImage}
            resizeMode="contain"
          />
        </View>
      ) : viewMode === "preview" &&
        (artifact.kind === "pdf" || artifact.kind === "binary") ? (
        <View style={[styles.binaryCanvas, { backgroundColor: t.background }]}>
          <View
            style={[
              styles.binaryCard,
              {
                backgroundColor: t.surface,
                borderColor: t.border,
              },
            ]}
          >
            <ArtifactKindIcon kind={artifact.kind} size={32} color={accent} />
            <Text style={[styles.binaryTitle, { color: t.foreground }]}>
              {artifact.title}
            </Text>
            <Text style={[styles.binaryMeta, { color: t.mutedForeground }]}>
              {[kindLabel, sizeLabel, artifact.summary]
                .filter(Boolean)
                .join(" · ")}
            </Text>
            <View style={styles.binaryActions}>
              {artifact.previewUrl ? (
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel={
                    artifact.kind === "pdf" ? "Open PDF" : "Open file"
                  }
                  onPress={handleOpenExternal}
                  style={({ pressed }) => [
                    styles.binaryPrimaryBtn,
                    {
                      backgroundColor: accent,
                      opacity: pressed ? 0.84 : 1,
                    },
                  ]}
                >
                  <ExternalLink size={15} color="#ffffff" strokeWidth={2} />
                  <Text style={styles.binaryPrimaryLabel}>
                    {artifact.kind === "pdf" ? "Open PDF" : "Open File"}
                  </Text>
                </Pressable>
              ) : null}
              {artifact.downloadUrl ? (
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel="Download file"
                  onPress={handleDownload}
                  style={({ pressed }) => [
                    styles.binarySecondaryBtn,
                    {
                      backgroundColor: t.surfaceElevated,
                      borderColor: t.border,
                      opacity: pressed ? 0.8 : 1,
                    },
                  ]}
                >
                  <Download size={15} color={t.foreground} strokeWidth={2} />
                  <Text style={[styles.binarySecondaryLabel, { color: t.foreground }]}>
                    Download
                  </Text>
                </Pressable>
              ) : null}
            </View>
          </View>
        </View>
      ) : viewMode === "preview" && previewHtml ? (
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
      ) : viewMode === "preview" && csvTable ? (
        <ScrollView
          style={[styles.docScroll, { backgroundColor: t.background }]}
          contentContainerStyle={styles.csvContainer}
          showsVerticalScrollIndicator
        >
          <Text style={[styles.csvSummary, { color: t.mutedForeground }]}>
            {`${csvTable.rows.length}${csvTable.truncated ? "+" : ""} rows · ${csvTable.headers.length} columns`}
          </Text>
          <ScrollView horizontal nestedScrollEnabled showsHorizontalScrollIndicator>
            <View style={[styles.csvTable, { borderColor: t.border }]}>
              <View
                style={[
                  styles.csvRow,
                  styles.csvHeaderRow,
                  {
                    backgroundColor: t.surfaceElevated,
                    borderBottomColor: t.border,
                  },
                ]}
              >
                {csvTable.headers.map((header, colIdx) => (
                  <Text
                    key={`h-${colIdx}`}
                    selectable
                    style={[
                      styles.csvCell,
                      styles.csvHeaderCell,
                      { color: t.foreground, borderRightColor: t.border },
                    ]}
                  >
                    {header || `Col ${colIdx + 1}`}
                  </Text>
                ))}
              </View>
              {csvTable.rows.map((cells, rowIdx) => (
                <View
                  key={`r-${rowIdx}`}
                  style={[
                    styles.csvRow,
                    {
                      backgroundColor:
                        rowIdx % 2 === 1 ? `${t.surface}cc` : "transparent",
                      borderBottomColor: `${t.border}88`,
                    },
                  ]}
                >
                  {cells.map((cell, colIdx) => (
                    <Text
                      key={`c-${rowIdx}-${colIdx}`}
                      selectable
                      style={[
                        styles.csvCell,
                        { color: t.foreground, borderRightColor: `${t.border}66` },
                      ]}
                    >
                      {cell}
                    </Text>
                  ))}
                </View>
              ))}
            </View>
          </ScrollView>
          {csvTable.truncated ? (
            <Text style={[styles.codeTruncated, { color: t.mutedForeground }]}>
              Showing first {MAX_CSV_PREVIEW_ROWS} rows (switch to Source or Copy for full CSV)
            </Text>
          ) : null}
        </ScrollView>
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
  toolbarLeft: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
  },
  navCluster: {
    flexDirection: "row",
    alignItems: "center",
    gap: 2,
  },
  imageCanvas: {
    flex: 1,
    minHeight: 340,
    padding: 12,
    alignItems: "center",
    justifyContent: "center",
  },
  artifactImage: {
    width: "100%",
    height: "100%",
  },
  binaryCanvas: {
    flex: 1,
    minHeight: 280,
    padding: 20,
    alignItems: "center",
    justifyContent: "center",
  },
  binaryCard: {
    width: "100%",
    maxWidth: 420,
    borderRadius: 16,
    borderWidth: StyleSheet.hairlineWidth,
    padding: 24,
    alignItems: "center",
    gap: 10,
  },
  binaryTitle: {
    fontSize: 16,
    fontWeight: "600",
    textAlign: "center",
  },
  binaryMeta: {
    fontSize: 13,
    textAlign: "center",
  },
  binaryActions: {
    flexDirection: "row",
    flexWrap: "wrap",
    justifyContent: "center",
    gap: 10,
    marginTop: 8,
  },
  binaryPrimaryBtn: {
    flexDirection: "row",
    alignItems: "center",
    gap: 7,
    paddingHorizontal: 16,
    paddingVertical: 10,
    borderRadius: 11,
  },
  binaryPrimaryLabel: {
    color: "#ffffff",
    fontSize: 14,
    fontWeight: "600",
  },
  binarySecondaryBtn: {
    flexDirection: "row",
    alignItems: "center",
    gap: 7,
    paddingHorizontal: 14,
    paddingVertical: 10,
    borderRadius: 11,
    borderWidth: StyleSheet.hairlineWidth,
  },
  binarySecondaryLabel: {
    fontSize: 14,
    fontWeight: "600",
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
  csvContainer: {
    padding: 14,
    paddingBottom: 40,
    gap: 10,
  },
  csvSummary: {
    fontSize: 12,
    fontWeight: "600",
  },
  csvTable: {
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 10,
    overflow: "hidden",
  },
  csvRow: {
    flexDirection: "row",
    borderBottomWidth: StyleSheet.hairlineWidth,
  },
  csvHeaderRow: {
    borderBottomWidth: 1,
  },
  csvCell: {
    minWidth: 112,
    maxWidth: 260,
    paddingHorizontal: 10,
    paddingVertical: 8,
    fontSize: 12,
    lineHeight: 17,
    borderRightWidth: StyleSheet.hairlineWidth,
  },
  csvHeaderCell: {
    fontWeight: "700",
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
