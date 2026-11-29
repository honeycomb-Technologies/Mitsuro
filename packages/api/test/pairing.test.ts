import { describe, expect, test } from "bun:test";
import {
  authorizeDeviceStream,
  MitsuroClient,
  MitsuroSyncClient,
  pairingLink,
  pairingOrigin,
  pairingRequest,
  parsePairingLink,
} from "../src";

describe("device pairing helpers and client integration", () => {
  test("pairingLink and parsePairingLink round-trip one-use QR URI", () => {
    const secret = `mitsuro_pair_${"a".repeat(64)}`;
    const link = pairingLink({
      id: "inv-1",
      origin: "https://honey-1.taila8563f.ts.net:8443",
      secret,
      expires_at: 9_999_999_999,
    });
    expect(link).toStartWith("mitsuro://pair#");
    const parsed = parsePairingLink(link);
    expect(parsed.origin).toBe("https://honey-1.taila8563f.ts.net:8443");
    expect(parsed.secret).toBe(secret);
    expect(() => pairingOrigin("http://example.com")).toThrow();
    expect(pairingOrigin("http://127.0.0.1:3000")).toBe("http://127.0.0.1:3000");
  });

  test("device client probes /api/device-session and mints stream tickets for /ws/sync", async () => {
    const deviceToken = `mitsuro_device_${"b".repeat(64)}`;
    const streamTicket = `mitsuro_stream_${"c".repeat(64)}`;
    const seen: Array<{ url: string; method: string; auth: string | null; body?: string }> = [];

    const client = new MitsuroClient({
      baseUrl: "https://honey-1.taila8563f.ts.net:8443",
      token: deviceToken,
      fetchImpl: (async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        const headers = new Headers(init?.headers);
        seen.push({
          url,
          method: init?.method ?? "GET",
          auth: headers.get("Authorization"),
          body: typeof init?.body === "string" ? init.body : undefined,
        });
        expect(init?.redirect).toBe("error");
        expect(init?.credentials).toBe("omit");
        if (url.endsWith("/api/stream-ticket")) {
          return new Response(JSON.stringify({ ticket: streamTicket, expires_in: 30 }), {
            status: 200,
            headers: { "Content-Type": "application/json" },
          });
        }
        return new Response(JSON.stringify({ ok: true }), { status: 200 });
      }) as typeof fetch,
    });

    // Synchronous URL never leaks device credential.
    expect(client.getSyncWebSocketUrl()).toBe("wss://honey-1.taila8563f.ts.net:8443/ws/sync");
    expect(client.getSyncWebSocketUrl()).not.toContain("mitsuro_device_");

    // bootstrapAuth probes /api/device-session, NOT owner-only /api/server/access.
    expect(await client.bootstrapAuth()).toBe(true);
    expect(seen[0]?.url).toBe("https://honey-1.taila8563f.ts.net:8443/api/device-session");

    // resolveSyncWebSocketUrl mints a path-bound 30s stream ticket for /ws/sync.
    const wsUrl = await client.resolveSyncWebSocketUrl();
    expect(wsUrl).toBe(`wss://honey-1.taila8563f.ts.net:8443/ws/sync?token=${streamTicket}`);
    expect(seen[1]?.url).toBe("https://honey-1.taila8563f.ts.net:8443/api/stream-ticket");
    expect(seen[1]?.body).toBe(JSON.stringify({ path: "/ws/sync" }));
  });

  test("MitsuroSyncClient awaits async ticket URLs before opening WebSocket", async () => {
    const openedUrls: string[] = [];
    const OriginalWS = globalThis.WebSocket;
    class MockWebSocket {
      readyState = 1;
      onopen: (() => void) | null = null;
      onmessage: ((e: { data: string }) => void) | null = null;
      onerror: (() => void) | null = null;
      onclose: (() => void) | null = null;
      constructor(url: string) {
        openedUrls.push(url);
      }
      send(_data: string) {}
      close() {
        this.readyState = 3;
      }
    }
    (globalThis as unknown as { WebSocket: unknown }).WebSocket = MockWebSocket;
    try {
      const sync = new MitsuroSyncClient({
        getUrl: async () => "wss://honey-1.example.ts.net:8443/ws/sync?token=mitsuro_stream_ticket",
        clientId: "test-client",
        surface: "android",
        onMessage: () => {},
      });
      sync.connect();
      await Promise.resolve();
      await Promise.resolve();
      expect(openedUrls).toEqual([
        "wss://honey-1.example.ts.net:8443/ws/sync?token=mitsuro_stream_ticket",
      ]);
      sync.disconnect();
    } finally {
      (globalThis as unknown as { WebSocket: unknown }).WebSocket = OriginalWS;
    }
  });

  test("pairingRequest and authorizeDeviceStream enforce strict fetch flags", async () => {
    const calls: Array<{ url: string; init: RequestInit }> = [];
    const fakeFetch = (async (input: RequestInfo | URL, init: RequestInit = {}) => {
      const url = String(input);
      calls.push({ url, init });
      if (url.endsWith("/api/stream-ticket")) {
        return new Response(
          JSON.stringify({ ticket: `mitsuro_stream_${"d".repeat(64)}`, expires_in: 30 }),
          { status: 200 },
        );
      }
      return new Response(
        JSON.stringify({
          credential: `mitsuro_device_${"e".repeat(64)}`,
          comparison_code: "AB12-CD34",
          expires_at: 9_999_999_999,
        }),
        { status: 200 },
      );
    }) as typeof fetch;

    const claim = await pairingRequest(
      "https://honey-1.example.ts.net:8443",
      "claim",
      new AbortController().signal,
      { secret: `mitsuro_pair_${"a".repeat(64)}`, name: "Fold" },
      fakeFetch,
    );
    expect(claim).toBeTruthy();
    expect(calls[0]?.init.redirect).toBe("error");
    expect(calls[0]?.init.credentials).toBe("omit");

    const ws = await authorizeDeviceStream(
      "wss://honey-1.example.ts.net:8443/ws/terminal",
      `mitsuro_device_${"e".repeat(64)}`,
      undefined,
      fakeFetch,
    );
    expect(ws).toContain("token=mitsuro_stream_");
    expect(ws).not.toContain("mitsuro_device_");
  });
});
