import { memo, useEffect, type ReactNode } from "react";
import {
  KeyboardAvoidingView,
  Modal,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { X } from "lucide-react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import Animated, {
  Easing,
  useAnimatedStyle,
  useSharedValue,
  withSpring,
  withTiming,
} from "react-native-reanimated";
import { useThemeContext } from "../../../hooks/useTheme";
import * as Haptics from "../../../platform/haptics";

export interface FocusDrawerProps {
  visible: boolean;
  title: string;
  subtitle?: string;
  onClose: () => void;
  children: ReactNode;
  footer?: ReactNode;
}

/**
 * X-style elevated bottom sheet drawer for focused multi-field or multi-toggle
 * flows (Provider auth, QR pairing, Manual server login, Probe timing).
 */
export const FocusDrawer = memo(function FocusDrawer({
  visible,
  title,
  subtitle,
  onClose,
  children,
  footer,
}: FocusDrawerProps) {
  const { theme } = useThemeContext();
  const insets = useSafeAreaInsets();
  const t = theme.colors;
  const translateY = useSharedValue(44);
  const opacity = useSharedValue(0);

  useEffect(() => {
    if (visible) {
      translateY.value = 44;
      opacity.value = 0;
      translateY.value = withSpring(0, { damping: 24, stiffness: 320, mass: 0.8 });
      opacity.value = withTiming(1, { duration: 150, easing: Easing.out(Easing.quad) });
    }
  }, [opacity, translateY, visible]);

  const sheetAnimStyle = useAnimatedStyle(() => ({
    transform: [{ translateY: translateY.value }],
  }));

  const backdropAnimStyle = useAnimatedStyle(() => ({
    opacity: opacity.value,
  }));

  const handleClose = () => {
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    onClose();
  };

  if (!visible) return null;

  return (
    <Modal
      visible={visible}
      transparent
      animationType="none"
      statusBarTranslucent
      onRequestClose={handleClose}
    >
      <KeyboardAvoidingView
        behavior={Platform.OS === "ios" ? "padding" : "height"}
        style={styles.root}
      >
        <Animated.View style={[styles.backdrop, backdropAnimStyle]}>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={`Close ${title}`}
            style={StyleSheet.absoluteFill}
            onPress={handleClose}
          />
        </Animated.View>

        <Animated.View
          style={[
            styles.sheet,
            {
              backgroundColor: t.sheetSurface,
              borderTopColor: t.glass.border,
              paddingBottom: Math.max(insets.bottom + 18, 24),
            },
            sheetAnimStyle,
          ]}
        >
          <View style={[styles.header, { borderBottomColor: t.hairline }]}>
            <Text
              numberOfLines={1}
              style={[styles.title, { color: t.foreground }]}
            >
              {title}
            </Text>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={`Dismiss ${title}`}
              hitSlop={10}
              onPress={handleClose}
              style={({ pressed }) => [
                styles.closeBtn,
                pressed && styles.pressed,
              ]}
            >
              <X size={20} color={t.mutedForeground} strokeWidth={2} />
            </Pressable>
          </View>

          <ScrollView
            style={styles.scroll}
            contentContainerStyle={styles.body}
            keyboardShouldPersistTaps="handled"
            showsVerticalScrollIndicator={false}
          >
            {subtitle ? (
              <Text style={[styles.subtitle, { color: t.mutedForeground }]}>
                {subtitle}
              </Text>
            ) : null}
            {children}
          </ScrollView>

          {footer ? <View style={styles.footer}>{footer}</View> : null}
        </Animated.View>
      </KeyboardAvoidingView>
    </Modal>
  );
});

const styles = StyleSheet.create({
  root: {
    flex: 1,
    justifyContent: "flex-end",
  },
  backdrop: {
    ...StyleSheet.absoluteFillObject,
    backgroundColor: "rgba(0, 0, 0, 0.56)",
  },
  sheet: {
    maxHeight: "88%",
    borderTopLeftRadius: 26,
    borderTopRightRadius: 26,
    borderTopWidth: StyleSheet.hairlineWidth,
    overflow: "hidden",
  },
  header: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    paddingHorizontal: 22,
    paddingTop: 20,
    paddingBottom: 14,
    borderBottomWidth: StyleSheet.hairlineWidth,
    gap: 12,
  },
  title: {
    flex: 1,
    fontSize: 17.5,
    lineHeight: 23,
    fontWeight: "600",
    letterSpacing: -0.2,
  },
  closeBtn: {
    padding: 4,
  },
  scroll: {
    flexGrow: 0,
  },
  body: {
    paddingHorizontal: 22,
    paddingTop: 16,
    paddingBottom: 14,
    gap: 16,
  },
  subtitle: {
    fontSize: 13.5,
    lineHeight: 20,
  },
  footer: {
    paddingHorizontal: 22,
    paddingTop: 6,
    gap: 10,
  },
  pressed: {
    opacity: 0.65,
  },
});
