import { requestComposerFocus } from '@/app/chat/composer/focus'
import { openSession } from '@/app/open-session'
import { findGroupOfPane } from '@/components/pane-shell/tree/model'
import { $chatAreaSize, $sessionLayoutGesture, $sessionMotion } from '@/components/pane-shell/tree/session-motion'
import {
  $activeTreeGroup,
  $layoutTree,
  arrangeTreeChat,
  closeTabPane,
  dismissTreePane,
  revealTreePane,
  swapTreePanes
} from '@/components/pane-shell/tree/store'
import { readKey } from '@/lib/storage'
import { $sidebarOpen } from '@/store/layout'
import { requestRoute } from '@/store/recovery-requests'
import { $selectedStoredSessionId } from '@/store/session'
import { $focusedTreePaneId } from '@/store/session-focus'
import type { SessionProfileRoute } from '@/store/session-request-router'
import { focusOpenSession, sessionTileOwnerRoute } from '@/store/session-states'

import { installTilingActions } from './actions'
import {
  chatZones,
  clampRatio,
  type Direction,
  fullscreenArrangement,
  isChat,
  needsFitting,
  neighbor,
  nextPortrait,
  orientedArrangement,
  reconcileOrder,
  type TileLayout,
  treeRects
} from './engine'
import { $createTilingChat, $newTilingChat } from './new-chat'
import {
  $fullscreen,
  $tilingSettings,
  loadTilingPreferences,
  persistFullscreen,
  setTilingSettings
} from './preferences'

let order: string[] = []
let history: string[] = []
let portrait = false
let insertAfter: string | null = null

const area = () => {
  const size = $chatAreaSize.get()

  return { w: Math.max(320, size.width), h: Math.max(160, size.height) }
}

const orderedZones = () => {
  const zones = chatZones($layoutTree.get())
  order = reconcileOrder(
    order,
    zones.map(z => z.groupId),
    insertAfter
  )
  insertAfter = null

  return order.map(id => zones.find(z => z.groupId === id)!)
}

const focusedGroup = () => {
  const tree = $layoutTree.get(),
    pane = $focusedTreePaneId.get()

  return tree && pane ? (findGroupOfPane(tree, pane)?.id ?? null) : null
}

export function orderWorkspaceSessions(sessions: string[]): void {
  const tree = $layoutTree.get(),
    main = $selectedStoredSessionId.get()

  if (!tree) {return}

  const ids = sessions
    .map(id => findGroupOfPane(tree, id === main ? 'workspace' : `session-tile:${id}`)?.id)
    .filter((id): id is string => Boolean(id))

  order = reconcileOrder(
    ids,
    chatZones(tree).map(z => z.groupId)
  )
}

export function retile(): void {
  $fullscreen.set(null)
  const zones = orderedZones()

  if (zones.length < 2) {
    return
  }

  const s = $tilingSettings.get()
  arrangeTreeChat(
    orientedArrangement(
      s.layout,
      zones.map(z => z.pane),
      area(),
      { portrait, flipped: s.flipped, masterRatio: s.master_ratio }
    ),
    isChat
  )
}

export function setLayout(layout: TileLayout): void {
  setTilingSettings({ layout })
  retile()
}

export function flipLayout(): void {
  setTilingSettings({ flipped: !$tilingSettings.get().flipped })
  retile()
}

export function equalize(): void {
  setTilingSettings({ master_ratio: $tilingSettings.get().master_preset })
  retile()
}

export function cycleLayout(): void {
  const s = $tilingSettings.get(),
    enabled = s.layouts_enabled

  setLayout(enabled[(enabled.indexOf(s.layout) + 1) % enabled.length])
}

function fullscreen(group: string): void {
  const zones = orderedZones(),
    selected = zones.find(z => z.groupId === group)

  if (!selected || zones.length < 2) {
    return
  }

  $fullscreen.set(group)
  arrangeTreeChat(
    fullscreenArrangement(
      zones.map(z => z.pane),
      selected.pane,
      area()
    ),
    isChat
  )
}

export function toggleFullscreen(): void {
  const group = focusedGroup()

  if ($fullscreen.get()) {
    retile()
  } else if (group) {
    fullscreen(group)
  }
}

export function promoteFocused(): void {
  const group = focusedGroup()

  if (!group) {
    return
  }

  orderedZones()
  order = [group, ...order.filter(id => id !== group)]
  retile()
}

export function focusPane(pane: string): void {
  const stored = pane === 'workspace' ? $selectedStoredSessionId.get() : pane.slice('session-tile:'.length)

  if (!stored) {
    return
  }

  focusOpenSession(stored)
  requestComposerFocus(pane === 'workspace' ? 'main' : `tile:${stored}`, { caret: 'end' })
}

export function directionAction(direction: Direction, swap = false): void {
  const tree = $layoutTree.get(),
    from = focusedGroup()

  if (!tree || !from) {
    return
  }

  const zones = orderedZones()
  const rects = treeRects(tree, { ...area(), x: 0, y: 0 })

  for (const id of rects.keys()) {
    if (!zones.some(z => z.groupId === id)) {
      rects.delete(id)
    }
  }

  const to = neighbor(rects, from, direction, history)

  const a = zones.find(z => z.groupId === from),
    b = zones.find(z => z.groupId === to)

  if (!a || !b) {
    return
  }

  if (!swap) {
    focusPane(b.pane)

    return
  }

  if ($tilingSettings.get().auto_tile) {
    order = order.map(id => (id === from ? to! : id === to ? from : id))
    retile()
  } else {
    swapTreePanes(a.pane, b.pane)
  }

  focusPane(a.pane)
}

export function moveFocusedToMain(): void {
  const pane = $focusedTreePaneId.get()

  if (!pane || pane === 'workspace') {
    return
  }

  const id = pane.slice('session-tile:'.length)
  openSession(id, requestRoute, 'main', { workspaceMode: 'sessions', ownerRoute: sessionTileOwnerRoute(id) })
}

export function closeFocused(): void {
  const pane = $focusedTreePaneId.get()

  if (pane && isChat(pane)) {
    closeTabPane(pane)
  }
}

/** Direct action completes only after session.create has committed and focused
 * the new tile. No SDK projection, polling, DOM lookup or synthetic re-open. */
export function newTile(
  target?: Parameters<NonNullable<ReturnType<typeof $newTilingChat.get>>>[0],
  anchor?: string
): boolean {
  const create = $createTilingChat.get()

  if (!create) {
    return false
  }

  const pane = anchor ?? $focusedTreePaneId.get() ?? 'workspace'
  insertAfter = focusedGroup()
  void create({
    pane: isChat(pane) ? pane : 'workspace',
    pos: portrait !== $tilingSettings.get().flipped ? 'bottom' : 'right',
    ...target
  })

  return true
}

function rememberMasterRatio(): void {
  const s = $tilingSettings.get(),
    root = $layoutTree.get(),
    master = order[0]

  if (s.layout !== 'master' || !root || !master || $fullscreen.get()) {
    return
  }

  const visit = (node: typeof root): number | null => {
    if (node.type === 'group') {
      return null
    }

    const index = node.children.findIndex(c => c.type === 'group' && c.id === master)
    const chat = node.children.map(c => chatZones(c).length > 0)

    if (index >= 0 && chat.filter(Boolean).length > 1) {
      const total = node.weights.reduce((sum, w, i) => sum + (chat[i] ? w : 0), 0)

      return node.weights[index] / total
    }

    for (const child of node.children) {
      const found = visit(child)

      if (found !== null) {
        return found
      }
    }

    return null
  }

  const ratio = visit(root)

  if (ratio !== null && Math.abs(ratio - s.master_ratio) >= 0.01) {
    setTilingSettings({ master_ratio: clampRatio(ratio) })
  }
}

export function installTiling(): () => void {
  const migrating =
    readKey('hermes.desktop.tiling.global.v1.settings') === null &&
    readKey('hermes.plugin.tiled-sessions.settings') !== null

  loadTilingPreferences()
  const legacyTree = $layoutTree.get()

  if (legacyTree && findGroupOfPane(legacyTree, 'tiled-sessions:pane')) {
    dismissTreePane('tiled-sessions:pane')
  }

  // Plugin's pane shared the Sessions zone without an opener/width contract.
  // Retiring it must restore a minimized zone when the sidebar says it is open.
  if (migrating && $sidebarOpen.get()) {
    revealTreePane('sessions')
  }

  let disposed = false,
    queued = false

  let key = chatZones($layoutTree.get())
    .map(z => z.groupId)
    .sort()
    .join(',')

  let timer: ReturnType<typeof setTimeout> | undefined
  orderedZones()

  if ($fullscreen.get() && !chatZones($layoutTree.get()).some(z => z.groupId === $fullscreen.get())) {
    $fullscreen.set(null)
  }

  const onStructure = () => {
    if (queued) {
      return
    }

    queued = true
    queueMicrotask(() => {
      queued = false

      if (disposed) {
        return
      }

      const next = chatZones($layoutTree.get())
        .map(z => z.groupId)
        .sort()
        .join(',')

      if (key === next) {
        return
      }

      key = next

      if ($tilingSettings.get().auto_tile || $fullscreen.get()) {
        retile()
      }
    })
  }

  const onArea = () => {
    clearTimeout(timer)
    timer = setTimeout(() => {
      if ($sessionLayoutGesture.get()) {
        return
      }

      const next = nextPortrait(portrait, $chatAreaSize.get(), $tilingSettings.get().follow_orientation)

      if (next !== portrait) {
        portrait = next

        if (!$fullscreen.get()) {
          retile()
        }
      } else if ($fullscreen.get()) {
        fullscreen($fullscreen.get()!)
      } else if ($tilingSettings.get().auto_tile && needsFitting($layoutTree.get(), area())) {
        retile()
      }
    }, 160)
  }

  const syncSettings = () => {
    $sessionMotion.set($tilingSettings.get().animations)
    onArea()
  }

  $newTilingChat.set(newTile)

  const cleanups = [
    $fullscreen.listen(persistFullscreen),
    $layoutTree.listen(onStructure),
    $chatAreaSize.listen(onArea),
    $tilingSettings.listen(syncSettings),
    $sessionLayoutGesture.listen(active => {
      if (!active) {
        rememberMasterRatio()
        onArea()
      }
    }),
    $activeTreeGroup.listen(group => {
      if (!group || !chatZones($layoutTree.get()).some(z => z.groupId === group)) {
        return
      }

      history = [group, ...history.filter(id => id !== group)].slice(0, 32)

      if ($fullscreen.get() && $fullscreen.get() !== group) {
        fullscreen(group)
      }
    }),
    installTilingActions()
  ]

  syncSettings()

  return () => {
    disposed = true
    clearTimeout(timer)
    cleanups.forEach(off => off())

    if ($newTilingChat.get() === newTile) {
      $newTilingChat.set(null)
    }

    $sessionMotion.set(false)
  }
}

/** Explicit core opens for saved workspaces bypass click policy. */
export function openWorkspaceSession(id: string, ownerRoute?: SessionProfileRoute): void {
  openSession(
    id,
    requestRoute,
    'tab',
    { workspaceMode: 'sessions', ownerRoute },
    { pane: $focusedTreePaneId.get() ?? 'workspace', pos: 'right' }
  )
}
