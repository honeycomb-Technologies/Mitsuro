import { memo } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { Folder, GitBranch } from 'lucide-react-native';
import Svg, { Circle } from 'react-native-svg';

const GAUGE_SIZE = 28;
const GAUGE_TOP_GAP = 4;
const META_ROW_HEIGHT = 24;

export interface ChatBarMetaRowProps {
  isDesktop: boolean;
  gaugeTokens: number;
  gaugeRadius: number;
  gaugeStroke: number;
  gaugeCircumference: number;
  gaugeOffset: number;
  gaugeColor: string;
  foreground?: string;
  thinkingColor?: string;
  mutedForeground: string;
  workspaceContext: { hasBranch: boolean; label: string } | null;
  onWorkspacePress?: () => void;
  currentModelLabel: string;
  thinkingLabel: string;
  remoteTypist?: string | null;
  pillBackground?: string;
  pillBorder?: string;
}

function ChatBarMetaRowComponent({
  isDesktop,
  gaugeTokens,
  gaugeRadius,
  gaugeStroke,
  gaugeCircumference,
  gaugeOffset,
  gaugeColor,
  foreground,
  thinkingColor,
  mutedForeground,
  workspaceContext,
  onWorkspacePress,
  currentModelLabel,
  thinkingLabel,
  remoteTypist,
  pillBackground,
  pillBorder,
}: ChatBarMetaRowProps) {
  const modelColor = foreground ?? mutedForeground;
  const accentColor = thinkingColor ?? mutedForeground;
  const chipStyle = pillBackground
    ? {
        backgroundColor: pillBackground,
        borderColor: pillBorder ?? 'transparent',
        borderWidth: StyleSheet.hairlineWidth,
      }
    : null;
  return (
    <View
      pointerEvents={onWorkspacePress && workspaceContext && !remoteTypist ? 'box-none' : 'none'}
      style={[styles.metaRow, !isDesktop && styles.metaRowMobile]}
    >
      {isDesktop || workspaceContext || remoteTypist ? (
        <View
          pointerEvents={onWorkspacePress && workspaceContext && !remoteTypist ? 'box-none' : 'none'}
          style={styles.metaLeft}
        >
          {isDesktop ? (
            <View style={styles.gaugeRing}>
              <Svg width={GAUGE_SIZE} height={GAUGE_SIZE}>
                <Circle
                  cx={GAUGE_SIZE / 2}
                  cy={GAUGE_SIZE / 2}
                  r={gaugeRadius}
                  stroke={`${mutedForeground}26`}
                  strokeWidth={gaugeStroke}
                  fill="none"
                />
                <Circle
                  cx={GAUGE_SIZE / 2}
                  cy={GAUGE_SIZE / 2}
                  r={gaugeRadius}
                  stroke={gaugeColor}
                  strokeWidth={gaugeStroke}
                  fill="none"
                  strokeDasharray={`${gaugeCircumference}`}
                  strokeDashoffset={gaugeOffset}
                  strokeLinecap="round"
                  rotation={-90}
                  origin={`${GAUGE_SIZE / 2}, ${GAUGE_SIZE / 2}`}
                />
              </Svg>
              <Text style={[styles.gaugeLabel, { color: mutedForeground }]}>
                {gaugeTokens >= 1000
                  ? `${(gaugeTokens / 1000).toFixed(0)}k`
                  : gaugeTokens}
              </Text>
            </View>
          ) : null}
          {remoteTypist ? (
            <View style={[styles.metaWorkspace, chipStyle && styles.metaChip, chipStyle]}>
              <View
                style={{
                  width: 6,
                  height: 6,
                  borderRadius: 3,
                  backgroundColor: accentColor,
                }}
              />
              <Text
                style={[styles.metaWorkspaceText, { color: accentColor }]}
                numberOfLines={1}
              >
                {`Live from ${remoteTypist}`}
              </Text>
            </View>
          ) : workspaceContext ? (
            onWorkspacePress ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={`Git and changes for ${workspaceContext.label}`}
                hitSlop={6}
                onPress={onWorkspacePress}
                style={({ pressed }) => [
                  styles.metaWorkspace,
                  chipStyle && styles.metaChip,
                  chipStyle,
                  pressed && { opacity: 0.72 },
                ]}
              >
                {workspaceContext.hasBranch ? (
                  <GitBranch size={12} color={accentColor} strokeWidth={1.9} />
                ) : (
                  <Folder size={12} color={accentColor} strokeWidth={1.9} />
                )}
                <Text
                  style={[styles.metaWorkspaceText, { color: mutedForeground }]}
                  numberOfLines={1}
                >
                  {workspaceContext.label}
                </Text>
              </Pressable>
            ) : (
              <View style={[styles.metaWorkspace, chipStyle && styles.metaChip, chipStyle]}>
                {workspaceContext.hasBranch ? (
                  <GitBranch size={12} color={accentColor} strokeWidth={1.9} />
                ) : (
                  <Folder size={12} color={accentColor} strokeWidth={1.9} />
                )}
                <Text
                  style={[styles.metaWorkspaceText, { color: mutedForeground }]}
                  numberOfLines={1}
                >
                  {workspaceContext.label}
                </Text>
              </View>
            )
          ) : null}
        </View>
      ) : null}
      <View pointerEvents="none" style={styles.metaRight}>
        <View style={[styles.metaRightChip, chipStyle && styles.metaChip, chipStyle]}>
          <Text
            style={[styles.metaModel, { color: modelColor }]}
            numberOfLines={1}
          >
            {currentModelLabel}
          </Text>
          <Text
            style={[styles.metaDivider, { color: `${mutedForeground}70` }]}
            numberOfLines={1}
          >
            ·
          </Text>
          <Text
            style={[styles.metaThinking, { color: accentColor }]}
            numberOfLines={1}
          >
            {thinkingLabel}
          </Text>
        </View>
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  metaRow: {
    height: META_ROW_HEIGHT + GAUGE_TOP_GAP,
    paddingTop: GAUGE_TOP_GAP,
    paddingHorizontal: 4,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
  },
  metaRowMobile: { paddingHorizontal: 18 },
  metaLeft: {
    flex: 1,
    maxWidth: '52%',
    minWidth: 0,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
  },
  metaRight: {
    flex: 1,
    minWidth: 0,
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'flex-end',
  },
  metaRightChip: {
    flexShrink: 1,
    minWidth: 0,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 6,
  },
  metaChip: {
    borderRadius: 9,
    paddingHorizontal: 8,
    paddingVertical: 2,
  },
  metaWorkspace: {
    flex: 1,
    minWidth: 0,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 5,
  },
  metaWorkspaceText: {
    flex: 1,
    minWidth: 0,
    fontSize: 12.5,
    fontWeight: '600',
    letterSpacing: 0,
  },
  metaModel: {
    flexShrink: 1,
    minWidth: 0,
    fontSize: 12.5,
    fontWeight: '700',
    letterSpacing: 0,
    textAlign: 'right',
  },
  metaDivider: {
    flexShrink: 0,
    fontSize: 12.5,
    fontWeight: '600',
    letterSpacing: 0,
  },
  metaThinking: {
    flexShrink: 0,
    fontSize: 12.5,
    fontWeight: '700',
    letterSpacing: 0,
  },
  gaugeRing: {
    width: GAUGE_SIZE,
    height: GAUGE_SIZE,
    alignItems: 'center',
    justifyContent: 'center',
  },
  gaugeLabel: {
    position: 'absolute',
    fontSize: 7,
    fontWeight: '600',
    letterSpacing: 0,
  },
});

export const ChatBarMetaRow = memo(ChatBarMetaRowComponent);
