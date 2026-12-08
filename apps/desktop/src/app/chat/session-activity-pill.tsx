import type { SessionActivityEvent, SessionActivityResult } from '@hermes/shared/gateway-types'
import { useEffect, useState } from 'react'

import { Button } from '@/components/ui/button'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { type Translations, useI18n } from '@/i18n'
import { cn } from '@/lib/utils'
import type { HermesGateway } from '@/hermes'

type Request = <T>(method: string, params: Record<string, unknown>, timeout?: number) => Promise<T>

function timeLabel(at: number | null): string {
  return at === null ? '—' : new Date(at * 1000).toLocaleTimeString()
}

function evidenceLines(event: SessionActivityEvent, copy: Translations['activity']): string[] {
  return [
    event.detail,
    event.last_output_at === null ? '' : `${copy.output} · ${timeLabel(event.last_output_at)}`,
    event.cpu_seconds_delta === null ? '' : `${copy.cpu} · ${event.cpu_seconds_delta.toFixed(2)}s`,
    event.bytes_written === null ? '' : `${copy.bytes} · ${event.bytes_written.toLocaleString()}`,
    !event.files_changed.length ? '' : `${copy.files} · ${event.files_changed.join(', ')}`,
    !event.commits.length ? '' : `${copy.commits} · ${event.commits.map(sha => sha.slice(0, 12)).join(', ')}`
  ].filter(Boolean)
}

interface PillProps {
  enabled: boolean
  gateway: HermesGateway | null
  requestForOwner?: Request
  routeMismatch: boolean
  sessionId: string | null
}

export function SessionActivityPill({ enabled, gateway, requestForOwner, routeMismatch, sessionId }: PillProps) {
  if (!enabled || routeMismatch || !sessionId) return null

  return <ActivityPill gateway={gateway} key={sessionId} requestForOwner={requestForOwner} sessionId={sessionId} />
}

function ActivityPill({ sessionId, gateway, requestForOwner }: Pick<PillProps, 'gateway' | 'requestForOwner'> & { sessionId: string }) {
  const { t } = useI18n()
  const [snapshot, setSnapshot] = useState<{
    activity: SessionActivityResult
    gateway: HermesGateway | null
    observedAt: number
    requester?: Request
  }>()
  const [now, setNow] = useState(Date.now)

  useEffect(() => {
    let disposed = false
    let timer: ReturnType<typeof setTimeout>
    const refresh = async () => {
      try {
        if (!document.hidden) {
          const params = { session_id: sessionId }
          const activity = await (requestForOwner
            ? requestForOwner<SessionActivityResult>('session.activity', params, 4_000)
            : gateway?.request<SessionActivityResult>('session.activity', params, 4_000))
          if (!disposed && activity?.state) {
            setSnapshot({ activity, gateway, observedAt: Date.now(), requester: requestForOwner })
          }
        }
      } catch {
        if (!disposed) setSnapshot(undefined)
      } finally {
        if (!disposed) timer = setTimeout(() => void refresh(), 3_000)
      }
    }

    void refresh()
    const ageTimer = setInterval(() => setNow(Date.now()), 1_000)

    return () => {
      disposed = true
      clearTimeout(timer)
      clearInterval(ageTimer)
    }
  }, [gateway, requestForOwner, sessionId])

  if (!snapshot || snapshot.gateway !== gateway || snapshot.requester !== requestForOwner) return null

  const { activity } = snapshot
  const copy = t.activity
  const label = activity.state === 'waiting_on_background' ? copy.waiting(activity.name) : copy[activity.state]
  const age = activity.seconds_since_activity === null
    ? null
    : Math.floor(activity.seconds_since_activity + Math.max(0, now - snapshot.observedAt) / 1000)
  const recent = activity.events
    .filter(event => ['call_stalled', 'false_continuation', 'workspace'].includes(event.kind))
    .slice(-8)
    .reverse()

  const calls = [
    [copy.model, activity.last_model_call],
    [copy.tool, activity.last_tool_call]
  ] as const

  return (
    <div className="relative z-10 self-start px-2">
      <Popover>
        <PopoverTrigger asChild>
          <Button aria-label={`${label} · ${copy.evidence}`} className="rounded-full" size="xs" variant="chip">
            <span aria-hidden className={cn('size-1.5 rounded-full', {
              working: 'bg-(--ui-accent)',
              waiting_on_background: 'border border-(--ui-accent)',
              idle: 'bg-(--ui-text-quaternary)',
              stalled: 'bg-destructive'
            }[activity.state])} />
            {label}
            {age === null ? null : <span className="text-muted-foreground">{copy.age(age)}</span>}
          </Button>
        </PopoverTrigger>
        <PopoverContent align="start" aria-label={copy.evidence} className="max-h-80 w-80 overflow-auto text-xs">
          <div className="flex flex-col gap-2">
            {activity.reason && <p>{activity.reason}</p>}
            {calls.map(([kind, event]) =>
              event && (
                <p key={kind}>{kind} · {event.name} · {timeLabel(event.at)}</p>
              )
            )}
            {activity.waiting.length > 1 && <p>{activity.waiting.join(' · ')}</p>}
            {[...activity.background, ...recent].map((event, index) => (
              <div key={`${event.ref}:${event.at}:${index}`} className="break-words">
                <p className="font-medium">{event.name} · {timeLabel(event.at)}</p>
                {evidenceLines(event, copy).map(line => <p className="text-muted-foreground" key={line}>{line}</p>)}
              </div>
            ))}
          </div>
        </PopoverContent>
      </Popover>
    </div>
  )
}
