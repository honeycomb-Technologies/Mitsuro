import type { ComponentType } from "react";
import { Platform, View, type ViewProps } from "react-native";

export interface MitsuroBackdropTargetViewProps extends ViewProps {
  targetKey?: string;
  blurRadius?: number;
  clearColor?: number;
  paused?: boolean;
}

export interface MitsuroGlassLensViewProps extends ViewProps {
  targetKey?: string;
  tintColor?: number;
  fallbackColor?: number;
  borderColor?: number;
  topRimColor?: number;
  cornerRadius?: number;
  paused?: boolean;
}

let NativeTargetView: ComponentType<MitsuroBackdropTargetViewProps> | null = null;
let NativeLensView: ComponentType<MitsuroGlassLensViewProps> | null = null;

if (Platform.OS === "android") {
  try {
    const { requireNativeViewManager } = require("expo-modules-core");
    NativeTargetView = requireNativeViewManager(
      "MitsuroBackdropBlur",
      "MitsuroBackdropTargetView",
    );
    NativeLensView = requireNativeViewManager(
      "MitsuroBackdropBlur",
      "MitsuroGlassLensView",
    );
  } catch {
    NativeTargetView = null;
    NativeLensView = null;
  }
}

export const HAS_MITSURO_ANDROID_BACKDROP_BLUR =
  Platform.OS === "android" && NativeTargetView !== null && NativeLensView !== null;

export const MitsuroBackdropTargetView: ComponentType<MitsuroBackdropTargetViewProps> =
  NativeTargetView ?? (View as ComponentType<MitsuroBackdropTargetViewProps>);

export const MitsuroGlassLensView: ComponentType<MitsuroGlassLensViewProps> =
  NativeLensView ?? (View as ComponentType<MitsuroGlassLensViewProps>);
