import { memo, type ReactNode, useCallback, useMemo, useRef, useState } from "react";
import {
  ActivityIndicator,
  FlatList,
  type StyleProp,
  Text,
  View,
  type ViewStyle,
} from "react-native";
import {
  Bell,
  Cpu,
  ExternalLink,
  Globe,
  Info,
  Link,
  LogOut,
  RefreshCw,
  Server,
  SlidersHorizontal,
  SunMoon,
} from "lucide-react-native";

import type {
  McpServerResponse,
  PortEntry,
  PreviewSettings,
  PreviewSettingsPatch,
  ProviderStatus,
  SkillInfo,
} from "@mitsuro/api";
import type { ColorScheme } from "@mitsuro/ui";

import { openURL } from "../../platform/linking";
import { useThemeContext } from "../../hooks/useTheme";
import { ProviderLogo, hasProviderLogoSvg } from "../brand";
import {
  FocusDrawer,
  GlassPopoverMenu,
  ListRow,
  MitsuroSwitch,
  PillButton,
  SectionGroup,
  TonalField,
  type PopoverAnchor,
} from "../ui/primitives";
import {
  compactServerHost,
  formatNotificationLabel,
  formatSchemeLabel,
} from "./settingsCatalog";
import {
  type ActiveOAuthFlow,
  MessageBanner,
  type NotificationOption,
  type PreviewDraftState,
  type ProviderFormState,
  type SchemeOption,
  previewStatusText,
} from "./shared";
import { styles } from "./styles";

export function ConnectionSection({
  isConfigured,
  isConnected,
  status,
  serverUrl,
  connectError,
  inputUrl,
  inputToken,
  isConnecting,
  onInputUrlChange,
  onInputTokenChange,
  onConnect,
  onReconnect,
  onDisconnect,
}: {
  isConfigured: boolean;
  isConnected: boolean;
  status: string;
  serverUrl?: string | null;
  connectError: string | null;
  inputUrl: string;
  inputToken: string;
  isConnecting: boolean;
  onInputUrlChange: (value: string) => void;
  onInputTokenChange: (value: string) => void;
  onConnect: () => void;
  onReconnect: () => void;
  onDisconnect: () => void;
}) {
  const { theme } = useThemeContext();
  const t = theme.colors;
  const [manualDrawerOpen, setManualDrawerOpen] = useState(false);

  const statusLabel = isConnected
    ? "Connected"
    : status === "disconnecting"
      ? "Disconnecting…"
      : status === "connecting"
        ? "Connecting…"
        : "Disconnected";

  const statusColor = isConnected
    ? t.success
    : status === "connecting"
      ? t.warning
      : t.error;

  const hostLabel = compactServerHost(serverUrl) ?? "No server connected";
  const canConnect = Boolean(inputUrl.trim() && inputToken.trim());

  const handleSubmitConnect = () => {
    onConnect();
    setManualDrawerOpen(false);
  };

  return (
    <>
      <SectionGroup topSpacing="none">
        {isConfigured ? (
          <>
            <ListRow
              title={hostLabel}
              subtitle={serverUrl ?? undefined}
              value={statusLabel}
              valueColor={statusColor}
              icon={
                <View
                  style={[styles.statusDot, { backgroundColor: statusColor }]}
                />
              }
            />
            <MessageBanner text={connectError} />
            <View
              style={[styles.hairlineBlock, { backgroundColor: t.hairline }]}
            />
            <ListRow
              title="Reconnect"
              icon={<RefreshCw size={20} color={t.foreground} strokeWidth={1.8} />}
              disabled={isConnecting}
              onPress={onReconnect}
            />
            <ListRow
              title="Switch server manually"
              icon={<Server size={20} color={t.foreground} strokeWidth={1.8} />}
              chevron
              onPress={() => setManualDrawerOpen(true)}
            />
            <ListRow
              title="Disconnect"
              icon={<LogOut size={20} color={t.error} strokeWidth={1.8} />}
              destructive
              disabled={isConnecting}
              onPress={onDisconnect}
            />
          </>
        ) : (
          <>
            <ListRow
              title="Not connected"
              subtitle="Pair with a QR code or enter your server URL"
              icon={
                <View style={[styles.statusDot, { backgroundColor: t.error }]} />
              }
            />
            <MessageBanner text={connectError} />
            <ListRow
              title="Connect manually"
              subtitle="Enter server URL and access token"
              icon={<Link size={20} color={t.foreground} strokeWidth={1.8} />}
              chevron
              onPress={() => setManualDrawerOpen(true)}
            />
          </>
        )}
      </SectionGroup>

      <FocusDrawer
        visible={manualDrawerOpen}
        title="Connect to server"
        subtitle="Enter your Mitsuro server address and remote access token."
        onClose={() => setManualDrawerOpen(false)}
        footer={
          <PillButton
            label="Connect"
            loading={isConnecting}
            disabled={!canConnect}
            onPress={handleSubmitConnect}
          />
        }
      >
        <TonalField
          label="Server URL"
          value={inputUrl}
          onChangeText={onInputUrlChange}
          placeholder="https://device.tail123.ts.net:8443"
          keyboardType="url"
        />
        <TonalField
          label="Access token"
          value={inputToken}
          onChangeText={onInputTokenChange}
          placeholder="mitsuro_remote_…"
          secureTextEntry
        />
        <MessageBanner text={connectError} />
      </FocusDrawer>
    </>
  );
}

export function ProvidersSection({
  isConnected,
  providersLoading,
  providers,
  providerForms,
  providerUrlForms,
  providerContextForms,
  providerBusyKey,
  providerMessage,
  activeOAuthFlow,
  oauthCode,
  onProviderFormChange,
  onProviderUrlFormChange,
  onProviderContextFormChange,
  onSaveCredential,
  onDeleteCredential,
  onStartOAuth,
  onExchangeOAuthCode,
  onRevokeOAuth,
  onOauthCodeChange,
}: {
  isConnected: boolean;
  providersLoading: boolean;
  providers: ProviderStatus[];
  providerForms: ProviderFormState;
  providerUrlForms: ProviderFormState;
  providerContextForms: ProviderFormState;
  providerBusyKey: string | null;
  providerMessage: string | null;
  activeOAuthFlow: ActiveOAuthFlow | null;
  oauthCode: string;
  onProviderFormChange: (providerId: string, value: string) => void;
  onProviderUrlFormChange: (providerId: string, value: string) => void;
  onProviderContextFormChange: (providerId: string, value: string) => void;
  onSaveCredential: (providerId: string) => void;
  onDeleteCredential: (providerId: string) => void;
  onStartOAuth: (providerId: string) => void;
  onExchangeOAuthCode: () => void;
  onRevokeOAuth: (providerId: string) => void;
  onOauthCodeChange: (value: string) => void;
}) {
  const { theme } = useThemeContext();
  const t = theme.colors;
  const [selectedProviderId, setSelectedProviderId] = useState<string | null>(
    null,
  );

  const cloudProviders = useMemo(
    () => providers.filter((provider) => !provider.is_local),
    [providers],
  );
  const localProviders = useMemo(
    () => providers.filter((provider) => Boolean(provider.is_local)),
    [providers],
  );

  const selectedProvider = useMemo(
    () => providers.find((p) => p.id === selectedProviderId) ?? null,
    [providers, selectedProviderId],
  );

  if (!isConnected) {
    return (
      <View style={styles.emptyWrap}>
        <Text style={[styles.emptyText, { color: t.mutedForeground }]}>
          Connect to a server to manage AI providers.
        </Text>
      </View>
    );
  }

  if (providersLoading && providers.length === 0) {
    return (
      <View style={styles.loadingWrap}>
        <ActivityIndicator color={t.pulse} size="small" />
        <Text style={[styles.loadingText, { color: t.mutedForeground }]}>
          Loading providers…
        </Text>
      </View>
    );
  }

  const renderProviderRow = (
    provider: ProviderStatus,
    index: number,
    total: number,
  ) => {
    const isLocal = Boolean(provider.is_local);
    const ready = provider.configured || provider.has_oauth;
    const statusText = provider.has_oauth
      ? "OAuth"
      : provider.configured
        ? isLocal
          ? "Connected"
          : "API key"
        : undefined;

    const subtitle =
      isLocal && (provider.base_url || provider.default_base_url)
        ? `${provider.base_url ?? provider.default_base_url}${
            provider.context_window ? ` · ${provider.context_window} ctx` : ""
          }`
        : undefined;

    const logo = hasProviderLogoSvg(provider.id) ? (
      <ProviderLogo
        providerId={provider.id}
        label={provider.name}
        color={ready ? t.foreground : t.mutedForeground}
        size={19}
      />
    ) : (
      <Cpu
        size={19}
        color={ready ? t.foreground : t.mutedForeground}
        strokeWidth={1.8}
      />
    );

    return (
      <ListRow
        key={provider.id}
        title={provider.name}
        subtitle={subtitle}
        value={statusText}
        valueColor={ready ? t.success : t.mutedForeground}
        icon={logo}
        chevron
        insetDivider={index < total - 1}
        onPress={() => setSelectedProviderId(provider.id)}
      />
    );
  };

  const bannerTone =
    providerMessage?.includes("saved") ||
    providerMessage?.includes("connected") ||
    providerMessage?.includes("disconnected") ||
    providerMessage?.includes("revoked") ||
    providerMessage?.includes("refreshed")
      ? "info"
      : "error";

  const selectedIsLocal = Boolean(selectedProvider?.is_local);
  const selectedDraft = selectedProvider
    ? (providerForms[selectedProvider.id] ?? "")
    : "";
  const selectedUrlDraft = selectedProvider
    ? (providerUrlForms[selectedProvider.id] ??
      selectedProvider.base_url ??
      selectedProvider.default_base_url ??
      "")
    : "";
  const selectedContextDraft = selectedProvider
    ? (providerContextForms[selectedProvider.id] ??
      (selectedProvider.context_window != null
        ? String(selectedProvider.context_window)
        : ""))
    : "";
  const selectedReady = Boolean(
    selectedProvider && (selectedProvider.configured || selectedProvider.has_oauth),
  );
  const selectedCanSave = selectedProvider
    ? selectedIsLocal
      ? Boolean(selectedUrlDraft.trim())
      : Boolean(selectedDraft.trim())
    : false;
  const selectedOAuthActive = Boolean(
    selectedProvider && activeOAuthFlow?.provider === selectedProvider.id,
  );

  return (
    <>
      <MessageBanner text={providerMessage} tone={bannerTone} />

      {cloudProviders.length > 0 ? (
        <SectionGroup label="Cloud" topSpacing="compact">
          {cloudProviders.map((provider, i) =>
            renderProviderRow(provider, i, cloudProviders.length),
          )}
        </SectionGroup>
      ) : null}

      {localProviders.length > 0 ? (
        <SectionGroup label="Local & self-hosted">
          {localProviders.map((provider, i) =>
            renderProviderRow(provider, i, localProviders.length),
          )}
        </SectionGroup>
      ) : null}

      <FocusDrawer
        visible={Boolean(selectedProvider)}
        title={selectedProvider?.name ?? "Provider"}
        subtitle={
          selectedIsLocal
            ? "Connect to a local or self-hosted OpenAI-compatible model endpoint."
            : "Sign in with your account or save an API key. Credentials stay encrypted on your server."
        }
        onClose={() => setSelectedProviderId(null)}
        footer={
          selectedProvider ? (
            <View style={styles.drawerActions}>
              <PillButton
                label={
                  selectedIsLocal
                    ? selectedReady
                      ? "Save endpoint"
                      : "Connect"
                    : "Save API key"
                }
                loading={providerBusyKey === `save:${selectedProvider.id}`}
                disabled={!selectedCanSave}
                onPress={() => onSaveCredential(selectedProvider.id)}
              />
              {selectedProvider.configured ? (
                <PillButton
                  label={selectedIsLocal ? "Disconnect" : "Remove API key"}
                  variant="destructive"
                  loading={providerBusyKey === `delete:${selectedProvider.id}`}
                  onPress={() => onDeleteCredential(selectedProvider.id)}
                />
              ) : null}
            </View>
          ) : null
        }
      >
        {selectedProvider ? (
          <>
            {selectedProvider.supports_oauth ? (
              <View style={styles.drawerActions}>
                <PillButton
                  label={
                    selectedProvider.has_oauth
                      ? `Reconnect ${selectedProvider.name} OAuth`
                      : `Sign in with ${selectedProvider.name}`
                  }
                  variant="secondary"
                  loading={providerBusyKey === `oauth:${selectedProvider.id}`}
                  onPress={() => onStartOAuth(selectedProvider.id)}
                />
                {selectedProvider.has_oauth ? (
                  <PillButton
                    label="Revoke OAuth"
                    variant="destructive"
                    compact
                    loading={providerBusyKey === `revoke:${selectedProvider.id}`}
                    onPress={() => onRevokeOAuth(selectedProvider.id)}
                  />
                ) : null}
              </View>
            ) : null}

            {selectedOAuthActive && activeOAuthFlow ? (
              <View style={styles.drawerActions}>
                {activeOAuthFlow.userCode ? (
                  <View
                    style={[
                      styles.oauthCodeBox,
                      { backgroundColor: t.inputSurface },
                    ]}
                  >
                    <Text
                      style={[styles.drawerMeta, { color: t.mutedForeground }]}
                    >
                      Device code
                    </Text>
                    <Text
                      selectable
                      style={[styles.oauthCodeValue, { color: t.foreground }]}
                    >
                      {activeOAuthFlow.userCode}
                    </Text>
                  </View>
                ) : null}

                {activeOAuthFlow.pasteCode ? (
                  <>
                    <TonalField
                      label="Authorization code"
                      value={oauthCode}
                      onChangeText={onOauthCodeChange}
                      placeholder="Paste code from browser"
                    />
                    <View style={styles.approvalRow}>
                      <PillButton
                        label="Complete sign-in"
                        compact
                        loading={
                          providerBusyKey ===
                          `exchange:${activeOAuthFlow.provider}`
                        }
                        disabled={!oauthCode.trim()}
                        onPress={onExchangeOAuthCode}
                        style={{ flex: 1 }}
                      />
                      <PillButton
                        label="Open link"
                        variant="secondary"
                        compact
                        icon={
                          <ExternalLink
                            size={14}
                            color={t.foreground}
                            strokeWidth={1.9}
                          />
                        }
                        onPress={() =>
                          void openURL(
                            activeOAuthFlow.verificationUriComplete ??
                              activeOAuthFlow.authUrl,
                          )
                        }
                      />
                    </View>
                  </>
                ) : (
                  <Text
                    style={[styles.drawerMeta, { color: t.mutedForeground }]}
                  >
                    Finish signing in in your browser. Status updates
                    automatically.
                  </Text>
                )}
              </View>
            ) : null}

            {selectedIsLocal ? (
              <>
                <TonalField
                  label="Endpoint URL"
                  value={selectedUrlDraft}
                  onChangeText={(value) =>
                    onProviderUrlFormChange(selectedProvider.id, value)
                  }
                  placeholder={
                    selectedProvider.default_base_url ?? "http://127.0.0.1:8080"
                  }
                  keyboardType="url"
                />
                <TonalField
                  label="Context limit (optional)"
                  value={selectedContextDraft}
                  onChangeText={(value) =>
                    onProviderContextFormChange(selectedProvider.id, value)
                  }
                  placeholder="Auto (e.g. 32768)"
                  keyboardType="number-pad"
                />
              </>
            ) : null}

            <TonalField
              label={selectedIsLocal ? "API key (optional)" : "API key"}
              value={selectedDraft}
              onChangeText={(value) =>
                onProviderFormChange(selectedProvider.id, value)
              }
              placeholder={
                selectedIsLocal
                  ? "Optional bearer token"
                  : selectedProvider.id === "opencode_go" ||
                      selectedProvider.id === "opencode"
                    ? "oc_sk_…"
                    : `Paste ${selectedProvider.name} key`
              }
              secureTextEntry
            />
          </>
        ) : null}
      </FocusDrawer>
    </>
  );
}

export function SkillsSection({
  isConnected,
  loading,
  skills,
  mcpServers = [],
  busyKey,
  message,
  header,
  contentContainerStyle,
  onToggleSkill,
  onToggleMcp,
}: {
  isConnected: boolean;
  loading: boolean;
  skills: SkillInfo[];
  mcpServers?: McpServerResponse[];
  busyKey?: string | null;
  message: string | null;
  header?: ReactNode;
  contentContainerStyle?: StyleProp<ViewStyle>;
  onToggleSkill?: (skill: SkillInfo) => void;
  onToggleMcp?: (server: McpServerResponse) => void;
}) {
  const { theme } = useThemeContext();
  const t = theme.colors;
  const enabledSkillCount = useMemo(
    () => skills.filter((skill) => skill.enabled).length,
    [skills],
  );

  const renderSkillItem = useCallback(
    ({ item, index }: { item: SkillInfo; index: number }) => (
      <SkillRow
        skill={item}
        disabled={busyKey === `skill:${item.name}` || !onToggleSkill}
        insetDivider={index < skills.length - 1}
        onToggle={onToggleSkill ? () => onToggleSkill(item) : undefined}
      />
    ),
    [busyKey, onToggleSkill, skills.length],
  );

  const keyExtractor = useCallback(
    (skill: SkillInfo) => `${skill.source}:${skill.name}`,
    [],
  );

  if (!isConnected) {
    return (
      <View style={[styles.scroll, contentContainerStyle]}>
        {header}
        <View style={styles.emptyWrap}>
          <Text style={[styles.emptyText, { color: t.mutedForeground }]}>
            Connect to a server to manage skills and MCP servers.
          </Text>
        </View>
      </View>
    );
  }

  if (loading && skills.length === 0 && mcpServers.length === 0) {
    return (
      <View style={[styles.scroll, contentContainerStyle]}>
        {header}
        <View style={styles.loadingWrap}>
          <ActivityIndicator color={t.pulse} size="small" />
          <Text style={[styles.loadingText, { color: t.mutedForeground }]}>
            Loading skills &amp; tools…
          </Text>
        </View>
      </View>
    );
  }

  const listHeader = (
    <>
      {header}
      <MessageBanner text={message} />

      {mcpServers.length > 0 ? (
        <SectionGroup label="MCP servers" topSpacing="compact">
          {mcpServers.map((server, idx) => (
            <ListRow
              key={server.name}
              title={server.name}
              subtitle={
                server.connected
                  ? `${server.tool_count} ${server.tool_count === 1 ? "tool" : "tools"}`
                  : server.error || "Disconnected"
              }
              insetDivider={idx < mcpServers.length - 1}
              trailing={
                <MitsuroSwitch
                  value={server.connected}
                  disabled={busyKey === `mcp:${server.name}` || !onToggleMcp}
                  accessibilityLabel={`Toggle ${server.name}`}
                  onValueChange={() => onToggleMcp?.(server)}
                />
              }
            />
          ))}
        </SectionGroup>
      ) : null}

      <View
        style={[
          styles.skillsSectionHeader,
          mcpServers.length > 0
            ? styles.skillsSectionHeaderRegular
            : styles.skillsSectionHeaderCompact,
        ]}
      >
        <Text
          style={[styles.skillsSectionHeaderText, { color: t.mutedForeground }]}
        >
          {skills.length > 0
            ? `Skills · ${enabledSkillCount} of ${skills.length} on`
            : "Skills"}
        </Text>
      </View>
    </>
  );

  return (
    <FlatList
      style={styles.scroll}
      contentContainerStyle={contentContainerStyle ?? styles.scrollContent}
      data={skills}
      keyExtractor={keyExtractor}
      renderItem={renderSkillItem}
      ListHeaderComponent={listHeader}
      ListEmptyComponent={
        <View style={styles.emptyWrap}>
          <Text style={[styles.emptyText, { color: t.mutedForeground }]}>
            No skills installed on this server.
          </Text>
        </View>
      }
      initialNumToRender={16}
      maxToRenderPerBatch={12}
      windowSize={7}
      keyboardShouldPersistTaps="handled"
      showsVerticalScrollIndicator={false}
    />
  );
}

const SkillRow = memo(function SkillRow({
  skill,
  disabled,
  insetDivider,
  onToggle,
}: {
  skill: SkillInfo;
  disabled: boolean;
  insetDivider: boolean;
  onToggle?: () => void;
}) {
  return (
    <ListRow
      title={skill.name}
      subtitle={skill.description}
      insetDivider={insetDivider}
      trailing={
        onToggle ? (
          <MitsuroSwitch
            value={skill.enabled}
            disabled={disabled}
            accessibilityLabel={`Toggle ${skill.name}`}
            onValueChange={onToggle}
          />
        ) : undefined
      }
    />
  );
});

export function PreviewSection({
  isConnected,
  loading,
  previewSettings,
  previewPorts,
  previewDraft,
  busyKey,
  message,
  onToggle,
  onSaveNumbers,
  onDraftChange,
  onTogglePinnedPort,
  onHidePort,
}: {
  isConnected: boolean;
  loading: boolean;
  previewSettings: PreviewSettings | null;
  previewPorts: PortEntry[];
  previewDraft: PreviewDraftState;
  busyKey: string | null;
  message: string | null;
  onToggle: (patch: PreviewSettingsPatch) => void;
  onSaveNumbers: () => void;
  onDraftChange: (draft: PreviewDraftState) => void;
  onRefresh: () => void;
  onTogglePinnedPort: (port: PortEntry) => void;
  onHidePort: (port: PortEntry) => void;
}) {
  const { theme } = useThemeContext();
  const t = theme.colors;
  const [timingDrawerOpen, setTimingDrawerOpen] = useState(false);
  const [selectedPort, setSelectedPort] = useState<PortEntry | null>(null);

  if (!isConnected) {
    return (
      <View style={styles.emptyWrap}>
        <Text style={[styles.emptyText, { color: t.mutedForeground }]}>
          Connect to a server to manage preview &amp; port forwarding.
        </Text>
      </View>
    );
  }

  if (loading && !previewSettings) {
    return (
      <View style={styles.loadingWrap}>
        <ActivityIndicator color={t.pulse} size="small" />
        <Text style={[styles.loadingText, { color: t.mutedForeground }]}>
          Loading preview settings…
        </Text>
      </View>
    );
  }

  if (!previewSettings) {
    return (
      <View style={styles.emptyWrap}>
        <Text style={[styles.emptyText, { color: t.mutedForeground }]}>
          Preview settings are unavailable on this server.
        </Text>
      </View>
    );
  }

  const handleSaveTiming = () => {
    onSaveNumbers();
    setTimingDrawerOpen(false);
  };

  return (
    <>
      <MessageBanner
        text={message}
        tone={message?.includes("failed") ? "error" : "info"}
      />

      <SectionGroup topSpacing="none">
        <ListRow
          title="Port forwarding"
          subtitle="Proxy local development servers"
          insetDivider
          trailing={
            <MitsuroSwitch
              value={previewSettings.enabled}
              disabled={busyKey === "toggle"}
              accessibilityLabel="Toggle port forwarding"
              onValueChange={(enabled) => onToggle({ enabled })}
            />
          }
        />
        <ListRow
          title="HTTP servers only"
          subtitle="Hide non-web listeners"
          insetDivider
          trailing={
            <MitsuroSwitch
              value={previewSettings.show_only_http_like}
              disabled={busyKey === "toggle"}
              accessibilityLabel="Toggle HTTP servers only"
              onValueChange={(show_only_http_like) =>
                onToggle({ show_only_http_like })
              }
            />
          }
        />
        <ListRow
          title="Allow non-HTTP embed"
          insetDivider
          trailing={
            <MitsuroSwitch
              value={previewSettings.allow_force_open_non_http}
              disabled={busyKey === "toggle"}
              accessibilityLabel="Toggle non-HTTP embed"
              onValueChange={(allow_force_open_non_http) =>
                onToggle({ allow_force_open_non_http })
              }
            />
          }
        />
        <ListRow
          title="Probe timing"
          value={`${previewSettings.auto_refresh_secs}s · ${previewSettings.probe_timeout_ms}ms`}
          icon={
            <SlidersHorizontal
              size={20}
              color={t.foreground}
              strokeWidth={1.8}
            />
          }
          chevron
          onPress={() => setTimingDrawerOpen(true)}
        />
      </SectionGroup>

      <SectionGroup label="Visible ports">
        {previewPorts.length === 0 ? (
          <View style={styles.emptyWrap}>
            <Text style={[styles.emptyText, { color: t.mutedForeground }]}>
              No local ports detected right now.
            </Text>
          </View>
        ) : (
          previewPorts.map((port, idx) => (
            <ListRow
              key={port.port}
              title={port.name}
              subtitle={`:${port.port} · ${previewStatusText(port)}`}
              value={port.pinned ? "Pinned" : undefined}
              valueColor={port.pinned ? t.pulse : undefined}
              icon={<Globe size={19} color={t.foreground} strokeWidth={1.8} />}
              chevron
              insetDivider={idx < previewPorts.length - 1}
              onPress={() => setSelectedPort(port)}
            />
          ))
        )}
      </SectionGroup>

      <FocusDrawer
        visible={timingDrawerOpen}
        title="Probe timing"
        subtitle="Control how frequently Mitsuro checks local development ports."
        onClose={() => setTimingDrawerOpen(false)}
        footer={
          <PillButton
            label="Save"
            loading={busyKey === "numbers"}
            onPress={handleSaveTiming}
          />
        }
      >
        <TonalField
          label="Auto refresh (seconds)"
          value={previewDraft.autoRefreshSecs}
          onChangeText={(value) =>
            onDraftChange({ ...previewDraft, autoRefreshSecs: value })
          }
          keyboardType="number-pad"
        />
        <TonalField
          label="Probe timeout (ms)"
          value={previewDraft.probeTimeoutMs}
          onChangeText={(value) =>
            onDraftChange({ ...previewDraft, probeTimeoutMs: value })
          }
          keyboardType="number-pad"
        />
      </FocusDrawer>

      <FocusDrawer
        visible={Boolean(selectedPort)}
        title={selectedPort ? `${selectedPort.name} (:${selectedPort.port})` : "Port"}
        subtitle={selectedPort ? previewStatusText(selectedPort) : undefined}
        onClose={() => setSelectedPort(null)}
        footer={
          selectedPort ? (
            <View style={styles.drawerActions}>
              <PillButton
                label={selectedPort.pinned ? "Unpin port" : "Pin port"}
                loading={busyKey === `pin:${selectedPort.port}`}
                onPress={() => {
                  const target = selectedPort;
                  setSelectedPort(null);
                  onTogglePinnedPort(target);
                }}
              />
              <PillButton
                label="Hide port"
                variant="destructive"
                loading={busyKey === `hide:${selectedPort.port}`}
                onPress={() => {
                  const target = selectedPort;
                  setSelectedPort(null);
                  onHidePort(target);
                }}
              />
            </View>
          ) : null
        }
      >
        <View />
      </FocusDrawer>
    </>
  );
}

export function AppearanceSection({
  colorScheme,
  schemeOptions,
  onSelect,
}: {
  colorScheme: ColorScheme;
  schemeOptions: SchemeOption[];
  onSelect: (scheme: ColorScheme) => void;
}) {
  const { theme } = useThemeContext();
  const t = theme.colors;
  const triggerRef = useRef<View | null>(null);
  const [menuOpen, setMenuOpen] = useState(false);
  const [anchor, setAnchor] = useState<PopoverAnchor | null>(null);

  const openMenu = useCallback(() => {
    triggerRef.current?.measureInWindow((x, y, width, height) => {
      setAnchor({ x, y, width, height });
      setMenuOpen(true);
    });
  }, []);

  const popoverOptions = useMemo(
    () =>
      schemeOptions.map((opt) => ({
        key: opt.key,
        label: opt.label,
      })),
    [schemeOptions],
  );

  return (
    <>
      <SectionGroup
        topSpacing="none"
        footnote={
          theme.scheme === "dark"
            ? "Using Refined Graphite Brass with Pulse Violet accents."
            : "Using Warm Alabaster with calibrated Pulse Violet accents."
        }
      >
        <View ref={triggerRef} collapsable={false}>
          <ListRow
            title="Theme"
            value={formatSchemeLabel(colorScheme)}
            icon={<SunMoon size={20} color={t.foreground} strokeWidth={1.8} />}
            dropdownChevron
            onPress={openMenu}
          />
        </View>
      </SectionGroup>

      <GlassPopoverMenu
        visible={menuOpen}
        anchor={anchor}
        options={popoverOptions}
        selectedKey={colorScheme}
        onSelect={onSelect}
        onClose={() => setMenuOpen(false)}
      />
    </>
  );
}

export function NotificationsSection({
  notificationLevel,
  registrationState,
  lastRegistrationError,
  pendingActionCount,
  notifOptions,
  onSelect,
}: {
  notificationLevel: string;
  registrationState: string;
  lastRegistrationError: string | null;
  pendingActionCount: number;
  notifOptions: NotificationOption[];
  onSelect: (key: NotificationOption["key"]) => void;
}) {
  const { theme } = useThemeContext();
  const t = theme.colors;
  const triggerRef = useRef<View | null>(null);
  const [menuOpen, setMenuOpen] = useState(false);
  const [anchor, setAnchor] = useState<PopoverAnchor | null>(null);

  const openMenu = useCallback(() => {
    triggerRef.current?.measureInWindow((x, y, width, height) => {
      setAnchor({ x, y, width, height });
      setMenuOpen(true);
    });
  }, []);

  const popoverOptions = useMemo(
    () =>
      notifOptions.map((opt) => ({
        key: opt.key,
        label: opt.label,
        subtitle:
          opt.key === "all"
            ? "Every reply and update"
            : opt.key === "important"
              ? "Approvals and completed runs"
              : "Mute all push alerts",
      })),
    [notifOptions],
  );

  const deliveryValue = registrationState.replaceAll("_", " ");

  return (
    <>
      <SectionGroup topSpacing="none">
        <View ref={triggerRef} collapsable={false}>
          <ListRow
            title="Alert level"
            value={formatNotificationLabel(notificationLevel)}
            icon={<Bell size={20} color={t.foreground} strokeWidth={1.8} />}
            dropdownChevron
            insetDivider
            onPress={openMenu}
          />
        </View>
        <ListRow
          title="Push delivery"
          value={deliveryValue}
          subtitle={
            pendingActionCount > 0
              ? `${pendingActionCount} pending ${
                  pendingActionCount === 1 ? "action" : "actions"
                }`
              : undefined
          }
        />
      </SectionGroup>

      <MessageBanner text={lastRegistrationError} />

      <GlassPopoverMenu
        visible={menuOpen}
        anchor={anchor}
        options={popoverOptions}
        selectedKey={notificationLevel as NotificationOption["key"]}
        onSelect={onSelect}
        onClose={() => setMenuOpen(false)}
      />
    </>
  );
}

export function AboutSection() {
  const { theme } = useThemeContext();
  const t = theme.colors;

  return (
    <SectionGroup topSpacing="none">
      <ListRow
        title="Mitsuro"
        subtitle="By Honeycomb Technologies"
        icon={<Info size={20} color={t.foreground} strokeWidth={1.8} />}
      />
    </SectionGroup>
  );
}
