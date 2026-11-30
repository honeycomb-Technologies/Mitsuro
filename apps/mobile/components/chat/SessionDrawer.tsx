import { colors } from "@mitsuro/ui";
import {
  memo,
  type MutableRefObject,
  type ReactNode,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  ActivityIndicator,
  FlatList,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  useWindowDimensions,
  View,
} from "react-native";
import Animated, {
  Easing,
  interpolate,
  useAnimatedStyle,
  useSharedValue,
  withSpring,
  withTiming,
} from "react-native-reanimated";
import ReanimatedSwipeable, {
  type SwipeableMethods,
} from "react-native-gesture-handler/ReanimatedSwipeable";
import { Pressable as GesturePressable } from "react-native-gesture-handler";
import {
  Archive,
  ArchiveRestore,
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Folder,
  FolderOpen,
  FolderPlus,
  ListFilter,
  PanelLeftClose,
  Pin,
  PinOff,
  Plus,
  Search,
  Settings,
  SquarePlus,
  Trash2,
  Wifi,
  WifiOff,
  X,
} from "lucide-react-native";
import type {
  GitChangedFile,
  SessionResponse,
  SessionType,
  ThreadSearchHitDto,
} from "@mitsuro/api";

import { useThemeContext } from "../../hooks/useTheme";
import { useLiveSync } from "../../hooks/useStores";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { SessionListSkeleton } from "../ui/Skeleton";
import { useConnection } from "../../hooks/useConnection";
import * as Haptics from "../../platform/haptics";
import { AppBottomSheet } from "../sheets/AppBottomSheet";
import {
  applySessionListOverrides,
  archivedSessions as archivedSessionsForType,
  chronologicalSessions,
  type ChronologicalThreadDayGroup,
  chronologicalThreadDayGroups,
  codeDirectoryToAutoExpand,
  type CodeProjectThreadGroup,
  codeProjectThreadGroups,
  type CodeThreadView,
  formatThreadMetric,
  prioritySessions,
  type SessionListOverride,
  sessionModelLabel,
  sessionProjectDirectory,
  sessionStateLabel,
} from "../navigation/threadSections";

const DRAWER_CLOSE_UNMOUNT_MS = 280;
const PROJECT_ACTIVITY_TTL_MS = 45_000;
const PROJECT_ACTIVITY_SETTLE_DELAY_MS = 260;
const MAX_DIR_CACHE = 40;

const SIDEBAR_VIEW_OPTIONS: ReadonlyArray<{ id: CodeThreadView; label: string }> = [
  { id: "priority", label: "Priority" },
  { id: "recent", label: "Recent" },
  { id: "projects", label: "Projects" },
];

interface ProjectActivity {
  branch: string | null;
  files: number;
  additions: number;
  deletions: number;
}

interface CachedProjectActivity {
  activity: ProjectActivity | null;
  fetchedAt: number;
}

type ThemePalette = ReturnType<typeof useThemeContext>["theme"]["colors"];

// Module-level session drawer caches survive unmount-on-close so reopening
// never flashes empty or re-hammers git endpoints during the open spring.
const projectActivityStore = new Map<string, CachedProjectActivity>();
const sharedDirCache = new Map<string, DirCache>();
let persistedCodeView: CodeThreadView = "priority";
let persistedExpandedDirs = new Set<string>();
let persistedExpandedRecentDays = new Set<string>();

function readSnapshotProjectActivity(): Record<string, ProjectActivity | null> {
  const snapshot: Record<string, ProjectActivity | null> = {};
  for (const [dir, entry] of projectActivityStore.entries()) {
    snapshot[dir] = entry.activity;
  }
  return snapshot;
}

function setSharedDirCache(key: string, value: DirCache) {
  sharedDirCache.delete(key);
  sharedDirCache.set(key, value);
  while (sharedDirCache.size > MAX_DIR_CACHE) {
    const oldest = sharedDirCache.keys().next().value;
    if (!oldest) break;
    sharedDirCache.delete(oldest);
  }
}

function renderSwipeActionButton(
  label: string,
  color: string,
  icon: ReactNode,
  onPress: () => void,
) {
  return (
    <GesturePressable
      accessibilityRole="button"
      accessibilityLabel={label}
      onPress={onPress}
      style={[styles.swipeAction, { backgroundColor: color }]}
    >
      {icon}
      <Text style={styles.swipeActionLabel}>{label}</Text>
    </GesturePressable>
  );
}

/**
 * Tactile OpenCode-Android MotionPress icon button: springs down cleanly on
 * touch with a circular ripple/wash while held, then releases back to neutral
 * with no persistent highlight state.
 */
const MotionPressIconButton = memo(function MotionPressIconButton({
  accessibilityLabel,
  accessibilityValue,
  onPress,
  isDark,
  children,
}: {
  accessibilityLabel: string;
  accessibilityValue?: { text: string };
  onPress: () => void;
  isDark: boolean;
  children: ReactNode;
}) {
  const pressScale = useSharedValue(1);
  const pressWash = useSharedValue(0);

  const animatedStyle = useAnimatedStyle(() => ({
    transform: [{ scale: pressScale.value }],
  }));
  const washStyle = useAnimatedStyle(() => ({
    opacity: pressWash.value,
    transform: [{ scale: interpolate(pressWash.value, [0, 1], [0.72, 1]) }],
  }));

  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={accessibilityLabel}
      accessibilityValue={accessibilityValue}
      android_ripple={{
        color: isDark ? "rgba(255, 255, 255, 0.16)" : "rgba(0, 0, 0, 0.10)",
        borderless: false,
        radius: 21,
      }}
      onPress={onPress}
      onPressIn={() => {
        pressScale.value = withSpring(0.86, {
          damping: 20,
          stiffness: 520,
          mass: 0.55,
        });
        pressWash.value = withTiming(1, { duration: 65 });
      }}
      onPressOut={() => {
        pressScale.value = withSpring(1, {
          damping: 16,
          stiffness: 380,
          mass: 0.65,
        });
        pressWash.value = withTiming(0, { duration: 150 });
      }}
      style={styles.pillIconBtn}
    >
      <Animated.View
        pointerEvents="none"
        style={[
          styles.pillPressWash,
          {
            backgroundColor: isDark
              ? "rgba(255, 255, 255, 0.12)"
              : "rgba(0, 0, 0, 0.08)",
          },
          washStyle,
        ]}
      />
      <Animated.View style={animatedStyle}>{children}</Animated.View>
    </Pressable>
  );
});

interface SessionDrawerRowProps {
  session: SessionResponse;
  active: boolean;
  directory: string;
  showProject: boolean;
  indented?: boolean;
  activity: ProjectActivity | null | undefined;
  colors: ThemePalette;
  openSwipeableRef: MutableRefObject<SwipeableMethods | null>;
  lastSwipeOpenedAtRef: MutableRefObject<number>;
  onSelectSession: (session: SessionResponse) => void;
  onRunArchiveChange: (
    session: SessionResponse,
    archived: boolean,
    swipeable?: SwipeableMethods,
  ) => void;
  onRunPinChange: (
    session: SessionResponse,
    pinned: boolean,
    swipeable?: SwipeableMethods,
  ) => void;
  onRequestDelete: (session: SessionResponse) => void;
}

const SessionDrawerRow = memo(function SessionDrawerRow({
  session,
  active,
  directory,
  showProject,
  indented = false,
  activity,
  colors: t,
  openSwipeableRef,
  lastSwipeOpenedAtRef,
  onSelectSession,
  onRunArchiveChange,
  onRunPinChange,
  onRequestDelete,
}: SessionDrawerRowProps) {
  const swipeableRef = useRef<SwipeableMethods | null>(null);
  const modelLabel = sessionModelLabel(
    session.model_key?.model_id ?? session.model,
  );
  const stateLabel = sessionStateLabel(session.agent_state);
  const isActionable =
    stateLabel === "Needs input" ||
    stateLabel === "Working" ||
    stateLabel === "Error";
  const projectLabel =
    showProject && directory !== "Neutral" ? dirDisplayName(directory) : null;
  const hasActivity = activity !== undefined && activity !== null;
  const statusColor =
    stateLabel === "Needs input"
      ? t.warning
      : stateLabel === "Working"
      ? t.pulse
      : stateLabel === "Error"
      ? t.error
      : "transparent";
  const subtitleText = isActionable
    ? [stateLabel, projectLabel].filter(Boolean).join(" · ")
    : projectLabel ?? modelLabel ?? null;
  const archived = Boolean(session.archived_at);
  const pinned = Boolean(session.pinned_at);

  return (
    <ReanimatedSwipeable
      ref={swipeableRef}
      friction={2}
      leftThreshold={34}
      rightThreshold={52}
      dragOffsetFromLeftEdge={12}
      dragOffsetFromRightEdge={12}
      overshootLeft={false}
      overshootRight={false}
      enableTrackpadTwoFingerGesture
      containerStyle={[styles.swipeContainer, indented && styles.indentedRow]}
      childrenContainerStyle={{ backgroundColor: "transparent" }}
      onSwipeableWillOpen={() => {
        lastSwipeOpenedAtRef.current = Date.now();
        const next = swipeableRef.current;
        if (openSwipeableRef.current && openSwipeableRef.current !== next) {
          openSwipeableRef.current.close();
        }
        openSwipeableRef.current = next;
      }}
      onSwipeableOpen={() => {
        lastSwipeOpenedAtRef.current = Date.now();
        void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
      }}
      onSwipeableClose={() => {
        if (openSwipeableRef.current === swipeableRef.current) {
          openSwipeableRef.current = null;
        }
      }}
      renderLeftActions={(_progress, _translation, methods) => (
        <View style={styles.swipeActionGroup}>
          {archived
            ? renderSwipeActionButton(
              "Restore",
              t.success,
              <ArchiveRestore size={19} color={t.onAccent} strokeWidth={2} />,
              () => onRunArchiveChange(session, false, methods),
            )
            : renderSwipeActionButton(
              pinned ? "Unpin" : "Pin",
              t.userMessage,
              pinned
                ? <PinOff size={19} color={t.onAccent} strokeWidth={2} />
                : <Pin size={19} color={t.onAccent} strokeWidth={2} />,
              () => onRunPinChange(session, !pinned, methods),
            )}
        </View>
      )}
      renderRightActions={(_progress, _translation, methods) => (
        <View style={styles.swipeActionGroup}>
          {!archived
            ? renderSwipeActionButton(
              "Archive",
              t.warning,
              <Archive size={19} color={t.onAccent} strokeWidth={2} />,
              () => onRunArchiveChange(session, true, methods),
            )
            : null}
          {renderSwipeActionButton(
            "Delete",
            t.error,
            <Trash2 size={19} color={t.onAccent} strokeWidth={2} />,
            () => {
              methods.close();
              onRequestDelete(session);
            },
          )}
        </View>
      )}
    >
      <Pressable
        accessibilityRole="button"
        accessibilityState={{ selected: active }}
        accessibilityActions={[
          {
            name: archived ? "restore" : "togglePin",
            label: archived ? "Restore" : pinned ? "Unpin" : "Pin",
          },
          ...(!archived ? [{ name: "archive", label: "Archive" }] : []),
          { name: "delete", label: "Delete" },
        ]}
        onAccessibilityAction={(event) => {
          switch (event.nativeEvent.actionName) {
            case "restore":
              onRunArchiveChange(session, false);
              break;
            case "togglePin":
              onRunPinChange(session, !pinned);
              break;
            case "archive":
              onRunArchiveChange(session, true);
              break;
            case "delete":
              onRequestDelete(session);
              break;
          }
        }}
        onPress={() => {
          if (openSwipeableRef.current === swipeableRef.current) {
            if (Date.now() - lastSwipeOpenedAtRef.current < 350) {
              return;
            }
            swipeableRef.current?.close();
            return;
          }
          void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
          onSelectSession(session);
        }}
        style={[
          styles.sessionItem,
          styles.swipeSessionItem,
          { backgroundColor: "transparent" },
          active && {
            backgroundColor: `${t.pulse}1E`,
            borderWidth: StyleSheet.hairlineWidth,
            borderColor: `${t.pulse}44`,
          },
        ]}
      >
        <View style={styles.sessionRow}>
          <View style={styles.statusDotSlot}>
            <View
              style={[
                styles.statusDot,
                { backgroundColor: statusColor },
              ]}
            />
          </View>
          <View style={styles.sessionCopy}>
            <View style={styles.sessionTitleRow}>
              <Text
                numberOfLines={1}
                style={[
                  styles.sessionTitle,
                  {
                    color: active ? t.foreground : t.foreground,
                    fontWeight: active || isActionable ? "600" : "500",
                    opacity: active || isActionable ? 1 : 0.88,
                  },
                ]}
              >
                {session.title || "Untitled"}
              </Text>
              {pinned
                ? <Pin size={14} color={t.warning} strokeWidth={2.2} />
                : null}
              <Text
                style={[styles.sessionTime, { color: t.mutedForeground }]}
              >
                {formatTime(session.updated_at)}
              </Text>
            </View>
            {(subtitleText ||
              (hasActivity &&
                (activity.additions > 0 || activity.deletions > 0)))
              ? (
                <View style={styles.sessionMeta}>
                  {subtitleText ? (
                    <Text
                      numberOfLines={1}
                      style={[
                        styles.sessionModel,
                        {
                          color: isActionable
                            ? statusColor
                            : t.mutedForeground,
                          fontWeight: stateLabel === "Needs input"
                            ? "600"
                            : "400",
                        },
                      ]}
                    >
                      {subtitleText}
                    </Text>
                  ) : <View style={styles.spacer} />}
                  {hasActivity && activity.additions > 0
                    ? (
                      <Text style={[styles.changeStat, { color: t.success }]}>
                        +{formatThreadMetric(activity.additions)}
                      </Text>
                    )
                    : null}
                  {hasActivity && activity.deletions > 0
                    ? (
                      <Text style={[styles.changeStat, { color: t.error }]}>
                        −{formatThreadMetric(activity.deletions)}
                      </Text>
                    )
                    : null}
                </View>
              )
              : null}
          </View>
        </View>
      </Pressable>
    </ReanimatedSwipeable>
  );
});

interface ProjectGroupRowProps {
  group: CodeProjectThreadGroup;
  expanded: boolean;
  activity: ProjectActivity | null | undefined;
  colors: ThemePalette;
  openSwipeableRef: MutableRefObject<SwipeableMethods | null>;
  lastSwipeOpenedAtRef: MutableRefObject<number>;
  onToggleDir: (directory: string) => void;
  onNewSessionWithDir: (directory: string) => void;
  onRunProjectPinChange: (
    group: CodeProjectThreadGroup,
    pinned: boolean,
    swipeable?: SwipeableMethods,
  ) => void;
  onRunProjectArchiveChange: (
    group: CodeProjectThreadGroup,
    archived: boolean,
    swipeable?: SwipeableMethods,
  ) => void;
  onDeleteProject: (group: CodeProjectThreadGroup) => void;
}

const ProjectGroupRow = memo(function ProjectGroupRow({
  group,
  expanded,
  activity,
  colors: t,
  openSwipeableRef,
  lastSwipeOpenedAtRef,
  onToggleDir,
  onNewSessionWithDir,
  onRunProjectPinChange,
  onRunProjectArchiveChange,
  onDeleteProject,
}: ProjectGroupRowProps) {
  const swipeableRef = useRef<SwipeableMethods | null>(null);
  const pinned = group.pinnedAt > 0;
  const label = dirDisplayName(group.directory);

  return (
    <ReanimatedSwipeable
      ref={swipeableRef}
      friction={2}
      leftThreshold={34}
      rightThreshold={52}
      dragOffsetFromLeftEdge={12}
      dragOffsetFromRightEdge={12}
      overshootLeft={false}
      overshootRight={false}
      enableTrackpadTwoFingerGesture
      containerStyle={styles.projectSwipeContainer}
      childrenContainerStyle={{ backgroundColor: "transparent" }}
      onSwipeableWillOpen={() => {
        lastSwipeOpenedAtRef.current = Date.now();
        const next = swipeableRef.current;
        if (openSwipeableRef.current && openSwipeableRef.current !== next) {
          openSwipeableRef.current.close();
        }
        openSwipeableRef.current = next;
      }}
      onSwipeableOpen={() => {
        lastSwipeOpenedAtRef.current = Date.now();
        void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
      }}
      onSwipeableClose={() => {
        if (openSwipeableRef.current === swipeableRef.current) {
          openSwipeableRef.current = null;
        }
      }}
      renderLeftActions={(_progress, _translation, methods) => (
        <View style={styles.swipeActionGroup}>
          {renderSwipeActionButton(
            pinned ? "Unpin" : "Pin",
            t.userMessage,
            pinned
              ? <PinOff size={19} color={t.onAccent} strokeWidth={2} />
              : <Pin size={19} color={t.onAccent} strokeWidth={2} />,
            () => onRunProjectPinChange(group, !pinned, methods),
          )}
        </View>
      )}
      renderRightActions={(_progress, _translation, methods) => (
        <View style={styles.swipeActionGroup}>
          {renderSwipeActionButton(
            "Archive",
            t.warning,
            <Archive size={19} color={t.onAccent} strokeWidth={2} />,
            () => onRunProjectArchiveChange(group, true, methods),
          )}
          {renderSwipeActionButton(
            "Delete",
            t.error,
            <Trash2 size={19} color={t.onAccent} strokeWidth={2} />,
            () => {
              methods.close();
              onDeleteProject(group);
            },
          )}
        </View>
      )}
    >
      <View
        style={[
          styles.dirHeader,
          { backgroundColor: "transparent" },
        ]}
      >
        <Pressable
          accessibilityRole="button"
          accessibilityState={{ expanded }}
          accessibilityLabel={`${expanded ? "Collapse" : "Expand"} ${label}`}
          accessibilityActions={[
            {
              name: "togglePin",
              label: pinned ? "Unpin project" : "Pin project",
            },
            { name: "archive", label: "Archive project conversations" },
            { name: "delete", label: "Delete project conversations" },
          ]}
          onAccessibilityAction={(event) => {
            switch (event.nativeEvent.actionName) {
              case "togglePin":
                onRunProjectPinChange(group, !pinned);
                break;
              case "archive":
                onRunProjectArchiveChange(group, true);
                break;
              case "delete":
                onDeleteProject(group);
                break;
            }
          }}
          onPress={() => {
            if (openSwipeableRef.current === swipeableRef.current) {
              if (Date.now() - lastSwipeOpenedAtRef.current < 350) return;
              swipeableRef.current?.close();
              return;
            }
            void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
            onToggleDir(group.directory);
          }}
          style={styles.dirToggle}
        >
          {expanded
            ? <FolderOpen size={20} color={t.pulse} strokeWidth={1.85} />
            : (
              <Folder
                size={20}
                color={t.mutedForeground}
                strokeWidth={1.75}
              />
            )}
          <Text
            numberOfLines={1}
            style={[
              styles.dirName,
              { color: expanded ? t.foreground : t.foreground, opacity: expanded ? 1 : 0.88 },
            ]}
          >
            {label}
          </Text>
          {activity?.branch ? (
            <Text
              numberOfLines={1}
              style={[styles.dirBranchBadge, { color: t.mutedForeground, borderColor: t.border }]}
            >
              {activity.branch}
            </Text>
          ) : null}
          {pinned
            ? <Pin size={14} color={t.warning} strokeWidth={2.2} />
            : null}
          {expanded
            ? <ChevronDown size={18} color={t.mutedForeground} strokeWidth={1.85} />
            : <ChevronRight size={18} color={t.mutedForeground} strokeWidth={1.85} />}
        </Pressable>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={`New Code task in ${label}`}
          hitSlop={8}
          onPress={() => {
            void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
            onNewSessionWithDir(group.directory);
          }}
          style={styles.projectAddButton}
        >
          <Plus size={20} color={t.mutedForeground} strokeWidth={1.9} />
        </Pressable>
      </View>
    </ReanimatedSwipeable>
  );
});

type CodeListItem =
  | { kind: "project"; group: CodeProjectThreadGroup }
  | { kind: "day"; group: ChronologicalThreadDayGroup }
  | { kind: "session"; session: SessionResponse; directory: string }
  | { kind: "active-empty"; label: string }
  | ArchiveListItem;

type ArchiveListItem =
  | { kind: "archive-toggle" }
  | { kind: "archived-session"; session: SessionResponse }
  | { kind: "archive-loading" }
  | { kind: "archive-empty" };

type ChatListItem =
  | { kind: "session"; session: SessionResponse }
  | { kind: "active-empty"; label: string }
  | ArchiveListItem;

interface SessionDrawerProps {
  isOpen: boolean;
  onClose: () => void;
  sessions: SessionResponse[];
  activeSessionId: string | null;
  onSelectSession: (session: SessionResponse) => void;
  onNewSession: (type: "chat" | "code") => void;
  onNewSessionWithDir: (path: string) => void;
  onDeleteSession: (
    id: string,
    sessionType: SessionType,
    onDeleted?: () => void,
    onFailed?: () => void,
  ) => void;
  onSetSessionPinned: (id: string, pinned: boolean) => Promise<boolean>;
  onSetSessionArchived: (id: string, archived: boolean) => Promise<boolean>;
  onSetProjectPinned: (ids: string[], pinned: boolean) => Promise<boolean>;
  onSetProjectArchived: (ids: string[], archived: boolean) => Promise<boolean>;
  onDeleteProjectSessions: (
    projectName: string,
    ids: string[],
    onDeleted?: () => void,
    onFailed?: (failedIds: string[]) => void,
  ) => void;
  onOpenSettings?: () => void;
  activeMode: SessionType;
  /** `sheet` is the compact mobile bottom drawer; `sidebar` is the unfolded Fold Liquid Glass left sidebar. */
  presentation?: "sheet" | "sidebar";
  sidebarWidth?: number;
}

interface DirEntry {
  name: string;
  path: string;
}

interface DirCache {
  current: string;
  parent: string | null;
  directories: DirEntry[];
}

function dirDisplayName(path: string): string {
  if (path === "Neutral") {
    return "General";
  }
  const parts = path.split("/").filter(Boolean);
  return parts.slice(-2).join("/");
}

function formatTime(dateStr: string): string {
  const diff = Date.now() - new Date(dateStr).getTime();
  const mins = Math.floor(diff / 60_000);
  if (mins < 1) return "now";
  if (mins < 60) return `${mins}m`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours}h`;
  return `${Math.floor(hours / 24)}d`;
}

function modeTitle(_mode: SessionType): string {
  return "Threads";
}

export const SessionDrawer = memo(function SessionDrawer(
  props: SessionDrawerProps,
) {
  const isSidebar = props.presentation === "sidebar";
  const [mounted, setMounted] = useState(props.isOpen);

  useEffect(() => {
    if (isSidebar) {
      setMounted(props.isOpen);
      return;
    }
    if (props.isOpen) {
      setMounted(true);
      return;
    }
    if (!mounted) return;
    const timer = setTimeout(() => {
      setMounted(false);
    }, DRAWER_CLOSE_UNMOUNT_MS);
    return () => clearTimeout(timer);
  }, [isSidebar, mounted, props.isOpen]);

  // When rendered as a docked Fold sidebar, the parent shell controls mount
  // lifetime so the 165ms width-collapse animation completes before unmount.
  if (!isSidebar && !props.isOpen && !mounted) {
    return null;
  }

  return <SessionDrawerContent {...props} />;
});

function SessionDrawerContent({
  isOpen,
  onClose,
  sessions,
  activeSessionId,
  onSelectSession,
  onNewSession,
  onNewSessionWithDir,
  onDeleteSession,
  onSetSessionPinned,
  onSetSessionArchived,
  onSetProjectPinned,
  onSetProjectArchived,
  onDeleteProjectSessions,
  onOpenSettings,
  activeMode,
  presentation = "sheet",
  sidebarWidth = 268,
}: SessionDrawerProps) {
  const { theme } = useThemeContext();
  const { client, status } = useConnection();
  const liveSync = useLiveSync();
  const { height: windowHeight } = useWindowDimensions();
  const insets = useSafeAreaInsets();
  const t = theme.colors;
  const [expandedDirs, setExpandedDirs] = useState<Set<string>>(
    () => new Set(persistedExpandedDirs),
  );
  const [expandedRecentDays, setExpandedRecentDays] = useState<Set<string>>(
    () => new Set(persistedExpandedRecentDays),
  );
  const [codeView, setCodeView] = useState<CodeThreadView>(persistedCodeView);
  const [searchOpen, setSearchOpen] = useState(false);
  const [topBarWidth, setTopBarWidth] = useState(sidebarWidth);
  const searchProgress = useSharedValue(0);
  const [archiveExpandedMode, setArchiveExpandedMode] = useState<
    SessionType | null
  >(null);
  const [archivedThreadSessions, setArchivedThreadSessions] = useState<
    SessionResponse[]
  >([]);
  const [sessionOverrides, setSessionOverrides] = useState<
    Record<string, SessionListOverride>
  >({});
  const [optimisticSessions, setOptimisticSessions] = useState<
    SessionResponse[]
  >([]);
  const [archiveLoading, setArchiveLoading] = useState(false);
  const [projectActivity, setProjectActivity] = useState<
    Record<string, ProjectActivity | null>
  >(readSnapshotProjectActivity);
  const [gitRefreshVersion, setGitRefreshVersion] = useState(0);
  const projectActivityInFlightRef = useRef<Set<string>>(new Set());

  useEffect(() => {
    if (!liveSync) return;
    return liveSync.subscribeGitChanged((event) => {
      const targetRoot = event.repo_root?.trim();
      if (targetRoot) {
        for (const key of Array.from(projectActivityStore.keys())) {
          if (key === targetRoot || key.startsWith(`${targetRoot}/`) || targetRoot.startsWith(`${key}/`)) {
            projectActivityStore.delete(key);
          }
        }
      } else {
        projectActivityStore.clear();
      }
      setGitRefreshVersion((v) => v + 1);
    });
  }, [liveSync]);
  const openSwipeableRef = useRef<SwipeableMethods | null>(null);
  const lastSwipeOpenedAtRef = useRef(0);
  const lastAutoExpandedCodeSessionRef = useRef<string | null>(null);
  const lastAutoExpandedRecentDayRef = useRef<string | null>(null);
  const lastAutoExpandedRecentSessionDayRef = useRef<string | null>(null);

  const pickerProgress = useSharedValue(0);
  const [pickerVisible, setPickerVisible] = useState(false);
  const pickerHideTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [pickerPath, setPickerPath] = useState("");
  const [pickerParent, setPickerParent] = useState<string | null>(null);
  const [pickerDirs, setPickerDirs] = useState<DirEntry[]>([]);
  const [pickerReady, setPickerReady] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  const [searchHits, setSearchHits] = useState<ThreadSearchHitDto[]>([]);
  const [searchLoading, setSearchLoading] = useState(false);
  const [searchError, setSearchError] = useState<string | null>(null);
  const pickerHeight = Math.max(300, Math.round(windowHeight * 0.58));
  const archiveExpanded = archiveExpandedMode === activeMode;

  useEffect(() => {
    if (!isOpen) {
      setSearchOpen(false);
      setSearchQuery("");
      setSearchHits([]);
      setSearchLoading(false);
      setSearchError(null);
      return;
    }
    const trimmed = searchQuery.trim();
    if (!trimmed || !client) {
      setSearchHits([]);
      setSearchLoading(false);
      setSearchError(null);
      return;
    }

    const controller = new AbortController();
    setSearchLoading(true);
    setSearchError(null);
    const timer = setTimeout(() => {
      void client
        .searchThreads(trimmed, { limit: 20, signal: controller.signal })
        .then((response) => {
          if (controller.signal.aborted) return;
          setSearchHits(response.hits ?? []);
          setSearchLoading(false);
        })
        .catch((error) => {
          if (controller.signal.aborted) return;
          setSearchError(
            error instanceof Error ? error.message : "Search unavailable",
          );
          setSearchLoading(false);
        });
    }, 220);

    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [client, isOpen, searchQuery]);

  const closeDrawer = useCallback(() => {
    onClose();
  }, [onClose]);

  const displaySessions = useMemo(
    () =>
      applySessionListOverrides(sessions, sessionOverrides, optimisticSessions),
    [optimisticSessions, sessionOverrides, sessions],
  );
  const chatSessions = useMemo(
    () => chronologicalSessions(displaySessions, "chat"),
    [displaySessions],
  );
  const codeGroups = useMemo(
    () => codeProjectThreadGroups(displaySessions),
    [displaySessions],
  );
  const priorityCodeSessions = useMemo(
    () => prioritySessions(displaySessions, "code"),
    [displaySessions],
  );
  const recentCodeSessions = useMemo(
    () => chronologicalSessions(displaySessions, "code"),
    [displaySessions],
  );
  const recentCodeDayGroups = useMemo(
    () => chronologicalThreadDayGroups(displaySessions, "code"),
    [displaySessions],
  );
  const visibleArchivedSessions = useMemo(
    () => archivedSessionsForType(archivedThreadSessions, activeMode),
    [activeMode, archivedThreadSessions],
  );
  const archiveListItems = useMemo<ArchiveListItem[]>(() => {
    const items: ArchiveListItem[] = [{ kind: "archive-toggle" }];
    if (!archiveExpanded) return items;
    if (archiveLoading && visibleArchivedSessions.length === 0) {
      items.push({ kind: "archive-loading" });
    } else if (visibleArchivedSessions.length === 0) {
      items.push({ kind: "archive-empty" });
    } else {
      items.push(
        ...visibleArchivedSessions.map((session) => ({
          kind: "archived-session" as const,
          session,
        })),
      );
    }
    return items;
  }, [
    archiveExpanded,
    archiveLoading,
    visibleArchivedSessions,
  ]);

  const chatListItems = useMemo<ChatListItem[]>(
    () => [
      ...(chatSessions.length > 0
        ? chatSessions.map((session) => ({
          kind: "session" as const,
          session,
        }))
        : [{ kind: "active-empty" as const, label: "No Chat threads yet" }]),
      ...archiveListItems,
    ],
    [archiveListItems, chatSessions],
  );

  const codeListItems = useMemo<CodeListItem[]>(() => {
    if (codeView === "priority") {
      return priorityCodeSessions.map((session) => ({
        kind: "session" as const,
        session,
        directory: sessionProjectDirectory(session),
      }));
    }

    if (codeView === "recent") {
      return recentCodeDayGroups.flatMap((group) => {
        const items: CodeListItem[] = [{ kind: "day", group }];
        if (expandedRecentDays.has(group.key)) {
          items.push(
            ...group.sessions.map((session) => ({
              kind: "session" as const,
              session,
              directory: sessionProjectDirectory(session),
            })),
          );
        }
        return items;
      });
    }

    const neutralSessions = recentCodeSessions
      .filter((session) => sessionProjectDirectory(session) === "Neutral")
      .map((session) => ({
        kind: "session" as const,
        session,
        directory: "Neutral",
      }));
    const projectItems = codeGroups
      .filter((group) => group.directory !== "Neutral")
      .flatMap((group) => {
        const items: CodeListItem[] = [{ kind: "project", group }];
        if (expandedDirs.has(group.directory)) {
          items.push(
            ...group.sessions.map((session) => ({
              kind: "session" as const,
              session,
              directory: group.directory,
            })),
          );
        }
        return items;
      });
    return [...neutralSessions, ...projectItems];
  }, [
    codeGroups,
    codeView,
    expandedDirs,
    expandedRecentDays,
    priorityCodeSessions,
    recentCodeDayGroups,
    recentCodeSessions,
  ]);
  const codeDisplayItems = useMemo<CodeListItem[]>(
    () => [
      ...(codeListItems.length > 0
        ? codeListItems
        : [{ kind: "active-empty" as const, label: "No threads yet" }]),
      ...archiveListItems,
    ],
    [archiveListItems, codeListItems],
  );

  useEffect(() => {
    persistedExpandedDirs = new Set(expandedDirs);
  }, [expandedDirs]);

  useEffect(() => {
    persistedExpandedRecentDays = new Set(expandedRecentDays);
  }, [expandedRecentDays]);

  useEffect(() => {
    persistedCodeView = codeView;
  }, [codeView]);

  useEffect(() => {
    if (!isOpen) {
      openSwipeableRef.current?.close();
      openSwipeableRef.current = null;
      return;
    }
  }, [activeMode, isOpen]);

  useEffect(() => {
    if (!isOpen || !archiveExpanded || !client) {
      return;
    }
    let active = true;
    setArchiveLoading(true);
    void client
      .getSessions({ includeArchived: true })
      .then((nextSessions) => {
        if (active) {
          setArchivedThreadSessions(nextSessions);
        }
      })
      .catch(() => {
        if (active) {
          setArchivedThreadSessions([]);
        }
      })
      .finally(() => {
        if (active) {
          setArchiveLoading(false);
        }
      });
    return () => {
      active = false;
    };
  }, [activeMode, archiveExpanded, client, isOpen]);

  useEffect(() => {
    const liveById = new Map(sessions.map((session) => [session.id, session]));
    setSessionOverrides((current) => {
      let changed = false;
      const next = { ...current };
      for (const [id, override] of Object.entries(current)) {
        const live = liveById.get(id);
        if (override.type === "remove") {
          if (!live) {
            delete next[id];
            changed = true;
          }
          continue;
        }
        if (override.archived_at) {
          if (!live || live.archived_at) {
            delete next[id];
            changed = true;
          }
          continue;
        }
        if (live && !live.archived_at) {
          delete next[id];
          changed = true;
        }
      }
      return changed ? next : current;
    });
    setOptimisticSessions((current) => {
      const next = current.filter((session) => !liveById.has(session.id));
      return next.length === current.length ? current : next;
    });
  }, [sessions]);

  useEffect(() => {
    if (!isOpen || activeMode !== "code" || !client) {
      return;
    }

    const directories = codeView === "projects"
      ? codeGroups
        .filter((group) =>
          group.directory !== "Neutral" &&
          expandedDirs.has(group.directory)
        )
        .map((group) => group.directory)
      : Array.from(
        new Set(
          recentCodeSessions
            .slice(0, 8)
            .map((session) => sessionProjectDirectory(session)),
        ),
      );

    const now = Date.now();
    const staleDirectories = directories.filter((directory) => {
      if (directory === "Neutral") return false;
      if (projectActivityInFlightRef.current.has(directory)) return false;
      const cached = projectActivityStore.get(directory);
      return !cached || now - cached.fetchedAt >= PROJECT_ACTIVITY_TTL_MS;
    });

    if (staleDirectories.length === 0) {
      return;
    }

    let cancelled = false;
    // Wait until the sheet open spring settles before issuing git status/diff
    // requests, then batch all directory results into a single state update.
    const settleTimer = setTimeout(() => {
      if (cancelled) return;
      for (const directory of staleDirectories) {
        projectActivityInFlightRef.current.add(directory);
      }

      void Promise.all(
        staleDirectories.map(async (directory) => {
          try {
            const [statusResult, changesResult] = await Promise.all([
              client.getGitStatus(directory),
              client.getGitChanges(directory),
            ]);
            if (!statusResult.in_repo || !changesResult.in_repo) {
              return [directory, null] as const;
            }
            const summary = changesResult.files.reduce(
              (result, file: GitChangedFile) => ({
                additions: result.additions + file.additions,
                deletions: result.deletions + file.deletions,
              }),
              { additions: 0, deletions: 0 },
            );
            const activity: ProjectActivity = {
              branch: statusResult.branch,
              files: changesResult.files.length,
              additions: summary.additions,
              deletions: summary.deletions,
            };
            return [directory, activity] as const;
          } catch {
            return [directory, null] as const;
          } finally {
            projectActivityInFlightRef.current.delete(directory);
          }
        }),
      ).then((entries) => {
        const fetchedAt = Date.now();
        for (const [directory, activity] of entries) {
          projectActivityStore.set(directory, { activity, fetchedAt });
        }
        if (cancelled) return;
        setProjectActivity((current) => {
          let changed = false;
          const next = { ...current };
          for (const [directory, activity] of entries) {
            const prev = current[directory];
            const same =
              prev === activity ||
              (prev != null &&
                activity != null &&
                prev.branch === activity.branch &&
                prev.files === activity.files &&
                prev.additions === activity.additions &&
                prev.deletions === activity.deletions);
            if (!same) {
              next[directory] = activity;
              changed = true;
            }
          }
          return changed ? next : current;
        });
      });
    }, PROJECT_ACTIVITY_SETTLE_DELAY_MS);

    return () => {
      cancelled = true;
      clearTimeout(settleTimer);
    };
  }, [
    activeMode,
    client,
    codeGroups,
    codeView,
    expandedDirs,
    gitRefreshVersion,
    isOpen,
    recentCodeSessions,
  ]);

  useEffect(() => {
    if (activeMode !== "code" || !activeSessionId) {
      return;
    }
    const directory = codeDirectoryToAutoExpand(
      displaySessions,
      activeSessionId,
      lastAutoExpandedCodeSessionRef.current,
    );
    if (!directory) {
      return;
    }
    lastAutoExpandedCodeSessionRef.current = activeSessionId;
    setExpandedDirs((current) => {
      if (current.has(directory)) {
        return current;
      }
      const next = new Set(current);
      next.add(directory);
      return next;
    });
  }, [activeMode, activeSessionId, displaySessions]);

  useEffect(() => {
    if (
      !isOpen ||
      activeMode !== "code" ||
      codeView !== "recent" ||
      recentCodeDayGroups.length === 0
    ) {
      return;
    }

    const keysToExpand: string[] = [];
    const newestDayKey = recentCodeDayGroups[0]?.key;
    if (
      newestDayKey &&
      newestDayKey !== lastAutoExpandedRecentDayRef.current
    ) {
      keysToExpand.push(newestDayKey);
      lastAutoExpandedRecentDayRef.current = newestDayKey;
    }

    const activeDay = activeSessionId
      ? recentCodeDayGroups.find((group) =>
        group.sessions.some((session) => session.id === activeSessionId)
      )
      : undefined;
    const activeSessionDayToken = activeDay && activeSessionId
      ? `${activeSessionId}:${activeDay.key}`
      : null;
    if (
      activeDay &&
      activeSessionDayToken !== lastAutoExpandedRecentSessionDayRef.current
    ) {
      keysToExpand.push(activeDay.key);
      lastAutoExpandedRecentSessionDayRef.current = activeSessionDayToken;
    }

    if (keysToExpand.length === 0) return;
    setExpandedRecentDays((current) => {
      const next = new Set(current);
      for (const key of keysToExpand) next.add(key);
      return next;
    });
  }, [
    activeMode,
    activeSessionId,
    codeView,
    isOpen,
    recentCodeDayGroups,
  ]);

  const loadPickerRoot = useCallback(async () => {
    if (!client || pickerReady) {
      return;
    }
    const cached = sharedDirCache.get("");
    if (cached) {
      setPickerPath(cached.current);
      setPickerParent(cached.parent);
      setPickerDirs(cached.directories);
      setPickerReady(true);
      return;
    }
    try {
      const result = await client.browseDirectories();
      const entry: DirCache = {
        current: result.current,
        parent: result.parent,
        directories: result.directories,
      };
      setSharedDirCache("", entry);
      setSharedDirCache(result.current, entry);
      setPickerPath(result.current);
      setPickerParent(result.parent);
      setPickerDirs(result.directories);
      setPickerReady(true);
    } catch {
      // The current drawer remains usable if directory browsing is unavailable.
    }
  }, [client, pickerReady]);

  // Directory browse is explicit user cost. Do not preload on every code drawer open.
  // loadPickerRoot still runs from showPicker().

  useEffect(() => {
    if (!isOpen) {
      if (pickerHideTimerRef.current) {
        clearTimeout(pickerHideTimerRef.current);
        pickerHideTimerRef.current = null;
      }
      pickerProgress.value = withTiming(0, { duration: 150 });
      // Fully dismiss the directory slide when threads close so it cannot
      // reappear half-open on the next threads open.
      pickerHideTimerRef.current = setTimeout(() => {
        setPickerVisible(false);
        pickerHideTimerRef.current = null;
      }, 160);
      return () => {
        if (pickerHideTimerRef.current) {
          clearTimeout(pickerHideTimerRef.current);
          pickerHideTimerRef.current = null;
        }
      };
    }
  }, [isOpen, pickerProgress]);

  const navigatePicker = useCallback(
    async (path: string) => {
      if (!client) {
        return;
      }
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
      const cached = sharedDirCache.get(path);
      if (cached) {
        setPickerPath(cached.current);
        setPickerParent(cached.parent);
        setPickerDirs(cached.directories);
        return;
      }
      try {
        const result = await client.browseDirectories(path || undefined);
        const entry: DirCache = {
          current: result.current,
          parent: result.parent,
          directories: result.directories,
        };
        setSharedDirCache(path, entry);
        setSharedDirCache(result.current, entry);
        setPickerPath(result.current);
        setPickerParent(result.parent);
        setPickerDirs(result.directories);
      } catch {
        // Keep the last successfully loaded directory.
      }
    },
    [client],
  );

  const showPicker = useCallback(() => {
    if (pickerHideTimerRef.current) {
      clearTimeout(pickerHideTimerRef.current);
      pickerHideTimerRef.current = null;
    }
    setPickerVisible(true);
    pickerProgress.value = withSpring(1, {
      damping: 20,
      stiffness: 250,
      mass: 0.8,
    });
    void loadPickerRoot();
  }, [loadPickerRoot, pickerProgress]);

  const hidePicker = useCallback(() => {
    if (pickerHideTimerRef.current) {
      clearTimeout(pickerHideTimerRef.current);
      pickerHideTimerRef.current = null;
    }
    pickerProgress.value = withTiming(0, {
      duration: 200,
      easing: Easing.out(Easing.cubic),
    });
    pickerHideTimerRef.current = setTimeout(() => {
      setPickerVisible(false);
      pickerHideTimerRef.current = null;
    }, 210);
  }, [pickerProgress]);

  const pickerStyle = useAnimatedStyle(() => ({
    opacity: pickerProgress.value > 0.001 ? 1 : 0,
    transform: [
      {
        translateY: interpolate(
          pickerProgress.value,
          [0, 1],
          [pickerHeight, 0],
        ),
      },
    ],
  }), [pickerHeight]);

  useEffect(() => {
    searchProgress.value = withTiming(searchOpen ? 1 : 0, {
      duration: searchOpen ? 200 : 165,
      easing: Easing.out(Easing.cubic),
    });
  }, [searchOpen, searchProgress]);

  const cycleCodeView = useCallback(() => {
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    setCodeView((current) => {
      if (current === "priority") return "projects";
      if (current === "projects") return "recent";
      return "priority";
    });
  }, []);

  const toggleArchived = () => {
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    openSwipeableRef.current?.close();
    openSwipeableRef.current = null;
    setArchiveExpandedMode((current) =>
      current === activeMode ? null : activeMode
    );
  };

  const hideSessionsLocally = (ids: string[]) => {
    setSessionOverrides((current) => {
      const next = { ...current };
      for (const id of ids) {
        next[id] = { type: "remove" };
      }
      return next;
    });
    setOptimisticSessions((current) =>
      current.filter((session) => !ids.includes(session.id))
    );
    setArchivedThreadSessions((current) =>
      current.filter((session) => !ids.includes(session.id))
    );
  };

  const restoreSessionsLocally = (ids: string[]) => {
    setSessionOverrides((current) => {
      const next = { ...current };
      for (const id of ids) {
        delete next[id];
      }
      return next;
    });
  };

  const applyArchiveOverride = (
    session: SessionResponse,
    archived: boolean,
    archivedAt: string | null,
  ) => {
    setSessionOverrides((current) => ({
      ...current,
      [session.id]: { type: "archive", archived_at: archivedAt },
    }));
    if (archived) {
      setOptimisticSessions((current) =>
        current.filter((candidate) => candidate.id !== session.id)
      );
      setArchivedThreadSessions((current) => [
        { ...session, archived_at: archivedAt ?? new Date().toISOString() },
        ...current.filter((candidate) => candidate.id !== session.id),
      ]);
      return;
    }
    setOptimisticSessions((current) => [
      { ...session, archived_at: null },
      ...current.filter((candidate) => candidate.id !== session.id),
    ]);
    setArchivedThreadSessions((current) =>
      current.filter((candidate) => candidate.id !== session.id)
    );
  };

  const runArchiveChange = async (
    session: SessionResponse,
    archived: boolean,
    swipeable?: SwipeableMethods,
  ) => {
    swipeable?.close();
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
    const previousArchived = archivedThreadSessions;
    const previousOverrides = sessionOverrides;
    const previousOptimistic = optimisticSessions;
    const archivedAt = archived
      ? session.archived_at ?? new Date().toISOString()
      : null;
    applyArchiveOverride(session, archived, archivedAt);
    const changed = await onSetSessionArchived(session.id, archived);
    if (!changed) {
      setArchivedThreadSessions(previousArchived);
      setSessionOverrides(previousOverrides);
      setOptimisticSessions(previousOptimistic);
      return;
    }
    if (archiveExpanded && client) {
      void client
        .getSessions({ includeArchived: true })
        .then(setArchivedThreadSessions)
        .catch(() => {
          // Keep the immediately updated local row when a refresh is unavailable.
        });
    }
  };

  const runPinChange = async (
    session: SessionResponse,
    pinned: boolean,
    swipeable?: SwipeableMethods,
  ) => {
    swipeable?.close();
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
    await onSetSessionPinned(session.id, pinned);
  };

  const runProjectPinChange = async (
    group: CodeProjectThreadGroup,
    pinned: boolean,
    swipeable?: SwipeableMethods,
  ) => {
    swipeable?.close();
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
    await onSetProjectPinned(
      group.sessions.map((session) => session.id),
      pinned,
    );
  };

  const runProjectArchiveChange = async (
    group: CodeProjectThreadGroup,
    archived: boolean,
    swipeable?: SwipeableMethods,
  ) => {
    swipeable?.close();
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
    const previousArchived = archivedThreadSessions;
    const previousOverrides = sessionOverrides;
    const previousOptimistic = optimisticSessions;
    const archivedAt = archived ? new Date().toISOString() : null;
    for (const session of group.sessions) {
      applyArchiveOverride(session, archived, archivedAt);
    }
    const changed = await onSetProjectArchived(
      group.sessions.map((session) => session.id),
      archived,
    );
    if (!changed) {
      setArchivedThreadSessions(previousArchived);
      setSessionOverrides(previousOverrides);
      setOptimisticSessions(previousOptimistic);
    }
  };

  const handleRequestSessionDelete = useCallback(
    (session: SessionResponse) => {
      onDeleteSession(
        session.id,
        session.session_type,
        () => hideSessionsLocally([session.id]),
        () => restoreSessionsLocally([session.id]),
      );
    },
    [onDeleteSession],
  );

  const handleToggleDir = useCallback((directory: string) => {
    setExpandedDirs((current) => {
      const next = new Set(current);
      if (next.has(directory)) {
        next.delete(directory);
      } else {
        next.add(directory);
      }
      return next;
    });
  }, []);

  const handleDeleteProject = useCallback(
    (group: CodeProjectThreadGroup) => {
      const sessionIds = group.sessions.map((session) => session.id);
      onDeleteProjectSessions(
        dirDisplayName(group.directory),
        sessionIds,
        () => hideSessionsLocally(sessionIds),
        restoreSessionsLocally,
      );
    },
    [onDeleteProjectSessions],
  );

  const handleRunArchiveChange = useCallback(
    (session: SessionResponse, archived: boolean, swipeable?: SwipeableMethods) => {
      void runArchiveChange(session, archived, swipeable);
    },
    [runArchiveChange],
  );

  const handleRunPinChange = useCallback(
    (session: SessionResponse, pinned: boolean, swipeable?: SwipeableMethods) => {
      void runPinChange(session, pinned, swipeable);
    },
    [runPinChange],
  );

  const handleRunProjectPinChange = useCallback(
    (
      group: CodeProjectThreadGroup,
      pinned: boolean,
      swipeable?: SwipeableMethods,
    ) => {
      void runProjectPinChange(group, pinned, swipeable);
    },
    [runProjectPinChange],
  );

  const handleRunProjectArchiveChange = useCallback(
    (
      group: CodeProjectThreadGroup,
      archived: boolean,
      swipeable?: SwipeableMethods,
    ) => {
      void runProjectArchiveChange(group, archived, swipeable);
    },
    [runProjectArchiveChange],
  );

  const renderSession = useCallback(
    (
      session: SessionResponse,
      options?: {
        directory?: string;
        showProject?: boolean;
        indented?: boolean;
      },
    ) => {
      const directory = options?.directory ?? sessionProjectDirectory(session);
      return (
        <SessionDrawerRow
          session={session}
          active={session.id === activeSessionId}
          directory={directory}
          showProject={Boolean(options?.showProject)}
          indented={Boolean(options?.indented)}
          activity={projectActivity[directory]}
          colors={t}
          openSwipeableRef={openSwipeableRef}
          lastSwipeOpenedAtRef={lastSwipeOpenedAtRef}
          onSelectSession={onSelectSession}
          onRunArchiveChange={handleRunArchiveChange}
          onRunPinChange={handleRunPinChange}
          onRequestDelete={handleRequestSessionDelete}
        />
      );
    },
    [
      activeSessionId,
      handleRequestSessionDelete,
      handleRunArchiveChange,
      handleRunPinChange,
      onSelectSession,
      projectActivity,
      t,
    ],
  );

  const renderArchiveListItem = useCallback((item: ArchiveListItem) => {
    switch (item.kind) {
      case "archive-toggle":
        return (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={`${
              archiveExpanded ? "Hide" : "Show"
            } archived ${activeMode} conversations`}
            accessibilityState={{ expanded: archiveExpanded }}
            onPress={toggleArchived}
            style={styles.archiveToggle}
          >
            <View
              style={[
                styles.archiveIcon,
                { backgroundColor: `${t.mutedForeground}0C` },
              ]}
            >
              <Archive size={17} color={t.mutedForeground} strokeWidth={1.8} />
            </View>
            <Text style={[styles.archiveLabel, { color: t.mutedForeground }]}>
              Archived
            </Text>
            {archiveExpanded && !archiveLoading
              ? (
                <Text
                  style={[styles.archiveCount, { color: t.mutedForeground }]}
                >
                  {visibleArchivedSessions.length}
                </Text>
              )
              : null}
            <View style={styles.spacer} />
            {archiveExpanded
              ? (
                <ChevronDown
                  size={17}
                  color={t.mutedForeground}
                  strokeWidth={1.8}
                />
              )
              : (
                <ChevronRight
                  size={17}
                  color={t.mutedForeground}
                  strokeWidth={1.8}
                />
              )}
          </Pressable>
        );
      case "archived-session":
        return renderSession(item.session, {
          showProject: activeMode === "code",
        });
      case "archive-loading":
        return (
          <View style={styles.archiveMessage}>
            <SessionListSkeleton count={2} />
          </View>
        );
      case "archive-empty":
        return (
          <Text style={[styles.archiveEmptyText, { color: t.mutedForeground }]}>
            No archived conversations
          </Text>
        );
    }
  }, [
    activeMode,
    archiveExpanded,
    archiveLoading,
    renderSession,
    t.mutedForeground,
    toggleArchived,
    visibleArchivedSessions.length,
  ]);

  const renderChatListItem = useCallback(
    ({ item }: { item: ChatListItem }) => {
      if (item.kind === "session") return renderSession(item.session);
      if (item.kind === "active-empty") {
        return (
          <Text style={[styles.emptyText, { color: t.mutedForeground }]}>
            {item.label}
          </Text>
        );
      }
      return renderArchiveListItem(item);
    },
    [renderArchiveListItem, renderSession, t.mutedForeground],
  );

  const renderCodeListItem = useCallback(
    ({ item }: { item: CodeListItem }) => {
      if (
        item.kind === "archive-toggle" ||
        item.kind === "archived-session" ||
        item.kind === "archive-loading" ||
        item.kind === "archive-empty"
      ) {
        return renderArchiveListItem(item);
      }
      if (item.kind === "active-empty") {
        return (
          <Text style={[styles.emptyText, { color: t.mutedForeground }]}>
            {item.label}
          </Text>
        );
      }
      if (item.kind === "session") {
        return renderSession(item.session, {
          directory: item.directory,
          showProject: codeView !== "projects",
          indented: codeView === "projects" && item.directory !== "Neutral",
        });
      }
      if (item.kind === "day") {
        const expanded = expandedRecentDays.has(item.group.key);
        return (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={`${
              expanded ? "Collapse" : "Expand"
            } ${item.group.label} Code tasks`}
            accessibilityState={{ expanded }}
            onPress={() => {
              void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
              setExpandedRecentDays((current) => {
                const next = new Set(current);
                if (next.has(item.group.key)) {
                  next.delete(item.group.key);
                } else {
                  next.add(item.group.key);
                }
                return next;
              });
            }}
            style={styles.dayHeader}
          >
            <Text style={[styles.dayLabel, { color: t.mutedForeground }]}>
              {item.group.label}
            </Text>
            <View style={styles.spacer} />
            {expanded
              ? (
                <ChevronDown
                  size={16}
                  color={t.mutedForeground}
                  strokeWidth={1.8}
                />
              )
              : (
                <ChevronRight
                  size={16}
                  color={t.mutedForeground}
                  strokeWidth={1.8}
                />
              )}
          </Pressable>
        );
      }

      return (
        <ProjectGroupRow
          group={item.group}
          expanded={expandedDirs.has(item.group.directory)}
          activity={projectActivity[item.group.directory]}
          colors={t}
          openSwipeableRef={openSwipeableRef}
          lastSwipeOpenedAtRef={lastSwipeOpenedAtRef}
          onToggleDir={handleToggleDir}
          onNewSessionWithDir={onNewSessionWithDir}
          onRunProjectPinChange={handleRunProjectPinChange}
          onRunProjectArchiveChange={handleRunProjectArchiveChange}
          onDeleteProject={handleDeleteProject}
        />
      );
    },
    [
      codeView,
      expandedDirs,
      expandedRecentDays,
      handleDeleteProject,
      handleRunProjectArchiveChange,
      handleRunProjectPinChange,
      handleToggleDir,
      onNewSessionWithDir,
      projectActivity,
      renderArchiveListItem,
      renderSession,
      t,
    ],
  );

  const chatKeyExtractor = useCallback((item: ChatListItem) => {
    if (item.kind === "session") {
      return `session:${item.session.id}`;
    }
    if (item.kind === "archived-session") {
      return `archived:${item.session.id}`;
    }
    return item.kind;
  }, []);

  const codeKeyExtractor = useCallback((item: CodeListItem) => {
    if (item.kind === "project") {
      return `project:${item.group.directory}`;
    }
    if (item.kind === "day") return `day:${item.group.key}`;
    if (item.kind === "session") {
      return `session:${item.session.id}`;
    }
    if (item.kind === "archived-session") {
      return `archived:${item.session.id}`;
    }
    return item.kind;
  }, []);

  const isSidebar = presentation === "sidebar";
  const isDark = theme.scheme === "dark";

  const footer = (
    <View
      style={[
        styles.bottomBar,
        {
          borderTopColor: t.hairline,
          paddingBottom: isSidebar ? Math.max(insets.bottom + 12, 24) : 0,
        },
      ]}
    >
      {!isSidebar && onOpenSettings
        ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Open settings"
            onPress={() => {
              onOpenSettings();
            }}
            style={styles.iconButton}
          >
            <Settings size={22} color={t.mutedForeground} strokeWidth={1.9} />
          </Pressable>
        )
        : null}

      <View style={styles.statusIcon}>
        {status === "connected"
          ? <Wifi size={18} color={t.success} strokeWidth={2} />
          : (
            <WifiOff
              size={18}
              color={status === "connecting" ? t.warning : t.error}
              strokeWidth={2}
            />
          )}
      </View>

      <View style={styles.spacer} />

      <Pressable
        accessibilityRole="button"
        accessibilityLabel="New thread"
        onPress={() => {
          void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
          onNewSession("code");
        }}
        style={styles.iconButton}
      >
        <SquarePlus size={22} color={t.mutedForeground} strokeWidth={1.9} />
      </Pressable>

      <Pressable
        accessibilityRole="button"
        accessibilityLabel="New thread in directory"
        onPress={showPicker}
        style={styles.iconButton}
      >
        <FolderPlus
          size={22}
          color={t.mutedForeground}
          strokeWidth={1.9}
        />
      </Pressable>
    </View>
  );

  const trimmedSearchQuery = searchQuery.trim();
  const handleSelectSearchHit = useCallback(
    async (hit: ThreadSearchHitDto) => {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
      const local = displaySessions.find((item) => item.id === hit.session_id);
      if (local) {
        onSelectSession(local);
        return;
      }
      if (!client) return;
      try {
        const fetched = await client.getSession(hit.session_id);
        onSelectSession(fetched.session);
      } catch {
        setSearchError("Unable to open thread");
      }
    },
    [client, displaySessions, onSelectSession],
  );

  const hasSortButton = activeMode === "code";
  const restPillWidth = hasSortButton ? 86 : 44;
  const expandedPillWidth = Math.max(restPillWidth, topBarWidth - 20);
  const searchPillAnimStyle = useAnimatedStyle(() => ({
    width: interpolate(
      searchProgress.value,
      [0, 1],
      [restPillWidth, expandedPillWidth],
    ),
  }), [expandedPillWidth, restPillWidth]);
  const topLeftFadeStyle = useAnimatedStyle(() => ({
    opacity: interpolate(searchProgress.value, [0, 0.55], [1, 0]),
  }));

  const currentViewLabel =
    SIDEBAR_VIEW_OPTIONS.find((opt) => opt.id === codeView)?.label ?? "Priority";

  const topActionRow = (
    <View
      style={[
        styles.sidebarTopBar,
        {
          backgroundColor: "transparent",
        },
      ]}
      onLayout={(event) => {
        const nextWidth = Math.round(event.nativeEvent.layout.width);
        if (nextWidth > 0 && nextWidth !== topBarWidth) {
          setTopBarWidth(nextWidth);
        }
      }}
    >
      <Animated.View
        pointerEvents={searchOpen ? "none" : "auto"}
        style={[styles.sidebarTopLeft, topLeftFadeStyle]}
      >
        {isSidebar ? (
          <MotionPressIconButton
            accessibilityLabel="Collapse sidebar"
            isDark={isDark}
            onPress={() => {
              void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
              closeDrawer();
            }}
          >
            <PanelLeftClose size={20} color={t.mutedForeground} strokeWidth={1.9} />
          </MotionPressIconButton>
        ) : (
          <Text style={[styles.sheetModeLabel, { color: t.mutedForeground }]}>
            {currentViewLabel}
          </Text>
        )}
      </Animated.View>

      {/* Right-anchored Liquid Glass capsule: [3-line sort | search] at rest,
          unfolds smoothly TO THE LEFT in-place when Search is tapped. */}
      <Animated.View
        style={[
          styles.searchPillCapsule,
          {
            backgroundColor: t.inputSurface,
            borderColor: searchOpen ? t.pulse : "transparent",
          },
          searchPillAnimStyle,
        ]}
      >
        {!searchOpen && hasSortButton ? (
          <MotionPressIconButton
            accessibilityLabel={`Sort threads (${currentViewLabel})`}
            accessibilityValue={{ text: currentViewLabel }}
            isDark={isDark}
            onPress={cycleCodeView}
          >
            <ListFilter
              size={20}
              color={t.foreground}
              strokeWidth={1.95}
            />
          </MotionPressIconButton>
        ) : null}

        {searchOpen ? (
          <View style={styles.searchPillInputRow}>
            <Search size={18} color={t.mutedForeground} strokeWidth={1.9} />
            <TextInput
              value={searchQuery}
              onChangeText={setSearchQuery}
              placeholder="Search threads…"
              placeholderTextColor={`${t.mutedForeground}80`}
              accessibilityLabel="Search threads"
              autoFocus
              returnKeyType="search"
              autoCapitalize="none"
              autoCorrect={false}
              style={[styles.searchInput, { color: t.foreground }]}
            />
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Close thread search"
              hitSlop={8}
              onPress={() => {
                void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
                setSearchQuery("");
                setSearchOpen(false);
              }}
              style={styles.pillCloseBtn}
            >
              <X size={18} color={t.mutedForeground} strokeWidth={2} />
            </Pressable>
          </View>
        ) : (
          <MotionPressIconButton
            accessibilityLabel="Search threads"
            isDark={isDark}
            onPress={() => {
              void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
              setSearchOpen(true);
            }}
          >
            <Search size={19} color={t.foreground} strokeWidth={1.95} />
          </MotionPressIconButton>
        )}
      </Animated.View>
    </View>
  );

  const drawerBody = (
      <View style={styles.content}>
        {topActionRow}
        {trimmedSearchQuery.length > 0 ? (
          <FlatList
            style={styles.list}
            contentContainerStyle={styles.listContent}
            data={searchHits}
            keyExtractor={(hit) => `${hit.session_id}:${hit.message_id}`}
            keyboardShouldPersistTaps="handled"
            ListEmptyComponent={
              searchLoading ? (
                <View style={styles.searchEmptyWrap}>
                  <ActivityIndicator color={t.thinking} />
                </View>
              ) : (
                <Text style={[styles.emptyText, { color: t.mutedForeground }]}>
                  {searchError ?? `No matches for "${trimmedSearchQuery}"`}
                </Text>
              )
            }
            renderItem={({ item: hit }) => (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={`Open ${hit.session_title || "Untitled"}`}
                onPress={() => void handleSelectSearchHit(hit)}
                style={[
                  styles.searchHitRow,
                  {
                    borderColor: t.border,
                    backgroundColor:
                      hit.session_id === activeSessionId
                        ? `${t.userMessage}12`
                        : t.background,
                  },
                ]}
              >
                <View style={styles.searchHitHeader}>
                  <Text
                    numberOfLines={1}
                    style={[
                      styles.sessionTitle,
                      {
                        color:
                          hit.session_id === activeSessionId
                            ? t.userMessage
                            : t.foreground,
                      },
                    ]}
                  >
                    {hit.session_title || "Untitled"}
                  </Text>
                  <Text
                    style={[styles.sessionTime, { color: t.mutedForeground }]}
                  >
                    {formatTime(hit.created_at)}
                  </Text>
                </View>
                <Text
                  numberOfLines={2}
                  style={[styles.searchHitSnippet, { color: t.mutedForeground }]}
                >
                  {hit.snippet.replace(/\s+/g, " ").trim()}
                </Text>
              </Pressable>
            )}
            showsVerticalScrollIndicator={false}
          />
        ) : activeMode === "chat"
          ? (
            <FlatList
              style={styles.list}
              contentContainerStyle={styles.listContent}
              data={chatListItems}
              keyExtractor={chatKeyExtractor}
              extraData={activeSessionId}
              renderItem={renderChatListItem}
              windowSize={7}
              maxToRenderPerBatch={10}
              initialNumToRender={14}
              removeClippedSubviews={false}
              showsVerticalScrollIndicator={false}
            />
          )
          : (
            <FlatList
              style={styles.list}
              contentContainerStyle={styles.listContent}
              data={codeDisplayItems}
              keyExtractor={codeKeyExtractor}
              extraData={activeSessionId}
              renderItem={renderCodeListItem}
              windowSize={7}
              maxToRenderPerBatch={12}
              initialNumToRender={16}
              removeClippedSubviews={false}
              showsVerticalScrollIndicator={false}
            />
          )}

        {pickerVisible
          ? (
            <Animated.View
              style={[
                styles.picker,
                {
                  height: pickerHeight,
                  borderTopColor: t.border,
                  backgroundColor: t.background,
                },
                pickerStyle,
              ]}
            >
              <View style={styles.pickerHeader}>
                <View style={styles.pickerHeadingCopy}>
                  <Text style={[styles.pickerTitle, { color: t.foreground }]}>
                    Select directory
                  </Text>
                  <Text
                    numberOfLines={1}
                    style={[styles.pickerPath, { color: t.mutedForeground }]}
                  >
                    {pickerPath}
                  </Text>
                </View>
                <Pressable onPress={hidePicker} style={styles.iconButton}>
                  <ChevronDown
                    size={20}
                    color={t.mutedForeground}
                    strokeWidth={1.8}
                  />
                </Pressable>
              </View>

              <ScrollView
                style={styles.pickerList}
                showsVerticalScrollIndicator={false}
              >
                {pickerParent
                  ? (
                    <Pressable
                      onPress={() => void navigatePicker(pickerParent)}
                      style={styles.pickerItem}
                    >
                      <ChevronLeft size={16} color={t.mutedForeground} />
                      <Text
                        style={[
                          styles.pickerItemText,
                          { color: t.mutedForeground },
                        ]}
                      >
                        Up
                      </Text>
                    </Pressable>
                  )
                  : null}
                {pickerDirs.map((directory) => (
                  <Pressable
                    key={directory.path}
                    onPress={() => void navigatePicker(directory.path)}
                    style={styles.pickerItem}
                  >
                    <Folder
                      size={16}
                      color={t.mutedForeground}
                      strokeWidth={1.6}
                    />
                    <Text
                      numberOfLines={1}
                      style={[
                        styles.pickerItemText,
                        { color: t.foreground },
                      ]}
                    >
                      {directory.name}
                    </Text>
                  </Pressable>
                ))}
              </ScrollView>

              <Pressable
                accessibilityRole="button"
                onPress={() => {
                  void Haptics.notificationAsync(
                    Haptics.NotificationFeedbackType.Success,
                  );
                  hidePicker();
                  onNewSessionWithDir(pickerPath);
                }}
                style={[styles.selectButton, { borderColor: t.border }]}
              >
                <Check size={16} color={t.foreground} strokeWidth={2.4} />
                <Text
                  style={[styles.selectButtonText, { color: t.foreground }]}
                >
                  Use this directory
                </Text>
              </Pressable>
            </Animated.View>
          )
          : null}
      </View>
  );

  if (isSidebar) {
    return (
      <View
        testID="fold-threads-sidebar"
        style={[
          styles.sidebarContainer,
          {
            width: "100%",
            minWidth: sidebarWidth,
            backgroundColor: t.background,
            borderRightColor: t.hairline,
          },
        ]}
      >
        {drawerBody}
        {footer}
      </View>
    );
  }

  return (
    <AppBottomSheet
      visible={isOpen}
      onClose={closeDrawer}
      footer={footer}
      accessibilityLabel={modeTitle(activeMode)}
      testID="mobile-threads-sheet"
      // Threads + directory picker should fully unmount when closed.
      retainContent={false}
    >
      {drawerBody}
    </AppBottomSheet>
  );
}

const styles = StyleSheet.create({
  sidebarContainer: {
    flex: 1,
    height: "100%",
    borderRightWidth: StyleSheet.hairlineWidth,
    overflow: "hidden",
  },
  sidebarTopBar: {
    height: 56,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    paddingHorizontal: 10,
    position: "relative",
    zIndex: 30,
  },
  sidebarTopLeft: {
    flexDirection: "row",
    alignItems: "center",
    zIndex: 1,
  },
  sheetModeLabel: {
    fontSize: 15,
    fontWeight: "600",
    paddingLeft: 6,
  },
  searchPillCapsule: {
    position: "absolute",
    right: 10,
    height: 42,
    borderRadius: 21,
    borderWidth: StyleSheet.hairlineWidth,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "flex-end",
    overflow: "hidden",
    zIndex: 2,
  },
  pillIconBtn: {
    width: 42,
    height: 42,
    borderRadius: 21,
    overflow: "hidden",
    alignItems: "center",
    justifyContent: "center",
    position: "relative",
  },
  pillPressWash: {
    position: "absolute",
    width: 34,
    height: 34,
    borderRadius: 17,
  },
  searchPillInputRow: {
    flex: 1,
    height: "100%",
    flexDirection: "row",
    alignItems: "center",
    paddingLeft: 14,
    paddingRight: 4,
    gap: 8,
  },
  pillCloseBtn: {
    width: 34,
    height: 34,
    borderRadius: 17,
    alignItems: "center",
    justifyContent: "center",
  },
  content: {
    flex: 1,
    minHeight: 0,
    position: "relative",
  },
  list: {
    flex: 1,
  },
  listContent: {
    paddingHorizontal: 10,
    paddingTop: 6,
    paddingBottom: 20,
  },
  emptyText: {
    fontSize: 15,
    textAlign: "center",
    marginTop: 44,
  },
  sessionItem: {
    minHeight: 54,
    paddingHorizontal: 12,
    paddingVertical: 11,
    borderRadius: 12,
    marginBottom: 2,
    justifyContent: "center",
  },
  indentedRow: {
    marginLeft: 14,
  },
  sessionRow: {
    flexDirection: "row",
    alignItems: "flex-start",
    gap: 9,
  },
  statusDotSlot: {
    width: 8,
    height: 21,
    alignItems: "center",
    justifyContent: "center",
    flexShrink: 0,
  },
  sessionCopy: {
    flex: 1,
    minWidth: 0,
  },
  botAvatar: {
    width: 32,
    height: 32,
    marginTop: 1,
    borderRadius: 16,
    borderWidth: StyleSheet.hairlineWidth,
    alignItems: "center",
    justifyContent: "center",
  },
  swipeSessionItem: {
    marginBottom: 0,
  },
  swipeContainer: {
    marginBottom: 2,
    borderRadius: 12,
    overflow: "hidden",
  },
  projectSwipeContainer: {
    borderRadius: 12,
    overflow: "hidden",
  },
  swipeActionGroup: {
    flexDirection: "row",
    height: "100%",
  },
  swipeAction: {
    width: 78,
    height: "100%",
    alignItems: "center",
    justifyContent: "center",
    gap: 4,
  },
  swipeActionLabel: {
    color: colors.onAccent,
    fontSize: 11,
    fontWeight: "700",
  },
  sessionTitleRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  sessionTitle: {
    flex: 1,
    minWidth: 0,
    fontSize: 15.5,
    fontWeight: "600",
    lineHeight: 21,
  },
  sessionMeta: {
    marginTop: 3,
    flexDirection: "row",
    alignItems: "center",
    gap: 7,
  },
  sessionTime: {
    fontSize: 12.5,
    fontVariant: ["tabular-nums"],
  },
  sessionModel: {
    flex: 1,
    fontSize: 13,
    lineHeight: 18,
  },
  changeStat: {
    fontSize: 12,
    fontWeight: "700",
  },
  statusDot: {
    width: 8,
    height: 8,
    borderRadius: 4,
  },
  hiveSectionHeader: {
    fontSize: 11,
    fontWeight: "600",
    textTransform: "uppercase",
    letterSpacing: 0.45,
    paddingHorizontal: 12,
    paddingTop: 12,
    paddingBottom: 4,
  },
  workerAvatar: {
    width: 30,
    height: 30,
    borderRadius: 15,
    borderWidth: StyleSheet.hairlineWidth,
    alignItems: "center",
    justifyContent: "center",
  },
  workerAvatarText: {
    fontSize: 12,
    fontWeight: "700",
  },
  dirHeader: {
    minHeight: 50,
    flexDirection: "row",
    alignItems: "center",
    paddingLeft: 4,
    paddingRight: 4,
  },
  dirToggle: {
    minHeight: 46,
    flex: 1,
    minWidth: 0,
    flexDirection: "row",
    alignItems: "center",
    gap: 9,
    paddingHorizontal: 8,
  },
  dirName: {
    flex: 1,
    minWidth: 0,
    fontSize: 15.5,
    fontWeight: "700",
  },
  dirBranchBadge: {
    maxWidth: 88,
    fontSize: 11,
    fontWeight: "600",
    paddingHorizontal: 6,
    paddingVertical: 1.5,
    borderRadius: 6,
    borderWidth: StyleSheet.hairlineWidth,
  },
  dayHeader: {
    minHeight: 42,
    marginTop: 6,
    paddingHorizontal: 10,
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  dayLabel: {
    fontSize: 13.5,
    fontWeight: "700",
  },
  projectAddButton: {
    width: 42,
    height: 42,
    alignItems: "center",
    justifyContent: "center",
  },
  searchInput: {
    flex: 1,
    minWidth: 0,
    fontSize: 15,
    paddingVertical: 0,
  },
  searchEmptyWrap: {
    paddingVertical: 32,
    alignItems: "center",
  },
  searchHitRow: {
    paddingHorizontal: 12,
    paddingVertical: 11,
    borderRadius: 12,
    borderWidth: StyleSheet.hairlineWidth,
    marginBottom: 6,
    gap: 4,
  },
  searchHitHeader: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
  },
  searchHitSnippet: {
    fontSize: 13,
    lineHeight: 18,
  },
  archiveToggle: {
    minHeight: 50,
    marginTop: 14,
    paddingHorizontal: 10,
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
  },
  archiveIcon: {
    width: 34,
    height: 34,
    borderRadius: 10,
    alignItems: "center",
    justifyContent: "center",
  },
  archiveLabel: {
    fontSize: 14.5,
    fontWeight: "600",
  },
  archiveCount: {
    fontSize: 12.5,
    fontWeight: "600",
  },
  archiveMessage: {
    paddingVertical: 6,
  },
  archiveEmptyText: {
    paddingVertical: 18,
    textAlign: "center",
    fontSize: 13.5,
  },
  bottomBar: {
    minHeight: 58,
    borderTopWidth: StyleSheet.hairlineWidth,
    paddingHorizontal: 10,
    flexDirection: "row",
    alignItems: "center",
    gap: 4,
  },
  iconButton: {
    width: 44,
    height: 44,
    alignItems: "center",
    justifyContent: "center",
  },
  statusIcon: {
    width: 34,
    height: 44,
    alignItems: "center",
    justifyContent: "center",
  },
  spacer: {
    flex: 1,
  },
  picker: {
    position: "absolute",
    left: 0,
    right: 0,
    bottom: 0,
    zIndex: 8,
    borderTopWidth: StyleSheet.hairlineWidth,
    borderTopLeftRadius: 20,
    borderTopRightRadius: 20,
    overflow: "hidden",
    paddingBottom: 10,
  },
  pickerHeader: {
    minHeight: 64,
    paddingLeft: 18,
    paddingRight: 8,
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
  },
  pickerHeadingCopy: {
    flex: 1,
    minWidth: 0,
  },
  pickerTitle: {
    fontSize: 16,
    fontWeight: "700",
  },
  pickerPath: {
    marginTop: 3,
    fontSize: 11,
  },
  pickerList: {
    flex: 1,
    paddingHorizontal: 12,
  },
  pickerItem: {
    minHeight: 44,
    paddingHorizontal: 8,
    flexDirection: "row",
    alignItems: "center",
    gap: 9,
  },
  pickerItemText: {
    flex: 1,
    fontSize: 13,
  },
  selectButton: {
    minHeight: 46,
    marginHorizontal: 16,
    marginTop: 8,
    borderRadius: 14,
    borderWidth: StyleSheet.hairlineWidth,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "center",
    gap: 8,
  },
  selectButtonText: {
    fontSize: 13,
    fontWeight: "700",
  },
});
