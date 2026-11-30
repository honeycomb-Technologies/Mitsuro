import {
  GlassView,
  type GlassViewProps,
  isGlassEffectAPIAvailable,
  isLiquidGlassAvailable,
} from "expo-glass-effect";
import {
  type ComponentType,
  createContext,
  memo,
  type ReactNode,
  type RefObject,
  useCallback,
  useContext,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  Platform,
  processColor,
  type StyleProp,
  StyleSheet,
  View,
  type ViewStyle,
} from "react-native";

import { useReduceTransparency } from "../../hooks/useReduceTransparency";
import { useThemeContext } from "../../hooks/useTheme";
import { BlurView } from "../../platform/blur";
import {
  HAS_MITSURO_ANDROID_BACKDROP_BLUR,
  MitsuroGlassLensView,
} from "../../modules/mitsuro-backdrop-blur";
import {
  resolveAdaptiveMaterialBlurIntensity,
  resolveAdaptiveMaterialMode,
  resolveAdaptiveMaterialOverlayColor,
  resolveLiquidGlassTintColor,
  type AdaptiveMaterialTone,
} from "./adaptiveMaterialPolicy";

const platform = Platform.OS;
const glassApiAvailable =
  platform === "ios" && isGlassEffectAPIAvailable();
const liquidGlassAvailable =
  platform === "ios" && isLiquidGlassAvailable();

// expo-glass-effect binds a native `borderRadius` prop on iOS GlassView
// so Apple's UIGlassEffect clips and samples its corners natively.
const NativeGlassView = GlassView as ComponentType<
  GlassViewProps & { borderRadius?: number }
>;

function toNativeColor(color: string | undefined): number | undefined {
  if (!color) return undefined;
  const processed = processColor(color);
  return typeof processed === "number" ? processed : undefined;
}

export type { AdaptiveMaterialTone } from "./adaptiveMaterialPolicy";

const AdaptiveMaterialMotionSafeContext = createContext(true);

export interface AdaptiveMaterialBlurTargetValue {
  ref: RefObject<View | null>;
  targetKey: string;
  suspended: boolean;
  targetVersion: number;
  notifyBlurTargetReady: () => void;
}

const AdaptiveMaterialBlurTargetContext =
  createContext<AdaptiveMaterialBlurTargetValue | null>(null);

export function AdaptiveMaterialBlurTargetProvider({
  children,
  targetKey = "chat-backdrop",
  suspended = false,
}: {
  children: ReactNode;
  targetKey?: string;
  suspended?: boolean;
}) {
  const targetRef = useRef<View | null>(null);
  const lastNotifiedRef = useRef<View | null>(null);
  const [targetVersion, setTargetVersion] = useState(0);

  const notifyBlurTargetReady = useCallback(() => {
    const node = targetRef.current;
    if (!node || node === lastNotifiedRef.current) return;
    lastNotifiedRef.current = node;
    setTargetVersion((version) => version + 1);
  }, []);

  const value = useMemo<AdaptiveMaterialBlurTargetValue>(
    () => ({
      ref: targetRef,
      targetKey,
      suspended,
      targetVersion,
      notifyBlurTargetReady,
    }),
    [notifyBlurTargetReady, suspended, targetKey, targetVersion],
  );

  return (
    <AdaptiveMaterialBlurTargetContext.Provider value={value}>
      {children}
    </AdaptiveMaterialBlurTargetContext.Provider>
  );
}

export function useAdaptiveMaterialBlurTarget(): AdaptiveMaterialBlurTargetValue | null {
  return useContext(AdaptiveMaterialBlurTargetContext);
}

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
   * solid fallback everywhere else. On Android with a wired BlurTargetView,
   * real RenderEffect backdrop blur provides the matching Liquid Glass surface.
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
  interactive = false,
  liquidGlassOnly = false,
  respectMotionGate = false,
}: AdaptiveMaterialProps) {
  const { theme } = useThemeContext();
  const reduceTransparency = useReduceTransparency();
  const motionSafe = useAdaptiveMaterialMotionSafe();
  const blurTarget = useAdaptiveMaterialBlurTarget();
  const t = theme.colors;
  const isDark = theme.scheme === "dark";

  const useSharedAndroidBackdrop =
    HAS_MITSURO_ANDROID_BACKDROP_BLUR &&
    !reduceTransparency &&
    Boolean(blurTarget);

  const hasAndroidBackdropTarget =
    useSharedAndroidBackdrop ||
    (platform === "android" &&
      !reduceTransparency &&
      Boolean(blurTarget && blurTarget.targetVersion > 0 && blurTarget.ref.current));

  const materialMode = resolveAdaptiveMaterialMode({
    platform,
    reduceTransparency,
    glassApiAvailable,
    liquidGlassAvailable,
  });

  // Never sample an iOS native GlassView through an actively transformed
  // ancestor; hold an identical solid endpoint until the motion gate clears.
  const glassMotionSafe = !respectMotionGate || motionSafe;
  const resolvedMaterialMode =
    materialMode === "liquid-glass" && glassMotionSafe
      ? "liquid-glass"
      : materialMode === "liquid-glass"
        ? "solid"
        : liquidGlassOnly && !hasAndroidBackdropTarget
          ? "solid"
          : materialMode;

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
  const glassTintColor = resolveLiquidGlassTintColor(tone, materialSurfaces);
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

  if (resolvedMaterialMode === "liquid-glass") {
    // Standard Apple iOS 26 UIGlassEffect: never stack a scrim over the native
    // glass surface; tone tint provides the subtle readability layer.
    return (
      <NativeGlassView
        testID={testID}
        colorScheme={theme.scheme}
        glassEffectStyle={tone === "strong" ? "regular" : "clear"}
        tintColor={glassTintColor}
        isInteractive={interactive}
        borderRadius={borderRadius}
        pointerEvents="none"
        style={materialStyle}
      />
    );
  }

  if (resolvedMaterialMode === "blur") {
    // Match Mitsuro Graphite Brass tokens (`rgba(14, 14, 17, ...)`): clear dark
    // graphite glass that blends with `#0e0e11` instead of milky gray frost.
    const androidGlassTint =
      tone === "strong"
        ? t.glass.backgroundPressed
        : tone === "elevated"
          ? t.glass.backgroundElevated
          : t.glass.background;

    const rimBorderColor = isDark
      ? "rgba(154, 130, 165, 0.16)"
      : "rgba(255, 255, 255, 0.46)";
    const topRimColor = isDark
      ? "rgba(232, 229, 234, 0.12)"
      : "rgba(255, 255, 255, 0.72)";

    // O(1) shared Android RenderNode glass lens: samples the single downscaled
    // blurred backdrop target and draws Graphite tint + specular rim in one
    // native Canvas pass (zero per-pill blur passes, zero leaked listeners).
    if (useSharedAndroidBackdrop && blurTarget) {
      return (
        <MitsuroGlassLensView
          testID={testID}
          targetKey={blurTarget.targetKey}
          tintColor={toNativeColor(androidGlassTint)}
          fallbackColor={toNativeColor(solidColor)}
          borderColor={toNativeColor(rimBorderColor)}
          topRimColor={toNativeColor(topRimColor)}
          cornerRadius={borderRadius ?? 0}
          paused={blurTarget.suspended}
          pointerEvents="none"
          style={materialStyle}
        />
      );
    }

    const specularRimStyle = {
      borderRadius: borderRadius ?? 0,
      borderWidth: StyleSheet.hairlineWidth,
      borderColor: rimBorderColor,
      borderTopWidth: 1,
      borderTopColor: topRimColor,
    };

    const androidBlurIntensity =
      tone === "strong"
        ? 44
        : tone === "elevated"
          ? 38
          : 30;

    return (
      <View testID={testID} pointerEvents="none" style={materialStyle}>
        <BlurView
          key={hasAndroidBackdropTarget ? `android-blur-${blurTarget!.targetVersion}` : "blur-static"}
          intensity={hasAndroidBackdropTarget ? androidBlurIntensity : resolvedBlurIntensity}
          tint={
            isDark
              ? "systemChromeMaterialDark"
              : "systemChromeMaterialLight"
          }
          blurTarget={hasAndroidBackdropTarget ? blurTarget!.ref : undefined}
          blurReductionFactor={hasAndroidBackdropTarget ? 6 : undefined}
          blurMethod={
            platform === "android"
              ? hasAndroidBackdropTarget
                ? "dimezisBlurViewSdk31Plus"
                : "none"
              : undefined
          }
          style={StyleSheet.absoluteFill}
        />
        {hasAndroidBackdropTarget ? (
          <>
            <View
              pointerEvents="none"
              style={[
                StyleSheet.absoluteFill,
                styles.ignorePointerEvents,
                { backgroundColor: androidGlassTint },
              ]}
            />
            <View
              pointerEvents="none"
              style={[
                StyleSheet.absoluteFill,
                styles.ignorePointerEvents,
                specularRimStyle,
              ]}
            />
          </>
        ) : overlayColor === undefined ? null : (
          <View
            pointerEvents="none"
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
      pointerEvents="none"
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
