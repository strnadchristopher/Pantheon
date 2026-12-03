import { randomUuid } from '@hermes/shared'

import { getSession } from '@/api/sessions'
import { closeTabPane } from '@/components/pane-shell/tree/store'
import { $layoutTree } from '@/components/pane-shell/tree/store'
import { notifyError } from '@/store/notifications'
import { $selectedStoredSessionId } from '@/store/session'
import { profileScopeForSessionOwner } from '@/store/session-request-router'
import { knownOwnerForSession } from '@/store/session-states'

import { focusPane, openWorkspaceSession, orderWorkspaceSessions, retile } from './controller'
import { chatZones, groups } from './engine'
import { $tilingSettings, $workspaces, type SavedWorkspace, setTilingSettings, setWorkspaces } from './preferences'

export function saveWorkspace(name?: string, replaceId?: string): void {
  const main = $selectedStoredSessionId.get()

  const sessions = chatZones($layoutTree.get())
    .map(z => (z.pane === 'workspace' ? main : z.pane.slice('session-tile:'.length)))
    .filter((id): id is string => Boolean(id))

  if (!sessions.length) {
    return
  }

  const routes: NonNullable<SavedWorkspace['routes']> = {}

  for (const id of sessions) {
    const owner = knownOwnerForSession(id)

    if (owner && typeof owner === 'object') {
      routes[id] = owner
    }
  }

  const s = $tilingSettings.get(),
    all = $workspaces.get()

  let label = name?.trim() || all.find(w => w.id === replaceId)?.name || 'Workspace'

  for (let n = 2; all.some(w => w.id !== replaceId && w.name === label); n++) {
    label = `Workspace ${n}`
  }

  setWorkspaces([
    ...all.filter(w => w.id !== replaceId),
    {
      id: replaceId ?? randomUuid(),
      name: label,
      layout: s.layout,
      flipped: s.flipped,
      masterRatio: s.master_ratio,
      sessions,
      routes
    }
  ])
}

/** Core tile creation is synchronous for saved IDs; session hydration stays in
 * the existing mounted session surface. No duplicate session.list or retry loop. */
export async function restoreWorkspace(id: string): Promise<void> {
  const ws = $workspaces.get().find(w => w.id === id)

  if (!ws) {
    return
  }

  const main = $selectedStoredSessionId.get()

  const open = groups($layoutTree.get())
    .flatMap(g => g.panes)
    .filter(p => p.startsWith('session-tile:'))

  const visible = new Set([main, ...open.map(p => p.slice('session-tile:'.length))])
  let wanted: string[]

  try {
    const results = await Promise.all(
      ws.sessions.slice(0, $tilingSettings.get().max_tiles).map(async session => {
        if (visible.has(session)) {
          return session
        }

        try {
          await getSession(session, profileScopeForSessionOwner(ws.routes?.[session]))

          return session
        } catch (error) {
          if (error && typeof error === 'object' && 'status' in error && error.status === 404) {
            return null
          }

          throw error
        }
      })
    )

    wanted = results.filter((session): session is string => session !== null)
  } catch (error) {
    notifyError(error, 'Could not restore workspace')

    return
  }

  if (!wanted.length) {
    return
  }

  for (const pane of open) {
    if (!wanted.includes(pane.slice('session-tile:'.length))) {
      closeTabPane(pane)
    }
  }

  // Keep main's surface when it belongs; otherwise close promotes a saved tile.
  for (const session of wanted) {
    openWorkspaceSession(session, ws.routes?.[session])
  }

  if (!main || !wanted.includes(main)) {
    closeTabPane('workspace')
  }

  setTilingSettings({
    layout: ws.layout,
    flipped: ws.flipped ?? false,
    master_ratio: ws.masterRatio ?? $tilingSettings.get().master_ratio
  })
  orderWorkspaceSessions(wanted)
  retile()
  const first = wanted[0]

  if (first === $selectedStoredSessionId.get()) {
    focusPane('workspace')
  } else {
    focusPane(`session-tile:${first}`)
  }
}
