export type SettingsSectionKey =
  | "connection"
  | "providers"
  | "skills"
  | "preview"
  | "notifications"
  | "appearance"
  | "about";

export interface SettingsSearchEntry {
  id: string;
  section: SettingsSectionKey;
  title: string;
  sectionLabel: string;
  keywords: string[];
}

export const SETTINGS_SEARCH_INDEX: ReadonlyArray<SettingsSearchEntry> = [
  {
    id: "connection-status",
    section: "connection",
    title: "Server connection",
    sectionLabel: "Connection",
    keywords: ["server", "url", "host", "reconnect", "disconnect", "token", "tailscale"],
  },
  {
    id: "connection-pair",
    section: "connection",
    title: "Pair a device",
    sectionLabel: "Connection",
    keywords: ["qr", "scan", "code", "device", "pair", "link", "revoke"],
  },
  {
    id: "providers-cloud",
    section: "providers",
    title: "AI Providers & API keys",
    sectionLabel: "AI Providers",
    keywords: ["openai", "anthropic", "claude", "gemini", "grok", "xai", "oauth", "key", "models", "ollama", "local"],
  },
  {
    id: "skills-mcp",
    section: "skills",
    title: "Skills & MCP servers",
    sectionLabel: "Skills & Tools",
    keywords: ["skill", "mcp", "tool", "server", "plugin", "extension", "enable"],
  },
  {
    id: "preview-ports",
    section: "preview",
    title: "Port forwarding & probe timing",
    sectionLabel: "Preview & Ports",
    keywords: ["port", "preview", "proxy", "http", "localhost", "pin", "timeout", "refresh"],
  },
  {
    id: "notifications-level",
    section: "notifications",
    title: "Push notifications",
    sectionLabel: "Notifications",
    keywords: ["alert", "push", "silent", "important", "all", "bell"],
  },
  {
    id: "appearance-theme",
    section: "appearance",
    title: "Theme & appearance",
    sectionLabel: "Appearance",
    keywords: ["dark", "light", "system", "theme", "color", "glass", "graphite"],
  },
  {
    id: "about-mitsuro",
    section: "about",
    title: "About Mitsuro",
    sectionLabel: "About",
    keywords: ["version", "honeycomb", "about", "info"],
  },
];

export function filterSettingsSearch(
  query: string,
  providerNames: ReadonlyArray<string> = [],
): SettingsSearchEntry[] {
  const normalized = query.trim().toLowerCase();
  if (!normalized) return [];

  const matches: SettingsSearchEntry[] = [];
  for (const entry of SETTINGS_SEARCH_INDEX) {
    const haystack = `${entry.title} ${entry.sectionLabel} ${entry.keywords.join(" ")}`.toLowerCase();
    if (haystack.includes(normalized)) {
      matches.push(entry);
    }
  }

  for (const name of providerNames) {
    if (name.toLowerCase().includes(normalized)) {
      matches.push({
        id: `provider:${name}`,
        section: "providers",
        title: name,
        sectionLabel: "AI Providers",
        keywords: [],
      });
    }
  }
  return matches;
}

/**
 * Format a raw server URL (`https://honey.tail52.ts.net:8443/`) into a calm,
 * concise host label (`honey.tail52.ts.net`) for right-aligned list values.
 */
export function compactServerHost(serverUrl?: string | null): string | undefined {
  if (!serverUrl) return undefined;
  const trimmed = serverUrl.trim();
  if (!trimmed) return undefined;
  try {
    const parsed = new URL(trimmed);
    return parsed.hostname || trimmed;
  } catch {
    return trimmed.replace(/^https?:\/\//i, "").replace(/\/.*$/, "");
  }
}

export function formatSchemeLabel(scheme: string): string {
  switch (scheme) {
    case "dark":
      return "Dark";
    case "light":
      return "Light";
    default:
      return "System";
  }
}

export function formatNotificationLabel(level: string): string {
  switch (level) {
    case "all":
      return "All";
    case "silent":
      return "Silent";
    default:
      return "Important";
  }
}
