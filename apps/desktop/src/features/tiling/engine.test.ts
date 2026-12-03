import { describe, expect, it } from 'vitest'

import { LAYOUTS, nextPortrait, orientedArrangement, specRects } from './engine'

describe('tiling geometry contracts', () => {
  it('fits every layout and flip without overflowing portrait or landscape chat areas', () => {
    for (const area of [
      { w: 700, h: 1840 },
      { w: 1520, h: 980 }
    ]) {
      for (const layout of LAYOUTS) {
        for (const flipped of [false, true]) {
          const panes = ['workspace', ...Array.from({ length: 5 }, (_, i) => `session-tile:${i}`)]
          const spec = orientedArrangement(layout, panes, area, { portrait: area.h > area.w, flipped })
          const rects = [...specRects(spec, { ...area, x: 0, y: 0 }).values()]
          expect(rects).toHaveLength(6)
          expect(rects.every(r => r.w >= 319.5 && r.x + r.w <= area.w + 0.5 && r.y + r.h <= area.h + 0.5)).toBe(true)
        }
      }
    }
  })
  it('uses hysteresis across orientation changes instead of oscillating around square', () => {
    expect(nextPortrait(false, { width: 950, height: 1000 })).toBe(false)
    expect(nextPortrait(false, { width: 890, height: 1000 })).toBe(true)
    expect(nextPortrait(true, { width: 1050, height: 1000 })).toBe(true)
    expect(nextPortrait(true, { width: 1110, height: 1000 })).toBe(false)
    expect(nextPortrait(true, { width: 800, height: 1000 }, false)).toBe(false)
  })
})

it('detects an undersized chat after a same-orientation sidebar resize', async () => {
  const { needsFitting } = await import('./engine')

  const root = {
    type: 'split' as const,
    id: 'row',
    orientation: 'row' as const,
    weights: [1, 1],
    children: [
      { type: 'group' as const, id: 'a', panes: ['workspace'], active: 'workspace' },
      { type: 'group' as const, id: 'b', panes: ['session-tile:b'], active: 'session-tile:b' }
    ]
  }

  expect(needsFitting(root, { w: 700, h: 1800 })).toBe(false)
  expect(needsFitting(root, { w: 600, h: 1800 })).toBe(true)
})
