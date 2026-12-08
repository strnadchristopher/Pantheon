import './deliverables.css'

import { useStore } from '@nanostores/react'
import { type ReactNode, useCallback, useEffect, useRef, useState } from 'react'

import { Button } from '@/components/ui/button'
import { Codicon } from '@/components/ui/codicon'
import { Tip } from '@/components/ui/tooltip'
import { useResizeObserver } from '@/hooks/use-resize-observer'
import { useI18n } from '@/i18n'
import type { DeliverablesSnapshot } from '@/lib/deliverables'
import { useStoreSelector } from '@/lib/use-session-slice'
import { cn } from '@/lib/utils'
import { isAuxiliaryWindow } from '@/store/windows'

import { useSessionView } from '../session-view'

import { $deliverablesOpen, $deliverablesUnseen, noteDeliverablesCount, setDeliverablesOpen } from './store'
import { useDeliverables, useDeliverablesKey } from './use-deliverables'
import { DeliverableWidget } from './widgets'

/** Below this surface width the panel floats over the chat instead of taking width from it. */
const PUSH_MIN_WIDTH = 720

/**
 * The chat surface plus its Deliverables panel. Every chat surface (the primary pane and each tile) wraps itself in
 * one, under its own SessionView, so each chat owns its own panel. Nothing renders until the chat has a
 * deliverable: no toggle, no empty panel.
 */
export function DeliverablesLayout({ children }: { children: ReactNode }) {
  const view = useSessionView()
  const key = useDeliverablesKey(view)
  const snapshot = useDeliverables(view)
  const open = useStoreSelector($deliverablesOpen, map => Boolean(key && map[key]))
  const shown = open && snapshot.count > 0
  const ref = useRef<HTMLDivElement>(null)
  const [overlay, setOverlay] = useState(false)

  const onResize = useCallback((entries: readonly ResizeObserverEntry[]) => {
    const width = entries[0]?.contentRect.width ?? ref.current?.clientWidth ?? 0

    setOverlay(width > 0 && width < PUSH_MIN_WIDTH)
  }, [])

  useResizeObserver(onResize, ref)

  return (
    <div className="relative flex h-full min-w-0" data-slot="deliverables-layout" ref={ref}>
      <div className="h-full min-w-0 flex-1">{children}</div>
      {shown && (
        <DeliverablesPanel chatKey={key} overlay={overlay} primary={view.kind === 'primary'} snapshot={snapshot} />
      )}
    </div>
  )
}

function DeliverablesPanel({
  chatKey,
  overlay,
  primary,
  snapshot
}: {
  chatKey: string
  overlay: boolean
  primary: boolean
  snapshot: DeliverablesSnapshot
}) {
  const { t } = useI18n()
  const copy = t.deliverables
  const view = useSessionView()
  const busy = useStore(view.$busy)

  return (
    <aside
      aria-label={copy.title}
      className={cn(
        'flex h-full w-80 shrink-0 flex-col overflow-hidden border-l border-(--ui-stroke-secondary) bg-(--ui-sidebar-surface-background)',
        // The primary chat's top band is the window titlebar; its controls sit there, so the panel starts below it.
        primary && !isAuxiliaryWindow() && 'pt-(--titlebar-height)',
        overlay && 'absolute inset-y-0 right-0 z-30 max-w-[calc(100%-2rem)] border-(--stroke-nous) shadow-nous'
      )}
      data-overlay={overlay ? '' : undefined}
      data-slot="deliverables-panel"
      onKeyDown={event => {
        if (event.key === 'Escape') {
          event.stopPropagation()
          setDeliverablesOpen(chatKey, false)
        }
      }}
    >
      <div className="deliverables-panel-body flex min-h-0 flex-1 flex-col">
        <header className="flex h-10 shrink-0 items-center gap-2 pr-2 pl-4">
          <h2 className="min-w-0 flex-1 truncate text-xs font-semibold text-(--ui-text-primary)">{copy.title}</h2>
          <Button
            aria-label={copy.hide}
            onClick={() => setDeliverablesOpen(chatKey, false)}
            size="icon-xs"
            variant="ghost"
          >
            <Codicon name="close" size="0.8125rem" />
          </Button>
        </header>
        <div className="min-h-0 flex-1 overflow-y-auto px-3 pb-4">
          {snapshot.groups.map(group => (
            <section className="pt-2 first:pt-0" data-domain={group.domain} key={group.domain}>
              <h3 className="px-1 pt-2 pb-2 text-[0.6875rem] font-medium tracking-[0.04em] text-(--ui-text-tertiary) uppercase">
                {group.domain}
              </h3>
              <div className="flex flex-col gap-2">
                {group.items.map(item => (
                  <DeliverableWidget item={item} key={item.id} live={busy} />
                ))}
              </div>
            </section>
          ))}
        </div>
      </div>
    </aside>
  )
}

/**
 * The toggle at the top-right of a chat's thread. It exists only once the chat has a deliverable, and while the
 * panel is closed (the panel's own close button takes over when open). A deliverable that lands during a live turn
 * while the panel is closed leaves one still dot, announced by a single ring: noticeable, never nagging.
 */
export function DeliverablesToggle() {
  const { t } = useI18n()
  const copy = t.deliverables
  const view = useSessionView()
  const key = useDeliverablesKey(view)
  const { count } = useDeliverables(view)
  const busy = useStore(view.$busy)
  const open = useStoreSelector($deliverablesOpen, map => Boolean(key && map[key]))
  const unseen = useStoreSelector($deliverablesUnseen, map => Boolean(key && map[key]))

  useEffect(() => noteDeliverablesCount(key, count, busy), [busy, count, key])

  if (!count || open || !key) {
    return null
  }

  return (
    <div className="relative z-10 ml-auto shrink-0 px-2">
      <Tip label={copy.show} placement="control">
        <Button
          aria-label={copy.show}
          className="deliverables-toggle relative rounded-full active:scale-[0.96]"
          data-slot="deliverables-toggle"
          data-unseen={unseen ? '' : undefined}
          onClick={() => setDeliverablesOpen(key, true)}
          size="icon-xs"
          variant="chip"
        >
          <Codicon name="pulse" size="0.8125rem" />
          {unseen && (
            <span aria-label={copy.unseen} className="absolute -top-0.5 -right-0.5 grid size-2 place-items-center" role="status">
              <span className="deliverables-unseen-ring absolute inset-0 rounded-full bg-(--theme-primary)" />
              <span className="relative size-1.5 rounded-full bg-(--theme-primary)" />
            </span>
          )}
        </Button>
      </Tip>
    </div>
  )
}
