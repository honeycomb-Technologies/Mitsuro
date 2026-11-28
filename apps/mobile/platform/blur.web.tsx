import { forwardRef } from "react";
import { View, type ViewProps } from "react-native";

export { BlurView } from "expo-blur";
export type { BlurViewProps } from "expo-blur";

export const BlurTargetView = forwardRef<View, ViewProps>(
  function WebBlurTargetView(props, ref) {
    return <View ref={ref} {...props} />;
  },
);
