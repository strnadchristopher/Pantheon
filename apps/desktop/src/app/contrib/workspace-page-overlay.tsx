/**
 * Fork: full pages (Capabilities, Connections, Messaging, Library, Inbox, plugin pages) open as a
 * closable overlay over the chat area instead of replacing the session in the main workspace pane.
 */
import { type ReactNode, Suspense } from 'react'
import { Navigate, Route, Routes, useLocation } from 'react-router'

import { ContribBoundary, ContribRender } from '@/contrib/react/boundary'
import { useContributions } from '@/contrib/react/use-contributions'
import { usePortalShell } from '@/store/shell-variant'

import { OverlayView } from '../overlays/overlay-view'
import { type PageFrameKind, WorkspacePageFallback } from '../overlays/page-header-skeleton'
import {
  ArtifactsView,
  CapabilitiesView,
  ConnectionsView,
  DesignSystemView,
  InboxView,
  MessagingView
} from '../page-views'
import {
  appViewForPath,
  CAPABILITIES_ROUTE,
  CONNECTIONS_ROUTE,
  contributedRoutes,
  MESSAGING_ROUTE,
  PAGE_OVERLAY_VIEWS,
  ROUTES_AREA
} from '../routes'
import type { SetStatusbarItemGroup } from '../shell/statusbar-controls'

import { setStatusbarItemGroup } from './panes'

/** The rail split Capabilities into Connections and Capabilities. In the redesign, a deep link or
 *  bookmark to the connector or messaging tab of the old page belongs on Connections; classic keeps
 *  its single four-tab page exactly as it was. */
function CapabilitiesWorkspacePage({
  setStatusbarItemGroup,
  surface
}: {
  setStatusbarItemGroup?: SetStatusbarItemGroup
  surface?: 'all' | 'capabilities' | 'connections'
}) {
  const portal = usePortalShell()
  const { hash, search } = useLocation()
  const tab = new URLSearchParams(search).get('tab')

  if (portal && (tab === 'connectors' || tab === 'messaging')) {
    return <Navigate replace to={`${CONNECTIONS_ROUTE}${search}${hash}`} />
  }

  return <CapabilitiesView setStatusbarItemGroup={setStatusbarItemGroup} surface={surface} />
}

/** Classic shell keeps its single four-tab Capabilities page and separate Messaging route; if a
 *  user flips out of the redesign while on `/connections`, land them back on the classic equivalent. */
function ConnectionsWorkspacePage({ setStatusbarItemGroup }: { setStatusbarItemGroup?: SetStatusbarItemGroup }) {
  const portal = usePortalShell()
  const { hash, search } = useLocation()

  if (!portal) {
    const params = new URLSearchParams(search)
    const tab = params.get('tab')

    if (tab === 'messaging') {
      params.delete('tab')
      const qs = params.toString()

      return <Navigate replace to={`${MESSAGING_ROUTE}${qs ? `?${qs}` : ''}${hash}`} />
    }

    params.set('tab', 'connectors')

    return <Navigate replace to={`${CAPABILITIES_ROUTE}?${params}${hash}`} />
  }

  return <ConnectionsView setStatusbarItemGroup={setStatusbarItemGroup} />
}


/** A full page (Capabilities, Connections, Messaging, Library, Inbox, plugin pages) as a closable
 *  overlay over the chat area. Opening one never replaces the session in the main pane. */
export function WorkspacePageOverlay({ onClose }: { onClose: () => void }) {
  const contributions = useContributions(ROUTES_AREA)
  const routeContributions = contributedRoutes(contributions)
  const { pathname } = useLocation()
  const portal = usePortalShell()
  const contributed = routeContributions.some(route => route.path === pathname)

  // Subscribes to the routes area itself, so a plugin page that registers late still opens here.
  if (!contributed && !PAGE_OVERLAY_VIEWS.has(appViewForPath(pathname))) {
    return null
  }

  const page = (view: ReactNode, frame?: PageFrameKind) => (
    <Suspense fallback={frame && <WorkspacePageFallback frame={frame} />}>{view}</Suspense>
  )

  return (
    // Pages were laid out for the workspace pane, whose chrome sat above them: clear the close
    // button's row so it never lands on a page's own header controls.
    <OverlayView contentClassName={portal ? 'relative pt-10' : 'relative pt-(--titlebar-height)'} onClose={onClose}>
      <div className="relative flex h-full min-h-0 w-full flex-col" data-page-overlay="">
        <Routes>
          <Route
            element={page(<ConnectionsWorkspacePage setStatusbarItemGroup={setStatusbarItemGroup} />, 'capabilities')}
            path="connections"
          />
          <Route
            element={page(
              <CapabilitiesWorkspacePage setStatusbarItemGroup={setStatusbarItemGroup} surface="capabilities" />,
              'capabilities'
            )}
            path="capabilities"
          />
          <Route
            element={page(<MessagingView setStatusbarItemGroup={setStatusbarItemGroup} />, 'messaging')}
            path="messaging"
          />
          <Route
            element={page(<ArtifactsView setStatusbarItemGroup={setStatusbarItemGroup} />, 'library')}
            path="artifacts"
          />
          <Route element={page(<InboxView />, 'page')} path="inbox" />
          <Route element={page(<DesignSystemView />, 'page')} path="design-system" />
          {routeContributions.map(route => (
            <Route
              element={page(
                <ContribBoundary id={route.key}>
                  <ContribRender render={route.render} />
                </ContribBoundary>
              )}
              key={route.key}
              path={route.path.slice(1)}
            />
          ))}
          <Route element={null} path="*" />
        </Routes>
      </div>
    </OverlayView>
  )
}
