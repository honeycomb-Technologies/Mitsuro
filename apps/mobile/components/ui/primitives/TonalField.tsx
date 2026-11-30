import { memo } from "react";
import {
  StyleSheet,
  Text,
  TextInput,
  View,
  type KeyboardTypeOptions,
} from "react-native";
import { useThemeContext } from "../../../hooks/useTheme";

export interface TonalFieldProps {
  label: string;
  value: string;
  onChangeText: (value: string) => void;
  placeholder?: string;
  secureTextEntry?: boolean;
  keyboardType?: KeyboardTypeOptions;
  autoCapitalize?: "none" | "sentences" | "words" | "characters";
  accessibilityLabel?: string;
}

/**
 * Borderless tonal input field with calm sentence-case label above it.
 * Replaces ALL-CAPS boxed `inputWrap` wrappers inside drawers & forms.
 */
export const TonalField = memo(function TonalField({
  label,
  value,
  onChangeText,
  placeholder,
  secureTextEntry = false,
  keyboardType,
  autoCapitalize = "none",
  accessibilityLabel,
}: TonalFieldProps) {
  const { theme } = useThemeContext();
  const t = theme.colors;

  return (
    <View style={styles.root}>
      <Text style={[styles.label, { color: t.mutedForeground }]}>{label}</Text>
      <View style={[styles.field, { backgroundColor: t.inputSurface }]}>
        <TextInput
          accessibilityLabel={accessibilityLabel ?? label}
          value={value}
          onChangeText={onChangeText}
          placeholder={placeholder}
          placeholderTextColor={`${t.mutedForeground}80`}
          secureTextEntry={secureTextEntry}
          keyboardType={keyboardType}
          autoCapitalize={autoCapitalize}
          autoCorrect={false}
          style={[styles.input, { color: t.foreground }]}
        />
      </View>
    </View>
  );
});

const styles = StyleSheet.create({
  root: {
    gap: 7,
  },
  label: {
    fontSize: 13,
    lineHeight: 18,
    fontWeight: "500",
    paddingLeft: 2,
  },
  field: {
    minHeight: 48,
    borderRadius: 14,
    paddingHorizontal: 14,
    justifyContent: "center",
  },
  input: {
    fontSize: 15,
    lineHeight: 20,
    paddingVertical: 10,
  },
});
