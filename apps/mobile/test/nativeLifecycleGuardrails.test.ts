declare const Deno: {
  test(name: string, fn: () => void | Promise<void>): void;
  readTextFile(path: string): Promise<string>;
};

function assert(condition: unknown, message: string): asserts condition {
  if (!condition) throw new Error(message);
}

Deno.test("mobile app config keeps canonical io.mitsuro.mobile across iOS and Android", async () => {
  const appConfig = JSON.parse(
    await Deno.readTextFile(
      new URL("../app.json", import.meta.url).pathname,
    ),
  );
  assert(
    appConfig.expo?.ios?.bundleIdentifier === "io.mitsuro.mobile" &&
      appConfig.expo?.ios?.supportsTablet === true &&
      appConfig.expo?.ios?.config?.usesNonExemptEncryption === false,
    "iOS must target canonical io.mitsuro.mobile with iPad support and export compliance",
  );
  assert(
    appConfig.expo?.android?.package === "io.mitsuro.mobile",
    "Android must use the canonical io.mitsuro.mobile package identifier",
  );
  const easConfig = JSON.parse(
    await Deno.readTextFile(
      new URL("../eas.json", import.meta.url).pathname,
    ),
  );
  assert(
    easConfig.build?.preview?.android?.buildType === "apk" &&
      easConfig.build?.production?.android?.buildType === "app-bundle" &&
      easConfig.build?.production?.ios?.autoIncrement === true &&
      easConfig.submit?.production?.android?.track === "internal" &&
      easConfig.submit?.production?.ios?.ascAppId !== "6761496828",
    "EAS config must expose Android preview APK, Play Store internal-track AAB, and clean io.mitsuro.mobile iOS config",
  );
  const plugins = Array.isArray(appConfig.expo?.plugins)
    ? appConfig.expo.plugins
    : [];
  const hasIosGhosttyPlugin = plugins.some((plugin: unknown) =>
    plugin === "./plugins/withGhosttyHostAccessory"
  );
  assert(
    hasIosGhosttyPlugin,
    "iOS builds must keep withGhosttyHostAccessory so Ghostty does not duplicate TerminalQuickBar",
  );
});

Deno.test("native Ghostty reconnect and mounting stay bounded", async () => {
  const source = await Deno.readTextFile(
    new URL("../components/toolbox/ToolboxTerminal.tsx", import.meta.url).pathname,
  );
  assert(
    source.includes("MAX_RECONNECT_ATTEMPTS = 8"),
    "the native terminal must cap socket reconnects",
  );
  assert(
    source.includes("RECONNECT_MAX_DELAY_MS"),
    "the native terminal must cap reconnect backoff",
  );
  assert(
    source.includes("visible && renderedTabId") &&
      source.includes("setRenderedTabId(null)"),
    "the native Ghostty surface must unmount while hidden",
  );
  assert(
    source.includes("TAB_MOUNT_SETTLE_MS"),
    "the native terminal must coalesce frantic tab changes",
  );
});

Deno.test("rapid mode input defers heavy activation to the latest requested mode", async () => {
  const screen = await Deno.readTextFile(
    new URL("../app/(tabs)/index.tsx", import.meta.url).pathname,
  );
  const actions = await Deno.readTextFile(
    new URL("../components/chat-screen/useSessionActions.ts", import.meta.url).pathname,
  );
  const controller = await Deno.readTextFile(
    new URL("../components/chat-screen/useSessionController.ts", import.meta.url).pathname,
  );

  assert(
    screen.includes("createLatestIntentScheduler")
      && screen.includes("quietDelayMs: 72")
      && !screen.includes("maxDelayMs: 80")
      && screen.includes("setActiveMode(mode)")
      && !screen.includes("startTransition(() => setActiveMode(mode))"),
    "the quiet-window winner must commit directly instead of starving behind transcript work",
  );
  assert(
    screen.includes("modeForHorizontalSwipe(\n        requestedMode,"),
    "rapid swipes must advance from the latest intent instead of stale deferred content",
  );
  assert(
    screen.includes("mode={requestedMode}"),
    "the visible tab selection must respond before deferred surface activation",
  );
  assert(
    screen.includes("const requestedModeDisplayTitle =")
      && screen.includes("stores.modes[requestedMode].session.getState().title")
      && screen.includes("title={requestedModeDisplayTitle}")
      && /requestedMode === activeMode\s*&&\s*sessionId/.test(screen),
    "the immediate mode selection must never retain or rename the previous mode's title",
  );
  assert(
    screen.includes("const activeTab = tabForSessionType(activeMode)"),
    "composer and session actions must remain bound to the committed deferred mode",
  );
  assert(
    controller.includes("VISIBLE_MODE_HYDRATION_DELAY_MS = 80")
      && controller.includes("state.cancelPendingSessionLoad()")
      && controller.includes("const hydrationTimer = setTimeout"),
    "cold hydration must wait for the visible winner and invalidate hidden work",
  );
  assert(
    controller.includes("PRESENCE_SETTLE_DELAY_MS = 250")
      && controller.includes("schedulePresenceReconcile()"),
    "presence transport must wait for the settled visible mode",
  );
  assert(
    !screen.includes("modeIntentRef") && !screen.includes("commitModeIntent"),
    "mode changes must not drain a serialized commit backlog",
  );
  assert(
    screen.includes("sessionType={activeMode}")
      && !screen.includes('activeMode === "hive" ? ('),
    "Chat, Code, and Hive must reconcile through one stable mobile transcript tree",
  );
  assert(
    !actions.includes("requestedTabRef"),
    "the lower session action layer must not own a competing intent deduper",
  );
  assert(
    !actions.includes("if (index === activeTab)"),
    "rapid duplicate suppression must not compare against stale rendered state",
  );
  assert(
    actions.includes("sessionSelectionSchedulerRef.current?.submit(intent)"),
    "rapid session selection must coalesce before expensive hydration",
  );
  assert(
    screen.includes("cancelPendingSessionSelection()")
      && !actions.includes("activateSessionType"),
    "a newer plain mode intent must cancel pending session selection instead of hydrating twice",
  );
  assert(
    screen.includes("mode === activeModeRef.current")
      && screen.includes("finishModeSwitchSpanRef.current = null"),
    "a burst that settles back on the active mode must close its measurement span",
  );
  assert(
    screen.includes("handledRouteIntentKeyRef")
      && screen.includes("resolveRouteNavigationIntent(routeParams)")
      && !screen.includes("routeParams.sessionId,\n    sessionId,"),
    "a deep-link arrival must be consumed once instead of reclaiming later in-app navigation",
  );
});

Deno.test("settings and transcript secondary surfaces stay bounded", async () => {
  const settings = await Deno.readTextFile(
    new URL("../components/settings/SettingsPanel.tsx", import.meta.url).pathname,
  );
  const settingsSections = await Deno.readTextFile(
    new URL("../components/settings/sections.tsx", import.meta.url).pathname,
  );
  const transcript = await Deno.readTextFile(
    new URL("../components/chat/ChatTranscript.tsx", import.meta.url).pathname,
  );
  assert(
    settings.includes("<ScrollView")
      && !settings.includes("<FlatList")
      && settings.includes("<ConnectionSection")
      && settings.includes("<SkillsSection")
      && settingsSections.includes("<FlatList")
      && settingsSections.includes("initialNumToRender={16}")
      && settingsSections.includes("windowSize={7}"),
    "settings must keep standard sections in a calm ScrollView while virtualizing scrollable skills cleanly without manual pagination",
  );
  assert(
    transcript.match(/contentHeightRef\.current = 0;/g)?.length === 2
      && transcript.includes("initialNumToRender={8}")
      && transcript.includes("maxToRenderPerBatch={6}")
      && transcript.includes("windowSize={7}")
      && transcript.includes("updateCellsBatchingPeriod={32}")
      && transcript.includes("historicalTurns.slice(hiddenHistoricalTurnCount)")
      && transcript.includes("revealOlderHistory")
      && transcript.includes("sourceLength: historicalTurns.length")
      && transcript.includes("preserveRevealedWindow: true")
      && transcript.includes("current.preserveRevealedWindow")
      && transcript.includes("data={transcriptRows}")
      && transcript.includes("row={liveFooterRow}")
      && transcript.includes("maintainVisibleContentPosition"),
    "transcript identity changes must discard stale height, page upward, virtualize completed messages, and preserve revealed history as live turns finalize",
  );
});

Deno.test("configured users can explicitly reopen server setup", async () => {
  const layout = await Deno.readTextFile(
    new URL("../app/_layout.tsx", import.meta.url).pathname,
  );

  assert(
    layout.includes("if (!hasLoadedConnection) return")
      && layout.includes("if (!isConfigured && !inOnboarding)")
      && !layout.includes("isConfigured && inOnboarding"),
    "the root navigator must wait for saved credentials before requiring setup, and must not redirect an explicitly opened configured setup screen",
  );
});

Deno.test("stress controls remain native automation targets", async () => {
  const header = await Deno.readTextFile(
    new URL("../components/navigation/MobileAppHeader.tsx", import.meta.url).pathname,
  );
  const bottomSheet = await Deno.readTextFile(
    new URL("../components/sheets/AppBottomSheet.tsx", import.meta.url).pathname,
  );

  assert(
    header.includes('accessibilityLabel="Open threads"')
      && header.includes('accessibilityLabel="Open toolbox"')
      && !header.includes("Switch to Chat"),
    "the mobile header must expose threads and toolbox controls without the retired Chat/Code mode switcher",
  );
  assert(
    !header.includes("modeLayoutTransition")
      && !header.includes("FadeIn")
      && !header.includes("FadeOut")
      && !header.includes("entering=")
      && !header.includes("exiting="),
    "header chrome must avoid cross-fading competing labels during layout transactions",
  );
  assert(
    header.includes('maxWidth: "100%"')
      && header.includes("flexShrink: 1")
      && header.includes("numberOfLines={1}"),
    "the mobile header title pill must shrink cleanly instead of pushing edge controls off-screen",
  );
  assert(
    bottomSheet.includes("accessibilityHint=\"Tap or drag down\"")
      && bottomSheet.includes("onPress={close}")
      && !bottomSheet.includes('accessibilityRole="adjustable"'),
    "the visible sheet grabber must expose a working tap action in addition to its pan gesture",
  );
});

Deno.test("mobile header owns the top safe-area inset", async () => {
  const header = await Deno.readTextFile(
    new URL("../components/navigation/MobileAppHeader.tsx", import.meta.url).pathname,
  );
  const chatScreen = await Deno.readTextFile(
    new URL("../app/(tabs)/index.tsx", import.meta.url).pathname,
  );

  assert(
    header.includes("useSafeAreaInsets")
      && header.includes("paddingTop: topInset")
      && header.includes("styles.statusBarFill")
      && header.includes("event.nativeEvent.layout.height) - topInset"),
    "header chrome must sit below the status bar and report height without that inset",
  );
  assert(
    chatScreen.includes("const mobileContent =")
      && chatScreen.includes('edges={["top"]}'),
    "the mobile transcript must keep the system status bar as a safe edge",
  );
});

Deno.test("connect deep links have a real route", async () => {
  const connect = await Deno.readTextFile(
    new URL("../app/connect.tsx", import.meta.url).pathname,
  );
  const layout = await Deno.readTextFile(
    new URL("../app/_layout.tsx", import.meta.url).pathname,
  );

  assert(
    connect.includes('router.replace("/")'),
    "the connect host must hand off to chat after useDeepLink applies credentials",
  );
  assert(
    layout.includes('name="connect"'),
    "the root stack must register the connect landing screen",
  );
});

Deno.test("Android glass, Skia overlays, drawer, and toolbox keep O(1) lifecycle invariants", async () => {
  const adaptiveMaterial = await Deno.readTextFile(
    new URL("../components/ui/AdaptiveMaterial.tsx", import.meta.url).pathname,
  );
  const transcript = await Deno.readTextFile(
    new URL("../components/chat/ChatTranscript.tsx", import.meta.url).pathname,
  );
  const accordion = await Deno.readTextFile(
    new URL("../components/chat/AccordionControls.tsx", import.meta.url).pathname,
  );
  const bottomSheet = await Deno.readTextFile(
    new URL("../components/sheets/AppBottomSheet.tsx", import.meta.url).pathname,
  );
  const drawer = await Deno.readTextFile(
    new URL("../components/chat/SessionDrawer.tsx", import.meta.url).pathname,
  );
  const connections = await Deno.readTextFile(
    new URL("../components/toolbox/ToolboxConnections.tsx", import.meta.url).pathname,
  );
  const settingsScreen = await Deno.readTextFile(
    new URL("../app/(tabs)/settings.tsx", import.meta.url).pathname,
  );

  assert(
    adaptiveMaterial.includes("MitsuroGlassLensView") &&
      adaptiveMaterial.includes("paused={blurTarget.suspended}") &&
      adaptiveMaterial.includes("expo-glass-effect") &&
      adaptiveMaterial.includes("NativeGlassView") &&
      adaptiveMaterial.includes("resolveLiquidGlassTintColor"),
    "AdaptiveMaterial must pair standard Apple expo-glass-effect Liquid Glass on iOS with our shared RenderNode MitsuroGlassLensView on Android",
  );
  assert(
    transcript.includes("MitsuroBackdropTargetView") &&
      (transcript.match(/<BlurTargetView/g)?.length ?? 0) <= 1,
    "ChatTranscript must keep one permanent backdrop target across empty and populated threads",
  );
  assert(
    accordion.includes("usePouringWindow") &&
      accordion.includes("verticalGooeyActive") &&
      accordion.includes("providerGooeyActive") &&
      accordion.includes("attachGooeyActive"),
    "FAB Skia gooey canvases must unmount once settled at rest",
  );
  assert(
    bottomSheet.includes("opacity: progress.value > 0.001 ? 1 : 0"),
    "AppBottomSheet must not animate fractional full-screen opacity saveLayers",
  );
  assert(
    !drawer.includes("createRef(") &&
      drawer.includes("SessionDrawerContent") &&
      drawer.includes("PROJECT_ACTIVITY_SETTLE_DELAY_MS"),
    "SessionDrawer must unmount closed work, avoid per-render createRef, and defer git fetches past the open spring",
  );
  assert(
    !connections.includes("  function ToggleRow(") &&
      !connections.includes("  function ConnectionSection(") &&
      connections.includes("const ToggleRow = memo(") &&
      connections.includes("<FlatList") &&
      connections.includes("initialNumToRender={16}") &&
      connections.includes("windowSize={7}"),
    "ToolboxConnections must keep row components at module scope and virtualize scrollable skills",
  );
  assert(
    settingsScreen.includes("useIsFocused") &&
      settingsScreen.includes("active={isFocused}"),
    "Settings tab must gate background refreshes on focus",
  );
});

Deno.test("Fold desktop-mix shell and Android Skia beam keep structural invariants", async () => {
  const breakpoint = await Deno.readTextFile(
    new URL("../hooks/useBreakpoint.ts", import.meta.url).pathname,
  );
  const chatScreen = await Deno.readTextFile(
    new URL("../app/(tabs)/index.tsx", import.meta.url).pathname,
  );
  const toolbox = await Deno.readTextFile(
    new URL("../components/ToolboxPanel.tsx", import.meta.url).pathname,
  );
  const drawer = await Deno.readTextFile(
    new URL("../components/chat/SessionDrawer.tsx", import.meta.url).pathname,
  );
  const runningLine = await Deno.readTextFile(
    new URL("../components/chat/ChatBarRunningLine.native.tsx", import.meta.url).pathname,
  );

  assert(
    breakpoint.includes("FOLD_MIN = 600") &&
      breakpoint.includes("isFoldExpanded") &&
      breakpoint.includes("canDockBothPanes"),
    "useBreakpoint must expose Fold expanded and dual-pane thresholds",
  );
  assert(
    chatScreen.includes("ToolboxRightToolbar") &&
      chatScreen.includes('presentation="sidebar"') &&
      chatScreen.includes('variant="dock"') &&
      chatScreen.includes("leftResizeGesture") &&
      chatScreen.includes("rightResizeGesture") &&
      chatScreen.includes("foldShellRow") &&
      chatScreen.includes("foldLeftAnimatedPane") &&
      chatScreen.includes("requestAnimationFrame"),
    "Chat screen must preserve the single unified tree with animated draggable Liquid Glass Fold sidebars and right toolbar",
  );
  assert(
    !drawer.includes("if (!props.isOpen && (isSidebar || !mounted))") &&
      drawer.includes("if (!isSidebar && !props.isOpen && !mounted)"),
    "Docked Fold SessionDrawer must stay mounted during parent close animations instead of popping out on frame 0",
  );
  assert(
    toolbox.includes("export const ToolboxRightToolbar") &&
      toolbox.includes('justifyContent: "center"') &&
      toolbox.includes("hideTitle={isDock && hideTabRail}"),
    "ToolboxPanel must vertically center ToolboxRightToolbar and suppress duplicate docked tab titles",
  );
  assert(
    drawer.includes("SIDEBAR_VIEW_OPTIONS") &&
      drawer.includes("ListFilter") &&
      drawer.includes("cycleCodeView") &&
      drawer.includes("MotionPressIconButton") &&
      !drawer.includes("sortPopover") &&
      !drawer.includes("MitsuroMark") &&
      !drawer.includes("toggleThreadDensity") &&
      drawer.includes("!isSidebar && onOpenSettings"),
    "SessionDrawer must use the logo-free 1-tap MotionPress 3-line sort + left-unfolding search pill without dropdowns, held sort highlights, density toggles, or duplicate unfolded Settings",
  );
  assert(
    runningLine.includes("AndroidPacedLineBeam") &&
      runningLine.includes("MitsuroLineBeam") &&
      runningLine.includes("ANDROID_BEAM_FRAME_INTERVAL_MS"),
    "Android live streaming must keep the real Skia MitsuroLineBeam aura paced cleanly at 60Hz",
  );
});
