import { Pressable, StyleSheet, Text, View } from "react-native";
import { MessagesSquare, Toolbox } from "lucide-react-native";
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
}

export function MobileAppHeader({
  title,
  onOpenThreads,
  onOpenToolbox,
  onTitlePress,
  onHeightChange,
}: MobileAppHeaderProps) {
  const { theme } = useThemeContext();
  const insets = useSafeAreaInsets();
  const t = theme.colors;
  const visibleTitle = title?.trim() ?? "";
  const topInset = insets.top;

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
          <AdaptiveMaterial borderRadius={12} tone="regular" />
          <MessagesSquare
            size={19}
            color={t.thinking}
            strokeWidth={1.9}
          />
        </Pressable>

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
              <AdaptiveMaterial borderRadius={12} tone="regular" />
              <Text
                numberOfLines={1}
                style={[styles.titleText, { color: t.foreground }]}
              >
                {visibleTitle}
              </Text>
            </Pressable>
          ) : null}
        </View>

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
          <AdaptiveMaterial borderRadius={12} tone="regular" />
          <Toolbox
            size={19}
            color={t.thinking}
            strokeWidth={1.9}
          />
        </Pressable>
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
    width: 40,
    height: 40,
    borderRadius: 12,
    borderWidth: StyleSheet.hairlineWidth,
    overflow: "hidden",
    alignItems: "center",
    justifyContent: "center",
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
    height: 40,
    borderRadius: 12,
    borderWidth: StyleSheet.hairlineWidth,
    overflow: "hidden",
    paddingHorizontal: 14,
    justifyContent: "center",
    alignItems: "center",
    zIndex: 41,
  },
  titleText: {
    fontSize: 14,
    fontWeight: "700",
    lineHeight: 18,
    letterSpacing: -0.1,
    textAlign: "center",
  },
});
