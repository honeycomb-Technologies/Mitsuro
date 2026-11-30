import { memo, type ReactNode } from "react";
import { Pressable, StyleSheet, Text, View } from "react-native";
import { ChevronDown, ChevronRight } from "lucide-react-native";
import { useThemeContext } from "../../../hooks/useTheme";
import * as Haptics from "../../../platform/haptics";

export interface ListRowProps {
  title: string;
  subtitle?: string;
  value?: string;
  valueColor?: string;
  icon?: ReactNode;
  trailing?: ReactNode;
  chevron?: boolean;
  dropdownChevron?: boolean;
  destructive?: boolean;
  disabled?: boolean;
  insetDivider?: boolean;
  onPress?: () => void;
  accessibilityLabel?: string;
}

/**
 * X-style cardless full-width list row:
 * - Zero borders, zero box fills
 * - Crisp fixed 24px icon lane + 18px gap for razor-sharp column alignment
 * - Generous 56px vertical rhythm with soft press wash
 */
export const ListRow = memo(function ListRow({
  title,
  subtitle,
  value,
  valueColor,
  icon,
  trailing,
  chevron = false,
  dropdownChevron = false,
  destructive = false,
  disabled = false,
  insetDivider = false,
  onPress,
  accessibilityLabel,
}: ListRowProps) {
  const { theme } = useThemeContext();
  const t = theme.colors;
  const interactive = Boolean(onPress) && !disabled;

  const content = (
    <View style={styles.inner}>
      {icon ? <View style={styles.iconLane}>{icon}</View> : null}
      <View style={styles.copy}>
        <Text
          numberOfLines={1}
          style={[
            styles.title,
            { color: destructive ? t.error : t.foreground },
          ]}
        >
          {title}
        </Text>
        {subtitle ? (
          <Text
            numberOfLines={2}
            style={[styles.subtitle, { color: t.mutedForeground }]}
          >
            {subtitle}
          </Text>
        ) : null}
      </View>

      {value ? (
        <Text
          numberOfLines={1}
          style={[styles.value, { color: valueColor ?? t.mutedForeground }]}
        >
          {value}
        </Text>
      ) : null}

      {trailing ? <View style={styles.trailing}>{trailing}</View> : null}

      {dropdownChevron ? (
        <View style={styles.chevronWrap}>
          <ChevronDown size={16} color={t.mutedForeground} strokeWidth={1.9} />
        </View>
      ) : chevron ? (
        <View style={styles.chevronWrap}>
          <ChevronRight size={17} color={t.mutedForeground} strokeWidth={1.9} />
        </View>
      ) : null}
    </View>
  );

  return (
    <View>
      {onPress ? (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={accessibilityLabel ?? title}
          accessibilityState={{ disabled }}
          disabled={disabled}
          onPress={() => {
            void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
            onPress();
          }}
          style={({ pressed }) => [
            styles.row,
            pressed && interactive && { backgroundColor: t.pressWash },
            disabled && styles.disabled,
          ]}
        >
          {content}
        </Pressable>
      ) : (
        <View style={[styles.row, disabled && styles.disabled]}>{content}</View>
      )}
      {insetDivider ? (
        <View
          style={[
            styles.divider,
            {
              backgroundColor: t.hairline,
              marginLeft: icon ? 62 : 20,
            },
          ]}
        />
      ) : null}
    </View>
  );
});

const styles = StyleSheet.create({
  row: {
    minHeight: 56,
    paddingHorizontal: 20,
    paddingVertical: 11,
    justifyContent: "center",
  },
  inner: {
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
  },
  iconLane: {
    width: 24,
    marginRight: 6,
    alignItems: "center",
    justifyContent: "center",
    flexShrink: 0,
  },
  copy: {
    flex: 1,
    minWidth: 0,
    gap: 2,
  },
  title: {
    fontSize: 16,
    lineHeight: 22,
    fontWeight: "500",
    letterSpacing: -0.1,
  },
  subtitle: {
    fontSize: 13,
    lineHeight: 18,
  },
  value: {
    maxWidth: "42%",
    fontSize: 14.5,
    lineHeight: 20,
    flexShrink: 1,
  },
  trailing: {
    flexShrink: 0,
    marginLeft: 4,
  },
  chevronWrap: {
    opacity: 0.55,
    flexShrink: 0,
    marginLeft: -2,
  },
  divider: {
    height: StyleSheet.hairlineWidth,
    marginRight: 20,
  },
  disabled: {
    opacity: 0.45,
  },
});
