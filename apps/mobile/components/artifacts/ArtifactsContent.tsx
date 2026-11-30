import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Alert,
  FlatList,
  Linking,
  Platform,
  Pressable,
  RefreshControl,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import {
  ArrowLeft,
  RefreshCw,
  Search,
  X,
} from "lucide-react-native";
import type { ChatMessage, ReportSummary } from "@mitsuro/api";
import { useThemeContext } from "../../hooks/useTheme";
import { useConnection } from "../../hooks/useConnection";
import { useSessionStore, useWorkspaceStore } from "../../hooks/useStores";
import * as Haptics from "../../platform/haptics";
import { DetailPaneSkeleton, ListRowsSkeleton } from "../ui/Skeleton";
import { reportSummariesFromResponse } from "../reports/reportResponse";
import {
  type ArtifactFilter,
  type ArtifactItem,
  artifactKindLabel,
  extractSessionArtifacts,
  matchesArtifactFilter,
  reportSummaryToArtifact,
  reportToArtifact,
} from "./artifactModel";
import {
  ArtifactFullscreenModal,
  ArtifactKindIcon,
  ArtifactViewer,
  artifactKindAccent,
} from "./ArtifactViewer";

const FILTER_OPTIONS: Array<{ id: ArtifactFilter; label: string }> = [
  { id: "all", label: "All" },
  { id: "document", label: "Docs" },
  { id: "html", label: "HTML" },
  { id: "code", label: "Code" },
  { id: "visual", label: "Visuals" },
];

function formatRelativeTime(dateStr: string): string {
  const diff = Date.now() - new Date(dateStr).getTime();
  if (!Number.isFinite(diff)) return "";
  const mins = Math.floor(diff / 60_000);
  if (mins < 1) return "now";
  if (mins < 60) return `${mins}m`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours}h`;
  const days = Math.floor(hours / 24);
  if (days < 30) return `${days}d`;
  return new Date(dateStr).toLocaleDateString();
}

export function ArtifactsContent({
  visible,
  hideTitle = false,
}: {
  visible: boolean;
  hideTitle?: boolean;
}) {
  // Keep hidden Toolbox free of active-transcript subscriptions.
  if (!visible) return null;
  return <ArtifactsContentActive hideTitle={hideTitle} />;
}

function ArtifactsContentActive({ hideTitle }: { hideTitle: boolean }) {
  const { theme } = useThemeContext();
  const { client } = useConnection();
  const t = theme.colors;
  const sessionMessages = useSessionStore(
    (state) => state.messages,
    "code",
  ) as ChatMessage[];
  const workingDir = useWorkspaceStore((state) => state.directory, "code") ?? null;

  const [savedSummaries, setSavedSummaries] = useState<ReportSummary[]>([]);
  const [loading, setLoading] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<ArtifactFilter>("all");
  const [selectedArtifact, setSelectedArtifact] = useState<ArtifactItem | null>(null);
  const [fullscreenOpen, setFullscreenOpen] = useState(false);
  const [detailLoading, setDetailLoading] = useState(false);

  const loadSavedArtifacts = useCallback(
    async (isRefresh = false) => {
      if (!client) return;
      if (isRefresh) {
        setRefreshing(true);
      } else {
        setLoading(true);
      }
      try {
        const response = await client.getReports();
        setSavedSummaries(reportSummariesFromResponse(response));
      } catch {
        // Keep last loaded artifacts.
      } finally {
        setLoading(false);
        setRefreshing(false);
      }
    },
    [client],
  );

  useEffect(() => {
    void loadSavedArtifacts(false);
  }, [loadSavedArtifacts]);

  const sessionArtifacts = useMemo(
    () => extractSessionArtifacts(sessionMessages, workingDir),
    [sessionMessages, workingDir],
  );

  const allArtifacts = useMemo<ArtifactItem[]>(() => {
    const saved = savedSummaries.map(reportSummaryToArtifact);
    return [...sessionArtifacts, ...saved];
  }, [savedSummaries, sessionArtifacts]);

  const filteredArtifacts = useMemo(() => {
    const trimmed = query.trim().toLowerCase();
    return allArtifacts.filter((item) => {
      if (!matchesArtifactFilter(item.kind, filter)) return false;
      if (!trimmed) return true;
      return (
        item.title.toLowerCase().includes(trimmed) ||
        item.summary.toLowerCase().includes(trimmed) ||
        item.tags.some((tag) => tag.toLowerCase().includes(trimmed))
      );
    });
  }, [allArtifacts, filter, query]);

  const handleOpenArtifact = useCallback(
    async (item: ArtifactItem) => {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
      if (item.workspacePath && client) {
        if (
          item.kind === "html" ||
          item.kind === "pdf" ||
          item.kind === "binary" ||
          item.kind === "image"
        ) {
          setDetailLoading(true);
          try {
            const grant = await client.createFilePreviewGrant(
              item.workspacePath,
              workingDir,
            );
            let sourceContent = item.content;
            if (item.kind === "html" && !sourceContent) {
              try {
                const textFile = await client.getFile(item.workspacePath);
                sourceContent = textFile.content;
              } catch {
                // Keep remote preview working even if raw HTML is huge/non-UTF-8.
              }
            }
            const enriched: ArtifactItem = {
              ...item,
              content: sourceContent,
              previewUrl: grant.url,
              downloadUrl: grant.downloadUrl,
              allowedUrlPrefix: grant.allowedUrlPrefix,
              sizeBytes: grant.size,
              lineCount: sourceContent ? sourceContent.split("\n").length : 0,
            };
            if (item.kind === "pdf" && Platform.OS === "android") {
              void Linking.openURL(grant.url).catch(() => {});
            } else if (item.kind === "binary") {
              void Linking.openURL(grant.downloadUrl).catch(() => {});
            }
            setSelectedArtifact(enriched);
            return;
          } catch (cause) {
            Alert.alert(
              "Could not open artifact",
              cause instanceof Error
                ? cause.message
                : "Unable to load workspace artifact.",
            );
            return;
          } finally {
            setDetailLoading(false);
          }
        }
        if (!item.content) {
          setDetailLoading(true);
          try {
            const file = await client.getFile(item.workspacePath);
            setSelectedArtifact({
              ...item,
              content: file.content,
              lineCount: file.content.split("\n").length,
            });
            return;
          } catch (cause) {
            Alert.alert(
              "Could not open artifact",
              cause instanceof Error
                ? cause.message
                : "Unable to load workspace file.",
            );
            return;
          } finally {
            setDetailLoading(false);
          }
        }
      }
      if (item.source === "session" || item.content) {
        setSelectedArtifact(item);
        return;
      }
      if (!client || !item.reportId) return;
      setDetailLoading(true);
      try {
        const fullReport = await client.getReport(item.reportId);
        setSelectedArtifact(reportToArtifact(fullReport));
      } catch {
        // Leave list interactive.
      } finally {
        setDetailLoading(false);
      }
    },
    [client, workingDir],
  );

  const handleBack = useCallback(() => {
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    setSelectedArtifact(null);
  }, []);

  const renderArtifactCard = useCallback(
    ({ item }: { item: ArtifactItem }) => {
      const accent = artifactKindAccent(item.kind, t);
      const kindLabel = artifactKindLabel(item.kind, item.language);
      const subtitle = [kindLabel, item.summary].filter(Boolean).join(" · ");
      return (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={`Open artifact ${item.title}`}
          onPress={() => void handleOpenArtifact(item)}
          style={({ pressed }) => [
            styles.card,
            {
              backgroundColor: t.surface,
              borderColor: pressed ? `${accent}66` : t.border,
              opacity: pressed ? 0.88 : 1,
            },
          ]}
        >
          <ArtifactKindIcon kind={item.kind} size={16} color={accent} />
          <View style={styles.cardHeading}>
            <View style={styles.cardTopRow}>
              <Text
                numberOfLines={1}
                style={[styles.cardTitle, { color: t.foreground }]}
              >
                {item.title}
              </Text>
              <Text style={[styles.cardDate, { color: t.mutedForeground }]}>
                {formatRelativeTime(item.createdAt)}
              </Text>
            </View>
            {subtitle ? (
              <Text
                numberOfLines={1}
                style={[styles.cardSummary, { color: t.mutedForeground }]}
              >
                {subtitle}
              </Text>
            ) : null}
          </View>
        </Pressable>
      );
    },
    [handleOpenArtifact, t],
  );

  if (selectedArtifact) {
    return (
      <View style={styles.container}>
        <View style={[styles.detailHeader, { borderBottomColor: t.border }]}>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Back to artifacts"
            onPress={handleBack}
            style={styles.backBtn}
          >
            <ArrowLeft size={20} color={t.foreground} strokeWidth={1.9} />
          </Pressable>
          <Text
            numberOfLines={1}
            style={[styles.detailTitle, { color: t.foreground }]}
          >
            {selectedArtifact.title}
          </Text>
          <View style={styles.backBtn} />
        </View>
        <ArtifactViewer
          artifact={selectedArtifact}
          onRequestFullscreen={() => setFullscreenOpen(true)}
        />
        <ArtifactFullscreenModal
          artifact={selectedArtifact}
          visible={fullscreenOpen}
          onClose={() => setFullscreenOpen(false)}
        />
      </View>
    );
  }

  const showFilters = allArtifacts.length > 3 || query.length > 0 || filter !== "all";

  return (
    <View style={styles.container}>
      <View style={[styles.headerBar, { borderBottomColor: t.border }]}>
        <View style={styles.headerTitleRow}>
          {!hideTitle ? (
            <Text style={[styles.headerTitle, { color: t.foreground }]}>
              Artifacts
            </Text>
          ) : (
            <Text style={[styles.countText, { color: t.mutedForeground }]}>
              {allArtifacts.length > 0
                ? `${allArtifacts.length} saved`
                : "Session & saved"}
            </Text>
          )}
          {!hideTitle && allArtifacts.length > 0 ? (
            <Text style={[styles.countText, { color: t.mutedForeground }]}>
              {allArtifacts.length}
            </Text>
          ) : null}
        </View>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel="Refresh artifacts"
          onPress={() => void loadSavedArtifacts(true)}
          hitSlop={8}
          style={styles.refreshBtn}
        >
          <RefreshCw size={15} color={t.mutedForeground} strokeWidth={1.8} />
        </Pressable>
      </View>

      {showFilters ? (
        <View style={styles.controlsWrap}>
          <View
            style={[
              styles.searchBox,
              {
                backgroundColor: t.surface,
                borderColor: t.border,
              },
            ]}
          >
            <Search size={14} color={t.mutedForeground} strokeWidth={1.8} />
            <TextInput
              value={query}
              onChangeText={setQuery}
              placeholder="Search…"
              placeholderTextColor={`${t.mutedForeground}80`}
              autoCapitalize="none"
              autoCorrect={false}
              style={[styles.searchInput, { color: t.foreground }]}
            />
            {query.length > 0 ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel="Clear artifact search"
                hitSlop={8}
                onPress={() => setQuery("")}
              >
                <X size={14} color={t.mutedForeground} strokeWidth={2} />
              </Pressable>
            ) : null}
          </View>

          <ScrollView
            horizontal
            showsHorizontalScrollIndicator={false}
            contentContainerStyle={styles.filterRow}
          >
            {FILTER_OPTIONS.map((option) => {
              const active = filter === option.id;
              return (
                <Pressable
                  key={option.id}
                  accessibilityRole="button"
                  accessibilityState={{ selected: active }}
                  onPress={() => {
                    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
                    setFilter(option.id);
                  }}
                  style={[
                    styles.filterChip,
                    {
                      backgroundColor: active ? `${t.pulse}24` : "transparent",
                      borderColor: active ? `${t.pulse}66` : t.border,
                    },
                  ]}
                >
                  <Text
                    style={[
                      styles.filterChipText,
                      { color: active ? t.foreground : t.mutedForeground },
                    ]}
                  >
                    {option.label}
                  </Text>
                </Pressable>
              );
            })}
          </ScrollView>
        </View>
      ) : null}

      {loading && allArtifacts.length === 0 ? (
        <View style={styles.centered}>
          <ListRowsSkeleton rows={5} />
        </View>
      ) : filteredArtifacts.length === 0 ? (
        <View style={styles.emptyWrap}>
          <Text style={[styles.emptyTitle, { color: t.foreground }]}>
            {query.trim() || filter !== "all"
              ? "No matches"
              : "No artifacts"}
          </Text>
          <Text style={[styles.emptySub, { color: t.mutedForeground }]}>
            {query.trim() || filter !== "all"
              ? "Try another filter."
              : "HTML, visuals, code, and docs appear here."}
          </Text>
        </View>
      ) : (
        <FlatList
          data={filteredArtifacts}
          keyExtractor={(item) => item.id}
          renderItem={renderArtifactCard}
          contentContainerStyle={styles.listContent}
          showsVerticalScrollIndicator={false}
          refreshControl={
            <RefreshControl
              refreshing={refreshing}
              onRefresh={() => void loadSavedArtifacts(true)}
              tintColor={t.pulse}
            />
          }
        />
      )}

      {detailLoading ? (
        <View style={styles.detailOverlay}>
          <DetailPaneSkeleton />
        </View>
      ) : null}
    </View>
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
    minHeight: 0,
  },
  headerBar: {
    minHeight: 44,
    paddingHorizontal: 14,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    borderBottomWidth: StyleSheet.hairlineWidth,
  },
  headerTitleRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 7,
  },
  headerTitle: {
    fontSize: 15,
    fontWeight: "600",
    letterSpacing: -0.1,
  },
  countText: {
    fontSize: 12,
    fontWeight: "600",
  },
  refreshBtn: {
    width: 32,
    height: 32,
    alignItems: "center",
    justifyContent: "center",
  },
  controlsWrap: {
    paddingHorizontal: 14,
    paddingTop: 10,
    paddingBottom: 6,
    gap: 8,
  },
  searchBox: {
    height: 34,
    borderRadius: 10,
    borderWidth: StyleSheet.hairlineWidth,
    paddingHorizontal: 10,
    flexDirection: "row",
    alignItems: "center",
    gap: 7,
  },
  searchInput: {
    flex: 1,
    fontSize: 13,
    paddingVertical: 0,
  },
  filterRow: {
    flexDirection: "row",
    gap: 6,
    paddingRight: 6,
  },
  filterChip: {
    paddingHorizontal: 10,
    paddingVertical: 4,
    borderRadius: 999,
    borderWidth: StyleSheet.hairlineWidth,
  },
  filterChipText: {
    fontSize: 12,
    fontWeight: "600",
  },
  listContent: {
    paddingHorizontal: 14,
    paddingTop: 10,
    paddingBottom: 24,
  },
  card: {
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 12,
    paddingHorizontal: 12,
    paddingVertical: 10,
    marginBottom: 8,
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
  },
  cardTopRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
  },
  cardHeading: {
    flex: 1,
    minWidth: 0,
    gap: 2,
  },
  cardTitle: {
    flex: 1,
    fontSize: 14,
    fontWeight: "600",
    lineHeight: 19,
  },
  cardDate: {
    fontSize: 11,
    fontWeight: "500",
  },
  cardSummary: {
    fontSize: 12,
    lineHeight: 16,
  },
  centered: {
    flex: 1,
    justifyContent: "center",
    paddingHorizontal: 14,
  },
  emptyWrap: {
    flex: 1,
    alignItems: "center",
    justifyContent: "center",
    paddingHorizontal: 28,
    gap: 4,
  },
  emptyTitle: {
    fontSize: 14,
    fontWeight: "600",
  },
  emptySub: {
    fontSize: 12,
    lineHeight: 18,
    textAlign: "center",
  },
  detailHeader: {
    minHeight: 44,
    paddingHorizontal: 10,
    flexDirection: "row",
    alignItems: "center",
    borderBottomWidth: StyleSheet.hairlineWidth,
    gap: 6,
  },
  backBtn: {
    width: 34,
    height: 34,
    alignItems: "center",
    justifyContent: "center",
  },
  detailTitle: {
    flex: 1,
    fontSize: 14,
    fontWeight: "600",
    textAlign: "center",
  },
  detailOverlay: {
    ...StyleSheet.absoluteFillObject,
    backgroundColor: "rgba(0,0,0,0.34)",
    justifyContent: "center",
    alignItems: "center",
  },
});
