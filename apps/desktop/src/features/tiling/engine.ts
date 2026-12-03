// Layout algorithms adapted from Tiled Sessions 0.7.0 (MIT, Christopher Strnad).
import type { ChatArrangement, GroupNode, LayoutNode, Orientation } from '@/components/pane-shell/tree/model'

export const LAYOUTS = ['grid', 'master', 'dwindle', 'columns'] as const
export type TileLayout = (typeof LAYOUTS)[number]
export interface Area {
  w: number
  h: number
}
export interface Rect extends Area {
  x: number
  y: number
}
export interface Zone {
  groupId: string
  pane: string
}
export const isChat = (id: string): boolean => id === 'workspace' || id.startsWith('session-tile:')
export const clampRatio = (r: number): number => Math.round(Math.min(0.85, Math.max(0.15, r)) * 100) / 100
export const isLayout = (id: unknown): id is TileLayout => LAYOUTS.some(l => l === id)
const leaf = (pane: string): ChatArrangement => ({ pane })

const split = (orientation: Orientation, children: ChatArrangement[]): ChatArrangement =>
  children.length === 1 ? children[0] : { orientation, children }

export function chatZones(root: LayoutNode | null): Zone[] {
  if (!root) {
    return []
  }

  if (root.type === 'split') {
    return root.children.flatMap(chatZones)
  }

  const chats = root.panes.filter(isChat)

  return chats.length ? [{ groupId: root.id, pane: chats.includes(root.active) ? root.active : chats[0] }] : []
}

export function groups(root: LayoutNode | null): GroupNode[] {
  if (!root) {
    return []
  }

  return root.type === 'group' ? [root] : root.children.flatMap(groups)
}

export function reconcileOrder(order: string[], ids: string[], after?: string | null): string[] {
  const kept = order.filter(id => ids.includes(id))
  const fresh = ids.filter(id => !kept.includes(id))
  const at = after ? kept.indexOf(after) : -1

  return at < 0 ? [...kept, ...fresh] : [...kept.slice(0, at + 1), ...fresh, ...kept.slice(at + 1)]
}

export function gridDims(n: number, area: Area): { rows: number; cols: number } {
  let best = { rows: 1, cols: Math.max(1, n), cost: Infinity }

  for (let cols = 1; cols <= n; cols++) {
    const rows = Math.ceil(n / cols)
    const empty = rows * cols - n
    const cost = Math.abs(Math.log(area.w / cols / (area.h / rows))) + 0.35 * empty

    if (cost < best.cost - 1e-9) {
      best = { rows, cols, cost }
    }
  }

  return { rows: best.rows, cols: best.cols }
}

export function arrangement(layout: TileLayout, panes: string[], area: Area, masterRatio = 0.55): ChatArrangement {
  const leaves = panes.map(leaf)

  if (panes.length === 1) {
    return leaves[0]
  }

  if (layout === 'columns') {
    return split('row', leaves)
  }

  if (layout === 'master') {
    return {
      orientation: 'row',
      weights: [clampRatio(masterRatio), 1 - clampRatio(masterRatio)],
      children: [leaves[0], split('column', leaves.slice(1))]
    }
  }

  if (layout === 'dwindle') {
    const build = (i: number, rect: Area): ChatArrangement => {
      if (i === panes.length - 1) {
        return leaves[i]
      }

      const wide = rect.w >= rect.h

      return {
        orientation: wide ? 'row' : 'column',
        children: [leaves[i], build(i + 1, wide ? { w: rect.w / 2, h: rect.h } : { w: rect.w, h: rect.h / 2 })]
      }
    }

    return build(0, area)
  }

  const { cols } = gridDims(panes.length, area)
  const rows = []

  for (let i = 0; i < panes.length; i += cols) {
    rows.push(split('row', leaves.slice(i, i + cols)))
  }

  return split('column', rows)
}

export function transpose(spec: ChatArrangement): ChatArrangement {
  return 'pane' in spec
    ? spec
    : { ...spec, orientation: spec.orientation === 'row' ? 'column' : 'row', children: spec.children.map(transpose) }
}

export function specRects(spec: ChatArrangement, area: Rect, out = new Map<string, Rect>()): Map<string, Rect> {
  if ('pane' in spec) {
    out.set(spec.pane, area)

    return out
  }

  const weights = spec.weights ?? spec.children.map(() => 1)
  const sum = weights.reduce((a, b) => a + b, 0)
  let offset = 0
  spec.children.forEach((child, i) => {
    const share = weights[i] / sum

    const rect =
      spec.orientation === 'row'
        ? { ...area, x: area.x + area.w * offset, w: area.w * share }
        : { ...area, y: area.y + area.h * offset, h: area.h * share }

    specRects(child, rect, out)
    offset += share
  })

  return out
}

export function nextPortrait(portrait: boolean, size: { width: number; height: number }, follow = true): boolean {
  if (!follow || size.width <= 0 || size.height <= 0) {
    return false
  }

  return portrait ? size.width / size.height <= 1.1 : size.width / size.height < 0.9
}

function shortfall(spec: ChatArrangement, area: Area): number[] {
  const rects = [...specRects(spec, { ...area, x: 0, y: 0 }).values()]

  return [Math.max(0, ...rects.map(r => 320 - r.w)), Math.max(0, ...rects.map(r => 160 - r.h))]
}

/** Fit against the actual chat area, never the viewport or a guessed sidebar.
 * Width is the hard core constraint; height can crowd at high tile counts. */
export function orientedArrangement(
  layout: TileLayout,
  panes: string[],
  area: Area,
  { portrait = false, flipped = false, masterRatio = 0.55 } = {}
): ChatArrangement {
  const base = { w: Math.max(area.w, area.h), h: Math.min(area.w, area.h) }
  const canonical = arrangement(layout, panes, base, masterRatio)
  const turned = portrait !== flipped
  const want = turned ? transpose(canonical) : canonical
  const cols = Math.max(1, Math.min(panes.length, Math.floor(area.w / 320)))
  const rows = []

  for (let i = 0; i < panes.length; i += cols) {
    rows.push(split('row', panes.slice(i, i + cols).map(leaf)))
  }

  const candidates = [want]

  if (layout === 'master' && panes.length > 2) {
    const ratio = clampRatio(masterRatio)
    const slaveArea = turned ? { w: area.w, h: area.h * (1 - ratio) } : { w: area.w * (1 - ratio), h: area.h }
    candidates.push({
      orientation: turned ? 'column' : 'row',
      weights: [ratio, 1 - ratio],
      children: [leaf(panes[0]), orientedArrangement('grid', panes.slice(1), slaveArea)]
    })
  }

  candidates.push(split('column', rows), arrangement('grid', panes, area))

  return candidates.reduce((best, candidate) => {
    const a = shortfall(candidate, area),
      b = shortfall(best, area)

    return a[0] < b[0] - 0.5 || (Math.abs(a[0] - b[0]) < 0.5 && a[1] < b[1] - 0.5) ? candidate : best
  })
}

export function fullscreenArrangement(panes: string[], focused: string, area: Area): ChatArrangement {
  const others = panes.filter(p => p !== focused)

  if (!others.length) {
    return leaf(focused)
  }

  const cols = Math.max(1, Math.floor(area.w / 320))
  const rows = []

  for (let i = 0; i < others.length; i += cols) {
    rows.push(split('row', others.slice(i, i + cols).map(leaf)))
  }

  const strip = Math.min(area.h * 0.4, 36 * rows.length)

  return { orientation: 'column', weights: [area.h - strip, strip], children: [leaf(focused), split('column', rows)] }
}

export function treeRects(root: LayoutNode, area: Rect): Map<string, Rect> {
  const spec = (node: LayoutNode): ChatArrangement =>
    node.type === 'group'
      ? leaf(node.id)
      : { orientation: node.orientation, weights: node.weights, children: node.children.map(spec) }

  return specRects(spec(root), area)
}

export type Direction = 'left' | 'right' | 'up' | 'down'

export function neighbor(
  rects: Map<string, Rect>,
  from: string,
  direction: Direction,
  history: string[] = []
): string | null {
  const current = rects.get(from)

  if (!current) {
    return null
  }

  const candidates: Array<{ id: string; gap: number; span: number }> = []

  for (const [id, r] of rects) {
    if (id === from) {
      continue
    }

    const horizontal = direction === 'left' || direction === 'right'

    const span = horizontal
      ? Math.min(current.y + current.h, r.y + r.h) - Math.max(current.y, r.y)
      : Math.min(current.x + current.w, r.x + r.w) - Math.max(current.x, r.x)

    const gaps = {
      left: current.x - r.x - r.w,
      right: r.x - current.x - current.w,
      up: current.y - r.y - r.h,
      down: r.y - current.y - current.h
    }

    const gap = gaps[direction]

    if (gap >= -0.5 && span > 0.5) {
      candidates.push({ id, gap: Math.max(0, gap), span })
    }
  }

  const rank = (id: string) => { const index = history.indexOf(id);

 return index < 0 ? Number.MAX_SAFE_INTEGER : index }

  candidates.sort((a, b) => a.gap - b.gap || b.span - a.span || rank(a.id) - rank(b.id))

  return candidates[0]?.id ?? null
}

/** Project just chat geometry, retaining the user's sash weights. */
export function chatArrangement(root: LayoutNode | null): ChatArrangement | null {
  if (!root) {return null}

  if (root.type === 'group') {
    const pane = root.panes.includes(root.active) && isChat(root.active) ? root.active : root.panes.find(isChat)

    return pane ? { pane } : null
  }

  const entries = root.children
    .map((child, index) => ({ child: chatArrangement(child), weight: root.weights[index] }))
    .filter((entry): entry is { child: ChatArrangement; weight: number } => entry.child !== null)

  if (!entries.length) {return null}

  if (entries.length === 1) {return entries[0].child}

  return { orientation: root.orientation, children: entries.map(e => e.child), weights: entries.map(e => e.weight) }
}

export function needsFitting(root: LayoutNode | null, area: Area): boolean {
  const spec = chatArrangement(root)

  return Boolean(spec && [...specRects(spec, { ...area, x: 0, y: 0 }).values()].some(r => r.w < 319.5))
}
