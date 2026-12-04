import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { MemoryRouter } from 'react-router'
import { afterEach, beforeAll, expect, it, vi } from 'vitest'

import { requestCloseSessionTile } from '@/app/chat/session-tile'
import { PORTAL_CHAT_BAR_HEIGHT } from '@/app/shell/titlebar'
import { group } from '@/components/pane-shell/tree/model'
import { TreeGroup } from '@/components/pane-shell/tree/renderer/tree-group'
import { provideZoneHeader } from '@/components/pane-shell/tree/renderer/zone-header-provider'
import { $activeTreeGroup, $layoutTree, registerPaneCloser } from '@/components/pane-shell/tree/store'
import { registry } from '@/contrib/registry'
import { setInterfaceMode } from '@/store/interface-mode'
import { $sessions } from '@/store/session'
import { $sessionTiles } from '@/store/session-states'
import { $shellChoice } from '@/store/shell-variant'
import { stubMenuDomApis, stubResizeObserver } from '@/test/jsdom'
import type { SessionInfo } from '@/types/hermes'

import { usePortalZoneHeader } from './portal-conversation-header'

// The contrib controller installs this at boot; TreeGroup alone draws only the shared strip.
beforeAll(() => provideZoneHeader(usePortalZoneHeader))

const panes = () => {
  const disposers = [
    registry.register({
      area: 'panes',
      id: 'workspace',
      title: 'My chat',
      data: { placement: 'main', newTab: () => {} },
      render: () => null
    }),
    registry.register({
      area: 'panes',
      id: 'test-tool',
      title: 'Tool',
      data: { placement: 'main' },
      render: () => null
    })
  ]

  return () => act(() => disposers.forEach(dispose => dispose()))
}

afterEach(() => {
  cleanup()
  $shellChoice.set(null)
  setInterfaceMode('advanced')
})

function renderZone(node = group(['workspace'], { id: 'main' })) {
  stubMenuDomApis()
  stubResizeObserver()

  return render(
    <MemoryRouter>
      <TreeGroup node={node} parentAxis="column" topEdge />
    </MemoryRouter>
  )
}

const header = (container: HTMLElement) => container.querySelector<HTMLElement>('[data-panel-header]')

it('Engineer mode: the chat bar is a 48px in-flow row with the chat tab strip, no "+" button, and top-right controls', () => {
  const dispose = panes()
  $shellChoice.set(true)
  setInterfaceMode('advanced')

  try {
    const { container } = renderZone()

    expect(header(container)?.style.height).toBe(`${PORTAL_CHAT_BAR_HEIGHT}px`)
    // The lone chat tab now lives in the bar (the band pill is gone).
    expect(screen.getByRole('tab', { name: /My chat/ })).toBeTruthy()
    expect(container.querySelector('[data-slot="portal-chat-bar-tools"]')).not.toBeNull()
    expect(screen.queryByRole('button', { name: /New (session )?tab/ })).toBeNull()
  } finally {
    dispose()
  }
})

it('Simple mode: hides the 48px chat bar and keeps only the floating right-sidebar toggle', () => {
  const dispose = panes()
  $shellChoice.set(true)
  setInterfaceMode('simple')

  try {
    const { container } = renderZone()

    expect(header(container)).toBeNull()
    expect(screen.queryByRole('tab', { name: /My chat/ })).toBeNull()
    expect(container.querySelector('[data-slot="portal-chat-bar-tools"]')).toBeNull()
    expect(container.querySelector('[data-slot="portal-simple-panel-toggle"]')).not.toBeNull()
  } finally {
    dispose()
  }
})

it('a second side-panel tab opens its own tab row in Simple mode', () => {
  const dispose = panes()
  $shellChoice.set(true)
  setInterfaceMode('simple')

  try {
    // A tool zone (not a chat column): its strip is the side panel's own tab row.
    const { container } = renderZone(group(['test-tool', 'workspace'], { id: 'tools', active: 'test-tool' }))

    expect(header(container)?.style.height).toBe(`${PORTAL_CHAT_BAR_HEIGHT}px`)
    expect(screen.getByRole('tab', { name: /Tool/ })).toBeTruthy()
  } finally {
    dispose()
  }
})

it('switches between Simple and Engineer bar controls without remounting the zone', () => {
  const dispose = panes()
  $shellChoice.set(true)

  try {
    renderZone()
    act(() => setInterfaceMode('simple'))
    expect(document.querySelector('[data-slot="portal-chat-bar-tools"]')).toBeNull()
    expect(document.querySelector('[data-slot="portal-simple-panel-toggle"]')).not.toBeNull()
    act(() => setInterfaceMode('advanced'))
    expect(document.querySelector('[data-slot="portal-chat-bar-tools"]')).not.toBeNull()
    expect(document.querySelector('[data-slot="portal-side-panel-toggle"]')).not.toBeNull()
  } finally {
    dispose()
  }
})

it('hides the tab bar in Simple mode for plugin-workspace group chat tabs and restores the 48px chat bar in Engineer mode', () => {
  const groupPaneId = 'plugin-workspace:hermes-bots:group:design-team'
  const dispose = panes()
  const disposeGroup = registry.register({
    area: 'panes',
    data: { placement: 'main' },
    id: groupPaneId,
    render: () => <div data-testid="group-room" />,
    title: 'Design Team'
  })
  $shellChoice.set(true)

  try {
    act(() => setInterfaceMode('simple'))
    const { container, rerender } = renderZone(group(['workspace', groupPaneId], { active: groupPaneId, id: 'main' }))
    expect(header(container)).toBeNull()
    expect(container.querySelector('[data-zone-tabstrip]')).toBeNull()
    expect(container.querySelector('[data-slot="portal-simple-panel-toggle"]')).not.toBeNull()

    act(() => setInterfaceMode('advanced'))
    rerender(
      <MemoryRouter>
        <TreeGroup
          node={group(['workspace', groupPaneId], { active: groupPaneId, id: 'main' })}
          parentAxis="column"
          topEdge
        />
      </MemoryRouter>
    )
    expect(header(container)?.style.height).toBe(`${PORTAL_CHAT_BAR_HEIGHT}px`)
    expect(container.querySelector('[data-zone-tabstrip]')).not.toBeNull()
  } finally {
    disposeGroup()
    dispose()
  }
})

it('gives a split session tile its full title and only a close action, and closes the tile without removing the session', () => {
  const sessionId = 'tile-header-session'
  const paneId = `session-tile:${sessionId}`
  const title = 'Weekly release verification for Windows startup, Linux relaunch, and restored sessions'
  const node = group([paneId], { id: 'tile-header-zone' })
  const drag = vi.fn((onTap: () => void) => {
    onTap()
    return true
  })
  const previous = {
    tree: $layoutTree.get(),
    group: $activeTreeGroup.get(),
    sessions: $sessions.get(),
    tiles: $sessionTiles.get()
  }
  const dispose = registry.register({
    area: 'panes',
    data: { placement: 'main', newTab: () => {}, tabDrag: (_event: unknown, onTap: () => void) => drag(onTap) },
    id: paneId,
    render: () => null,
    title
  })
  registerPaneCloser(paneId, () => requestCloseSessionTile(sessionId))
  $layoutTree.set(node)
  $sessions.set([{ id: sessionId, title } as SessionInfo])
  $sessionTiles.set([{ storedSessionId: sessionId }])
  $shellChoice.set(true)

  try {
    const { container } = renderZone(node)
    const tileHeader = header(container)!
    const label = within(tileHeader).getByText(title, { exact: true })
    const close = within(tileHeader).getByRole('button', { name: /^Close$/ })

    expect(within(tileHeader).getAllByRole('button')).toEqual([close])
    expect(within(tileHeader).queryByRole('tab')).toBeNull()
    act(() => setInterfaceMode('simple'))
    expect(within(container).getAllByRole('button')).toEqual([close])
    fireEvent.pointerDown(label, { button: 0, pointerType: 'mouse' })
    expect(drag).toHaveBeenCalledOnce()
    expect($activeTreeGroup.get()).toBe(node.id)
    fireEvent.pointerDown(close, { button: 0, pointerType: 'mouse' })
    fireEvent.click(close)
    expect(drag).toHaveBeenCalledOnce()
    expect($sessionTiles.get()).toEqual([])
    expect($sessions.get()).toEqual([{ id: sessionId, title }])
  } finally {
    cleanup()
    registerPaneCloser(paneId)
    dispose()
    $layoutTree.set(previous.tree)
    $activeTreeGroup.set(previous.group)
    $sessions.set(previous.sessions)
    $sessionTiles.set(previous.tiles)
  }
})
