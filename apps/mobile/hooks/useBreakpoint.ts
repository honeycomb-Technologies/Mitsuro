import { Platform, useWindowDimensions } from 'react-native';

export type Breakpoint = 'mobile' | 'fold' | 'tablet' | 'desktop';

const FOLD_MIN = 600;
const TABLET_MIN = 768;
const DUAL_PANE_MIN = 960;
const DESKTOP_MIN = 1024;

export function useBreakpoint(): {
  breakpoint: Breakpoint;
  isMobile: boolean;
  isFoldExpanded: boolean;
  canDockBothPanes: boolean;
  isTablet: boolean;
  isDesktop: boolean;
  width: number;
  height: number;
} {
  const { width, height } = useWindowDimensions();

  // Native Android/iOS windows keep the touch-first Agent FAB while promoting
  // unfolded foldables (>= 600dp, e.g. Fold 8 Ultra inner 752dp/835dp) into
  // the docked left-sidebar + right-toolbar Liquid Glass workspace shell.
  const isDesktop = Platform.OS === 'web' && width >= DESKTOP_MIN;
  const isFoldExpanded = Platform.OS !== 'web' && width >= FOLD_MIN;
  const canDockBothPanes = width >= DUAL_PANE_MIN;
  const breakpoint: Breakpoint =
    isDesktop ? 'desktop' :
    width >= TABLET_MIN ? 'tablet' :
    width >= FOLD_MIN ? 'fold' :
    'mobile';

  return {
    breakpoint,
    isMobile: breakpoint === 'mobile',
    isFoldExpanded,
    canDockBothPanes,
    isTablet: breakpoint === 'tablet',
    isDesktop,
    width,
    height,
  };
}
