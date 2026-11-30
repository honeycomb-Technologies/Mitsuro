import type {
	Citation,
	PlanItem,
	SessionContinuationEvent,
	StreamCallbacks,
} from "@mitsuro/api";
import { mergeCitations } from "@mitsuro/api";
import {
	MAX_LIVE_MESSAGE_CONTENT_LENGTH,
	MAX_LIVE_THINKING_CONTENT_LENGTH,
	MAX_LIVE_TOOL_OUTPUT_LENGTH,
} from "./constants";
import type { createPlanStore } from "../plan";
import type { createSessionsStore } from "../sessions";
import { beginMitsuroPerformanceSpan } from "../performance";
import {
	applyDelegatedProgress,
	createDelegatedArtifactState,
	formatToolOutputForDisplay,
	mergeDelegatedArtifactState,
	parseBackgroundProcessCompletionText,
	parseChildCompletionText,
	parseDelegatedArtifactState,
	resolveDelegatedKind,
	settleBackgroundAgentInMessages,
	settleBackgroundProcessInMessages,
} from "./delegated";
import {
	createChatMessageId,
	createStreamingAssistantMessage,
	discardTransientAssistantMessages,
	finalizeTransientAssistantMessages,
	pruneEmptyAssistantMessages,
	upsertTransientAssistantMessage,
} from "./transient";
import type {
	AssistantMessageRef,
	ChatRenderPart,
	SessionMode,
	SessionStoreState,
	ToolCall,
} from "./types";

type SessionStateSetter = (
	partial:
		| Partial<SessionStoreState>
		| ((state: SessionStoreState) => Partial<SessionStoreState>),
) => void;

interface StreamCallbackDependencies {
	planStore: ReturnType<typeof createPlanStore>;
	sessionsStore: ReturnType<typeof createSessionsStore>;
	persistSessionMode: (
		getState: () => SessionStoreState,
		mode: SessionMode,
	) => Promise<void>;
	isActive?: () => boolean;
	/** Worker prose is provisional until its exact response boundary commits. */
	isWorkerResponseExpected?: () => boolean;
	/** Terminal-independent exact-session ownership for queued successors. */
	isSessionCurrent?: (sessionId: string) => boolean;
	expectedSessionId?: string | null;
	onSessionOwnershipChange?: (sessionId: string) => void;
	onFirstEvent?: () => void;
	onDelegationEvent?: () => void;
	onChildAgentsChanged?: () => void;
	onWorkerResponseBoundaryChange?: (
		boundary:
			| { sessionId: string; runId: string }
			| null,
	) => void;
	deferCanonicalReload?: (sessionId: string) => void;
	consumeCanonicalReload?: (sessionId: string) => boolean;
}

function appendBounded(existing: string, delta: string, max: number): string {
	const next = existing + delta;
	if (next.length <= max) return next;
	// Keep the start of the stream. Tail-slicing deleted early prose mid-turn and
	// made long assistant replies look like earlier text was erased while tools ran.
	return next.slice(0, max);
}

function appendRenderPart(ref: AssistantMessageRef, part: ChatRenderPart) {
	ref.current.renderParts = [...(ref.current.renderParts || []), part];
}

function appendTextRenderPart(ref: AssistantMessageRef, content: string, citations?: Citation[]) {
	if (!content && !citations?.length) return;

	const parts = [...(ref.current.renderParts || [])];
	const lastPart = parts[parts.length - 1];
	if (lastPart?.type === "text") {
		parts[parts.length - 1] = {
			...lastPart,
			content: lastPart.content + content,
			...(citations?.length ? { citations: mergeCitations(lastPart.citations, citations) } : {}),
		};
	} else {
		const textCount = parts.filter((part) => part.type === "text").length;
		parts.push({
			type: "text",
			id: `text-${textCount}`,
			content,
			...(citations?.length ? { citations } : {}),
		});
	}
	ref.current.renderParts = parts;
}

function appendThinkingRenderPart(ref: AssistantMessageRef, content: string) {
	if (!content) return;

	const parts = [...(ref.current.renderParts || [])];
	const lastPart = parts[parts.length - 1];
	if (lastPart?.type === "thinking") {
		parts[parts.length - 1] = {
			...lastPart,
			content: lastPart.content + content,
		};
	} else {
		parts.push({
			type: "thinking",
			id: `thinking-${parts.length}`,
			content,
		});
	}
	ref.current.renderParts = parts;
}

function appendToolRenderPart(ref: AssistantMessageRef, toolCallId: string) {
	if (!toolCallId) return;

	const parts = ref.current.renderParts || [];
	if (
		parts.some(
			(part) => part.type === "tool" && part.toolCallId === toolCallId,
		)
	) {
		return;
	}

	appendRenderPart(ref, {
		type: "tool",
		id: `tool-${toolCallId}`,
		toolCallId,
	});
}

export function createStreamCallbacks(
	ref: AssistantMessageRef,
	set: SessionStateSetter,
	get: () => SessionStoreState,
	{
		planStore,
		sessionsStore,
		persistSessionMode,
		isActive = () => true,
		isWorkerResponseExpected = () => false,
		isSessionCurrent = () => isActive(),
		expectedSessionId = null,
		onSessionOwnershipChange,
		onFirstEvent,
		onDelegationEvent,
		onChildAgentsChanged,
		onWorkerResponseBoundaryChange,
		deferCanonicalReload,
		consumeCanonicalReload,
	}: StreamCallbackDependencies,
): StreamCallbacks {
	let pinchedSessionId: string | null = null;
	let queuedRecoverySourceSessionId: string | null = null;
	let ownedSessionId = expectedSessionId;
	let compactedInPlace = false;
	let streamLagged = false;
	let pendingTextDelta = "";
	let pendingTextCitations: Citation[] | undefined;
	let pendingThinkingDelta = "";
	const pendingToolOutputDeltas = new Map<string, string>();
	let streamFlushScheduled = false;
	let firstEventPending = true;
	let workerResponseBoundary: {
		workerId: string;
		sessionId: string;
		runId: string;
		committed: boolean;
	} | null = null;
	const finishFirstEventSpan = beginMitsuroPerformanceSpan("stream.first_event");

	function clearPendingPresentationDeltas() {
		pendingTextDelta = "";
		pendingTextCitations = undefined;
		pendingThinkingDelta = "";
		pendingToolOutputDeltas.clear();
	}

	function hasPendingText() {
		return pendingTextDelta.length > 0 || Boolean(pendingTextCitations?.length);
	}

	function noteFirstEvent() {
		if (!firstEventPending) return;
		firstEventPending = false;
		finishFirstEventSpan();
		onFirstEvent?.();
	}

	function updateLastAssistantMessage(
		updater?: (state: SessionStoreState) => Partial<SessionStoreState>,
	) {
		set((state) => {
			const messages = upsertTransientAssistantMessage(state.messages, {
				...ref.current,
			});
			return { messages, ...updater?.(state) };
		});
	}

	function flushPendingDeltas() {
		if (!isActive()) {
			clearPendingPresentationDeltas();
			return;
		}
		const finishFlushSpan = beginMitsuroPerformanceSpan("stream.flush");
		let changed = false;
		let flushedText = false;
		let flushedThinking = false;

		if (hasPendingText()) {
			ref.current.content = appendBounded(
				ref.current.content,
				pendingTextDelta,
				MAX_LIVE_MESSAGE_CONTENT_LENGTH,
			);
			appendTextRenderPart(ref, pendingTextDelta, pendingTextCitations);
			pendingTextDelta = "";
			pendingTextCitations = undefined;
			changed = true;
			flushedText = true;
		}

		if (pendingThinkingDelta) {
			ref.current.thinking = appendBounded(
				ref.current.thinking || "",
				pendingThinkingDelta,
				MAX_LIVE_THINKING_CONTENT_LENGTH,
			);
			appendThinkingRenderPart(ref, pendingThinkingDelta);
			pendingThinkingDelta = "";
			const delegatedIndex = (ref.current.toolCalls || []).findIndex(
				(toolCall) =>
					resolveDelegatedKind(
						toolCall.name,
						toolCall.arguments,
						toolCall.delegated?.kind,
					) !== undefined,
			);
			if (delegatedIndex >= 0) {
				const toolCalls = [...(ref.current.toolCalls || [])];
				const delegatedTool = toolCalls[delegatedIndex];
				const delegatedKind = resolveDelegatedKind(
					delegatedTool.name,
					delegatedTool.arguments,
					delegatedTool.delegated?.kind,
				);
				if (delegatedKind) {
					toolCalls[delegatedIndex] = {
						...delegatedTool,
						delegated: mergeDelegatedArtifactState(delegatedTool.delegated, {
							...(delegatedTool.delegated ||
								createDelegatedArtifactState(
									delegatedKind,
									delegatedTool.arguments,
								)),
							kind: delegatedKind,
							thinking: ref.current.thinking || "",
						}),
					};
					ref.current.toolCalls = toolCalls;
				}
			}
			changed = true;
			flushedThinking = true;
		}

		if (pendingToolOutputDeltas.size > 0) {
			let toolCallsChanged = false;
			if (ref.current.toolCalls?.length) {
				ref.current.toolCalls = ref.current.toolCalls.map((toolCall) => {
					const delta = pendingToolOutputDeltas.get(toolCall.id);
					if (!delta) return toolCall;
					toolCallsChanged = true;
					return {
						...toolCall,
						output: appendBounded(toolCall.output || "", delta, MAX_LIVE_TOOL_OUTPUT_LENGTH),
					};
				});
			}
			pendingToolOutputDeltas.clear();
			changed = changed || toolCallsChanged;
		}

		if (!changed) {
			finishFlushSpan();
			return;
		}
		updateLastAssistantMessage(() => ({
			...(flushedText
				? { isLoading: false, isThinking: false }
				: {}),
			...(flushedThinking
				? {
						isThinking: true,
						thinkingContent: ref.current.thinking || "",
					}
				: {}),
		}));
		finishFlushSpan();
	}

	function scheduleStreamFlush() {
		if (streamFlushScheduled) return;
		streamFlushScheduled = true;
		type FrameScheduler = (callback: (timestamp: number) => void) => unknown;
		const runtime = globalThis as typeof globalThis & {
			requestAnimationFrame?: FrameScheduler;
		};
		const schedule: FrameScheduler = runtime.requestAnimationFrame
			? runtime.requestAnimationFrame.bind(runtime)
			: (callback) => setTimeout(() => callback(Date.now()), 16);
		schedule(() => {
			streamFlushScheduled = false;
			if (!isActive()) {
				clearPendingPresentationDeltas();
				return;
			}
			flushPendingDeltas();
		});
	}

	function mapToolCalls(id: string, mapper: (toolCall: ToolCall) => ToolCall) {
		const toolCalls = ref.current.toolCalls;
		if (!toolCalls || toolCalls.length === 0) return;

		const index = toolCalls.findIndex((toolCall) => toolCall.id === id);
		if (index < 0) return;

		const nextToolCalls = [...toolCalls];
		nextToolCalls[index] = mapper(nextToolCalls[index]);
		ref.current.toolCalls = nextToolCalls;
		updateLastAssistantMessage();
	}

	function upsertToolCall(
		id: string,
		name: string,
		updater?: (toolCall: ToolCall) => ToolCall,
	) {
		const existing = ref.current.toolCalls || [];
		const index = existing.findIndex((toolCall) => toolCall.id === id);
		if (index >= 0) {
			const nextToolCalls = [...existing];
			nextToolCalls[index] = updater
				? updater(nextToolCalls[index])
				: nextToolCalls[index];
			ref.current.toolCalls = nextToolCalls;
			appendToolRenderPart(ref, id);
			updateLastAssistantMessage();
			return;
		}
		const delegatedKind = resolveDelegatedKind(name);
		const created: ToolCall = {
			id,
			name,
			delegated: delegatedKind
				? createDelegatedArtifactState(delegatedKind)
				: undefined,
			status: "running",
		};
		ref.current.toolCalls = [
			...existing,
			updater ? updater(created) : created,
		];
		appendToolRenderPart(ref, id);
		updateLastAssistantMessage();
	}

	function formatServerToolPayload(payload: unknown): string {
		if (typeof payload === "string") return payload;
		if (Array.isArray(payload)) {
			const lines = payload
				.slice(0, 12)
				.map((entry) => {
					if (!entry || typeof entry !== "object") return String(entry ?? "");
					const rec = entry as Record<string, unknown>;
					const title = typeof rec.title === "string" ? rec.title.trim() : "";
					const url = typeof rec.url === "string" ? rec.url.trim() : "";
					if (title && url) return `${title} — ${url}`;
					return title || url || JSON.stringify(rec);
				})
				.filter(Boolean);
			return lines.join("\n") || `${payload.length} results`;
		}
		if (payload && typeof payload === "object") {
			const rec = payload as Record<string, unknown>;
			const url = typeof rec.url === "string" ? rec.url.trim() : "";
			const title = typeof rec.title === "string" ? rec.title.trim() : "";
			const content =
				typeof rec.content === "string"
					? rec.content
					: typeof rec.text === "string"
						? rec.text
						: "";
			const header = [title, url].filter(Boolean).join(" — ");
			if (header && content) return `${header}\n\n${content}`.slice(0, MAX_LIVE_TOOL_OUTPUT_LENGTH);
			if (content) return content.slice(0, MAX_LIVE_TOOL_OUTPUT_LENGTH);
			if (header) return header;
		}
		try {
			return JSON.stringify(payload, null, 2).slice(0, MAX_LIVE_TOOL_OUTPUT_LENGTH);
		} catch {
			return String(payload ?? "");
		}
	}

	return {
		onSessionId: (sessionId) => {
			if (!sessionId || ownedSessionId !== null) return;
			ownedSessionId = sessionId;
			onSessionOwnershipChange?.(sessionId);
			set({ sessionId });
			sessionsStore.getState().loadSessions();
		},

		onTextDelta: (delta, citations) => {
			noteFirstEvent();
			if (pendingThinkingDelta || pendingToolOutputDeltas.size > 0) {
				flushPendingDeltas();
			}
			pendingTextDelta += delta;
			pendingTextCitations = mergeCitations(pendingTextCitations, citations);
			scheduleStreamFlush();
		},

		onThinkingDelta: (thinking) => {
			noteFirstEvent();
			if (hasPendingText() || pendingToolOutputDeltas.size > 0) {
				flushPendingDeltas();
			}
			pendingThinkingDelta += thinking;
			scheduleStreamFlush();
		},

		onThinkingComplete: (thinking, _signature) => {
			noteFirstEvent();
			flushPendingDeltas();
			if (thinking.trim().length > 0 && !ref.current.thinking?.trim()) {
				ref.current.thinking = appendBounded(
					"",
					thinking,
					MAX_LIVE_THINKING_CONTENT_LENGTH,
				);
				appendThinkingRenderPart(ref, thinking);
				updateLastAssistantMessage(() => ({
					isThinking: false,
					thinkingContent: ref.current.thinking || "",
				}));
				return;
			}
			set({ isThinking: false });
		},

		onToolCallStart: (id, name) => {
			noteFirstEvent();
			flushPendingDeltas();
			if ((ref.current.toolCalls || []).some((toolCall) => toolCall.id === id)) {
				appendToolRenderPart(ref, id);
				return;
			}
			upsertToolCall(id, name);
		},

		onToolCallPreparing: (id, _name, receivedBytes) => {
			flushPendingDeltas();
			const kilobytes = Math.max(1, Math.round(receivedBytes / 1024));
			mapToolCalls(id, (toolCall) => ({
				...toolCall,
				description: `Preparing input · ${kilobytes} KB`,
			}));
		},

		onToolCallComplete: (id, name, args) => {
			flushPendingDeltas();
			upsertToolCall(id, name, (toolCall) => {
				const delegatedKind = resolveDelegatedKind(
					toolCall.name,
					args,
					toolCall.delegated?.kind,
				);
				return {
					...toolCall,
					description: undefined,
					arguments: args,
					delegated: delegatedKind
						? mergeDelegatedArtifactState(
								toolCall.delegated,
								createDelegatedArtifactState(delegatedKind, args),
							)
						: toolCall.delegated,
				};
			});
		},

		onToolExecuting: (id, name) => {
			noteFirstEvent();
			flushPendingDeltas();
			upsertToolCall(id, name, (toolCall) => ({
				...toolCall,
				description: undefined,
				status: toolCall.status === "awaiting_approval" ? toolCall.status : "running",
			}));
		},

		onServerToolStart: (id, name) => {
			noteFirstEvent();
			flushPendingDeltas();
			upsertToolCall(id, name, (toolCall) => ({
				...toolCall,
				status: "running",
			}));
		},

		onServerToolComplete: (id, name) => {
			flushPendingDeltas();
			upsertToolCall(id, name, (toolCall) => ({
				...toolCall,
				status: toolCall.status === "error" ? "error" : "success",
			}));
		},

		onWebSearchResults: (toolUseId, results) => {
			flushPendingDeltas();
			upsertToolCall(toolUseId, "web_search", (toolCall) => ({
				...toolCall,
				output: formatServerToolPayload(results),
				status: toolCall.status === "error" ? "error" : "success",
			}));
		},

		onWebFetchResult: (toolUseId, content) => {
			flushPendingDeltas();
			upsertToolCall(toolUseId, "web_fetch", (toolCall) => ({
				...toolCall,
				output: formatServerToolPayload(content),
				status: toolCall.status === "error" ? "error" : "success",
			}));
		},

		onServerToolError: (toolUseId, errorCode) => {
			flushPendingDeltas();
			mapToolCalls(toolUseId, (toolCall) => ({
				...toolCall,
				output: errorCode || "Server tool error",
				status: "error",
			}));
		},

		onAwaitingInput: (toolCallId, toolName) => {
			noteFirstEvent();
			flushPendingDeltas();
			upsertToolCall(toolCallId, toolName, (toolCall) => ({
				...toolCall,
				status: "pending",
			}));
		},

		onAgentBackgroundStarted: (delegatedRunId, agentType, description) => {
			noteFirstEvent();
			flushPendingDeltas();
			const toolCalls = ref.current.toolCalls || [];
			const targetIndex = toolCalls.findLastIndex(
				(call) =>
					call.delegatedRunId === delegatedRunId
					|| call.delegated?.delegatedRunId === delegatedRunId
					|| (call.name === "spawn_agent" && call.status === "running"),
			);
			const nowIso = new Date().toISOString();
			const parentId = ownedSessionId ?? get().sessionId ?? "";
			const nextChild: import("@mitsuro/api").SessionChildAgentResponse = {
				child_session_id: delegatedRunId,
				parent_session_id: parentId,
				title: description.trim() || `${agentType} agent`,
				task: description.trim() || `${agentType} agent`,
				mode: agentType === "write" ? "write" : "read",
				model: "inherit",
				background: true,
				worktree: false,
				status: "running",
				current_tool: null,
				tool_calls: 0,
				tokens_used: 0,
				started_at_ms: Date.now(),
				finished_at_ms: null,
				stop_reason: null,
				summary: null,
				updated_at: nowIso,
			};
			set((state) => {
				const existing = state.childAgents ?? [];
				const idx = existing.findIndex(
					(item) => item.child_session_id === delegatedRunId,
				);
				const updatedChildren =
					idx >= 0
						? existing.map((item, i) =>
							i === idx ? { ...item, ...nextChild } : item,
						)
						: [nextChild, ...existing];
				return { childAgents: updatedChildren };
			});
			onChildAgentsChanged?.();
			if (targetIndex < 0) return;
			const target = toolCalls[targetIndex];
			const kind = resolveDelegatedKind(
				target.name,
				target.arguments,
				agentType === "write" ? "build" : "explore",
			) ?? "explore";
			const nextCalls = [...toolCalls];
			nextCalls[targetIndex] = {
				...target,
				delegatedRunId,
				status: "running",
				delegated: mergeDelegatedArtifactState(target.delegated, {
					kind,
					delegatedRunId,
					stage: "running",
					message: description,
					agents: [
						{
							taskId: `session:${delegatedRunId}`,
							name: target.delegated?.name ?? `${agentType} agent`,
							status: "running",
							toolCount: 0,
							tokens: 0,
							currentAction: description.slice(0, 120),
							linesAdded: 0,
							linesRemoved: 0,
						},
					],
					filesExamined: [],
					errors: [],
					agentCount: 1,
				}),
			};
			ref.current.toolCalls = nextCalls;
			updateLastAssistantMessage();
		},

		onAgentBackgroundCompleted: (delegatedRunId, agentType, success, summary) => {
			noteFirstEvent();
			flushPendingDeltas();
			const settledStatus = success ? "completed" : "failed";
			set((state) => {
				const existing = state.childAgents ?? [];
				const idx = existing.findIndex(
					(item) => item.child_session_id === delegatedRunId,
				);
				const updatedChildren =
					idx >= 0
						? existing.map((item, i) =>
							i === idx
								? {
									...item,
									status: settledStatus as "completed" | "failed",
									current_tool: null,
									finished_at_ms: Date.now(),
									summary: summary || item.summary,
									updated_at: new Date().toISOString(),
								}
								: item,
						)
						: existing;
				const settledMessages = settleBackgroundAgentInMessages(state.messages, {
					childSessionId: delegatedRunId,
					mode: agentType,
					model: "",
					status: settledStatus,
					stopReason: "",
					success,
					toolCalls: existing[idx]?.tool_calls ?? 0,
					tokensUsed: existing[idx]?.tokens_used ?? 0,
					result: summary,
				});
				return {
					childAgents: updatedChildren,
					...(settledMessages !== state.messages ? { messages: settledMessages } : {}),
				};
			});
			onChildAgentsChanged?.();
			const toolCalls = ref.current.toolCalls || [];
			const targetIndex = toolCalls.findLastIndex(
				(call) =>
					call.delegatedRunId === delegatedRunId
					|| call.delegated?.delegatedRunId === delegatedRunId
					|| (call.name === "spawn_agent" && call.status === "running"),
			);
			if (targetIndex < 0) return;
			const target = toolCalls[targetIndex];
			const kind = resolveDelegatedKind(
				target.name,
				target.arguments,
				agentType === "write" ? "build" : "explore",
			) ?? "explore";
			const nextCalls = [...toolCalls];
			nextCalls[targetIndex] = {
				...target,
				delegatedRunId,
				status: success ? "success" : "error",
				output: summary || target.output,
				delegated: mergeDelegatedArtifactState(target.delegated, {
					kind,
					delegatedRunId,
					stage: success ? "complete" : "failed",
					outcome: success ? "success" : "failed",
					message: summary,
					investigationSummary: summary,
					agents: [
						{
							taskId: `session:${delegatedRunId}`,
							name: target.delegated?.name ?? `${agentType} agent`,
							status: success ? "complete" : "failed",
							success,
							toolCount: target.delegated?.agents[0]?.toolCount ?? 0,
							tokens: target.delegated?.agents[0]?.tokens ?? 0,
							currentAction: summary.slice(0, 120),
							completionSummary: summary,
							linesAdded: 0,
							linesRemoved: 0,
						},
					],
					filesExamined: [],
					errors: success ? [] : [summary],
					agentCount: 1,
				}),
			};
			ref.current.toolCalls = nextCalls;
			updateLastAssistantMessage();
		},

		onToolResult: (id, output, isError) => {
			flushPendingDeltas();
			mapToolCalls(id, (toolCall) => {
				const delegatedKind = resolveDelegatedKind(
					toolCall.name,
					toolCall.arguments,
					toolCall.delegated?.kind,
				);
				const delegated = delegatedKind
					? mergeDelegatedArtifactState(
							toolCall.delegated,
							parseDelegatedArtifactState(
								toolCall.name,
								output,
								toolCall.arguments,
								delegatedKind,
							) ||
								createDelegatedArtifactState(delegatedKind, toolCall.arguments),
						)
					: toolCall.delegated;
				const status: ToolCall["status"] =
					delegated?.stage === "running" && !isError
						? "running"
						: delegated?.outcome === "partial"
							? "partial"
							: delegated?.outcome === "failed" || delegated?.outcome === "cancelled"
								? "error"
								: isError
									? "error"
									: "success";
				return {
					...toolCall,
					delegatedRunId: delegated?.delegatedRunId ?? toolCall.delegatedRunId,
					output: formatToolOutputForDisplay(
						toolCall.name,
						output,
						toolCall.arguments,
					),
					delegated,
					status,
				};
			});
		},

		onToolOutputDelta: (id, delta) => {
			noteFirstEvent();
			if (hasPendingText() || pendingThinkingDelta) {
				flushPendingDeltas();
			}
			pendingToolOutputDeltas.set(
				id,
				(pendingToolOutputDeltas.get(id) || "") + delta,
			);
			scheduleStreamFlush();
		},

		onDelegatedProgress: (event) => {
			flushPendingDeltas();
			mapToolCalls(event.tool_call_id, (toolCall) =>
				applyDelegatedProgress(toolCall, event),
			);
		},

		onDelegationEvent: (event) => {
			noteFirstEvent();
			// Event IDs are global across sessions, so a session's valid sequence
			// is inherently sparse. Keep the last HTTP-applied cursor until the
			// canonical snapshot maps this event into group/task UI state; advancing
			// it here would make the next metadata poll skip that remap entirely.
			// The normal active-run poll applies it promptly, while this flag also
			// guarantees a full reconciliation when the stream finishes first.
			if (event.event_id > (get().delegationEventCursor ?? 0)) {
				streamLagged = true;
				onDelegationEvent?.();
			}
		},

		onPlanUpdate: (items: PlanItem[]) => {
			flushPendingDeltas();
			planStore.getState().setItems(items);
		},

		onWorkflowUpdated: (_goalId, aggregateRevision) => {
			flushPendingDeltas();
			planStore.getState().noteWorkflowRevision(aggregateRevision);
		},

		onModeChange: (mode) => {
			flushPendingDeltas();
			const nextMode: SessionMode = mode === "plan" ? "plan" : "build";
			set({ mode: nextMode });
			planStore.getState().setVisible(nextMode === "plan");
			void persistSessionMode(get, nextMode);
		},

		onPlanComplete: (toolCallId, title, taskCount) => {
			flushPendingDeltas();
			const planConfirmCall: ToolCall = {
				id: toolCallId,
				name: "PlanConfirm",
				arguments: { title, task_count: taskCount },
				status: "pending",
			};
			ref.current.toolCalls = [
				...(ref.current.toolCalls || []),
				planConfirmCall,
			];
			appendToolRenderPart(ref, toolCallId);
			updateLastAssistantMessage();
		},

		onTurnComplete: (_turn, hasMore) => {
			flushPendingDeltas();
			if (hasMore) {
				const completed = ref.current;
				const hasRenderableContent = Boolean(
					completed.content.trim()
						|| completed.thinking?.trim()
						|| (completed.toolCalls?.length ?? 0) > 0,
				);
				if (!hasRenderableContent) return;

				set((state) => ({
					messages: finalizeTransientAssistantMessages(state.messages),
				}));
				ref.current = createStreamingAssistantMessage();
			}
		},

		onToolApprovalRequired: (id, _name, args) => {
			flushPendingDeltas();
			mapToolCalls(id, (toolCall) => ({
				...toolCall,
				arguments: args,
				status: "awaiting_approval",
			}));
		},

		onToolApproved: (id) => {
			flushPendingDeltas();
			mapToolCalls(id, (toolCall) => ({ ...toolCall, status: "running" }));
		},

		onToolDenied: (id) => {
			flushPendingDeltas();
			mapToolCalls(id, (toolCall) => ({
				...toolCall,
				status: "error",
				output: "Denied by user",
			}));
		},

		onSteeringInjected: (pendingId, message) => {
			flushPendingDeltas();
			const completion = parseChildCompletionText(message);
			if (completion) {
				const settledStatus: "completed" | "failed" | "cancelled" = completion.success
					? "completed"
					: completion.status === "cancelled" || completion.stopReason === "cancelled"
						? "cancelled"
						: "failed";
				set((state) => {
					const settledMessages = settleBackgroundAgentInMessages(
						state.messages,
						completion,
					);
					const existing = state.childAgents ?? [];
					const idx = existing.findIndex(
						(item) => item.child_session_id === completion.childSessionId,
					);
					const updatedChildren =
						idx >= 0
							? existing.map((item, i) =>
								i === idx
									? {
										...item,
										status: settledStatus,
										current_tool: null,
										tool_calls: Math.max(item.tool_calls, completion.toolCalls),
										tokens_used: Math.max(item.tokens_used, completion.tokensUsed),
										finished_at_ms: item.finished_at_ms ?? Date.now(),
										summary: completion.result || item.summary,
										updated_at: new Date().toISOString(),
									}
									: item,
							)
							: existing;
					return {
						childAgents: updatedChildren,
						...(settledMessages !== state.messages ? { messages: settledMessages } : {}),
					};
				});
				onChildAgentsChanged?.();
				return;
			}
			const processCompletion = parseBackgroundProcessCompletionText(message);
			if (processCompletion) {
				set((state) => {
					const settledMessages = settleBackgroundProcessInMessages(
						state.messages,
						processCompletion,
					);
					return settledMessages !== state.messages ? { messages: settledMessages } : {};
				});
				return;
			}
			const id = pendingId
				? `user-steering-${pendingId}`
				: createChatMessageId("user-steering");
			set((state) => {
				if (state.messages.some((candidate) => candidate.id === id)) {
					return {
						messages: state.messages.map((candidate) =>
							candidate.id === id
								? {
									...candidate,
									isQueued: false,
									queuedUntilNextRun: false,
								}
								: candidate,
						),
					};
				}
				return {
					messages: [
						...pruneEmptyAssistantMessages(
							finalizeTransientAssistantMessages(state.messages),
						),
						{ id, role: "user" as const, content: message },
					],
				};
			});
		},

		onWorkerInputStaged: (event) => {
			noteFirstEvent();
			flushPendingDeltas();
			set((state) => {
				const targetIndex = state.messages.findIndex(
					(message) => message.workerStagedInputId === event.staged_input_id,
				);
				if (targetIndex < 0) return {};
				const successorRunId = event.successor_run_id ?? undefined;
				return {
					messages: state.messages.map((message, index) =>
						index === targetIndex
							? {
								...message,
								isQueued: successorRunId === undefined,
								queuedUntilNextRun: successorRunId === undefined,
								workerStagedInputId: event.staged_input_id,
								successorRunId,
							}
							: message
					),
				};
			});
		},

		onWorkerResponsePending: (event) => {
			noteFirstEvent();
			if (ownedSessionId !== null && event.session_id !== ownedSessionId) {
				streamLagged = true;
				return;
			}
			workerResponseBoundary = {
				workerId: event.worker_id,
				sessionId: event.session_id,
				runId: event.run_id,
				committed: false,
			};
			onWorkerResponseBoundaryChange?.({
				sessionId: event.session_id,
				runId: event.run_id,
			});
		},

		onWorkerResponseCommitted: (event) => {
			const boundary = workerResponseBoundary;
			if (
				boundary &&
				boundary.workerId === event.worker_id &&
				boundary.sessionId === event.session_id &&
				boundary.runId === event.run_id
			) {
				boundary.committed = true;
				return;
			}
			// A commit boundary for another Worker/run cannot authenticate the
			// draft currently on screen. Keep it provisional and force the normal
			// terminal path to discard it.
			if (!boundary) {
				workerResponseBoundary = {
					workerId: event.worker_id,
					sessionId: event.session_id,
					runId: event.run_id,
					committed: false,
				};
			}
			streamLagged = true;
		},

		onUsage: (promptTokens, completionTokens, metrics) => {
			flushPendingDeltas();
			set({
				tokenCount:
					metrics?.totalTokens ?? promptTokens + completionTokens,
				tokenUsage: metrics ?? null,
			});
		},

		onLagged: () => {
			streamLagged = true;
		},

		onSessionPinched: (event: SessionContinuationEvent) => {
			flushPendingDeltas();
			if (event.type === "session_pinched") {
				if (
					ownedSessionId !== null &&
					event.source_session_id !== ownedSessionId
				) {
					streamLagged = true;
					return;
				}
				pinchedSessionId = event.new_session_id;
				queuedRecoverySourceSessionId ??= event.source_session_id;
				ownedSessionId = event.new_session_id;
				onSessionOwnershipChange?.(event.new_session_id);
				return;
			}

			if (event.type === "context_compacted") {
				compactedInPlace = true;
				set({
					tokenCount: event.estimated_tokens_after,
					tokenUsage: null,
				});
			}
		},

		onTitleUpdate: (title) => {
			flushPendingDeltas();
			set({ title });
			sessionsStore.getState().loadSessions();
		},

		onFinish: (sessionId, stopReason) => {
			if (ownedSessionId !== null && sessionId !== ownedSessionId) {
				clearPendingPresentationDeltas();
				onWorkerResponseBoundaryChange?.(null);
				set({
					isLoading: false,
					isStreaming: false,
					isThinking: false,
					thinkingContent: "",
					error: "The stream finished for a different conversation. Reload to reconcile it.",
				});
				return;
			}
			const responseBoundary = workerResponseBoundary;
			const discardWorkerDraft = isWorkerResponseExpected()
				? responseBoundary === null ||
					responseBoundary.sessionId !== sessionId ||
					!responseBoundary.committed ||
					stopReason !== "completed"
				: responseBoundary !== null &&
					(
						responseBoundary.sessionId !== sessionId ||
						!responseBoundary.committed ||
						stopReason !== "completed"
					);
			if (discardWorkerDraft) {
				clearPendingPresentationDeltas();
			} else {
				flushPendingDeltas();
			}
			workerResponseBoundary = null;
			onWorkerResponseBoundaryChange?.(null);
			const currentState = get();
			const queued = currentState.queuedMessages;
			const activeSessionId = pinchedSessionId ?? sessionId;
			const queuedSourceSessionId = queuedRecoverySourceSessionId;
			const queuedSendOptions = queued[0]?.sendOptions;
			const localQueuedMessageIds = new Set(
				queued.map((message) => message.id),
			);
			const sendQueuedMessages = (expectedSessionId: string) => {
				if (
					queued.length === 0 || !isSessionCurrent(expectedSessionId)
				) {
					return;
				}
				const combinedContent = queued
					.map((message) => message.content)
					.join("\n\n");
				const combinedAttachments = queued.flatMap(
					(message) => message.attachments,
				);
				void get().sendMessage(
					combinedContent,
					combinedAttachments,
					{
						...queuedSendOptions,
						queuedSuccessor: {
							id: createChatMessageId("queued-successor"),
							sessionId: expectedSessionId,
							sourceSessionId: queuedSourceSessionId ?? undefined,
							queuedMessages: queued,
						},
					},
				).catch(() => {
					// The store restores the exact claimed batch. Always observe the
					// promise so a provider rejection cannot become an unhandled error.
				});
			};
			const shouldLoadPinchedSession =
				pinchedSessionId !== null && pinchedSessionId !== sessionId;
			const inheritedCanonicalReload =
				consumeCanonicalReload?.(activeSessionId) ?? false;
			const shouldReloadCurrentSession =
				(inheritedCanonicalReload || compactedInPlace || streamLagged) &&
				!shouldLoadPinchedSession;

			const terminalMessages = currentState.messages.map((message) =>
				localQueuedMessageIds.has(message.id)
					? message
					:
					message.isQueued && message.id.startsWith("user-steering-")
						? { ...message, queuedUntilNextRun: true }
						: message.isQueued && !message.queuedUntilNextRun
							? { ...message, isQueued: false }
							: message,
				);
			const messages = discardWorkerDraft
				? discardTransientAssistantMessages(terminalMessages)
				: finalizeTransientAssistantMessages(terminalMessages);

			set({
				sessionId: activeSessionId,
				messages: pruneEmptyAssistantMessages(messages),
				queuedMessages: queued,
				isStreaming: false,
				isThinking: false,
				thinkingContent: "",
			});
			sessionsStore.getState().loadSessions();

			if (queued.length > 0) {
				// Start the bound follow-up in the same JavaScript turn. Waiting for
				// transcript rehydration (or even a timer) opened a navigation window
				// where A's input could be dropped or sent to B. The server owns the
				// canonical compacted/pinched context, so it is safe to start the exact
				// next turn before a presentation-only reload.
				if (shouldLoadPinchedSession || shouldReloadCurrentSession) {
					deferCanonicalReload?.(activeSessionId);
				}
				pinchedSessionId = null;
				queuedRecoverySourceSessionId = null;
				compactedInPlace = false;
				streamLagged = false;
				sendQueuedMessages(activeSessionId);
				return;
			}

			if (shouldLoadPinchedSession) {
				const nextSessionId = pinchedSessionId;
				pinchedSessionId = null;
				queuedRecoverySourceSessionId = null;
				if (nextSessionId) {
					void (async () => {
						try {
							await get().loadSession(nextSessionId, true);
						} catch {
							// loadSession already updates error state
						}

						sendQueuedMessages(nextSessionId);
					})();
				}
				return;
			}

			pinchedSessionId = null;
			queuedRecoverySourceSessionId = null;

			if (shouldReloadCurrentSession) {
				compactedInPlace = false;
				streamLagged = false;
				void (async () => {
					try {
						await get().loadSession(sessionId, true);
					} catch {
						// loadSession already updates error state
					}

					sendQueuedMessages(sessionId);
				})();
				return;
			}

			compactedInPlace = false;
			streamLagged = false;

		},

		onError: (error) => {
			const discardWorkerDraft = isWorkerResponseExpected() ||
				workerResponseBoundary !== null;
			if (discardWorkerDraft) {
				// Provider text was never authenticated by a completed exact-run
				// response boundary. Never promote it into local transcript state.
				clearPendingPresentationDeltas();
			} else {
				// Flush ordinary frame-batched stream content so the final update is
				// not dropped.
				flushPendingDeltas();
			}
			workerResponseBoundary = null;
			onWorkerResponseBoundaryChange?.(null);
			set((state) => ({
				isLoading: false,
				isStreaming: false,
				isThinking: false,
				thinkingContent: "",
				messages: discardWorkerDraft
					? discardTransientAssistantMessages(state.messages)
					: pruneEmptyAssistantMessages(
					finalizeTransientAssistantMessages(state.messages),
				),
				error,
			}));
		},
	};
}
