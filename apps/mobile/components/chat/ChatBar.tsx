import {
  useState,
  useRef,
  useEffect,
  useLayoutEffect,
  useMemo,
  useCallback,
  memo,
} from 'react';
import {
  View,
  TextInput,
  Pressable,
  StyleSheet,
  Platform,
  Text,
  Keyboard,
  Image,
  Alert,
  useWindowDimensions,
} from 'react-native';
import { Maximize2, X } from 'lucide-react-native';
import * as Haptics from '../../platform/haptics';
import * as ImagePicker from '../../platform/image-picker';
import * as DocumentPicker from '../../platform/document-picker';
import * as SecureStore from '../../platform/secure-store';
import {
  IDENTITY_STORAGE_KEYS,
  readMigratedAsyncValue,
  writeCanonicalAsyncValue,
} from '../../platform/identity-storage';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { manipulateAsync, SaveFormat } from 'expo-image-manipulator';
import Animated, {
  useSharedValue,
  useAnimatedStyle,
  withTiming,
} from 'react-native-reanimated';
import {
  AdaptiveMaterial,
  useAdaptiveMaterialMotionSafe,
} from '../ui/AdaptiveMaterial';
import { useThemeContext } from '../../hooks/useTheme';
import { useBreakpoint } from '../../hooks/useBreakpoint';
import { useStores } from '../../hooks/useStores';
import { AccordionControls, pourCloseDurationMs } from './AccordionControls';
import {
  FAB_POUR_GLYPH_SETTLE_Y,
  FAB_MATERIAL_CROSSFADE_MS,
  MAX_GOOEY_PILLS,
  gooeyFill,
} from './fabGooey';
import { ChatBarActionButton } from './ChatBarActionButton';
import { ChatBarExpandedEditor } from './ChatBarExpandedEditor';
import { ChatBarMetaRow } from './ChatBarMetaRow';
import { ChatBarModelPopover } from './ChatBarModelPopover';
import { ChatBarRunningLine, RUN_LINE_CORNER_CLIMB } from './ChatBarRunningLine';
import { useFabGlassMotion } from './fabGlassMotion';
import { shouldAnimateComposerPulse } from './composerPulsePolicy';
import {
  COMPOSER_MAX_HEIGHT as SHARED_COMPOSER_MAX_HEIGHT,
  INPUT_LINE_HEIGHT as SHARED_INPUT_LINE_HEIGHT,
  resolveComposerLayout,
} from './composerGrowth';
import { resolveComposerSendPayload } from './composerSend';
import { Waveform } from './Waveform';
import { MitsuroMark, ProviderLogo, normalizeProviderKey } from '../brand';
import { ImagePreviewModal, imagePreviewUri } from './ImagePreviewModal';
import { formatWorkspaceContextMetadata } from './composerMetadata';
import type { ThinkingLevel, ModelInfo, ModelKey, SessionType } from '@mitsuro/api';
import { modelKeysEqual, type PermissionMode } from '@mitsuro/state';

import { ExpoSpeechRecognitionModule, useSpeechRecognitionEvent } from '../../platform/speech';

export interface Attachment {
  uri: string;
  type: 'image' | 'file';
  name: string;
  mimeType?: string;
  base64?: string;
}

interface ChatBarProps {
  /** Keeps unsent text and attachments isolated when mode surfaces remount. */
  draftKey?: string;
  /** Active conversation ID for server-backed live draft sync. */
  sessionId?: string | null;
  onSend: (content: string, attachments?: Attachment[]) => void;
  onStop: () => void;
  onHeightChange?: (height: number) => void;
  isStreaming: boolean;
  disabled: boolean;
  thinkingLevel: ThinkingLevel;
  onThinkingChange: (level: ThinkingLevel) => void;
  permissionMode: PermissionMode;
  onPermissionModeToggle: () => void;
  fastModeEnabled?: boolean;
  fastModeSupported?: boolean;
  onFastModeToggle?: () => void;
  mode: 'build' | 'plan';
  onModeToggle: () => void;
  onModelSelect: (model: ModelInfo) => void;
  model: string | null;
  modelKey?: ModelKey | null;
  models: ModelInfo[];
  sessionType?: SessionType;
  workspaceDirectory?: string | null;
  targetBranch?: string | null;
  onWorkspacePress?: () => void;
  tokenCount?: number;
  onOverlayOpenChange?: (open: boolean) => void;
  /** False when covered by Threads, Toolbox, or an unfocused tab. */
  screenActive?: boolean;
  minimalControls?: boolean;
  /**
   * Desktop: shared chat content band width. Composer + FABs size against this
   * (or measured root width) instead of the full window, so toolbox / resize
   * never clip controls off-screen.
   */
  contentMaxWidth?: number;
}

interface CachedDraft {
  text: string;
  attachments: Attachment[];
}

const MAX_DRAFT_CACHE = 12;
const draftCache = new Map<string, CachedDraft>();

function setDraftCache(key: string, value: CachedDraft) {
  // Strip heavy base64 from drafts so composer history cannot sludge RAM.
  const compact: CachedDraft = {
    text: value.text,
    attachments: value.attachments.map((attachment) => ({
      ...attachment,
      base64: undefined,
    })),
  };
  draftCache.delete(key);
  draftCache.set(key, compact);
  while (draftCache.size > MAX_DRAFT_CACHE) {
    const oldest = draftCache.keys().next().value;
    if (!oldest) break;
    draftCache.delete(oldest);
  }
}


const PILL = 56;
/** Same rounded-square corner as accordion FABs (not a full circle). */
const RADIUS = 18;
const GAP = 10;
const ROOT_HORIZONTAL_PADDING = 10;
const COMPOSER_MAX_HEIGHT = SHARED_COMPOSER_MAX_HEIGHT;
const INPUT_SIDE_PADDING = 10;
const INPUT_LINE_HEIGHT = SHARED_INPUT_LINE_HEIGHT;
const CLOSED_COMPOSER_BOTTOM_GAP = 16;
/** Extra lift on desktop so the bar doesn't hug the window chrome. */
const CLOSED_COMPOSER_BOTTOM_GAP_DESKTOP = 28;
const GAUGE_SIZE = 28;
const GAUGE_TOP_GAP = 4;
const META_ROW_HEIGHT = 24;
const MODEL_POPOVER_MAX_HEIGHT = PILL * 5 + GAP * 4;
/** The native/solid genie surface leads; model rows settle into it near arrival. */
const MODEL_CONTENT_REVEAL_START = 0.55;
const MODEL_CONTENT_REVEAL_END = 0.9;
/**
 * The accordion responder spans the full composer width so its provider dock
 * can extend left of the FAB column. Keep the model list above that responder:
 * otherwise iOS sends vertical pans to the accordion's GestureDetector instead
 * of the FlatList even though the transparent rows use `box-none`.
 */
const MODEL_POPOVER_Z_INDEX = 45;
/** Matches the shared FAB/provider center-to-center rhythm. */
const PROVIDER_PILL_STEP = PILL + GAP;
/** Gap between provider dock / model list and the Agent FAB column. */
const DOCK_TO_FAB_GAP = 10;
const WEB_INPUT_STYLE = Platform.OS === 'web'
  ? ({
      outlineStyle: 'none',
      outlineWidth: 0,
      resize: 'none',
    } as any)
  : null;

function useFixedMaterialHandoff(active: boolean) {
  const [materialActive, setMaterialActive] = useState(false);
  const coverOpacity = useSharedValue(1);

  useEffect(() => {
    coverOpacity.value = 1;
    setMaterialActive(active);
  }, [active, coverOpacity]);

  useEffect(() => {
    if (!active || !materialActive) return;

    let fadeFrame = 0;
    const commitFrame = requestAnimationFrame(() => {
      fadeFrame = requestAnimationFrame(() => {
        coverOpacity.value = withTiming(0, {
          duration: FAB_MATERIAL_CROSSFADE_MS,
        });
      });
    });

    return () => {
      cancelAnimationFrame(commitFrame);
      if (fadeFrame) cancelAnimationFrame(fadeFrame);
    };
  }, [active, coverOpacity, materialActive]);

  const coverStyle = useAnimatedStyle(() => ({
    opacity: coverOpacity.value,
  }));

  return { materialActive: active && materialActive, coverStyle };
}

interface ProviderFilter {
  id: string;
  label: string;
}

function parseProviderFilterOrder(raw: string | null): string[] {
  if (!raw) return [];
  try {
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    const seen = new Set<string>();
    const order: string[] = [];
    for (const value of parsed) {
      if (typeof value !== 'string') continue;
      const id = value.trim();
      if (!id || seen.has(id)) continue;
      seen.add(id);
      order.push(id);
    }
    return order;
  } catch {
    return [];
  }
}

function uniqueProviderOrder(ids: string[]): string[] {
  const seen = new Set<string>();
  return ids.filter((id) => {
    if (!id || seen.has(id)) return false;
    seen.add(id);
    return true;
  });
}

interface PickedImageAsset {
  uri: string;
  fileName?: string | null;
  mimeType?: string | null;
  base64?: string | null;
  width?: number;
  height?: number;
}

const MAX_ATTACHED_IMAGES = 4;
const MAX_IMAGE_EDGE = 2048;
const MAX_IMAGE_BASE64_CHARS = 8 * 1024 * 1024;

function normalizeSupportedImageMimeType(
  mimeType?: string | null,
  fileName?: string | null,
  uri?: string | null,
): string | null {
  const normalizedMime = mimeType?.trim().toLowerCase();
  switch (normalizedMime) {
    case 'image/jpeg':
    case 'image/jpg':
    case 'image/pjpeg':
      return 'image/jpeg';
    case 'image/png':
      return 'image/png';
    case 'image/gif':
      return 'image/gif';
    case 'image/webp':
      return 'image/webp';
    default:
      break;
  }

  const candidate = fileName || uri || '';
  const extMatch = candidate.match(/\.([a-z0-9]+)(?:[?#].*)?$/i);
  const ext = extMatch?.[1]?.toLowerCase();
  switch (ext) {
    case 'jpg':
    case 'jpeg':
      return 'image/jpeg';
    case 'png':
      return 'image/png';
    case 'gif':
      return 'image/gif';
    case 'webp':
      return 'image/webp';
    default:
      return null;
  }
}

function buildJpegFileName(fileName: string | null | undefined, fallbackBaseName: string): string {
  const source = fileName?.trim() || fallbackBaseName;
  const baseName = source.replace(/\.[^.]+$/, '');
  return `${baseName || fallbackBaseName}.jpg`;
}

function extensionForImageMimeType(mimeType: string): string {
  switch (mimeType) {
    case 'image/png':
      return 'png';
    case 'image/gif':
      return 'gif';
    case 'image/webp':
      return 'webp';
    default:
      return 'jpg';
  }
}

function defaultImageFileName(mimeType: string, fallbackBaseName: string): string {
  return `${fallbackBaseName}.${extensionForImageMimeType(mimeType)}`;
}

function clipboardImageFileName(file: File, index: number): string {
  const sourceName = file.name?.trim();
  if (sourceName) return sourceName;

  const supportedMimeType = normalizeSupportedImageMimeType(file.type, null, null) ?? 'image/png';
  const suffix = index === 0 ? '' : `-${index + 1}`;
  return `pasted-image${suffix}.${extensionForImageMimeType(supportedMimeType)}`;
}

function thinkingDisplayName(level: ThinkingLevel): string {
  switch (level) {
    case 'off':
      return 'Off';
    case 'minimal':
      return 'Minimal';
    case 'low':
      return 'Low';
    case 'medium':
      return 'Medium';
    case 'high':
      return 'High';
    case 'xhigh':
      return 'Extra High';
    case 'max':
      return 'Max';
    case 'ultra':
      return 'Ultra';
    default:
      return 'Thinking';
  }
}

async function prepareClipboardImageAttachment(file: File, index: number): Promise<Attachment> {
  const fallbackBaseName = index === 0 ? 'pasted-image' : `pasted-image-${index + 1}`;
  const fileName = clipboardImageFileName(file, index);
  const objectUrl = URL.createObjectURL(file);
  try {
    return await prepareImageAttachment(
      {
        uri: objectUrl,
        fileName,
        mimeType: file.type || normalizeSupportedImageMimeType(null, fileName, null),
      },
      fallbackBaseName,
    );
  } finally {
    URL.revokeObjectURL(objectUrl);
  }
}

async function prepareImageAttachment(
  asset: PickedImageAsset,
  fallbackBaseName: string,
): Promise<Attachment> {
  const supportedMimeType = normalizeSupportedImageMimeType(
    asset.mimeType,
    asset.fileName,
    asset.uri,
  );

  if (
    supportedMimeType
    && asset.base64
    && asset.base64.length <= MAX_IMAGE_BASE64_CHARS
  ) {
    return {
      uri: asset.uri,
      type: 'image',
      name: asset.fileName ?? defaultImageFileName(supportedMimeType, fallbackBaseName),
      mimeType: supportedMimeType,
      base64: asset.base64 ?? undefined,
    };
  }

  try {
    const maxDimension = Math.max(asset.width ?? 0, asset.height ?? 0);
    const actions = maxDimension > MAX_IMAGE_EDGE
      ? [{ resize: asset.width && asset.height && asset.width >= asset.height
          ? { width: MAX_IMAGE_EDGE }
          : { height: MAX_IMAGE_EDGE } }]
      : [];
    const result = await manipulateAsync(
      asset.uri,
      actions,
      { compress: 0.78, format: SaveFormat.JPEG, base64: true },
    );

    if (!result.base64) {
      throw new Error('Image conversion completed without base64 output.');
    }
    if (result.base64.length > MAX_IMAGE_BASE64_CHARS) {
      throw new Error('Image remains too large after optimization. Choose a smaller image.');
    }

    return {
      uri: result.uri,
      type: 'image',
      name: buildJpegFileName(asset.fileName, fallbackBaseName),
      mimeType: 'image/jpeg',
      base64: result.base64,
    };
  } catch (error) {
    const reason = error instanceof Error ? error.message : 'Unknown conversion failure.';
    throw new Error(
      `Could not prepare '${asset.fileName ?? fallbackBaseName}' for upload. ${reason}`,
    );
  }
}

/**
 * KeyboardAvoidingView cannot lift this bar. The composer is `position:
 * absolute` inside a zero-height host, so KAV compares a parent-relative
 * onLayout frame to the keyboard's screenY and computes a 0pt move.
 * Track the keyboard directly and raise the mounted chrome with `bottom`.
 * Transcript reserve stays on closed-screen chrome height only.
 */
function useComposerKeyboardLift(enabled: boolean): number {
  const [lift, setLift] = useState(0);

  useEffect(() => {
    if (!enabled) {
      setLift(0);
      return;
    }

    const showEvent = Platform.OS === 'ios'
      ? 'keyboardWillShow'
      : 'keyboardDidShow';
    const changeEvent = Platform.OS === 'ios'
      ? 'keyboardWillChangeFrame'
      : 'keyboardDidShow';
    const hideEvent = Platform.OS === 'ios'
      ? 'keyboardWillHide'
      : 'keyboardDidHide';

    const applyLift = (height: number) => {
      setLift(Math.max(0, Math.round(height)));
    };

    const showSubscription = Keyboard.addListener(showEvent, (event) => {
      applyLift(event.endCoordinates.height);
    });
    const changeSubscription = Keyboard.addListener(changeEvent, (event) => {
      applyLift(event.endCoordinates.height);
    });
    const hideSubscription = Keyboard.addListener(hideEvent, () => {
      applyLift(0);
    });
    return () => {
      showSubscription.remove();
      changeSubscription.remove();
      hideSubscription.remove();
    };
  }, [enabled]);

  return enabled ? lift : 0;
}

function ChatBarComponent(props: ChatBarProps) {
  const {
    draftKey = 'code',
    sessionId = null,
    onSend, onStop, onHeightChange, isStreaming, disabled,
    thinkingLevel, onThinkingChange,
    permissionMode, onPermissionModeToggle,
    fastModeEnabled, fastModeSupported, onFastModeToggle,
    mode, onModeToggle, onModelSelect, model, modelKey, models,
    sessionType, workspaceDirectory, targetBranch, onWorkspacePress, tokenCount, onOverlayOpenChange,
    screenActive = true, contentMaxWidth, minimalControls = false,
  } = props;

  const { theme } = useThemeContext();
  const stores = useStores();
  const materialMotionSafe = useAdaptiveMaterialMotionSafe();
  const nativeGlassAvailable = false;
  const { isDesktop } = useBreakpoint();
  const insets = useSafeAreaInsets();
  const { width: viewportWidth, height: viewportHeight } = useWindowDimensions();
  const [text, setText] = useState(
    () =>
      stores?.drafts.getState().draftsByKey[draftKey]?.text ??
      draftCache.get(draftKey)?.text ??
      '',
  );
  const [remoteTypist, setRemoteTypist] = useState<string | null>(
    () => stores?.drafts.getState().remoteTypistByKey[draftKey] ?? null,
  );
  const [attachments, setAttachments] = useState<Attachment[]>(
    () => draftCache.get(draftKey)?.attachments ?? [],
  );
  const [previewAttachment, setPreviewAttachment] = useState<Attachment | null>(null);
  const [hoveredAttachmentIndex, setHoveredAttachmentIndex] = useState<number | null>(null);
  const [accordionOpen, setAccordionOpen] = useState(false);
  const [accordionVisible, setAccordionVisible] = useState(false);
  const [isRecording, setIsRecording] = useState(false);
  const [micVolume, setMicVolume] = useState(0);
  const [modelPickerOpen, setModelPickerOpen] = useState(false);
  const [modelRailOpen, setModelRailOpen] = useState(false);
  const [sortedModels, setSortedModels] = useState<ModelInfo[]>([]);
  const [selectedProviderFilter, setSelectedProviderFilter] = useState<string | null>(null);
  const [providerFilterOrder, setProviderFilterOrder] = useState<string[] | null>(null);
  const [attachPickerOpen, setAttachPickerOpen] = useState(false);
  const [expandedEditorOpen, setExpandedEditorOpen] = useState(false);
  const [inputFocused, setInputFocused] = useState(false);
  const modelPopoverScale = useSharedValue(0);
  const modelPopoverCoverOpacity = useSharedValue(1);
  const fabGlassMotion = useFabGlassMotion();
  const [modelPopoverMaterialActive, setModelPopoverMaterialActive] = useState(false);
  const fixedMaterial = useFixedMaterialHandoff(
    Platform.OS === 'ios' && (materialMotionSafe || nativeGlassAvailable),
  );
  const transcriptRef = useRef('');
  const textRef = useRef(text);
  const inputRef = useRef<TextInput>(null);
  const accordionOpenRef = useRef(false);
  const reportedComposerHeightRef = useRef(0);
  /** Actual laid-out text-field width (preferred over estimate width). */
  const [measuredInputWidth, setMeasuredInputWidth] = useState(0);
  /** Actual laid-out band width (after parent maxWidth / split). */
  const [measuredRootWidth, setMeasuredRootWidth] = useState(0);
  const modelCloseTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const accordionCloseTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const providerBranchCloseDeadlineRef = useRef(0);
  const attachmentBranchCloseDeadlineRef = useRef(0);
  const requestAccordionCloseRef = useRef<() => void>(() => {
    setAccordionOpen(false);
  });
  const draftRef = useRef<CachedDraft>({ text, attachments });
  const activeDraftKeyRef = useRef(draftKey);
  const sessionIdRef = useRef(sessionId);
  const storesRef = useRef(stores);
  const skipDraftSyncRef = useRef(false);
  const isStreamingRef = useRef(isStreaming);
  const disabledRef = useRef(disabled);
  const attachmentsRef = useRef(attachments);
  const isRecordingRef = useRef(isRecording);
  const accordionOpenLocalRef = useRef(accordionOpen);
  const onSendRef = useRef(onSend);
  const onStopRef = useRef(onStop);
  const onModelSelectRef = useRef(onModelSelect);
  sessionIdRef.current = sessionId;
  storesRef.current = stores;
  isStreamingRef.current = isStreaming;
  disabledRef.current = disabled;
  attachmentsRef.current = attachments;
  isRecordingRef.current = isRecording;
  accordionOpenLocalRef.current = accordionOpen;
  onSendRef.current = onSend;
  onStopRef.current = onStop;
  onModelSelectRef.current = onModelSelect;

  useLayoutEffect(() => {
    if (activeDraftKeyRef.current === draftKey) {
      return;
    }

    setDraftCache(activeDraftKeyRef.current, draftRef.current);
    const liveEntry = storesRef.current?.drafts.getState().draftsByKey[draftKey];
    const cached = draftCache.get(draftKey);
    const nextDraft = {
      text: liveEntry?.text ?? cached?.text ?? '',
      attachments: cached?.attachments ?? [],
    };
    activeDraftKeyRef.current = draftKey;
    draftRef.current = nextDraft;
    skipDraftSyncRef.current = true;
    textRef.current = nextDraft.text;
    setText(nextDraft.text);
    setRemoteTypist(
      storesRef.current?.drafts.getState().remoteTypistByKey[draftKey] ?? null,
    );
    setAttachments(nextDraft.attachments);
    setPreviewAttachment(null);
    setExpandedEditorOpen(false);
  }, [draftKey]);

  // Narrow live draft subscription: only ChatBar re-renders when another surface
  // types into the same conversation (never ChatTranscript or the app shell).
  useEffect(() => {
    if (!stores?.drafts) return;
    const applyFromStore = () => {
      const state = stores.drafts.getState();
      const nextTypist = state.remoteTypistByKey[draftKey] ?? null;
      setRemoteTypist((prev) => (prev === nextTypist ? prev : nextTypist));
      const entry = state.draftsByKey[draftKey];
      if (entry && entry.source === 'remote' && entry.text !== textRef.current) {
        textRef.current = entry.text;
        draftRef.current = { ...draftRef.current, text: entry.text };
        setDraftCache(draftKey, draftRef.current);
        setText(entry.text);
      }
    };
    applyFromStore();
    return stores.drafts.subscribe(applyFromStore);
  }, [draftKey, stores]);

  useEffect(() => {
    if (skipDraftSyncRef.current) {
      skipDraftSyncRef.current = false;
      return;
    }
    draftRef.current = { text, attachments };
  }, [attachments, text]);

  useEffect(
    () => () => {
      setDraftCache(activeDraftKeyRef.current, draftRef.current);
    },
    [],
  );

  const clearModelCloseTimer = useCallback(() => {
    if (!modelCloseTimerRef.current) return;
    clearTimeout(modelCloseTimerRef.current);
    modelCloseTimerRef.current = null;
  }, []);

  const clearAccordionCloseTimer = useCallback(() => {
    if (!accordionCloseTimerRef.current) return;
    clearTimeout(accordionCloseTimerRef.current);
    accordionCloseTimerRef.current = null;
  }, []);

  useEffect(() => { accordionOpenRef.current = accordionOpen; }, [accordionOpen]);

  useEffect(() => {
    let cancelled = false;
    void readMigratedAsyncValue(
      SecureStore,
      IDENTITY_STORAGE_KEYS.providerFilterOrder,
    )
      .then((raw) => {
        if (cancelled) return;
        setProviderFilterOrder(parseProviderFilterOrder(raw));
      })
      .catch(() => {
        if (!cancelled) setProviderFilterOrder([]);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => () => {
    clearModelCloseTimer();
    clearAccordionCloseTimer();
  }, [clearAccordionCloseTimer, clearModelCloseTimer]);

  useEffect(() => {
    if (!modelRailOpen || !modelPopoverMaterialActive) return;
    if (modelPopoverScale.value < 0.999) return;

    // The model material state crosses the AccordionControls/ChatBar boundary.
    // Fade only after ChatBar has committed that fixed sibling; this also
    // handles a rapid close/reopen only when the provider never left its
    // settled endpoint. A spring already in flight must complete before glass
    // can return.
    let fadeFrame = 0;
    const commitFrame = requestAnimationFrame(() => {
      fadeFrame = requestAnimationFrame(() => {
        modelPopoverCoverOpacity.value = withTiming(0, {
          duration: FAB_MATERIAL_CROSSFADE_MS,
        });
      });
    });

    return () => {
      cancelAnimationFrame(commitFrame);
      if (fadeFrame) cancelAnimationFrame(fadeFrame);
    };
  }, [
    modelPopoverCoverOpacity,
    modelPopoverMaterialActive,
    modelPopoverScale,
    modelRailOpen,
  ]);

  const bottomOverlayOpen =
    accordionOpen ||
    modelPickerOpen ||
    attachPickerOpen ||
    expandedEditorOpen;

  useEffect(() => {
    onOverlayOpenChange?.(bottomOverlayOpen);
  }, [bottomOverlayOpen, onOverlayOpenChange]);

  useEffect(() => () => {
    onOverlayOpenChange?.(false);
  }, [onOverlayOpenChange]);

  useEffect(() => {
    if (accordionOpen) {
      setAccordionVisible(true);
      return;
    }

    if (!accordionVisible) return;
    // Recreating a group of CSS backdrop-filter nodes eventually corrupts the
    // mobile-web compositor. Retain the already-bounded controls after first
    // use; their closed animation disables interaction and paints opacity 0.
    if (Platform.OS === 'web') return;
    const pillCount = (sessionType ?? 'code') === 'code' ? 6 : 5;
    const timer = setTimeout(
      () => setAccordionVisible(false),
      pourCloseDurationMs(pillCount),
    );
    return () => clearTimeout(timer);
  }, [accordionOpen, accordionVisible, sessionType]);

  const handleAccordionCloseComplete = useCallback(() => {
    if (Platform.OS === 'web') return;
    if (accordionOpenLocalRef.current) return;
    setAccordionVisible(false);
  }, []);

  useEffect(() => {
    if (Platform.OS !== 'web' || !inputFocused || disabled || isRecording) return;

    const handlePaste = (event: ClipboardEvent) => {
      const clipboard = event.clipboardData;
      if (!clipboard) return;

      const itemFiles = Array.from(clipboard.items)
        .filter(item => item.kind === 'file' && item.type.startsWith('image/'))
        .map(item => item.getAsFile())
        .filter((file): file is File => Boolean(file));
      const fileList = itemFiles.length > 0
        ? itemFiles
        : Array.from(clipboard.files).filter(file => file.type.startsWith('image/'));

      if (fileList.length === 0) return;

      event.preventDefault();
      event.stopPropagation();

      void (async () => {
        try {
          const pastedAttachments = await Promise.all(
            fileList.map((file, index) => prepareClipboardImageAttachment(file, index)),
          );
          setAttachments(prev => [...prev, ...pastedAttachments]);
          Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
        } catch (error) {
          Alert.alert(
            'Could not paste image',
            error instanceof Error ? error.message : 'Image preparation failed.',
          );
        }
      })();
    };

    document.addEventListener('paste', handlePaste, true);
    return () => document.removeEventListener('paste', handlePaste, true);
  }, [disabled, inputFocused, isRecording]);

  const t = theme.colors;
  const isHive = sessionType === 'hive';
  const showComposerChrome = minimalControls !== true;
  // Match FAB glass so the composer isn't a flat grey strip against the shell.
  const borderColor = t.glass.border;
  const providerFilters = useMemo<ProviderFilter[]>(() => {
    const seen = new Set<string>();
    const filters: ProviderFilter[] = [];
    for (const modelInfo of sortedModels) {
      const id = normalizeProviderKey(modelInfo.provider);
      if (seen.has(id)) continue;
      seen.add(id);
      filters.push({ id, label: modelInfo.provider });
    }
    return filters;
  }, [sortedModels]);

  const visualProviderFilters = useMemo<ProviderFilter[]>(() => {
    const savedOrder = providerFilterOrder ?? [];
    const byId = new Map(providerFilters.map((provider) => [provider.id, provider]));
    const seen = new Set<string>();
    const ordered: ProviderFilter[] = [];

    for (const id of savedOrder) {
      const provider = byId.get(id);
      if (!provider || seen.has(id)) continue;
      seen.add(id);
      ordered.push(provider);
    }

    // Preserve the current dock's visual order on first load, then append any
    // newly discovered providers at the right edge of the user-controlled dock.
    for (const provider of [...providerFilters].reverse()) {
      if (seen.has(provider.id)) continue;
      seen.add(provider.id);
      ordered.push(provider);
    }

    return ordered;
  }, [providerFilterOrder, providerFilters]);

  useEffect(() => {
    if (providerFilterOrder === null || providerFilterOrder.length > 0 || providerFilters.length === 0) return;
    const initialOrder = [...providerFilters].reverse().map((provider) => provider.id);
    setProviderFilterOrder(initialOrder);
    void writeCanonicalAsyncValue(
      SecureStore,
      IDENTITY_STORAGE_KEYS.providerFilterOrder,
      JSON.stringify(initialOrder),
    );
  }, [providerFilterOrder, providerFilters]);

  const handleProviderFiltersReorder = useCallback((providerIds: string[]) => {
    const nextOrder = uniqueProviderOrder(providerIds);
    setProviderFilterOrder(nextOrder);
    void writeCanonicalAsyncValue(
      SecureStore,
      IDENTITY_STORAGE_KEYS.providerFilterOrder,
      JSON.stringify(nextOrder),
    );
  }, []);

  const providerFilterActions = useMemo(
    () => visualProviderFilters.map(provider => ({
      id: provider.id,
      label: provider.label,
      icon: (
        <ProviderLogo
          providerId={provider.id}
          label={provider.label}
          color={t.thinking}
          size={24}
        />
      ),
    })),
    [t.thinking, visualProviderFilters],
  );
  const nativeGlassActive =
    showComposerChrome &&
    nativeGlassAvailable;
  const nativeProviderGlassActive =
    nativeGlassActive &&
    !isDesktop &&
    providerFilterActions.length > 0 &&
    providerFilterActions.length <= MAX_GOOEY_PILLS;
  const filteredModels = useMemo(
    () => selectedProviderFilter
      ? sortedModels.filter(modelInfo =>
          normalizeProviderKey(modelInfo.provider) === selectedProviderFilter,
        )
      : sortedModels,
    [selectedProviderFilter, sortedModels],
  );
  const selectedModelInfo = useMemo(
    () =>
      (modelKey
        ? models.find(candidate => modelKeysEqual(candidate.key ?? null, modelKey))
        : models.find(candidate => candidate.id === model)) ?? null,
    [model, modelKey, models],
  );
  const currentModelLabel = useMemo(() => {
    if (!model) return 'No model selected';
    return selectedModelInfo?.display_name ?? model;
  }, [model, selectedModelInfo]);
  const workspaceContext = useMemo(
    () =>
      sessionType === 'code'
        ? formatWorkspaceContextMetadata(workspaceDirectory, targetBranch)
        : null,
    [sessionType, targetBranch, workspaceDirectory],
  );
  const thinkingLabel = thinkingDisplayName(thinkingLevel);

  const composerKeyboardLift = useComposerKeyboardLift(
    !isDesktop && Platform.OS !== 'web',
  );

  // Close transient controls when the keyboard leaves. On Android, dismissing
  // the soft keyboard via Back / hide-keyboard leaves TextInput "focused",
  // which suppresses IME reopen on the next tap unless we blur explicitly.
  useEffect(() => {
    const hideSub = Keyboard.addListener(
      Platform.OS === 'ios' ? 'keyboardWillHide' : 'keyboardDidHide',
      () => {
        if (Platform.OS === 'android' && inputRef.current?.isFocused()) {
          inputRef.current.blur();
        }
        if (accordionOpenRef.current) requestAccordionCloseRef.current();
      },
    );
    return () => hideSub.remove();
  }, []);

  const focusCompactInput = useCallback(() => {
    if (disabledRef.current || isRecordingRef.current) return;
    if (accordionOpenLocalRef.current) requestAccordionCloseRef.current();
    inputRef.current?.focus();
  }, []);

  // ── Speech recognition ──
  useSpeechRecognitionEvent('result', (event: any) => {
    if (event.isFinal) {
      transcriptRef.current = event.results[0]?.transcript ?? '';
    }
  });
  useSpeechRecognitionEvent('end', () => {
    if (transcriptRef.current) {
      const spoken = transcriptRef.current;
      transcriptRef.current = '';
      setText(prev => {
        const next = (prev ? prev + ' ' : '') + spoken;
        textRef.current = next;
        storesRef.current?.drafts.getState().setLocalDraft(activeDraftKeyRef.current, next);
        storesRef.current?.liveSync.updateDraft(
          activeDraftKeyRef.current,
          sessionIdRef.current ?? null,
          next,
          next.length,
        );
        return next;
      });
    }
    setIsRecording(false);
    setMicVolume(0);
  });
  useSpeechRecognitionEvent('error', () => {
    transcriptRef.current = '';
    setIsRecording(false);
    setMicVolume(0);
  });
  useSpeechRecognitionEvent('volumechange', (event: any) => {
    // expo-speech-recognition volume is -2 to 10, normalize to 0-1
    const raw = event?.value ?? 0;
    setMicVolume(Math.max(0, Math.min(1, (raw + 2) / 12)));
  });

  const toggleRecording = useCallback(async () => {
    if (!ExpoSpeechRecognitionModule) return;
    if (isRecordingRef.current) { ExpoSpeechRecognitionModule.stop(); return; }
    const { granted } = await ExpoSpeechRecognitionModule.requestPermissionsAsync();
    if (!granted) return;
    Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
    transcriptRef.current = '';
    setIsRecording(true);
    ExpoSpeechRecognitionModule.start({ lang: 'en-US', interimResults: false, continuous: false });
  }, []);

  // ── Send (works both idle and mid-stream to steer/queue) ──
  const handleSend = useCallback(() => {
    if (disabledRef.current) return;
    const payload = resolveComposerSendPayload(
      textRef.current,
      attachmentsRef.current,
    );
    if (!payload) {
      if (isStreamingRef.current) {
        Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
        onStopRef.current();
      }
      return;
    }
    Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    if (isRecordingRef.current && ExpoSpeechRecognitionModule) {
      ExpoSpeechRecognitionModule.stop();
      setIsRecording(false);
    }
    onSendRef.current(payload.content, payload.attachments);
    textRef.current = '';
    draftRef.current = { text: '', attachments: [] };
    setDraftCache(activeDraftKeyRef.current, draftRef.current);
    storesRef.current?.drafts.getState().clearDraft(activeDraftKeyRef.current);
    storesRef.current?.liveSync.updateDraft(
      activeDraftKeyRef.current,
      sessionIdRef.current ?? null,
      '',
      0,
    );
    setText('');
    setAttachments([]);
    setPreviewAttachment(null);
    setHoveredAttachmentIndex(null);
    setExpandedEditorOpen(false);
    Keyboard.dismiss();
    if (accordionOpenLocalRef.current) requestAccordionCloseRef.current();
  }, []);

  // ── Attach ──
  const handleAttach = () => {
    Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    attachPickerOpen ? closeAttachPicker() : openAttachPicker();
  };

  const pickPhoto = async () => {
    closeAttachPicker();
    if (attachments.length >= MAX_ATTACHED_IMAGES) {
      Alert.alert('Attachment limit', `Attach up to ${MAX_ATTACHED_IMAGES} images at a time.`);
      return;
    }
    const r = await ImagePicker.launchImageLibraryAsync({
      mediaTypes: ['images'],
      base64: false,
      exif: false,
      quality: 0.8,
    });
    if (!r.canceled && r.assets[0]) {
      try {
        const attachment = await prepareImageAttachment(r.assets[0], 'image');
        setAttachments(p => [...p, attachment]);
      } catch (error) {
        Alert.alert(
          'Could not attach image',
          error instanceof Error ? error.message : 'Image preparation failed.',
        );
      }
    }
  };
  const pickCamera = async () => {
    closeAttachPicker();
    if (attachments.length >= MAX_ATTACHED_IMAGES) {
      Alert.alert('Attachment limit', `Attach up to ${MAX_ATTACHED_IMAGES} images at a time.`);
      return;
    }
    const perm = await ImagePicker.requestCameraPermissionsAsync(); if (!perm.granted) return;
    const r = await ImagePicker.launchCameraAsync({ base64: false, exif: false, quality: 0.8 });
    if (!r.canceled && r.assets[0]) {
      try {
        const attachment = await prepareImageAttachment(r.assets[0], 'photo');
        setAttachments(p => [...p, attachment]);
      } catch (error) {
        Alert.alert(
          'Could not attach image',
          error instanceof Error ? error.message : 'Image preparation failed.',
        );
      }
    }
  };
  const pickFile = async () => {
    closeAttachPicker();
    const r = await DocumentPicker.getDocumentAsync({ type: '*/*' });
    if (!r.canceled && r.assets[0]) { const a = r.assets[0]; setAttachments(p => [...p, { uri: a.uri, type: 'file', name: a.name, mimeType: a.mimeType ?? undefined }]); }
  };

  // Unified action button: send/steer whenever input is present, stop when streaming/recording with empty box, mic otherwise
  const handleActionBtn = useCallback(() => {
    if (isRecordingRef.current) {
      void toggleRecording();
      return;
    }
    const canSendNow =
      !disabledRef.current &&
      (textRef.current.trim().length > 0 || attachmentsRef.current.length > 0);
    if (canSendNow) {
      handleSend();
      return;
    }
    if (isStreamingRef.current) {
      Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
      onStopRef.current();
      return;
    }
    void toggleRecording();
  }, [handleSend, toggleRecording]);

  const handleTextChange = useCallback((value: string) => {
    textRef.current = value;
    setText(value);
    storesRef.current?.drafts.getState().setLocalDraft(activeDraftKeyRef.current, value);
    storesRef.current?.liveSync.updateDraft(
      activeDraftKeyRef.current,
      sessionIdRef.current ?? null,
      value,
      value.length,
    );
  }, []);

  const toggleAccordion = () => {
    Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    if (accordionOpen) {
      if (accordionCloseTimerRef.current) {
        clearAccordionCloseTimer();
        return;
      }
      requestAccordionCloseRef.current();
      return;
    }
    clearAccordionCloseTimer();
    setAccordionVisible(true);
    setAccordionOpen(true);
  };

  const openModelPicker = () => {
    if (isHive) return;
    clearAccordionCloseTimer();
    providerBranchCloseDeadlineRef.current = 0;
    clearModelCloseTimer();
    if (attachPickerOpen) {
      closeAttachPicker();
    }
    // Snapshot sorted order at open time - stays static until closed.
    setSortedModels([...models].sort((a, b) => {
      if (a.id === model) return -1;
      if (b.id === model) return 1;
      return 0;
    }));
    setSelectedProviderFilter(null);
    // A rapid reopen can arrive between the parent close request and the
    // child's layout-phase material callback. Preserve the settled replay only
    // when the panel never started moving; otherwise the new spring completion
    // owns material activation.
    if (modelPopoverScale.value < 0.999) {
      setModelPopoverMaterialActive(false);
    }
    modelPopoverCoverOpacity.value = 1;
    setModelRailOpen(true);
    setModelPickerOpen(true);
  };
  const closeModelPicker = useCallback(() => {
    clearModelCloseTimer();
    modelPopoverCoverOpacity.value = 1;
    const branchCloseMs = pourCloseDurationMs(
      Math.max(1, providerFilterActions.length),
    );
    providerBranchCloseDeadlineRef.current = Date.now() + branchCloseMs + 16;
    setModelRailOpen(false);
    modelCloseTimerRef.current = setTimeout(() => {
      setModelPickerOpen(false);
      setSelectedProviderFilter(null);
      modelCloseTimerRef.current = null;
    }, Math.max(pourCloseDurationMs(1), branchCloseMs) + 16);
  }, [clearModelCloseTimer, modelPopoverCoverOpacity, providerFilterActions.length]);

  const handleModelSelectFromPicker = useCallback((modelInfo: ModelInfo) => {
    if (isHive) return;
    onModelSelectRef.current(modelInfo);
    closeModelPicker();
  }, [closeModelPicker, isHive]);

  useEffect(() => {
    if (!isHive) return;
    clearModelCloseTimer();
    modelPopoverScale.value = 0;
    modelPopoverCoverOpacity.value = 1;
    setModelPopoverMaterialActive(false);
    setModelRailOpen(false);
    setModelPickerOpen(false);
    setSelectedProviderFilter(null);
  }, [clearModelCloseTimer, isHive, modelPopoverCoverOpacity, modelPopoverScale]);

  const closeExpandedEditor = useCallback(() => {
    setExpandedEditorOpen(false);
  }, []);

  const openAttachPicker = () => {
    clearAccordionCloseTimer();
    attachmentBranchCloseDeadlineRef.current = 0;
    clearModelCloseTimer();
    if (modelPickerOpen) {
      closeModelPicker();
    }
    setAttachPickerOpen(true);
  };
  const closeAttachPicker = useCallback(() => {
    attachmentBranchCloseDeadlineRef.current = Date.now()
      + pourCloseDurationMs(3)
      + 16;
    setAttachPickerOpen(false);
  }, []);

  const requestAccordionClose = useCallback(() => {
    clearAccordionCloseTimer();

    const providerBranchClosing = modelRailOpen;
    const attachmentBranchClosing = attachPickerOpen;

    if (providerBranchClosing) closeModelPicker();
    if (attachmentBranchClosing) closeAttachPicker();

    const remainingBranchCloseMs = Math.max(
      0,
      Math.max(
        providerBranchCloseDeadlineRef.current,
        attachmentBranchCloseDeadlineRef.current,
      ) - Date.now(),
    );
    if (remainingBranchCloseMs === 0) {
      setAccordionOpen(false);
      return;
    }

    // Keep the vertical source pill fixed until every horizontal traveler has
    // returned. Each branch deadline includes a frame for its post-render
    // close cascade, preventing a detached bridge during rapid interaction.
    accordionCloseTimerRef.current = setTimeout(() => {
      accordionCloseTimerRef.current = null;
      setAccordionOpen(false);
    }, remainingBranchCloseMs);
  }, [
    attachPickerOpen,
    clearAccordionCloseTimer,
    closeAttachPicker,
    closeModelPicker,
    modelRailOpen,
  ]);
  requestAccordionCloseRef.current = requestAccordionClose;

  // Close popovers when accordion closes
  useEffect(() => {
    if (!accordionOpen) {
      if (modelPickerOpen) closeModelPicker();
      if (attachPickerOpen) closeAttachPicker();
    }
  }, [accordionOpen, attachPickerOpen, closeAttachPicker, closeModelPicker, modelPickerOpen]);

  const hasInput = text.trim().length > 0 || attachments.length > 0;
  const canSend = !disabled && (isStreaming || hasInput);
  const beamActive = shouldAnimateComposerPulse({
    isStreaming,
    inputFocused,
    expandedEditorOpen,
    hasDraft: text.trim().length > 0,
    hasAttachments: attachments.length > 0,
  });
  const kActive = accordionOpen;
  const kColor = t.thinking;
  const kBorder = kActive
    ? t.thinking + '40'
    : nativeGlassActive
      ? 'transparent'
      : t.glass.borderLight;

  // The composer keeps one stable closed-screen inset. Keyboard lift moves
  // this mounted surface with `bottom` and never changes transcript padding.
  // Native phones must clear the full home-indicator inset (typically 34pt);
  // capping below it parks the meta row inside the gesture band.
  const closedGap = isDesktop
    ? CLOSED_COMPOSER_BOTTOM_GAP_DESKTOP
    : CLOSED_COMPOSER_BOTTOM_GAP;
  const closedBottomOffset = isDesktop
    ? Math.max(closedGap, insets.bottom + 12)
    : Math.max(closedGap, insets.bottom);
  const gaugeTokens = tokenCount ?? 0;
  // Prefer the selected model's real context window (e.g. Grok 500k). Fallback
  // only when the catalog has not loaded or the model is unknown.
  const selectedModel = selectedModelInfo;
  const contextWindow = Math.max(
    1,
    selectedModel?.context_window && selectedModel.context_window > 0
      ? selectedModel.context_window
      : 200_000,
  );
  const gaugePct = Math.min(100, (gaugeTokens / contextWindow) * 100);
  const gaugeColor =
    gaugeTokens > contextWindow * 0.9
      ? t.error
      : gaugeTokens > contextWindow * 0.6
        ? t.warning
        : t.mutedForeground + '60';
  const gaugeStroke = 3.5;
  const gaugeRadius = (GAUGE_SIZE - gaugeStroke) / 2;
  const gaugeCircumference = 2 * Math.PI * gaugeRadius;
  const gaugeOffset = gaugeCircumference - (gaugePct / 100) * gaugeCircumference;

  // Prefer the measured content band and text-field width once available so
  // deterministic soft-wrap estimates match the actual composer geometry.
  const bandWidth =
    measuredRootWidth > 0
      ? measuredRootWidth
      : contentMaxWidth != null && contentMaxWidth > 0
        ? contentMaxWidth
        : viewportWidth;
  const estimatedInputWidth = Math.max(
    120,
    bandWidth -
      ROOT_HORIZONTAL_PADDING * 2 -
      PILL -
      GAP -
      36 -
      36 -
      INPUT_SIDE_PADDING * 2,
  );
  const compactInputWidth =
    measuredInputWidth > 0 ? measuredInputWidth : estimatedInputWidth;
  const composerLayout = useMemo(
    () => resolveComposerLayout(text, compactInputWidth, isRecording),
    [compactInputWidth, isRecording, text],
  );
  const shouldGrowComposer = composerLayout.expanded;
  const composerInputHeight = composerLayout.inputHeight;
  const composerBarHeight = composerLayout.barHeight;

  const metaReserveHeight = showComposerChrome
    ? META_ROW_HEIGHT + GAUGE_TOP_GAP
    : 0;
  // On iOS the meta row fits inside the 34pt home-indicator band; on Android
  // edge-to-edge gesture navigation `insets.bottom` is smaller (~16–24dp) so
  // subtracting `metaReserveHeight` collapsed paddingBottom to 0 and parked
  // the meta row behind the system gesture bar.
  const paddingBottom = showComposerChrome
    ? Platform.OS === 'android'
      ? Math.max(insets.bottom + 14, 26)
      : Math.max(0, closedBottomOffset - metaReserveHeight)
    : closedBottomOffset;
  // Distance from root bottom to the top of the input/Agent row.
  const inputRowBottom = paddingBottom + metaReserveHeight;
  // Accordion sits just above the Agent FAB.
  const controlsLayerBottom = showComposerChrome
    ? inputRowBottom + PILL + GAP
    : inputRowBottom;
  // Space above the input row where the model list may sit.
  const overlayBottom = inputRowBottom + composerBarHeight + GAP;
  // The activity line is a screen-edge indicator, independent of the composer
  // safe-area inset. Keep it flush with the bottom edge on every platform.
  const controlsLayerWidth = Math.max(
    PILL,
    bandWidth - ROOT_HORIZONTAL_PADDING * 2,
  );
  const modelPopoverTopInset = Math.max(insets.top, 0) + 12;

  // Chat and Hive share a five-control stack. Code adds Build/Plan as the
  // sixth control. Derive picker geometry from the surface profile rather than
  // keeping a six-row offset that overlaps the provider filters on shorter FABs.
  const hasWorkMode = !showComposerChrome ? false : sessionType === 'code';
  const accordionPillCount = hasWorkMode ? 6 : 5;
  const pillsBelowBot = accordionPillCount - 1;
  const surfaceModelPopoverMaxHeight = Math.max(
    PILL * 2,
    MODEL_POPOVER_MAX_HEIGHT - (hasWorkMode ? 0 : PILL + GAP),
  );
  // Bottom edge of the bot/filter row, from the root bottom.
  const botRowBottom =
    controlsLayerBottom + pillsBelowBot * (PILL + GAP);
  // Pin the *top* of the model list snug under the filter row (10px gap),
  // then grow downward toward the input — no floating mid-gap.
  const listTopGap = 10;
  const desktopModelListMaxHeight = Math.max(
    0,
    botRowBottom - listTopGap - overlayBottom,
  );
  const desktopModelListHeight = Math.min(
    surfaceModelPopoverMaxHeight,
    desktopModelListMaxHeight,
  );
  // top = botRowBottom - listTopGap  ⇒  bottom = top - height
  const desktopModelListBottom =
    botRowBottom - listTopGap - desktopModelListHeight;

  const modelPopoverHeight = isDesktop
    ? desktopModelListHeight
    : Math.min(
        surfaceModelPopoverMaxHeight,
        Math.max(0, viewportHeight - overlayBottom - modelPopoverTopInset),
      );
  // Match desktop filter row: n×56px pills on the shared 66px rhythm.
  const providerCount = Math.max(1, visualProviderFilters.length);
  const providerDockWidth =
    providerCount * PILL + Math.max(0, providerCount - 1) * GAP;
  const dockRightInset = ROOT_HORIZONTAL_PADDING + PILL + DOCK_TO_FAB_GAP;
  const modelPopoverWidth = isDesktop
    ? providerDockWidth
    : Math.max(
        0,
        bandWidth - ROOT_HORIZONTAL_PADDING * 2 - PILL - GAP,
      );
  const modelPopoverTargetLeft = isDesktop
    ? bandWidth - dockRightInset - modelPopoverWidth
    : ROOT_HORIZONTAL_PADDING;
  const modelPopoverTargetBottom = (isDesktop
    ? desktopModelListBottom
    : overlayBottom) + composerKeyboardLift;
  const modelPopoverSourceLeft = bandWidth - ROOT_HORIZONTAL_PADDING - PILL;
  const modelPopoverSourceBottom =
    composerKeyboardLift + inputRowBottom + accordionPillCount * PROVIDER_PILL_STEP;
  const isAndroidPlatform = Platform.OS === 'android';
  const modelPopoverClipStyle = useAnimatedStyle(() => {
    const progress = Math.max(0, Math.min(1.12, modelPopoverScale.value));
    if (isAndroidPlatform) {
      // GPU-composited transform-only bloom from the top-right Model pill so
      // BlurView + FlatList never reallocate native surfaces mid-animation.
      const scale = 0.24 + 0.76 * Math.min(1, progress);
      const translateX = (1 - scale) * (modelPopoverWidth * 0.5);
      const translateY = -(1 - scale) * (modelPopoverHeight * 0.5);
      return {
        left: modelPopoverTargetLeft,
        bottom: modelPopoverTargetBottom,
        width: modelPopoverWidth,
        height: modelPopoverHeight,
        borderRadius: RADIUS,
        opacity: Math.min(1, progress * 2.6),
        transform: [
          { translateX },
          { translateY },
          { scale },
        ],
      };
    }
    return {
      left: modelPopoverSourceLeft
        + (modelPopoverTargetLeft - modelPopoverSourceLeft) * progress,
      bottom: modelPopoverSourceBottom
        + (modelPopoverTargetBottom - modelPopoverSourceBottom) * progress,
      width: PILL + (modelPopoverWidth - PILL) * progress,
      height: PILL + (modelPopoverHeight - PILL) * progress,
      borderRadius: RADIUS,
    };
  }, [
    isAndroidPlatform,
    modelPopoverHeight,
    modelPopoverSourceBottom,
    modelPopoverSourceLeft,
    modelPopoverTargetBottom,
    modelPopoverTargetLeft,
    modelPopoverWidth,
  ]);
  const modelPopoverShellStyle = useAnimatedStyle(() => {
    if (isAndroidPlatform) {
      return {
        width: modelPopoverWidth,
        height: modelPopoverHeight,
      };
    }
    const progress = Math.max(0, Math.min(1.25, modelPopoverScale.value));
    const currentLeft = modelPopoverSourceLeft
      + (modelPopoverTargetLeft - modelPopoverSourceLeft) * progress;
    const currentBottom = modelPopoverSourceBottom
      + (modelPopoverTargetBottom - modelPopoverSourceBottom) * progress;
    const currentHeight = PILL + (modelPopoverHeight - PILL) * progress;
    return {
      width: modelPopoverWidth,
      height: modelPopoverHeight,
      transform: [
        { translateX: modelPopoverTargetLeft - currentLeft },
        {
          translateY:
            currentBottom + currentHeight
            - modelPopoverTargetBottom
            - modelPopoverHeight,
        },
      ],
    };
  }, [
    isAndroidPlatform,
    modelPopoverHeight,
    modelPopoverSourceBottom,
    modelPopoverSourceLeft,
    modelPopoverTargetBottom,
    modelPopoverTargetLeft,
    modelPopoverWidth,
  ]);
  const modelPopoverContentStyle = useAnimatedStyle(() => {
    const progress = Math.max(0, Math.min(1, modelPopoverScale.value));
    const revealProgress = Math.max(
      0,
      Math.min(
        1,
        (progress - MODEL_CONTENT_REVEAL_START)
          / (MODEL_CONTENT_REVEAL_END - MODEL_CONTENT_REVEAL_START),
      ),
    );
    return {
      opacity: revealProgress,
      transform: [{
        translateY: (1 - revealProgress) * FAB_POUR_GLYPH_SETTLE_Y,
      }],
    };
  });
  const modelPopoverCoverStyle = useAnimatedStyle(() => ({
    opacity: modelPopoverCoverOpacity.value,
  }));
  return (
    <View pointerEvents="box-none" style={styles.overlayHost}>
      <View
        pointerEvents="box-none"
        style={[
          styles.bandHost,
          contentMaxWidth != null ? { maxWidth: contentMaxWidth } : null,
        ]}
      >
        <View
          pointerEvents="box-none"
          style={[
            styles.root,
            styles.pointerBoxNone,
            {
              paddingBottom,
              bottom: composerKeyboardLift,
            },
          ]}
          onLayout={(event) => {
            const { height, width } = event.nativeEvent.layout;
            const nextWidth = Math.round(width);
            setMeasuredRootWidth((prev) => (prev === nextWidth ? prev : nextWidth));
            if (!onHeightChange) return;
            // This is composer chrome only. Keyboard lift stays visual and never
            // resizes the transcript or feeds its auto-follow geometry.
            const reservedHeight = Math.max(PILL, Math.ceil(height));
            if (reportedComposerHeightRef.current === reservedHeight) return;
            reportedComposerHeightRef.current = reservedHeight;
            onHeightChange(reservedHeight);
          }}
        >
      {/* Attachment previews */}
      {attachments.length > 0 && (
        <View style={styles.attachRow}>
          {attachments.map((att, i) => {
            const isImage = att.type === 'image';
            const isHovered = hoveredAttachmentIndex === i;
            const previewUri = imagePreviewUri(att);
            return (
            <View
              key={`${att.name}-${i}`}
              style={[
                styles.attachThumb,
                { borderColor: isImage && isHovered ? t.userMessage : t.border },
              ]}
            >
              {isImage && previewUri
                ? (
                  <Pressable
                    onPress={(event) => {
                      event.stopPropagation();
                      Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
                      setPreviewAttachment(att);
                    }}
                    onHoverIn={() => setHoveredAttachmentIndex(i)}
                    onHoverOut={() => setHoveredAttachmentIndex(current => current === i ? null : current)}
                    style={({ pressed }) => [
                      styles.attachPreviewButton,
                      pressed && styles.attachPreviewButtonPressed,
                    ]}
                  >
                    <Image source={{ uri: previewUri }} style={styles.attachImg} />
                    <View
                      pointerEvents="none"
                      style={[
                        styles.attachHoverOverlay,
                        styles.ignorePointerEvents,
                        {
                          borderColor: t.userMessage,
                          backgroundColor: `${t.userMessage}22`,
                          opacity: isHovered ? 1 : 0,
                        },
                      ]}
                    />
                  </Pressable>
                )
                : <Text style={[styles.attachName, { color: t.mutedForeground }]} numberOfLines={1}>{att.name}</Text>
              }
              <Pressable
                onPress={(event) => {
                  event.stopPropagation();
                  Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
                  setAttachments(p => p.filter((_, idx) => idx !== i));
                  if (previewAttachment === att) setPreviewAttachment(null);
                  setHoveredAttachmentIndex(current => current === i ? null : current);
                }}
                style={styles.attachX}
              >
                <X size={12} color={t.onAccent} strokeWidth={3} />
              </Pressable>
            </View>
          );
          })}
        </View>
      )}

      {/* L-shape: [input bar] + spacer. Agent lives in AccordionControls
          with the compact pills. iOS 26 uses the fixed native host behind this
          tree; unsupported platforms retain the Skia/graphite surface. */}
      <View style={styles.lRow}>
        {/* Input bar */}
        <View
          style={[
            styles.bar,
            {
              borderColor: inputFocused ? t.glass.borderLight : borderColor,
              height: composerBarHeight,
              // Always rounded-square like FABs — not a full capsule/circle.
              borderRadius: RADIUS,
            },
          ]}
        >
          <AdaptiveMaterial
            active={
              Platform.OS === 'android'
                ? true
                : nativeGlassActive || fixedMaterial.materialActive
            }
            borderRadius={RADIUS}
            tone="regular"
            blurIntensity={28}
            fallbackColor={gooeyFill(theme.scheme)}
            liquidGlassOnly
            respectMotionGate={!nativeGlassActive}
          />
          {Platform.OS === 'ios' && !nativeGlassActive ? (
            <Animated.View
              pointerEvents="none"
              style={[
                StyleSheet.absoluteFill,
                {
                  borderRadius: RADIUS,
                  backgroundColor: gooeyFill(theme.scheme),
                },
                fixedMaterial.coverStyle,
              ]}
            />
          ) : Platform.OS !== 'ios' && Platform.OS !== 'android' ? (
            <View
              pointerEvents="none"
              style={[
                StyleSheet.absoluteFill,
                {
                  borderRadius: RADIUS,
                  backgroundColor: gooeyFill(theme.scheme),
                },
              ]}
            />
          ) : null}
          <View style={styles.barInner}>
            {!isRecording ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel="Expand message editor"
                onPress={() => {
                  void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
                  setExpandedEditorOpen(true);
                  requestAccordionCloseRef.current();
                }}
                style={({ pressed }) => [
                  styles.expandEditorButton,
                  pressed && { backgroundColor: t.glass.backgroundElevated },
                ]}
              >
                <Maximize2
                  size={19}
                  color={t.thinking}
                  strokeWidth={1.85}
                />
              </Pressable>
            ) : null}
            {isRecording
              ? <Waveform active volume={micVolume} />
              : (
                <Pressable
                  onPress={focusCompactInput}
                  accessible={false}
                  style={[
                    styles.inputHitArea,
                    shouldGrowComposer && styles.inputHitAreaExpanded,
                  ]}
                >
                  <TextInput
                    ref={inputRef}
                    style={[
                      styles.input,
                      shouldGrowComposer
                        ? styles.inputExpanded
                        : styles.inputCollapsed,
                      WEB_INPUT_STYLE,
                      {
                        color: t.foreground,
                        // Pure text height from deterministic text/width layout.
                        // Never feed native contentSize back into this value.
                        height: composerInputHeight,
                      },
                    ]}
                    value={text}
                    onChangeText={handleTextChange}
                    onLayout={(event) => {
                      const width = Math.ceil(event.nativeEvent.layout.width);
                      if (width <= 0) return;
                      setMeasuredInputWidth((current) =>
                        current === width ? current : width,
                      );
                    }}
                    onFocus={() => {
                      setInputFocused(true);
                      if (accordionOpen) requestAccordionCloseRef.current();
                    }}
                    onBlur={() => setInputFocused(false)}
                    placeholder={
                      isStreaming
                        ? 'Steer response...'
                        : isHive
                          ? 'Message Hive...'
                          : 'Message Agent...'
                    }
                    placeholderTextColor={t.mutedForeground + '70'}
                    multiline
                    scrollEnabled={composerLayout.scrollEnabled}
                    maxLength={500000}
                    editable={!disabled}
                    keyboardAppearance={theme.scheme}
                  />
                </Pressable>
              )
            }
            <ChatBarActionButton
              isStreaming={isStreaming}
              isRecording={isRecording}
              canSend={canSend}
              hasInput={!disabled && hasInput}
              foreground={t.foreground}
              mutedForeground={t.thinking}
              onPress={handleActionBtn}
              onLongPress={toggleRecording}
            />
          </View>
        </View>

        {showComposerChrome ? <View pointerEvents="none" style={styles.kCol} /> : null}
      </View>

      {/* Composer status row — sits cleanly above bottom safe area */}
      <ChatBarMetaRow
        isDesktop={isDesktop}
        gaugeTokens={gaugeTokens}
        gaugeRadius={gaugeRadius}
        gaugeStroke={gaugeStroke}
        gaugeCircumference={gaugeCircumference}
        gaugeOffset={gaugeOffset}
        gaugeColor={gaugeColor}
        foreground={t.foreground}
        thinkingColor={t.thinking}
        mutedForeground={t.mutedForeground}
        workspaceContext={workspaceContext}
        onWorkspacePress={onWorkspacePress}
        currentModelLabel={currentModelLabel}
        thinkingLabel={thinkingLabel}
        remoteTypist={remoteTypist}
        pillBackground={
          theme.scheme === 'dark'
            ? 'rgba(12, 12, 16, 0.78)'
            : 'rgba(246, 246, 249, 0.84)'
        }
        pillBorder={t.glass.border}
      />
      <ChatBarRunningLine
        active={beamActive && screenActive}
        width={bandWidth}
        cornerClimb={isDesktop ? 0 : RUN_LINE_CORNER_CLIMB}
        theme={theme.scheme}
        style={styles.runLineEdge}
      />
        </View>

      {showComposerChrome ? (
        <View
          pointerEvents="box-none"
          style={[
            styles.controlsLayer,
            styles.pointerBoxNone,
            {
              // Anchored inside the full-viewport host so FAB pills, provider
              // HorizontalScrollView, and model FlatList never overflow outside
              // a short parent view's Android hit-test bounds.
              bottom: composerKeyboardLift + inputRowBottom,
              width: accordionVisible ? controlsLayerWidth : PILL,
              right: ROOT_HORIZONTAL_PADDING,
              zIndex: modelPickerOpen || modelRailOpen ? 40 : 22,
            },
          ]}
        >
          <AccordionControls
            glassMotion={fabGlassMotion}
            nativeGlassActive={nativeGlassActive}
            nativeProviderGlassActive={nativeProviderGlassActive}
            agent={
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={
                  accordionOpen ? 'Close agent controls' : 'Open agent controls'
                }
                accessibilityState={{ expanded: accordionOpen }}
                onPress={toggleAccordion}
                style={[
                  styles.kWrap,
                  {
                    borderColor: kBorder,
                    borderRadius: RADIUS,
                  },
                ]}
              >
                {nativeGlassActive ? null : (
                  <AdaptiveMaterial
                    active={Platform.OS === 'android' ? true : fixedMaterial.materialActive}
                    borderRadius={RADIUS}
                    tone="regular"
                    blurIntensity={28}
                    fallbackColor={gooeyFill(theme.scheme)}
                    interactive
                    liquidGlassOnly
                    respectMotionGate
                  />
                )}
                {nativeGlassActive ? null : Platform.OS === 'ios' ? (
                  <Animated.View
                    pointerEvents="none"
                    style={[
                      StyleSheet.absoluteFill,
                      {
                        borderRadius: RADIUS,
                        backgroundColor: gooeyFill(theme.scheme),
                      },
                      fixedMaterial.coverStyle,
                    ]}
                  />
                ) : Platform.OS !== 'android' ? (
                  <View
                    pointerEvents="none"
                    style={[
                      StyleSheet.absoluteFill,
                      {
                        borderRadius: RADIUS,
                        backgroundColor: gooeyFill(theme.scheme),
                      },
                    ]}
                  />
                ) : null}
                <View style={styles.kInner}>
                  <MitsuroMark size={26} color={kColor} strokeWidth={62} />
                </View>
              </Pressable>
            }
            pillsMounted={accordionVisible}
            thinkingLevel={thinkingLevel}
            onThinkingChange={onThinkingChange}
            permissionMode={permissionMode}
            onPermissionModeToggle={onPermissionModeToggle}
            fastModeEnabled={fastModeEnabled}
            fastModeSupported={fastModeSupported}
            onFastModeToggle={onFastModeToggle}
            mode={mode}
            onModeToggle={onModeToggle}
            onAttach={handleAttach}
            attachPickerOpen={attachPickerOpen}
            onPickPhoto={pickPhoto}
            onPickCamera={pickCamera}
            onPickFile={pickFile}
            onModelSelect={() =>
              !isHive &&
                (modelPickerOpen ? closeModelPicker() : openModelPicker())
            }
            modelPickerOpen={modelRailOpen}
            modelPopoverProgress={modelPopoverScale}
            modelPopoverCoverOpacity={modelPopoverCoverOpacity}
            onModelPopoverMaterialActiveChange={setModelPopoverMaterialActive}
            providerFilters={providerFilterActions}
            selectedProviderFilter={selectedProviderFilter}
            onProviderFiltersReorder={handleProviderFiltersReorder}
            onProviderFilterToggle={(providerId) => {
              setSelectedProviderFilter((current) =>
                current === providerId ? null : providerId,
              );
            }}
            model={model}
            modelInfo={selectedModelInfo}
            isOpen={accordionOpen}
            onToggle={toggleAccordion}
            onCloseComplete={handleAccordionCloseComplete}
            sessionType={sessionType}
          />
        </View>
      ) : null}

      {/* Model popover — under the filter row, same width + right edge */}
      {showComposerChrome && !isHive && modelPickerOpen ? (
        <ChatBarModelPopover
          interactive={modelRailOpen}
          modelPopoverHeight={modelPopoverHeight}
          modelPopoverClipStyle={modelPopoverClipStyle}
          modelPopoverShellStyle={modelPopoverShellStyle}
          modelPopoverContentStyle={modelPopoverContentStyle}
          modelPopoverCoverStyle={modelPopoverCoverStyle}
          materialActive={modelRailOpen && modelPopoverMaterialActive}
          nativeGlassActive={nativeGlassActive}
          borderColor={t.glass.border}
          foreground={t.foreground}
          mutedForeground={t.mutedForeground}
          thinking={t.thinking}
          backgroundPressed={t.glass.backgroundPressed}
          surfaceColor={gooeyFill(theme.scheme)}
          filteredModels={filteredModels}
          selectedModel={selectedModelInfo}
          onSelectModel={handleModelSelectFromPicker}
        />
      ) : null}
      </View>

      <ImagePreviewModal
        visible={Boolean(previewAttachment)}
        uri={imagePreviewUri(previewAttachment)}
        title={previewAttachment?.name}
        onClose={() => setPreviewAttachment(null)}
      />
      <ChatBarExpandedEditor
        visible={expandedEditorOpen}
        text={text}
        onChangeText={handleTextChange}
        onClose={closeExpandedEditor}
        onSend={handleSend}
        canSend={canSend}
        disabled={disabled}
        placeholder={isHive ? "Message Hive..." : "Message Agent..."}
        mutedForeground={t.mutedForeground}
        foreground={t.foreground}
        userMessage={t.userMessage}
        onAccent={t.onAccent}
        border={t.border}
        keyboardAppearance={theme.scheme}
      />
    </View>
  );
}

const styles = StyleSheet.create({
  overlayHost: {
    ...StyleSheet.absoluteFillObject,
    alignItems: 'center',
  },
  bandHost: {
    flex: 1,
    width: '100%',
    position: 'relative',
  },
  root: {
    position: 'absolute',
    left: 0,
    right: 0,
    bottom: 0,
    paddingHorizontal: ROOT_HORIZONTAL_PADDING,
    paddingTop: 6,
  },
  pointerBoxNone: { pointerEvents: 'box-none' },
  ignorePointerEvents: { pointerEvents: 'none' },
  inputHitArea: {
    flex: 1,
    height: '100%',
    justifyContent: 'center',
  },
  inputHitAreaExpanded: {
    justifyContent: 'flex-start',
    paddingVertical: 8,
  },
  attachRow: { flexDirection: 'row', gap: 8, marginBottom: 8, paddingLeft: 4 },
  attachThumb: { width: 52, height: 52, borderRadius: 10, borderWidth: StyleSheet.hairlineWidth, overflow: 'hidden', justifyContent: 'center', alignItems: 'center' },
  attachPreviewButton: { width: '100%', height: '100%' },
  attachPreviewButtonPressed: { opacity: 0.82 },
  attachImg: { width: '100%', height: '100%' },
  attachHoverOverlay: { ...StyleSheet.absoluteFillObject, borderRadius: 10, borderWidth: 2 },
  attachName: { fontSize: 9, paddingHorizontal: 3, textAlign: 'center' },
  attachX: { position: 'absolute', top: 2, right: 2, width: 16, height: 16, borderRadius: 8, backgroundColor: 'rgba(0,0,0,0.6)', justifyContent: 'center', alignItems: 'center', zIndex: 2 },
  runLineEdge: {
    position: 'absolute',
    left: 0,
    right: 0,
    bottom: 0,
    borderRadius: 0,
    zIndex: 2,
  },
  lRow: { flexDirection: 'row', alignItems: 'flex-end', gap: GAP, minHeight: PILL },
  bar: {
    position: 'relative',
    flex: 1,
    height: PILL,
    maxHeight: COMPOSER_MAX_HEIGHT,
    borderRadius: RADIUS,
    overflow: 'hidden',
    borderWidth: StyleSheet.hairlineWidth,
    ...(Platform.OS === 'android'
      ? null
      : { boxShadow: '0 8px 18px rgba(0,0,0,0.22)' }),
  },
  barInner: {
    flexDirection: 'row',
    alignItems: 'center',
    height: '100%',
    paddingHorizontal: INPUT_SIDE_PADDING,
    paddingVertical: 0,
    gap: 4,
  },
  expandEditorButton: {
    width: 32,
    height: 36,
    borderRadius: 12,
    alignItems: 'center',
    justifyContent: 'center',
  },
  btn: { width: 34, height: 34, borderRadius: 17, justifyContent: 'center', alignItems: 'center' },
  input: {
    width: '100%',
    // Height is set inline from deterministic text/width layout.
    // Never use height: '100%' or feed contentSize back into it.
    fontSize: 16.5,
    lineHeight: INPUT_LINE_HEIGHT,
    paddingVertical: 0,
    paddingHorizontal: 6,
  },
  inputCollapsed: {
    // Single centered row inside the pill. barInner alignItems centers it.
    textAlignVertical: 'center',
  },
  inputExpanded: {
    // The outer bar owns expanded vertical inset; the input is text-only.
    textAlignVertical: 'top',
  },
  kCol: {
    width: PILL,
    height: PILL,
    alignItems: 'center',
    justifyContent: 'flex-end',
    overflow: 'visible',
    position: 'relative',
    zIndex: 22,
  },
  controlsLayer: {
    position: 'absolute',
    // bottom/right/width set inline from layout metrics
    alignItems: 'flex-end',
    overflow: 'visible',
  },
  kWrap: {
    position: 'relative',
    width: PILL,
    height: PILL,
    // Rounded square — matches accordion FAB pills (not a circle).
    borderRadius: RADIUS,
    overflow: 'hidden',
    borderWidth: StyleSheet.hairlineWidth,
    ...(Platform.OS === 'android'
      ? null
      : { boxShadow: '0 6px 14px rgba(0,0,0,0.20)' }),
  },
  kInner: {
    flex: 1,
    justifyContent: 'center',
    alignItems: 'center',
  },
});

export const ChatBar = memo(ChatBarComponent);
