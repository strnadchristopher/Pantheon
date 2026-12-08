import type { UpstreamAction, UpstreamGroup, UpstreamStatus } from '@hermes/shared/gateway-canonical'
import { useState } from 'react'

import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'

import { useUpdatesCopy } from './copy'

interface BriefingProps {
  briefing?: UpstreamStatus
  unavailable?: boolean
  onDecide: (action: UpstreamAction) => Promise<void>
  onAsk: (group: string) => Promise<boolean> | boolean
}

export function UpdatesBadge({ count }: { count: number }) {
  return count > 0 && (
    <Badge className="absolute end-0 top-0" data-slot="updates-badge" size="overlay" variant="solid">
      {count}
    </Badge>
  )
}

const PAGE_SIZE = 12
const categoryStyles = { recommended: 'success', consider: 'muted', conflicts: 'warn' } as const

function GroupCard({ group, onAsk, onDecide }: Pick<BriefingProps, 'onAsk' | 'onDecide'> & { group: UpstreamGroup }) {
  const copy = useUpdatesCopy()
  const [reason, setReason] = useState<string | null>(null)
  const [working, setWorking] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const pending = group.state === group.category

  const run = async (callback: () => Promise<unknown>) => {
    setWorking(true)
    setError(null)

    try {
      await callback()
      setReason(null)
    } catch (error) {
      setError(error instanceof Error ? error.message : String(error))
    } finally {
      setWorking(false)
    }
  }

  return (
    <article className="flex flex-col gap-2 border-t border-(--ui-stroke-secondary) py-4">
      <div className="flex flex-wrap items-center gap-2">
        <h3 className="min-w-0 break-words text-sm font-semibold">{group.title}</h3>
        <Badge variant={categoryStyles[group.category]}>{copy[group.category]}</Badge>
        {group.conflict && <Badge variant="destructive">{copy.conflict}</Badge>}
        {!pending && group.state !== 'new' && <Badge variant="outline">{copy[group.state]}</Badge>}
      </div>
      <p className="text-sm text-muted-foreground">{group.why}</p>
      {group.files.length > 0 && (
        <ul className="flex flex-wrap gap-x-3 gap-y-1 break-all font-mono text-xs text-muted-foreground">
          {group.files.map(file => <li key={file}>{file}</li>)}
        </ul>
      )}
      {!pending && <p className="text-xs text-muted-foreground">{group.reason}</p>}
      <div className="flex flex-wrap items-center gap-2">
        {pending && (
          <>
            <Button disabled={working} onClick={() => void run(() => onDecide({ action: 'take', group: group.id }))} size="sm">
              {copy.take}
            </Button>
            <Button disabled={working} onClick={() => setReason('')} size="sm" variant="outline">{copy.skip}</Button>
          </>
        )}
        <Button disabled={working} onClick={() => void run(async () => {
          if (!await onAsk(group.id)) {
            throw new Error(copy.unavailable)
          }
        })} size="sm" variant="ghost">{copy.ask}</Button>
      </div>
      {pending && reason !== null && (
        <form className="flex flex-wrap items-center gap-2" onSubmit={event => {
          event.preventDefault()

          if (reason.trim() && !working) {
            void run(() => onDecide({ action: 'skip', group: group.id, reason: reason.trim() }))
          }
        }}>
          <Input aria-label={copy.reason} autoFocus disabled={working} onChange={event => setReason(event.target.value)}
            placeholder={copy.reason} size="sm" value={reason} />
          <Button disabled={working || !reason.trim()} size="sm" type="submit">{copy.skip}</Button>
          <Button disabled={working} onClick={() => setReason(null)} size="sm" type="button" variant="ghost">{copy.cancel}</Button>
        </form>
      )}
      {error && <p className="text-sm text-destructive" role="alert">{error}</p>}
    </article>
  )
}

export function UpdatesBriefing({ briefing, unavailable, onAsk, onDecide }: BriefingProps) {
  const copy = useUpdatesCopy()
  const [visible, setVisible] = useState(PAGE_SIZE)
  const groups = briefing?.groups ?? []

  return (
    <section aria-label={copy.heading} className="flex flex-col gap-3 py-4">
      <h2 className="text-lg font-semibold">{copy.heading}</h2>
      {!briefing?.groups.length && (
        <p className="text-sm text-muted-foreground">
          {unavailable ? copy.unavailable : briefing ? copy.empty : copy.loading}
        </p>
      )}
      {groups.slice(0, visible).map(group => <GroupCard group={group} key={group.id} onAsk={onAsk} onDecide={onDecide} />)}
      {groups.length > visible && (
        <Button className="self-start" onClick={() => setVisible(visible + PAGE_SIZE)} size="sm" variant="ghost">
          {copy.more}
        </Button>
      )}
    </section>
  )
}
