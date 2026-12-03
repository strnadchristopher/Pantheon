import { afterEach, describe, expect, it, vi } from 'vitest'
import { group, split } from './model'
import { $sessionMotion, installSessionMotion, flipTransform, sessionStructure } from './session-motion'

describe('session transitions', () => {
  it('maps the destination back to the currently painted rect, including interrupted motion', () => {
    expect(flipTransform({ x: 30, y: 20, width: 400, height: 600 }, { x: 430, y: 40, width: 800, height: 300 }))
      .toBe('translate(-400px, -20px) scale(0.5, 2)')
  })
  it('detects geometry changes but ignores focused tabs in a zone', () => {
    const a = group(['workspace'], { id: 'a' })
    const b = group(['session-tile:b'], { id: 'b' })
    const original = split('row', [a, b], [1, 1], 's')
    expect(sessionStructure(original)).not.toBe(sessionStructure(split('column', [a, b], [1, 1], 's')))
    expect(sessionStructure(original)).not.toBe(sessionStructure(split('row', [a, b], [3, 1], 's')))
    expect(sessionStructure(a)).toBe(sessionStructure({ ...a, active: 'workspace' }))
  })
})


const originalAnimate = HTMLElement.prototype.animate
afterEach(() => { HTMLElement.prototype.animate = originalAnimate; document.body.innerHTML = ''; $sessionMotion.set(false); vi.unstubAllGlobals() })
it('animates host frames once per batch, retargets, and makes exit snapshots inert', () => {
  let frame: FrameRequestCallback | undefined
  vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => { frame = callback; return 1 })
  vi.stubGlobal('cancelAnimationFrame', vi.fn())
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} })
  vi.stubGlobal('matchMedia', () => ({ matches: false, addEventListener() {}, removeEventListener() {} }))
  HTMLElement.prototype.animate = vi.fn(() => ({ cancel: vi.fn() } as unknown as Animation))
  const root = document.createElement('div')
  document.body.append(root)
  const element = document.createElement('div')
  element.dataset.treeGroup = 'a'
  root.append(element)
  let rect = { x: 0, y: 0, width: 800, height: 600 } as DOMRect
  element.getBoundingClientRect = () => rect
  const cancel = vi.fn()
  const animate = vi.fn((_frames: Keyframe[], _options: KeyframeAnimationOptions) => ({ cancel } as unknown as Animation))
  element.animate = animate
  let current = group(['workspace'], { id: 'a' }) as import('./model').LayoutNode
  let listener: (next: typeof current) => void = () => {}
  const store = { get: () => current, listen: (fn: typeof listener) => { listener = fn; return () => {} } }
  $sessionMotion.set(true)
  const dispose = installSessionMotion(root, store)
  current = split('row', [current, group(['session-tile:b'], { id: 'b' })], [1, 1], 'split')
  listener(current)
  rect = { x: 0, y: 0, width: 400, height: 600 } as DOMRect
  frame!(0)
  expect(animate).toHaveBeenCalledOnce()
  expect(animate.mock.calls[0]).toEqual([
    [{ transform: 'translate(0px, 0px) scale(2, 1)' }, { transform: 'none' }],
    { duration: 200, easing: 'cubic-bezier(0.2, 0, 0, 1)' }
  ])
  // The currently painted intermediate rect is the next FLIP's first sample.
  rect = { x: 20, y: 0, width: 500, height: 600 } as DOMRect
  current = group(['session-tile:b'], { id: 'b' })
  listener(current)
  const ghost = document.body.lastElementChild as HTMLElement
  expect(ghost).not.toBe(root)
  expect(ghost.inert).toBe(true)
  expect(ghost.style.pointerEvents).toBe('none')
  expect(cancel).toHaveBeenCalled()
  dispose()
})
