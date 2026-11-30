import { memo, useEffect } from "react";
import {
  Modal,
  Pressable,
  StyleSheet,
  Text,
  useWindowDimensions,
  View,
} from "react-native";
import { Check } from "lucide-react-native";
import Animated, {
  Easing,
  useAnimatedStyle,
  useSharedValue,
  withTiming,
} from "react-native-reanimated";
import { useThemeContext } from "../../../hooks/useTheme";
import * as Haptics from "../../../platform/haptics";
import { AdaptiveMaterial } from "../AdaptiveMaterial";

export interface PopoverMenuOption<T extends string = string> {
  key: T;
  label: string;
  subtitle?: string;
}

export interface PopoverAnchor {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface GlassPopoverMenuProps<T extends string = string> {
  visible: boolean;
  anchor: PopoverAnchor | null;
  options: ReadonlyArray<PopoverMenuOption<T>>;
  selectedKey: T;
  onSelect: (key: T) => void;
  onClose: () => void;
}

const MENU_WIDTH = 224;
const ROW_HEIGHT = 46;

function GlassPopoverMenuInner<T extends string = string>({
  visible,
  anchor,
  options,
  selectedKey,
  onSelect,
  onClose,
}: GlassPopoverMenuProps<T>) {
  const { theme } = useThemeContext();
  const { width: screenWidth, height: screenHeight } = useWindowDimensions();
  const t = theme.colors;
  const scale = useSharedValue(0.94);
  const opacity = useSharedValue(0);

  useEffect(() => {
    if (visible) {
      scale.value = 0.94;
      opacity.value = 0;
      scale.value = withTiming(1, { duration: 140, easing: Easing.out(Easing.cubic) });
      opacity.value = withTiming(1, { duration: 120 });
    }
  }, [opacity, scale, visible]);

  const animStyle = useAnimatedStyle(() => ({
    opacity: opacity.value,
    transform: [{ scale: scale.value }],
  }));

  if (!visible) return null;

  const estimatedHeight = options.length * ROW_HEIGHT + 12;
  const rawTop = anchor ? anchor.y + anchor.height + 6 : screenHeight * 0.28;
  const clampedTop = Math.max(
    64,
    Math.min(rawTop, screenHeight - estimatedHeight - 36),
  );
  const rawLeft = anchor
    ? anchor.x + anchor.width - MENU_WIDTH
    : screenWidth - MENU_WIDTH - 20;
  const clampedLeft = Math.max(
    16,
    Math.min(rawLeft, screenWidth - MENU_WIDTH - 16),
  );

  return (
    <Modal
      visible={visible}
      transparent
      animationType="none"
      statusBarTranslucent
      onRequestClose={onClose}
    >
      <Pressable
        accessibilityRole="button"
        accessibilityLabel="Dismiss menu"
        style={StyleSheet.absoluteFill}
        onPress={onClose}
      />
      <Animated.View
        style={[
          styles.menu,
          {
            top: clampedTop,
            left: clampedLeft,
            borderColor: t.glass.border,
          },
          animStyle,
        ]}
      >
        <AdaptiveMaterial
          borderRadius={18}
          tone="elevated"
          fallbackColor={t.surfaceElevated}
        />
        <View style={styles.list}>
          {options.map((opt) => {
            const selected = opt.key === selectedKey;
            return (
              <Pressable
                key={opt.key}
                accessibilityRole="radio"
                accessibilityState={{ checked: selected }}
                onPress={() => {
                  void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
                  onSelect(opt.key);
                  onClose();
                }}
                style={({ pressed }) => [
                  styles.item,
                  pressed && { backgroundColor: t.pressWash },
                ]}
              >
                <View style={styles.itemCopy}>
                  <Text
                    numberOfLines={1}
                    style={[
                      styles.itemLabel,
                      {
                        color: t.foreground,
                        fontWeight: selected ? "600" : "400",
                      },
                    ]}
                  >
                    {opt.label}
                  </Text>
                  {opt.subtitle ? (
                    <Text
                      numberOfLines={1}
                      style={[styles.itemSub, { color: t.mutedForeground }]}
                    >
                      {opt.subtitle}
                    </Text>
                  ) : null}
                </View>
                {selected ? (
                  <Check size={17} color={t.pulse} strokeWidth={2.4} />
                ) : null}
              </Pressable>
            );
          })}
        </View>
      </Animated.View>
    </Modal>
  );
}

export const GlassPopoverMenu = memo(
  GlassPopoverMenuInner,
) as typeof GlassPopoverMenuInner;

const styles = StyleSheet.create({
  menu: {
    position: "absolute",
    width: MENU_WIDTH,
    borderRadius: 18,
    borderWidth: StyleSheet.hairlineWidth,
    overflow: "hidden",
    shadowColor: "#000000",
    shadowOffset: { width: 0, height: 14 },
    shadowOpacity: 0.42,
    shadowRadius: 28,
    elevation: 16,
  },
  list: {
    padding: 6,
  },
  item: {
    minHeight: ROW_HEIGHT,
    borderRadius: 12,
    paddingHorizontal: 14,
    paddingVertical: 10,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 10,
  },
  itemCopy: {
    flex: 1,
    minWidth: 0,
    gap: 2,
  },
  itemLabel: {
    fontSize: 15.5,
    lineHeight: 20,
  },
  itemSub: {
    fontSize: 12,
    lineHeight: 16,
  },
});
