import {
  canonicalNotificationAction,
  canonicalNotificationData,
  connectionFromInjectedGlobals,
  HIVE_NOTIFICATION_ACTION,
  parseConnectionLaunchUrl,
} from "../platform/identity-compatibility";
import {
  deleteConnectionCredentials,
  honorPendingConnectionLogout,
  IDENTITY_STORAGE_KEYS,
  readConnectionCredentials,
  readMigratedAsyncValue,
  readMigratedSyncValue,
  writeConnectionCredentials,
} from "../platform/identity-storage";

declare const Deno: {
  test(name: string, fn: () => void | Promise<void>): void;
  readTextFile(path: string): Promise<string>;
};

function assert(condition: unknown, message: string): asserts condition {
  if (!condition) throw new Error(message);
}

class AsyncStorageFixture {
  readonly values = new Map<string, string>();
  failKey: string | null = null;
  readonly failDeleteKeys = new Set<string>();
  readonly deleteAttempts: string[] = [];

  async getItem(key: string): Promise<string | null> {
    return this.values.get(key) ?? null;
  }

  async setItem(key: string, value: string): Promise<void> {
    if (this.failKey === key) {
      throw new Error("write failed");
    }
    this.values.set(key, value);
  }

  async removeItem(key: string): Promise<void> {
    this.deleteAttempts.push(key);
    if (this.failDeleteKeys.has(key)) {
      throw new Error("delete failed");
    }
    this.values.delete(key);
  }
}

class SyncStorageFixture {
  readonly values = new Map<string, string>();
  getItem(key: string): string | null {
    return this.values.get(key) ?? null;
  }
  setItem(key: string, value: string): void {
    this.values.set(key, value);
  }
  removeItem(key: string): void {
    this.values.delete(key);
  }
}

Deno.test("persisted identity migration writes canonical and retains prior state", async () => {
  const storage = new AsyncStorageFixture();
  const key = IDENTITY_STORAGE_KEYS.serverUrl;
  storage.values.set(key.legacy[0], "https://old.example");

  assert(
    await readMigratedAsyncValue(storage, key) === "https://old.example",
    "the prior value should remain readable",
  );
  assert(
    storage.values.get(key.canonical) === "https://old.example",
    "the prior value should be copied to the canonical key",
  );
  assert(
    storage.values.get(key.legacy[0]) === "https://old.example",
    "the prior key must remain available to an older installed client",
  );

  const failed = new AsyncStorageFixture();
  failed.values.set(key.legacy[0], "https://recover.example");
  failed.failKey = IDENTITY_STORAGE_KEYS.serverUrl.canonical;
  let rejected = false;
  try {
    await readMigratedAsyncValue(failed, key);
  } catch {
    rejected = true;
  }
  assert(rejected, "a canonical write failure must surface");
  assert(
    failed.values.get(key.legacy[0]) === "https://recover.example",
    "a failed canonical write must not delete recoverable prior state",
  );
});

Deno.test("connection migration commits one pair and retains rollback keys", async () => {
  const storage = new AsyncStorageFixture();
  const oldUrlKey = IDENTITY_STORAGE_KEYS.serverUrl.legacy[0];
  const oldTokenKey = IDENTITY_STORAGE_KEYS.serverToken.legacy[0];
  storage.values.set(oldUrlKey, "https://old.example");
  storage.values.set(oldTokenKey, "old-token");

  const migrated = await readConnectionCredentials(storage);
  assert(
    migrated?.serverUrl === "https://old.example",
    "the complete old URL must migrate",
  );
  assert(
    migrated?.token === "old-token",
    "the matching old token must migrate",
  );
  assert(
    storage.values.has(IDENTITY_STORAGE_KEYS.serverConnection.canonical),
    "the pair must be committed in one canonical value",
  );
  assert(
    storage.values.get(oldUrlKey) === "https://old.example" &&
      storage.values.get(oldTokenKey) === "old-token",
    "the complete old pair must remain available for rollback",
  );
});

Deno.test("connection migration never combines split generations", async () => {
  const storage = new AsyncStorageFixture();
  storage.values.set(
    IDENTITY_STORAGE_KEYS.serverUrl.canonical,
    "https://partial-new.example",
  );
  storage.values.set(
    IDENTITY_STORAGE_KEYS.serverUrl.legacy[0],
    "https://complete-old.example",
  );
  storage.values.set(
    IDENTITY_STORAGE_KEYS.serverToken.legacy[0],
    "complete-old-token",
  );

  const migrated = await readConnectionCredentials(storage);
  assert(
    migrated?.serverUrl === "https://complete-old.example" &&
      migrated.token === "complete-old-token",
    "an incomplete canonical generation must not borrow a token from the old generation",
  );

  const failed = new AsyncStorageFixture();
  failed.values.set(
    IDENTITY_STORAGE_KEYS.serverUrl.legacy[0],
    "https://recover.example",
  );
  failed.values.set(
    IDENTITY_STORAGE_KEYS.serverToken.legacy[0],
    "recover-token",
  );
  failed.failKey = IDENTITY_STORAGE_KEYS.serverConnection.canonical;
  let rejected = false;
  try {
    await readConnectionCredentials(failed);
  } catch {
    rejected = true;
  }
  assert(rejected, "a failed atomic commit must surface");
  assert(
    failed.values.get(IDENTITY_STORAGE_KEYS.serverToken.legacy[0]) ===
      "recover-token",
    "a failed commit must leave the rollback pair intact",
  );
});

Deno.test("connection writes replace the committed pair with one operation", async () => {
  const storage = new AsyncStorageFixture();
  await writeConnectionCredentials(storage, {
    serverUrl: "https://new.example",
    token: "new-token",
  });
  const restored = await readConnectionCredentials(storage);
  assert(
    restored?.serverUrl === "https://new.example" &&
      restored.token === "new-token",
    "the committed pair must round-trip together",
  );
});

Deno.test("partial connection deletion stays observable and blocks restart reconnect", async () => {
  const storage = new AsyncStorageFixture();
  const committedKey = IDENTITY_STORAGE_KEYS.serverConnection.canonical;
  const logoutKey = IDENTITY_STORAGE_KEYS.serverLogoutIntent.canonical;
  await writeConnectionCredentials(storage, {
    serverUrl: "https://saved.example",
    token: "saved-token",
  });
  for (
    const key of [
      IDENTITY_STORAGE_KEYS.serverUrl.canonical,
      IDENTITY_STORAGE_KEYS.serverToken.canonical,
      ...IDENTITY_STORAGE_KEYS.serverUrl.legacy,
      ...IDENTITY_STORAGE_KEYS.serverToken.legacy,
    ]
  ) {
    storage.values.set(key, `transition:${key}`);
  }
  storage.failDeleteKeys.add(committedKey);

  let deletionError: Error | null = null;
  try {
    await deleteConnectionCredentials(storage);
  } catch (error) {
    deletionError = error instanceof Error ? error : new Error(String(error));
  }
  assert(
    deletionError?.message.includes("canonical connection data") === true,
    "an authoritative credential deletion failure must reject",
  );
  assert(
    storage.values.get(logoutKey) === "pending",
    "a failed deletion must retain its durable logout marker",
  );
  assert(
    storage.deleteAttempts.includes(committedKey) &&
      [
        IDENTITY_STORAGE_KEYS.serverUrl.canonical,
        IDENTITY_STORAGE_KEYS.serverToken.canonical,
        ...IDENTITY_STORAGE_KEYS.serverUrl.legacy,
        ...IDENTITY_STORAGE_KEYS.serverToken.legacy,
      ].every((key) => storage.deleteAttempts.includes(key)),
    "every canonical and compatibility key must be attempted after one failure",
  );
  assert(
    await readConnectionCredentials(storage) === null,
    "the next launch must honor durable Disconnect instead of reconnecting a surviving credential",
  );
});

Deno.test("successful Disconnect remains authoritative over injected startup credentials", async () => {
  const storage = new AsyncStorageFixture();
  const logoutKey = IDENTITY_STORAGE_KEYS.serverLogoutIntent.canonical;
  await writeConnectionCredentials(storage, {
    serverUrl: "https://saved.example",
    token: "saved-token",
  });

  await deleteConnectionCredentials(storage);
  assert(
    storage.values.get(logoutKey) === "pending",
    "successful credential deletion must retain logout intent for startup-only credential sources",
  );
  assert(
    await honorPendingConnectionLogout(storage),
    "desktop startup must observe explicit Disconnect before injected globals",
  );
  assert(
    await readConnectionCredentials(storage) === null,
    "repeated launch reads must remain disconnected",
  );

  await writeConnectionCredentials(storage, {
    serverUrl: "https://explicit.example",
    token: "explicit-token",
  });
  assert(
    !storage.values.has(logoutKey) &&
      (await readConnectionCredentials(storage))?.serverUrl ===
        "https://explicit.example",
    "only an explicit durable Connect may clear logout intent",
  );
});

Deno.test("Disconnect rejects when durable logout intent cannot be saved", async () => {
  const storage = new AsyncStorageFixture();
  const logoutKey = IDENTITY_STORAGE_KEYS.serverLogoutIntent.canonical;
  await writeConnectionCredentials(storage, {
    serverUrl: "https://saved.example",
    token: "saved-token",
  });
  storage.failKey = logoutKey;

  let rejected = false;
  try {
    await deleteConnectionCredentials(storage);
  } catch (error) {
    rejected = error instanceof Error &&
      error.message.includes("durable logout intent");
  }
  assert(
    rejected,
    "the UI must not report durable logout when injected startup suppression could not be stored",
  );
});

Deno.test("workspace migration prefers canonical and upgrades the old Hive slot", () => {
  const storage = new SyncStorageFixture();
  const key = IDENTITY_STORAGE_KEYS.workspaceHive;
  storage.values.set(key.legacy[0], "prior-hive-workspace");
  assert(
    readMigratedSyncValue(storage, key) === "prior-hive-workspace",
    "the old autonomous workspace should hydrate the Hive slot",
  );
  assert(
    storage.values.get(key.canonical) === "prior-hive-workspace",
    "Hive state must be canonicalized",
  );

  storage.values.set(key.canonical, "canonical-wins");
  storage.values.set(key.legacy[0], "must-not-overwrite");
  assert(
    readMigratedSyncValue(storage, key) === "canonical-wins",
    "canonical data must never be overwritten by an old key",
  );
});

Deno.test("canonical and transition launch URLs resolve to the same connection", () => {
  const canonical = parseConnectionLaunchUrl(
    "mitsuro://connect?url=https%3A%2F%2Fdevice.example&token=secret",
  );
  const legacy = parseConnectionLaunchUrl(
    "krusty://connect?url=https%3A%2F%2Fdevice.example&token=secret",
  );
  const legacyHash = parseConnectionLaunchUrl(
    "https://device.example/#krusty-remote-token=secret",
  );
  assert(
    canonical?.serverUrl === "https://device.example",
    "canonical scheme must parse",
  );
  assert(
    JSON.stringify(legacy) === JSON.stringify(canonical),
    "old scheme must map to canonical connection data",
  );
  assert(
    JSON.stringify(legacyHash) === JSON.stringify(canonical),
    "old hash token must remain readable",
  );
});

Deno.test("desktop globals support both shells without mixing generations", () => {
  const canonical = connectionFromInjectedGlobals({
    __MITSURO_SERVER_URL: "http://canonical.example",
    __MITSURO_SERVER_TOKEN: "canonical-token",
    __KRUSTY_SERVER_URL: "http://legacy.example",
    __KRUSTY_SERVER_TOKEN: "legacy-token",
  });
  assert(
    canonical?.serverUrl === "http://canonical.example",
    "canonical globals must win as a pair",
  );

  const legacy = connectionFromInjectedGlobals({
    __MITSURO_SERVER_URL: "http://incomplete.example",
    __KRUSTY_SERVER_URL: "http://legacy.example",
    __KRUSTY_SERVER_TOKEN: "legacy-token",
  });
  assert(
    legacy?.serverUrl === "http://legacy.example" &&
      legacy.token === "legacy-token",
    "an incomplete canonical pair must fall back to one complete old generation",
  );
});

Deno.test("old Hive push actions keep their session and open canonical Hive focus", () => {
  const action = canonicalNotificationAction("OPEN_MAKO");
  const data = canonicalNotificationData({
    type: "mako_update",
    focus: "mako",
    sessionId: "session-42",
  });
  assert(
    action === HIVE_NOTIFICATION_ACTION,
    "old action must normalize to OPEN_HIVE",
  );
  assert(data.type === "hive_update", "old payload type must normalize");
  assert(data.focus === "hive", "old focus must navigate to Hive");
  assert(
    data.sessionId === "session-42",
    "the target session must be preserved",
  );
});
