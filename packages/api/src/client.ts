import {
	authorizeDeviceStream,
	pairingOrigin,
	type PairedDevice,
	type PairingInvitation,
	type PairingOverview,
} from "./pairing";
import { normalizeCitations } from "./citations";
import type {
	AgentMemory,
	AgentControlState,
	AgentStreamCursor,
	AgentStreamEnvelope,
	BranchSwitchResult,
	BrowserAction,
	BrowserActionResponse,
	BrowserAgentRequest,
	BrowserAgentResponse,
	BrowserControlLease,
	BrowserSession,
	BrowserSessionListResponse,
	ChatRequest,
	CreateBrowserSessionRequest,
	CreateProjectRequest,
	CreateScheduleInput,
	CreateSessionWaitRequest,
	CreateThreadTaskRequest,
	DelegatedProgressEvent,
	DelegationEventResponse,
	EnqueueInputRequest,
	GitBranchesResponse,
	GitChangesResponse,
	GitCreateWorktreeResponse,
	GitDiffScope,
	GitFetchResponse,
	GitFileDiffResponse,
	GitInitResponse,
	GitRemoveWorktreeResponse,
	GitShipMessageResponse,
	GitShipRequest,
	GitShipResponse,
	GitStatusResponse,
	GitWorktreesResponse,
	McpServerResponse,
	McpToolResponse,
	MemorySnapshotResponse,
	MemoryType,
	ModelKey,
	ModelsResponse,
	OAuthExchangeResponse,
	OAuthStartResponse,
	OAuthStatusResponse,
	PermissionMode,
	PortListResponse,
	PreviewSettings,
	PreviewSettingsPatch,
	ProjectDto,
	ProjectListResponse,
	PromoteReportToMemoryResponse,
	ProviderStatus,
	QueuedInputDto,
	QueuedInputListResponse,
	ReplaceThreadTasksRequest,
	Report,
	ReportSummary,
	RunScheduleResponse,
	Schedule,
	ScheduleListResponse,
	ServerAccessResponse,
	SessionChildAgentResponse,
	SessionDraftDto,
	SessionPresenceResponse,
	SessionResponse,
	SessionStateResponse,
	SessionTree,
	SessionType,
	SessionWait,
	SessionWaitListResponse,
	SessionWithMessagesResponse,
	SimpleOkResponse,
	SkillInfo,
	SteerRequest,
	SteerResponse,
	StreamCallbacks,
	StreamEvent,
	SwitchBranchRequest,
	TakeBrowserControlResponse,
	TakeAgentControlResponse,
	ThreadSearchResponse,
	ThreadTaskDto,
	ThreadTaskListResponse,
	ToolResultRequest,
	TreeEntry,
	UpdateDraftRequest,
	UpdateProjectRequest,
	UpdateScheduleInput,
	UpdateThreadTaskRequest,
	UsageMetrics,
	WorkflowCommand,
	WorkflowMutation,
	WorkflowSnapshot,
	WorkspaceContinuityResponse,
	WorkspaceMode,
} from "./types";

type UsageStreamEvent = Extract<StreamEvent, { type: "usage" }>;

export function normalizeUsageMetrics(event: UsageStreamEvent): UsageMetrics {
	const cacheCreationInputTokens = event.cache_creation_input_tokens ?? 0;
	const cacheReadInputTokens = event.cache_read_input_tokens ?? 0;
	const reasoningTokens = Math.max(
		0,
		Math.min(event.reasoning_tokens ?? 0, Math.max(0, event.completion_tokens)),
	);
	const inputTokens =
		event.input_tokens ??
		event.prompt_tokens + cacheCreationInputTokens + cacheReadInputTokens;
	const representedTotal = inputTokens + event.completion_tokens;

	return {
		promptTokens: event.prompt_tokens,
		inputTokens,
		completionTokens: event.completion_tokens,
		reasoningTokens,
		cacheCreationInputTokens,
		cacheReadInputTokens,
		totalTokens: Math.max(event.total_tokens ?? 0, representedTotal),
	};
}

const STREAM_ACTIVITY_TIMEOUT = 240_000;
const MITSURO_CONTROL_LEASE_HEADER = "X-Mitsuro-Control-Lease";
const MITSURO_CLIENT_ID_HEADER = "X-Mitsuro-Client-Id";
const MITSURO_SURFACE_HEADER = "X-Mitsuro-Surface";
const MAX_COMPATIBILITY_AGENT_LEASES = 512;

function monotonicNow(): number {
	return globalThis.performance?.now?.() ?? Date.now();
}

function createAgentControlClientId(): string {
	const random = globalThis.crypto?.randomUUID?.();
	if (random) return `mitsuro-api-${random}`;
	return `mitsuro-api-${Date.now().toString(36)}-${Math.random()
		.toString(36)
		.slice(2)}`;
}

function isAbortError(error: unknown): boolean {
	return error instanceof Error && error.name === "AbortError";
}

function httpStatusClass(status: number): string {
	if (status >= 200 && status < 300) return "http.2xx";
	if (status >= 300 && status < 400) return "http.3xx";
	if (status >= 400 && status < 500) return "http.4xx";
	if (status >= 500) return "http.5xx";
	return "http.unknown";
}

function requestDiagnosticName(path: string): string {
	const route = path.split("?", 1)[0] ?? path;
	if (route === "/sessions") return "api.sessions.catalog";
	if (route === "/sessions/directories") return "api.sessions.directories";
	if (route.startsWith("/sessions/")) {
		const segments = route.split("/").filter(Boolean);
		const subroute = segments[2];
		if (!subroute) return "api.sessions.detail";
		if (subroute === "state") return "api.sessions.state";
		if (subroute === "workflow") return "api.sessions.workflow";
		if (subroute === "presence") return "api.sessions.presence";
		if (subroute === "cancel" || subroute === "pinch") {
			return "api.sessions.action";
		}
		return "api.sessions";
	}
	if (route.startsWith("/models")) return "api.models";
	if (route.startsWith("/credentials")) return "api.credentials";
	if (route.startsWith("/auth")) return "api.auth";
	if (route.startsWith("/mcp")) return "api.mcp";
	if (route.startsWith("/skills")) return "api.skills";
	if (route.startsWith("/ports") || route.startsWith("/settings/preview")) {
		return "api.ports";
	}
	if (route.startsWith("/schedules")) return "api.schedules";
	if (route.startsWith("/git")) return "api.git";
	if (route.startsWith("/files")) return "api.files";
	if (route.startsWith("/push")) {
		return "api.notifications";
	}
	if (route.startsWith("/chat")) return "api.stream";
	return "api.other";
}

function apiErrorMessage(body: string, fallback: string): string {
	if (!body) return fallback;
	try {
		const parsed = JSON.parse(body) as { error?: unknown; message?: unknown };
		if (typeof parsed.error === "string" && parsed.error.trim()) {
			return parsed.error;
		}
		if (typeof parsed.message === "string" && parsed.message.trim()) {
			return parsed.message;
		}
	} catch {
		// Plain-text provider and proxy errors are already human-readable.
	}
	return body;
}

export interface MitsuroClientConfig {
	baseUrl: string;
	token?: string;
	/** Optional stable surface identifier ("ios", "android", "web", etc.). */
	surface?: string;
	/** Optional explicit client ID for live sync & origin attribution. */
	clientId?: string;
	/** Custom fetch implementation for environments without streaming support (e.g. React Native). */
	fetchImpl?: typeof fetch;
	/** Content-free request lifecycle observer for app-owned diagnostics. */
	requestObserver?: (event: MitsuroRequestDiagnostic) => void;
}

export type MitsuroRequestDiagnosticOutcome =
	"start" | "complete" | "cancel" | "error";

export interface MitsuroRequestDiagnostic {
	name: string;
	outcome: MitsuroRequestDiagnosticOutcome;
	durationMs?: number;
	code?: string;
}

export class MitsuroApiError extends Error {
	constructor(
		public readonly status: number,
		message: string,
		public readonly responseBody: string,
	) {
		super(`API ${status}: ${message}`);
		this.name = "MitsuroApiError";
	}
}

export class MitsuroClient {
	private baseUrl: string;
	private token: string | undefined;
	private fetchFn: typeof fetch;
	private requestObserver: MitsuroClientConfig["requestObserver"];
	private delegationEventListeners = new Set<
		(event: DelegationEventResponse) => void
	>();
	private readonly agentControlClientId: string;
	private readonly surface: string;
	private readonly agentControlLeases = new Map<string, string>();
	private readonly agentControlClaims = new Map<
		string,
		Promise<string | null>
	>();

	constructor(config: MitsuroClientConfig) {
		this.baseUrl = config.baseUrl.replace(/\/+$/, "");
		this.token = config.token;
		this.agentControlClientId =
			config.clientId?.trim() || createAgentControlClientId();
		this.surface = config.surface?.trim() || "web";
		const fetchImpl = config.fetchImpl ?? globalThis.fetch.bind(globalThis);
		if (this.token?.startsWith("mitsuro_device_")) {
			const origin = pairingOrigin(this.baseUrl);
			this.fetchFn = (input, options) => {
				const destination = new URL(
					typeof input === "string"
						? input
						: input instanceof URL
							? input.href
							: input.url,
					origin,
				);
				if (
					destination.origin !== origin ||
					destination.username ||
					destination.password
				) {
					return Promise.reject(
						new Error("Device credentials cannot be sent to another server"),
					);
				}
				return fetchImpl(input, {
					...options,
					redirect: "error",
					credentials: "omit",
				});
			};
		} else {
			this.fetchFn = fetchImpl;
		}
		this.requestObserver = config.requestObserver;
	}

	getClientId(): string {
		return this.agentControlClientId;
	}

	getSurface(): string {
		return this.surface;
	}

	private getSyncWebSocketBaseUrl(): string {
		const wsBase = this.baseUrl.startsWith("https://")
			? `wss://${this.baseUrl.slice("https://".length)}`
			: this.baseUrl.startsWith("http://")
				? `ws://${this.baseUrl.slice("http://".length)}`
				: `ws://${this.baseUrl}`;
		return `${wsBase}/ws/sync`;
	}

	getSyncWebSocketUrl(): string {
		const base = this.getSyncWebSocketBaseUrl();
		// Paired device credentials never enter WebSocket URLs; callers should use
		// resolveSyncWebSocketUrl() to mint a 30s one-use stream ticket instead.
		if (!this.token || this.token.startsWith("mitsuro_device_")) {
			return base;
		}
		return `${base}?token=${encodeURIComponent(this.token)}`;
	}

	async resolveSyncWebSocketUrl(signal?: AbortSignal): Promise<string> {
		if (this.token?.startsWith("mitsuro_device_")) {
			return authorizeDeviceStream(
				this.getSyncWebSocketBaseUrl(),
				this.token,
				signal,
				this.fetchFn,
			);
		}
		return this.getSyncWebSocketUrl();
	}

	dispatchStreamEvent(event: StreamEvent, callbacks: StreamCallbacks): void {
		this.handleEvent(event, callbacks);
	}

	/**
	 * Observe durable child lifecycle/conversation events already carried by an
	 * attached chat stream. Consumers own their initial HTTP hydration and only
	 * subscribe while the child surface is mounted.
	 */
	subscribeDelegationEvents(
		listener: (event: DelegationEventResponse) => void,
	): () => void {
		this.delegationEventListeners.add(listener);
		return () => this.delegationEventListeners.delete(listener);
	}

	private headers(): Record<string, string> {
		const h: Record<string, string> = {
			"Content-Type": "application/json",
			[MITSURO_CLIENT_ID_HEADER]: this.agentControlClientId,
			[MITSURO_SURFACE_HEADER]: this.surface,
		};
		if (this.token) {
			h["Authorization"] = `Bearer ${this.token}`;
		}
		return h;
	}

	private apiFetch(path: string, options: RequestInit): Promise<Response> {
		return this.fetchFn(`${this.baseUrl}/api${path}`, options);
	}

	private ensureAgentControl(sessionId: string): Promise<string | null> {
		const existing = this.agentControlClaims.get(sessionId);
		if (existing) return existing;
		const claim = this.resolveAgentControl(sessionId).finally(() => {
			if (this.agentControlClaims.get(sessionId) === claim) {
				this.agentControlClaims.delete(sessionId);
			}
		});
		this.agentControlClaims.set(sessionId, claim);
		return claim;
	}

	private async resolveAgentControl(sessionId: string): Promise<string | null> {
		const path = `/sessions/${encodeURIComponent(sessionId)}/control`;
		const summaryResponse = await this.apiFetch(path, {
			method: "GET",
			headers: this.headers(),
		});
		if (summaryResponse.redirected) {
			throw new MitsuroApiError(summaryResponse.status, "Agent control probe was redirected", "");
		}
		if (summaryResponse.status === 409 || summaryResponse.status === 404) {
			return null;
		}
		if (!summaryResponse.ok) {
			const text = await summaryResponse.text().catch(() => "Request failed");
			throw new MitsuroApiError(
				summaryResponse.status,
				apiErrorMessage(text, "Could not inspect Agent control"),
				text,
			);
		}
		const summaryText = await summaryResponse.text();
		const contentType = summaryResponse.headers.get("content-type")
			?.split(";", 1)[0]?.trim().toLowerCase();
		// Pre-lease servers send their SPA (or no-web placeholder) for unknown
		// routes. Re-probe on every mutation so a server upgrade takes effect.
		if (summaryResponse.status === 200 && (
			(contentType === "text/html" && /^\s*(?:<!doctype html(?:\s|>)|<html(?:\s|>))/i.test(summaryText)) ||
			(contentType === "text/plain" && summaryText ===
				"Mitsuro API server running. Web frontend not embedded in this build.")
		)) {
			return null;
		}
		const summary = JSON.parse(summaryText) as AgentControlState;
		if (!summary || typeof summary !== "object" || summary.session_id !== sessionId ||
			!Number.isSafeInteger(summary.ttl_seconds) || summary.ttl_seconds < 0 ||
			(summary.controller != null && (typeof summary.controller !== "object" ||
				typeof summary.controller.client_id !== "string" ||
				typeof summary.controller.expires_at !== "string"))) {
			throw new MitsuroApiError(summaryResponse.status, "Invalid Agent control response", summaryText);
		}
		if (summary.controller?.client_id === this.agentControlClientId) {
			const cached = this.agentControlLeases.get(sessionId);
			if (cached) return cached;
		}

		// Seamless same-owner co-control: adopt control cleanly when switching surfaces.
		const takeResponse = await this.apiFetch(path, {
			method: "POST",
			headers: this.headers(),
			body: JSON.stringify({
				client_id: this.agentControlClientId,
				force: Boolean(
					summary.controller &&
						summary.controller.client_id !== this.agentControlClientId,
				),
			}),
		});
		if (!takeResponse.ok) {
			const text = await takeResponse.text().catch(() => "Request failed");
			throw new MitsuroApiError(
				takeResponse.status,
				apiErrorMessage(text, "Could not take Agent control"),
				text,
			);
		}
		const taken = (await takeResponse.json()) as TakeAgentControlResponse;
		const token = taken.lease.lease_token;
		if (this.agentControlLeases.size >= MAX_COMPATIBILITY_AGENT_LEASES) {
			const oldest = this.agentControlLeases.keys().next().value;
			if (typeof oldest === "string") this.agentControlLeases.delete(oldest);
		}
		this.agentControlLeases.set(sessionId, token);
		return token;
	}

	private async agentMutationHeaders(
		sessionId: string,
	): Promise<Record<string, string>> {
		const lease = await this.ensureAgentControl(sessionId);
		return lease ? { [MITSURO_CONTROL_LEASE_HEADER]: lease } : {};
	}

	private async request<T>(
		path: string,
		options: RequestInit = {},
	): Promise<T> {
		const diagnosticName = requestDiagnosticName(path);
		const startedAt = monotonicNow();
		this.observeRequest(diagnosticName, "start");
		let response: Response;
		try {
			const requestOptions = {
				...options,
				headers: {
					...this.headers(),
					...(options.headers as Record<string, string>),
				},
			};
			response = await this.apiFetch(path, requestOptions);
		} catch (error) {
			this.observeRequest(
				diagnosticName,
				isAbortError(error) ? "cancel" : "error",
				startedAt,
				isAbortError(error) ? "request.abort" : "network.error",
			);
			throw error;
		}

		if (!response.ok) {
			const text = await response.text().catch(() => "Request failed");
			const message = apiErrorMessage(text, "Request failed");
			this.observeRequest(
				diagnosticName,
				"error",
				startedAt,
				httpStatusClass(response.status),
			);
			throw new MitsuroApiError(response.status, message, text);
		}

		if (response.status === 204 || response.status === 205) {
			this.observeRequest(
				diagnosticName,
				"complete",
				startedAt,
				httpStatusClass(response.status),
			);
			return undefined as T;
		}

		try {
			const result = (await response.json()) as T;
			this.observeRequest(
				diagnosticName,
				"complete",
				startedAt,
				httpStatusClass(response.status),
			);
			return result;
		} catch (error) {
			this.observeRequest(diagnosticName, "error", startedAt, "decode.error");
			throw error;
		}
	}

	private observeRequest(
		name: string,
		outcome: MitsuroRequestDiagnosticOutcome,
		startedAt?: number,
		code?: string,
	): void {
		try {
			this.requestObserver?.({
				name,
				outcome,
				durationMs:
					startedAt === undefined
						? undefined
						: Math.max(0, monotonicNow() - startedAt),
				code,
			});
		} catch {
			// Diagnostics must never change request behavior.
		}
	}

	// Health & Auth
	async checkHealth(signal?: AbortSignal): Promise<boolean> {
		const diagnosticName = "api.health";
		const startedAt = monotonicNow();
		this.observeRequest(diagnosticName, "start");
		try {
			let resp = await this.fetchFn(`${this.baseUrl}/health`, {
				signal,
				headers: this.headers(),
			});
			if (resp.ok && this.token?.startsWith("mitsuro_device_")) {
				resp = await this.fetchFn(`${this.baseUrl}/api/device-session`, {
					signal,
					headers: this.headers(),
				});
			}
			this.observeRequest(
				diagnosticName,
				resp.ok ? "complete" : "error",
				startedAt,
				httpStatusClass(resp.status),
			);
			return resp.ok;
		} catch (error) {
			this.observeRequest(
				diagnosticName,
				isAbortError(error) ? "cancel" : "error",
				startedAt,
				isAbortError(error) ? "request.abort" : "network.error",
			);
			return false;
		}
	}

	async bootstrapAuth(): Promise<boolean> {
		// Verify that the configured bearer token is actually accepted by an
		// authenticated API route rather than relying on unauthenticated /health.
		// Paired device credentials use `/api/device-session` because owner-only
		// `/api/server/access` intentionally denies device credentials.
		const diagnosticName = "api.auth";
		const startedAt = monotonicNow();
		this.observeRequest(diagnosticName, "start");
		try {
			const probePath = this.token?.startsWith("mitsuro_device_")
				? "/device-session"
				: "/server/access";
			const resp = await this.apiFetch(probePath, {
				method: "GET",
				headers: this.headers(),
			});
			if (resp.status === 401 || resp.status === 403) {
				this.observeRequest(
					diagnosticName,
					"error",
					startedAt,
					httpStatusClass(resp.status),
				);
				return false;
			}
			if (resp.ok) {
				this.observeRequest(diagnosticName, "complete", startedAt, "http.2xx");
				return true;
			}
			// Backward compatibility for older servers without /api/server/access.
			if (resp.status === 404) {
				const fallback = await this.apiFetch("/sessions?limit=1", {
					method: "GET",
					headers: this.headers(),
				});
				const ok = fallback.ok;
				this.observeRequest(
					diagnosticName,
					ok ? "complete" : "error",
					startedAt,
					httpStatusClass(fallback.status),
				);
				return ok;
			}
			this.observeRequest(
				diagnosticName,
				"error",
				startedAt,
				httpStatusClass(resp.status),
			);
			return false;
		} catch (error) {
			this.observeRequest(
				diagnosticName,
				isAbortError(error) ? "cancel" : "error",
				startedAt,
				isAbortError(error) ? "request.abort" : "network.error",
			);
			return false;
		}
	}

	// Notifications
	async registerExpoPushDevice(
		expoPushToken: string,
		platform: import("./types").PushPlatform,
		notificationLevel: import("./types").NotificationDeliveryLevel,
	): Promise<import("./types").ExpoPushRegisterResponse> {
		return this.request("/push/expo/register", {
			method: "POST",
			body: JSON.stringify({
				expo_push_token: expoPushToken,
				platform,
				notification_level: notificationLevel,
			}),
		});
	}

	async unregisterExpoPushDevice(
		expoPushToken: string,
	): Promise<{ removed: boolean }> {
		return this.request("/push/expo/register", {
			method: "DELETE",
			body: JSON.stringify({
				expo_push_token: expoPushToken,
			}),
		});
	}

	// Sessions
	async getWorkspaceContinuity(
		workingDir?: string | null,
	): Promise<WorkspaceContinuityResponse> {
		const params = new URLSearchParams();
		if (workingDir?.trim()) {
			params.set("working_dir", workingDir.trim());
		}
		const query = params.toString();
		return this.request(`/sessions/continuity${query ? `?${query}` : ""}`);
	}

	async getSessionDraft(sessionId: string): Promise<SessionDraftDto> {
		return this.request(
			`/sessions/${encodeURIComponent(sessionId)}/draft`,
		);
	}

	async putSessionDraft(
		sessionId: string,
		request: UpdateDraftRequest,
	): Promise<SessionDraftDto> {
		return this.request(
			`/sessions/${encodeURIComponent(sessionId)}/draft`,
			{
				method: "PUT",
				body: JSON.stringify(request),
			},
		);
	}

	async deleteSessionDraft(sessionId: string): Promise<SessionDraftDto> {
		return this.request(
			`/sessions/${encodeURIComponent(sessionId)}/draft`,
			{ method: "DELETE" },
		);
	}

	async getSessions(options?: { includeArchived?: boolean }): Promise<SessionResponse[]> {
		const params = new URLSearchParams();
		if (options?.includeArchived) {
			params.set("include_archived", "true");
		}
		const query = params.toString();
		return this.request(`/sessions${query ? `?${query}` : ""}`);
	}

	async getSession(id: string): Promise<SessionWithMessagesResponse> {
		return this.request(`/sessions/${id}`);
	}

	async createSession(
		title?: string,
		projectDir?: string,
		targetBranch?: string | null,
		workspaceMode?: WorkspaceMode,
		sessionType?: SessionType,
		permissionMode?: PermissionMode,
	): Promise<SessionResponse> {
		return this.request("/sessions", {
			method: "POST",
			body: JSON.stringify({
				title: title ?? undefined,
				project_dir: projectDir ?? undefined,
				target_branch: targetBranch ?? undefined,
				workspace_mode: workspaceMode ?? undefined,
				session_type: sessionType ?? undefined,
				permission_mode: permissionMode ?? undefined,
			}),
		});
	}

	async updateSession(
		id: string,
		data: Partial<{
			title: string;
			mode: string;
			model: string | null;
			model_key: ModelKey | null;
			target_branch: string | null;
			targetBranch: string | null;
			permission_mode: PermissionMode;
			pinned: boolean;
			archived: boolean;
		}>,
	): Promise<SessionResponse> {
		return this.request(`/sessions/${id}`, {
			method: "PATCH",
			body: JSON.stringify(data),
		});
	}

	async deleteSession(id: string): Promise<void> {
		await this.request(`/sessions/${id}`, { method: "DELETE" });
	}

	async getSessionChildren(
		id: string,
		options?: { signal?: AbortSignal },
	): Promise<SessionChildAgentResponse[]> {
		try {
			return await this.request(`/sessions/${id}/children`, {
				signal: options?.signal,
			});
		} catch (error) {
			if (
				error instanceof Error &&
				/\b404\b/.test(error.message)
			) {
				return [];
			}
			throw error;
		}
	}

	async getSessionState(
		id: string,
		options?: {
			includeDelegatedHistory?: boolean;
			delegationAfterCursor?: number;
			signal?: AbortSignal;
		},
	): Promise<SessionStateResponse> {
		const params = new URLSearchParams();
		if (options?.includeDelegatedHistory) {
			params.set("include_delegated_history", "true");
		}
		if (options?.delegationAfterCursor !== undefined) {
			params.set(
				"delegation_after_cursor",
				String(Math.max(0, Math.trunc(options.delegationAfterCursor))),
			);
		}
		const encoded = params.toString();
		const query = encoded ? `?${encoded}` : "";
		return this.request(`/sessions/${id}/state${query}`, {
			signal: options?.signal,
		});
	}

	async getWorkflow(id: string): Promise<WorkflowSnapshot | null> {
		return this.request(`/sessions/${id}/workflow`);
	}

	async executeWorkflowCommand(
		id: string,
		command: WorkflowCommand,
	): Promise<WorkflowMutation> {
		return this.request(`/sessions/${id}/workflow/commands`, {
			method: "POST",
			body: JSON.stringify(command),
		});
	}

	// Presence
	async getSessionPresence(id: string): Promise<SessionPresenceResponse> {
		return this.request(`/sessions/${id}/presence`);
	}

	async heartbeatPresence(
		sessionId: string,
		clientId: string,
		surface: string,
		capability: string,
		lastEventSequence?: number | null,
	): Promise<SessionPresenceResponse> {
		return this.request(`/sessions/${sessionId}/presence`, {
			method: "PUT",
			body: JSON.stringify({
				client_id: clientId,
				surface,
				capability,
				last_event_sequence: lastEventSequence ?? undefined,
			}),
		});
	}

	// Models
	async getModels(): Promise<ModelsResponse> {
		return this.request("/models");
	}

	async refreshModels(): Promise<ModelsResponse> {
		return this.request("/models/refresh", { method: "POST" });
	}

	async setCurrentModel(
		model: string | null,
		modelKey?: ModelKey | null,
	): Promise<SimpleOkResponse> {
		return this.request("/models/current", {
			method: "PUT",
			body: JSON.stringify({
				model,
				model_key: modelKey ?? undefined,
			}),
		});
	}

	// Projects
	async listProjects(): Promise<ProjectListResponse> {
		return this.request("/projects");
	}

	async createProject(input: CreateProjectRequest): Promise<ProjectDto> {
		return this.request("/projects", {
			method: "POST",
			body: JSON.stringify(input),
		});
	}

	async getProject(id: string): Promise<ProjectDto> {
		return this.request(`/projects/${encodeURIComponent(id)}`);
	}

	async updateProject(
		id: string,
		input: UpdateProjectRequest,
	): Promise<ProjectDto> {
		return this.request(`/projects/${encodeURIComponent(id)}`, {
			method: "PATCH",
			body: JSON.stringify(input),
		});
	}

	async deleteProject(id: string): Promise<void> {
		await this.request(`/projects/${encodeURIComponent(id)}`, {
			method: "DELETE",
		});
	}

	// Cross-thread FTS5 search
	async searchThreads(
		query: string,
		options?: { projectId?: string; limit?: number; signal?: AbortSignal },
	): Promise<ThreadSearchResponse> {
		const params = new URLSearchParams({ q: query });
		if (options?.projectId) params.set("project_id", options.projectId);
		if (options?.limit !== undefined) {
			params.set("limit", String(Math.max(1, Math.trunc(options.limit))));
		}
		return this.request(`/threads/search?${params}`, {
			signal: options?.signal,
		});
	}

	// Session Follow-up Queue
	async listQueuedInputs(
		sessionId: string,
		options?: { activeOnly?: boolean },
	): Promise<QueuedInputListResponse> {
		const query = options?.activeOnly ? "?active_only=true" : "";
		return this.request(
			`/sessions/${encodeURIComponent(sessionId)}/queue${query}`,
		);
	}

	async enqueueSessionInput(
		sessionId: string,
		request: EnqueueInputRequest,
	): Promise<QueuedInputDto> {
		const controlHeaders = await this.agentMutationHeaders(sessionId);
		return this.request(`/sessions/${encodeURIComponent(sessionId)}/queue`, {
			method: "POST",
			headers: controlHeaders,
			body: JSON.stringify(request),
		});
	}

	async cancelQueuedInput(sessionId: string, inputId: string): Promise<void> {
		const controlHeaders = await this.agentMutationHeaders(sessionId);
		await this.request(
			`/sessions/${encodeURIComponent(sessionId)}/queue/${encodeURIComponent(inputId)}`,
			{
				method: "DELETE",
				headers: controlHeaders,
			},
		);
	}

	// Per-thread Task Checklist
	async listThreadTasks(sessionId: string): Promise<ThreadTaskListResponse> {
		return this.request(`/sessions/${encodeURIComponent(sessionId)}/tasks`);
	}

	async createThreadTask(
		sessionId: string,
		input: CreateThreadTaskRequest,
	): Promise<ThreadTaskDto> {
		return this.request(`/sessions/${encodeURIComponent(sessionId)}/tasks`, {
			method: "POST",
			body: JSON.stringify(input),
		});
	}

	async replaceThreadTasks(
		sessionId: string,
		input: ReplaceThreadTasksRequest,
	): Promise<ThreadTaskListResponse> {
		return this.request(`/sessions/${encodeURIComponent(sessionId)}/tasks`, {
			method: "PUT",
			body: JSON.stringify(input),
		});
	}

	async updateThreadTask(
		sessionId: string,
		taskId: string,
		input: UpdateThreadTaskRequest,
	): Promise<ThreadTaskDto> {
		return this.request(
			`/sessions/${encodeURIComponent(sessionId)}/tasks/${encodeURIComponent(taskId)}`,
			{
				method: "PATCH",
				body: JSON.stringify(input),
			},
		);
	}

	async deleteThreadTask(sessionId: string, taskId: string): Promise<void> {
		await this.request(
			`/sessions/${encodeURIComponent(sessionId)}/tasks/${encodeURIComponent(taskId)}`,
			{ method: "DELETE" },
		);
	}

	// Conversation Tree & Branching
	async getSessionTree(sessionId: string): Promise<SessionTree> {
		return this.request(`/sessions/${encodeURIComponent(sessionId)}/tree`);
	}

	async switchSessionBranch(
		sessionId: string,
		request: SwitchBranchRequest,
	): Promise<BranchSwitchResult> {
		const controlHeaders = await this.agentMutationHeaders(sessionId);
		return this.request(
			`/sessions/${encodeURIComponent(sessionId)}/tree/switch`,
			{
				method: "POST",
				headers: controlHeaders,
				body: JSON.stringify(request),
			},
		);
	}

	// Durable Session Waits
	async listSessionWaits(
		sessionId: string,
		options?: { pendingOnly?: boolean },
	): Promise<SessionWaitListResponse> {
		const query = options?.pendingOnly ? "?pending_only=true" : "";
		return this.request(
			`/sessions/${encodeURIComponent(sessionId)}/waits${query}`,
		);
	}

	async createSessionWait(
		sessionId: string,
		request: CreateSessionWaitRequest,
	): Promise<SessionWait> {
		const controlHeaders = await this.agentMutationHeaders(sessionId);
		return this.request(`/sessions/${encodeURIComponent(sessionId)}/waits`, {
			method: "POST",
			headers: controlHeaders,
			body: JSON.stringify(request),
		});
	}

	async cancelSessionWait(sessionId: string, waitId: string): Promise<void> {
		const controlHeaders = await this.agentMutationHeaders(sessionId);
		await this.request(
			`/sessions/${encodeURIComponent(sessionId)}/waits/${encodeURIComponent(waitId)}`,
			{
				method: "DELETE",
				headers: controlHeaders,
			},
		);
	}

	async fireSessionWait(
		sessionId: string,
		waitId: string,
		payload?: unknown,
	): Promise<SessionWait> {
		const controlHeaders = await this.agentMutationHeaders(sessionId);
		return this.request(
			`/sessions/${encodeURIComponent(sessionId)}/waits/${encodeURIComponent(waitId)}/fire`,
			{
				method: "POST",
				headers: controlHeaders,
				body: payload === undefined ? undefined : JSON.stringify({ payload }),
			},
		);
	}

	// Git
	async getGitStatus(path?: string): Promise<GitStatusResponse> {
		const q = path ? `?path=${encodeURIComponent(path)}` : "";
		return this.request(`/git/status${q}`);
	}

	async getGitChanges(
		path?: string,
		scope: GitDiffScope = "working_tree",
	): Promise<GitChangesResponse> {
		const params = new URLSearchParams();
		if (path) params.set("path", path);
		if (scope) params.set("scope", scope);
		const q = params.toString();
		return this.request(`/git/changes${q ? `?${q}` : ""}`);
	}

	async getGitFileDiff(
		file: string,
		path?: string,
		scope: GitDiffScope = "working_tree",
	): Promise<GitFileDiffResponse> {
		const params = new URLSearchParams({ file });
		if (path) params.set("path", path);
		if (scope) params.set("scope", scope);
		return this.request(`/git/diff?${params}`);
	}

	async getGitBranches(path?: string): Promise<GitBranchesResponse> {
		const q = path ? `?path=${encodeURIComponent(path)}` : "";
		return this.request(`/git/branches${q}`);
	}

	async getGitWorktrees(path?: string): Promise<GitWorktreesResponse> {
		const q = path ? `?path=${encodeURIComponent(path)}` : "";
		return this.request(`/git/worktrees${q}`);
	}

	async checkoutGitBranch(
		branch: string,
		path?: string,
		create?: boolean,
		startPoint?: string,
	): Promise<GitStatusResponse> {
		return this.request("/git/checkout", {
			method: "POST",
			body: JSON.stringify({
				branch,
				path: path ?? undefined,
				create: create ?? undefined,
				start_point: startPoint ?? undefined,
			}),
		});
	}

	async initGitRepo(
		path?: string,
		defaultBranch = "main",
		seedGitignore = true,
	): Promise<GitInitResponse> {
		return this.request("/git/init", {
			method: "POST",
			body: JSON.stringify({
				path: path ?? undefined,
				default_branch: defaultBranch,
				seed_gitignore: seedGitignore,
			}),
		});
	}

	async fetchGitRepo(path?: string): Promise<GitFetchResponse> {
		return this.request("/git/fetch", {
			method: "POST",
			body: JSON.stringify({ path: path ?? undefined }),
		});
	}

	async draftGitShipMessage(
		path?: string,
		model?: string,
	): Promise<GitShipMessageResponse> {
		return this.request("/git/ship/message", {
			method: "POST",
			body: JSON.stringify({
				path: path ?? undefined,
				model: model ?? undefined,
			}),
		});
	}

	async shipGitChanges(req: GitShipRequest): Promise<GitShipResponse> {
		return this.request("/git/ship", {
			method: "POST",
			body: JSON.stringify(req),
		});
	}

	async createGitWorktree(
		name: string,
		path?: string,
		baseRef?: string,
	): Promise<GitCreateWorktreeResponse> {
		return this.request("/git/worktrees", {
			method: "POST",
			body: JSON.stringify({
				name,
				path: path ?? undefined,
				base_ref: baseRef ?? undefined,
			}),
		});
	}

	async removeGitWorktree(
		worktreePath: string,
		path?: string,
		deleteBranch = true,
		force = false,
	): Promise<GitRemoveWorktreeResponse> {
		return this.request("/git/worktrees", {
			method: "DELETE",
			body: JSON.stringify({
				worktree_path: worktreePath,
				path: path ?? undefined,
				delete_branch: deleteBranch,
				force,
			}),
		});
	}

	// Credentials
	async getCredentials(): Promise<ProviderStatus[]> {
		return this.request("/credentials");
	}

	async setCredential(
		providerId: string,
		apiKey: string,
		baseUrl?: string,
		contextWindow?: number | null,
	): Promise<ProviderStatus> {
		const body: {
			api_key: string;
			base_url?: string;
			context_window?: number | null;
		} = { api_key: apiKey };
		if (baseUrl !== undefined && baseUrl.trim().length > 0) {
			body.base_url = baseUrl.trim();
		}
		if (contextWindow !== undefined) {
			body.context_window = contextWindow;
		}
		return this.request(`/credentials/${providerId}`, {
			method: "POST",
			body: JSON.stringify(body),
		});
	}

	async deleteCredential(providerId: string): Promise<void> {
		await this.request(`/credentials/${providerId}`, { method: "DELETE" });
	}

	async startOAuth(provider: string): Promise<OAuthStartResponse> {
		return this.request("/auth/oauth/start", {
			method: "POST",
			body: JSON.stringify({ provider }),
		});
	}

	async getOAuthStatus(provider: string): Promise<OAuthStatusResponse> {
		return this.request(`/auth/oauth/status/${provider}`);
	}

	async exchangeOAuthCode(
		provider: string,
		code: string,
	): Promise<OAuthExchangeResponse> {
		return this.request("/auth/oauth/exchange", {
			method: "POST",
			body: JSON.stringify({ provider, code }),
		});
	}

	async revokeOAuth(provider: string): Promise<OAuthStatusResponse> {
		return this.request(`/auth/oauth/revoke/${provider}`, { method: "DELETE" });
	}

	// Files
	async getFileTree(
		root?: string,
		depth = 3,
	): Promise<{ root: string; entries: TreeEntry[] }> {
		const params = new URLSearchParams();
		if (root) params.set("root", root);
		params.set("depth", String(depth));
		return this.request(`/files/tree?${params}`);
	}

	async getFile(
		path: string,
	): Promise<{ path: string; content: string; size: number }> {
		return this.request(`/files?path=${encodeURIComponent(path)}`);
	}

	getFilePreviewUrl(path: string): string {
		return `${this.baseUrl}/api/files/preview?path=${encodeURIComponent(path)}`;
	}

	getFilePreviewSource(path: string): {
		uri: string;
		headers?: Record<string, string>;
	} {
		const uri = this.getFilePreviewUrl(path);
		if (!this.token) {
			return { uri };
		}
		return {
			uri,
			headers: {
				Authorization: `Bearer ${this.token}`,
			},
		};
	}

	async createFilePreviewGrant(
		path: string,
		rootDir?: string | null,
	): Promise<{
		token: string;
		url: string;
		downloadUrl: string;
		allowedUrlPrefix: string;
		contentType: string;
		fileName: string;
		size: number;
	}> {
		const resp = await this.request<{
			token: string;
			url: string;
			download_url: string;
			content_type: string;
			file_name: string;
			size: number;
		}>("/files/preview-grant", {
			method: "POST",
			body: JSON.stringify({
				path,
				...(rootDir ? { root_dir: rootDir } : {}),
			}),
		});
		const base = this.baseUrl.replace(/\/+$/, "");
		const toAbsolute = (relOrAbs: string) =>
			/^https?:\/\//i.test(relOrAbs)
				? relOrAbs
				: `${base}${relOrAbs.startsWith("/") ? "" : "/"}${relOrAbs}`;
		return {
			token: resp.token,
			url: toAbsolute(resp.url),
			downloadUrl: toAbsolute(resp.download_url),
			allowedUrlPrefix: `${base}/api/files/view/${encodeURIComponent(resp.token)}/`,
			contentType: resp.content_type,
			fileName: resp.file_name,
			size: resp.size,
		};
	}

	async listPairedDevices(signal?: AbortSignal): Promise<PairingOverview> {
		return this.request("/device-pairing", { signal });
	}

	async createPairingInvitation(
		origin: string,
		signal?: AbortSignal,
	): Promise<PairingInvitation> {
		return this.request("/device-pairing/invitations", {
			method: "POST",
			body: JSON.stringify({ origin }),
			signal,
		});
	}

	async approvePairing(id: string): Promise<PairedDevice> {
		return this.request(
			`/device-pairing/invitations/${encodeURIComponent(id)}/approve`,
			{ method: "POST" },
		);
	}

	async cancelPairing(id: string): Promise<{ ok: boolean }> {
		return this.request(
			`/device-pairing/invitations/${encodeURIComponent(id)}`,
			{ method: "DELETE" },
		);
	}

	async revokePairedDevice(id: string): Promise<{ ok: boolean }> {
		return this.request(`/device-pairing/devices/${encodeURIComponent(id)}`, {
			method: "DELETE",
		});
	}

	// Server
	async getServerAccess(signal?: AbortSignal): Promise<ServerAccessResponse> {
		return this.request("/server/access", { signal });
	}

	// Preview / Ports
	async listBrowserSessions(): Promise<BrowserSessionListResponse> {
		return this.request("/browser");
	}

	async createBrowserSession(
		request: CreateBrowserSessionRequest,
	): Promise<BrowserSession> {
		return this.request("/browser", {
			method: "POST",
			body: JSON.stringify(request),
		});
	}

	async getBrowserSession(id: string): Promise<BrowserSession> {
		return this.request(`/browser/${encodeURIComponent(id)}`);
	}

	async stopBrowserSession(
		id: string,
		lease: BrowserControlLease,
	): Promise<BrowserSession> {
		const leaseToken = this.browserLeaseToken(id, lease);
		return this.request(`/browser/${encodeURIComponent(id)}/stop`, {
			method: "POST",
			body: JSON.stringify({ lease_token: leaseToken }),
		});
	}

	async takeBrowserControl(
		id: string,
		clientId: string,
	): Promise<TakeBrowserControlResponse> {
		const normalizedClientId = clientId.trim();
		if (!normalizedClientId) {
			throw new Error("Browser controller client id cannot be empty");
		}
		return this.request(`/browser/${encodeURIComponent(id)}/control`, {
			method: "POST",
			body: JSON.stringify({ client_id: normalizedClientId }),
		});
	}

	async heartbeatBrowserSession(
		id: string,
		capability: "viewer" | "controller" = "viewer",
		clientId?: string,
		lease?: BrowserControlLease,
	): Promise<BrowserSession> {
		const leaseToken = capability === "controller"
			? this.browserLeaseToken(id, lease)
			: undefined;
		if (capability === "viewer" && lease) {
			throw new Error("Browser observers must not carry a control lease");
		}
		return this.request(`/browser/${encodeURIComponent(id)}/heartbeat`, {
			method: "POST",
			body: JSON.stringify({
				capability,
				client_id: clientId,
				lease_token: leaseToken,
			}),
		});
	}

	async runBrowserActions(
		id: string,
		lease: BrowserControlLease,
		actions: BrowserAction[],
	): Promise<BrowserActionResponse> {
		const leaseToken = this.browserLeaseToken(id, lease);
		return this.request(`/browser/${encodeURIComponent(id)}/actions`, {
			method: "POST",
			body: JSON.stringify({ lease_token: leaseToken, actions }),
		});
	}

	/**
	 * Build the browser frame WebSocket URL. The configured account bearer is
	 * deliberately never copied into this URL; HTTP authentication remains an
	 * Authorization header and the only query secret is the resource-scoped
	 * Browser control lease required by the server stream contract.
	 */
	browserStreamUrl(
		streamPath: string,
		capability: "viewer" | "controller",
		clientId: string,
		lease?: BrowserControlLease,
	): string {
		const match = streamPath.match(/^\/api\/browser\/([^/?#]+)\/stream$/);
		if (!match) throw new Error("Invalid Mitsuro Browser stream path");
		const normalizedClientId = clientId.trim();
		if (!normalizedClientId) throw new Error("Browser client id cannot be empty");
		const resourceId = decodeURIComponent(match[1] as string);
		const leaseToken = capability === "controller"
			? this.browserLeaseToken(resourceId, lease)
			: undefined;
		if (capability === "viewer" && lease) {
			throw new Error("Browser observers must not carry a control lease");
		}

		const base = new URL(this.baseUrl);
		if (base.protocol !== "http:" && base.protocol !== "https:") {
			throw new Error("Unsupported Mitsuro Browser server URL scheme");
		}
		const url = new URL(streamPath, `${base.origin}/`);
		url.protocol = base.protocol === "https:" ? "wss:" : "ws:";
		url.searchParams.set("capability", capability);
		url.searchParams.set("client_id", normalizedClientId);
		if (leaseToken) url.searchParams.set("lease_token", leaseToken);
		return url.toString();
	}

	private browserLeaseToken(
		resourceId: string,
		lease?: BrowserControlLease,
	): string {
		if (!lease || lease.resource_id !== resourceId || !lease.lease_token.trim()) {
			throw new Error("Browser control lease is required for mutations");
		}
		return lease.lease_token.trim();
	}

	async runBrowserAgent(
		id: string,
		request: BrowserAgentRequest,
	): Promise<BrowserAgentResponse> {
		return this.request(`/browser/${encodeURIComponent(id)}/agent`, {
			method: "POST",
			body: JSON.stringify(request),
		});
	}

	async getPorts(): Promise<PortListResponse> {
		return this.request("/ports");
	}

	async getPreviewSettings(): Promise<PreviewSettings> {
		return this.request("/settings/preview");
	}

	async updatePreviewSettings(
		patch: PreviewSettingsPatch,
	): Promise<PreviewSettings> {
		return this.request("/settings/preview", {
			method: "PATCH",
			body: JSON.stringify(patch),
		});
	}

	async addPinnedPort(port: number): Promise<PreviewSettings> {
		return this.request("/settings/preview/pins", {
			method: "POST",
			body: JSON.stringify({ port }),
		});
	}

	async removePinnedPort(port: number): Promise<PreviewSettings> {
		return this.request(`/settings/preview/pins/${port}`, { method: "DELETE" });
	}

	async addHiddenPort(port: number): Promise<PreviewSettings> {
		return this.request("/settings/preview/hidden", {
			method: "POST",
			body: JSON.stringify({ port }),
		});
	}

	async removeHiddenPort(port: number): Promise<PreviewSettings> {
		return this.request(`/settings/preview/hidden/${port}`, {
			method: "DELETE",
		});
	}

	// MCP
	async getMcpServers(): Promise<McpServerResponse[]> {
		return this.request("/mcp");
	}

	async reloadMcpConfig(): Promise<McpServerResponse[]> {
		return this.request("/mcp/reload", { method: "POST" });
	}

	async connectMcpServer(name: string): Promise<McpServerResponse> {
		return this.request(`/mcp/${encodeURIComponent(name)}/connect`, {
			method: "POST",
		});
	}

	async disconnectMcpServer(name: string): Promise<McpServerResponse> {
		return this.request(`/mcp/${encodeURIComponent(name)}/disconnect`, {
			method: "POST",
		});
	}

	async getMcpServerTools(name: string): Promise<McpToolResponse[]> {
		return this.request(`/mcp/${encodeURIComponent(name)}/tools`);
	}

	// Skills
	async getSkills(scope: "all" | "global" = "all"): Promise<SkillInfo[]> {
		const query = scope === "global" ? "?scope=global" : "";
		return this.request(`/skills${query}`);
	}

	async updateSkillPolicy(
		name: string,
		update: { enabled?: boolean; permission?: SkillInfo["permission"] },
	): Promise<SkillInfo> {
		return this.request(`/skills/${encodeURIComponent(name)}/policy`, {
			method: "POST",
			body: JSON.stringify(update),
		});
	}

	// Tools
	async steerSession(
		request: SteerRequest,
		options?: { idempotencyKey?: string },
	): Promise<SteerResponse> {
		const controlHeaders = await this.agentMutationHeaders(request.session_id);
		return this.request("/chat/steer", {
			method: "POST",
			headers: {
				...controlHeaders,
				...(options?.idempotencyKey
					? { "Idempotency-Key": options.idempotencyKey }
					: {}),
			},
			body: JSON.stringify(request),
		});
	}

	async submitToolApproval(
		sessionId: string,
		toolCallId: string,
		approved: boolean,
		idempotencyKey?: string,
	): Promise<{ status: string }> {
		const controlHeaders = await this.agentMutationHeaders(sessionId);
		return this.request("/chat/tool-approval", {
			method: "POST",
			headers: {
				...controlHeaders,
				...(idempotencyKey ? { "Idempotency-Key": idempotencyKey } : {}),
			},
			body: JSON.stringify({
				session_id: sessionId,
				tool_call_id: toolCallId,
				approved,
			}),
		});
	}

	async cancelSession(sessionId: string): Promise<SimpleOkResponse> {
		const controlHeaders = await this.agentMutationHeaders(sessionId);
		return this.request(`/sessions/${encodeURIComponent(sessionId)}/cancel`, {
			method: "POST",
			headers: controlHeaders,
		});
	}

	async submitToolResult(
		sessionId: string,
		toolCallId: string,
		result: string,
		fastMode = false,
		permissionMode?: ToolResultRequest["permission_mode"],
	): Promise<void> {
		const controlHeaders = await this.agentMutationHeaders(sessionId);
		await this.request("/chat/tool-result", {
			method: "POST",
			headers: controlHeaders,
			body: JSON.stringify({
				session_id: sessionId,
				tool_call_id: toolCallId,
				result,
				fast_mode: fastMode,
				permission_mode: permissionMode,
			}),
		});
	}

	// Presence (aliases for backward compat)
	async heartbeatSessionPresence(
		sessionId: string,
		data: {
			client_id: string;
			surface: string;
			capability: string;
			last_event_sequence?: number | null;
		},
	): Promise<SessionPresenceResponse> {
		return this.heartbeatPresence(
			sessionId,
			data.client_id,
			data.surface,
			data.capability,
			data.last_event_sequence,
		);
	}

	async removeSessionPresence(
		sessionId: string,
		clientId: string,
	): Promise<SessionPresenceResponse> {
		return this.request(`/sessions/${sessionId}/presence/${clientId}`, {
			method: "DELETE",
		});
	}

	// Pinch
	async pinchSession(
		sessionId: string,
		preservationHints?: string,
		direction?: string,
	): Promise<{
		session: SessionResponse;
		summary: string;
		key_decisions: string[];
		pending_tasks: string[];
		estimated_tokens_before?: number;
		estimated_tokens_after?: number;
		replaced_messages?: number;
		checkpoint_id?: string;
		compaction_count?: number;
	}> {
		return this.request(`/sessions/${sessionId}/pinch`, {
			method: "POST",
			body: JSON.stringify({
				preservation_hints: preservationHints,
				direction,
			}),
		});
	}

	// Directories
	async getDirectories(): Promise<string[]> {
		return this.request("/sessions/directories");
	}

	async browseDirectories(path?: string): Promise<{
		current: string;
		parent: string | null;
		directories: Array<{ name: string; path: string }>;
	}> {
		const q = path ? `?path=${encodeURIComponent(path)}` : "";
		return this.request(`/files/browse${q}`);
	}

	// Reports
	async getReports(options?: {
		projectDir?: string;
		query?: string;
	}): Promise<{ reports: ReportSummary[] }> {
		const params: string[] = [];
		if (options?.projectDir) {
			params.push(`project_dir=${encodeURIComponent(options.projectDir)}`);
		}
		if (options?.query) {
			params.push(`query=${encodeURIComponent(options.query)}`);
		}
		const q = params.length > 0 ? `?${params.join("&")}` : "";
		return this.request(`/reports${q}`);
	}

	async getReport(id: string): Promise<Report> {
		return this.request(`/reports/${id}`);
	}

	async promoteReportToMemory(
		id: string,
		options?: { memoryType?: MemoryType },
	): Promise<PromoteReportToMemoryResponse> {
		return this.request(`/reports/${id}/promote`, {
			method: "POST",
			body: JSON.stringify({
				memory_type: options?.memoryType ?? undefined,
			}),
		});
	}

	async getMemories(
		projectDir?: string,
		memoryType?: MemoryType,
		options?: { includeContent?: boolean },
	): Promise<{ memories: AgentMemory[] }> {
		const params: string[] = [];
		if (projectDir) {
			params.push(`project_dir=${encodeURIComponent(projectDir)}`);
		}
		if (memoryType) {
			params.push(`memory_type=${encodeURIComponent(memoryType)}`);
		}
		if (options?.includeContent) {
			params.push("include_content=true");
		}
		const q = params.join("&");
		return this.request(`/memories${q ? `?${q}` : ""}`);
	}

	async getMemorySnapshot(
		projectDir?: string,
	): Promise<MemorySnapshotResponse> {
		const q = projectDir
			? `?project_dir=${encodeURIComponent(projectDir)}`
			: "";
		return this.request(`/memories/snapshot${q}`);
	}

	// ============================================================================
	// Schedules
	// ============================================================================

	async listSchedules(limit?: number): Promise<ScheduleListResponse> {
		const q = limit !== undefined ? `?limit=${limit}` : "";
		return this.request(`/schedules${q}`);
	}

	async createSchedule(input: CreateScheduleInput): Promise<Schedule> {
		return this.request("/schedules", {
			method: "POST",
			body: JSON.stringify(input),
		});
	}

	async getSchedule(id: string): Promise<Schedule> {
		return this.request(`/schedules/${encodeURIComponent(id)}`);
	}

	async updateSchedule(id: string, input: UpdateScheduleInput): Promise<Schedule> {
		return this.request(`/schedules/${encodeURIComponent(id)}`, {
			method: "PATCH",
			body: JSON.stringify(input),
		});
	}

	async pauseSchedule(id: string): Promise<Schedule> {
		return this.request(`/schedules/${encodeURIComponent(id)}/pause`, {
			method: "POST",
		});
	}

	async resumeSchedule(id: string): Promise<Schedule> {
		return this.request(`/schedules/${encodeURIComponent(id)}/resume`, {
			method: "POST",
		});
	}

	async runScheduleNow(id: string): Promise<RunScheduleResponse> {
		return this.request(`/schedules/${encodeURIComponent(id)}/run`, {
			method: "POST",
		});
	}

	async deleteSchedule(id: string): Promise<void> {
		await this.request(`/schedules/${encodeURIComponent(id)}`, {
			method: "DELETE",
		});
	}

	// ============================================================================
	// Streaming
	// ============================================================================

	async streamChat(
		request: ChatRequest,
		callbacks: StreamCallbacks,
		signal?: AbortSignal,
		options?: { idempotencyKey?: string },
	): Promise<void> {
		const controlHeaders =
			request.session_id &&
			(request.session_type === undefined || request.session_type === "code")
				? await this.agentMutationHeaders(request.session_id)
				: {};
		return this.streamSSERequest(
			"/chat",
			"POST",
			request,
			callbacks,
			signal,
			{ ...options, headers: controlHeaders },
		);
	}

	async streamToolResult(
		request: ToolResultRequest,
		callbacks: StreamCallbacks,
		signal?: AbortSignal,
	): Promise<void> {
		const controlHeaders = await this.agentMutationHeaders(request.session_id);
		return this.streamSSERequest(
			"/chat/tool-result",
			"POST",
			request,
			callbacks,
			signal,
			{ headers: controlHeaders },
		);
	}

	async observeSessionStream(
		sessionId: string,
		callbacks: StreamCallbacks,
		options?: {
			afterGeneration?: number;
			afterSequence?: number;
			onCursor?: (cursor: AgentStreamCursor) => void;
			signal?: AbortSignal;
		},
	): Promise<void> {
		const params = new URLSearchParams();
		if (options?.afterGeneration !== undefined) {
			params.set(
				"after_generation",
				String(Math.max(0, Math.trunc(options.afterGeneration))),
			);
		}
		if (options?.afterSequence !== undefined) {
			params.set(
				"after_sequence",
				String(Math.max(0, Math.trunc(options.afterSequence))),
			);
		}
		const encoded = params.toString();
		const path = `/sessions/${encodeURIComponent(sessionId)}/stream${encoded ? `?${encoded}` : ""}`;
		return this.streamSSERequest(
			path,
			"GET",
			undefined,
			callbacks,
			options?.signal,
			{
				envelopeMode: { onCursor: options?.onCursor },
				allowCleanEndWithoutTerminal: true,
			},
		);
	}

	private async streamSSERequest(
		path: string,
		method: "GET" | "POST",
		body: object | undefined,
		callbacks: StreamCallbacks,
		signal?: AbortSignal,
		options?: {
			idempotencyKey?: string;
			headers?: Record<string, string>;
			envelopeMode?: { onCursor?: (cursor: AgentStreamCursor) => void };
			allowCleanEndWithoutTerminal?: boolean;
		},
	): Promise<void> {
		const diagnosticName = "api.stream";
		const startedAt = monotonicNow();
		this.observeRequest(diagnosticName, "start");
		let response: Response;
		try {
			const requestOptions: RequestInit = {
				method,
				headers: {
					...this.headers(),
					Accept: "text/event-stream",
					...(options?.idempotencyKey
						? { "Idempotency-Key": options.idempotencyKey }
						: {}),
					...options?.headers,
				},
				body: body ? JSON.stringify(body) : undefined,
				signal,
			};
			response = await this.apiFetch(path, requestOptions);
		} catch (error) {
			this.observeRequest(
				diagnosticName,
				signal?.aborted ? "cancel" : "error",
				startedAt,
				signal?.aborted ? "request.abort" : "network.error",
			);
			if (signal?.aborted) return;
			callbacks.onError(
				error instanceof Error ? error.message : "Stream error",
			);
			return;
		}

		if (!response.ok) {
			this.observeRequest(
				diagnosticName,
				"error",
				startedAt,
				httpStatusClass(response.status),
			);
			const text = await response.text().catch(() => "Stream failed");
			callbacks.onError(
				`API ${response.status}: ${apiErrorMessage(text, "Stream failed")}`,
			);
			return;
		}
		this.observeRequest(
			diagnosticName,
			"complete",
			startedAt,
			httpStatusClass(response.status),
		);

		const headerSessionId = response.headers?.get?.("x-session-id")?.trim();
		if (headerSessionId) {
			callbacks.onSessionId?.(headerSessionId);
		}

		let terminalEventSeen = false;
		let errorReported = false;
		const trackedCallbacks: StreamCallbacks = {
			...callbacks,
			onFinish: (sessionId, stopReason) => {
				terminalEventSeen = true;
				callbacks.onFinish(sessionId, stopReason);
			},
			onError: (error) => {
				terminalEventSeen = true;
				if (errorReported) return;
				errorReported = true;
				callbacks.onError(error);
			},
		};
		const reportPrematureEnd = () => {
			if (
				!signal?.aborted &&
				!terminalEventSeen &&
				!options?.allowCleanEndWithoutTerminal
			) {
				trackedCallbacks.onError(
					"Stream ended before the server reported completion. Recovering the session state.",
				);
			}
		};

		const reader = response.body?.getReader?.();
		if (!reader) {
			const fallbackText = await response.text().catch(() => "");
			if (!fallbackText) {
				if (!options?.allowCleanEndWithoutTerminal) {
					trackedCallbacks.onError("No response body");
				}
				return;
			}
			this.processSSEChunk(
				fallbackText,
				trackedCallbacks,
				true,
				options?.envelopeMode,
			);
			reportPrematureEnd();
			return;
		}

		const decoder = new TextDecoder();
		let buffer = "";
		let lastActivity = Date.now();

		const activityCheck = setInterval(() => {
			if (Date.now() - lastActivity > STREAM_ACTIVITY_TIMEOUT) {
				trackedCallbacks.onError(
					`Stream timeout — no activity for ${Math.round(
						STREAM_ACTIVITY_TIMEOUT / 1000,
					)}s`,
				);
				reader.cancel();
				clearInterval(activityCheck);
			}
		}, 5000);

		try {
			while (true) {
				const { done, value } = await reader.read();
				if (done) break;

				lastActivity = Date.now();
				buffer = this.processSSEChunk(
					buffer + decoder.decode(value, { stream: true }),
					trackedCallbacks,
					false,
					options?.envelopeMode,
				);
			}

			buffer += decoder.decode();
			this.processSSEChunk(
				buffer,
				trackedCallbacks,
				true,
				options?.envelopeMode,
			);
			reportPrematureEnd();
		} catch (err) {
			if (signal?.aborted) return;
			if (!terminalEventSeen) {
				trackedCallbacks.onError(
					err instanceof Error ? err.message : "Stream error",
				);
			}
		} finally {
			clearInterval(activityCheck);
		}
	}

	private processSSEChunk(
		chunk: string,
		callbacks: StreamCallbacks,
		flush = false,
		envelopeMode?: { onCursor?: (cursor: AgentStreamCursor) => void },
	): string {
		let remainder = chunk;
		const eventBoundary = /\r?\n\r?\n/;

		while (true) {
			const match = eventBoundary.exec(remainder);
			if (!match) break;
			this.processSSEEvent(
				remainder.slice(0, match.index),
				callbacks,
				envelopeMode,
			);
			remainder = remainder.slice(match.index + match[0].length);
		}

		if (flush && remainder) {
			this.processSSEEvent(remainder, callbacks, envelopeMode);
			return "";
		}

		return remainder;
	}

	private processSSEEvent(
		block: string,
		callbacks: StreamCallbacks,
		envelopeMode?: { onCursor?: (cursor: AgentStreamCursor) => void },
	): void {
		const data: string[] = [];
		for (const rawLine of block.split(/\r?\n/)) {
			if (!rawLine || rawLine.startsWith(":")) continue;
			const colon = rawLine.indexOf(":");
			const field = colon === -1 ? rawLine : rawLine.slice(0, colon);
			if (field !== "data") continue;
			let value = colon === -1 ? "" : rawLine.slice(colon + 1);
			if (value.startsWith(" ")) value = value.slice(1);
			data.push(value);
		}

		if (data.length === 0) return;
		const payload = data.join("\n");
		if (!payload) return;

		try {
			const parsed = JSON.parse(payload) as StreamEvent | AgentStreamEnvelope;
			if (
				envelopeMode &&
				parsed &&
				typeof parsed === "object" &&
				"generation" in parsed &&
				"sequence" in parsed &&
				"event" in parsed &&
				typeof parsed.generation === "number" &&
				typeof parsed.sequence === "number"
			) {
				envelopeMode.onCursor?.({
					generation: parsed.generation,
					sequence: parsed.sequence,
				});
				this.handleEvent(parsed.event, callbacks);
				return;
			}
			this.handleEvent(parsed as StreamEvent, callbacks);
		} catch {
			// A malformed event is isolated to its own SSE record. The next
			// record remains parseable and can still complete the stream.
		}
	}

	private handleEvent(event: StreamEvent, callbacks: StreamCallbacks): void {
		switch (event.type) {
			case "text_delta":
				callbacks.onTextDelta(event.delta);
				break;
			case "text_delta_with_citations":
				callbacks.onTextDelta(event.delta, normalizeCitations(event.citations));
				break;
			case "thinking_delta": {
				const chunk = event.thinking ?? event.delta ?? "";
				if (chunk.length > 0) {
					callbacks.onThinkingDelta(chunk);
				}
				break;
			}
			case "thinking_complete":
				callbacks.onThinkingComplete?.(event.thinking, event.signature);
				break;
			case "tool_call_start":
				callbacks.onToolCallStart(event.id, event.name);
				break;
			case "tool_call_preparing":
				callbacks.onToolCallPreparing?.(
					event.id,
					event.name,
					event.received_bytes,
				);
				break;
			case "tool_call_complete":
				callbacks.onToolCallComplete(event.id, event.name, event.arguments);
				break;
			case "tool_executing":
				callbacks.onToolExecuting?.(event.id, event.name);
				break;
			case "tool_result":
				callbacks.onToolResult(event.id, event.output, event.is_error);
				break;
			case "tool_output_delta":
				callbacks.onToolOutputDelta(event.id, event.delta);
				break;
			case "server_tool_start":
				callbacks.onServerToolStart?.(event.id, event.name);
				break;
			case "server_tool_complete":
				callbacks.onServerToolComplete?.(event.id, event.name);
				break;
			case "web_search_results":
				callbacks.onWebSearchResults?.(event.tool_use_id, event.results);
				break;
			case "web_fetch_result":
				callbacks.onWebFetchResult?.(event.tool_use_id, event.content);
				break;
			case "server_tool_error":
				callbacks.onServerToolError?.(event.tool_use_id, event.error_code);
				break;
			case "awaiting_input":
				callbacks.onAwaitingInput?.(event.tool_call_id, event.tool_name);
				break;
			case "delegated_progress":
				callbacks.onDelegatedProgress?.(event as DelegatedProgressEvent);
				break;
			case "delegation_event":
				for (const listener of this.delegationEventListeners) {
					try {
						listener(event.event);
					} catch {
						// A presentation subscriber must never interrupt the chat stream.
					}
				}
				callbacks.onDelegationEvent?.(event.event);
				break;
			case "agent_background_started":
				callbacks.onAgentBackgroundStarted?.(
					event.delegated_run_id,
					event.agent_type,
					event.description,
				);
				break;
			case "agent_background_completed":
				callbacks.onAgentBackgroundCompleted?.(
					event.delegated_run_id,
					event.agent_type,
					event.success,
					event.summary,
				);
				break;
			case "tool_approval_required":
				callbacks.onToolApprovalRequired?.(
					event.id,
					event.name,
					event.arguments,
				);
				break;
			case "tool_approved":
				callbacks.onToolApproved?.(event.id);
				break;
			case "tool_denied":
				callbacks.onToolDenied?.(event.id);
				break;
			case "steering_injected":
				callbacks.onSteeringInjected?.(event.pending_id, event.message);
				break;
			case "worker_input_staged":
				callbacks.onWorkerInputStaged?.(event);
				break;
			case "worker_response_pending":
				callbacks.onWorkerResponsePending?.(event);
				break;
			case "worker_response_committed":
				callbacks.onWorkerResponseCommitted?.(event);
				break;
			case "turn_complete":
				callbacks.onTurnComplete?.(event.turn, event.has_more);
				break;
			case "plan_update":
				callbacks.onPlanUpdate(event.items);
				break;
			case "workflow_updated":
				callbacks.onWorkflowUpdated?.(
					event.goal_id,
					event.aggregate_revision,
					event.operation_id,
				);
				break;
			case "mode_change":
				callbacks.onModeChange(event.mode, event.reason);
				break;
			case "plan_complete":
				callbacks.onPlanComplete(
					event.tool_call_id,
					event.title,
					event.task_count,
				);
				break;
			case "usage":
				callbacks.onUsage(
					event.prompt_tokens,
					event.completion_tokens,
					normalizeUsageMetrics(event),
				);
				break;
			case "lagged":
				callbacks.onLagged?.(event.skipped);
				break;
			case "context_compaction_started":
				callbacks.onContextCompactionStarted?.(event);
				break;
			case "session_pinched":
			case "context_compacted":
				callbacks.onSessionPinched?.(event);
				break;
			case "title_update":
				callbacks.onTitleUpdate(event.title);
				break;
			case "finish":
				callbacks.onFinish(event.session_id, event.stop_reason);
				break;
			case "error":
				callbacks.onError(event.error);
				break;
			// Hive autonomous agent events
			case "user_message":
				callbacks.onUserMessage?.(event.title, event.message, event.level);
				break;
			case "agent_sleeping":
				callbacks.onAgentSleeping?.(event.duration_secs, event.reason);
				break;
			case "tick_injected":
				callbacks.onTickInjected?.(event.tick_number);
				break;
			case "classifier_decision":
				callbacks.onClassifierDecision?.(
					event.tool_name,
					event.decision,
					event.reason,
					event.stage,
				);
				break;
			case "teammate_spawned":
				callbacks.onTeammateSpawned?.(event.name, event.role);
				break;
			case "teammate_task_completed":
				callbacks.onTeammateTaskCompleted?.(
					event.name,
					event.task_id,
					event.result,
				);
				break;
			case "teammate_task_failed":
				callbacks.onTeammateTaskFailed?.(
					event.name,
					event.task_id,
					event.error,
				);
				break;
			case "teammate_cancelled":
				callbacks.onTeammateCancelled?.(event.name);
				break;
		}
	}
}
