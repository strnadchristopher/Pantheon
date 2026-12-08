/**
 * Focus and network wake probe the socket independently of its heartbeat.
 * A missed reply can be caused by scheduling on either side of the socket,
 * including on an idle backend and at the exact boundary where a turn ends.
 * Confirm silence once before replacing the socket. Explicit TCP closes
 * still reconnect immediately and the independent heartbeat stays active.
 */
export const LIVENESS_PROBE_TIMEOUT_MS = 5_000
export const LIVENESS_PROBE_FAILURE_STREAK = 2
export const LIVENESS_REPROBE_DELAY_MS = 250

/** The socket reader answers this RPC without waiting for the serial control lane. */
export function probeGatewayLiveness(gateway: {
  request: (method: string, params: Record<string, unknown>, timeoutMs: number) => Promise<unknown>
}): Promise<unknown> {
  return gateway.request('gateway.ping', {}, LIVENESS_PROBE_TIMEOUT_MS)
}

export function shouldCloseAfterLivenessFailure(consecutiveFailures: number): boolean {
  return consecutiveFailures >= LIVENESS_PROBE_FAILURE_STREAK
}
