import {
  createContext,
  memo,
  type ReactNode,
  useContext,
} from "react";
import {
  Platform,
  type StyleProp,
  StyleSheet,
  View,
  type ViewStyle,
} from "react-native";

import { useReduceTransparency } from "../../hooks/useReduceTransparency";
import { useThemeContext } from "../../hooks/useTheme";
import { BlurView } from "../../platform/blur";
import {
  resolveAdaptiveMaterialBlurIntensity,
  resolveAdaptiveMaterialMode,
  resolveAdaptiveMaterialOverlayColor,
  type AdaptiveMaterialTone,
} from "./adaptiveMaterialPolicy";

const platform = Platform.OS;

export type { AdaptiveMaterialTone } from "./adaptiveMaterialPolicy";

const AdaptiveMaterialMotionSafeContext = createContext(true);

export function AdaptiveMaterialMotionGate({
  safe,
  children,
}: {
  safe: boolean;
  children: ReactNode;
}) {
  return (
    <AdaptiveMaterialMotionSafeContext.Provider value={safe}>
      {children}
    </AdaptiveMaterialMotionSafeContext.Provider>
  );
}

export function useAdaptiveMaterialMotionSafe(): boolean {
  return useContext(AdaptiveMaterialMotionSafeContext);
}

interface AdaptiveMaterialProps {
  style?: StyleProp<ViewStyle>;
  tone?: AdaptiveMaterialTone;
  blurIntensity?: number;
  borderRadius?: number;
  fallbackColor?: string;
  testID?: string;
  /**
   * Glass is presence, not camouflage. A closed or not-yet-arrived control
   * must not keep a GlassView in the tree — scale/opacity cannot hide it.
   */
  active?: boolean;
  /** iOS 26 press/glint. FABs only — do not put this on large chrome. */
  interactive?: boolean;
  /**
   * Use native Liquid Glass when it is available, but preserve the supplied
   * solid fallback everywhere else. This keeps Android and web pixel-stable.
   */
  liquidGlassOnly?: boolean;
  /** Opt in when this endpoint can inherit a bounded ancestor transform. */
  respectMotionGate?: boolean;
}

/**
 * Background-only material layer for floating Mitsuro chrome.
 *
 * The interactive control remains the parent Pressable/View. This layer owns
 * only presentation and therefore never captures taps or accessibility focus.
 */
function AdaptiveMaterialComponent({
  style,
  tone = "regular",
  blurIntensity,
  borderRadius,
  fallbackColor,
  testID,
  active = true,
  liquidGlassOnly = false,
}: AdaptiveMaterialProps) {
  const { theme } = useThemeContext();
  const reduceTransparency = useReduceTransparency();
  const t = theme.colors;
  const materialMode = resolveAdaptiveMaterialMode({
    platform,
    reduceTransparency,
    glassApiAvailable: false,
    liquidGlassAvailable: false,
  });
  const resolvedMaterialMode = liquidGlassOnly ? "solid" : materialMode;
  const materialSurfaces = {
    glassBackground: t.glass.background,
    glassBackgroundElevated: t.glass.backgroundElevated,
    glassBackgroundPressed: t.glass.backgroundPressed,
  };
  const resolvedBlurIntensity = blurIntensity ??
    resolveAdaptiveMaterialBlurIntensity(
      tone,
      theme.colors.glassBlur,
      theme.colors.glassBlurIntense,
    );
  const overlayColor = resolveAdaptiveMaterialOverlayColor(
    resolvedMaterialMode,
    tone,
    materialSurfaces,
  );
  const solidColor = fallbackColor ??
    (tone === "strong"
      ? t.surfaceStrong
      : tone === "elevated"
      ? t.surfaceElevated
      : t.surface);
  const materialStyle = [
    StyleSheet.absoluteFill,
    borderRadius === undefined ? null : { borderRadius },
    styles.clip,
    style,
  ];

  if (!active) return null;

  if (resolvedMaterialMode === "blur") {
    return (
      <View testID={testID} style={materialStyle}>
        <BlurView
          intensity={resolvedBlurIntensity}
          tint={theme.scheme === "dark"
            ? "systemChromeMaterialDark"
            : "systemChromeMaterialLight"}
          // Android has no UIGlassContainerEffect. Use Material chrome tints
          // here; dimezis backdrop blur stays off unless a BlurTarget is wired.
          blurMethod={platform === "android" ? "none" : undefined}
          style={StyleSheet.absoluteFill}
        />
        {overlayColor === undefined ? null : (
          <View
            style={[
              StyleSheet.absoluteFill,
              styles.ignorePointerEvents,
              { backgroundColor: overlayColor },
            ]}
          />
        )}
      </View>
    );
  }

  return (
    <View
      testID={testID}
      style={[materialStyle, { backgroundColor: solidColor }]}
    />
  );
}

export const AdaptiveMaterial = memo(AdaptiveMaterialComponent);
AdaptiveMaterial.displayName = "AdaptiveMaterial";

const styles = StyleSheet.create({
  clip: {
    overflow: "hidden",
    pointerEvents: "none",
  },
  ignorePointerEvents: {
    pointerEvents: "none",
  },
});
