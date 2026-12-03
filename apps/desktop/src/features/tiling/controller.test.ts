import { afterEach, expect, it, vi } from 'vitest'

import { $chatAreaSize } from '@/components/pane-shell/tree/session-motion'
import { $activeTreeGroup, $layoutTree } from '@/components/pane-shell/tree/store'

import { newTile } from './controller'
import { $createTilingChat } from './new-chat'
import { sessionTileDock } from './open-policy'
import { $tilingSettings, DEFAULTS } from './preferences'

afterEach(() => {
  $createTilingChat.set(null)
  $tilingSettings.set(DEFAULTS)
})
it('adds a chat through the real create door with an immutable owner route and preserves the tree until completion', () => {
  const tree = { type: 'group' as const, id: 'main', panes: ['workspace'], active: 'workspace' }
  $layoutTree.set(tree)
  $activeTreeGroup.set('main')
  const create = vi.fn(async () => {})
  $createTilingChat.set(create)
  const route = { connectionId: 'remote', profile: 'research' }
  expect(newTile({ profile: 'research', route }, 'workspace')).toBe(true)
  expect(create).toHaveBeenCalledWith({ pane: 'workspace', pos: 'right', profile: 'research', route })
  expect($layoutTree.get()).toBe(tree)
})
it('places session clicks along the actual largest tile long axis', () => {
  $layoutTree.set({ type: 'group', id: 'main', panes: ['workspace'], active: 'workspace' })
  $chatAreaSize.set({ width: 700, height: 1800 })
  expect(sessionTileDock()).toEqual({ pane: 'workspace', pos: 'bottom' })
})
it('retires the plugin tab and restores an open Sessions sidebar with its width contract', async () => {
  const { installTiling } = await import('./controller')
  const { $sidebarOpen, setSidebarOpen } = await import('@/store/layout')
  localStorage.removeItem('hermes.desktop.tiling.global.v1.settings')
  localStorage.setItem('hermes.plugin.tiled-sessions.settings', '{}')
  setSidebarOpen(true)
  $layoutTree.set({
    type: 'split',
    id: 'root',
    orientation: 'row',
    weights: [0.2, 0.8],
    children: [
      {
        type: 'group',
        id: 'sidebar',
        panes: ['sessions', 'tiled-sessions:pane'],
        active: 'tiled-sessions:pane',
        minimized: true
      },
      { type: 'group', id: 'main', panes: ['workspace'], active: 'workspace' }
    ]
  })
  const off = installTiling()
  expect($sidebarOpen.get()).toBe(true)
  const root = $layoutTree.get()!
  expect(root.type === 'split' && root.children[0]).toMatchObject({
    panes: ['sessions'],
    active: 'sessions',
    minimized: false
  })
  off()
})
