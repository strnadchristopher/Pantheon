import assert from 'node:assert/strict'
import { test } from 'vitest'

import { suggestedHighlight, transitionComposerHighlight } from './composer-highlight-state'

test('hover and list resize preserve whether the keyboard selected a suggestion', () => {
  const hovered = transitionComposerHighlight(suggestedHighlight, { kind: 'hover', index: 3 })
  assert.deepEqual(hovered, { kind: 'suggested', index: 3 })
  assert.deepEqual(transitionComposerHighlight(hovered, { kind: 'resize', length: 2 }), { kind: 'suggested', index: 1 })
  assert.equal(transitionComposerHighlight(hovered, { kind: 'reset' }), suggestedHighlight)

  const selected = transitionComposerHighlight(hovered, { kind: 'move', delta: 1, length: 4 })
  assert.deepEqual(selected, { kind: 'selected', index: 0 })
  assert.deepEqual(transitionComposerHighlight(selected, { kind: 'move', delta: -1, length: 4 }), { kind: 'selected', index: 3 })
  assert.deepEqual(transitionComposerHighlight(selected, { kind: 'hover', index: 2 }), { kind: 'selected', index: 2 })
  assert.deepEqual(transitionComposerHighlight(selected, { kind: 'resize', length: 0 }), { kind: 'selected', index: 0 })
  assert.equal(transitionComposerHighlight(selected, { kind: 'reset' }), suggestedHighlight)
  assert.throws(() => transitionComposerHighlight(selected, { kind: 'move', delta: -1, length: 0 }), /empty list/)
})
