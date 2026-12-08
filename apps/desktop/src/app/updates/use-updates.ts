import type { UpdatesSession, UpstreamAction, UpstreamStatus } from '@hermes/shared/gateway-canonical'
import { useStore } from '@nanostores/react'
import { atom } from 'nanostores'
import { useEffect } from 'react'

import type { HermesGateway } from '@/hermes'
import { useStoreSelector } from '@/lib/use-session-slice'
import { requestGatewayForAgent } from '@/store/gateway'

export interface UpdatesOwner {
  connectionId: string | null
  profile: string
}

interface UpdatesState {
  briefing?: UpstreamStatus
  sessionId?: string
  error?: unknown
}

const $updates = atom<Record<string, UpdatesState>>({})
const revisions = new Map<string, number>()

function keyOf(owner: UpdatesOwner): string {
  return JSON.stringify([owner.connectionId, owner.profile])
}

function publish(key: string, patch: Partial<UpdatesState>) {
  const state = $updates.get()
  $updates.set({ ...state, [key]: { ...state[key], ...patch } })
}

function begin(key: string): number {
  const revision = (revisions.get(key) ?? 0) + 1
  revisions.set(key, revision)

  return revision
}

export async function refreshUpdates(owner: UpdatesOwner): Promise<void> {
  const key = keyOf(owner)
  const revision = begin(key)

  try {
    const briefing = await requestGatewayForAgent<UpstreamStatus>(owner.connectionId, owner.profile, 'upstream.status')

    if (revisions.get(key) === revision) {
      publish(key, { briefing, error: undefined, sessionId: briefing.session_id ?? $updates.get()[key]?.sessionId })
    }
  } catch (error) {
    if (revisions.get(key) === revision) {
      publish(key, { error })
    }
  }
}

export function useUpdates(owner: UpdatesOwner, gateway: HermesGateway | null, enabled = true): UpdatesState {
  const state = useStore($updates)
  const { connectionId, profile } = owner

  useEffect(() => {
    if (!enabled || !gateway) {
      return
    }

    const refresh = () => void refreshUpdates({ connectionId, profile })

    const offEvent = gateway.onEvent(event => {
      if (event.type === 'upstream.changed') {
        refresh()
      }
    })

    const offState = gateway.onState(state => {
      if (state === 'open') {
        refresh()
      }
    })

    return () => {
      offEvent()
      offState()
    }
  }, [connectionId, enabled, gateway, profile])

  return state[keyOf(owner)] ?? {}
}

export async function openUpdates(owner: UpdatesOwner): Promise<string> {
  const result = await requestGatewayForAgent<UpdatesSession>(
    owner.connectionId, owner.profile, 'upstream.open', {}, undefined, undefined, { spawnPriority: 'foreground' }
  )

  publish(keyOf(owner), { sessionId: result.session_id })

  return result.session_id
}

export async function decideUpdate(owner: UpdatesOwner, params: UpstreamAction): Promise<void> {
  const key = keyOf(owner)
  await requestGatewayForAgent<UpstreamStatus>(owner.connectionId, owner.profile, 'upstream.decide', { ...params }, 1_200_000)
    .then(briefing => {
      begin(key)
      publish(key, { briefing, error: undefined })
    })
}

export function useUpdatesSession(owner: UpdatesOwner, sessionId: string | null): boolean {
  const key = keyOf(owner)

  return useStoreSelector($updates, state => Boolean(sessionId && state[key]?.sessionId === sessionId))
}
