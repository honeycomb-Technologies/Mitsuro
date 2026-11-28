import { memo, useState } from "react";
import { Pressable, StyleSheet, Text, View } from "react-native";
import { ChevronRight } from "lucide-react-native";
import { useThemeContext } from "../../hooks/useTheme";
import * as Haptics from "../../platform/haptics";
import {
  type ArtifactItem,
  artifactKindLabel,
} from "./artifactModel";
import {
  ArtifactFullscreenModal,
  ArtifactKindIcon,
  artifactKindAccent,
} from "./ArtifactViewer";

interface InlineArtifactCardProps {
  artifact: ArtifactItem;
}

function InlineArtifactCardComponent({ artifact }: InlineArtifactCardProps) {
  const { theme } = useThemeContext();
  const t = theme.colors;
  const [viewerOpen, setViewerOpen] = useState(false);
  const accent = artifactKindAccent(artifact.kind, t);
  const kindLabel = artifactKindLabel(artifact.kind, artifact.language);
  const meta = artifact.lineCount > 0 ? `${kindLabel} · ${artifact.lineCount} lines` : kindLabel;

  return (
    <>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={`Open ${kindLabel} artifact ${artifact.title}`}
        onPress={() => {
          void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
          setViewerOpen(true);
        }}
        style={({ pressed }) => [
          styles.card,
          {
            backgroundColor: t.surface,
            borderColor: pressed ? `${accent}66` : t.border,
            opacity: pressed ? 0.88 : 1,
          },
        ]}
      >
        <ArtifactKindIcon kind={artifact.kind} size={16} color={accent} />

        <View style={styles.copy}>
          <Text
            numberOfLines={1}
            style={[styles.title, { color: t.foreground }]}
          >
            {artifact.title}
          </Text>
          <Text
            numberOfLines={1}
            style={[styles.subtitle, { color: t.mutedForeground }]}
          >
            {meta}
          </Text>
        </View>

        <ChevronRight size={15} color={t.mutedForeground} strokeWidth={1.8} />
      </Pressable>

      <ArtifactFullscreenModal
        artifact={artifact}
        visible={viewerOpen}
        onClose={() => setViewerOpen(false)}
      />
    </>
  );
}

export const InlineArtifactCard = memo(InlineArtifactCardComponent);

const styles = StyleSheet.create({
  card: {
    marginVertical: 5,
    paddingHorizontal: 12,
    paddingVertical: 9,
    borderRadius: 12,
    borderWidth: StyleSheet.hairlineWidth,
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
  },
  copy: {
    flex: 1,
    minWidth: 0,
    gap: 1,
  },
  title: {
    fontSize: 13.5,
    fontWeight: "600",
    lineHeight: 18,
  },
  subtitle: {
    fontSize: 11.5,
  },
});
