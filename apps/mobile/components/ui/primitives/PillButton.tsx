import { memo, type ReactNode } from "react";
import {
  ActivityIndicator,
  Pressable,
  StyleSheet,
  Text,
  type StyleProp,
  type ViewStyle,
} from "react-native";
import { useThemeContext } from "../../../hooks/useTheme";
import * as Haptics from "../../../platform/haptics";

export type PillButtonVariant = "primary" | "secondary" | "destructive" | "ghost";

export interface PillButtonProps {
  label: string;
  onPress: () => void;
  variant?: PillButtonVariant;
  compact?: boolean;
  loading?: boolean;
  disabled?: boolean;
  icon?: ReactNode;
  accessibilityLabel?: string;
  style?: StyleProp<ViewStyle>;
}

/**
 * High-contrast pill CTA system replacing muddy low-contrast boxed buttons.
 * - `primary`: crisp Warm Ivory on Dark / Graphite Ink on Light (16.3:1)
 * - `secondary`: borderless tonal surface pill
 * - `destructive`: soft red tint with accessible coral-red text
 * - `ghost`: transparent text action
 */
export const PillButton = memo(function PillButton({
  label,
  onPress,
  variant = "primary",
  compact = false,
  loading = false,
  disabled = false,
  icon,
  accessibilityLabel,
  style,
}: PillButtonProps) {
  const { theme } = useThemeContext();
  const t = theme.colors;
  const isDisabled = disabled || loading;

  const palette = {
    primary: { bg: t.ctaBackground, fg: t.ctaForeground },
    secondary: { bg: t.inputSurface, fg: t.foreground },
    destructive: { bg: `${t.error}20`, fg: t.error },
    ghost: { bg: "transparent", fg: t.foreground },
  }[variant];

  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={accessibilityLabel ?? label}
      accessibilityState={{ disabled: isDisabled, busy: loading }}
      disabled={isDisabled}
      onPress={() => {
        void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
        onPress();
      }}
      style={({ pressed }) => [
        styles.base,
        compact ? styles.compact : styles.regular,
        { backgroundColor: palette.bg },
        pressed && !isDisabled && styles.pressed,
        isDisabled && styles.disabled,
        style,
      ]}
    >
      {loading ? (
        <ActivityIndicator size="small" color={palette.fg} />
      ) : (
        <>
          {icon}
          <Text
            numberOfLines={1}
            style={[
              compact ? styles.labelCompact : styles.labelRegular,
              { color: palette.fg },
            ]}
          >
            {label}
          </Text>
        </>
      )}
    </Pressable>
  );
});

const styles = StyleSheet.create({
  base: {
    borderRadius: 999,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "center",
    gap: 8,
  },
  regular: {
    height: 48,
    paddingHorizontal: 20,
  },
  compact: {
    height: 36,
    paddingHorizontal: 14,
  },
  labelRegular: {
    fontSize: 15.5,
    fontWeight: "600",
    letterSpacing: -0.1,
  },
  labelCompact: {
    fontSize: 13.5,
    fontWeight: "600",
  },
  pressed: {
    opacity: 0.78,
  },
  disabled: {
    opacity: 0.42,
  },
});
