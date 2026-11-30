import {
  compactServerHost,
  filterSettingsSearch,
  formatNotificationLabel,
  formatSchemeLabel,
} from "../components/settings/settingsCatalog.ts";

declare const Deno: {
  test(name: string, fn: () => void | Promise<void>): void;
};

function assertEquals<T>(actual: T, expected: T, message: string) {
  if (!Object.is(actual, expected)) {
    throw new Error(`${message}\nexpected: ${String(expected)}\nactual: ${String(actual)}`);
  }
}

Deno.test("filterSettingsSearch matches section keywords and live provider names", () => {
  const qrHits = filterSettingsSearch("qr");
  assertEquals(qrHits.length > 0, true, "QR query should find device pairing");
  assertEquals(qrHits[0]?.section, "connection", "QR search resolves to connection section");

  const providerHits = filterSettingsSearch("Anthro", ["Anthropic", "OpenAI"]);
  assertEquals(
    providerHits.some((hit) => hit.id === "provider:Anthropic" && hit.section === "providers"),
    true,
    "live provider name should appear in settings search results",
  );

  assertEquals(
    filterSettingsSearch("   ").length,
    0,
    "blank search query should return empty results",
  );
});

Deno.test("compactServerHost and label formatters produce terse human copy", () => {
  assertEquals(
    compactServerHost("https://honey.tail52.ts.net:8443/"),
    "honey.tail52.ts.net",
    "URL should simplify to clean hostname",
  );
  assertEquals(
    compactServerHost(null),
    undefined,
    "null host returns undefined",
  );
  assertEquals(formatSchemeLabel("dark"), "Dark", "dark label");
  assertEquals(formatSchemeLabel("system"), "System", "system label");
  assertEquals(formatNotificationLabel("important"), "Important", "important label");
});
