import { useMemo, useState } from "react";
import { Check, Copy, Maximize2 } from "lucide-react-native";
import { Pressable, ScrollView, StyleSheet, Text, View } from "react-native";
import { WebView } from "react-native-webview";
import { useThemeContext } from "../../hooks/useTheme";
import * as Clipboard from "../../platform/clipboard";
import * as Haptics from "../../platform/haptics";
import { buildArtifactPreviewHtml } from "../artifacts/artifactModel";

interface HtmlPreviewProps {
  html: string;
  onOpenArtifact?: () => void;
}

export function HtmlPreview({ html, onOpenArtifact }: HtmlPreviewProps) {
  const { theme } = useThemeContext();
  const t = theme.colors;
  const [showSource, setShowSource] = useState(false);
  const [copied, setCopied] = useState(false);
  const previewHtml = useMemo(
    () =>
      buildArtifactPreviewHtml(
        { kind: "html", content: html, title: "HTML Preview" },
        theme.scheme,
      ),
    [html, theme.scheme],
  );

  const copySource = () => {
    void Clipboard.setStringAsync(html);
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    setCopied(true);
    setTimeout(() => setCopied(false), 1200);
  };

  return (
    <View
      style={[
        styles.container,
        { backgroundColor: t.surface, borderColor: t.border },
      ]}
    >
      <View style={[styles.header, { borderBottomColor: t.border }]}>
        <Text style={[styles.label, { color: t.warning }]}>HTML</Text>
        <View style={styles.actions}>
          <PreviewButton
            active={!showSource}
            label="Preview"
            onPress={() => setShowSource(false)}
            colors={t}
          />
          <PreviewButton
            active={showSource}
            label="Code"
            onPress={() => setShowSource(true)}
            colors={t}
          />
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={copied ? "HTML copied" : "Copy HTML"}
            onPress={copySource}
            hitSlop={6}
            style={({ pressed }) => [
              styles.iconAction,
              pressed && styles.pressed,
            ]}
          >
            {copied ? (
              <Check size={13} color={t.success} strokeWidth={2.2} />
            ) : (
              <Copy size={13} color={t.mutedForeground} strokeWidth={1.8} />
            )}
          </Pressable>
          {onOpenArtifact ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Open HTML artifact fullscreen"
              onPress={() => {
                void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
                onOpenArtifact();
              }}
              hitSlop={6}
              style={({ pressed }) => [
                styles.iconAction,
                pressed && styles.pressed,
              ]}
            >
              <Maximize2 size={13} color={t.pulse} strokeWidth={1.8} />
            </Pressable>
          ) : null}
        </View>
      </View>

      {showSource ? (
        <ScrollView
          horizontal
          nestedScrollEnabled
          contentContainerStyle={styles.sourceContent}
        >
          <Text style={[styles.source, { color: t.foreground }]} selectable>
            {html}
          </Text>
        </ScrollView>
      ) : (
        <WebView
          source={{ html: previewHtml, baseUrl: "about:blank" }}
          style={[styles.webView, { backgroundColor: t.background }]}
          containerStyle={[styles.webView, { backgroundColor: t.background }]}
          originWhitelist={["about:blank"]}
          nestedScrollEnabled
          javaScriptEnabled
          domStorageEnabled={false}
          incognito
          sharedCookiesEnabled={false}
          thirdPartyCookiesEnabled={false}
          allowFileAccess={false}
          allowFileAccessFromFileURLs={false}
          allowUniversalAccessFromFileURLs={false}
          setSupportMultipleWindows={false}
          onShouldStartLoadWithRequest={(request) =>
            request.url === "about:blank" || request.url === "about:blank#"
          }
        />
      )}
    </View>
  );
}

function PreviewButton({
  active,
  label,
  onPress,
  colors,
}: {
  active: boolean;
  label: string;
  onPress: () => void;
  colors: ReturnType<typeof useThemeContext>["theme"]["colors"];
}) {
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityState={{ selected: active }}
      onPress={onPress}
      style={({ pressed }) => [
        styles.action,
        active && { backgroundColor: colors.muted },
        pressed && styles.pressed,
      ]}
    >
      <Text
        style={[
          styles.actionLabel,
          { color: active ? colors.foreground : colors.mutedForeground },
        ]}
      >
        {label}
      </Text>
    </Pressable>
  );
}

const styles = StyleSheet.create({
  container: {
    width: "100%",
    marginVertical: 6,
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 10,
    overflow: "hidden",
  },
  header: {
    minHeight: 38,
    paddingHorizontal: 10,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    borderBottomWidth: StyleSheet.hairlineWidth,
  },
  label: {
    fontSize: 11,
    fontFamily: "Courier",
    fontWeight: "600",
  },
  actions: {
    flexDirection: "row",
    alignItems: "center",
    gap: 2,
  },
  action: {
    minHeight: 26,
    paddingHorizontal: 8,
    borderRadius: 6,
    flexDirection: "row",
    alignItems: "center",
  },
  iconAction: {
    width: 28,
    height: 28,
    borderRadius: 6,
    alignItems: "center",
    justifyContent: "center",
  },
  actionLabel: {
    fontSize: 11,
    fontWeight: "500",
  },
  pressed: {
    opacity: 0.62,
  },
  sourceContent: {
    minWidth: "100%",
    minHeight: 180,
    padding: 12,
  },
  source: {
    fontFamily: "Courier",
    fontSize: 13,
    lineHeight: 19,
  },
  webView: {
    width: "100%",
    height: 360,
    backgroundColor: "#fff",
  },
});
