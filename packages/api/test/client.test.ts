import { describe, expect, it } from "bun:test";

import {
	MitsuroApiError,
	MitsuroClient,
	type ChatRequest,
	type ModelKey,
	type ModelsResponse,
} from "../src";

const exactGrokKey: ModelKey = {
	provider: "grok",
	model_id: "grok-4.5",
	auth_scope: "oauth",
	api_format: "open_ai_responses",
};

describe("MitsuroClient request errors", () => {
	it("preserves HTTP status and response body in a typed error", async () => {
		const client = new MitsuroClient({
			baseUrl: "http://krusty.test",
			fetchImpl: async () =>
				new Response(JSON.stringify({ error: "Session missing not found" }), {
					status: 404,
					headers: { "content-type": "application/json" },
				}),
		});

		try {
			await client.getSession("missing");
			throw new Error("expected request to fail");
		} catch (error) {
			expect(error).toBeInstanceOf(MitsuroApiError);
			const apiError = error as MitsuroApiError;
			expect(apiError.status).toBe(404);
			expect(apiError.responseBody).toContain("Session missing not found");
			expect(apiError.message).toBe("API 404: Session missing not found");
		}
	});

	it("preserves a 402 limit response for the visible provider error path", async () => {
		const client = new MitsuroClient({
			baseUrl: "http://krusty.test",
			fetchImpl: async () =>
				new Response(
					JSON.stringify({ error: "Grok Build usage balance exhausted" }),
					{
						status: 402,
						headers: { "content-type": "application/json" },
					},
				),
		});

		await expect(client.getSession("limited")).rejects.toMatchObject({
			status: 402,
			message: "API 402: Grok Build usage balance exhausted",
		});
	});
});

describe("MitsuroClient Browser control leases", () => {
	it("carries the opaque lease on every controller mutation", async () => {
		const requests: Array<{ path: string; body: unknown }> = [];
		const client = new MitsuroClient({
			baseUrl: "https://mitsuro.test",
			fetchImpl: async (input, init) => {
				const path = new URL(String(input)).pathname;
				requests.push({
					path,
					body: init?.body ? JSON.parse(String(init.body)) : null,
				});
				if (path.endsWith("/control")) {
					return Response.json({
						lease: {
							resource_id: "browser-1",
							client_id: "mobile-a",
							lease_token: "opaque-lease",
							expires_at: "2026-08-30T12:01:00Z",
						},
					});
				}
				if (path.endsWith("/actions")) {
					return Response.json({ ok: true, results: [] });
				}
				return Response.json({ id: "browser-1" });
			},
		});

		const lease = (await client.takeBrowserControl("browser-1", "mobile-a"))
			.lease;
		await client.heartbeatBrowserSession(
			"browser-1",
			"controller",
			"mobile-a",
			lease,
		);
		await client.runBrowserActions("browser-1", lease, [{ type: "reload" }]);
		await client.stopBrowserSession("browser-1", lease);

		expect(requests).toEqual([
			{
				path: "/api/browser/browser-1/control",
				body: { client_id: "mobile-a" },
			},
			{
				path: "/api/browser/browser-1/heartbeat",
				body: {
					capability: "controller",
					client_id: "mobile-a",
					lease_token: "opaque-lease",
				},
			},
			{
				path: "/api/browser/browser-1/actions",
				body: {
					lease_token: "opaque-lease",
					actions: [{ type: "reload" }],
				},
			},
			{
				path: "/api/browser/browser-1/stop",
				body: { lease_token: "opaque-lease" },
			},
		]);
	});

	it("keeps account authorization out of Browser stream query strings", () => {
		const client = new MitsuroClient({
			baseUrl: "https://mitsuro.test",
			token: "private-account-bearer",
		});
		const lease = {
			resource_id: "browser-1",
			client_id: "mobile-a",
			lease_token: "opaque-lease",
			expires_at: "2026-08-30T12:01:00Z",
		};
		const controller = client.browserStreamUrl(
			"/api/browser/browser-1/stream",
			"controller",
			"mobile-a",
			lease,
		);
		expect(controller).toBe(
			"wss://mitsuro.test/api/browser/browser-1/stream?capability=controller&client_id=mobile-a&lease_token=opaque-lease",
		);
		expect(controller).not.toContain("private-account-bearer");
		expect(
			client.browserStreamUrl(
				"/api/browser/browser-1/stream",
				"viewer",
				"mobile-b",
			),
		).toBe(
			"wss://mitsuro.test/api/browser/browser-1/stream?capability=viewer&client_id=mobile-b",
		);
		expect(() =>
			client.browserStreamUrl(
				"https://attacker.invalid/api/browser/browser-1/stream",
				"viewer",
				"mobile-b",
			),
		).toThrow("Invalid Mitsuro Browser stream path");
		expect(() =>
			client.browserStreamUrl(
				"/api/browser/browser-1/stream",
				"controller",
				"mobile-a",
			),
		).toThrow("Browser control lease is required");
	});
});

describe("MitsuroClient content-free request diagnostics", () => {
	it("requests delegated history only for full session hydration", async () => {
		const urls: string[] = [];
		const client = new MitsuroClient({
			baseUrl: "http://krusty.test",
			fetchImpl: async (input) => {
				urls.push(String(input));
				return Response.json({});
			},
		});

		await client.getSessionState("session-id");
		await client.getSessionState("session-id", {
			includeDelegatedHistory: true,
			delegationAfterCursor: 41.9,
		});

		expect(new URL(urls[0] as string).search).toBe("");
		expect(new URL(urls[1] as string).searchParams.get("include_delegated_history"))
			.toBe("true");
		expect(new URL(urls[1] as string).searchParams.get("delegation_after_cursor"))
			.toBe("41");
	});

	it("reports a sanitized route family and terminal timing", async () => {
		const events: Array<{
			name: string;
			outcome: string;
			durationMs?: number;
			code?: string;
		}> = [];
		const client = new MitsuroClient({
			baseUrl: "http://krusty.test",
			fetchImpl: async () => Response.json({
				id: "session-private-id",
				messages: [],
			}),
			requestObserver: (event) => events.push(event),
		});

		await client.getSession("session-private-id");

		expect(events.map(({ name, outcome, code }) => ({ name, outcome, code })))
			.toEqual([
				{ name: "api.sessions.detail", outcome: "start", code: undefined },
				{ name: "api.sessions.detail", outcome: "complete", code: "http.2xx" },
			]);
		expect(events[1]?.durationMs).toBeGreaterThanOrEqual(0);
		expect(JSON.stringify(events)).not.toContain("session-private-id");
	});

	it("separates privacy-safe session request families without identifiers", async () => {
		const names: string[] = [];
		const client = new MitsuroClient({
			baseUrl: "http://krusty.test",
			fetchImpl: async (input) => {
				const path = new URL(String(input)).pathname;
				if (path === "/sessions") return Response.json([]);
				if (path === "/sessions/directories") return Response.json([]);
				return Response.json({});
			},
			requestObserver: (event) => {
				if (event.outcome === "start") names.push(event.name);
			},
		});

		await client.getSessions();
		await client.getSessionState("private-session-id");
		await client.getWorkflow("private-session-id");
		await client.getSessionPresence("private-session-id");
		await client.pinchSession("private-session-id");
		await client.getDirectories();

		expect(names).toEqual([
			"api.sessions.catalog",
			"api.sessions.state",
			"api.sessions.workflow",
			"api.sessions.presence",
			"api.sessions.action",
			"api.sessions.directories",
		]);
		expect(JSON.stringify(names)).not.toContain("private-session-id");
	});

	it("separates HTTP and transport failures without response content", async () => {
		const httpEvents: Array<{ outcome: string; code?: string }> = [];
		const httpClient = new MitsuroClient({
			baseUrl: "http://krusty.test",
			fetchImpl: async () => new Response("private provider detail", { status: 503 }),
			requestObserver: (event) => httpEvents.push(event),
		});
		await expect(httpClient.getModels()).rejects.toBeInstanceOf(MitsuroApiError);

		const networkEvents: Array<{ outcome: string; code?: string }> = [];
		const networkClient = new MitsuroClient({
			baseUrl: "http://krusty.test",
			fetchImpl: async () => {
				throw new TypeError("private network detail");
			},
			requestObserver: (event) => networkEvents.push(event),
		});
		await expect(networkClient.getModels()).rejects.toBeInstanceOf(TypeError);

		expect(httpEvents.at(-1)).toMatchObject({
			outcome: "error",
			code: "http.5xx",
		});
		expect(networkEvents.at(-1)).toMatchObject({
			outcome: "error",
			code: "network.error",
		});
		expect(JSON.stringify([...httpEvents, ...networkEvents]))
			.not.toContain("private");
	});

	it("uses the configured native fetch implementation for health checks", async () => {
		let requestUrl = "";
		const events: string[] = [];
		const client = new MitsuroClient({
			baseUrl: "http://krusty.test",
			fetchImpl: async (input) => {
				requestUrl = String(input);
				return new Response(null, { status: 204 });
			},
			requestObserver: (event) =>
				events.push(`${event.name}:${event.outcome}:${event.code ?? ""}`),
		});

		expect(await client.checkHealth()).toBe(true);
		expect(requestUrl).toBe("http://krusty.test/health");
		expect(events).toEqual([
			"api.health:start:",
			"api.health:complete:http.2xx",
		]);
	});

	it("cannot let a diagnostics observer change request behavior", async () => {
		const client = new MitsuroClient({
			baseUrl: "http://krusty.test",
			fetchImpl: async () => Response.json({
				models: [],
				default_model: null,
			}),
			requestObserver: () => {
				throw new Error("observer failure");
			},
		});

		expect((await client.getModels()).models).toEqual([]);
	});
});

describe("MitsuroClient provider-aware model identity", () => {
	it("persists and reads an exact default model selection", async () => {
		const requests: Array<{ url: string; body?: unknown }> = [];
		const response: ModelsResponse = {
			models: [],
			default_model: exactGrokKey.model_id,
			default_model_key: exactGrokKey,
		};
		const client = new MitsuroClient({
			baseUrl: "http://krusty.test",
			fetchImpl: (async (input, init) => {
				requests.push({
					url: String(input),
					body: init?.body ? JSON.parse(String(init.body)) : undefined,
				});
				return String(input).endsWith("/models")
					? Response.json(response)
					: Response.json({ ok: true });
			}) as typeof fetch,
		});

		await client.setCurrentModel(exactGrokKey.model_id, exactGrokKey);
		const models = await client.getModels();

		expect(requests[0]).toEqual({
			url: "http://krusty.test/api/models/current",
			body: { model: "grok-4.5", model_key: exactGrokKey },
		});
		expect(models.default_model_key).toEqual(exactGrokKey);
	});

	it("types a chat start with the same exact model identity", () => {
		const request: ChatRequest = {
			message: "Build the project",
			model: exactGrokKey.model_id,
			model_key: exactGrokKey,
			allowed_tools: ["read", "grep"],
		};

		expect(request.model_key).toEqual(exactGrokKey);
		expect(request.allowed_tools).toEqual(["read", "grep"]);
	});
});

describe("MitsuroClient schedules", () => {
	it("routes schedule CRUD and lifecycle mutations to /api/schedules", async () => {
		const requests: Array<{ url: string; method?: string; body?: unknown }> = [];
		const sampleSchedule = {
			id: "sched-1",
			title: "Morning check",
			prompt: "Run git status",
			recurrence: { kind: "daily", start_date: "2026-01-01", time: "09:00:00" },
			timezone: "UTC",
			dst_policy: { gap: "shift_forward", fold: "first" },
			status: "enabled",
			created_at: "2026-01-01T00:00:00Z",
			updated_at: "2026-01-01T00:00:00Z",
		};
		const client = new MitsuroClient({
			baseUrl: "http://mitsuro.test",
			fetchImpl: (async (input, init) => {
				const url = String(input);
				requests.push({
					url,
					method: init?.method,
					body: init?.body ? JSON.parse(String(init.body)) : undefined,
				});
				if (url.endsWith("/schedules") && !init?.method) {
					return Response.json({ schedules: [sampleSchedule] });
				}
				if (url.endsWith("/run")) {
					return Response.json({ schedule: sampleSchedule, session_id: "sess-1" });
				}
				if (init?.method === "DELETE") {
					return new Response(null, { status: 204 });
				}
				return Response.json(sampleSchedule);
			}) as typeof fetch,
		});

		const list = await client.listSchedules();
		expect(list.schedules).toHaveLength(1);
		await client.createSchedule({
			title: "Morning check",
			prompt: "Run git status",
			recurrence: { kind: "daily", start_date: "2026-01-01", time: "09:00:00" },
		});
		await client.pauseSchedule("sched-1");
		await client.resumeSchedule("sched-1");
		const run = await client.runScheduleNow("sched-1");
		expect(run.session_id).toBe("sess-1");
		await client.deleteSchedule("sched-1");

		expect(requests.map(({ url }) => new URL(url).pathname)).toEqual([
			"/api/schedules",
			"/api/schedules",
			"/api/schedules/sched-1/pause",
			"/api/schedules/sched-1/resume",
			"/api/schedules/sched-1/run",
			"/api/schedules/sched-1",
		]);
	});

	it("calls model refresh, projects, thread search, queue, tasks, tree, and waits endpoints", async () => {
		const calls: string[] = [];
		const client = new MitsuroClient({
			baseUrl: "http://mitsuro.test",
			fetchImpl: (async (input, init) => {
				const url = new URL(String(input));
				const method = init?.method ?? "GET";
				calls.push(`${method} ${url.pathname}${url.search}`);
				if (url.pathname.endsWith("/control") && method === "GET") {
					return Response.json({ error: "Not required" }, { status: 409 });
				}
				if (method === "DELETE") {
					return new Response(null, { status: 204 });
				}
				return Response.json({ ok: true, models: [], default_model: null, projects: [], hits: [], items: [], tasks: [], waits: [], nodes: [], active_branch_ids: [], leaf_ids: [] });
			}) as typeof fetch,
		});

		await client.refreshModels();
		await client.listProjects();
		await client.createProject({ name: "Mitsuro", root_path: "/repo" });
		await client.searchThreads("compaction", { projectId: "proj-1", limit: 10 });
		await client.listQueuedInputs("sess-1", { activeOnly: true });
		await client.enqueueSessionInput("sess-1", { content: "follow up" });
		await client.cancelQueuedInput("sess-1", "q-1");
		await client.listThreadTasks("sess-1");
		await client.createThreadTask("sess-1", { title: "Verify mobile" });
		await client.getSessionTree("sess-1");
		await client.switchSessionBranch("sess-1", { target_message_id: 42 });
		await client.listSessionWaits("sess-1", { pendingOnly: true });
		await client.createSessionWait("sess-1", { kind: "timer", wake_at: "2026-12-01T00:00:00Z" });
		await client.fireSessionWait("sess-1", "w-1", { reason: "manual" });
		await client.cancelSessionWait("sess-1", "w-1");

		expect(calls.filter((call) => !call.includes("/control"))).toEqual([
			"POST /api/models/refresh",
			"GET /api/projects",
			"POST /api/projects",
			"GET /api/threads/search?q=compaction&project_id=proj-1&limit=10",
			"GET /api/sessions/sess-1/queue?active_only=true",
			"POST /api/sessions/sess-1/queue",
			"DELETE /api/sessions/sess-1/queue/q-1",
			"GET /api/sessions/sess-1/tasks",
			"POST /api/sessions/sess-1/tasks",
			"GET /api/sessions/sess-1/tree",
			"POST /api/sessions/sess-1/tree/switch",
			"GET /api/sessions/sess-1/waits?pending_only=true",
			"POST /api/sessions/sess-1/waits",
			"POST /api/sessions/sess-1/waits/w-1/fire",
			"DELETE /api/sessions/sess-1/waits/w-1",
		]);
	});
});

describe("MitsuroClient bootstrapAuth token verification", () => {
	it("verifies bearer token against /api/server/access and rejects 401/403", async () => {
		const validClient = new MitsuroClient({
			baseUrl: "https://honey.ts.net:8443",
			token: "mitsuro_remote_valid",
			fetchImpl: async (input, init) => {
				const url = new URL(String(input));
				const auth = new Headers(init?.headers).get("Authorization");
				if (url.pathname === "/api/server/access" && auth === "Bearer mitsuro_remote_valid") {
					return Response.json({ remote_access_enabled: true });
				}
				return new Response("Unauthorized", { status: 401 });
			},
		});
		expect(await validClient.bootstrapAuth()).toBe(true);

		const badClient = new MitsuroClient({
			baseUrl: "https://honey.ts.net:8443",
			token: "stale_paired_device_token",
			fetchImpl: async () => new Response("Unauthorized", { status: 401 }),
		});
		expect(await badClient.bootstrapAuth()).toBe(false);

		const disabledClient = new MitsuroClient({
			baseUrl: "https://honey.ts.net:8443",
			token: "mitsuro_remote_valid",
			fetchImpl: async () => new Response("Forbidden", { status: 403 }),
		});
		expect(await disabledClient.bootstrapAuth()).toBe(false);
	});

	it("falls back to /api/sessions?limit=1 when /api/server/access returns 404", async () => {
		const paths: string[] = [];
		const client = new MitsuroClient({
			baseUrl: "https://honey.ts.net:8443",
			token: "mitsuro_remote_valid",
			fetchImpl: async (input) => {
				const url = new URL(String(input));
				paths.push(`${url.pathname}${url.search}`);
				if (url.pathname === "/api/server/access") {
					return new Response("Not Found", { status: 404 });
				}
				return Response.json([]);
			},
		});
		expect(await client.bootstrapAuth()).toBe(true);
		expect(paths).toEqual(["/api/server/access", "/api/sessions?limit=1"]);
	});

	it("builds authenticated file preview sources without leaking tokens in query strings", () => {
		const authed = new MitsuroClient({
			baseUrl: "https://honey.ts.net:8443/",
			token: "mitsuro_device_secret",
		});
		const source = authed.getFilePreviewSource("/mnt/data/Work/lantern-leap/gameplay-preview.gif");
		expect(source.uri).toBe(
			"https://honey.ts.net:8443/api/files/preview?path=%2Fmnt%2Fdata%2FWork%2Flantern-leap%2Fgameplay-preview.gif",
		);
		expect(source.uri).not.toContain("mitsuro_device_secret");
		expect(source.headers).toEqual({
			Authorization: "Bearer mitsuro_device_secret",
		});

		const local = new MitsuroClient({
			baseUrl: "http://127.0.0.1:3000",
		});
		const localSource = local.getFilePreviewSource("shots/demo.png");
		expect(localSource.uri).toBe(
			"http://127.0.0.1:3000/api/files/preview?path=shots%2Fdemo.png",
		);
		expect(localSource.headers).toBeUndefined();
	});
});
