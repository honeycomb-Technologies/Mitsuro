import { useCallback } from "react";
import { useRouter } from "expo-router";
import { useIsFocused } from "@react-navigation/native";
import { StyleSheet } from "react-native";
import { SafeAreaView } from "react-native-safe-area-context";

import { SettingsPanel } from "../../components/settings/SettingsPanel";
import { useThemeContext } from "../../hooks/useTheme";

export default function SettingsScreen() {
  const router = useRouter();
  const isFocused = useIsFocused();
  const { theme } = useThemeContext();
  const handleClose = useCallback(() => {
    if (router.canGoBack()) {
      router.back();
      return;
    }

    router.replace("/(tabs)");
  }, [router]);

  if (!isFocused) {
    return null;
  }

  return (
    <SafeAreaView style={[styles.container, { backgroundColor: theme.colors.background }]}>
      <SettingsPanel active={isFocused} onClose={handleClose} />
    </SafeAreaView>
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
  },
});
