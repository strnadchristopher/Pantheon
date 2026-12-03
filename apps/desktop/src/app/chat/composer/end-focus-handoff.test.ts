import { afterEach, expect, it, vi } from 'vitest'

import { markActiveComposer, onComposerFocusRequest, requestComposerFocus } from './focus'
afterEach(() => vi.useRealTimers())
it('delivers a targeted caret handoff on mount once, and cancels it when the user focuses elsewhere', () => {
  vi.useFakeTimers()
  requestComposerFocus('tile:new', { caret: 'end' })
  vi.runAllTimers()
  const seen: string[] = []

  const off = onComposerFocusRequest(detail => {
    if (detail.target === 'tile:new') {
      seen.push(detail.caret!)
      detail.claimed = true
    }
  })

  off()
  onComposerFocusRequest(() => {
    throw new Error('handoff replayed')
  })()
  expect(seen).toEqual(['end'])
  requestComposerFocus('tile:late', { caret: 'end' })
  vi.runAllTimers()
  markActiveComposer('main')
  onComposerFocusRequest(() => {
    throw new Error('stale focus stolen')
  })()
})
