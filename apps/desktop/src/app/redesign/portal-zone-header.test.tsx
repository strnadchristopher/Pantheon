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
      data: { placement: 'main', uncloseable: true, newTab: () => {} },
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

  registerPaneCloser('workspace', () => {})

  return () =>
    act(() => {
      registerPaneCloser('workspace')
      disposers.forEach(dispose => dispose())
    })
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

it('gives the primary session the same title and close control in both interface modes', () => {
  const dispose = panes()
  $shellChoice.set(true)
  setInterfaceMode('advanced')

  try {
    const { container } = renderZone(group(['workspace'], { id: 'main', tabStrip: 'always' }))
    const panel = header(container)!
    const title = within(panel).getByRole('button', { name: /^My chat$/ })
    const close = within(panel).getByRole('button', { name: /^Close$/ })

    expect(panel.style.height).toBe(`${PORTAL_CHAT_BAR_HEIGHT}px`)
    expect(within(container).getAllByRole('button')).toEqual([title, close])

    act(() => setInterfaceMode('simple'))
    expect(header(container)).toBe(panel)
    expect(within(container).getAllByRole('button')).toEqual([title, close])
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

it.each(['advanced', 'simple'] as const)(
  'keeps stacked session tabs reachable in %s mode with no header toolbar',
  mode => {
    const dispose = panes()
    const paneId = 'session-tile:stacked-chat'
    const disposeTile = registry.register({
      area: 'panes',
      id: paneId,
      title: 'Stacked chat',
      data: { placement: 'main', newTab: () => {} },
      render: () => null
    })
    $shellChoice.set(true)
    setInterfaceMode(mode)

    try {
      const { container } = renderZone(group(['workspace', paneId], { id: 'main' }))
      expect(
        within(header(container)!)
          .getAllByRole('tab')
          .map(tab => tab.textContent)
      ).toEqual(['My chat', 'Stacked chat'])
      expect(
        within(container)
          .getAllByRole('button')
          .every(button => button.getAttribute('aria-label') === 'Close')
      ).toBe(true)
    } finally {
      disposeTile()
      dispose()
    }
  }
)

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
    const label = within(tileHeader).getByRole('button', { name: title })
    const close = within(tileHeader).getByRole('button', { name: /^Close$/ })

    expect(within(tileHeader).getAllByRole('button')).toEqual([label, close])
    expect(within(tileHeader).queryByRole('tab')).toBeNull()
    act(() => setInterfaceMode('simple'))
    expect(within(container).getAllByRole('button')).toEqual([label, close])
    act(() => label.focus())
    expect(document.activeElement).toBe(label)
    for (const key of ['Enter', ' ']) {
      act(() => $activeTreeGroup.set(null))
      fireEvent.keyDown(label, { key })
      expect($activeTreeGroup.get()).toBe(node.id)
    }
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
