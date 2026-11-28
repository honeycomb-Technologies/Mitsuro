import { memo, useCallback, useEffect, useState } from "react";
import {
  Platform,
  Pressable,
  StyleSheet,
  View,
} from "react-native";
import {
  Cable,
  CalendarClock,
  FileCode2,
  Globe2,
  Layers,
  TerminalSquare,
  X,
  type LucideIcon,
} from "lucide-react-native";
import type { SessionType } from "@mitsuro/api";

import { useThemeContext } from "../hooks/useTheme";
import { useBreakpoint } from "../hooks/useBreakpoint";
import * as Haptics from "../platform/haptics";
import { AppBottomSheet } from "./sheets/AppBottomSheet";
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

const TOOL_TABS: Record<SessionType, ToolTab[]> = {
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

interface ToolboxPanelProps {
  visible: boolean;
  onClose: () => void;
  activeTab: number;
  onTabChange: (tab: number) => void;
  sessionType: SessionType;
  projectDirectory?: string | null;
  onOpenSettings?: () => void;
  onOpenHiveRun?: (sessionId: string) => void;
  onOpenProject?: (projectDir: string, targetBranch?: string | null) => void;
  /**
   * `dock` is the wide-web rail. `overlay` is the shared mobile bottom drawer.
   */
  variant?: "dock" | "overlay";
}

export const ToolboxPanel = memo(function ToolboxPanel({
  visible,
  onClose,
  activeTab,
  onTabChange,
  sessionType,
  projectDirectory,
  onOpenSettings,
  onOpenHiveRun,
  variant,
}: ToolboxPanelProps) {
  const { theme } = useThemeContext();
  const { isDesktop } = useBreakpoint();
  const t = theme.colors;
  const mode = variant ?? (isDesktop ? "dock" : "overlay");
  const isDock = mode === "dock";
  const tabs = TOOL_TABS[sessionType];
  const showTabRail = true;
  // Mount stateful WebView / Terminal tabs lazily on first visit, and keep
  // pure list tabs mounted ONLY while visible + active.
  const [browserVisited, setBrowserVisited] = useState(false);
  const [terminalVisited, setTerminalVisited] = useState(false);

  useEffect(() => {
    if (!visible || sessionType !== "code") return;
    if (activeTab === 0 && !browserVisited) setBrowserVisited(true);
    if (activeTab === 1 && !terminalVisited) setTerminalVisited(true);
  }, [activeTab, browserVisited, sessionType, terminalVisited, visible]);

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

  if (isDock && !visible) {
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

  const header = (
    <View style={[styles.header, { borderBottomColor: t.border }]}>
      {tabRail}
      <Pressable
        onPress={handleClose}
        accessibilityRole="button"
        accessibilityLabel="Close toolbox"
        style={styles.closeBtn}
      >
        <X size={18} color={t.mutedForeground} strokeWidth={1.8} />
      </Pressable>
    </View>
  );

  const drawerDock = (
    <View style={[styles.drawerDock, { borderTopColor: t.border }]}>
      {tabRail}
    </View>
  );

  let body;
  if (sessionType === "code") {
    // Keep browser/terminal warm after first visit so tab switches only hide
    // them, while pure list tabs mount only while visible and selected.
    body = (
      <View style={styles.body}>
        {browserVisited ? (
          <View style={[styles.tabContent, activeTab !== 0 && styles.hidden]}>
            <ToolboxBrowser visible={visible && activeTab === 0} />
          </View>
        ) : null}
        {terminalVisited ? (
          <View style={[styles.tabContent, activeTab !== 1 && styles.hidden]}>
            <ToolboxTerminal visible={visible && activeTab === 1} />
          </View>
        ) : null}
        {visible && activeTab === 2 ? (
          <View style={styles.tabContent}>
            <ToolboxChanges
              visible
              projectDirectory={projectDirectory}
            />
          </View>
        ) : null}
        {visible && activeTab === 3 ? (
          <View style={styles.tabContent}>
            <ToolboxSchedules
              visible
              projectDirectory={projectDirectory}
              onOpenSession={onOpenHiveRun}
            />
          </View>
        ) : null}
        {visible && activeTab === 4 ? (
          <View style={styles.tabContent}>
            <ArtifactsContent visible />
          </View>
        ) : null}
        {visible && activeTab === 5 ? (
          <View style={styles.tabContent}>
            <ToolboxConnections
              visible
              onOpenSettings={onOpenSettings}
            />
          </View>
        ) : null}
      </View>
    );
  } else {
    body = (
      <View style={styles.body}>
        {visible && activeTab === 0 ? (
          <View style={styles.tabContent}>
            <ArtifactsContent visible />
          </View>
        ) : null}
        {visible && activeTab === 1 ? (
          <View style={styles.tabContent}>
            <ToolboxSchedules
              visible
              projectDirectory={projectDirectory}
              onOpenSession={onOpenHiveRun}
            />
          </View>
        ) : null}
        {visible && activeTab === 2 ? (
          <View style={styles.tabContent}>
            <ToolboxConnections
              visible
              onOpenSettings={onOpenSettings}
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
        style={[
          styles.dockPanel,
          { borderLeftColor: t.border, backgroundColor: t.background },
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
      // Code toolbox hosts browser/terminal: mount once, then keep warm.
      retainContent={sessionType === 'code'}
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
  hidden:
    Platform.OS === "web"
      ? ({ display: "none" } as const)
      : { opacity: 0, pointerEvents: "none" as const },
});
