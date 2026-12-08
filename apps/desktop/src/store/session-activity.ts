import type { SessionActivitySummary } from '@hermes/shared/gateway-types'
import { atom } from 'nanostores'

export interface LiveActivityRow {
  activity?: SessionActivitySummary | null
  session_key?: string
}

export const $liveSessionActivity = atom<{
  connectionId: string
  profile: string
  byId: ReadonlyMap<string, SessionActivitySummary['state']>
} | null>(null)

export function replaceLiveSessionActivity(rows: LiveActivityRow[], connectionId: string, profile: string): void {
  const byId = new Map<string, SessionActivitySummary['state']>()
  for (const row of rows) {
    if (row.session_key && row.activity) byId.set(row.session_key, row.activity.state)
  }

  $liveSessionActivity.set({ connectionId, profile, byId })
}
