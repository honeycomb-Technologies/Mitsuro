import { createContext, useContext, useMemo, useState, type ReactNode } from 'react';
import { useColorScheme } from 'react-native';
import {
  darkTheme,
  lightTheme,
  type Theme,
  type ColorScheme,
  type ResolvedScheme,
} from '@mitsuro/ui';

interface ThemeContextValue {
  theme: Theme;
  colorScheme: ColorScheme;
  setColorScheme: (scheme: ColorScheme) => void;
}

const ThemeContext = createContext<ThemeContextValue>({
  theme: darkTheme,
  colorScheme: 'system',
  setColorScheme: () => {},
});

export function ThemeProvider({ children }: { children: ReactNode }) {
  const systemScheme = useColorScheme();
  const [colorScheme, setColorScheme] = useState<ColorScheme>('dark');
  const resolvedSystemScheme: ResolvedScheme =
    systemScheme === 'light' ? 'light' : 'dark';

  const resolved: ResolvedScheme =
    colorScheme === 'system'
      ? resolvedSystemScheme
      : colorScheme;

  const theme = resolved === 'dark' ? darkTheme : lightTheme;
  const value = useMemo(
    () => ({ theme, colorScheme, setColorScheme }),
    [colorScheme, theme],
  );

  return (
    <ThemeContext.Provider value={value}>
      {children}
    </ThemeContext.Provider>
  );
}

export function useThemeContext() {
  return useContext(ThemeContext);
}
