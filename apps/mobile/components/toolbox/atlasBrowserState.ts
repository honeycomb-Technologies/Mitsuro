import type { BrowserControlLease, BrowserSession } from '@mitsuro/api';

export const DEFAULT_BROWSER_LEASE_TTL_MS = 15_000;
export const BROWSER_LEASE_SAFETY_MARGIN_MS = 2_000;

export interface BrowserEmptyState {
  kind: 'loading' | 'error' | 'unavailable' | 'empty';
  message: string;
  canRetry: boolean;
  actionLabel?: string;
}

export function isSessionRunnable(session: BrowserSession | null | undefined): boolean {
  return Boolean(session && session.status !== 'error' && session.status !== 'stopped');
}

/**
 * A surface may automatically claim an interactive tab only when the tab is
 * runnable and either unclaimed or still carrying this same app instance's
 * client id (for example right after closing and reopening the workbench).
 * Tabs controlled by another client stay honestly in Observer mode until the
 * user explicitly chooses Take control.
 */
export function canAutoClaimBrowserControl(
  session: BrowserSession | null | undefined,
  clientId: string,
): boolean {
  if (!session || !isSessionRunnable(session)) return false;
  return !session.controller || session.controller.client_id === clientId;
}

/**
 * Drop any cached lease whose session disappeared, whose server lease expired
 * (`!session.controller`), or whose active controller belongs to another client.
 */
export function shouldPruneControlLease(
  session: BrowserSession | undefined,
  lease: BrowserControlLease,
  clientId: string,
): boolean {
  if (!session || !session.controller) return true;
  if (lease.client_id !== clientId) return true;
  return session.controller.client_id !== clientId;
}

export function withControlLease(
  session: BrowserSession,
  lease: BrowserControlLease,
): BrowserSession {
  return {
    ...session,
    controllers: 1,
    controller: {
      client_id: lease.client_id,
      expires_at: lease.expires_at,
    },
  };
}

/**
 * Clock-skew-safe freshness check based on the local monotonic arrival time of
 * the latest lease grant or controller heartbeat.
 */
export function isLocalLeaseStale(
  renewedAtMs: number | undefined,
  nowMs: number,
  leaseTtlMs = DEFAULT_BROWSER_LEASE_TTL_MS,
  safetyMarginMs = BROWSER_LEASE_SAFETY_MARGIN_MS,
): boolean {
  if (renewedAtMs === undefined) return true;
  const effectiveWindowMs = Math.max(1_000, leaseTtlMs - safetyMarginMs);
  return nowMs - renewedAtMs >= effectiveWindowMs;
}

export function resolveBrowserEmptyState(input: {
  hasClient: boolean;
  loaded: boolean;
  available: boolean;
  bootstrapping: boolean;
  selectedError: string | null;
  error: string | null;
}): BrowserEmptyState {
  if (!input.hasClient) {
    return {
      kind: 'unavailable',
      message: 'Connect to Honey to open Browser.',
      canRetry: false,
    };
  }
  if (!input.loaded) {
    return {
      kind: 'loading',
      message: 'Connecting to Browser…',
      canRetry: false,
    };
  }
  const failure = input.selectedError ?? input.error;
  if (failure) {
    return {
      kind: 'error',
      message: failure,
      canRetry: true,
      actionLabel: 'Retry',
    };
  }
  if (!input.available) {
    return {
      kind: 'unavailable',
      message: 'Browser is unavailable.',
      canRetry: true,
      actionLabel: 'Retry',
    };
  }
  if (input.bootstrapping) {
    return {
      kind: 'loading',
      message: 'Starting Browser…',
      canRetry: false,
    };
  }
  return {
    kind: 'empty',
    message: 'No browser tabs open.',
    canRetry: true,
    actionLabel: 'Open Browser',
  };
}
