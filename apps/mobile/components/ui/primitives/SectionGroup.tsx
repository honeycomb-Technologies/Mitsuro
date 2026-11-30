import { memo, type ReactNode } from "react";
import { StyleSheet, Text, View } from "react-native";
import { useThemeContext } from "../../../hooks/useTheme";

export interface SectionGroupProps {
  label?: string;
  footnote?: string;
  topSpacing?: "none" | "compact" | "regular";
  children: ReactNode;
}

/**
 * Cardless logical section grouping: calm sentence-case label + whitespace.
 * Never draws outer boxes or ALL-CAPS micro-headers.
 */
export const SectionGroup = memo(function SectionGroup({
  label,
  footnote,
  topSpacing = "regular",
  children,
}: SectionGroupProps) {
  const { theme } = useThemeContext();
  const t = theme.colors;

  return (
    <View
      style={[
        topSpacing === "regular"
          ? styles.spaceRegular
          : topSpacing === "compact"
            ? styles.spaceCompact
            : null,
      ]}
    >
      {label ? (
        <Text style={[styles.label, { color: t.mutedForeground }]}>{label}</Text>
      ) : null}
      <View>{children}</View>
      {footnote ? (
        <Text style={[styles.footnote, { color: t.mutedForeground }]}>
          {footnote}
        </Text>
      ) : null}
    </View>
  );
});

const styles = StyleSheet.create({
  spaceRegular: {
    marginTop: 22,
  },
  spaceCompact: {
    marginTop: 10,
  },
  label: {
    paddingHorizontal: 20,
    paddingBottom: 6,
    fontSize: 13,
    lineHeight: 18,
    fontWeight: "500",
  },
  footnote: {
    paddingHorizontal: 20,
    paddingTop: 6,
    fontSize: 12.5,
    lineHeight: 18,
    opacity: 0.85,
  },
});
