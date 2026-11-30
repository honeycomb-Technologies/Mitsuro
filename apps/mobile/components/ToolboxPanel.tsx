import { memo, useCallback, useEffect, useState } from "react";
import {
  Platform,
  Pressable,
  StyleSheet,
  Text,
  View,
} from "react-native";
import {
  Cable,
  CalendarClock,
  FileCode2,
  Globe2,
  Layers,
  Settings,
  TerminalSquare,
  X,
  type LucideIcon,
} from "lucide-react-native";
import type { SessionType } from "@mitsuro/api";

import { useThemeContext } from "../hooks/useTheme";
import { useBreakpoint } from "../hooks/useBreakpoint";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import * as Haptics from "../platform/haptics";
import { AppBottomSheet } from "./sheets/AppBottomSheet";
import { AdaptiveMaterial } from "./ui/AdaptiveMaterial";
import { ToolboxTerminal } from "./toolbox/ToolboxTerminal";
import { ToolboxBrowser } from "./toolbox/ToolboxBrowser";
import { ToolboxChanges } from "./toolbox/ToolboxChanges";
import { ToolboxConnections } from "./toolbox/ToolboxConnections";
import { ToolboxSchedules } from "./toolbox/ToolboxSchedules";
import { ArtifactsContent } from "./artifacts/ArtifactsContent";

interface ToolTab {
  label: string;
  icon: LucideIcon;
}

export const TOOL_TABS: Record<SessionType, ToolTab[]> = {
  chat: [
    { label: "Artifacts", icon: Layers },
    { label: "Schedules", icon: CalendarClock },
    { label: "Connections", icon: Cable },
  ],
  code: [
    { label: "Browser", icon: Globe2 },
    { label: "Terminal", icon: TerminalSquare },
    { label: "Changes", icon: FileCode2 },
    { label: "Schedules", icon: CalendarClock },
    { label: "Artifacts", icon: Layers },
    { label: "Connections", icon: Cable },
  ],
  hive: [
    { label: "Artifacts", icon: Layers },
    { label: "Schedules", icon: CalendarClock },
    { label: "Connections", icon: Cable },
  ],
};

interface ToolboxRightToolbarProps {
  sessionType: SessionType;
  activeTab: number;
  workbenchOpen: boolean;
  onSelectTab: (tab: number) => void;
  onOpenSettings?: () => void;
}

/**
 * Unfolded Fold / tablet vertical Liquid Glass activity rail anchored on the
 * right edge. Tapping a tool opens the docked Right Workbench to that tab;
 * tapping the active open tool collapses the workbench cleanly.
 */
export const ToolboxRightToolbar = memo(function ToolboxRightToolbar({
  sessionType,
  activeTab,
  workbenchOpen,
  onSelectTab,
  onOpenSettings,
}: ToolboxRightToolbarProps) {
  const { theme } = useThemeContext();
  const insets = useSafeAreaInsets();
  const t = theme.colors;
  const isDark = theme.scheme === "dark";
  const tabs = TOOL_TABS[sessionType];
  const bottomOffset = Math.max(insets.bottom + 16, 28);

  return (
    <View
      accessibilityRole="tablist"
      style={[
        styles.rightToolbar,
        {
          backgroundColor: t.glass.background,
          borderLeftColor: isDark
            ? "rgba(154, 130, 165, 0.18)"
            : "rgba(0, 0, 0, 0.10)",
        },
      ]}
    >
      <View
        style={[
          styles.rightToolbarCapsule,
          {
            backgroundColor:
              Platform.OS === "ios" ? "transparent" : t.glass.backgroundElevated,
            borderColor: isDark
              ? "rgba(154, 130, 165, 0.20)"
              : "rgba(255, 255, 255, 0.55)",
            borderTopColor: isDark
              ? "rgba(232, 229, 234, 0.14)"
              : "rgba(255, 255, 255, 0.78)",
          },
        ]}
      >
        {Platform.OS === "ios" ? (
          <AdaptiveMaterial tone="elevated" borderRadius={18} />
        ) : null}
        {tabs.map((tab, index) => {
          const Icon = tab.icon;
          const active = workbenchOpen && index === activeTab;
          return (
            <Pressable
              key={tab.label}
              accessibilityRole="tab"
              accessibilityLabel={tab.label}
              accessibilityState={{ selected: active }}
              onPress={() => {
                void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
                onSelectTab(index);
              }}
              style={({ pressed }) => [
                styles.rightToolbarBtn,
                active && {
                  backgroundColor: t.pressWash,
                },
                pressed && !active && {
                  backgroundColor: t.glass.backgroundPressed,
                },
              ]}
            >
              <Icon
                size={21}
                color={active ? t.foreground : t.mutedForeground}
                strokeWidth={active ? 2.1 : 1.8}
              />
            </Pressable>
          );
        })}
      </View>

      {onOpenSettings ? (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel="Open settings"
          onPress={() => {
            void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
            onOpenSettings();
          }}
          style={({ pressed }) => [
            styles.rightToolbarSettingsBtn,
            {
              bottom: bottomOffset,
              backgroundColor:
                Platform.OS === "ios"
                  ? "transparent"
                  : pressed
                  ? t.glass.backgroundPressed
                  : t.glass.backgroundElevated,
              borderColor: isDark
                ? "rgba(154, 130, 165, 0.20)"
                : "rgba(0, 0, 0, 0.10)",
            },
          ]}
        >
          {Platform.OS === "ios" ? (
            <AdaptiveMaterial tone="elevated" borderRadius={14} interactive />
          ) : null}
          <Settings size={22} color={t.mutedForeground} strokeWidth={1.9} />
        </Pressable>
      ) : null}
    </View>
  );
});

interface ToolboxPanelProps {
  visible: boolean;
  onClose: () => void;
  activeTab: number;
  onTabChange: (tab: number) => void;
  sessionType: SessionType;
  projectDirectory?: string | null;
  activeModel?: string | null;
  onOpenSettings?: () => void;
  onOpenHiveRun?: (sessionId: string) => void;
  onOpenProject?: (projectDir: string, targetBranch?: string | null) => void;
  /**
   * `dock` is the wide/Fold right-hand workbench. `overlay` is the compact mobile bottom drawer.
   */
  variant?: "dock" | "overlay";
  /** Custom docked panel width (used on unfolded Fold screens). */
  dockWidth?: number;
  /** Hide the top tab rail when ToolboxRightToolbar owns tab switching. */
  hideTabRail?: boolean;
}

export const ToolboxPanel = memo(function ToolboxPanel({
  visible,
  onClose,
  activeTab,
  onTabChange,
  sessionType,
  projectDirectory,
  activeModel,
  onOpenSettings,
  onOpenHiveRun,
  onOpenProject,
  variant,
  dockWidth,
  hideTabRail = false,
}: ToolboxPanelProps) {
  const { theme } = useThemeContext();
  const { isDesktop } = useBreakpoint();
  const insets = useSafeAreaInsets();
  const t = theme.colors;
  const isDark = theme.scheme === "dark";
  const mode = variant ?? (isDesktop ? "dock" : "overlay");
  const isDock = mode === "dock";
  const tabs = TOOL_TABS[sessionType];
  const activeTabMeta = tabs[activeTab] ?? tabs[0];
  const showTabRail = !hideTabRail;
  // Mount stateful WebView / Terminal tabs lazily on first visit, and tear
  // them down cleanly when the overlay sheet closes so hidden tabs never
  // retain idle views or GL buffers.
  const [browserVisited, setBrowserVisited] = useState(
    () => visible && sessionType === "code" && activeTab === 0,
  );
  const [terminalVisited, setTerminalVisited] = useState(
    () => visible && sessionType === "code" && activeTab === 1,
  );

  useEffect(() => {
    if (!visible) {
      if (!isDock) {
        setBrowserVisited(false);
        setTerminalVisited(false);
      }
      return;
    }
    if (sessionType !== "code") return;
    if (activeTab === 0 && !browserVisited) setBrowserVisited(true);
    if (activeTab === 1 && !terminalVisited) setTerminalVisited(true);
  }, [activeTab, browserVisited, isDock, sessionType, terminalVisited, visible]);

  useEffect(() => {
    if (activeTab >= tabs.length) {
      onTabChange(0);
    }
  }, [activeTab, onTabChange, tabs.length]);

  const handleClose = useCallback(() => {
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    onClose();
  }, [onClose]);

  const handleTabChange = useCallback(
    (index: number) => {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
      onTabChange(index);
    },
    [onTabChange],
  );

  // Docked Fold workbench stays mounted during its parent's 165ms close slide
  // (desktop dock unmounts conditionally at the call site).
  if (isDock && !hideTabRail && !visible) {
    return null;
  }

  const tabRail = showTabRail ? (
    <View
      accessibilityRole="tablist"
      style={[
        styles.tabRail,
        {
          backgroundColor: t.glass.background,
          borderColor: t.glass.border,
        },
      ]}
    >
      {tabs.map((tab, index) => {
        const Icon = tab.icon;
        const active = index === activeTab;
        return (
          <Pressable
            key={tab.label}
            accessibilityRole="tab"
            accessibilityLabel={tab.label}
            accessibilityState={{ selected: active }}
            onPress={() => handleTabChange(index)}
            style={[
              styles.tabButton,
              active && {
                backgroundColor: `${t.pulse}24`,
                borderWidth: StyleSheet.hairlineWidth,
                borderColor: `${t.pulse}48`,
              },
            ]}
          >
            <Icon
              size={18}
              color={active ? t.pulse : t.mutedForeground}
              strokeWidth={active ? 2.15 : 1.8}
            />
          </Pressable>
        );
      })}
    </View>
  ) : null;

  const ActiveTabIcon = activeTabMeta?.icon ?? Layers;
  const header = (
    <View
      style={[
        styles.header,
        !showTabRail && styles.headerCompact,
        {
          borderBottomColor: t.border,
          backgroundColor: isDock
            ? t.glass.backgroundElevated
            : t.glass.background,
        },
      ]}
    >
      {showTabRail ? (
        tabRail
      ) : (
        <View style={styles.dockTitleRow}>
          <ActiveTabIcon size={18} color={t.pulse} strokeWidth={2.05} />
          <Text style={[styles.dockTitleText, { color: t.foreground }]}>
            {activeTabMeta?.label ?? "Workbench"}
          </Text>
        </View>
      )}
      <Pressable
        onPress={handleClose}
        accessibilityRole="button"
        accessibilityLabel="Close toolbox"
        style={styles.closeBtn}
      >
        <X size={20} color={t.mutedForeground} strokeWidth={1.9} />
      </Pressable>
    </View>
  );

  const drawerDock = (
    <View style={[styles.drawerDock, { borderTopColor: t.border }]}>
      {tabRail}
    </View>
  );

  const renderTabBody = isDock || visible;
  let body;
  if (sessionType === "code") {
    // Keep browser/terminal warm after first visit so tab switches only hide
    // them, while pure list tabs mount only while visible and selected.
    body = (
      <View style={styles.body}>
        {browserVisited ? (
          <View style={[styles.tabContent, activeTab !== 0 && styles.hidden]}>
            <ToolboxBrowser visible={renderTabBody && activeTab === 0} />
          </View>
        ) : null}
        {terminalVisited ? (
          <View style={[styles.tabContent, activeTab !== 1 && styles.hidden]}>
            <ToolboxTerminal visible={visible && activeTab === 1} />
          </View>
        ) : null}
        {renderTabBody && activeTab === 2 ? (
          <View style={styles.tabContent}>
            <ToolboxChanges
              visible
              projectDirectory={projectDirectory}
              activeModel={activeModel}
              onChangeProjectDirectory={onOpenProject}
              hideTitle={isDock && hideTabRail}
            />
          </View>
        ) : null}
        {renderTabBody && activeTab === 3 ? (
          <View style={styles.tabContent}>
            <ToolboxSchedules
              visible
              projectDirectory={projectDirectory}
              onOpenSession={onOpenHiveRun}
              hideTitle={isDock && hideTabRail}
            />
          </View>
        ) : null}
        {renderTabBody && activeTab === 4 ? (
          <View style={styles.tabContent}>
            <ArtifactsContent visible hideTitle={isDock && hideTabRail} />
          </View>
        ) : null}
        {renderTabBody && activeTab === 5 ? (
          <View style={styles.tabContent}>
            <ToolboxConnections
              visible
              onOpenSettings={onOpenSettings}
              hideTitle={isDock && hideTabRail}
            />
          </View>
        ) : null}
      </View>
    );
  } else {
    body = (
      <View style={styles.body}>
        {renderTabBody && activeTab === 0 ? (
          <View style={styles.tabContent}>
            <ArtifactsContent visible hideTitle={isDock && hideTabRail} />
          </View>
        ) : null}
        {renderTabBody && activeTab === 1 ? (
          <View style={styles.tabContent}>
            <ToolboxSchedules
              visible
              projectDirectory={projectDirectory}
              onOpenSession={onOpenHiveRun}
              hideTitle={isDock && hideTabRail}
            />
          </View>
        ) : null}
        {renderTabBody && activeTab === 2 ? (
          <View style={styles.tabContent}>
            <ToolboxConnections
              visible
              onOpenSettings={onOpenSettings}
              hideTitle={isDock && hideTabRail}
            />
          </View>
        ) : null}
      </View>
    );
  }

  const content = (
    <View style={styles.surface}>
      {isDock ? header : null}
      {body}
    </View>
  );

  if (isDock) {
    return (
      <View
        testID="fold-workbench-dock"
        style={[
          dockWidth != null
            ? [styles.dockPanel, { width: dockWidth, flexBasis: dockWidth }]
            : styles.dockPanelFill,
          {
            borderLeftColor: isDark
              ? "rgba(154, 130, 165, 0.20)"
              : "rgba(0, 0, 0, 0.12)",
            backgroundColor: t.glass.background,
            paddingBottom: Math.max(insets.bottom + 8, 16),
          },
        ]}
      >
        {content}
      </View>
    );
  }

  return (
    <AppBottomSheet
      visible={visible}
      onClose={handleClose}
      footer={showTabRail ? drawerDock : undefined}
      accessibilityLabel={`${sessionType} toolbox`}
      testID="mobile-toolbox-sheet"
      // Unmount overlay content on close so hidden Browser/Terminal chrome does
      // not accumulate native views when returning to chat.
      retainContent={false}
    >
      {content}
    </AppBottomSheet>
  );
});

const styles = StyleSheet.create({
  dockPanel: {
    width: 360,
    flexGrow: 0,
    flexShrink: 0,
    flexBasis: 360,
    alignSelf: "stretch",
    flexDirection: "column",
    overflow: "hidden",
    borderLeftWidth: StyleSheet.hairlineWidth,
  },
  dockPanelFill: {
    flex: 1,
    width: "100%",
    height: "100%",
    minWidth: 240,
    flexDirection: "column",
    overflow: "hidden",
    borderLeftWidth: StyleSheet.hairlineWidth,
  },
  surface: {
    flex: 1,
    minHeight: 0,
  },
  header: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "center",
    paddingHorizontal: 10,
    paddingVertical: 8,
    borderBottomWidth: StyleSheet.hairlineWidth,
    gap: 10,
  },
  headerCompact: {
    minHeight: 48,
    justifyContent: "flex-start",
    paddingLeft: 14,
    paddingRight: 48,
  },
  dockTitleRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  dockTitleText: {
    fontSize: 15.5,
    fontWeight: "700",
    letterSpacing: -0.1,
  },
  rightToolbar: {
    width: 62,
    flexShrink: 0,
    flexGrow: 0,
    alignItems: "center",
    justifyContent: "center",
    paddingHorizontal: 6,
    borderLeftWidth: StyleSheet.hairlineWidth,
    zIndex: 35,
  },
  rightToolbarCapsule: {
    width: 50,
    borderRadius: 18,
    overflow: "hidden",
    borderWidth: StyleSheet.hairlineWidth,
    borderTopWidth: 1,
    paddingVertical: 6,
    alignItems: "center",
    gap: 6,
  },
  rightToolbarBtn: {
    width: 44,
    height: 44,
    borderRadius: 13,
    alignItems: "center",
    justifyContent: "center",
  },
  rightToolbarSettingsBtn: {
    position: "absolute",
    bottom: 16,
    width: 46,
    height: 46,
    borderRadius: 14,
    overflow: "hidden",
    borderWidth: StyleSheet.hairlineWidth,
    alignItems: "center",
    justifyContent: "center",
  },
  drawerDock: {
    minHeight: 58,
    borderTopWidth: StyleSheet.hairlineWidth,
    paddingHorizontal: 12,
    alignItems: "center",
    justifyContent: "center",
  },
  tabRail: {
    flexDirection: "row",
    alignItems: "center",
    borderRadius: 12,
    borderWidth: StyleSheet.hairlineWidth,
    padding: 2,
    gap: 2,
  },
  tabButton: {
    width: 44,
    minHeight: 36,
    borderRadius: 10,
    alignItems: "center",
    justifyContent: "center",
  },
  closeBtn: {
    position: "absolute",
    right: 10,
    width: 44,
    height: 44,
    alignItems: "center",
    justifyContent: "center",
  },
  body: {
    flex: 1,
    minHeight: 0,
  },
  tabContent: {
    ...StyleSheet.absoluteFillObject,
  },
  hidden: {
    display: "none",
  },
});
