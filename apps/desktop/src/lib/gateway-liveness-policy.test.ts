import { describe, expect, it } from 'vitest'

import { LIVENESS_PROBE_FAILURE_STREAK, probeGatewayLiveness, shouldCloseAfterLivenessFailure } from './gateway-liveness-policy'

describe('shouldCloseAfterLivenessFailure', () => {
  it('gives a stalled idle gateway one bounded retry', () => {
    expect(shouldCloseAfterLivenessFailure(1)).toBe(false)
    expect(shouldCloseAfterLivenessFailure(LIVENESS_PROBE_FAILURE_STREAK)).toBe(true)
  })
})

describe('probeGatewayLiveness', () => {
  // The backend answers `gateway.ping` on its socket reader; every other RPC, `ping` included,
  // waits behind the connection's serial control lane. A probe stuck behind a slow control RPC
  // closed a healthy socket (#145737). The reader fast path itself is pinned by
  // tests/tui_gateway/test_tui_gateway_ws.py::test_ws_ping_is_answered_while_an_earlier_rpc_blocks_dispatch.
  it('sends the reader-answered gateway.ping, never a method queued behind control RPCs', async () => {
    const gateway = {
      request: (method: string) =>
        method === 'gateway.ping' ? Promise.resolve({ ok: true }) : new Promise<unknown>(() => undefined)
    }

    await expect(probeGatewayLiveness(gateway)).resolves.toEqual({ ok: true })
  })
})
