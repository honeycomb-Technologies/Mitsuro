import { useState, useEffect, useCallback } from 'react';
import {
  View,
  Text,
  Pressable,
  FlatList,
  StyleSheet,
  useWindowDimensions,
} from 'react-native';
import Animated, {
  useSharedValue,
  useAnimatedStyle,
  withSpring,
  withTiming,
  interpolate,
  Easing,
} from 'react-native-reanimated';
import { ArrowLeft, X } from 'lucide-react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import * as Haptics from '../platform/haptics';
import { useThemeContext } from '../hooks/useTheme';
import { DetailPaneSkeleton, ListRowsSkeleton } from './ui/Skeleton';
import { useConnection } from '../hooks/useConnection';
import { reportSummariesFromResponse } from './reports/reportResponse';
import {
  type ArtifactItem,
  artifactKindLabel,
  reportSummaryToArtifact,
  reportToArtifact,
} from './artifacts/artifactModel';
import {
  ArtifactKindIcon,
  ArtifactViewer,
  artifactKindAccent,
} from './artifacts/ArtifactViewer';
import { ArtifactsContent } from './artifacts/ArtifactsContent';
import type { ReportSummary } from '@mitsuro/api';

const SPRING = { damping: 22, stiffness: 320, mass: 0.75 };

interface ReportsViewerProps {
  visible: boolean;
  onClose: () => void;
}

interface ReportsContentProps {
  visible: boolean;
}

function formatRelativeTime(dateStr: string): string {
  const diff = Date.now() - new Date(dateStr).getTime();
  const mins = Math.floor(diff / 60000);
  if (mins < 1) return 'now';
  if (mins < 60) return `${mins}m ago`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours}h ago`;
  const days = Math.floor(hours / 24);
  if (days < 30) return `${days}d ago`;
  return new Date(dateStr).toLocaleDateString();
}

export function ReportsViewer({ visible, onClose }: ReportsViewerProps) {
  const { theme } = useThemeContext();
  const { client } = useConnection();
  const t = theme.colors;
  const { height: windowHeight } = useWindowDimensions();
  const insets = useSafeAreaInsets();
  const panelHeight = windowHeight * 0.88;

  const progress = useSharedValue(0);
  const [mounted, setMounted] = useState(false);

  const [reports, setReports] = useState<ReportSummary[]>([]);
  const [loading, setLoading] = useState(false);
  const [selectedArtifact, setSelectedArtifact] = useState<ArtifactItem | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);

  useEffect(() => {
    if (visible) {
      setMounted(true);
      progress.value = withSpring(1, SPRING);
    } else {
      progress.value = withTiming(0, { duration: 180, easing: Easing.out(Easing.cubic) });
      const timer = setTimeout(() => {
        setMounted(false);
        setSelectedArtifact(null);
      }, 200);
      return () => clearTimeout(timer);
    }
  }, [progress, visible]);

  useEffect(() => {
    if (visible && client) {
      setLoading(true);
      client
        .getReports()
        .then((res) => setReports(reportSummariesFromResponse(res)))
        .catch(() => {})
        .finally(() => setLoading(false));
    }
  }, [visible, client]);

  const handleSelectReport = useCallback(
    async (id: string) => {
      if (!client) return;
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
      setDetailLoading(true);
      try {
        const report = await client.getReport(id);
        setSelectedArtifact(reportToArtifact(report));
      } catch {
        // silent
      } finally {
        setDetailLoading(false);
      }
    },
    [client],
  );

  const handleBack = useCallback(() => {
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    setSelectedArtifact(null);
  }, []);

  const panelStyle = useAnimatedStyle(() => ({
    transform: [
      { translateY: interpolate(progress.value, [0, 1], [panelHeight, 0]) },
    ],
    opacity: progress.value,
  }), [panelHeight]);

  const backdropStyle = useAnimatedStyle(() => ({
    opacity: interpolate(progress.value, [0, 1], [0, 1]),
    pointerEvents: progress.value > 0.1 ? ('auto' as const) : ('none' as const),
  }));

  if (!mounted) return null;

  const renderArtifactCard = ({ item }: { item: ReportSummary }) => {
    const summaryArtifact = reportSummaryToArtifact(item);
    const accent = artifactKindAccent(summaryArtifact.kind, t);
    const kindLabel = artifactKindLabel(summaryArtifact.kind, summaryArtifact.language);

    return (
      <Pressable
        onPress={() => void handleSelectReport(item.id)}
        style={[styles.card, { borderColor: t.border, backgroundColor: t.surface }]}
      >
        <View style={styles.cardHeader}>
          <View
            style={[
              styles.kindIconWell,
              { backgroundColor: `${accent}1c`, borderColor: `${accent}40` },
            ]}
          >
            <ArtifactKindIcon kind={summaryArtifact.kind} size={14} color={accent} />
          </View>
          <View style={styles.cardHeaderText}>
            <Text style={[styles.cardTitle, { color: t.foreground }]} numberOfLines={2}>
              {item.title}
            </Text>
            <Text style={[styles.kindText, { color: accent }]}>{kindLabel}</Text>
          </View>
        </View>
        {item.summary ? (
          <Text
            style={[styles.cardSummary, { color: t.mutedForeground }]}
            numberOfLines={3}
          >
            {item.summary}
          </Text>
        ) : null}
        <View style={styles.cardFooter}>
          <View style={styles.tagsRow}>
            {item.tags.slice(0, 4).map((tag) => (
              <View
                key={tag}
                style={[styles.tagPill, { backgroundColor: `${accent}14`, borderColor: `${accent}30` }]}
              >
                <Text style={[styles.tagText, { color: accent }]}>{tag}</Text>
              </View>
            ))}
          </View>
          <Text style={[styles.cardDate, { color: t.mutedForeground }]}>
            {formatRelativeTime(item.created_at)}
          </Text>
        </View>
      </Pressable>
    );
  };

  return (
    <>
      <Animated.View style={[styles.backdrop, backdropStyle]}>
        <Pressable style={StyleSheet.absoluteFill} onPress={onClose} />
      </Animated.View>

      <Animated.View
        style={[
          styles.panel,
          {
            height: panelHeight,
            backgroundColor: t.background,
            borderColor: t.border,
          },
          panelStyle,
        ]}
      >
        <View style={[styles.header, { borderBottomColor: t.border }]}>
          {selectedArtifact ? (
            <Pressable onPress={handleBack} style={styles.headerBtn}>
              <ArrowLeft size={22} color={t.foreground} strokeWidth={1.8} />
            </Pressable>
          ) : (
            <View style={styles.headerBtn} />
          )}
          <Text style={[styles.headerTitle, { color: t.foreground }]} numberOfLines={1}>
            {selectedArtifact ? selectedArtifact.title : 'Artifacts'}
          </Text>
          <Pressable onPress={onClose} style={styles.headerBtn}>
            <X size={20} color={t.mutedForeground} strokeWidth={1.8} />
          </Pressable>
        </View>

        {selectedArtifact ? (
          <View
            style={[
              styles.detailContainer,
              { paddingBottom: Math.max(insets.bottom, 12) },
            ]}
          >
            <ArtifactViewer artifact={selectedArtifact} />
          </View>
        ) : loading ? (
          <View style={styles.centered}>
            <ListRowsSkeleton rows={6} />
          </View>
        ) : reports.length === 0 ? (
          <View style={styles.centered}>
            <Text style={[styles.emptyText, { color: t.mutedForeground }]}>
              No artifacts yet
            </Text>
          </View>
        ) : (
          <FlatList
            data={reports}
            keyExtractor={(item) => item.id}
            renderItem={renderArtifactCard}
            contentContainerStyle={[
              styles.listContent,
              { paddingBottom: Math.max(insets.bottom, 16) + 24 },
            ]}
            showsVerticalScrollIndicator={false}
          />
        )}

        {detailLoading && (
          <View style={styles.detailOverlay}>
            <DetailPaneSkeleton />
          </View>
        )}
      </Animated.View>
    </>
  );
}

export function ReportsContent({ visible }: ReportsContentProps) {
  return <ArtifactsContent visible={visible} />;
}

const styles = StyleSheet.create({
  backdrop: {
    ...StyleSheet.absoluteFillObject,
    backgroundColor: 'rgba(0,0,0,0.5)',
    zIndex: 200,
  },
  panel: {
    position: 'absolute',
    left: 0,
    right: 0,
    bottom: 0,
    zIndex: 201,
    borderTopLeftRadius: 20,
    borderTopRightRadius: 20,
    borderWidth: StyleSheet.hairlineWidth,
    borderBottomWidth: 0,
    overflow: 'hidden',
  },
  header: {
    flexDirection: 'row',
    alignItems: 'center',
    paddingHorizontal: 16,
    paddingVertical: 14,
    borderBottomWidth: StyleSheet.hairlineWidth,
    gap: 12,
  },
  headerBtn: {
    width: 32,
    alignItems: 'center',
  },
  headerTitle: {
    flex: 1,
    fontSize: 17,
    fontWeight: '700',
    textAlign: 'center',
  },
  listContent: {
    padding: 16,
    paddingBottom: 40,
  },
  card: {
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 14,
    padding: 14,
    marginBottom: 12,
    gap: 8,
  },
  cardHeader: {
    flexDirection: 'row',
    alignItems: 'flex-start',
    gap: 10,
  },
  kindIconWell: {
    width: 30,
    height: 30,
    borderRadius: 9,
    borderWidth: StyleSheet.hairlineWidth,
    alignItems: 'center',
    justifyContent: 'center',
  },
  cardHeaderText: {
    flex: 1,
    minWidth: 0,
    gap: 2,
  },
  cardTitle: {
    fontSize: 15,
    fontWeight: '600',
    lineHeight: 20,
  },
  kindText: {
    fontSize: 11,
    fontWeight: '700',
  },
  cardSummary: {
    fontSize: 13,
    lineHeight: 19,
  },
  cardFooter: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
  },
  tagsRow: {
    flexDirection: 'row',
    flexWrap: 'wrap',
    gap: 6,
    flex: 1,
  },
  tagPill: {
    paddingHorizontal: 8,
    paddingVertical: 3,
    borderRadius: 8,
    borderWidth: StyleSheet.hairlineWidth,
  },
  tagText: {
    fontSize: 11,
    fontWeight: '600',
  },
  cardDate: {
    fontSize: 12,
    marginLeft: 8,
  },
  centered: {
    flex: 1,
    justifyContent: 'center',
    alignItems: 'center',
  },
  emptyText: {
    fontSize: 16,
  },
  detailContainer: {
    flex: 1,
    minHeight: 0,
  },
  detailOverlay: {
    ...StyleSheet.absoluteFillObject,
    backgroundColor: 'rgba(0,0,0,0.3)',
    justifyContent: 'center',
    alignItems: 'center',
  },
});
