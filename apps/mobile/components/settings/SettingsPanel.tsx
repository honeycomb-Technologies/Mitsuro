import { DevicePairingSection } from "./DevicePairingSection";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
	Alert,
	BackHandler,
	Pressable,
	ScrollView,
	Text,
	View,
} from "react-native";
import {
	Bell,
	BellOff,
	BellRing,
	Blocks,
	Globe,
	Info,
	Monitor,
	Moon,
	RefreshCw,
	Sparkles,
	Sun,
	SunMoon,
	Wifi,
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

import * as Haptics from "../../platform/haptics";
import { openURL } from "../../platform/linking";
import { useConnection } from "../../hooks/useConnection";
import { useBreakpoint } from "../../hooks/useBreakpoint";
import { useNotifications } from "../../hooks/useNotifications";
import { useThemeContext } from "../../hooks/useTheme";
import {
	GlassCircleIconButton,
	ListRow,
	NavHeader,
	SectionGroup,
} from "../ui/primitives";
import {
	AboutSection,
	AppearanceSection,
	ConnectionSection,
	NotificationsSection,
	PreviewSection,
	ProvidersSection,
	SkillsSection,
} from "./sections";
import {
	compactServerHost,
	filterSettingsSearch,
	formatNotificationLabel,
	formatSchemeLabel,
	type SettingsSectionKey,
} from "./settingsCatalog";
import {
	type ActiveOAuthFlow,
	type NotificationOption,
	type PreviewDraftState,
	type ProviderFormState,
	type SchemeOption,
	pollOAuthUntilDone,
	toErrorMessage,
} from "./shared";
import { styles } from "./styles";

interface SettingsPanelProps {
	active?: boolean;
	onClose?: () => void;
	showHeader?: boolean;
}

export function SettingsPanel({
	active = true,
	onClose,
	showHeader = true,
}: SettingsPanelProps) {
	const { theme, colorScheme, setColorScheme } = useThemeContext();
	const { isDesktop, isFoldExpanded } = useBreakpoint();
	const isWideSettings = isDesktop || isFoldExpanded;
	const t = theme.colors;
	const {
		client,
		isConnected,
		isConfigured,
		serverUrl,
		status,
		error: connectionError,
		connect,
		disconnect,
		reconnect,
	} = useConnection();
	const {
		notificationLevel,
		changeNotificationLevel,
		registrationState,
		lastRegistrationError,
		pendingActionCount,
	} = useNotifications();

	const [inputUrl, setInputUrl] = useState("");
	const [inputToken, setInputToken] = useState("");
	const [isConnecting, setIsConnecting] = useState(false);
	const [connectError, setConnectError] = useState<string | null>(null);

	const [providers, setProviders] = useState<ProviderStatus[]>([]);
	const [providerForms, setProviderForms] = useState<ProviderFormState>({});
	const [providerUrlForms, setProviderUrlForms] = useState<ProviderFormState>({});
	const [providerContextForms, setProviderContextForms] =
		useState<ProviderFormState>({});
	const [providersLoading, setProvidersLoading] = useState(false);
	const [providerBusyKey, setProviderBusyKey] = useState<string | null>(null);
	const [providerMessage, setProviderMessage] = useState<string | null>(null);
	const [activeOAuthFlow, setActiveOAuthFlow] =
		useState<ActiveOAuthFlow | null>(null);
	const [oauthCode, setOauthCode] = useState("");

	const [skills, setSkills] = useState<SkillInfo[]>([]);
	const [mcpServers, setMcpServers] = useState<McpServerResponse[]>([]);
	const [skillsLoading, setSkillsLoading] = useState(false);
	const [skillsBusyKey, setSkillsBusyKey] = useState<string | null>(null);
	const [skillsMessage, setSkillsMessage] = useState<string | null>(null);

	const [previewSettings, setPreviewSettings] =
		useState<PreviewSettings | null>(null);
	const [previewPorts, setPreviewPorts] = useState<PortEntry[]>([]);
	const [previewDraft, setPreviewDraft] = useState<PreviewDraftState>({
		autoRefreshSecs: "",
		probeTimeoutMs: "",
	});
	const [previewLoading, setPreviewLoading] = useState(false);
	const [previewBusyKey, setPreviewBusyKey] = useState<string | null>(null);
	const [previewMessage, setPreviewMessage] = useState<string | null>(null);

	// Narrow phones open on the calm X-style root menu (`null`), then drill into
	// pushed pages; wide/unfolded screens keep a live 2-column split.
	const [activeSection, setActiveSection] =
		useState<SettingsSectionKey | null>(null);
	const [searchQuery, setSearchQuery] = useState("");

	const schemeOptions: SchemeOption[] = useMemo(
		() => [
			{ key: "system", label: "System", icon: Monitor },
			{ key: "dark", label: "Dark", icon: Moon },
			{ key: "light", label: "Light", icon: Sun },
		],
		[],
	);

	const notifOptions: NotificationOption[] = useMemo(
		() => [
			{ key: "all", label: "All", icon: BellRing },
			{ key: "important", label: "Important", icon: Bell },
			{ key: "silent", label: "Silent", icon: BellOff },
		],
		[],
	);

	// Hardware back pops subpage -> root settings -> chat cleanly on Android.
	useEffect(() => {
		if (!active || isWideSettings || !activeSection) return;
		const sub = BackHandler.addEventListener("hardwareBackPress", () => {
			setActiveSection(null);
			return true;
		});
		return () => sub.remove();
	}, [active, activeSection, isWideSettings]);

	const loadProviders = useCallback(async () => {
		if (!client) {
			setProviders([]);
			return;
		}

		setProvidersLoading(true);
		try {
			const nextProviders = await client.getCredentials();
			setProviders(nextProviders);
			setProviderUrlForms((current) => {
				const next = { ...current };
				for (const provider of nextProviders) {
					if (!provider.is_local) continue;
					if (!next[provider.id]) {
						next[provider.id] =
							provider.base_url ?? provider.default_base_url ?? "";
					}
				}
				return next;
			});
			setProviderMessage(null);
		} catch (err) {
			setProviderMessage(
				toErrorMessage(err, "Failed to load provider settings."),
			);
		} finally {
			setProvidersLoading(false);
		}
	}, [client]);

	const loadSkills = useCallback(async () => {
		if (!client) {
			setSkills([]);
			setMcpServers([]);
			return;
		}

		setSkillsLoading(true);
		try {
			const [nextSkills, nextServers] = await Promise.all([
				client.getSkills(),
				client.getMcpServers().catch(() => [] as McpServerResponse[]),
			]);
			setSkills(nextSkills);
			setMcpServers(nextServers);
			setSkillsMessage(null);
		} catch (err) {
			setSkillsMessage(toErrorMessage(err, "Failed to load skills."));
		} finally {
			setSkillsLoading(false);
		}
	}, [client]);

	const loadPreview = useCallback(async () => {
		if (!client) {
			setPreviewSettings(null);
			setPreviewPorts([]);
			return;
		}

		setPreviewLoading(true);
		try {
			const response = await client.getPorts();
			setPreviewSettings(response.settings);
			setPreviewPorts(response.ports);
			setPreviewDraft({
				autoRefreshSecs: String(response.settings.auto_refresh_secs),
				probeTimeoutMs: String(response.settings.probe_timeout_ms),
			});
			setPreviewMessage(response.discovery_error ?? null);
		} catch (err) {
			setPreviewMessage(
				toErrorMessage(err, "Failed to load preview settings."),
			);
		} finally {
			setPreviewLoading(false);
		}
	}, [client]);

	const refreshInFlightRef = useRef<Promise<void> | null>(null);
	const lastAutoRefreshAtRef = useRef(0);

	const refreshOperationalState = useCallback(async () => {
		if (!client || !isConnected) return;
		if (refreshInFlightRef.current) {
			return refreshInFlightRef.current;
		}
		const run = Promise.all([
			loadProviders(),
			loadSkills(),
			loadPreview(),
		])
			.then(() => {
				lastAutoRefreshAtRef.current = Date.now();
			})
			.finally(() => {
				if (refreshInFlightRef.current === run) {
					refreshInFlightRef.current = null;
				}
			});
		refreshInFlightRef.current = run;
		return run;
	}, [
		client,
		isConnected,
		loadPreview,
		loadProviders,
		loadSkills,
	]);

	useEffect(() => {
		if (!active || !client || !isConnected) return;
		if (Date.now() - lastAutoRefreshAtRef.current < 15_000) return;
		const timer = setTimeout(() => {
			void refreshOperationalState();
		}, 140);
		return () => clearTimeout(timer);
	}, [active, client, isConnected, refreshOperationalState]);

	const handleConnect = useCallback(async () => {
		if (!inputUrl.trim() || !inputToken.trim()) return;

		setIsConnecting(true);
		setConnectError(null);
		await Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);

		const url = inputUrl.trim().replace(/\/+$/, "");
		const success = await connect(url, inputToken.trim());

		if (success) {
			await Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
			setInputUrl("");
			setInputToken("");
		} else {
			await Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error);
			setConnectError("Connection failed. Check URL and token.");
		}

		setIsConnecting(false);
	}, [connect, inputToken, inputUrl]);

	const handleDisconnect = useCallback(() => {
		Alert.alert("Disconnect", "Remove saved server connection?", [
			{ text: "Cancel", style: "cancel" },
			{
				text: "Disconnect",
				style: "destructive",
				onPress: () => {
					void (async () => {
						setIsConnecting(true);
						setConnectError(null);
						void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Heavy);
						try {
							await disconnect();
						} catch (logoutError) {
							setConnectError(
								toErrorMessage(
									logoutError,
									"Saved server credentials could not be removed. Try Disconnect again.",
								),
							);
							await Haptics.notificationAsync(
								Haptics.NotificationFeedbackType.Error,
							);
						} finally {
							setIsConnecting(false);
						}
					})();
				},
			},
		]);
	}, [disconnect]);

	const updateProviderForm = useCallback(
		(providerId: string, value: string) => {
			setProviderForms((current) => ({ ...current, [providerId]: value }));
		},
		[],
	);

	const updateProviderUrlForm = useCallback(
		(providerId: string, value: string) => {
			setProviderUrlForms((current) => ({ ...current, [providerId]: value }));
		},
		[],
	);

	const updateProviderContextForm = useCallback(
		(providerId: string, value: string) => {
			setProviderContextForms((current) => ({
				...current,
				[providerId]: value,
			}));
		},
		[],
	);

	const handleSaveCredential = useCallback(
		async (providerId: string) => {
			if (!client) return;
			const provider = providers.find((item) => item.id === providerId);
			const isLocal = Boolean(provider?.is_local);
			const apiKey = providerForms[providerId]?.trim() ?? "";
			const baseUrl =
				providerUrlForms[providerId]?.trim() ||
				provider?.base_url ||
				provider?.default_base_url ||
				"";
			if (!isLocal && !apiKey) return;
			if (isLocal && !baseUrl) return;

			let contextWindow: number | null | undefined;
			if (isLocal) {
				const rawCtx = (
					providerContextForms[providerId] ??
					(provider?.context_window != null
						? String(provider.context_window)
						: "")
				).trim();
				if (rawCtx.length === 0) {
					contextWindow = null;
				} else {
					const parsed = Number.parseInt(rawCtx, 10);
					if (
						!Number.isFinite(parsed) ||
						parsed < 4096 ||
						String(parsed) !== rawCtx
					) {
						setProviderMessage(
							"Context window limit must be an integer of at least 4096 tokens.",
						);
						return;
					}
					contextWindow = parsed;
				}
			}

			setProviderBusyKey(`save:${providerId}`);
			try {
				const result = await client.setCredential(
					providerId,
					apiKey,
					isLocal ? baseUrl : undefined,
					isLocal ? contextWindow : undefined,
				);
				if (isLocal) {
					if (result.connection_error) {
						setProviderMessage(
							`${result.name} endpoint saved, but could not reach daemon: ${result.connection_error}`,
						);
					} else {
						const count = result.discovered_models ?? 0;
						setProviderMessage(
							`${result.name} connected (${count} model${count === 1 ? "" : "s"} discovered).`,
						);
					}
					setProviderUrlForms((current) => ({
						...current,
						[providerId]: result.base_url ?? baseUrl,
					}));
					setProviderContextForms((current) => ({
						...current,
						[providerId]:
							result.context_window != null
								? String(result.context_window)
								: "",
					}));
				} else {
					setProviderMessage(`${result.name} API key saved.`);
				}
				setProviderForms((current) => ({ ...current, [providerId]: "" }));
				await client.refreshModels().catch(() => null);
				await loadProviders();
			} catch (err) {
				setProviderMessage(
					toErrorMessage(err, `Failed to save ${providerId} configuration.`),
				);
			} finally {
				setProviderBusyKey(null);
			}
		},
		[
			client,
			loadProviders,
			providerContextForms,
			providerForms,
			providerUrlForms,
			providers,
		],
	);

	const handleDeleteCredential = useCallback(
		async (providerId: string) => {
			if (!client) return;
			const provider = providers.find((item) => item.id === providerId);

			setProviderBusyKey(`delete:${providerId}`);
			try {
				await client.deleteCredential(providerId);
				setProviderMessage(
					provider?.is_local
						? `${provider.name} disconnected.`
						: `${provider?.name ?? providerId} API key removed.`,
				);
				await client.refreshModels().catch(() => null);
				await loadProviders();
			} catch (err) {
				setProviderMessage(
					toErrorMessage(err, `Failed to disconnect ${providerId}.`),
				);
			} finally {
				setProviderBusyKey(null);
			}
		},
		[client, loadProviders, providers],
	);

	const handleStartOAuth = useCallback(
		async (providerId: string) => {
			if (!client) return;

			setProviderBusyKey(`oauth:${providerId}`);
			setProviderMessage(null);
			setOauthCode("");

			try {
				const flow = await client.startOAuth(providerId);
				setActiveOAuthFlow({
					provider: flow.provider,
					flowType: flow.flow_type,
					authUrl: flow.auth_url,
					pasteCode: flow.paste_code,
					userCode: flow.device_code?.user_code ?? null,
					verificationUriComplete:
						flow.device_code?.verification_uri_complete ?? null,
				});

				const authUrl =
					flow.device_code?.verification_uri_complete ?? flow.auth_url;
				if (authUrl.trim().length > 0) {
					await openURL(authUrl);
				}

				if (!flow.paste_code) {
					const status = await pollOAuthUntilDone(
						flow.provider,
						client.getOAuthStatus.bind(client),
					);
					if (status.has_token) {
						setProviderMessage(`${flow.provider} OAuth connected.`);
						setActiveOAuthFlow(null);
						await client.refreshModels().catch(() => null);
						await loadProviders();
					} else {
						setProviderMessage(`${flow.provider} OAuth is still pending.`);
					}
				}
			} catch (err) {
				setProviderMessage(
					toErrorMessage(err, `Failed to start ${providerId} OAuth.`),
				);
			} finally {
				setProviderBusyKey(null);
			}
		},
		[client, loadProviders],
	);

	const handleExchangeOAuthCode = useCallback(async () => {
		if (!client || !activeOAuthFlow || !oauthCode.trim()) return;

		setProviderBusyKey(`exchange:${activeOAuthFlow.provider}`);
		try {
			await client.exchangeOAuthCode(
				activeOAuthFlow.provider,
				oauthCode.trim(),
			);
			setProviderMessage(`${activeOAuthFlow.provider} OAuth connected.`);
			setActiveOAuthFlow(null);
			setOauthCode("");
			await client.refreshModels().catch(() => null);
			await loadProviders();
		} catch (err) {
			setProviderMessage(toErrorMessage(err, "Failed to exchange OAuth code."));
		} finally {
			setProviderBusyKey(null);
		}
	}, [activeOAuthFlow, client, loadProviders, oauthCode]);

	const handleRevokeOAuth = useCallback(
		async (providerId: string) => {
			if (!client) return;

			setProviderBusyKey(`revoke:${providerId}`);
			try {
				await client.revokeOAuth(providerId);
				setProviderMessage(`${providerId} OAuth revoked.`);
				if (activeOAuthFlow?.provider === providerId) {
					setActiveOAuthFlow(null);
					setOauthCode("");
				}
				await client.refreshModels().catch(() => null);
				await loadProviders();
			} catch (err) {
				setProviderMessage(
					toErrorMessage(err, `Failed to revoke ${providerId} OAuth.`),
				);
			} finally {
				setProviderBusyKey(null);
			}
		},
		[activeOAuthFlow?.provider, client, loadProviders],
	);

	const handleRefreshModels = useCallback(async () => {
		if (!client) return;
		setProviderBusyKey("refresh:models");
		setProviderMessage(null);
		try {
			const catalog = await client.refreshModels();
			await loadProviders();
			const count = catalog.models.length;
			setProviderMessage(
				`Model catalog refreshed (${count} model${count === 1 ? "" : "s"}).`,
			);
		} catch (err) {
			setProviderMessage(
				toErrorMessage(err, "Failed to refresh model catalog."),
			);
		} finally {
			setProviderBusyKey(null);
		}
	}, [client, loadProviders]);

	const handleToggleMcp = useCallback(
		async (server: McpServerResponse) => {
			if (!client) return;
			setSkillsBusyKey(`mcp:${server.name}`);
			setSkillsMessage(null);
			try {
				const updated = server.connected
					? await client.disconnectMcpServer(server.name)
					: await client.connectMcpServer(server.name);
				setMcpServers((current) =>
					current.map((entry) =>
						entry.name === updated.name ? updated : entry,
					),
				);
			} catch (err) {
				setSkillsMessage(
					toErrorMessage(err, `Failed to update ${server.name}.`),
				);
			} finally {
				setSkillsBusyKey(null);
			}
		},
		[client],
	);

	const handleToggleSkill = useCallback(
		async (skill: SkillInfo) => {
			if (!client) return;
			setSkillsBusyKey(`skill:${skill.name}`);
			setSkillsMessage(null);
			try {
				const updated = await client.updateSkillPolicy(skill.name, {
					enabled: !skill.enabled,
				});
				setSkills((current) =>
					current.map((entry) =>
						entry.name === updated.name ? updated : entry,
					),
				);
			} catch (err) {
				setSkillsMessage(
					toErrorMessage(err, `Failed to update ${skill.name}.`),
				);
			} finally {
				setSkillsBusyKey(null);
			}
		},
		[client],
	);

	const handleUpdatePreviewToggle = useCallback(
		async (patch: PreviewSettingsPatch) => {
			if (!client || !previewSettings) return;

			setPreviewBusyKey("toggle");
			try {
				const nextSettings = await client.updatePreviewSettings(patch);
				setPreviewSettings(nextSettings);
				await loadPreview();
			} catch (err) {
				setPreviewMessage(
					toErrorMessage(err, "Failed to update preview settings."),
				);
			} finally {
				setPreviewBusyKey(null);
			}
		},
		[client, loadPreview, previewSettings],
	);

	const handleSavePreviewNumbers = useCallback(async () => {
		if (!client) return;

		const autoRefreshSecs = Number.parseInt(previewDraft.autoRefreshSecs, 10);
		const probeTimeoutMs = Number.parseInt(previewDraft.probeTimeoutMs, 10);
		if (!Number.isFinite(autoRefreshSecs) || !Number.isFinite(probeTimeoutMs)) {
			setPreviewMessage(
				"Auto refresh and probe timeout must be valid numbers.",
			);
			return;
		}

		setPreviewBusyKey("numbers");
		try {
			const nextSettings = await client.updatePreviewSettings({
				auto_refresh_secs: autoRefreshSecs,
				probe_timeout_ms: probeTimeoutMs,
			});
			setPreviewSettings(nextSettings);
			await loadPreview();
			setPreviewMessage(null);
		} catch (err) {
			setPreviewMessage(
				toErrorMessage(err, "Failed to save preview timing settings."),
			);
		} finally {
			setPreviewBusyKey(null);
		}
	}, [
		client,
		loadPreview,
		previewDraft.autoRefreshSecs,
		previewDraft.probeTimeoutMs,
	]);

	const handleTogglePinnedPort = useCallback(
		async (port: PortEntry) => {
			if (!client) return;

			setPreviewBusyKey(`pin:${port.port}`);
			try {
				if (port.pinned) {
					await client.removePinnedPort(port.port);
				} else {
					await client.addPinnedPort(port.port);
				}
				await loadPreview();
			} catch (err) {
				setPreviewMessage(
					toErrorMessage(err, `Failed to update port ${port.port}.`),
				);
			} finally {
				setPreviewBusyKey(null);
			}
		},
		[client, loadPreview],
	);

	const handleHidePort = useCallback(
		async (port: PortEntry) => {
			if (!client) return;

			setPreviewBusyKey(`hide:${port.port}`);
			try {
				await client.addHiddenPort(port.port);
				await loadPreview();
			} catch (err) {
				setPreviewMessage(
					toErrorMessage(err, `Failed to hide port ${port.port}.`),
				);
			} finally {
				setPreviewBusyKey(null);
			}
		},
		[client, loadPreview],
	);

	const providersReady = providers.filter(
		(provider) => provider.configured || provider.has_oauth,
	).length;
	const enabledToolsCount =
		skills.filter((s) => s.enabled).length +
		mcpServers.filter((m) => m.connected).length;

	const sections = useMemo(
		() =>
			[
				{
					key: "connection" as const,
					title: "Connection",
					summary: isConnected
						? (compactServerHost(serverUrl) ?? "Connected")
						: "Disconnected",
					icon: Wifi,
				},
				{
					key: "providers" as const,
					title: "AI Providers",
					summary: `${providersReady} ready`,
					icon: Sparkles,
				},
				{
					key: "skills" as const,
					title: "Skills & Tools",
					summary: skillsLoading
						? "Loading…"
						: `${enabledToolsCount} active`,
					icon: Blocks,
				},
				{
					key: "preview" as const,
					title: "Preview & Ports",
					summary: previewSettings?.enabled ? "On" : "Off",
					icon: Globe,
				},
				{
					key: "notifications" as const,
					title: "Notifications",
					summary: formatNotificationLabel(notificationLevel),
					icon: Bell,
				},
				{
					key: "appearance" as const,
					title: "Appearance",
					summary: formatSchemeLabel(colorScheme),
					icon: SunMoon,
				},
				{
					key: "about" as const,
					title: "About",
					summary: undefined,
					icon: Info,
				},
			] as const,
		[
			colorScheme,
			enabledToolsCount,
			isConnected,
			notificationLevel,
			previewSettings?.enabled,
			providersReady,
			serverUrl,
			skillsLoading,
		],
	);

	const searchResults = useMemo(
		() =>
			filterSettingsSearch(
				searchQuery,
				providers.map((p) => p.name),
			),
		[providers, searchQuery],
	);

	const renderHeaderRightAction = (section: SettingsSectionKey) => {
		if (section === "providers" && isConnected) {
			return (
				<GlassCircleIconButton
					accessibilityLabel="Refresh model catalog"
					disabled={providerBusyKey === "refresh:models"}
					onPress={() => void handleRefreshModels()}
				>
					<RefreshCw size={17} color={t.foreground} strokeWidth={1.9} />
				</GlassCircleIconButton>
			);
		}
		if (section === "preview" && isConnected) {
			return (
				<GlassCircleIconButton
					accessibilityLabel="Refresh ports"
					disabled={previewLoading}
					onPress={() => void loadPreview()}
				>
					<RefreshCw size={17} color={t.foreground} strokeWidth={1.9} />
				</GlassCircleIconButton>
			);
		}
		return null;
	};

	const renderSectionBody = (section: SettingsSectionKey) => {
		switch (section) {
			case "connection":
				return (
					<>
						<ConnectionSection
							isConfigured={isConfigured}
							isConnected={isConnected}
							status={status}
							serverUrl={serverUrl}
							connectError={connectError ?? connectionError}
							inputUrl={inputUrl}
							inputToken={inputToken}
							isConnecting={isConnecting}
							onInputUrlChange={setInputUrl}
							onInputTokenChange={setInputToken}
							onConnect={() => void handleConnect()}
							onReconnect={() => void reconnect()}
							onDisconnect={handleDisconnect}
						/>
						{active && <DevicePairingSection />}
					</>
				);
			case "providers":
				return (
					<ProvidersSection
						isConnected={isConnected}
						providersLoading={providersLoading}
						providers={providers}
						providerForms={providerForms}
						providerUrlForms={providerUrlForms}
						providerContextForms={providerContextForms}
						providerBusyKey={providerBusyKey}
						providerMessage={providerMessage}
						activeOAuthFlow={activeOAuthFlow}
						oauthCode={oauthCode}
						onProviderFormChange={updateProviderForm}
						onProviderUrlFormChange={updateProviderUrlForm}
						onProviderContextFormChange={updateProviderContextForm}
						onSaveCredential={(providerId) =>
							void handleSaveCredential(providerId)
						}
						onDeleteCredential={(providerId) =>
							void handleDeleteCredential(providerId)
						}
						onStartOAuth={(providerId) => void handleStartOAuth(providerId)}
						onExchangeOAuthCode={() => void handleExchangeOAuthCode()}
						onRevokeOAuth={(providerId) => void handleRevokeOAuth(providerId)}
						onOauthCodeChange={setOauthCode}
					/>
				);
			case "skills":
				return (
					<SkillsSection
						isConnected={isConnected}
						loading={skillsLoading}
						skills={skills}
						mcpServers={mcpServers}
						busyKey={skillsBusyKey}
						message={skillsMessage}
						onToggleSkill={(skill) => void handleToggleSkill(skill)}
						onToggleMcp={(server) => void handleToggleMcp(server)}
					/>
				);
			case "preview":
				return (
					<PreviewSection
						isConnected={isConnected}
						loading={previewLoading}
						previewSettings={previewSettings}
						previewPorts={previewPorts}
						previewDraft={previewDraft}
						busyKey={previewBusyKey}
						message={previewMessage}
						onToggle={(patch) => void handleUpdatePreviewToggle(patch)}
						onSaveNumbers={() => void handleSavePreviewNumbers()}
						onDraftChange={setPreviewDraft}
						onRefresh={() => void loadPreview()}
						onTogglePinnedPort={(port) => void handleTogglePinnedPort(port)}
						onHidePort={(port) => void handleHidePort(port)}
					/>
				);
			case "appearance":
				return (
					<AppearanceSection
						colorScheme={colorScheme as ColorScheme}
						schemeOptions={schemeOptions}
						onSelect={setColorScheme}
					/>
				);
			case "notifications":
				return (
					<NotificationsSection
						notificationLevel={notificationLevel}
						registrationState={registrationState}
						lastRegistrationError={lastRegistrationError}
						pendingActionCount={pendingActionCount}
						notifOptions={notifOptions}
						onSelect={(level) => void changeNotificationLevel(level)}
					/>
				);
			case "about":
				return <AboutSection />;
		}
	};

	// Wide / Unfolded Fold / Desktop 2-column cardless split
	if (isWideSettings) {
		const activeWideKey: SettingsSectionKey = activeSection ?? "connection";
		const activeMeta =
			sections.find((item) => item.key === activeWideKey) ?? sections[0];
		const visibleNav = searchQuery.trim()
			? sections.filter((s) =>
					searchResults.some((hit) => hit.section === s.key),
				)
			: sections;

		const wideDetailHeader = (
			<View style={styles.wideDetailHeader}>
				<Text style={[styles.wideDetailHeading, { color: t.foreground }]}>
					{activeMeta.title}
				</Text>
				{renderHeaderRightAction(activeWideKey)}
			</View>
		);

		return (
			<View style={[styles.wideRoot, { backgroundColor: t.background }]}>
				<View
					style={[
						styles.wideRail,
						{ backgroundColor: t.background, borderRightColor: t.hairline },
					]}
				>
					{showHeader ? (
						<NavHeader
							onBack={onClose}
							backLabel="Close settings"
							searchValue={searchQuery}
							onSearchChange={setSearchQuery}
						/>
					) : null}
					<ScrollView
						contentContainerStyle={styles.wideRailList}
						keyboardShouldPersistTaps="handled"
						showsVerticalScrollIndicator={false}
					>
						{visibleNav.map((item) => {
							const Icon = item.icon;
							const selected = activeWideKey === item.key;
							return (
								<Pressable
									key={item.key}
									accessibilityRole="tab"
									accessibilityState={{ selected }}
									onPress={() => {
										void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
										setActiveSection(item.key);
									}}
									style={({ pressed }) => [
										styles.wideNavItem,
										selected && { backgroundColor: t.surfaceElevated },
										pressed && !selected && { backgroundColor: t.pressWash },
									]}
								>
									<Icon
										size={18}
										color={selected ? t.foreground : t.mutedForeground}
										strokeWidth={selected ? 2 : 1.8}
									/>
									<Text
										numberOfLines={1}
										style={[
											styles.wideNavTitle,
											{ color: selected ? t.foreground : t.mutedForeground },
										]}
									>
										{item.title}
									</Text>
									{item.summary ? (
										<Text
											numberOfLines={1}
											style={[
												styles.wideNavValue,
												{ color: t.mutedForeground },
											]}
										>
											{item.summary}
										</Text>
									) : null}
								</Pressable>
							);
						})}
					</ScrollView>
				</View>

				{activeWideKey === "skills" ? (
					<View style={styles.wideDetailScroll}>
						<View style={styles.wideDetailSkillsHost}>
							<SkillsSection
								isConnected={isConnected}
								loading={skillsLoading}
								skills={skills}
								mcpServers={mcpServers}
								busyKey={skillsBusyKey}
								message={skillsMessage}
								header={wideDetailHeader}
								contentContainerStyle={styles.wideDetailSkillsContent}
								onToggleSkill={(skill) => void handleToggleSkill(skill)}
								onToggleMcp={(server) => void handleToggleMcp(server)}
							/>
						</View>
					</View>
				) : (
					<ScrollView
						style={styles.wideDetailScroll}
						contentContainerStyle={styles.wideDetailContent}
						keyboardShouldPersistTaps="handled"
						showsVerticalScrollIndicator={false}
					>
						<View style={styles.wideDetailColumn}>
							{wideDetailHeader}
							{renderSectionBody(activeWideKey)}
						</View>
					</ScrollView>
				)}
			</View>
		);
	}

	// Narrow Phone: Subpage pushed view
	if (activeSection) {
		const activeMeta =
			sections.find((item) => item.key === activeSection) ?? sections[0];
		return (
			<View style={[styles.root, { backgroundColor: t.background }]}>
				<NavHeader
					title={activeMeta.title}
					onBack={() => setActiveSection(null)}
					backLabel="Back to settings"
					rightAction={renderHeaderRightAction(activeSection)}
				/>
				{activeSection === "skills" ? (
					renderSectionBody(activeSection)
				) : (
					<ScrollView
						style={styles.scroll}
						contentContainerStyle={styles.scrollContent}
						keyboardShouldPersistTaps="handled"
						showsVerticalScrollIndicator={false}
					>
						{renderSectionBody(activeSection)}
					</ScrollView>
				)}
			</View>
		);
	}

	// Narrow Phone: X-style cardless root settings menu + live search pill
	const isSearching = searchQuery.trim().length > 0;

	return (
		<View style={[styles.root, { backgroundColor: t.background }]}>
			{showHeader ? (
				<NavHeader
					onBack={onClose}
					backLabel="Close settings"
					searchValue={searchQuery}
					onSearchChange={setSearchQuery}
				/>
			) : null}
			<ScrollView
				style={styles.scroll}
				contentContainerStyle={styles.scrollContent}
				keyboardShouldPersistTaps="handled"
				showsVerticalScrollIndicator={false}
			>
				{isSearching ? (
					searchResults.length === 0 ? (
						<View style={styles.emptyWrap}>
							<Text style={[styles.emptyText, { color: t.mutedForeground }]}>
								No settings match "{searchQuery.trim()}".
							</Text>
						</View>
					) : (
						<SectionGroup topSpacing="none">
							{searchResults.map((hit, idx) => (
								<ListRow
									key={hit.id}
									title={hit.title}
									subtitle={hit.sectionLabel}
									chevron
									insetDivider={idx < searchResults.length - 1}
									onPress={() => {
										setSearchQuery("");
										setActiveSection(hit.section);
									}}
								/>
							))}
						</SectionGroup>
					)
				) : (
					<>
						<SectionGroup topSpacing="none">
							{sections.map((item) => {
								const Icon = item.icon;
								return (
									<ListRow
										key={item.key}
										title={item.title}
										value={item.summary}
										icon={
											<Icon
												size={21}
												color={t.foreground}
												strokeWidth={1.8}
											/>
										}
										chevron
										onPress={() => setActiveSection(item.key)}
									/>
								);
							})}
						</SectionGroup>

						<View style={styles.footerStamp}>
							<Text
								style={[
									styles.footerStampText,
									{ color: t.mutedForeground },
								]}
							>
								Mitsuro · Honeycomb Technologies
							</Text>
						</View>
					</>
				)}
			</ScrollView>
		</View>
	);
}
