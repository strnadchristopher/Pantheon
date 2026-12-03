import { $chatAreaSize } from '@/components/pane-shell/tree/session-motion'
import { $layoutTree } from '@/components/pane-shell/tree/store'
import { $focusedTreePaneId } from '@/store/session-focus'

import { chatZones, treeRects } from './engine'
import { $tilingSettings } from './preferences'

/** Click policy lives at the common session door, so core lists, palette and
 * references share focus-existing / open-beside semantics. Explicit main stays main. */
export function sessionTileDock(): { pane: string; pos: 'right' | 'bottom' | 'center' } {
  const tree = $layoutTree.get(),
    focused = $focusedTreePaneId.get()

  if (!tree) {
    return { pane: 'workspace', pos: 'right' }
  }

  const size = $chatAreaSize.get()
  const rects = treeRects(tree, { x: 0, y: 0, w: size.width || 960, h: size.height || 800 })
  const zones = chatZones(tree)

  if (zones.length >= $tilingSettings.get().max_tiles) {
    return { pane: zones.find(z => z.pane === focused)?.pane ?? zones[0]?.pane ?? 'workspace', pos: 'center' }
  }

  const target =
    ($tilingSettings.get().split_target === 'focused' && zones.find(z => z.pane === focused)) ||
    zones.reduce<(typeof zones)[number] | undefined>((best, z) => {
      const r = rects.get(z.groupId)!,
        old = best && rects.get(best.groupId)!

      return !old || r.w * r.h > old.w * old.h ? z : best
    }, undefined)

  const rect = target && rects.get(target.groupId)

  return { pane: target?.pane ?? 'workspace', pos: rect && rect.h > rect.w ? 'bottom' : 'right' }
}
