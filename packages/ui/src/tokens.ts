// Mitsuro Refined Graphite Brass + Pulse Violet design tokens.

export const colors = {
  // Core (Graphite Brass dark canvas with borderless luminance stepping)
  background: '#0e0e11',
  surface: '#16161b',
  surfaceElevated: '#1b1a22',
  surfaceStrong: '#26242f',
  surfaceOverlaySubtle: 'rgba(14, 14, 17, 0.60)',
  surfaceOverlay: 'rgba(14, 14, 17, 0.88)',
  surfaceOverlayElevated: 'rgba(14, 14, 17, 0.92)',
  surfaceOverlayStrong: 'rgba(14, 14, 17, 0.96)',
  codeSurface: '#141519',
  foreground: '#ebe8ee',
  primary: '#ebe8ee',
  primaryMuted: 'rgba(235, 232, 238, 0.72)',
  accent: '#75617e',
  accentPressed: '#66536f',
  accentSurface: 'rgba(117, 97, 126, 0.22)',
  onAccent: '#f7f4f8',
  // Pulse — signature violet accent for active switches, selection checks, and live AI motion.
  pulse: '#9d73ff',

  // High-contrast primary CTA & borderless control surfaces
  ctaBackground: '#f2eff5',
  ctaForeground: '#0e0e11',
  inputSurface: '#191820',
  sheetSurface: '#17161c',
  switchTrackOff: '#2b2933',
  switchTrackOn: '#9d73ff',
  switchThumb: '#ffffff',
  pressWash: 'rgba(235, 232, 238, 0.06)',
  hairline: 'rgba(235, 232, 238, 0.08)',

  // Messages
  userMessage: '#75617e',
  userMessageBg: 'rgba(117, 97, 126, 0.22)',
  aiMessage: 'rgba(235, 232, 238, 0.045)',
  thinking: '#9a82a5',
  thinkingBg: 'rgba(154, 130, 165, 0.14)',

  // Status
  success: '#74b488',
  error: '#e06c75',
  warning: '#b89a61',
  info: '#9a82a5',

  // Surfaces
  card: 'rgba(235, 232, 238, 0.045)',
  muted: '#25282c',
  mutedForeground: '#9a94a0',
  border: 'rgba(235, 232, 238, 0.09)',
  destructive: '#5f3035',
  destructiveForeground: '#f0a6ac',

  // Glass — dark platform clear, not a gray frost. Tint with the graphite
  // foundation so liquid glass stays on the same blend as the shell.
  glass: {
    background: 'rgba(14, 14, 17, 0.36)',
    backgroundElevated: 'rgba(23, 22, 28, 0.62)',
    backgroundPressed: 'rgba(23, 22, 28, 0.78)',
    border: 'rgba(235, 232, 238, 0.13)',
    borderLight: 'rgba(235, 232, 238, 0.22)',
    blur: 20,
    blurIntense: 40,
  },

  // Light mode overrides (Warm Alabaster)
  light: {
    background: '#f4f2ed',
    surface: '#ece9e2',
    surfaceElevated: '#ffffff',
    surfaceStrong: '#dedad2',
    surfaceOverlaySubtle: 'rgba(244, 242, 237, 0.62)',
    surfaceOverlay: 'rgba(244, 242, 237, 0.88)',
    surfaceOverlayElevated: 'rgba(255, 255, 255, 0.92)',
    surfaceOverlayStrong: 'rgba(255, 255, 255, 0.96)',
    codeSurface: '#ece9e2',
    foreground: '#1b1a1e',
    primary: '#1b1a1e',
    pulse: '#7c52e8',
    ctaBackground: '#1b1a1e',
    ctaForeground: '#ffffff',
    inputSurface: '#e9e6df',
    sheetSurface: '#ffffff',
    switchTrackOff: '#d4d0c9',
    switchTrackOn: '#7c52e8',
    switchThumb: '#ffffff',
    pressWash: 'rgba(27, 26, 30, 0.05)',
    hairline: 'rgba(27, 26, 30, 0.08)',
    success: '#3a8655',
    error: '#c94a54',
    warning: '#a58344',
    card: 'rgba(27, 26, 30, 0.04)',
    muted: '#d9d5cd',
    mutedForeground: '#6e6a72',
    border: 'rgba(27, 26, 30, 0.09)',
    userMessageBg: 'rgba(117, 97, 126, 0.14)',
    aiMessage: 'rgba(27, 26, 30, 0.04)',
    glass: {
      background: 'rgba(255, 255, 255, 0.66)',
      backgroundElevated: 'rgba(255, 255, 255, 0.84)',
      backgroundPressed: 'rgba(255, 255, 255, 0.92)',
      border: 'rgba(27, 26, 30, 0.09)',
      borderLight: 'rgba(27, 26, 30, 0.15)',
    },
  },
} as const;

export const spacing = {
  xxs: 2,
  xs: 4,
  sm: 8,
  md: 12,
  lg: 16,
  xl: 24,
  xxl: 32,
  xxxl: 48,
} as const;

export const radii = {
  xs: 4,
  sm: 8,
  md: 12,
  lg: 16,
  xl: 22,
  xxl: 28,
  pill: 999,
} as const;

export const fontSizes = {
  xs: 11,
  sm: 13,
  base: 15,
  md: 17,
  lg: 20,
  xl: 24,
  xxl: 28,
  hero: 34,
} as const;

export const fontWeights = {
  regular: '400' as const,
  medium: '500' as const,
  semibold: '600' as const,
  bold: '700' as const,
};

export const fonts = {
  sans: undefined, // System default (SF Pro on iOS)
  mono: 'JetBrainsMono',
} as const;

export const shadows = {
  sm: {
    shadowColor: '#000',
    shadowOffset: { width: 0, height: 1 },
    shadowOpacity: 0.15,
    shadowRadius: 2,
    elevation: 2,
  },
  md: {
    shadowColor: '#000',
    shadowOffset: { width: 0, height: 4 },
    shadowOpacity: 0.2,
    shadowRadius: 8,
    elevation: 4,
  },
  lg: {
    shadowColor: '#000',
    shadowOffset: { width: 0, height: 8 },
    shadowOpacity: 0.25,
    shadowRadius: 16,
    elevation: 8,
  },
  glow: (color: string) => ({
    shadowColor: color,
    shadowOffset: { width: 0, height: 0 },
    shadowOpacity: 0.4,
    shadowRadius: 12,
    elevation: 0,
  }),
} as const;

export const animation = {
  fast: 150,
  normal: 250,
  slow: 400,
  spring: {
    damping: 20,
    stiffness: 300,
    mass: 0.8,
  },
} as const;
