import { memo, useEffect, useMemo, useState } from "react";
import {
  ActivityIndicator,
  Image,
  Platform,
  Pressable,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { ImageOff, RefreshCw } from "lucide-react-native";
import { SvgXml } from "react-native-svg";
import { useThemeContext } from "../../hooks/useTheme";
import { useConnection } from "../../hooks/useConnection";
import { useWorkspaceStore } from "../../hooks/useStores";
import * as Haptics from "../../platform/haptics";
import { resolveMarkdownImageTarget } from "./markdownImageSource";

export interface MarkdownImagePreviewPayload {
  uri: string;
  headers?: Record<string, string>;
  title?: string;
}

interface MarkdownImageProps {
  rawUri: string;
  title?: string;
  onOpenPreview: (payload: MarkdownImagePreviewPayload) => void;
  onOpenSvg?: (path: string, content: string, title?: string) => void;
}

const DEFAULT_ASPECT_RATIO = 16 / 9;
const MIN_ASPECT_RATIO = 0.65;
const MAX_ASPECT_RATIO = 2.4;

function clampAspectRatio(width: number, height: number): number {
  if (!Number.isFinite(width) || !Number.isFinite(height) || width <= 0 || height <= 0) {
    return DEFAULT_ASPECT_RATIO;
  }
  return Math.max(MIN_ASPECT_RATIO, Math.min(MAX_ASPECT_RATIO, width / height));
}

function MarkdownImageComponent({
  rawUri,
  title,
  onOpenPreview,
  onOpenSvg,
}: MarkdownImageProps) {
  const { theme } = useThemeContext();
  const { client } = useConnection();
  const workingDir = useWorkspaceStore((state) => state.directory, "code") ?? null;
  const t = theme.colors;

  const [retryTick, setRetryTick] = useState(0);
  const [aspectRatio, setAspectRatio] = useState(DEFAULT_ASPECT_RATIO);
  const [loaded, setLoaded] = useState(false);
  const [failed, setFailed] = useState(false);
  const [svgXml, setSvgXml] = useState<string | null>(null);
  const [webBlobUri, setWebBlobUri] = useState<string | null>(null);

  const target = useMemo(
    () => resolveMarkdownImageTarget(rawUri, workingDir),
    [rawUri, workingDir],
  );

  const nativeSource = useMemo(() => {
    if (!target) return null;
    if (target.kind === "external") {
      return { uri: target.uri };
    }
    if (!client) return null;
    return client.getFilePreviewSource(target.path);
  }, [client, target]);

  // Reset visual state whenever the target or retry changes.
  useEffect(() => {
    setLoaded(false);
    setFailed(false);
    setSvgXml(null);
  }, [rawUri, workingDir, retryTick]);

  // Load workspace SVG text so react-native-svg can render it inline natively.
  useEffect(() => {
    if (!target || target.kind !== "workspace" || !target.isSvg || !client) {
      return;
    }
    let cancelled = false;
    void client
      .getFile(target.path)
      .then((file) => {
        if (cancelled) return;
        setSvgXml(file.content);
        setLoaded(true);
      })
      .catch(() => {
        if (cancelled) return;
        setFailed(true);
      });
    return () => {
      cancelled = true;
    };
  }, [client, retryTick, target]);

  // On web, <img> cannot attach Bearer auth headers or override text/plain
  // MIME from older servers, so fetch authenticated bytes into a typed Blob URL.
  useEffect(() => {
    if (Platform.OS !== "web") {
      setWebBlobUri(null);
      return;
    }
    if (!target || target.kind !== "workspace" || target.isSvg || !nativeSource) {
      setWebBlobUri(null);
      return;
    }
    let cancelled = false;
    let createdUrl: string | null = null;
    void fetch(nativeSource.uri, {
      headers: nativeSource.headers,
      credentials: "omit",
    })
      .then(async (res) => {
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        const buffer = await res.arrayBuffer();
        const blob = new Blob([buffer], { type: target.mimeType });
        createdUrl = URL.createObjectURL(blob);
        if (!cancelled) {
          setWebBlobUri(createdUrl);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setWebBlobUri(null);
          setFailed(true);
        }
      });
    return () => {
      cancelled = true;
      if (createdUrl) {
        URL.revokeObjectURL(createdUrl);
      }
    };
  }, [nativeSource, retryTick, target]);

  if (!target) return null;

  const displayLabel =
    title || (target.kind === "workspace" ? target.filename : "Image");

  if (target.kind === "workspace" && !client) {
    return (
      <View style={[styles.fallback, { backgroundColor: t.surface }]}>
        <ImageOff size={16} color={t.mutedForeground} strokeWidth={1.8} />
        <Text
          numberOfLines={2}
          style={[styles.fallbackText, { color: t.mutedForeground }]}
        >
          Connect to your server to load {target.filename}
        </Text>
      </View>
    );
  }

  if (failed) {
    return (
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={`Retry loading ${displayLabel}`}
        onPress={(event) => {
          event.stopPropagation();
          void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
          setRetryTick((tick) => tick + 1);
        }}
        style={({ pressed }) => [
          styles.fallback,
          {
            backgroundColor: t.surface,
            opacity: pressed ? 0.72 : 1,
          },
        ]}
      >
        <ImageOff size={16} color={t.mutedForeground} strokeWidth={1.8} />
        <Text
          numberOfLines={2}
          style={[styles.fallbackText, { color: t.mutedForeground }]}
        >
          Could not load {target.kind === "workspace" ? target.filename : displayLabel}
        </Text>
        <RefreshCw size={14} color={t.foreground} strokeWidth={1.9} />
      </Pressable>
    );
  }

  if (target.kind === "workspace" && target.isSvg) {
    return (
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={displayLabel}
        onPress={(event) => {
          event.stopPropagation();
          if (!svgXml || !onOpenSvg) return;
          void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
          onOpenSvg(target.path, svgXml, title || target.filename);
        }}
        style={({ pressed }) => [
          styles.frame,
          {
            backgroundColor: t.surface,
            opacity: pressed ? 0.88 : 1,
          },
        ]}
      >
        <View style={styles.svgStage}>
          {svgXml ? (
            <SvgXml xml={svgXml} width="100%" height={240} />
          ) : (
            <ActivityIndicator size="small" color={t.pulse} />
          )}
        </View>
      </Pressable>
    );
  }

  const effectiveSource =
    Platform.OS === "web" && target.kind === "workspace"
      ? webBlobUri
        ? { uri: webBlobUri }
        : null
      : nativeSource;

  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={displayLabel}
      onPress={(event) => {
        event.stopPropagation();
        if (!effectiveSource) return;
        void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
        onOpenPreview({
          uri: effectiveSource.uri,
          headers:
            "headers" in effectiveSource ? effectiveSource.headers : undefined,
          title: displayLabel,
        });
      }}
      style={({ pressed }) => [
        styles.frame,
        {
          backgroundColor: t.surface,
          opacity: pressed ? 0.88 : 1,
        },
      ]}
    >
      <View style={[styles.mediaBox, { aspectRatio }]}>
        {!loaded ? (
          <View style={styles.loadingOverlay}>
            <ActivityIndicator size="small" color={t.pulse} />
          </View>
        ) : null}
        {effectiveSource ? (
          <Image
            key={`${effectiveSource.uri}:${retryTick}`}
            source={effectiveSource}
            style={styles.image}
            resizeMode="contain"
            accessibilityLabel={displayLabel}
            onLoad={(event) => {
              const source = event.nativeEvent?.source;
              if (source?.width && source?.height) {
                setAspectRatio(clampAspectRatio(source.width, source.height));
              }
              setLoaded(true);
            }}
            onError={() => {
              setFailed(true);
            }}
          />
        ) : null}
      </View>
    </Pressable>
  );
}

export const MarkdownImage = memo(MarkdownImageComponent);

const styles = StyleSheet.create({
  frame: {
    width: "100%",
    marginVertical: 8,
    borderRadius: 14,
    overflow: "hidden",
  },
  mediaBox: {
    width: "100%",
    maxHeight: 360,
    minHeight: 120,
    alignItems: "center",
    justifyContent: "center",
  },
  image: {
    width: "100%",
    height: "100%",
  },
  svgStage: {
    width: "100%",
    minHeight: 160,
    maxHeight: 300,
    padding: 14,
    alignItems: "center",
    justifyContent: "center",
  },
  loadingOverlay: {
    ...StyleSheet.absoluteFillObject,
    alignItems: "center",
    justifyContent: "center",
  },
  fallback: {
    width: "100%",
    marginVertical: 8,
    borderRadius: 14,
    paddingHorizontal: 14,
    paddingVertical: 14,
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
  },
  fallbackText: {
    flex: 1,
    fontSize: 13.5,
    lineHeight: 19,
  },
});
