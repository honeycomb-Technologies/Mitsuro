import { memo, type ReactNode } from "react";
import {
  Pressable,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import { ArrowLeft, Search, X } from "lucide-react-native";
import { useThemeContext } from "../../../hooks/useTheme";
import * as Haptics from "../../../platform/haptics";
import { AdaptiveMaterial } from "../AdaptiveMaterial";

export interface NavHeaderProps {
  title?: string;
  onBack?: () => void;
  backLabel?: string;
  rightAction?: ReactNode;
  /** Optional X-style pill search bar in place of title (used on root Settings). */
  searchValue?: string;
  onSearchChange?: (text: string) => void;
  searchPlaceholder?: string;
}

/**
 * Floating Liquid Glass circular navigation chrome paired with a clean
 * cardless page title or borderless search pill.
 */
export const NavHeader = memo(function NavHeader({
  title,
  onBack,
  backLabel = "Back",
  rightAction,
  searchValue,
  onSearchChange,
  searchPlaceholder = "Search settings",
}: NavHeaderProps) {
  const { theme } = useThemeContext();
  const t = theme.colors;
  const isSearchMode = typeof onSearchChange === "function";

  return (
    <View style={styles.root}>
      {onBack ? (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={backLabel}
          hitSlop={8}
          onPress={() => {
            void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
            onBack();
          }}
          style={({ pressed }) => [
            styles.circleBtn,
            { borderColor: t.glass.border },
            pressed && styles.pressed,
          ]}
        >
          <AdaptiveMaterial borderRadius={20} tone="regular" />
          <ArrowLeft size={19} color={t.foreground} strokeWidth={2} />
        </Pressable>
      ) : null}

      {isSearchMode ? (
        <View
          style={[styles.searchPill, { backgroundColor: t.inputSurface }]}
        >
          <Search size={17} color={t.mutedForeground} strokeWidth={1.9} />
          <TextInput
            accessibilityLabel={searchPlaceholder}
            value={searchValue ?? ""}
            onChangeText={onSearchChange}
            placeholder={searchPlaceholder}
            placeholderTextColor={t.mutedForeground}
            returnKeyType="search"
            autoCapitalize="none"
            autoCorrect={false}
            style={[styles.searchInput, { color: t.foreground }]}
          />
          {searchValue ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Clear search"
              hitSlop={8}
              onPress={() => onSearchChange("")}
              style={styles.clearBtn}
            >
              <X size={15} color={t.mutedForeground} strokeWidth={2} />
            </Pressable>
          ) : null}
        </View>
      ) : (
        <Text
          numberOfLines={1}
          style={[styles.title, { color: t.foreground }]}
        >
          {title ?? ""}
        </Text>
      )}

      {rightAction ? <View style={styles.rightSlot}>{rightAction}</View> : null}
    </View>
  );
});

export const GlassCircleIconButton = memo(function GlassCircleIconButton({
  accessibilityLabel,
  onPress,
  disabled = false,
  children,
}: {
  accessibilityLabel: string;
  onPress: () => void;
  disabled?: boolean;
  children: ReactNode;
}) {
  const { theme } = useThemeContext();
  const t = theme.colors;
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={accessibilityLabel}
      disabled={disabled}
      hitSlop={8}
      onPress={() => {
        void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
        onPress();
      }}
      style={({ pressed }) => [
        styles.circleBtn,
        { borderColor: t.glass.border },
        pressed && !disabled && styles.pressed,
        disabled && styles.disabled,
      ]}
    >
      <AdaptiveMaterial borderRadius={20} tone="regular" />
      {children}
    </Pressable>
  );
});

const styles = StyleSheet.create({
  root: {
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
    paddingHorizontal: 18,
    paddingTop: 10,
    paddingBottom: 12,
  },
  circleBtn: {
    position: "relative",
    width: 40,
    height: 40,
    borderRadius: 20,
    borderWidth: StyleSheet.hairlineWidth,
    overflow: "hidden",
    alignItems: "center",
    justifyContent: "center",
    flexShrink: 0,
  },
  title: {
    flex: 1,
    minWidth: 0,
    fontSize: 18,
    lineHeight: 24,
    fontWeight: "600",
    letterSpacing: -0.25,
  },
  searchPill: {
    flex: 1,
    height: 40,
    borderRadius: 999,
    flexDirection: "row",
    alignItems: "center",
    gap: 9,
    paddingHorizontal: 14,
  },
  searchInput: {
    flex: 1,
    fontSize: 15,
    padding: 0,
  },
  clearBtn: {
    padding: 4,
  },
  rightSlot: {
    flexShrink: 0,
  },
  pressed: {
    opacity: 0.72,
  },
  disabled: {
    opacity: 0.45,
  },
});
