import {
  BackHandler,
  Platform,
  Pressable,
  StyleSheet,
  View,
  useWindowDimensions,
  type StyleProp,
  type ViewStyle,
} from "react-native";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Gesture, GestureDetector } from "react-native-gesture-handler";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import Animated, {
  Easing,
  interpolate,
  runOnJS,
  useAnimatedStyle,
  useSharedValue,
  withSpring,
  withTiming,
} from "react-native-reanimated";

import { useThemeContext } from "../../hooks/useTheme";
import * as Haptics from "../../platform/haptics";
import { resolveAppBottomSheetHeight } from "./sheetMetrics";

const SPRING = { damping: 24, stiffness: 300, mass: 0.82 };
/** Absolute drag distance that commits a dismiss. */
const CLOSE_DISTANCE = 88;
/** Fast fling that commits even before the distance threshold. */
const CLOSE_VELOCITY = 900;
/** Fraction of sheet height that also commits a dismiss. */
const CLOSE_FRACTION = 0.18;
/** Keep the sheet mounted briefly so the close animation can finish. */
const CLOSE_UNMOUNT_MS = 260;

interface AppBottomSheetProps {
  visible: boolean;
  onClose: () => void;
  children: ReactNode;
  footer?: ReactNode;
  accessibilityLabel: string;
  contentStyle?: StyleProp<ViewStyle>;
  testID?: string;
  /**
   * When true, the sheet chrome can hide while children stay mounted after the
   * first open. Use for expensive interactive surfaces (browser/terminal).
   */
  retainContent?: boolean;
}

export function AppBottomSheet({
  visible,
  onClose,
  children,
  footer,
  accessibilityLabel,
  contentStyle,
  testID,
  retainContent = false,
}: AppBottomSheetProps) {
  const { theme } = useThemeContext();
  const { height: windowHeight } = useWindowDimensions();
  const insets = useSafeAreaInsets();
  const [mounted, setMounted] = useState(visible);
  const mountedRef = useRef(mounted);
  mountedRef.current = mounted;
  const progress = useSharedValue(visible ? 1 : 0);
  const dragOffset = useSharedValue(0);
  const isClosing = useSharedValue(0);
  const sheetHeight = resolveAppBottomSheetHeight(windowHeight, insets.top);
  const t = theme.colors;

  const finishClose = useCallback(() => {
    // Normalize to the closed resting pose. For retained content this keeps the
    // host mounted off-screen without snapping back open after a drag dismiss.
    progress.value = 0;
    dragOffset.value = 0;
    isClosing.value = 0;
    if (!retainContent) {
      setMounted(false);
    }
  }, [dragOffset, isClosing, progress, retainContent]);

  const animateClosed = useCallback(() => {
    isClosing.value = 1;
    progress.value = withTiming(
      0,
      {
        duration: 210,
        easing: Easing.out(Easing.cubic),
      },
      (finished) => {
        if (finished) {
          runOnJS(finishClose)();
        }
      },
    );
  }, [finishClose, isClosing, progress]);

  useEffect(() => {
    if (visible) {
      setMounted(true);
      isClosing.value = 0;
      dragOffset.value = 0;
      progress.value = withSpring(1, SPRING);
      return;
    }

    if (!mountedRef.current) {
      return;
    }

    // If a gesture already drove the sheet off-screen, just unmount.
    if (isClosing.value === 1) {
      const timer = setTimeout(() => {
        if (!visible) {
          finishClose();
        }
      }, CLOSE_UNMOUNT_MS);
      return () => clearTimeout(timer);
    }

    // Programmatic close (backdrop / button): animate progress only.
    animateClosed();
    const timer = setTimeout(() => {
      if (!visible) {
        finishClose();
      }
    }, CLOSE_UNMOUNT_MS);
    return () => clearTimeout(timer);
  }, [animateClosed, dragOffset, finishClose, isClosing, progress, visible]);

  const close = useCallback(() => {
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    onClose();
  }, [onClose]);

  useEffect(() => {
    if (!visible) {
      return;
    }

    if (Platform.OS === "web") {
      const handleKeyDown = (event: KeyboardEvent) => {
        if (event.key === "Escape") {
          close();
        }
      };
      document.addEventListener("keydown", handleKeyDown);
      return () => document.removeEventListener("keydown", handleKeyDown);
    }

    const subscription = BackHandler.addEventListener(
      "hardwareBackPress",
      () => {
        close();
        return true;
      },
    );
    return () => subscription.remove();
  }, [close, visible]);

  const panelStyle = useAnimatedStyle(() => {
    const downwardDrag = Math.max(0, Math.min(dragOffset.value, sheetHeight));
    // progress owns open/close; dragOffset only tracks the live finger offset.
    const translateY =
      interpolate(progress.value, [0, 1], [sheetHeight, 0]) + downwardDrag;
    return {
      height: sheetHeight,
      // Binary opacity prevents Android HWUI from allocating a full-screen
      // offscreen alpha FBO saveLayer on every frame of the slide animation.
      opacity: progress.value > 0.001 ? 1 : 0,
      transform: [{ translateY }],
    };
  }, [sheetHeight]);

  const backdropStyle = useAnimatedStyle(() => ({
    opacity: interpolate(progress.value, [0, 1], [0, 1]),
    pointerEvents:
      progress.value > 0.05 ? ("auto" as const) : ("none" as const),
  }));

  const dragGesture = useMemo(
    () =>
      Gesture.Pan()
        .activeOffsetY([-10, 10])
        .failOffsetX([-24, 24])
        .onBegin(() => {
          // A new gesture cancels any stale close-in-progress flag.
          isClosing.value = 0;
        })
        .onUpdate((event) => {
          dragOffset.value = Math.max(0, event.translationY);
        })
        .onEnd((event) => {
          const shouldClose =
            event.translationY > CLOSE_DISTANCE ||
            event.translationY > sheetHeight * CLOSE_FRACTION ||
            event.velocityY > CLOSE_VELOCITY;

          if (shouldClose) {
            // Finish from the current finger position. Keep progress at 1 and only
            // animate dragOffset so we do not double-count the sheet height.
            isClosing.value = 1;
            const remaining = Math.max(0, sheetHeight - dragOffset.value);
            const projected = Math.min(
              280,
              Math.max(140, remaining / Math.max(event.velocityY / 1000, 1.2)),
            );
            dragOffset.value = withTiming(
              sheetHeight,
              {
                duration: projected,
                easing: Easing.out(Easing.cubic),
              },
              (finished) => {
                if (finished) {
                  runOnJS(close)();
                }
              },
            );
            return;
          }
          dragOffset.value = withSpring(0, SPRING);
          isClosing.value = 0;
        }),
    [close, dragOffset, isClosing, sheetHeight],
  );

  if (!mounted) {
    return null;
  }

  return (
    <View
      style={[
        styles.root,
        { pointerEvents: visible ? "box-none" : "none" },
      ]}
      // Closing content must stop accepting touches immediately. Otherwise the
      // still-mounted panel can dispatch another navigation/session action while
      // its exit animation is running.
    >
      <Animated.View style={[styles.backdrop, backdropStyle]}>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={`Close ${accessibilityLabel}`}
          style={StyleSheet.absoluteFill}
          onPress={close}
        />
      </Animated.View>

      <Animated.View
        testID={testID}
        accessibilityViewIsModal
        accessibilityLabel={accessibilityLabel}
        style={[
          styles.sheet,
          panelStyle,
          {
            backgroundColor: t.background,
            borderColor: t.border,
            paddingBottom: Math.max(insets.bottom, 8),
          },
        ]}
      >
        <GestureDetector gesture={dragGesture}>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={`Close ${accessibilityLabel}`}
            accessibilityHint="Tap or drag down"
            onPress={close}
            style={styles.handleZone}
          >
            <View
              style={[
                styles.handle,
                { backgroundColor: t.mutedForeground },
              ]}
            />
          </Pressable>
        </GestureDetector>

        <View style={[styles.content, contentStyle]}>{children}</View>
        {footer ? <View>{footer}</View> : null}
      </Animated.View>
    </View>
  );
}

const styles = StyleSheet.create({
  root: {
    ...StyleSheet.absoluteFillObject,
    zIndex: 700,
  },
  backdrop: {
    ...StyleSheet.absoluteFillObject,
    zIndex: 0,
    backgroundColor: "rgba(0,0,0,0.46)",
  },
  sheet: {
    position: "absolute",
    left: 0,
    right: 0,
    bottom: 0,
    zIndex: 1,
    overflow: "hidden",
    borderTopLeftRadius: 24,
    borderTopRightRadius: 24,
    borderWidth: StyleSheet.hairlineWidth,
    borderBottomWidth: 0,
  },
  handleZone: {
    height: 28,
    alignItems: "center",
    justifyContent: "center",
    zIndex: 3,
  },
  handle: {
    width: 44,
    height: 5,
    borderRadius: 999,
    opacity: 0.46,
  },
  content: {
    flex: 1,
    minHeight: 0,
  },
});
