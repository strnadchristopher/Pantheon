import { atom } from 'nanostores'

import type { LayoutNode } from './model'

export interface ChatAreaSize { width: number; height: number }
export const $chatAreaSize = atom<ChatAreaSize>({ width: 0, height: 0 })
export const $sessionMotion = atom(false)
export const $sessionLayoutGesture = atom(false)

interface Frame { element: HTMLElement; rect: DOMRect; group: string }
const isChat = (id: string) => id === 'workspace' || id.startsWith('session-tile:')

function chatGroups(tree: LayoutNode | null, out = new Set<string>()): Set<string> {
  if (tree?.type === 'group') {
    if (!tree.minimized && tree.panes.some(isChat)) out.add(tree.id)
  } else tree?.children.forEach(child => chatGroups(child, out))
  return out
}

/** Focus changes are absent; sash geometry is gated by sessionLayoutGesture. */
export function sessionStructure(tree: LayoutNode | null): string {
  if (!tree) return ''
  if (tree.type === 'group') return `${tree.id}:${tree.minimized ? '-' : tree.panes.join(',')}`
  return `${tree.orientation}:${tree.weights.join(',')}(${tree.children.map(sessionStructure).join('|')})`
}

export function flipTransform(before: Pick<DOMRect, 'x' | 'y' | 'width' | 'height'>, after: Pick<DOMRect, 'x' | 'y' | 'width' | 'height'>): string {
  return `translate(${before.x - after.x}px, ${before.y - after.y}px) scale(${before.width / after.width}, ${before.height / after.height})`
}

/** DOM belongs to the host, never to the plugin. Read all old rects together,
 * commit once, then read all destinations before any animation writes. */
export function installSessionMotion(
  root: HTMLElement,
  tree: { get(): LayoutNode | null; listen(cb: (value: LayoutNode | null) => void): () => void }
): () => void {
  let previous = tree.get()
  let signature = sessionStructure(previous)
  let first: Map<string, Frame> | null = null
  let raf = 0
  let play = false
  const running = new Map<HTMLElement, Animation>()
  const ghosts = new Set<HTMLElement>()
  const reduced = window.matchMedia('(prefers-reduced-motion: reduce)')
  const enabled = () => $sessionMotion.get() && !reduced.matches && !$sessionLayoutGesture.get()
  const frames = (layout = tree.get()) => {
    const groups = chatGroups(layout)
    const result = new Map<string, Frame>()
    root.querySelectorAll<HTMLElement>('[data-tree-group]').forEach(element => {
      const group = element.dataset.treeGroup!
      const pane = element.dataset.paneHost
      if (!groups.has(group) || (pane && (!isChat(pane) || element.inert))) return
      const key = pane ? `pane:${pane}` : `zone:${group}`
      const rect = element.getBoundingClientRect()
      if (rect.width && rect.height) result.set(key, { element, rect, group })
    })
    return result
  }
  const cancel = (includeExits = true) => {
    running.forEach((animation, element) => {
      if (includeExits || !ghosts.has(element)) { animation.cancel(); running.delete(element) }
    })
    if (includeExits) { ghosts.forEach(ghost => ghost.remove()); ghosts.clear() }
  }
  const animate = (element: HTMLElement, keyframes: Keyframe[], exit = false) => {
    if (!element.animate) { if (exit) element.remove(); return }
    const animation = element.animate(keyframes, { duration: 200, easing: 'cubic-bezier(0.2, 0, 0, 1)' })
    running.set(element, animation)
    const finish = () => {
      if (running.get(element) === animation) running.delete(element)
      if (exit) { ghosts.delete(element); element.remove() }
    }
    animation.onfinish = finish
    animation.oncancel = finish
  }
  const publish = () => {
    // offset geometry excludes FLIP transforms and doesn't make the available
    // area oscillate for the duration of an animation.
    const positions: Array<{ x: number; y: number; width: number; height: number }> = []
    const groups = chatGroups(tree.get())
    root.querySelectorAll<HTMLElement>('[data-tree-group]:not([data-pane-host])').forEach(el => {
      if (!groups.has(el.dataset.treeGroup!)) return
      let x = 0, y = 0
      for (let n: HTMLElement | null = el; n; n = n.offsetParent as HTMLElement | null) { x += n.offsetLeft; y += n.offsetTop }
      positions.push({ x, y, width: el.offsetWidth, height: el.offsetHeight })
    })
    if (!positions.length) return
    let rootX = 0
    for (let n: HTMLElement | null = root; n; n = n.offsetParent as HTMLElement | null) rootX += n.offsetLeft
    // A minimum-width tile can overflow flexbox. Its painted width is not the
    // available chat area; cap at the viewport-side edge so fitting can heal it.
    const paintedRight = Math.max(...positions.map(p => p.x + p.width))
    const right = root.clientWidth > 0 ? Math.min(paintedRight, rootX + root.clientWidth) : paintedRight
    const width = right - Math.min(...positions.map(p => p.x))
    const height = Math.max(...positions.map(p => p.y + p.height)) - Math.min(...positions.map(p => p.y))
    const old = $chatAreaSize.get()
    if (width > 0 && height > 0 && (old.width !== width || old.height !== height)) $chatAreaSize.set({ width, height })
  }
  const observer = new ResizeObserver(publish)
  const observe = () => {
    observer.disconnect()
    observer.observe(root)
    root.querySelectorAll<HTMLElement>('[data-tree-group]:not([data-pane-host])').forEach(el => observer.observe(el))
    publish()
  }
  const off = tree.listen(next => {
    const nextSignature = sessionStructure(next)
    const oldTree = previous
    previous = next
    if (signature === nextSignature) return
    signature = nextSignature
    if (!first) {
      // Sample the currently painted rect, including an interrupted animation.
      play = enabled()
      first = play ? frames(oldTree) : new Map()
      cancel(false)
    }
    const keep = chatGroups(next)
    first.forEach((frame, key) => {
      if (keep.has(frame.group)) return
      const ghost = frame.element.cloneNode(true) as HTMLElement
      ghost.inert = true
      ghost.setAttribute('aria-hidden', 'true')
      ghost.removeAttribute('data-tree-group')
      ghost.querySelectorAll('[id]').forEach(el => el.removeAttribute('id'))
      Object.assign(ghost.style, { position: 'fixed', positionAnchor: 'none', left: `${frame.rect.x}px`, top: `${frame.rect.y}px`, width: `${frame.rect.width}px`, height: `${frame.rect.height}px`, margin: '0', pointerEvents: 'none', zIndex: '50', transformOrigin: 'center' })
      root.ownerDocument.body.append(ghost)
      ghosts.add(ghost)
      first!.delete(key)
      animate(ghost, [{ transform: 'scale(1)', opacity: 1 }, { transform: 'scale(0.86)', opacity: 0 }], true)
    })
    if (raf) return
    raf = requestAnimationFrame(() => {
      raf = 0
      const before = first!
      first = null
      const after = frames()
      observe()
      if (!play || !enabled()) return
      after.forEach((frame, key) => {
        const old = before.get(key)
        frame.element.style.transformOrigin = '0 0'
        if (old) {
          const transform = flipTransform(old.rect, frame.rect)
          if (transform !== 'translate(0px, 0px) scale(1, 1)') animate(frame.element, [{ transform }, { transform: 'none' }])
        } else {
          // Grow from the edge nearest the former docking neighbour.
          const nearest = [...before.values()].sort((a, b) => Math.hypot(a.rect.x - frame.rect.x, a.rect.y - frame.rect.y) - Math.hypot(b.rect.x - frame.rect.x, b.rect.y - frame.rect.y))[0]
          const dx = nearest ? Math.sign(nearest.rect.x - frame.rect.x) * 24 : 0
          const dy = nearest ? Math.sign(nearest.rect.y - frame.rect.y) * 24 : 0
          animate(frame.element, [{ transform: `translate(${dx}px, ${dy}px) scale(0.92)`, opacity: 0 }, { transform: 'none', opacity: 1 }])
        }
      })
    })
  })
  const stopMotion = () => { if (!enabled()) cancel() }
  const offSetting = $sessionMotion.listen(stopMotion)
  const offGesture = $sessionLayoutGesture.listen(stopMotion)
  reduced.addEventListener('change', stopMotion)
  observe()
  return () => {
    off(); offSetting(); offGesture(); observer.disconnect(); cancelAnimationFrame(raf); cancel()
    reduced.removeEventListener('change', stopMotion)
  }
}
