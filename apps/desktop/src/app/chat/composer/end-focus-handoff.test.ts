import { afterEach, expect, it, vi } from 'vitest'

import { $floatingComposerOwner } from './floating-state'
import { markActiveComposer, onComposerFocusRequest, requestComposerFocus } from './focus'
afterEach(() => { vi.useRealTimers(); $floatingComposerOwner.set(null) })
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

it('delivers an explicit target when tiling changes the floating owner before the next tick', () => {
  vi.useFakeTimers()
  $floatingComposerOwner.set({ id: 'old', groupId: 'old-group', target: 'main' })
  const seen: string[] = []
  const off = onComposerFocusRequest(detail => { seen.push(detail.target); detail.claimed = true })
  requestComposerFocus('tile:new', { caret: 'end' })
  $floatingComposerOwner.set({ id: 'new', groupId: 'new-group', target: 'tile:new' })
  vi.runAllTimers()
  expect(seen).toEqual(['tile:new'])
  off()
})
