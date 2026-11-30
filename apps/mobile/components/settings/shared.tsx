import { View, Text, StyleSheet } from "react-native";
import { Bell, Moon } from "lucide-react-native";

import type { OAuthStartResponse, PortEntry } from "@mitsuro/api";
import type { ColorScheme } from "@mitsuro/ui";

import type { NotificationLevel } from "../../hooks/useNotifications";
import { useThemeContext } from "../../hooks/useTheme";

export type ProviderFormState = Record<string, string>;

export type PreviewDraftState = {
  autoRefreshSecs: string;
  probeTimeoutMs: string;
};

export interface ActiveOAuthFlow {
  provider: string;
  flowType: OAuthStartResponse["flow_type"];
  authUrl: string;
  pasteCode: boolean;
  userCode?: string | null;
  verificationUriComplete?: string | null;
}

export type SchemeOption = {
  key: ColorScheme;
  label: string;
  icon: typeof Moon;
};

export type NotificationOption = {
  key: NotificationLevel;
  label: string;
  icon: typeof Bell;
};

export function toErrorMessage(err: unknown, fallback: string): string {
  return err instanceof Error ? err.message : fallback;
}

/**
 * Quiet borderless inline notice banner — no wireframe border box.
 */
export function MessageBanner({
  text,
  tone = "error",
}: {
  text: string | null;
  tone?: "error" | "info";
}) {
  const { theme } = useThemeContext();
  if (!text) return null;

  const t = theme.colors;
  const color = tone === "error" ? t.error : t.foreground;
  const bg = tone === "error" ? `${t.error}18` : t.inputSurface;

  return (
    <View style={[bannerStyles.wrap, { backgroundColor: bg }]}>
      <Text style={[bannerStyles.text, { color }]}>{text}</Text>
    </View>
  );
}

export function previewStatusText(port: PortEntry): string {
  if (!port.active) return "Offline";
  if (port.is_previewable_http) {
    return port.last_probe_ms
      ? `HTTP ready · ${port.last_probe_ms}ms`
      : "HTTP ready";
  }

  switch (port.probe_status) {
    case "timeout":
      return "Probe timeout";
    case "conn_refused":
      return "Connection refused";
    case "non_http":
      return "Non-HTTP listener";
    default:
      return "Probe failed";
  }
}

export async function pollOAuthUntilDone(
  provider: string,
  getOAuthStatus: (
    provider: string,
  ) => Promise<{ has_token: boolean; flow_active: boolean }>,
) {
  const deadline = Date.now() + 120_000;
  while (Date.now() < deadline) {
    const status = await getOAuthStatus(provider);
    if (status.has_token || !status.flow_active) {
      return status;
    }
    await new Promise((resolve) => setTimeout(resolve, 2_000));
  }

  return getOAuthStatus(provider);
}

const bannerStyles = StyleSheet.create({
  wrap: {
    marginHorizontal: 20,
    marginVertical: 8,
    borderRadius: 14,
    paddingHorizontal: 14,
    paddingVertical: 11,
  },
  text: {
    fontSize: 13.5,
    lineHeight: 19,
  },
});
