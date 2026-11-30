import { colors, spacing, radii, fontSizes, fontWeights, fonts, shadows, animation } from './tokens';

export type ColorScheme = 'dark' | 'light' | 'system';
export type ResolvedScheme = 'dark' | 'light';

export interface Theme {
  scheme: ResolvedScheme;
  colors: {
    background: string;
    surface: string;
    surfaceElevated: string;
    surfaceStrong: string;
    surfaceOverlaySubtle: string;
    surfaceOverlay: string;
    surfaceOverlayElevated: string;
    surfaceOverlayStrong: string;
    codeSurface: string;
    foreground: string;
    primary: string;
    primaryMuted: string;
    accent: string;
    accentPressed: string;
    accentSurface: string;
    onAccent: string;
    pulse: string;
    ctaBackground: string;
    ctaForeground: string;
    inputSurface: string;
    sheetSurface: string;
    switchTrackOff: string;
    switchTrackOn: string;
    switchThumb: string;
    pressWash: string;
    hairline: string;
    userMessage: string;
    userMessageBg: string;
    aiMessage: string;
    thinking: string;
    thinkingBg: string;
    success: string;
    error: string;
    warning: string;
    info: string;
    card: string;
    muted: string;
    mutedForeground: string;
    border: string;
    destructive: string;
    destructiveForeground: string;
    glass: {
      background: string;
      backgroundElevated: string;
      backgroundPressed: string;
      border: string;
      borderLight: string;
    };
    glassBlur: number;
    glassBlurIntense: number;
  };
  spacing: typeof spacing;
  radii: typeof radii;
  fontSizes: typeof fontSizes;
  fontWeights: typeof fontWeights;
  fonts: typeof fonts;
  shadows: typeof shadows;
  animation: typeof animation;
}

export function createTheme(scheme: ResolvedScheme): Theme {
  const isDark = scheme === 'dark';

  return {
    scheme,
    colors: {
      background: isDark ? colors.background : colors.light.background,
      surface: isDark ? colors.surface : colors.light.surface,
      surfaceElevated: isDark ? colors.surfaceElevated : colors.light.surfaceElevated,
      surfaceStrong: isDark ? colors.surfaceStrong : colors.light.surfaceStrong,
      surfaceOverlaySubtle: isDark
        ? colors.surfaceOverlaySubtle
        : colors.light.surfaceOverlaySubtle,
      surfaceOverlay: isDark ? colors.surfaceOverlay : colors.light.surfaceOverlay,
      surfaceOverlayElevated: isDark
        ? colors.surfaceOverlayElevated
        : colors.light.surfaceOverlayElevated,
      surfaceOverlayStrong: isDark
        ? colors.surfaceOverlayStrong
        : colors.light.surfaceOverlayStrong,
      codeSurface: isDark ? colors.codeSurface : colors.light.codeSurface,
      foreground: isDark ? colors.foreground : colors.light.foreground,
      primary: isDark ? colors.primary : colors.light.primary,
      primaryMuted: isDark ? colors.primaryMuted : 'rgba(36, 35, 38, 0.70)',
      accent: colors.accent,
      accentPressed: colors.accentPressed,
      accentSurface: colors.accentSurface,
      onAccent: colors.onAccent,
      pulse: isDark ? colors.pulse : colors.light.pulse,
      ctaBackground: isDark ? colors.ctaBackground : colors.light.ctaBackground,
      ctaForeground: isDark ? colors.ctaForeground : colors.light.ctaForeground,
      inputSurface: isDark ? colors.inputSurface : colors.light.inputSurface,
      sheetSurface: isDark ? colors.sheetSurface : colors.light.sheetSurface,
      switchTrackOff: isDark ? colors.switchTrackOff : colors.light.switchTrackOff,
      switchTrackOn: isDark ? colors.switchTrackOn : colors.light.switchTrackOn,
      switchThumb: isDark ? colors.switchThumb : colors.light.switchThumb,
      pressWash: isDark ? colors.pressWash : colors.light.pressWash,
      hairline: isDark ? colors.hairline : colors.light.hairline,
      userMessage: colors.userMessage,
      userMessageBg: isDark ? colors.userMessageBg : colors.light.userMessageBg,
      aiMessage: isDark ? colors.aiMessage : colors.light.aiMessage,
      thinking: colors.thinking,
      thinkingBg: colors.thinkingBg,
      success: isDark ? colors.success : colors.light.success,
      error: isDark ? colors.error : colors.light.error,
      warning: isDark ? colors.warning : colors.light.warning,
      info: colors.info,
      card: isDark ? colors.card : colors.light.card,
      muted: isDark ? colors.muted : colors.light.muted,
      mutedForeground: isDark ? colors.mutedForeground : colors.light.mutedForeground,
      border: isDark ? colors.border : colors.light.border,
      destructive: colors.destructive,
      destructiveForeground: colors.destructiveForeground,
      glass: isDark ? {
        background: colors.glass.background,
        backgroundElevated: colors.glass.backgroundElevated,
        backgroundPressed: colors.glass.backgroundPressed,
        border: colors.glass.border,
        borderLight: colors.glass.borderLight,
      } : colors.light.glass,
      glassBlur: colors.glass.blur,
      glassBlurIntense: colors.glass.blurIntense,
    },
    spacing,
    radii,
    fontSizes,
    fontWeights,
    fonts,
    shadows,
    animation,
  };
}

export const darkTheme = createTheme('dark');
export const lightTheme = createTheme('light');
