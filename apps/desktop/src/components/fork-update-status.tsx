import { applyUpdates } from '@/store/updates'
import { useStore } from '@nanostores/react'
import { useEffect } from 'react'
import { Button } from '@/components/ui/button'
import { Loader2 } from '@/lib/icons'
import { $forkUpdate } from '@/store/fork-update'

export function ForkUpdateStatusView() {
  const status = useStore($forkUpdate)
  useEffect(() => {
    const bridge = window.hermesDesktop?.forkUpdate
    if (!bridge) return
    let active = true
    void bridge.status().then(value => { if (active && value) $forkUpdate.set(value) })
    const off = bridge.onStatus(value => $forkUpdate.set(value))
    return () => { active = false; off() }
  }, [])
  if (!status) return null
  const busy = !['done', 'verified', 'error'].includes(status.phase)
  return <div className="flex items-center gap-2" role="status" aria-live="polite">
    {busy && <Loader2 className="size-4 animate-spin" />}
    <span>{status.phase.replaceAll('_', ' ')} · {status.progress}%{status.error ? ` — ${status.error}` : ''}</span>
    {!busy && <Button size="sm" variant="outline" onClick={() => void applyUpdates()}>Update frontend</Button>}
    {status.phase === 'error' && status.log && <Button variant="ghost" size="sm" onClick={() => void window.hermesDesktop?.forkUpdate?.openLog()}>Open log</Button>}
  </div>
}
