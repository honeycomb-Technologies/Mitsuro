import { Pressable, StyleSheet, Text, View } from "react-native";
import {
  MessagesSquare,
  PanelLeftOpen,
  Toolbox,
} from "lucide-react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import type { SessionType } from "@mitsuro/api";

import { useThemeContext } from "../../hooks/useTheme";
import * as Haptics from "../../platform/haptics";
import { AdaptiveMaterial } from "../ui/AdaptiveMaterial";

interface MobileAppHeaderProps {
  mode?: SessionType;
  title?: string | null;
  onModeChange?: (mode: SessionType) => void;
  onOpenThreads: () => void;
  onOpenToolbox: () => void;
  onTitlePress?: () => void;
  onHeightChange?: (height: number) => void;
  /** Unfolded Fold desktop-mix mode: left pill toggles docked sidebar, right pill hides when right toolbar owns workbench. */
  foldExpanded?: boolean;
  sidebarOpen?: boolean;
  omitTopInset?: boolean;
}

export function MobileAppHeader({
  title,
  onOpenThreads,
  onOpenToolbox,
  onTitlePress,
  onHeightChange,
  foldExpanded = false,
  sidebarOpen = false,
  omitTopInset = false,
}: MobileAppHeaderProps) {
  const { theme } = useThemeContext();
  const insets = useSafeAreaInsets();
  const t = theme.colors;
  const visibleTitle = title?.trim() ?? "";
  const topInset = omitTopInset ? 0 : insets.top;

  const impact = () => {
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
  };

  return (
    <View
      style={[styles.root, { paddingTop: topInset }]}
      onLayout={(event) =>
        onHeightChange?.(
          Math.max(0, Math.ceil(event.nativeEvent.layout.height) - topInset),
        )}
    >
      {topInset > 0
        ? (
          <View
            pointerEvents="none"
            style={[
              styles.statusBarFill,
              { height: topInset, backgroundColor: t.background },
            ]}
          />
        )
        : null}
      <View style={styles.header}>
        {foldExpanded && sidebarOpen ? (
          <View style={styles.headerSpacer} />
        ) : (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Open threads"
            onPress={() => {
              impact();
              onOpenThreads();
            }}
            style={[
              styles.headerButton,
              {
                borderColor: t.glass.border,
              },
            ]}
          >
            <AdaptiveMaterial borderRadius={22} tone="regular" />
            {foldExpanded ? (
              <PanelLeftOpen size={20} color={t.foreground} strokeWidth={1.9} />
            ) : (
              <MessagesSquare
                size={20}
                color={t.foreground}
                strokeWidth={1.9}
              />
            )}
          </Pressable>
        )}

        <View style={styles.centerStack}>
          {visibleTitle ? (
            <Pressable
              disabled={!onTitlePress}
              accessibilityRole={onTitlePress ? "button" : undefined}
              accessibilityLabel={onTitlePress ? "Rename thread" : undefined}
              onPress={onTitlePress}
              style={[
                styles.titleTag,
                {
                  borderColor: t.glass.border,
                },
              ]}
            >
              <AdaptiveMaterial borderRadius={22} tone="regular" />
              <Text
                numberOfLines={1}
                style={[styles.titleText, { color: t.foreground }]}
              >
                {visibleTitle}
              </Text>
            </Pressable>
          ) : null}
        </View>

        {foldExpanded ? (
          <View style={styles.headerSpacer} />
        ) : (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Open toolbox"
            onPress={() => {
              impact();
              onOpenToolbox();
            }}
            style={[
              styles.headerButton,
              {
                borderColor: t.glass.border,
              },
            ]}
          >
            <AdaptiveMaterial borderRadius={22} tone="regular" />
            <Toolbox
              size={20}
              color={t.foreground}
              strokeWidth={1.9}
            />
          </Pressable>
        )}
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  root: {
    paddingHorizontal: 14,
    zIndex: 40,
    overflow: "visible",
  },
  statusBarFill: {
    position: "absolute",
    top: 0,
    left: 0,
    right: 0,
  },
  header: {
    minHeight: 48,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 10,
    paddingTop: 4,
    paddingBottom: 6,
    overflow: "visible",
  },
  headerButton: {
    position: "relative",
    width: 44,
    height: 44,
    borderRadius: 22,
    borderWidth: StyleSheet.hairlineWidth,
    overflow: "hidden",
    alignItems: "center",
    justifyContent: "center",
  },
  headerSpacer: {
    width: 44,
    height: 44,
  },
  centerStack: {
    flex: 1,
    minWidth: 0,
    alignItems: "center",
    justifyContent: "center",
    overflow: "visible",
  },
  titleTag: {
    position: "relative",
    flexShrink: 1,
    maxWidth: "100%",
    height: 44,
    borderRadius: 22,
    borderWidth: StyleSheet.hairlineWidth,
    overflow: "hidden",
    paddingHorizontal: 18,
    justifyContent: "center",
    alignItems: "center",
    zIndex: 41,
  },
  titleText: {
    fontSize: 15,
    fontWeight: "600",
    lineHeight: 20,
    letterSpacing: -0.15,
    textAlign: "center",
  },
});
