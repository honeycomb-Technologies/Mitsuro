import type {
	SessionDraftDto,
	SyncClientMessage,
	SyncServerMessage,
} from "./types";

const DRAFT_DEBOUNCE_MS = 60;
const RECONNECT_MIN_DELAY_MS = 500;
const RECONNECT_MAX_DELAY_MS = 5_000;

export interface MitsuroSyncClientOptions {
	getUrl: (signal?: AbortSignal) => string | Promise<string>;
	clientId: string;
	surface: string;
	workingDir?: string | null;
	onMessage: (message: SyncServerMessage) => void;
	onConnectionChange?: (connected: boolean) => void;
}

type ActiveTarget =
	| {
			kind: "session";
			sessionId: string;
			generation: number;
			sequence: number;
			focus: boolean;
	  }
	| {
			kind: "draft";
			draftKey: string;
	  };

interface PendingDraft {
	draftKey: string;
	sessionId: string | null;
	text: string;
	cursorOffset?: number | null;
}

/**
 * Lightweight, auto-reconnecting `/ws/sync` client shared by Web and Mobile.
 *
 * Uses the standard `WebSocket` global supported by browsers and React Native.
 */
export class MitsuroSyncClient {
	private ws: WebSocket | null = null;
	private connected = false;
	private closed = true;
	private openGeneration = 0;
	private openAbort: AbortController | null = null;
	private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
	private reconnectDelayMs = RECONNECT_MIN_DELAY_MS;
	private draftTimer: ReturnType<typeof setTimeout> | null = null;
	private pendingDraft: PendingDraft | null = null;
	private activeTarget: ActiveTarget | null = null;
	private localSeq = 0;

	constructor(private readonly options: MitsuroSyncClientOptions) {}

	isConnected(): boolean {
		return this.connected;
	}

	connect(): void {
		if (!this.closed && (this.ws || this.openAbort || this.reconnectTimer)) {
			return;
		}
		this.closed = false;
		this.openSocket();
	}

	disconnect(): void {
		this.closed = true;
		this.openGeneration += 1;
		if (this.openAbort) {
			this.openAbort.abort();
			this.openAbort = null;
		}
		this.clearReconnectTimer();
		this.flushPendingDraftNow();
		this.clearDraftTimer();
		const socket = this.ws;
		this.ws = null;
		if (socket) {
			try {
				socket.onopen = null;
				socket.onmessage = null;
				socket.onerror = null;
				socket.onclose = null;
				socket.close();
			} catch {
				// Ignore close errors during teardown.
			}
		}
		this.setConnected(false);
	}

	subscribeSession(
		sessionId: string,
		options?: {
			afterGeneration?: number;
			afterSequence?: number;
			focus?: boolean;
		},
	): void {
		this.flushPendingDraftNow();
		const prev = this.activeTarget;
		const next: ActiveTarget = {
			kind: "session",
			sessionId,
			generation: options?.afterGeneration ?? 0,
			sequence: options?.afterSequence ?? 0,
			focus: options?.focus ?? true,
		};
		this.activeTarget = next;

		if (prev && prev.kind === "session" && prev.sessionId !== sessionId) {
			this.sendFrame({
				type: "unsubscribe_session",
				session_id: prev.sessionId,
			});
		} else if (prev && prev.kind === "draft" && prev.draftKey !== sessionId) {
			this.sendFrame({
				type: "unsubscribe_draft",
				draft_key: prev.draftKey,
			});
		}

		this.sendFrame({
			type: "subscribe_session",
			session_id: next.sessionId,
			after_generation: next.generation,
			after_sequence: next.sequence,
			focus: next.focus,
		});
	}

	subscribeDraft(draftKey: string): void {
		if (!draftKey.trim()) return;
		this.flushPendingDraftNow();
		const prev = this.activeTarget;
		this.activeTarget = { kind: "draft", draftKey };

		if (prev && prev.kind === "session") {
			this.sendFrame({
				type: "unsubscribe_session",
				session_id: prev.sessionId,
			});
		} else if (prev && prev.kind === "draft" && prev.draftKey !== draftKey) {
			this.sendFrame({
				type: "unsubscribe_draft",
				draft_key: prev.draftKey,
			});
		}

		this.sendFrame({
			type: "subscribe_draft",
			draft_key: draftKey,
		});
	}

	setActiveSession(sessionId: string, workingDir?: string | null): void {
		this.sendFrame({
			type: "set_active_session",
			session_id: sessionId,
			working_dir: workingDir ?? null,
		});
	}

	noteStreamCursor(sessionId: string, generation: number, sequence: number): void {
		if (
			this.activeTarget?.kind === "session" &&
			this.activeTarget.sessionId === sessionId
		) {
			if (
				generation > this.activeTarget.generation ||
				(generation === this.activeTarget.generation &&
					sequence > this.activeTarget.sequence)
			) {
				this.activeTarget.generation = generation;
				this.activeTarget.sequence = sequence;
			}
		}
	}

	updateDraft(
		draftKey: string,
		sessionId: string | null,
		text: string,
		cursorOffset?: number | null,
	): void {
		if (!draftKey.trim()) return;
		this.pendingDraft = {
			draftKey,
			sessionId,
			text,
			cursorOffset,
		};
		this.clearDraftTimer();
		if (text.length === 0) {
			this.flushPendingDraftNow();
			return;
		}
		this.draftTimer = setTimeout(() => {
			this.draftTimer = null;
			this.flushPendingDraftNow();
		}, DRAFT_DEBOUNCE_MS);
	}

	private flushPendingDraftNow(): void {
		const draft = this.pendingDraft;
		if (!draft) return;
		this.pendingDraft = null;
		this.localSeq += 1;
		this.sendFrame({
			type: "update_draft",
			draft_key: draft.draftKey,
			session_id: draft.sessionId,
			text: draft.text,
			cursor_offset: draft.cursorOffset ?? null,
			local_seq: this.localSeq,
		});
	}

	private openSocket(): void {
		if (this.closed) return;
		const WS = globalThis.WebSocket;
		if (typeof WS !== "function") {
			return;
		}

		const attempt = ++this.openGeneration;
		const abort = new AbortController();
		this.openAbort?.abort();
		this.openAbort = abort;

		let urlOrPromise: string | Promise<string>;
		try {
			urlOrPromise = this.options.getUrl(abort.signal);
		} catch {
			if (this.openAbort === abort) this.openAbort = null;
			this.scheduleReconnect();
			return;
		}

		if (typeof urlOrPromise === "string") {
			if (this.openAbort === abort) this.openAbort = null;
			this.attachSocket(WS, urlOrPromise);
			return;
		}

		urlOrPromise.then(
			(url) => {
				if (this.openAbort === abort) this.openAbort = null;
				if (this.closed || attempt !== this.openGeneration) return;
				this.attachSocket(WS, url);
			},
			() => {
				if (this.openAbort === abort) this.openAbort = null;
				if (this.closed || attempt !== this.openGeneration) return;
				this.scheduleReconnect();
			},
		);
	}

	private attachSocket(WS: typeof WebSocket, url: string): void {
		if (this.closed) return;
		let socket: WebSocket;
		try {
			socket = new WS(url);
		} catch {
			this.scheduleReconnect();
			return;
		}
		this.ws = socket;

		socket.onopen = () => {
			if (this.ws !== socket || this.closed) return;
			this.reconnectDelayMs = RECONNECT_MIN_DELAY_MS;
			this.setConnected(true);
			this.sendFrame({
				type: "hello",
				client_id: this.options.clientId,
				surface: this.options.surface,
				working_dir: this.options.workingDir ?? null,
			});
			if (this.activeTarget) {
				if (this.activeTarget.kind === "session") {
					this.sendFrame({
						type: "subscribe_session",
						session_id: this.activeTarget.sessionId,
						after_generation: this.activeTarget.generation,
						after_sequence: this.activeTarget.sequence,
						focus: this.activeTarget.focus,
					});
				} else {
					this.sendFrame({
						type: "subscribe_draft",
						draft_key: this.activeTarget.draftKey,
					});
				}
			}
			this.flushPendingDraftNow();
		};

		socket.onmessage = (event) => {
			if (this.ws !== socket || this.closed) return;
			if (typeof event.data !== "string") return;
			try {
				const parsed = JSON.parse(event.data) as SyncServerMessage;
				if (parsed.type === "agent_event") {
					this.noteStreamCursor(
						parsed.session_id,
						parsed.generation,
						parsed.sequence,
					);
				}
				this.options.onMessage(parsed);
			} catch {
				// Isolate malformed frames without tearing down the sync socket.
			}
		};

		socket.onerror = () => {
			// Let onclose own reconnect scheduling so we never double-schedule.
		};

		socket.onclose = () => {
			if (this.ws !== socket) return;
			this.ws = null;
			this.setConnected(false);
			if (!this.closed) {
				this.scheduleReconnect();
			}
		};
	}

	private sendFrame(frame: SyncClientMessage): boolean {
		const socket = this.ws;
		if (!socket || socket.readyState !== 1 /* WebSocket.OPEN */) {
			return false;
		}
		try {
			socket.send(JSON.stringify(frame));
			return true;
		} catch {
			return false;
		}
	}

	private setConnected(next: boolean): void {
		if (this.connected === next) return;
		this.connected = next;
		this.options.onConnectionChange?.(next);
	}

	private scheduleReconnect(): void {
		if (this.closed || this.reconnectTimer) return;
		const delay = this.reconnectDelayMs;
		this.reconnectDelayMs = Math.min(
			this.reconnectDelayMs * 2,
			RECONNECT_MAX_DELAY_MS,
		);
		this.reconnectTimer = setTimeout(() => {
			this.reconnectTimer = null;
			this.openSocket();
		}, delay);
	}

	private clearReconnectTimer(): void {
		if (this.reconnectTimer) {
			clearTimeout(this.reconnectTimer);
			this.reconnectTimer = null;
		}
	}

	private clearDraftTimer(): void {
		if (this.draftTimer) {
			clearTimeout(this.draftTimer);
			this.draftTimer = null;
		}
	}
}

export function formatSyncSurfaceLabel(surface: string | null | undefined): string {
	switch ((surface ?? "").trim().toLowerCase()) {
		case "ios":
			return "iPhone";
		case "android":
			return "Android";
		case "mobile":
			return "Mobile";
		case "web":
			return "Web";
		case "tui":
			return "TUI";
		case "desktop":
		case "rune":
			return "Desktop";
		default: {
			const trimmed = (surface ?? "").trim();
			if (!trimmed) return "Another device";
			return trimmed.charAt(0).toUpperCase() + trimmed.slice(1);
		}
	}
}

export function draftKeyForContext(
	sessionId: string | null | undefined,
	workingDir?: string | null,
): string {
	const trimmedSession = sessionId?.trim();
	if (trimmedSession) return trimmedSession;
	const trimmedDir = workingDir?.trim().replace(/\/+$/, "");
	if (trimmedDir) return `new:${trimmedDir}`;
	return "new:global";
}

export type { SessionDraftDto };
