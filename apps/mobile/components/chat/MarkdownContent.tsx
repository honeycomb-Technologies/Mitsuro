import { memo, useCallback, useMemo, useState } from 'react';
import { Alert, StyleSheet, Text, View, Pressable, Linking, ScrollView } from 'react-native';
import Markdown from '@ronradtke/react-native-markdown-display';
import * as Clipboard from '../../platform/clipboard';
import * as Haptics from '../../platform/haptics';
import { Check, Copy, Maximize2 } from 'lucide-react-native';
import { useThemeContext } from '../../hooks/useTheme';
import { useConnection } from '../../hooks/useConnection';
import { useWorkspaceStore } from '../../hooks/useStores';
import { ImagePreviewModal } from './ImagePreviewModal';
import {
  MarkdownImage,
  type MarkdownImagePreviewPayload,
} from './MarkdownImage';
import { HtmlPreview } from './HtmlPreview';
import {
  hasClosedHtmlFence,
  isHtmlPreviewLanguage,
} from './htmlPreviewModel';
import { canRenderAsPlainChatText } from './markdownFastPath';
import {
  type ArtifactItem,
  artifactKindLabel,
  buildWorkspaceFileArtifact,
  classifyArtifactContent,
  isWorkspaceApkPath,
  isWorkspaceBinaryPath,
  isWorkspaceHtmlPath,
  isWorkspaceImagePath,
  isWorkspacePdfPath,
  isWorkspaceVideoPath,
  parseWorkspaceFileLink,
} from '../artifacts/artifactModel';
import { InlineArtifactCard } from '../artifacts/InlineArtifactCard';
import { ArtifactFullscreenModal } from '../artifacts/ArtifactViewer';

const SUBSTANTIAL_CODE_ARTIFACT_LINES = 14;

interface MarkdownContentProps {
  content: string;
  isUser?: boolean;
}

function buildInlineCodeArtifact(
  code: string,
  language: string,
  nodeKey: unknown,
): ArtifactItem {
  const classified = classifyArtifactContent(code, language);
  const lineCount = code ? code.split('\n').length : 0;
  const kindLabel = artifactKindLabel(classified.kind, classified.language);
  let title = `${kindLabel} Artifact`;

  if (classified.kind === 'html' || classified.kind === 'svg') {
    const titleMatch = classified.body.match(/<title[^>]*>([^<]+)<\/title>/i)
      ?? classified.body.match(/<h1[^>]*>([^<]+)<\/h1>/i);
    if (titleMatch?.[1]?.trim()) {
      title = titleMatch[1].trim().slice(0, 72);
    } else {
      title = classified.kind === 'html' ? 'Interactive HTML' : 'SVG Graphic';
    }
  } else if (classified.kind === 'diagram') {
    title = 'Diagram';
  } else {
    const firstLine = classified.body.split('\n')[0]?.trim() ?? '';
    const fileMatch = firstLine.match(
      /^(?:\/\/|#|\/\*|<!--)\s*([A-Za-z0-9._/-]+\.[A-Za-z0-9]{1,8})/,
    );
    if (fileMatch?.[1]) {
      title = fileMatch[1];
    } else {
      const symbolMatch = classified.body.match(
        /(?:export\s+)?(?:default\s+)?(?:async\s+)?(?:function|class|interface|type|struct|enum|fn|def|const)\s+([A-Za-z_][A-Za-z0-9_]*)/,
      );
      if (symbolMatch?.[1]) {
        title = symbolMatch[1];
      }
    }
  }

  return {
    id: `inline:${String(nodeKey ?? '0')}`,
    title,
    summary: `${kindLabel} · ${lineCount} lines`,
    kind: classified.kind,
    language: classified.language,
    content: classified.body,
    tags: classified.language ? [classified.language] : [classified.kind],
    sources: [],
    source: 'session',
    createdAt: new Date().toISOString(),
    lineCount,
  };
}

export const MarkdownContent = memo(function MarkdownContent({ content, isUser }: MarkdownContentProps) {
  const { theme } = useThemeContext();
  const { client } = useConnection();
  const workingDir = useWorkspaceStore((state) => state.directory, 'code') ?? null;
  const t = theme.colors;
  const [previewImage, setPreviewImage] = useState<MarkdownImagePreviewPayload | null>(null);
  const [activeArtifact, setActiveArtifact] = useState<ArtifactItem | null>(null);
  const [copiedCodeKey, setCopiedCodeKey] = useState<unknown>(null);
  const renderContent = stabilizeStreamingMarkdown(content);
  const renderAsPlainText = canRenderAsPlainChatText(renderContent);
  const fenceClosed = useMemo(() => hasClosedHtmlFence(content), [content]);

  const handleLink = useCallback((url: string) => {
    const workspacePath = parseWorkspaceFileLink(url, workingDir);
    if (workspacePath) {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
      if (!client) {
        Alert.alert(
          'Not connected',
          'Connect to your Mitsuro server to open workspace files.',
        );
        return false;
      }
      if (isWorkspaceImagePath(workspacePath)) {
        const preview = client.getFilePreviewSource(workspacePath);
        const title = workspacePath.split('/').pop() || workspacePath;
        setPreviewImage({
          uri: preview.uri,
          headers: preview.headers,
          title,
        });
        return false;
      }

      if (isWorkspaceHtmlPath(workspacePath)) {
        const title = workspacePath.split('/').pop() || workspacePath;
        void client
          .createFilePreviewGrant(workspacePath, workingDir)
          .then(async (grant) => {
            let sourceContent = '';
            try {
              const file = await client.getFile(workspacePath);
              sourceContent = file.content;
            } catch {
              // Multi-file preview works directly from grant.url even without raw text.
            }
            const baseArtifact = sourceContent
              ? buildWorkspaceFileArtifact(workspacePath, sourceContent)
              : {
                  id: `file:${workspacePath}`,
                  title: grant.fileName || title,
                  summary: grant.fileName || title,
                  kind: 'html' as const,
                  language: 'html',
                  content: '',
                  tags: ['html', grant.fileName || title],
                  sources: [workspacePath],
                  source: 'session' as const,
                  createdAt: new Date().toISOString(),
                  lineCount: 0,
                };
            setActiveArtifact({
              ...baseArtifact,
              kind: 'html',
              workspacePath,
              previewUrl: grant.url,
              downloadUrl: grant.downloadUrl,
              allowedUrlPrefix: grant.allowedUrlPrefix,
              sizeBytes: grant.size,
            });
          })
          .catch((cause) => {
            Alert.alert(
              'Could not open HTML preview',
              cause instanceof Error
                ? cause.message
                : 'Unable to open workspace HTML file.',
            );
          });
        return false;
      }

      if (isWorkspacePdfPath(workspacePath)) {
        const title = workspacePath.split('/').pop() || workspacePath;
        void client
          .createFilePreviewGrant(workspacePath, workingDir)
          .then((grant) => {
            setActiveArtifact({
              id: `pdf:${workspacePath}`,
              title: grant.fileName || title,
              summary: grant.fileName || title,
              kind: 'pdf',
              language: 'pdf',
              content: '',
              tags: ['pdf', grant.fileName || title],
              sources: [workspacePath],
              source: 'session',
              workspacePath,
              previewUrl: grant.url,
              downloadUrl: grant.downloadUrl,
              allowedUrlPrefix: grant.allowedUrlPrefix,
              sizeBytes: grant.size,
              createdAt: new Date().toISOString(),
              lineCount: 0,
            });
          })
          .catch((cause) => {
            Alert.alert(
              'Could not open PDF',
              cause instanceof Error
                ? cause.message
                : 'Unable to open workspace PDF file.',
            );
          });
        return false;
      }

      if (isWorkspaceVideoPath(workspacePath)) {
        const title = workspacePath.split('/').pop() || workspacePath;
        const ext = title.includes('.') ? title.split('.').pop()?.toLowerCase() ?? 'mp4' : 'mp4';
        void client
          .createFilePreviewGrant(workspacePath, workingDir)
          .then((grant) => {
            setActiveArtifact({
              id: `video:${workspacePath}`,
              title: grant.fileName || title,
              summary: grant.fileName || title,
              kind: 'video',
              language: ext,
              content: '',
              tags: ['video', ext, grant.fileName || title],
              sources: [workspacePath],
              source: 'session',
              workspacePath,
              previewUrl: grant.url,
              downloadUrl: grant.downloadUrl,
              allowedUrlPrefix: grant.allowedUrlPrefix,
              sizeBytes: grant.size,
              createdAt: new Date().toISOString(),
              lineCount: 0,
            });
          })
          .catch((cause) => {
            Alert.alert(
              'Could not open video',
              cause instanceof Error
                ? cause.message
                : 'Unable to open workspace video file.',
            );
          });
        return false;
      }

      if (isWorkspaceApkPath(workspacePath) || isWorkspaceBinaryPath(workspacePath)) {
        const isApk = isWorkspaceApkPath(workspacePath);
        const title = workspacePath.split('/').pop() || workspacePath;
        const ext = title.includes('.') ? title.split('.').pop()?.toLowerCase() ?? 'bin' : 'bin';
        void client
          .createFilePreviewGrant(workspacePath, workingDir)
          .then((grant) => {
            setActiveArtifact({
              id: `${isApk ? 'apk' : 'binary'}:${workspacePath}`,
              title: grant.fileName || title,
              summary: grant.fileName || title,
              kind: isApk ? 'apk' : 'binary',
              language: isApk ? 'apk' : ext,
              content: '',
              tags: [isApk ? 'apk' : 'binary', ext, grant.fileName || title],
              sources: [workspacePath],
              source: 'session',
              workspacePath,
              previewUrl: grant.url,
              downloadUrl: grant.downloadUrl,
              allowedUrlPrefix: grant.allowedUrlPrefix,
              sizeBytes: grant.size,
              createdAt: new Date().toISOString(),
              lineCount: 0,
            });
          })
          .catch((cause) => {
            Alert.alert(
              isApk ? 'Could not open Android APK' : 'Could not open file',
              cause instanceof Error
                ? cause.message
                : 'Unable to prepare file download.',
            );
          });
        return false;
      }

      void client
        .getFile(workspacePath)
        .then((file) => {
          setActiveArtifact(
            buildWorkspaceFileArtifact(file.path || workspacePath, file.content),
          );
        })
        .catch(async (cause) => {
          const message = cause instanceof Error ? cause.message : '';
          if (/UTF-8|binary files/i.test(message)) {
            try {
              const grant = await client.createFilePreviewGrant(
                workspacePath,
                workingDir,
              );
              await Linking.openURL(grant.downloadUrl);
              return;
            } catch {
              // Fall through to alert below.
            }
          }
          Alert.alert(
            'Could not open file',
            message || 'Unable to load workspace file.',
          );
        });
      return false;
    }

    void Linking.openURL(url).catch(() => {});
    return false;
  }, [client, workingDir]);

  const styles = getStyles(t, isUser);
  const isDark = theme.scheme === 'dark';
  const inlineCodeStyle = useMemo(
    () => ({
      fontFamily: 'Courier',
      fontSize: 14,
      backgroundColor: isUser ? `${t.pulse}22` : t.surfaceElevated,
      color: isUser ? t.foreground : t.thinking,
      paddingHorizontal: 5,
      paddingVertical: 1,
      borderRadius: 5,
    }),
    [isUser, t.foreground, t.pulse, t.surfaceElevated, t.thinking],
  );

  const renderCodeBlock = useCallback((node: any, language = '') => {
    const code = stripTrailingCodeNewline(node?.content);
    const copied = copiedCodeKey === node.key;
    const normalizedLang = language.trim().split(/\s+/, 1)[0]?.toLowerCase() ?? '';

    if (!isUser && fenceClosed) {
      if (isHtmlPreviewLanguage(language)) {
        return (
          <HtmlPreview
            key={node.key}
            html={code}
            onOpenArtifact={() =>
              setActiveArtifact(buildInlineCodeArtifact(code, language, node.key))
            }
          />
        );
      }
      if (
        normalizedLang === 'svg' ||
        normalizedLang === 'image/svg+xml' ||
        normalizedLang === 'mermaid' ||
        normalizedLang === 'diagram'
      ) {
        return (
          <InlineArtifactCard
            key={node.key}
            artifact={buildInlineCodeArtifact(code, language, node.key)}
          />
        );
      }
    }

    const lineCount = code ? code.split('\n').length : 0;
    const canOpenAsArtifact = !isUser && fenceClosed && lineCount >= SUBSTANTIAL_CODE_ARTIFACT_LINES;

    return (
      <View
        key={node.key}
        style={[
          codeBlockStyles.container,
          {
            backgroundColor: t.codeSurface,
            borderColor: t.border,
          },
        ]}
      >
        <View
          style={[
            codeBlockStyles.header,
            {
              backgroundColor: isDark ? 'rgba(255,255,255,0.035)' : 'rgba(0,0,0,0.025)',
              borderBottomColor: t.border,
            },
          ]}
        >
          <Text style={[codeBlockStyles.lang, { color: t.thinking }]}>
            {normalizedLang || 'code'}
          </Text>
          <View style={codeBlockStyles.headerActions}>
            {canOpenAsArtifact ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel="Open code as artifact"
                onPress={() => {
                  void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
                  setActiveArtifact(buildInlineCodeArtifact(code, language, node.key));
                }}
                hitSlop={8}
                style={({ pressed }) => [
                  codeBlockStyles.copyButton,
                  pressed && codeBlockStyles.copyButtonPressed,
                ]}
              >
                <Maximize2 size={13} color={t.pulse} strokeWidth={1.9} />
              </Pressable>
            ) : null}
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={copied ? 'Code copied' : 'Copy code'}
              onPress={() => {
                void Clipboard.setStringAsync(code);
                void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
                setCopiedCodeKey(node.key);
                setTimeout(() => setCopiedCodeKey(null), 1200);
              }}
              hitSlop={8}
              style={({ pressed }) => [
                codeBlockStyles.copyButton,
                pressed && codeBlockStyles.copyButtonPressed,
              ]}
            >
              {copied ? (
                <Check size={13} color={t.success} strokeWidth={2.2} />
              ) : (
                <Copy size={13} color={t.mutedForeground} strokeWidth={1.6} />
              )}
            </Pressable>
          </View>
        </View>
        <ScrollView
          horizontal
          directionalLockEnabled
          nestedScrollEnabled
          showsHorizontalScrollIndicator
          contentContainerStyle={codeBlockStyles.scrollContent}
          accessibilityLabel={`${language || 'Code'} block`}
        >
          <Text style={[codeBlockStyles.code, { color: t.foreground }]} selectable>
            {code}
          </Text>
        </ScrollView>
      </View>
    );
  }, [copiedCodeKey, fenceClosed, isDark, isUser, t]);

  const handleOpenSvgArtifact = useCallback(
    (path: string, content: string, title?: string) => {
      const artifact = buildWorkspaceFileArtifact(path, content);
      setActiveArtifact(title ? { ...artifact, title } : artifact);
    },
    [],
  );

  const markdownRules = useMemo(() => ({
    image: (node: any) => {
      const uri = getMarkdownImageUri(node);
      if (!uri) return null;
      const title = getMarkdownImageTitle(node);
      return (
        <MarkdownImage
          key={node.key}
          rawUri={uri}
          title={title}
          onOpenPreview={setPreviewImage}
          onOpenSvg={handleOpenSvgArtifact}
        />
      );
    },
    fence: (node: any) => renderCodeBlock(node, node.sourceInfo || ''),
    code_block: (node: any) => renderCodeBlock(node),
    code_inline: (node: any) => (
      <Text key={node.key} style={inlineCodeStyle}>
        {node.content}
      </Text>
    ),
  }), [handleOpenSvgArtifact, inlineCodeStyle, renderCodeBlock]);

  if (renderAsPlainText) {
    return (
      <Text
        selectable
        style={[
          markdownFastPathStyles.text,
          { color: t.foreground },
        ]}
      >
        {renderContent}
      </Text>
    );
  }

  return (
    <>
      <Markdown
        style={styles}
        onLinkPress={handleLink}
        rules={markdownRules}
      >
        {renderContent}
      </Markdown>
      {previewImage ? (
        <ImagePreviewModal
          visible
          uri={previewImage.uri}
          headers={previewImage.headers}
          title={previewImage.title}
          onClose={() => setPreviewImage(null)}
        />
      ) : null}
      {activeArtifact ? (
        <ArtifactFullscreenModal
          artifact={activeArtifact}
          visible
          onClose={() => setActiveArtifact(null)}
        />
      ) : null}
    </>
  );
});

const markdownFastPathStyles = StyleSheet.create({
  text: {
    fontSize: 16.5,
    lineHeight: 25,
    marginVertical: 1,
  },
});

/**
 * Soft-stabilize incomplete markdown while streaming so punctuation/words do not
 * appear cut off or oddly spaced when a token arrives mid-construct.
 */
function stabilizeStreamingMarkdown(content: string): string {
  if (!content) return content;

  // Keep this deliberately conservative. Aggressive marker stripping can itself
  // make periods/words appear to vanish mid-stream.
  let next = content;

  // Incomplete ordered-list marker at end of stream ("1.") should not become a list item.
  next = next.replace(/(^|\n)(\d+)\.(\s*)$/u, "$1$2\\.$3");

  return next;
}

function getMarkdownImageUri(node: any): string | null {
  const attrs = node?.attributes ?? {};
  const uri = attrs.src ?? attrs.href ?? node?.src ?? node?.destination ?? node?.target;
  return typeof uri === 'string' && uri.trim() ? uri.trim() : null;
}

function getMarkdownImageTitle(node: any): string | undefined {
  const attrs = node?.attributes ?? {};
  const title = attrs.alt ?? attrs.title ?? node?.alt ?? node?.content;
  return typeof title === 'string' && title.trim() ? title.trim() : undefined;
}

function stripTrailingCodeNewline(content: unknown): string {
  if (typeof content !== 'string') return '';
  return content.endsWith('\n') ? content.slice(0, -1) : content;
}

const markdownStyleCache = new WeakMap<
  object,
  {
    user?: ReturnType<typeof createMarkdownStyles>;
    assistant?: ReturnType<typeof createMarkdownStyles>;
  }
>();

function getStyles(t: any, isUser?: boolean) {
  let bucket = markdownStyleCache.get(t);
  if (!bucket) {
    bucket = {};
    markdownStyleCache.set(t, bucket);
  }
  const key = isUser ? 'user' : 'assistant';
  let cached = bucket[key];
  if (!cached) {
    cached = createMarkdownStyles(t, isUser);
    bucket[key] = cached;
  }
  return cached;
}

function createMarkdownStyles(t: any, isUser?: boolean) {
  const textColor = t.foreground;
  const mutedColor = isUser ? t.primaryMuted : t.mutedForeground;
  const linkAccent = t.pulse;

  return StyleSheet.create({
    body: { color: textColor, fontSize: 16.5, lineHeight: 25 },
    heading1: { color: textColor, fontSize: 22.5, fontWeight: '700', marginTop: 16, marginBottom: 8, letterSpacing: -0.2 },
    heading2: { color: textColor, fontSize: 19.5, fontWeight: '700', marginTop: 14, marginBottom: 6, letterSpacing: -0.1 },
    heading3: { color: textColor, fontSize: 17.5, fontWeight: '600', marginTop: 12, marginBottom: 5 },
    heading4: { color: textColor, fontSize: 16.5, fontWeight: '600', marginTop: 10, marginBottom: 4 },
    paragraph: { color: textColor, fontSize: 16.5, lineHeight: 25, marginVertical: 3 },
    strong: { fontWeight: '600', color: textColor },
    em: { fontStyle: 'italic' },
    s: { textDecorationLine: 'line-through' },
    link: { color: linkAccent, textDecorationLine: 'underline' },
    blockquote: {
      backgroundColor: isUser ? 'transparent' : `${t.warning}0f`,
      borderColor: 'transparent',
      borderLeftWidth: 3,
      borderLeftColor: t.warning,
      paddingLeft: 12,
      paddingRight: 10,
      paddingVertical: 6,
      borderRadius: 6,
      marginLeft: 0,
      marginVertical: 8,
    },
    code_block: {
      color: textColor,
      backgroundColor: 'transparent',
      borderColor: 'transparent',
      borderWidth: 0,
      padding: 0,
    },
    fence: {
      color: textColor,
      backgroundColor: 'transparent',
      borderColor: 'transparent',
      borderWidth: 0,
      padding: 0,
    },
    bullet_list: { marginVertical: 4 },
    ordered_list: { marginVertical: 4 },
    list_item: { marginVertical: 2, flexDirection: 'row' },
    bullet_list_icon: { color: mutedColor, fontSize: 16.5, marginRight: 8 },
    ordered_list_icon: { color: mutedColor, fontSize: 16.5, marginRight: 8 },
    table: { borderWidth: StyleSheet.hairlineWidth, borderColor: t.border, borderRadius: 10, marginVertical: 8, overflow: 'hidden' },
    thead: { backgroundColor: t.surfaceElevated },
    th: { color: textColor, fontWeight: '600', padding: 10, fontSize: 14 },
    td: { color: textColor, padding: 10, fontSize: 14, borderTopWidth: StyleSheet.hairlineWidth, borderTopColor: t.border },
    hr: { backgroundColor: t.border, height: StyleSheet.hairlineWidth, marginVertical: 12 },
    image: { borderRadius: 10 },
  });
}

const codeBlockStyles = StyleSheet.create({
  container: {
    borderRadius: 12,
    marginVertical: 8,
    overflow: 'hidden',
    borderWidth: StyleSheet.hairlineWidth,
  },
  header: {
    flexDirection: 'row',
    justifyContent: 'space-between',
    alignItems: 'center',
    paddingHorizontal: 12,
    paddingVertical: 7,
    borderBottomWidth: StyleSheet.hairlineWidth,
  },
  headerActions: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 6,
  },
  lang: {
    fontSize: 11,
    fontFamily: 'Courier',
    fontWeight: '600',
    textTransform: 'uppercase',
    letterSpacing: 0.4,
  },
  artifactButton: {
    minHeight: 26,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 4,
    paddingHorizontal: 8,
    borderRadius: 999,
    borderWidth: StyleSheet.hairlineWidth,
  },
  artifactLabel: {
    fontSize: 11,
    fontWeight: '600',
  },
  copyButton: {
    minHeight: 28,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 5,
    paddingHorizontal: 6,
    marginVertical: -4,
    borderRadius: 6,
  },
  copyButtonPressed: {
    opacity: 0.62,
  },
  copyLabel: {
    fontSize: 11,
    fontWeight: '500',
  },
  scrollContent: {
    minWidth: '100%',
    padding: 13,
  },
  code: {
    fontFamily: 'Courier',
    fontSize: 14,
    lineHeight: 21,
  },
});
