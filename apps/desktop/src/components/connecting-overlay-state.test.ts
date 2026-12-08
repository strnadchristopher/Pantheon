import assert from 'node:assert/strict'
import { test } from 'vitest'

import { ConnectingOverlayPhase, transitionConnectingOverlay } from './connecting-overlay-state'

test('connecting overlay exits normally, skips animation, and can replay or reopen', () => {
  const { Live, TextOut, OverlayOut, Gone } = ConnectingOverlayPhase
  const legal: Record<ConnectingOverlayPhase, readonly ConnectingOverlayPhase[]> = {
    [Live]: [TextOut, Gone],
    [TextOut]: [OverlayOut, Live],
    [OverlayOut]: [Gone, Live],
    [Gone]: [Live]
  }
  for (const current of Object.values(ConnectingOverlayPhase)) {
    for (const target of Object.values(ConnectingOverlayPhase)) {
      if (legal[current].includes(target)) {
        assert.equal(transitionConnectingOverlay(current, target), target)
      } else {
        assert.throws(() => transitionConnectingOverlay(current, target), new RegExp(`${current} -> ${target}`))
      }
    }
  }
})
