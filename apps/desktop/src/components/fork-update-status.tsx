import { useStore } from '@nanostores/react'
import { useMemo } from 'react'

import { Button } from '@/components/ui/button'
import { useI18n } from '@/i18n'
import { forkCopy } from '@/i18n/fork-copy'
import { useButterbar } from '@/store/butterbar'
import { $forkUpdate, actOnForkUpdate } from '@/store/fork-update'
import { usePortalShell } from '@/store/shell-variant'

import type { ForkUpdateStatus } from '../../electron/fork-update'

export type ForkUpdateCopy = Record<'available' | 'downloading' | 'restart' | 'waiting' | 'error' | 'retry', string>

export function forkUpdateAction(status: ForkUpdateStatus, copy: ForkUpdateCopy) {
  switch (status.phase) {
    case 'available':
      return { label: copy.available, busy: false }
    case 'downloading':
      return { label: copy.downloading.replace('{percent}', String(status.progress)), busy: true }
    case 'ready_to_restart':
      return { label: status.waiting ? copy.waiting : copy.restart, busy: status.waiting }
    case 'error':
      return { label: copy.retry, busy: false, error: copy.error }
    default:
      return null
  }
}

export function ForkUpdateStatusView({ compact = false }: { compact?: boolean }) {
  const { locale } = useI18n()
  const action = forkUpdateAction(useStore($forkUpdate), forkCopy(locale))
  if (!action) {return null}
  return (
    <div aria-live="polite" className="flex items-center gap-2" role="status">
      {action.error && <span>{action.error}</span>}
      <Button
        disabled={action.busy}
        onClick={() => void actOnForkUpdate()}
        size={compact ? 'xs' : 'sm'}
        variant={compact ? 'textStrong' : 'outline'}
      >
        {action.label}
      </Button>
    </div>
  )
}

// Classic has no notifications tray. Settings and the update overlay share its control.
export function ForkUpdateNotice() {
  const { phase } = useStore($forkUpdate)
  const portal = usePortalShell()
  const visible = !portal && phase !== 'idle' && phase !== 'checking'
  const item = useMemo(
    () => (visible ? { id: 'fork-update', node: <ForkUpdateStatusView compact /> } : null),
    [visible]
  )
  useButterbar(item)
  return null
}
