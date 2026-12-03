import './drawer.css'

import type { ReactNode } from 'react'

import { FreePlanLimitStrip } from '@/components/free-tier/plan-limit'
import { Button } from '@/components/ui/button'
import { DisclosureCaret } from '@/components/ui/disclosure-caret'
import { Tip } from '@/components/ui/tooltip'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'

interface StatusDrawerContentProps {
  children: ReactNode
  collapsed: boolean
  id: string
}

/** Keep the live sections mounted: hiding the drawer must not reset their disclosures. */
export function StatusDrawerContent({ children, collapsed, id }: StatusDrawerContentProps) {
  return (
    <div
      aria-hidden={collapsed || undefined}
      className="status-drawer"
      data-collapsed={collapsed ? '' : undefined}
      id={id}
      inert={collapsed}
    >
      <div className="status-drawer-clip">
        <div className="status-drawer-content">{children}</div>
      </div>
    </div>
  )
}

/** The session's billing blocker stays actionable even when ordinary status is folded away. */
export function SessionStatusDrawer({ sessionId, ...drawer }: StatusDrawerContentProps & { sessionId: string | null }) {
  return (
    <>
      <StatusDrawerContent {...drawer} />
      <FreePlanLimitStrip sessionId={sessionId} />
    </>
  )
}

interface StatusDrawerToggleProps {
  collapsed: boolean
  controls: string
  onToggle: () => void
  integrated?: boolean
}

export function StatusDrawerToggle({ collapsed, controls, integrated, onToggle }: StatusDrawerToggleProps) {
  const { t } = useI18n()
  const label = collapsed ? t.statusStack.showStack : t.statusStack.hideStack

  return (
    <Tip label={label}>
      <Button
        aria-controls={controls}
        aria-expanded={!collapsed}
        aria-label={label}
        className={cn(
          'status-drawer-toggle absolute z-10',
          integrated ? 'status-drawer-integrated right-2 top-1' : '-top-2 left-1/2 -translate-x-1/2'
        )}
        data-slot="status-drawer-toggle"
        onClick={onToggle}
        size="grip"
        type="button"
        variant="grip"
      >
        {integrated ? (
          <DisclosureCaret open={!collapsed} />
        ) : (
          <span aria-hidden className="h-0.75 w-7 rounded-full bg-current" />
        )}
      </Button>
    </Tip>
  )
}
